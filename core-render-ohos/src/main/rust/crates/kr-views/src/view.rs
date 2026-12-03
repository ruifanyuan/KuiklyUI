/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Port of `export/IKRRenderViewExport`: the view protocol every Rust view
//! is built on. `ViewBase` owns the ArkUI node, the root / tag / name
//! bookkeeping, the common props and base event handlers, node event
//! registration (`KREventDispatchCenter`), the touch interrupter, the node
//! tree edits and the `toImage` / accessibility methods. Subclass hooks
//! (`ViewHooks`) replace the C++ virtuals.

use std::collections::{HashMap, HashSet};
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{Root, RootPtr};
use kr_core::value::Arg;
use kr_json::Json;
use kr_core::view::{Point, Rect, View};

use crate::events::base::BaseEventHandler;
use crate::events::gesture::{CaptureRule, GestureEventType, GestureGroup};
use crate::node::{self, Node};
use crate::props::{frame_from_bytes, BasePropsHandler};
use crate::view_hooks::ViewHooks;

pub use crate::events::gesture::ACTION_ACCEPT;
pub use crate::view_hooks::ViewHooks as BaseViewHooks;

/// `KREventDispatchCenter` maps for Rust views (main thread only).
type EventMap = HashMap<usize, Weak<dyn ViewHooks>>;
static NODE_EVENTS: Mutex<Option<EventMap>> = Mutex::new(None);
static CUSTOM_EVENTS: Mutex<Option<EventMap>> = Mutex::new(None);
static INTERRUPTERS: Mutex<Option<EventMap>> = Mutex::new(None);

fn insert_into(map: &Mutex<Option<EventMap>>, node: usize, weak: Option<Weak<dyn ViewHooks>>) {
    if let Some(weak) = weak {
        map.lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(node, weak);
    }
}

fn lookup(map: &Mutex<Option<EventMap>>, node: usize) -> Option<Arc<dyn ViewHooks>> {
    let guard = map.lock().unwrap_or_else(|p| p.into_inner());
    guard.as_ref()?.get(&node)?.upgrade()
}

unsafe extern "C-unwind" fn on_node_event(event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent) {
    // SAFETY: the event is live for the callback.
    let (node, event_type) = unsafe {
        (
            kr_ffi::bindings::arkui::OH_ArkUI_NodeEvent_GetNodeHandle(event) as usize,
            kr_ffi::bindings::arkui::OH_ArkUI_NodeEvent_GetEventType(event),
        )
    };
    if let Some(hooks) = lookup(&NODE_EVENTS, node) {
        hooks.base().dispatch_event(event, event_type);
    }
}

unsafe extern "C-unwind" fn on_node_custom_event(event: *mut kr_ffi::bindings::arkui::ArkUI_NodeCustomEvent) {
    // SAFETY: the event is live for the callback.
    let (node, event_type) = unsafe {
        (
            kr_ffi::bindings::arkui::OH_ArkUI_NodeCustomEvent_GetNodeHandle(event) as usize,
            kr_ffi::bindings::arkui::OH_ArkUI_NodeCustomEvent_GetEventType(event),
        )
    };
    if let Some(hooks) = lookup(&CUSTOM_EVENTS, node) {
        hooks.base().dispatch_custom_event(event, event_type);
    }
}

/// `KREventDispatchCenter::OnInterruptGestureEvent`.
unsafe fn interrupt_gesture(info: *mut kr_ffi::bindings::arkui::ArkUI_GestureInterruptInfo) -> i32 {
    use kr_ffi::bindings::arkui::*;
    const CONTINUE: i32 = ArkUI_GestureInterruptResult_GESTURE_INTERRUPT_RESULT_CONTINUE as i32;
    const REJECT: i32 = ArkUI_GestureInterruptResult_GESTURE_INTERRUPT_RESULT_REJECT as i32;
    // SAFETY: `info` is live for the callback.
    let recognizer = unsafe { OH_ArkUI_GestureInterruptInfo_GetRecognizer(info) };
    let mut hooks: Option<Arc<dyn ViewHooks>> = None;
    if let Some(get_user_data) = node::interrupter_user_data_fn() {
        // SAFETY: API 18 path; the user data is a Weak<dyn ViewHooks> box.
        let user_data = unsafe { get_user_data(info) };
        if !user_data.is_null() {
            // SAFETY: the box lives while the interrupter is registered.
            hooks = unsafe { &*(user_data as *const Weak<dyn ViewHooks>) }.upgrade();
        }
    }
    if hooks.is_none() && !recognizer.is_null() {
        // Fallback (API < 18): the node the recognizer's root group is
        // attached to, then the legacy NODE_ID match.
        let attached = crate::events::gesture::attached_node(recognizer);
        if !attached.is_null() {
            hooks = lookup(&INTERRUPTERS, attached as usize);
        } else {
            let mut node_id = [0 as std::os::raw::c_char; 64];
            let mut len = 0i32;
            // SAFETY: out buffers sized to the array.
            let code = unsafe { OH_ArkUI_GetGestureBindNodeId(recognizer, node_id.as_mut_ptr(), 64, &mut len) };
            if code == 0 && len > 0 {
                let id: String = node_id[..len as usize].iter().map(|c| char::from_u32(*c as u32).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
                hooks = INTERRUPTERS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                    .and_then(|map| map.values().filter_map(|w| w.upgrade()).find(|h| h.base().node_id() == id));
            }
        }
    }
    let Some(hooks) = hooks else {
        // SAFETY: `info` is live.
        let system = unsafe { OH_ArkUI_GestureInterruptInfo_GetSystemFlag(info) };
        return if system { CONTINUE } else { REJECT };
    };
    if hooks.base().has_capture_rule() && !hooks.base().test_capture_rule(info) {
        return REJECT;
    }
    hooks.on_interrupt_gesture(info)
}

unsafe extern "C-unwind" fn on_gesture_interrupt(info: *mut kr_ffi::bindings::arkui::ArkUI_GestureInterruptInfo) -> i32 {
    interrupt_gesture(info)
}

/// The "always continue" interrupter installed when unregistering.
unsafe extern "C-unwind" fn on_gesture_interrupt_continue(
    _: *mut kr_ffi::bindings::arkui::ArkUI_GestureInterruptInfo,
) -> i32 {
    kr_ffi::bindings::arkui::ArkUI_GestureInterruptResult_GESTURE_INTERRUPT_RESULT_CONTINUE as i32
}

/// The touch interrupter stack's receiver (`IKRRenderViewExport::SetupTouchInterrupter`).
unsafe extern "C-unwind" fn on_touch_interrupter_event(event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent) {
    use kr_ffi::bindings::arkui::*;
    // SAFETY: the event is live for the callback.
    let user_data = unsafe { OH_ArkUI_NodeEvent_GetUserData(event) };
    if user_data.is_null() {
        return;
    }
    // SAFETY: the user data is a Weak<dyn ViewHooks> box owned by the view.
    let hooks = unsafe { &*(user_data as *const Weak<dyn ViewHooks>) }.upgrade();
    let Some(hooks) = hooks else { return };
    let base = hooks.base();
    // SAFETY: the input event is borrowed for the callback.
    let input = unsafe { OH_ArkUI_NodeEvent_GetInputEvent(event) };
    if input.is_null() {
        return;
    }
    // SAFETY: as above.
    let (action, pointers) = unsafe { (OH_ArkUI_UIInputEvent_GetAction(input), OH_ArkUI_PointerEvent_GetPointerCount(input)) };
    if action == crate::events::gesture::TOUCH_DOWN && pointers == 1 {
        // The interrupt info has no reliable down position; record it here.
        // SAFETY: as above.
        let (x, y) = unsafe { (OH_ArkUI_PointerEvent_GetXByIndex(input, 0), OH_ArkUI_PointerEvent_GetYByIndex(input, 0)) };
        base.interrupt_x.store(x.to_bits(), Ordering::SeqCst);
        base.interrupt_y.store(y.to_bits(), Ordering::SeqCst);
    }
    if base.handling_capture_event() && (action == crate::events::gesture::TOUCH_DOWN || action == crate::events::gesture::TOUCH_MOVE) {
        // `StopPropagation`: the transparent stack swallows the touch so
        // children do not also receive it.
        // SAFETY: `input` is live.
        unsafe { OH_ArkUI_PointerEvent_SetStopPropagation(input, true) };
    }
}

/// `IKRRenderViewExport` state shared by every Rust view.
pub struct ViewBase {
    pub(crate) node: AtomicPtr<c_void>,
    root: Mutex<Option<Arc<dyn Root>>>,
    instance_id: Mutex<String>,
    view_name: Mutex<String>,
    view_tag: AtomicI32,
    parent_node: AtomicPtr<c_void>,
    parent_tag: AtomicI32,
    /// `parent_node_content_handle_`: set when the parent attached this
    /// view through an `ArkUI_NodeContentHandle` (forward V2).
    parent_content_handle: AtomicPtr<c_void>,
    did_init: AtomicBool,
    is_leaf: AtomicBool,
    frame: Mutex<Rect>,
    did_set_props: Mutex<Vec<String>>,
    registered_events: Mutex<HashSet<u32>>,
    registered_custom_events: Mutex<HashSet<u32>>,
    gesture_group: Mutex<Option<Arc<GestureGroup>>>,
    interrupter_registered: AtomicBool,
    interrupter_user_data: AtomicPtr<c_void>,
    touch_interrupt_node: AtomicPtr<kr_ffi::bindings::arkui::ArkUI_Node>,
    touch_interrupt_attached: AtomicBool,
    touch_interrupt_user_data: AtomicPtr<c_void>,
    pub(crate) interrupt_x: AtomicU32,
    pub(crate) interrupt_y: AtomicU32,
    handling_capture_event: AtomicBool,
    selected: AtomicBool,
    self_weak: OnceLock<Weak<dyn View>>,
    hooks: OnceLock<Weak<dyn ViewHooks>>,
    props: OnceLock<Arc<BasePropsHandler>>,
    base_events: OnceLock<Arc<BaseEventHandler>>,
}

impl Default for ViewBase {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewBase {
    pub fn new() -> ViewBase {
        ViewBase {
            node: AtomicPtr::new(ptr::null_mut()),
            root: Mutex::new(None),
            instance_id: Mutex::new(String::new()),
            view_name: Mutex::new(String::new()),
            view_tag: AtomicI32::new(0),
            parent_node: AtomicPtr::new(ptr::null_mut()),
            parent_tag: AtomicI32::new(-1),
            parent_content_handle: AtomicPtr::new(ptr::null_mut()),
            did_init: AtomicBool::new(false),
            is_leaf: AtomicBool::new(true),
            frame: Mutex::new(Rect::default()),
            did_set_props: Mutex::new(Vec::new()),
            registered_events: Mutex::new(HashSet::new()),
            registered_custom_events: Mutex::new(HashSet::new()),
            gesture_group: Mutex::new(None),
            interrupter_registered: AtomicBool::new(false),
            interrupter_user_data: AtomicPtr::new(ptr::null_mut()),
            touch_interrupt_node: AtomicPtr::new(ptr::null_mut()),
            touch_interrupt_attached: AtomicBool::new(false),
            touch_interrupt_user_data: AtomicPtr::new(ptr::null_mut()),
            interrupt_x: AtomicU32::new((-1.0f32).to_bits()),
            interrupt_y: AtomicU32::new((-1.0f32).to_bits()),
            handling_capture_event: AtomicBool::new(false),
            selected: AtomicBool::new(false),
            self_weak: OnceLock::new(),
            hooks: OnceLock::new(),
            props: OnceLock::new(),
            base_events: OnceLock::new(),
        }
    }

    /// Wires the owning view and its hooks (`Arc::new_cyclic`).
    pub fn bind(&self, view: Weak<dyn View>, hooks: Weak<dyn ViewHooks>) {
        let _ = self.self_weak.set(view);
        let _ = self.hooks.set(hooks);
    }

    pub fn hooks(&self) -> Option<Arc<dyn ViewHooks>> {
        self.hooks.get()?.upgrade()
    }

    pub fn self_weak(&self) -> Option<Weak<dyn View>> {
        self.self_weak.get().cloned()
    }

    pub fn self_view(&self) -> Option<Arc<dyn View>> {
        self.self_weak.get()?.upgrade()
    }

    pub fn node(&self) -> Node {
        self.node.load(Ordering::SeqCst) as Node
    }

    pub fn root(&self) -> Option<Arc<dyn Root>> {
        self.root.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn props(&self) -> Option<Arc<BasePropsHandler>> {
        self.props.get().cloned()
    }

    pub fn instance_id(&self) -> String {
        self.instance_id.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn view_name(&self) -> String {
        self.view_name.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn view_tag(&self) -> i32 {
        self.view_tag.load(Ordering::SeqCst)
    }

    pub fn frame(&self) -> Rect {
        *self.frame.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_leaf(&self) -> bool {
        self.is_leaf.load(Ordering::SeqCst)
    }

    pub fn is_selected(&self) -> bool {
        self.selected.load(Ordering::SeqCst)
    }

    pub fn set_selected(&self, selected: bool) {
        self.selected.store(selected, Ordering::SeqCst);
    }

    /// `GetNodeId`: `${viewName}_${instanceId}_${viewTag}`.
    pub fn node_id(&self) -> String {
        format!("{}_{}_{}", self.view_name(), self.instance_id(), self.view_tag())
    }

    /// `GetInterruptX` / `GetInterruptY` (touch down position, px).
    pub fn interrupt_point(&self) -> Point {
        Point::new(
            f32::from_bits(self.interrupt_x.load(Ordering::SeqCst)),
            f32::from_bits(self.interrupt_y.load(Ordering::SeqCst)),
        )
    }

    pub fn handling_capture_event(&self) -> bool {
        self.handling_capture_event.load(Ordering::SeqCst)
    }

    /// `GetParentView()` through the root registry.
    pub fn parent_view(&self) -> Option<Arc<dyn View>> {
        let tag = self.parent_tag.load(Ordering::SeqCst);
        self.root()?.get_view(tag)
    }

    /// `GetChildCount`.
    pub fn child_count(&self) -> i32 {
        if self.node().is_null() {
            return 0;
        }
        let count =
            node::child_count(self.node()) - self.touch_interrupt_attached.load(Ordering::SeqCst) as i32;
        self.hooks().map_or(count, |h| h.child_count(count))
    }

    /// `GetBounds` (vp).
    pub fn bounds(&self) -> Rect {
        let size = node::size_px(self.node());
        let dpi = node::dpi();
        Rect::new(0.0, 0.0, size.width as f32 / dpi, size.height as f32 / dpi)
    }

    /// `GetSubnodeFrame` (vp, relative to this view).
    pub fn subnode_frame(&self, subnode: Node) -> Rect {
        let position = if self.node() != subnode {
            node::point_to_ancestor(Point::default(), subnode, self.node())
        } else {
            Point::default()
        };
        let size = node::size_px(subnode);
        let dpi = node::dpi();
        Rect::new(position.x, position.y, size.width as f32 / dpi, size.height as f32 / dpi)
    }

    /// `ViewBase` behind a view when it is a Rust view.
    pub fn of(view: &dyn View) -> Option<&ViewBase> {
        view.base()?.downcast_ref::<ViewBase>()
    }

    // ---- lifecycle ----

    /// `ToInit`.
    pub fn to_init(&self) {
        let Some(root) = self.root() else { return };
        if self.did_init.swap(true, Ordering::SeqCst) {
            return;
        }
        node::set_dpi(root.dpi());
        let node = self.hooks().map_or_else(ptr::null_mut, |h| h.create_node());
        self.node.store(node as *mut c_void, Ordering::SeqCst);
        let _ = self.props.set(Arc::new(BasePropsHandler::new(
            self.self_weak.get().cloned(),
            node,
            root.ui_context_handle(),
            root.native_resource_manager(),
        )));
        let _ = self.base_events.set(Arc::new(BaseEventHandler::new(root)));
        if let Some(hooks) = self.hooks() {
            hooks.did_init();
        }
    }

    /// `ToDestroy`: subclass, detach, events, touch interrupter, props,
    /// base events, node (disposed on the next loop), parent.
    pub fn to_destroy(&self) {
        if let Some(hooks) = self.hooks() {
            hooks.on_destroy();
        }
        let parent_node = self.parent_node.load(Ordering::SeqCst);
        if !parent_node.is_null() && !self.node().is_null() {
            self.to_remove_from_super_view();
        }
        self.unregister_events();
        self.reset_touch_interrupter();
        self.destroy_touch_interrupter();
        if let Some(props) = self.props.get() {
            props.on_destroy();
        }
        if let Some(events) = self.base_events.get() {
            events.on_destroy();
        }
        self.destroy_node();
        self.parent_node.store(ptr::null_mut(), Ordering::SeqCst);
    }

    /// `DestroyNode`: `disposeNode` on the next main loop iteration.
    pub fn destroy_node(&self) {
        let node = self.node.swap(ptr::null_mut(), Ordering::SeqCst);
        if node.is_null() {
            return;
        }
        match self.hooks() {
            Some(hooks) => hooks.destroy_node(node as Node),
            None => node::dispose_node(node as Node),
        }
    }

    /// `CanReuse`.
    pub fn can_reuse(&self) -> bool {
        if kr_core::view::view_reuse_disabled() || !self.is_leaf() {
            return false;
        }
        if self.props.get().is_some_and(|p| p.is_animation_node()) {
            // Aligned with iOS: never reuse a view with a running animation.
            return false;
        }
        self.hooks().is_some_and(|h| h.reuse_enable())
    }

    /// `ToReuse`: reset every prop set on the view, then drop events.
    pub fn to_reuse(&self) {
        if self.node().is_null() {
            return;
        }
        let keys: Vec<String> = std::mem::take(&mut *self.did_set_props.lock().unwrap_or_else(|p| p.into_inner()));
        for key in keys {
            self.to_reset_prop(&key);
        }
        self.unregister_events();
        self.reset_touch_interrupter();
        if let Some(hooks) = self.hooks() {
            hooks.will_reuse();
        }
    }

    /// `ToResetProp`.
    pub fn to_reset_prop(&self, key: &str) {
        if self.node().is_null() {
            return;
        }
        let handled = self.props.get().is_some_and(|p| p.reset_prop(key))
            || self.base_events.get().is_some_and(|e| e.reset_prop(key))
            || self.hooks().is_some_and(|h| h.reset_prop(key));
        let _ = handled;
        *self.frame.lock().unwrap_or_else(|p| p.into_inner()) = Rect::default();
    }

    /// `ToSetProp`: reuse bookkeeping, base props (frame), base events,
    /// subclass props, `DidSetProp`.
    pub fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        if self.node().is_null() {
            return;
        }
        if self.can_reuse() {
            let mut keys = self.did_set_props.lock().unwrap_or_else(|p| p.into_inner());
            if !keys.iter().any(|k| k == key) {
                keys.push(key.to_owned());
            }
        }
        let mut handled = false;
        if let Some(props) = self.props.get() {
            let is_frame = key == crate::props::FRAME;
            let skipped = self.hooks().is_some_and(|h| h.intercept_prop_before_base(key));
            if !skipped && !(is_frame && self.hooks().is_some_and(|h| h.custom_set_view_frame())) {
                handled = props.set_prop(key, value, event.clone());
                if let Some(hooks) = self.hooks() {
                    hooks.did_set_base_prop(key, value, handled);
                }
            }
            if is_frame {
                if let Some(frame) = value.and_then(|v| v.string_bytes()).map(frame_from_bytes) {
                    *self.frame.lock().unwrap_or_else(|p| p.into_inner()) = frame;
                    if let Some(hooks) = self.hooks() {
                        hooks.set_render_view_frame(&frame);
                    }
                }
            }
        }
        if !handled {
            let base_event = self
                .hooks()
                .and_then(|h| event.clone().map(|cb| h.wrap_event_callback(key, cb)))
                .or_else(|| event.clone());
            handled = self
                .base_events
                .get()
                .is_some_and(|e| e.set_prop(self, key, value, base_event));
        }
        if !handled {
            handled = self.hooks().is_some_and(|h| h.set_prop(key, value, event));
        }
        if !handled {
            external_set_prop(self, key, value);
        }
        if let Some(hooks) = self.hooks() {
            hooks.did_set_prop(key);
        }
    }

    /// `ToInsertSubRenderView`: the child is told first, then attached
    /// (`ArkUI_NodeContentHandle` for the forward V2 view, the node tree
    /// otherwise); a child still hanging on another parent is detached
    /// first (movable content skips the native remove).
    pub fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        let child_base = ViewBase::of(child);
        if let Some(hooks) = child_base.and_then(|b| b.hooks()) {
            hooks.will_move_to_parent_view();
        }
        if self.node().is_null() || child.node() == 0 {
            return;
        }
        self.is_leaf.store(false, Ordering::SeqCst);
        let count = self.child_count();
        let index = if index < 0 || index > count { count } else { index };
        let content = self.hooks().map_or(ptr::null_mut(), |h| h.content_handle());
        if !content.is_null() {
            // `KRForwardArkTSViewV2::InsertChildNode`: children live in the
            // ArkTS `NodeContent` (appended; `index` does not apply).
            if let Some(child_base) = child_base {
                child_base.parent_content_handle.store(content, Ordering::SeqCst);
                child_base.parent_tag.store(self.view_tag(), Ordering::SeqCst);
                child_base.parent_node.store(self.node() as *mut c_void, Ordering::SeqCst);
            }
            // SAFETY: both handles are live (main thread).
            let err = unsafe {
                kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_AddNode(
                    content as kr_ffi::bindings::arkui::ArkUI_NodeContentHandle,
                    child.node() as kr_ffi::bindings::arkui::ArkUI_NodeHandle,
                )
            };
            if err != node::ARKUI_OK {
                kr_ffi::hilog::error("Failed to add node content");
            }
            if let Some(hooks) = child_base.and_then(|b| b.hooks()) {
                hooks.did_move_to_parent_view();
            }
            if let Some(hooks) = self.hooks() {
                hooks.did_insert_sub_render_view(child, index);
            }
            return;
        }
        let old_parent = child_base.map_or(ptr::null_mut(), |b| b.parent_node.load(Ordering::SeqCst));
        if !old_parent.is_null() && old_parent != self.node() as *mut c_void {
            node::remove_child(old_parent as Node, child.node() as Node);
        }
        if let Some(child_base) = child_base {
            child_base.parent_node.store(self.node() as *mut c_void, Ordering::SeqCst);
            child_base.parent_tag.store(self.view_tag(), Ordering::SeqCst);
        }
        node::insert_child_at(self.node(), child.node() as Node, index);
        if let Some(hooks) = child_base.and_then(|b| b.hooks()) {
            hooks.did_move_to_parent_view();
        }
        if let Some(hooks) = self.hooks() {
            hooks.did_insert_sub_render_view(child, index);
        }
    }

    /// `ToRemoveFromSuperView`: the parent's bookkeeping, the hooks, then the
    /// native detach (the parent node may already be gone during a batch
    /// teardown: skip the remove then).
    pub fn to_remove_from_super_view(&self) {
        if let Some(hooks) = self.hooks() {
            hooks.will_remove_from_parent_view();
        }
        let content = self.parent_content_handle.swap(ptr::null_mut(), Ordering::SeqCst);
        let parent_node = self.parent_node.load(Ordering::SeqCst) as Node;
        let node = self.node() as Node;
        if !content.is_null() {
            // Attached through an `ArkUI_NodeContentHandle` (forward V2):
            // `IKRRenderViewExport::RemoveChildNode`.
            // SAFETY: both handles are live (main thread).
            unsafe {
                kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_RemoveNode(
                    content as kr_ffi::bindings::arkui::ArkUI_NodeContentHandle,
                    node as kr_ffi::bindings::arkui::ArkUI_NodeHandle,
                )
            };
        } else if !parent_node.is_null() && kr_core::node_registry::is_alive(parent_node as *mut c_void) {
            node::remove_child(parent_node, node);
        }
        self.parent_node.store(ptr::null_mut(), Ordering::SeqCst);
        self.parent_tag.store(-1, Ordering::SeqCst);
        if let Some(hooks) = self.hooks() {
            hooks.did_remove_from_parent_view();
        }
    }

    /// `SetRootView`: keeps a handle to the page root (weak: it resolves
    /// to nothing once the page is gone).
    pub fn set_root(&self, root: RootPtr, instance_id: &str) {
        *self.root.lock().unwrap_or_else(|p| p.into_inner()) = Some(root.0);
        *self.instance_id.lock().unwrap_or_else(|p| p.into_inner()) = instance_id.to_owned();
    }

    pub fn set_view_name(&self, name: &str) {
        *self.view_name.lock().unwrap_or_else(|p| p.into_inner()) = name.to_owned();
    }

    /// `SetViewTag` (also stamps `NODE_ID`).
    pub fn set_view_tag(&self, tag: i32) {
        self.view_tag.store(tag, Ordering::SeqCst);
        if !self.node().is_null() {
            node::set_node_id(self.node(), &self.node_id());
        }
    }

    /// `CallMethod`: subclass first, then the base (`toImage`,
    /// accessibility announce / focus) through the ArkTS channel.
    pub fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        if self.hooks().is_some_and(|h| h.call_method(method, params, callback.clone())) {
            return;
        }
        base_call_method(self, method, params, callback);
    }

    /// `FireViewEventFromArkTS`.
    pub fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {
        if let Some(hooks) = self.hooks() {
            hooks.fire_view_event_from_ark_ts(event_key, data);
        }
    }

    /// `SetShadow`.
    pub fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        if let Some(hooks) = self.hooks() {
            hooks.set_shadow(shadow);
        }
    }

    // ---- events ----

    /// `RegisterEvent(nodeEventType)`.
    pub fn register_event(&self, event_type: u32) {
        let node = self.node();
        if node.is_null() {
            return;
        }
        let mut registered = self.registered_events.lock().unwrap_or_else(|p| p.into_inner());
        if registered.is_empty() {
            let weak = self.hooks().map(|h| Arc::downgrade(&h));
            insert_into(&NODE_EVENTS, node as usize, weak);
            if let Some(add) = node::node_api().addNodeEventReceiver {
                // SAFETY: node is live; the receiver is a static fn.
                unsafe { add(node, Some(c_fn(on_node_event))) };
            }
        }
        if registered.insert(event_type) {
            if let Some(register) = node::node_api().registerNodeEvent {
                // SAFETY: node is live.
                unsafe { register(node, event_type, event_type as i32, ptr::null_mut()) };
            }
        }
    }

    /// `RegisterCustomEvent`.
    pub fn register_custom_event(&self, event_type: u32) {
        let node = self.node();
        if node.is_null() {
            return;
        }
        let mut registered = self.registered_custom_events.lock().unwrap_or_else(|p| p.into_inner());
        if registered.is_empty() {
            let weak = self.hooks().map(|h| Arc::downgrade(&h));
            insert_into(&CUSTOM_EVENTS, node as usize, weak);
            if let Some(add) = node::node_api().addNodeCustomEventReceiver {
                // SAFETY: node is live.
                unsafe { add(node, Some(c_fn(on_node_custom_event))) };
            }
        }
        if registered.insert(event_type) {
            if let Some(register) = node::node_api().registerNodeCustomEvent {
                // SAFETY: node is live.
                unsafe { register(node, event_type, 0, ptr::null_mut()) };
            }
        }
    }

    fn gesture_group(&self) -> Option<Arc<GestureGroup>> {
        let node = self.node();
        if node.is_null() {
            return None;
        }
        let mut group = self.gesture_group.lock().unwrap_or_else(|p| p.into_inner());
        Some(group.get_or_insert_with(|| Arc::new(GestureGroup::new(node))).clone())
    }

    /// `KREventDispatchCenter::RegisterGestureEvent`.
    pub fn register_gesture_event(&self, ty: GestureEventType) {
        let Some(group) = self.gesture_group() else { return };
        let weak = self.hooks().map(|h| Arc::downgrade(&h));
        group.register(
            ty,
            Arc::new(move |data, ty| {
                if let Some(hooks) = weak.as_ref().and_then(Weak::upgrade) {
                    hooks.base().dispatch_gesture_event(data, ty);
                }
            }),
        );
    }

    /// Whether a `capture` rule is active (the interrupter needs it).
    pub fn has_capture_rule(&self) -> bool {
        self.gesture_group
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|g| g.has_capture_rule())
    }

    /// `SetCaptureRule`.
    pub fn set_capture_rules(&self, rules: Vec<CaptureRule>) {
        if let Some(group) = self.gesture_group() {
            group.set_capture_rules(rules);
        }
    }

    /// `UnregisterEvent` / `UnregisterCustomEvent` / `UnregisterGestureEvent` /
    /// `UnregisterGestureInterrupter`.
    pub fn unregister_events(&self) {
        let node = self.node();
        let node_id = node as usize;
        let registered = std::mem::take(&mut *self.registered_events.lock().unwrap_or_else(|p| p.into_inner()));
        if !node.is_null() && !registered.is_empty() {
            if let Some(remove) = node::node_api().removeNodeEventReceiver {
                // SAFETY: node is live.
                unsafe { remove(node, Some(c_fn(on_node_event))) };
            }
            for event_type in registered {
                if let Some(unregister) = node::node_api().unregisterNodeEvent {
                    // SAFETY: node is live.
                    unsafe { unregister(node, event_type) };
                }
            }
            if let Some(map) = NODE_EVENTS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                map.remove(&node_id);
            }
        }
        let registered =
            std::mem::take(&mut *self.registered_custom_events.lock().unwrap_or_else(|p| p.into_inner()));
        if !node.is_null() && !registered.is_empty() {
            if let Some(remove) = node::node_api().removeNodeCustomEventReceiver {
                // SAFETY: node is live.
                unsafe { remove(node, Some(c_fn(on_node_custom_event))) };
            }
            for event_type in registered {
                if let Some(unregister) = node::node_api().unregisterNodeCustomEvent {
                    // SAFETY: node is live.
                    unsafe { unregister(node, event_type) };
                }
            }
            if let Some(map) = CUSTOM_EVENTS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                map.remove(&node_id);
            }
        }
        self.gesture_group.lock().unwrap_or_else(|p| p.into_inner()).take();
        self.unregister_gesture_interrupter();
    }

    /// `RegisterGestureInterrupter`.
    pub fn register_gesture_interrupter(&self) {
        let node = self.node();
        if node.is_null() || self.interrupter_registered.load(Ordering::SeqCst) {
            return;
        }
        let Some(hooks) = self.hooks() else { return };
        let weak = Arc::downgrade(&hooks);
        let user_data = Box::into_raw(Box::new(weak.clone())) as *mut c_void;
        self.interrupter_user_data.store(user_data, Ordering::SeqCst);
        insert_into(&INTERRUPTERS, node as usize, Some(weak));
        self.interrupter_registered.store(true, Ordering::SeqCst);
        if let Some(api2) = node::gesture_api2() {
            if let Some(set) = api2.setGestureInterrupterToNode {
                // SAFETY: node is live; user data is the weak box above.
                unsafe { set(node, user_data, Some(c_fn(on_gesture_interrupt))) };
                return;
            }
        }
        if let Some(set) = node::gesture_api().setGestureInterrupterToNode {
            // SAFETY: node is live.
            unsafe { set(node, Some(c_fn(on_gesture_interrupt))) };
        }
    }

    /// `UnregisterGestureInterrupter`.
    pub fn unregister_gesture_interrupter(&self) {
        let node = self.node();
        if node.is_null() || !self.interrupter_registered.swap(false, Ordering::SeqCst) {
            return;
        }
        let user_data = self.interrupter_user_data.swap(ptr::null_mut(), Ordering::SeqCst);
        if !user_data.is_null() {
            // SAFETY: the box was created in `register_gesture_interrupter`.
            drop(unsafe { Box::from_raw(user_data as *mut Weak<dyn ViewHooks>) });
        }
        if let Some(map) = INTERRUPTERS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            map.remove(&(node as usize));
        }
        if let Some(set) = node::gesture_api().setGestureInterrupterToNode {
            // SAFETY: node is live.
            unsafe {
                set(node, Some(c_fn(on_gesture_interrupt_continue)));
            };
        }
    }

    /// `HasBaseEvent`.
    pub fn has_base_event(&self) -> bool {
        self.base_events.get().is_some_and(|e| e.has_touch_event())
    }

    // ---- touch interrupter ----

    /// `SetupTouchInterrupter`: a full-size transparent stack that records
    /// the touch down position and blocks children while a capture rule
    /// is handling a gesture.
    pub fn setup_touch_interrupter(&self) {
        use kr_ffi::bindings::arkui::*;
        let node = self.node();
        if node.is_null() {
            return;
        }
        let mut interrupter = self.touch_interrupt_node.load(Ordering::SeqCst);
        if interrupter.is_null() {
            interrupter = node::create_node(ArkUI_NodeType_ARKUI_NODE_STACK);
            self.touch_interrupt_node.store(interrupter, Ordering::SeqCst);
            node::set_attribute(interrupter, ArkUI_NodeAttributeType_NODE_POSITION, &node::nums(&[node::num(0.0), node::num(0.0)]));
            let one = node::nums(&[node::num(1.0)]);
            node::set_attribute(interrupter, ArkUI_NodeAttributeType_NODE_WIDTH_PERCENT, &one);
            node::set_attribute(interrupter, ArkUI_NodeAttributeType_NODE_HEIGHT_PERCENT, &one);
            // Transparent so siblings still receive the event.
            node::set_attribute(
                interrupter,
                ArkUI_NodeAttributeType_NODE_HIT_TEST_BEHAVIOR,
                &node::nums(&[node::num_i(ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_TRANSPARENT as i32)]),
            );
            let user_data = self
                .hooks()
                .map_or(ptr::null_mut(), |h| Box::into_raw(Box::new(Arc::downgrade(&h))) as *mut c_void);
            self.touch_interrupt_user_data.store(user_data, Ordering::SeqCst);
            if let Some(add) = node::node_api().addNodeEventReceiver {
                // SAFETY: the interrupter node is live.
                unsafe { add(interrupter, Some(c_fn(on_touch_interrupter_event))) };
            }
            if let Some(register) = node::node_api().registerNodeEvent {
                // SAFETY: as above; user data is the weak box.
                unsafe { register(interrupter, ArkUI_NodeEventType_NODE_TOUCH_EVENT, ArkUI_NodeEventType_NODE_TOUCH_EVENT as i32, user_data) };
            }
        }
        if !self.touch_interrupt_attached.swap(true, Ordering::SeqCst) {
            node::add_child(node, interrupter);
        }
    }

    /// `ResetTouchInterrupter`.
    pub fn reset_touch_interrupter(&self) {
        if self.touch_interrupt_attached.swap(false, Ordering::SeqCst) {
            node::remove_child(self.node(), self.touch_interrupt_node.load(Ordering::SeqCst));
        }
        self.handling_capture_event.store(false, Ordering::SeqCst);
    }

    /// `DestroyTouchInterrupter`.
    pub fn destroy_touch_interrupter(&self) {
        let interrupter = self.touch_interrupt_node.swap(ptr::null_mut(), Ordering::SeqCst);
        if interrupter.is_null() {
            return;
        }
        if let Some(unregister) = node::node_api().unregisterNodeEvent {
            // SAFETY: the interrupter node is live.
            unsafe { unregister(interrupter, kr_ffi::bindings::arkui::ArkUI_NodeEventType_NODE_TOUCH_EVENT) };
        }
        node::dispose_node(interrupter);
        self.touch_interrupt_attached.store(false, Ordering::SeqCst);
        let user_data = self.touch_interrupt_user_data.swap(ptr::null_mut(), Ordering::SeqCst);
        if !user_data.is_null() {
            // SAFETY: the box was created in `setup_touch_interrupter`.
            drop(unsafe { Box::from_raw(user_data as *mut Weak<dyn ViewHooks>) });
        }
    }

    /// `ToOnGestureEvent` prefix: track a capture rule in progress.
    fn note_gesture_event(&self, data: &crate::events::gesture::GestureEventData) {
        if self.has_capture_rule() {
            self.handling_capture_event.store(
                data.action_type == ACTION_ACCEPT || data.action_type == crate::events::gesture::ACTION_UPDATE,
                Ordering::SeqCst,
            );
        }
    }

    /// `ToOnEvent`: base handler, then the subclass.
    pub fn dispatch_event(&self, event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent, event_type: u32) {
        if let Some(events) = self.base_events.get() {
            events.on_event(event, event_type);
        }
        if let Some(hooks) = self.hooks() {
            hooks.on_event(event, event_type);
        }
    }

    /// `ToOnCustomEvent`.
    pub fn dispatch_custom_event(&self, event: *mut kr_ffi::bindings::arkui::ArkUI_NodeCustomEvent, event_type: u32) {
        if let Some(events) = self.base_events.get() {
            events.on_custom_event(event, event_type);
        }
        if let Some(hooks) = self.hooks() {
            hooks.on_custom_event(event, event_type);
        }
    }

    /// `ToOnGestureEvent`.
    pub fn dispatch_gesture_event(&self, data: crate::events::gesture::GestureEventData, ty: GestureEventType) {
        if let Some(events) = self.base_events.get() {
            events.on_gesture_event(&data, ty);
        }
        self.note_gesture_event(&data);
        if let Some(hooks) = self.hooks() {
            hooks.on_gesture_event(data, ty);
        }
    }

    /// `TestCaptureRule` for the interrupter callback.
    ///
    /// # Safety
    /// `info` must be live for the call.
    pub unsafe fn test_capture_rule(&self, info: *const kr_ffi::bindings::arkui::ArkUI_GestureInterruptInfo) -> bool {
        use kr_ffi::bindings::arkui::*;
        let Some(group) = self.gesture_group.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return false;
        };
        // SAFETY: `info` is live for the callback.
        let recognizer = unsafe { OH_ArkUI_GestureInterruptInfo_GetRecognizer(info) };
        let gesture_type = node::gesture_api().getGestureType.map_or(0, |f| unsafe { f(recognizer) });
        // SAFETY: as above.
        let event = unsafe { OH_ArkUI_GestureInterruptInfo_GetGestureEvent(info) };
        let point = self.interrupt_point();
        unsafe { group.test_capture_rule(gesture_type, event, point.x, point.y) }
    }

}

/// `IKRRenderViewExport::CallMethod` base: `toImage` (node id stamped,
/// then the Rust snapshot manager) and the accessibility announce / focus
/// requests forwarded to ArkTS (`CallViewMethod`).
fn base_call_method(base: &ViewBase, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
    let Some(root) = base.root() else {
        return;
    };
    match method {
        "toImage" => {
            // Set the node id before taking the snapshot.
            let node_id = base.node_id();
            node::set_node_id(base.node(), &node_id);
            let instance_id = root.instance_id_value();
            let Some(callback) = callback else {
                return;
            };
            kr_core::snapshot::take_snapshot(
                instance_id,
                method.to_owned(),
                node_id,
                params.map(|p| p.retain()).unwrap_or_else(Json::null),
                callback,
            );
        }
        "accessibilityAnnounce" | "accessibilityFocus" => {
            // The node id is the anchor ArkTS matches the view by
            // (`customId`); a C API node may be unknown to ArkTS, which then
            // falls back to a global search.
            let node_id = base.node_id();
            node::set_node_id(base.node(), &node_id);
            let instance_id = root.instance_id_value();
            let forwarded = if method == "accessibilityFocus" {
                Some(Json::string_utf16(&node_id.encode_utf16().collect::<Vec<u16>>()))
            } else {
                params.map(|p| p.retain())
            };
            let tag = Json::int(base.view_tag() as i64);
            let method_value = Json::string_utf16(&method.encode_utf16().collect::<Vec<u16>>());
            kr_core::arkts::call_arkts_method(kr_core::arkts::ArkTSCall {
                method: kr_core::arkts::NativeMethod::CallViewMethod,
                instance_id: Some(instance_id.as_ref()),
                args: [Some(tag.as_ref()), Some(method_value.as_ref()), forwarded.as_ref().map(Json::as_ref), None, None],
                callback,
                callback_keep_alive: false,
                arg_prefers_raw_napi_value: false,
                return_node: false,
            });
        }
        _ => {}
    }
}

/// `KRRenderViewSetExternalPropHandler`: props a view does not handle go
/// to the external handler registered by the business side.
pub fn external_set_prop(base: &ViewBase, key: &str, value: Arg<'_>) {
    kr_core::external_prop::set_prop(instance_id_to_u64(&base.instance_id()), base.node() as usize, key, value);
}

/// `IKRRenderViewExport::ResetProp`: the external handler decides.
pub fn external_reset_prop(base: &ViewBase, key: &str) -> bool {
    kr_core::external_prop::reset_prop(instance_id_to_u64(&base.instance_id()), base.node() as usize, key)
}

/// `InstanceIdToUInt64` (0 for non-numeric ids).
pub fn instance_id_to_u64(instance_id: &str) -> u64 {
    kr_core::external_prop::instance_id_to_u64(instance_id)
}

/// Hands a `C-unwind` trampoline to an NDK field typed `extern "C"`. The
/// two pointer types have the same ABI; the unwind ABI keeps a Kotlin
/// exception unwinding through the receiver exactly like the C++ ones.
///
/// `f` is typed as a function pointer (not a function item): a function
/// item is zero sized and `transmute_copy` would have nothing to copy.
pub(crate) fn c_fn<A, R, G>(f: unsafe extern "C-unwind" fn(A) -> R) -> G {
    // SAFETY: `f` and the result are function pointers of the same size;
    // only the unwind ABI annotation differs.
    unsafe { std::mem::transmute_copy(&f) }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C-unwind" fn answer(_: *mut c_void) -> i32 {
        42
    }

    #[test]
    fn c_fn_trampolines_keep_the_callable() {
        // The NDK side sees a plain `extern "C"` pointer to the same code.
        let f: unsafe extern "C" fn(*mut c_void) -> i32 = c_fn(answer);
        // SAFETY: the trampoline ignores its argument.
        assert_eq!(unsafe { f(ptr::null_mut()) }, 42);
    }

    #[test]
    fn instance_ids_parse_like_strtoull() {
        assert_eq!(instance_id_to_u64("12345"), 12345);
        assert_eq!(instance_id_to_u64("12a"), 0);
        assert_eq!(instance_id_to_u64(""), 0);
        assert_eq!(instance_id_to_u64("18446744073709551616"), 0, "overflow");
    }
}
