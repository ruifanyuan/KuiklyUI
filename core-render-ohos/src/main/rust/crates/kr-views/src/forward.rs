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

//! Port of `expand/components/forward/KRForwardArkTSView.{h,cpp}` and
//! `KRForwardArkTSViewV2.{h,cpp}`: the two forwarders every view without a
//! native implementation goes through. V1 wraps an ArkTS `ComponentContent`
//! in a transparent STACK; V2 is the ArkTS node itself (`NodeContent`).
//! Both talk to ArkTS through `kr_core::arkts` (the former C++
//! `KRArkTSManager`); only the C++ adapter (`bridge/kr_cpp_forward.*`) that
//! lends them to C++ parents stays.

use std::any::Any;
use std::collections::HashMap;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::Arg;
use kr_core::view::View;
use kr_json::Json;

use crate::node::{self, Node};
use crate::props;
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

/// `FORWARD_ARKTS_VIEW_NAME` (`IKRRenderViewExport.h`).
pub const FORWARD_ARKTS_VIEW_NAME: &str = "FORWARD_ARKTS_VIEW_NAME";
/// `FORWARD_ARKTS_VIEW_NAME_V2`.
pub const FORWARD_ARKTS_VIEW_NAME_V2: &str = "FORWARD_ARKTS_VIEW_NAME_V2";

/// `KRNativeCallArkTSMethod` values used by views.
const METHOD_CREATE_VIEW: i32 = 2;
const METHOD_CREATE_ARK_UI_NODE: i32 = 3;
const METHOD_SET_VIEW_PROP: i32 = 4;
const METHOD_SET_VIEW_EVENT: i32 = 5;
const METHOD_CALL_VIEW_METHOD: i32 = 6;
const METHOD_REMOVE_VIEW: i32 = 7;
const METHOD_SET_VIEW_SIZE: i32 = 8;
const METHOD_DID_MOVE_TO_PARENT_VIEW: i32 = 9;

/// `KRArkTSViewNameRegistry::KindOfView`: 0 none, 1 V1, 2 V2.
pub fn arkts_view_kind(view_name: &str) -> i32 {
    kr_core::arkts::view_kind(view_name)
}

/// `IKRRenderViewExport::CreateView` fallback for ArkTS view names: the
/// forwarder the name registered with (`kr_core::view_registry` resolver).
pub fn create_forward_view(view_name: &str) -> Option<Arc<dyn View>> {
    match arkts_view_kind(view_name) {
        1 => Some(KRForwardArkTSView::create() as Arc<dyn View>),
        2 => Some(KRForwardArkTSViewV2::create() as Arc<dyn View>),
        _ => None,
    }
}

/// The second `CallArkTSMethod` argument.
enum Arg2<'a> {
    None,
    Value(Arg<'a>),
    Number(f64),
}

/// `KRArkTSManager::CallArkTSMethod(instanceId, method, tag, arg1, arg2,
/// arg3, nullptr, nullptr, callback, keep_alive, out_node, false,
/// out_content)`.
fn call_view_arkts(
    base: &ViewBase,
    method: i32,
    arg1: &str,
    arg2: Arg2<'_>,
    arg3: Option<f64>,
    callback: Option<RenderCallback>,
    keep_alive: bool,
) -> (*mut c_void, *mut c_void) {
    // `GetInstanceIdValue()`, or the UTF-16 id like `IKRRenderViewExport::SetRootView`.
    let instance_id = base
        .root()
        .map_or_else(|| utf16(&base.instance_id()), |r| r.instance_id_value());
    let tag = Json::int(base.view_tag() as i64);
    let arg1_value = utf16(arg1);
    let arg2_number;
    let arg2_value;
    let arg2 = match arg2 {
        Arg2::None => None,
        Arg2::Value(v) => {
            arg2_value = v.map(|j| j.retain());
            arg2_value.as_ref().map(Json::as_ref)
        }
        Arg2::Number(n) => {
            arg2_number = Json::double(n);
            Some(arg2_number.as_ref())
        }
    };
    let arg3_value = arg3.map(Json::double);
    let result = kr_core::arkts::call_arkts_method(kr_core::arkts::ArkTSCall {
        method: kr_core::arkts::NativeMethod::from_raw(method),
        instance_id: Some(instance_id.as_ref()),
        args: [Some(tag.as_ref()), Some(arg1_value.as_ref()), arg2, arg3_value.as_ref().map(Json::as_ref), None],
        callback,
        callback_keep_alive: keep_alive,
        arg_prefers_raw_napi_value: false,
        return_node: true,
    });
    (result.node, result.content)
}

/// `KRRenderValue::Make(std::u16string)`.
fn utf16(text: &str) -> Json {
    Json::string_utf16(&text.encode_utf16().collect::<Vec<u16>>())
}

fn set_view_prop(base: &ViewBase, key: &str, value: Arg<'_>) {
    call_view_arkts(base, METHOD_SET_VIEW_PROP, key, Arg2::Value(value), None, None, false);
}

fn set_view_event(base: &ViewBase, key: &str) {
    call_view_arkts(base, METHOD_SET_VIEW_EVENT, key, Arg2::None, None, None, false);
}

fn call_view_method(base: &ViewBase, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
    call_view_arkts(base, METHOD_CALL_VIEW_METHOD, method, Arg2::Value(params), None, callback, false);
}

fn remove_view(base: &ViewBase) {
    call_view_arkts(base, METHOD_REMOVE_VIEW, "", Arg2::None, None, None, false);
}

/// `ToSetBaseProp`: the base props handler result, then background props
/// also go to ArkTS.
fn forward_base_prop(base: &ViewBase, key: &str, value: Arg<'_>, handled: bool) {
    if handled && (key == props::BACKGROUND_COLOR || key == props::BACKGROUND_IMAGE) {
        set_view_prop(base, key, value);
    }
}

/// `event_registry_` + `ark_node_` shared by both forwarders.
#[derive(Default)]
struct ForwardState {
    events: HashMap<String, RenderCallback>,
}

/// `KRForwardArkTSView`: a transparent STACK holding the ArkTS
/// `ComponentContent` node (`KRArkTSManager::CreateArkUINode`).
pub struct KRForwardArkTSView {
    base: ViewBase,
    state: Mutex<ForwardState>,
    ark_node: AtomicPtr<c_void>,
}

// The ArkTS node handle is a main-thread ArkUI handle.
unsafe impl Send for KRForwardArkTSView {}
unsafe impl Sync for KRForwardArkTSView {}

impl KRForwardArkTSView {
    /// A fresh view; use [`KRForwardArkTSView::create`] to wire the hooks.
    pub fn new() -> KRForwardArkTSView {
        KRForwardArkTSView {
            base: ViewBase::new(),
            state: Mutex::new(ForwardState::default()),
            ark_node: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Builds a `KRForwardArkTSView` wired to its `Arc`.
    pub fn create() -> Arc<KRForwardArkTSView> {
        let view = Arc::new(KRForwardArkTSView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRForwardArkTSView>`.
    pub fn of(view: &dyn View) -> Option<&KRForwardArkTSView> {
        (view as &dyn Any).downcast_ref::<KRForwardArkTSView>()
    }

    /// `SetProp`: every prop / event goes to ArkTS.
    fn forward_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        match event {
            Some(callback) => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).events.insert(key.to_owned(), callback);
                set_view_event(&self.base, key);
            }
            None => set_view_prop(&self.base, key, value),
        }
        true
    }
}

impl Default for KRForwardArkTSView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRForwardArkTSView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn reuse_enable(&self) -> bool {
        false
    }

    /// `DidInit`: create the logical view, stay transparent to hit testing
    /// so siblings still receive touches, stamp `NODE_ID`.
    fn did_init(&self) {
        call_view_arkts(&self.base, METHOD_CREATE_VIEW, &self.base.view_name(), Arg2::None, None, None, false);
        node::set_hit_test_mode(
            self.base.node(),
            kr_ffi::bindings::arkui::ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_TRANSPARENT,
        );
        if !self.base.node().is_null() {
            node::set_node_id(self.base.node(), &self.base.node_id());
        }
    }

    /// `OnDestroy`: remove the logical view and dispose the ArkTS node.
    fn on_destroy(&self) {
        remove_view(&self.base);
        let ark_node = self.ark_node.swap(ptr::null_mut(), Ordering::SeqCst);
        if !ark_node.is_null() {
            node::dispose_node_now(ark_node as Node);
        }
    }

    fn did_set_base_prop(&self, key: &str, value: Arg<'_>, handled: bool) {
        forward_base_prop(&self.base, key, value, handled);
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        self.forward_prop(key, value, event)
    }

    fn set_render_view_frame(&self, frame: &kr_core::view::Rect) {
        call_view_arkts(
            &self.base,
            METHOD_SET_VIEW_SIZE,
            "",
            Arg2::Number(frame.width as f64),
            Some(frame.height as f64),
            None,
            false,
        );
    }

    /// `DidMoveToParentView`: create the ArkTS node once; a re-parent
    /// (movableContent) keeps the existing `ComponentContent`.
    fn did_move_to_parent_view(&self) {
        if !self.ark_node.load(Ordering::SeqCst).is_null() {
            // Still notify ArkTS so it can resume state (e.g. video playback).
            call_view_arkts(&self.base, METHOD_DID_MOVE_TO_PARENT_VIEW, "", Arg2::None, None, None, false);
            return;
        }
        let Some(root) = self.base.root() else { return };
        if root.ui_context_handle().is_null() {
            return;
        }
        let (node, _) = call_view_arkts(
            &self.base,
            METHOD_CREATE_ARK_UI_NODE,
            &self.base.node_id(),
            Arg2::None,
            None,
            None,
            false,
        );
        if node.is_null() {
            return;
        }
        self.ark_node.store(node, Ordering::SeqCst);
        kr_core::node_registry::register(node as *mut c_void);
        node::add_child(self.base.node(), node as Node);
        call_view_arkts(&self.base, METHOD_DID_MOVE_TO_PARENT_VIEW, "", Arg2::None, None, None, false);
    }

    fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {
        let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).events.get(event_key).cloned();
        if let Some(callback) = callback {
            callback(data.map_or_else(Json::null, |d| d.retain()));
        }
    }

    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        call_view_method(&self.base, method, params, callback);
        true
    }

}

/// `KRForwardArkTSViewV2`: the view's node is the ArkTS-created node and
/// children attach to its `NodeContent`.
pub struct KRForwardArkTSViewV2 {
    base: ViewBase,
    state: Mutex<ForwardState>,
    ark_node: AtomicPtr<c_void>,
    node_content_handle: AtomicPtr<c_void>,
}

unsafe impl Send for KRForwardArkTSViewV2 {}
unsafe impl Sync for KRForwardArkTSViewV2 {}

impl KRForwardArkTSViewV2 {
    /// A fresh view; use [`KRForwardArkTSViewV2::create`] to wire the hooks.
    pub fn new() -> KRForwardArkTSViewV2 {
        KRForwardArkTSViewV2 {
            base: ViewBase::new(),
            state: Mutex::new(ForwardState::default()),
            ark_node: AtomicPtr::new(ptr::null_mut()),
            node_content_handle: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Builds a `KRForwardArkTSViewV2` wired to its `Arc`.
    pub fn create() -> Arc<KRForwardArkTSViewV2> {
        let view = Arc::new(KRForwardArkTSViewV2::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRForwardArkTSViewV2>`.
    pub fn of(view: &dyn View) -> Option<&KRForwardArkTSViewV2> {
        (view as &dyn Any).downcast_ref::<KRForwardArkTSViewV2>()
    }

    /// `SetProp`: events register; `frame` is serialized to
    /// `"x y w h isDefaultZero"`; everything else goes to ArkTS as is.
    fn forward_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        match event {
            Some(callback) => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).events.insert(key.to_owned(), callback);
                set_view_event(&self.base, key);
            }
            None if key == props::FRAME => {
                let frame = value.and_then(|v| v.string_bytes()).map(props::frame_from_bytes);
                let serialized = match frame {
                    Some(f) => serialize_frame(&f),
                    None => serialize_frame(&kr_core::view::Rect::default()),
                };
                let json = Json::string(&serialized);
                set_view_prop(&self.base, key, Some(json.as_ref()));
            }
            None => set_view_prop(&self.base, key, value),
        }
        true
    }
}

impl Default for KRForwardArkTSViewV2 {
    fn default() -> Self {
        Self::new()
    }
}

/// `snprintf("%.3f %.3f %.3f %.3f %d", x, y, w, h, isDefaultZero())`. The
/// C++ memcpy over a default `KRRect` leaves `isDefault_` true, so the flag
/// is always 1 here.
fn serialize_frame(frame: &kr_core::view::Rect) -> String {
    format!(
        "{:.3} {:.3} {:.3} {:.3} {}",
        frame.x, frame.y, frame.width, frame.height, true as i32
    )
}

impl ViewHooks for KRForwardArkTSViewV2 {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `CreateNode`: the ArkTS node (and its `NodeContent`).
    fn create_node(&self) -> Node {
        let Some(root) = self.base.root() else {
            return ptr::null_mut();
        };
        if root.ui_context_handle().is_null() {
            return ptr::null_mut();
        }
        call_view_arkts(&self.base, METHOD_CREATE_VIEW, &self.base.view_name(), Arg2::None, None, None, false);
        let (node, content) = call_view_arkts(
            &self.base,
            METHOD_CREATE_ARK_UI_NODE,
            &self.base.node_id(),
            Arg2::None,
            None,
            None,
            false,
        );
        if node.is_null() {
            return ptr::null_mut();
        }
        self.ark_node.store(node, Ordering::SeqCst);
        self.node_content_handle.store(content, Ordering::SeqCst);
        kr_core::node_registry::register(node as *mut c_void);
        node as Node
    }

    fn reuse_enable(&self) -> bool {
        false
    }

    /// `DestroyNode`: the node belongs to ArkTS; only drop the logical view.
    fn destroy_node(&self, node: Node) {
        remove_view(&self.base);
        kr_core::node_registry::register(node as *mut c_void);
        self.ark_node.store(ptr::null_mut(), Ordering::SeqCst);
    }

    fn did_set_base_prop(&self, key: &str, value: Arg<'_>, handled: bool) {
        forward_base_prop(&self.base, key, value, handled);
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        self.forward_prop(key, value, event)
    }

    fn set_render_view_frame(&self, frame: &kr_core::view::Rect) {
        if !self.ark_node.load(Ordering::SeqCst).is_null() {
            call_view_arkts(
                &self.base,
                METHOD_SET_VIEW_SIZE,
                "",
                Arg2::Number(frame.width as f64),
                Some(frame.height as f64),
                None,
                false,
            );
        }
    }

    fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {
        let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).events.get(event_key).cloned();
        if let Some(callback) = callback {
            callback(data.map_or_else(Json::null, |d| d.retain()));
        }
    }

    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        call_view_method(&self.base, method, params, callback);
        true
    }

    /// `InsertChildNode` adds children to the ArkTS `NodeContent`.
    fn content_handle(&self) -> *mut c_void {
        self.node_content_handle.load(Ordering::SeqCst)
    }

}

/// The standard `View` delegation shared by the forwarders (`to_set_prop`
/// differs: V2 skips the base props).
macro_rules! forward_view_impl {
    ($ty:ty, direct) => {
        forward_view_impl!($ty, 1);
    };
    ($ty:ty, base) => {
        forward_view_impl!($ty, 0);
    };
    ($ty:ty, $direct:literal) => {
        impl View for $ty {
            fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {
                self.base.fire_view_event_from_ark_ts(event_key, data);
            }
            fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
                if $direct == 1 {
                    // `ToSetProp` calls `SetProp` directly: no base props, no base events.
                    ViewHooks::set_prop(self, key, value, event);
                } else {
                    // The base props run first (background props also go to ArkTS).
                    self.base.to_set_prop(key, value, event)
                }
            }
            fn set_root_view(&self, root: RootPtr, instance_id: &str) {
                self.base.set_root(root, instance_id);
            }
            fn set_view_name(&self, name: &str) {
                self.base.set_view_name(name);
            }
            fn view_name(&self) -> String {
                self.base.view_name()
            }
            fn set_view_tag(&self, tag: i32) {
                self.base.set_view_tag(tag);
            }
            fn view_tag(&self) -> i32 {
                self.base.view_tag()
            }
            fn instance_id(&self) -> String {
                self.base.instance_id()
            }
            fn to_init(&self) {
                self.base.to_init();
            }
            fn to_destroy(&self) {
                self.base.to_destroy();
            }
            fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
                self.base.to_insert_sub_render_view(child, index);
            }
            fn to_remove_from_super_view(&self) {
                self.base.to_remove_from_super_view();
            }
            fn to_reuse(&self) {
                self.base.to_reuse();
            }
            fn can_reuse(&self) -> bool {
                self.base.can_reuse()
            }
            fn set_event_sync(&self, event: &str, sync: bool) {
                if let Some(hooks) = self.base.hooks() {
                    hooks.set_event_sync(event, sync);
                }
            }
            fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>) {
                self.base.set_shadow(shadow);
            }
            fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
                self.base.call_method(method, params, callback);
            }
            fn on_status_bar_clicked(&self) {
                if let Some(hooks) = self.base.hooks() {
                    hooks.on_status_bar_clicked();
                }
            }
            fn node(&self) -> usize {
                self.base.node() as usize
            }
            fn base(&self) -> Option<&dyn Any> {
                Some(&self.base)
            }
            fn parent_view(&self) -> Option<Arc<dyn View>> {
                self.base.parent_view()
            }
        }
    };
}

forward_view_impl!(KRForwardArkTSViewV2, direct);
forward_view_impl!(KRForwardArkTSView, base);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_serializes_like_snprintf() {
        let frame = kr_core::view::Rect::new(1.0, 2.5, 30.0, 40.25);
        assert_eq!(serialize_frame(&frame), "1.000 2.500 30.000 40.250 1");
    }

    #[test]
    fn events_fire_only_when_registered() {
        let view = KRForwardArkTSView::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c = counter.clone();
        let callback: RenderCallback = Arc::new(move |_data: Json| {
            c.fetch_add(1, Ordering::SeqCst);
        });
        let mut state = view.state.lock().unwrap_or_else(|p| p.into_inner());
        state.events.insert("onPlay".to_owned(), callback);
        drop(state);
        ViewHooks::fire_view_event_from_ark_ts(&view, "onPlay", None);
        ViewHooks::fire_view_event_from_ark_ts(&view, "onPause", None);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }
}
