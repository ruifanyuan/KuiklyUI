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

//! Port of `expand/components/view/KRView.{h,cpp}` and `SuperTouchHandler`:
//! the concrete `KRView` (props `touchDown` / `touchMove` / `touchUp`,
//! `superTouch`, `preventTouch`, hit test modes, text selection with
//! handles) and the super touch coordinator shared with scrollers.

use std::any::Any;
use std::collections::HashSet;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::Shadow;
use kr_core::scheduler::input_first_gate::{self, SessionType};
use kr_core::value::{to_int, to_string, Arg};
use kr_core::view::{Point, Rect, ScrollObserver, SuperTouch, View};
use kr_ffi::bindings::arkui::*;
use kr_json::Json;

use crate::events::gesture::{GestureEventData, TOUCH_CANCEL, TOUCH_DOWN, TOUCH_MOVE, TOUCH_UP};
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const TOUCH_DOWN_PROP: &str = "touchDown";
const TOUCH_MOVE_PROP: &str = "touchMove";
const TOUCH_UP_PROP: &str = "touchUp";
const TOUCH_CANCEL_PROP: &str = "touchCancel";
const PREVENT_TOUCH: &str = "preventTouch";
const SUPER_TOUCH: &str = "superTouch";
const HIT_TEST_MODE_OHOS: &str = "hit-test-ohos";
const STOP_PROPAGATION: &str = "stop-propagation-ohos";
const TEXT_SELECTABLE: &str = "selectable";
const TEXT_SELECT_START: &str = "selectStart";
const TEXT_SELECT_END: &str = "selectEnd";
const TEXT_SELECT_CHANGE: &str = "selectChange";
const TEXT_SELECT_CANCEL: &str = "selectCancel";

const METHOD_CREATE_SELECTION: &str = "createSelection";
const METHOD_GET_SELECTION: &str = "getSelection";
const METHOD_CLEAR_SELECTION: &str = "clearSelection";
const METHOD_CREATE_SELECTION_ALL: &str = "createSelectionAll";

/// `KRTextSelectionType` (core): 0 normal, 1 all.
pub const TEXT_SELECTION_TYPE_ALL: i32 = 1;
const SELECTION_CURSOR_WIDTH: f32 = 2.0;
type Views = Vec<Arc<dyn View>>;
const NS_PER_MS: i64 = 1_000_000;
const CHANGED_POINTER_ID_API_LEVEL: u32 = 15;

/// `SuperTouchHandler`: coordinates touch between a `superTouch` view and
/// its native scroller descendants (recognizers enabled / disabled, cancel
/// state, stop-propagation flags per action).
pub struct SuperTouchHandler {
    recognizers: Mutex<HashSet<usize>>,
    prevent_touch: AtomicBool,
    native_touch_consumer: Mutex<usize>,
    canceled: AtomicBool,
    stop_down: AtomicBool,
    stop_move: AtomicBool,
    stop_up: AtomicBool,
    stop_cancel: AtomicBool,
}

impl Default for SuperTouchHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl SuperTouchHandler {
    pub fn new() -> SuperTouchHandler {
        SuperTouchHandler {
            recognizers: Mutex::new(HashSet::new()),
            prevent_touch: AtomicBool::new(false),
            native_touch_consumer: Mutex::new(0),
            canceled: AtomicBool::new(false),
            stop_down: AtomicBool::new(false),
            stop_move: AtomicBool::new(false),
            stop_up: AtomicBool::new(false),
            stop_cancel: AtomicBool::new(false),
        }
    }

    pub fn set_prevent_touch(&self, prevent: bool) {
        if self.prevent_touch.swap(prevent, Ordering::SeqCst) == prevent {
            return;
        }
        for recognizer in self.recognizers.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            set_recognizer_enabled(*recognizer, !prevent);
        }
    }

    pub fn is_prevent_touch(&self) -> bool {
        self.prevent_touch.load(Ordering::SeqCst)
    }

    /// The scroller currently consuming the touch (an adapter handle).
    pub fn set_native_touch_consumer(&self, consumer: usize) {
        *self.native_touch_consumer.lock().unwrap_or_else(|p| p.into_inner()) = consumer;
    }

    pub fn clear_native_touch_consumer(&self, consumer: usize) {
        let mut current = self.native_touch_consumer.lock().unwrap_or_else(|p| p.into_inner());
        if *current == consumer {
            *current = 0;
        }
    }

    pub fn native_touch_consumer(&self) -> usize {
        *self.native_touch_consumer.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn collect_gesture_recognizer(&self, recognizer: *mut ArkUI_GestureRecognizer) {
        let key = recognizer as usize;
        let inserted = self.recognizers.lock().unwrap_or_else(|p| p.into_inner()).insert(key);
        if !inserted {
            return;
        }
        // The dispose notification is a plain C callback without user data
        // in this build (SuperTouchHandler.cpp passes `this`); we rely on
        // the recognizer set being cleared with the handler instead.
        if self.prevent_touch.load(Ordering::SeqCst) {
            set_recognizer_enabled(key, false);
        }
    }

    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::SeqCst)
    }

    pub fn process_cancel(&self) -> bool {
        if !self.canceled.load(Ordering::SeqCst) && self.native_touch_consumer() != 0 {
            self.canceled.store(true, Ordering::SeqCst);
            return true;
        }
        false
    }

    pub fn reset_cancel(&self) {
        self.canceled.store(false, Ordering::SeqCst);
    }
}

// The consumer handle is an opaque main-thread C++ pointer.
unsafe impl Send for SuperTouchHandler {}
unsafe impl Sync for SuperTouchHandler {}

impl SuperTouch for SuperTouchHandler {
    fn set_prevent_touch(&self, prevent: bool) {
        SuperTouchHandler::set_prevent_touch(self, prevent)
    }

    fn is_prevent_touch(&self) -> bool {
        SuperTouchHandler::is_prevent_touch(self)
    }

    fn set_native_touch_consumer(&self, consumer: usize) {
        SuperTouchHandler::set_native_touch_consumer(self, consumer)
    }

    fn clear_native_touch_consumer(&self, consumer: usize) {
        SuperTouchHandler::clear_native_touch_consumer(self, consumer)
    }

    fn collect_gesture_recognizer(&self, recognizer: usize) {
        SuperTouchHandler::collect_gesture_recognizer(self, recognizer as *mut ArkUI_GestureRecognizer)
    }

    fn is_canceled(&self) -> bool {
        SuperTouchHandler::is_canceled(self)
    }

    fn process_cancel(&self) -> bool {
        SuperTouchHandler::process_cancel(self)
    }

    fn reset_cancel(&self) {
        SuperTouchHandler::reset_cancel(self)
    }

    fn get_stop_propagation(&self, action: i32) -> bool {
        match action {
            TOUCH_DOWN => self.stop_down.load(Ordering::SeqCst),
            TOUCH_MOVE => self.stop_move.load(Ordering::SeqCst),
            TOUCH_UP => self.stop_up.load(Ordering::SeqCst),
            TOUCH_CANCEL => self.stop_cancel.load(Ordering::SeqCst),
            _ => false,
        }
    }

    fn set_stop_propagation(&self, action: i32, value: bool) {
        match action {
            TOUCH_DOWN => self.stop_down.store(value, Ordering::SeqCst),
            TOUCH_MOVE => self.stop_move.store(value, Ordering::SeqCst),
            TOUCH_UP => self.stop_up.store(value, Ordering::SeqCst),
            TOUCH_CANCEL => self.stop_cancel.store(value, Ordering::SeqCst),
            _ => {}
        }
    }
}

fn set_recognizer_enabled(recognizer: usize, enabled: bool) {
    // SAFETY: the recognizer was collected from a live interrupter event.
    unsafe { OH_ArkUI_SetGestureRecognizerEnabled(recognizer as *mut ArkUI_GestureRecognizer, enabled) };
}

/// `SuperTouchType`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SuperTouchType {
    Unknown,
    None,
    SelfOwner,
    Parent,
}

/// `SelectableOption`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectableOption {
    Inherit = 0,
    Enable = 1,
    Disable = 2,
}

#[derive(Default, Clone, Copy)]
struct HandleNodes {
    wrapper: Node,
    head: Node,
    body: Node,
    recognizer: *mut ArkUI_GestureRecognizer,
}

#[derive(Default, Clone, Copy)]
struct SelectionInfo {
    start: Rect,
    end: Rect,
    visible: bool,
    panning_start_point_in_window: Point,
    panning_selection_point_when_start: Point,
    is_panning: bool,
    selection_points: [Point; 2],
    handles: [HandleNodes; 2],
    sent_start_event: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectionEvent {
    Start,
    Change,
    End,
    Cancel,
}

struct KRViewState {
    touch_down: Option<RenderCallback>,
    touch_move: Option<RenderCallback>,
    touch_up: Option<RenderCallback>,
    /// Whether `touchMove` was registered as a sync event.
    touch_move_sync: bool,
    touch_session_active: bool,
    active_touch_pointers: i32,
    register_touch_event: bool,
    using_target_hit_test_mode: Option<bool>,
    target_hit_test_mode: ArkUI_HitTestMode,
    super_touch_handler: Option<Arc<SuperTouchHandler>>,
    parent_super_touch_handler: Option<Arc<dyn SuperTouch>>,
    super_touch_type: SuperTouchType,
    stop_propagation: bool,
    selectable: SelectableOption,
    select_start: Option<RenderCallback>,
    select_end: Option<RenderCallback>,
    select_change: Option<RenderCallback>,
    select_cancel: Option<RenderCallback>,
    selection: SelectionInfo,
    last_selected_text_views: Vec<Arc<dyn View>>,
    observing_scroll_views: Vec<(Arc<dyn View>, Arc<dyn ScrollObserver>)>,
}

impl Default for KRViewState {
    fn default() -> Self {
        KRViewState {
            touch_down: None,
            touch_move: None,
            touch_up: None,
            touch_move_sync: false,
            touch_session_active: false,
            active_touch_pointers: 0,
            register_touch_event: false,
            using_target_hit_test_mode: None,
            target_hit_test_mode: ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_DEFAULT,
            super_touch_handler: None,
            parent_super_touch_handler: None,
            super_touch_type: SuperTouchType::Unknown,
            stop_propagation: false,
            selectable: SelectableOption::Enable,
            select_start: None,
            select_end: None,
            select_change: None,
            select_cancel: None,
            selection: SelectionInfo::default(),
            last_selected_text_views: Vec::new(),
            observing_scroll_views: Vec::new(),
        }
    }
}

/// `KRView`: the common container component.
// Selection handles and touch state hold main-thread ArkUI handles.
unsafe impl Send for KRView {}
unsafe impl Sync for KRView {}

#[derive(Default)]
pub struct KRView {
    base: ViewBase,
    state: Mutex<KRViewState>,
    scroll_observer: OnceLock<Arc<dyn ScrollObserver>>,
}

/// `KRViewInternalScrollViewObserver`.
struct InternalScrollObserver {
    view: Option<Weak<dyn View>>,
}

impl ScrollObserver for InternalScrollObserver {
    fn on_did_scroll(&self, _offset_x: f32, _offset_y: f32) {
        if let Some(view) = self.view.as_ref().and_then(Weak::upgrade) {
            if let Some(kr_view) = KRView::of(view.as_ref()) {
                kr_view.calculate_handle_frames_and_do_update(false);
            }
        }
    }
}

impl KRView {
    /// A fresh KRView; use [`KRView::create`] to wire the Arc hooks.
    pub fn new() -> KRView {
        KRView {
            base: ViewBase::new(),
            state: Mutex::new(KRViewState::default()),
            scroll_observer: OnceLock::new(),
        }
    }

    /// Builds a `KRView` wired to its `Arc` (hooks need a weak self).
    pub fn create() -> Arc<KRView> {
        let view = Arc::new(KRView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRView>`.
    pub fn of(view: &dyn View) -> Option<&KRView> {
        (view as &dyn Any).downcast_ref::<KRView>()
    }

    /// `GetSuperTouchHandler`.
    pub fn super_touch_handler(&self) -> Option<Arc<SuperTouchHandler>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).super_touch_handler.clone()
    }

    /// `IsSelectable`.
    pub fn is_selectable(&self) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).selectable != SelectableOption::Disable
    }

    /// `HasTouchEvent`.
    fn has_touch_event(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.touch_up.is_some() || state.touch_down.is_some() || state.touch_move.is_some()
    }

    fn ensure_register_touch_event(&self) {
        let register = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.register_touch_event {
                false
            } else {
                state.register_touch_event = true;
                true
            }
        };
        if register {
            self.base.register_event(ArkUI_NodeEventType_NODE_TOUCH_EVENT);
        }
    }

    /// `UpdateHitTestMode`: without listeners the view is transparent to
    /// hit testing so children receive touches.
    fn update_hit_test_mode(&self, use_target: bool) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.using_target_hit_test_mode == Some(use_target) {
                false
            } else {
                state.using_target_hit_test_mode = Some(use_target);
                true
            }
        };
        if changed {
            let mode = if use_target {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).target_hit_test_mode
            } else {
                ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_NONE
            };
            node::set_hit_test_mode(self.base.node(), mode);
        }
    }

    /// `SetTargetHitTestMode`.
    fn set_target_hit_test_mode(&self, mode: &str) -> bool {
        let mode = match mode {
            "block" => ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_BLOCK,
            "none" => ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_NONE,
            "transparent" => ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_TRANSPARENT,
            _ => ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_DEFAULT,
        };
        self.state.lock().unwrap_or_else(|p| p.into_inner()).target_hit_test_mode = mode;
        true
    }

    // ---- touch ----

    /// `ProcessTouchEvent`.
    fn process_touch_event(&self, event: *mut ArkUI_NodeEvent) {
        // SAFETY: the event is live for the callback.
        let input = unsafe { OH_ArkUI_NodeEvent_GetInputEvent(event) };
        self.try_fire_super_touch_cancel(input);
        // SAFETY: as above.
        let action = unsafe { OH_ArkUI_UIInputEvent_GetAction(input) };
        self.update_touch_session(input, action);
        self.ensure_super_touch_type();
        if self.super_touch_type() == SuperTouchType::Parent {
            let parent = self.parent_super_touch_handler();
            if parent.is_some_and(|p| p.get_stop_propagation(action)) {
                return;
            }
        }
        // Callbacks may detach ancestors; remember them to decrement their
        // touch counts afterwards.
        let mut ancestors: Vec<Arc<dyn View>> = Vec::new();
        if action == TOUCH_UP || action == TOUCH_CANCEL {
            let mut parent = self.base.parent_view();
            while let Some(view) = parent {
                let next = view.parent_view();
                if KRView::of(view.as_ref()).is_some() {
                    ancestors.push(view);
                }
                parent = next;
            }
        }
        let handled = match action {
            TOUCH_DOWN => self.fire_touch(|s| s.touch_down.clone(), input, TOUCH_DOWN_PROP),
            TOUCH_MOVE => self.fire_touch(|s| s.touch_move.clone(), input, TOUCH_MOVE_PROP),
            TOUCH_UP => self.fire_touch(|s| s.touch_up.clone(), input, TOUCH_UP_PROP),
            TOUCH_CANCEL => self.fire_touch(|s| s.touch_up.clone(), input, TOUCH_CANCEL_PROP),
            _ => false,
        };
        let ty = self.super_touch_type();
        if ty == SuperTouchType::SelfOwner {
            let mut should_stop = handled;
            if let Some(handler) = self.super_touch_handler() {
                if handler.get_stop_propagation(action) {
                    should_stop = true;
                    handler.set_stop_propagation(action, false);
                }
            }
            if should_stop {
                self.stop_touch_propagation(event, action, &ancestors);
            }
        } else if handled {
            match ty {
                SuperTouchType::Parent => {
                    if let Some(parent) = self.parent_super_touch_handler() {
                        parent.set_stop_propagation(action, true);
                    }
                }
                SuperTouchType::None => self.stop_touch_propagation(event, action, &ancestors),
                _ => {}
            }
        }
    }

    fn fire_touch(&self, pick: impl Fn(&KRViewState) -> Option<RenderCallback>, input: *mut ArkUI_UIInputEvent, action: &str) -> bool {
        let callback = pick(&self.state.lock().unwrap_or_else(|p| p.into_inner()));
        let Some(callback) = callback else { return false };
        let params = self.generate_base_params_with_touch(input, action);
        callback(params);
        true
    }

    /// `TryFireSuperTouchCancelEvent`.
    fn try_fire_super_touch_cancel(&self, input: *mut ArkUI_UIInputEvent) -> bool {
        let Some(handler) = self.super_touch_handler() else { return false };
        // SAFETY: the input event is live for the callback.
        let (action, pointers) = unsafe { (OH_ArkUI_UIInputEvent_GetAction(input), OH_ArkUI_PointerEvent_GetPointerCount(input)) };
        if action == TOUCH_DOWN && pointers == 1 {
            handler.reset_cancel();
            return false;
        }
        let canceled = handler.is_canceled() || handler.process_cancel();
        if (action == TOUCH_UP && pointers == 1) || action == TOUCH_CANCEL {
            handler.reset_cancel();
        }
        canceled
    }

    fn super_touch_type(&self) -> SuperTouchType {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).super_touch_type
    }

    fn parent_super_touch_handler(&self) -> Option<Arc<dyn SuperTouch>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).parent_super_touch_handler.clone()
    }

    /// `EnsureSuperTouchType`: SELF with a handler, PARENT with an ancestor
    /// handler, otherwise NONE.
    fn ensure_super_touch_type(&self) {
        let current = self.super_touch_type();
        if current != SuperTouchType::Unknown {
            return;
        }
        let mut next = SuperTouchType::Unknown;
        if self.super_touch_handler().is_some() {
            next = SuperTouchType::SelfOwner;
        } else {
            let mut parent = self.base.parent_view();
            while let Some(view) = parent {
                let handler = view.super_touch();
                if let Some(handler) = handler {
                    self.state.lock().unwrap_or_else(|p| p.into_inner()).parent_super_touch_handler = Some(handler);
                    next = SuperTouchType::Parent;
                    break;
                }
                parent = view.parent_view();
            }
        }
        if next == SuperTouchType::Unknown {
            next = SuperTouchType::None;
        }
        self.state.lock().unwrap_or_else(|p| p.into_inner()).super_touch_type = next;
    }

    /// `UpdateTouchSession`: the input gate sees a sync `touchMove` session
    /// from the first finger down to the last finger up.
    fn update_touch_session(&self, input: *mut ArkUI_UIInputEvent, action: i32) {
        let (sync_move, has_move) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.touch_move_sync, state.touch_move.is_some())
        };
        let owner = self as *const KRView as *const c_void;
        if action == TOUCH_DOWN {
            // SAFETY: `input` is live for the callback.
            let pointers = unsafe { OH_ArkUI_PointerEvent_GetPointerCount(input) as i32 };
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.active_touch_pointers > 0 && pointers == 1 {
                // The previous gesture's UP / CANCEL never arrived.
                state.active_touch_pointers = 0;
                drop(state);
                self.end_touch_session();
                state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            }
            let before = state.active_touch_pointers;
            state.active_touch_pointers += 1;
            let start = before == 0 && has_move && sync_move;
            if start {
                state.touch_session_active = true;
            }
            drop(state);
            if start {
                input_first_gate::gate().begin_session(owner, SessionType::Touch);
            }
        } else if action == TOUCH_UP {
            let (ended, _) = self.decrement_touch_pointers();
            if ended {
                self.end_touch_session();
            }
        } else if action == TOUCH_CANCEL {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).active_touch_pointers = 0;
            self.end_touch_session();
        }
    }

    fn decrement_touch_pointers(&self) -> (bool, ()) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.active_touch_pointers > 0 {
            state.active_touch_pointers -= 1;
        }
        (state.active_touch_pointers == 0, ())
    }

    /// `EndTouchSession`.
    fn end_touch_session(&self) {
        let active = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut state.touch_session_active, false)
        };
        if active {
            input_first_gate::gate().end_session(self as *const KRView as *const c_void, SessionType::Touch);
        }
    }

    /// `StopTouchPropagation`.
    fn stop_touch_propagation(&self, event: *mut ArkUI_NodeEvent, action: i32, ancestors: &[Arc<dyn View>]) {
        if action == TOUCH_UP || action == TOUCH_CANCEL {
            for ancestor in ancestors {
                ancestor.apply_touch_end_from_descendant(action);
            }
        }
        // SAFETY: the event is live for the callback.
        unsafe {
            let input = OH_ArkUI_NodeEvent_GetInputEvent(event);
            if !input.is_null() {
                OH_ArkUI_PointerEvent_SetStopPropagation(input, true);
            }
        }
    }

    /// `ApplyTouchEndFromDescendant`.
    fn apply_touch_end_from_descendant(&self, action: i32) {
        if action == TOUCH_UP {
            let (ended, _) = self.decrement_touch_pointers();
            if ended {
                self.end_touch_session();
            }
        } else if action == TOUCH_CANCEL {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).active_touch_pointers = 0;
            self.end_touch_session();
        }
    }

    /// `ReleaseInputSessions`.
    fn release_input_sessions(&self) {
        let active = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.active_touch_pointers = 0;
            std::mem::replace(&mut state.touch_session_active, false)
        };
        if active {
            input_first_gate::gate().release_sessions(self as *const KRView as *const c_void);
        }
    }

    /// `GenerateBaseParamsWithTouch`: first touch map + `touches`, `action`,
    /// `timestamp`, optional `consumed`.
    fn generate_base_params_with_touch(&self, input: *mut ArkUI_UIInputEvent, action: &str) -> Json {
        let empty = Json::null();
        if input.is_null() {
            return empty;
        }
        // SAFETY: `input` is live for the callback.
        let pointer_count = unsafe { OH_ArkUI_PointerEvent_GetPointerCount(input) as i32 };
        if pointer_count <= 0 {
            return empty;
        }
        // SAFETY: as above.
        let action_type = unsafe { OH_ArkUI_UIInputEvent_GetAction(input) };
        let is_cancel = action == TOUCH_CANCEL_PROP || action_type == TOUCH_CANCEL;
        let changed_index = if !is_cancel && action_type == TOUCH_UP {
            find_changed_pointer_index(input, pointer_count)
        } else {
            -1
        };
        let pressed = resolve_pressed_states(is_cancel, action_type, pointer_count, changed_index);
        let container = self.base.root().map_or(Point::default(), |r| r.root_node_position_in_window());
        // `Json` objects are reference-counted handles: a map put into two
        // places is shared, not copied. The first touch map and the
        // `touches` entry for it are therefore built as two objects, like
        // the C++ `KRRenderValueMap` copies.
        let mut fill_touch = |touch: &mut Json, i: i32| {
            // SAFETY: `input` is live; `i` is within the pointer count.
            let (x, y, wx, wy, pointer_id, _time) = unsafe {
                (
                    OH_ArkUI_PointerEvent_GetXByIndex(input, i as u32),
                    OH_ArkUI_PointerEvent_GetYByIndex(input, i as u32),
                    OH_ArkUI_PointerEvent_GetWindowXByIndex(input, i as u32),
                    OH_ArkUI_PointerEvent_GetWindowYByIndex(input, i as u32),
                    OH_ArkUI_PointerEvent_GetPointerId(input, i as u32),
                    OH_ArkUI_UIInputEvent_GetEventTime(input),
                )
            };
            touch.object_put("x", &Json::float(x));
            touch.object_put("y", &Json::float(y));
            touch.object_put("pageX", &Json::float(wx - container.x));
            touch.object_put("pageY", &Json::float(wy - container.y));
            touch.object_put("pointerId", &Json::int(pointer_id as i64));
            if let Some(pressed) = &pressed {
                touch.object_put("pressed", &Json::bool_(pressed[i as usize]));
            }
        };
        let mut first_touch = Json::object();
        fill_touch(&mut first_touch, 0);
        // `touches` holds every pointer, the first one included.
        let mut all = Json::array();
        for i in 0..pointer_count {
            let mut touch = Json::object();
            fill_touch(&mut touch, i);
            all.array_append(&touch);
        }
        first_touch.object_put("touches", &all);
        first_touch.object_put("action", &Json::string(action));
        first_touch.object_put("timestamp", &Json::int(time_value(input) / NS_PER_MS));
        if let Some(handler) = self.super_touch_handler() {
            first_touch.object_put("consumed", &Json::int(handler.is_canceled() as i64));
        }
        first_touch
    }

    // ---- text selection ----

    /// `CalculateHandleFramesAndDoUpdate`.
    fn calculate_handle_frames_and_do_update(&self, from_user: bool) {
        let (text_views, scroll_views) = self.selected_text_and_scroll_views();
        if text_views.is_empty() {
            if from_user && self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.sent_start_event {
                // A user selection that hits nothing ends the active session.
                self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.sent_start_event = false;
                self.fire_selection_event(SelectionEvent::Cancel);
            }
            return;
        }
        let selected_set: Vec<Arc<dyn View>> = text_views.clone();
        let last = self.state.lock().unwrap_or_else(|p| p.into_inner()).last_selected_text_views.clone();
        for item in last {
            if !selected_set.iter().any(|v| Arc::ptr_eq(v, &item)) {
                item.clear_selection();
            }
        }
        // Register scroll observers on the selected scrollers (ledger based).
        let observer = self.scroll_observer().clone();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.observing_scroll_views.retain(|(v, _)| Arc::strong_count(v) > 0);
            for scroll_view in &scroll_views {
                if !scroll_view.is_scroll_view() {
                    continue;
                }
                if scroll_view.add_scroll_observer(observer.clone())
                    && !state.observing_scroll_views.iter().any(|(v, _)| Arc::ptr_eq(v, scroll_view))
                {
                    state.observing_scroll_views.push((scroll_view.clone(), observer.clone()));
                }
            }
            state.last_selected_text_views = selected_set;
        }
        let (first_rects, last_rects) = (text_views[0].selection_rects(), text_views[text_views.len() - 1].selection_rects());
        let (Some(first_rects), Some(last_rects)) = (first_rects, last_rects) else { return };
        let node = self.base.node();
        let first_origin = node::point_to_ancestor(first_rects.first.origin(), text_views[0].node() as Node, node);
        let last_origin = node::point_to_ancestor(last_rects.last.origin(), text_views[text_views.len() - 1].node() as Node, node);
        let first = Rect::new(first_origin.x, first_origin.y, first_rects.first.width, first_rects.first.height);
        let last = Rect::new(last_origin.x, last_origin.y, last_rects.last.width, last_rects.last.height);
        let rect_changed = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let s = &mut state.selection;
            let (old_start, old_end) = (s.start, s.end);
            s.start = Rect::new(first.x, first.y, SELECTION_CURSOR_WIDTH, first.height);
            s.end = Rect::new(last.x + last.width, last.y, SELECTION_CURSOR_WIDTH, last.height);
            s.selection_points = [
                Point::new(s.start.x + first_rects.first_char_width / 2.0, s.start.y + s.start.height / 2.0),
                Point::new(s.end.x - last_rects.last_char_width / 2.0, s.end.y + s.end.height / 2.0),
            ];
            s.start != old_start || s.end != old_end
        };
        let sent_start = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.sent_start_event;
        if !sent_start {
            self.fire_selection_event(SelectionEvent::Start);
            self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.sent_start_event = true;
        } else if from_user {
            // Re-creating a selection only re-fires START when it moved.
            if rect_changed {
                self.fire_selection_event(SelectionEvent::Start);
            }
        } else {
            self.fire_selection_event(SelectionEvent::Change);
        }
        self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.visible = true;
        self.update_selection_handles();
    }

    /// `CreateSelection`.
    fn create_selection(&self, p0: Point, p1: Point, ty: i32, from_user: bool) {
        let self_view = self.base.self_view();
        if let Some(me) = self_view {
            self.update_selection(me.as_ref(), p0, p1, ty);
        }
        self.calculate_handle_frames_and_do_update(from_user);
    }

    fn scroll_observer(&self) -> Arc<dyn ScrollObserver> {
        self.scroll_observer
            .get_or_init(|| {
                let weak = self.base.self_weak();
                Arc::new(InternalScrollObserver { view: weak }) as Arc<dyn ScrollObserver>
            })
            .clone()
    }

    /// `UpdateSelection`: recursive hit test against the selection rect.
    fn update_selection(&self, ancestor: &dyn View, p1: Point, p2: Point, ty: i32) -> bool {
        if !self.is_selectable() {
            return false;
        }
        let (frame, selection_frame) = self.selection_frame_in_ancestor(ancestor, p1, p2);
        let has_intersection = if selection_frame.is_valid() {
            selection_frame.is_intersect(&frame)
        } else {
            let reverse = Rect::new(
                p1.x.min(p2.x),
                p1.y.min(p2.y),
                (p1.x - p2.x).abs(),
                (p1.y - p2.y).abs(),
            );
            reverse.is_intersect(&frame)
        };
        let mut selected = false;
        if has_intersection {
            for child in self.children() {
                selected |= child.update_selection(ancestor, p1, p2, ty);
            }
        }
        self.base.set_selected(selected);
        selected
    }

    /// Direct children in node order (the `sub_render_views_` of C++).
    fn children(&self) -> Vec<Arc<dyn View>> {
        let node = self.base.node();
        let count = node::total_child_count(node);
        let root = self.base.root();
        let mut children = Vec::new();
        for i in 0..count {
            let child = node::child_at(node, i as i32);
            if let Some(view) = root.as_ref().and_then(|r| r.get_view_by_node(child as usize)) {
                children.push(view);
            }
        }
        children
    }

    /// `GetSelectionFrameInAncestorCoordinate`.
    fn selection_frame_in_ancestor(&self, ancestor: &dyn View, p1: Point, p2: Point) -> (Rect, Rect) {
        let (first, second) = if p1.y > p2.y { (p2, p1) } else { (p1, p2) };
        let mut frame = self.base.frame();
        let origin = node::point_to_ancestor(Point::default(), self.base.node(), ancestor.node() as Node);
        frame.x = origin.x;
        frame.y = origin.y;
        let mut first = first;
        let mut second = second;
        if first.y < frame.y {
            first = frame.origin();
        }
        if second.y > frame.y + frame.height {
            second = Point::new(frame.x + frame.width, frame.y + frame.height);
        }
        (frame, Rect::from_points(first, second))
    }

    /// `GetSelectedTextAndScrollViews`: selected text / scroll views under
    /// this view, in document order.
    fn selected_text_and_scroll_views(&self) -> (Views, Views) {
        let mut text_views = Vec::new();
        let mut scroll_views = Vec::new();
        self.collect_selected(&mut text_views, &mut scroll_views);
        (text_views, scroll_views)
    }

    fn collect_selected(&self, text_views: &mut Views, scroll_views: &mut Views) {
        for child in self.children() {
            if !child.is_selected() {
                continue;
            }
            if child.is_text_view() {
                text_views.push(child.clone());
            } else if child.is_scroll_view() {
                scroll_views.push(child.clone());
            }
            if !child.is_text_view() {
                if let Some(kr_view) = KRView::of(child.as_ref()) {
                    kr_view.collect_selected(text_views, scroll_views);
                } else if let Some(hooks) = ViewBase::of(child.as_ref()).and_then(|b| b.hooks()) {
                    // Views built on `KRView` (hover / mask / modal) descend
                    // through their own `KRView`.
                    hooks.collect_selected(text_views, scroll_views);
                }
            }
        }
    }

    /// `HandleCreateSelection`.
    fn handle_create_selection(&self, params: Arg<'_>) {
        let Some(parsed) = params.and_then(|v| v.parsed()) else { return };
        const INVALID: f64 = -10000.0;
        let x = parsed.as_ref().get("x").map(|v| v.to_double(INVALID)).unwrap_or(INVALID);
        let y = parsed.as_ref().get("y").map(|v| v.to_double(INVALID)).unwrap_or(INVALID);
        let ty = parsed.as_ref().get("type").map(|v| v.to_double(INVALID)).unwrap_or(INVALID);
        if x != INVALID && y != INVALID && ty != INVALID {
            self.create_selection(Point::new(x as f32, y as f32), Point::new(x as f32, y as f32), ty as i32, true);
        }
    }

    /// `HandleGetSelection`: `{preContent, content, postContent}`.
    fn handle_get_selection(&self, callback: RenderCallback) {
        let text_views: Vec<Arc<dyn View>> = self
            .sub_text_nodes()
            .into_iter()
            .filter(|v| {
                self.state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .last_selected_text_views
                    .iter()
                    .any(|s| Arc::ptr_eq(s, v))
            })
            .collect();
        let all = self.sub_text_nodes();
        let mut pre_content: Vec<Json> = Vec::new();
        let mut content: Vec<Json> = Vec::new();
        let mut post_content: Vec<Json> = Vec::new();
        let mut pre_inserted = false;
        let mut post_inserted = false;
        // Neighbours of the selected range (first unselected before / after).
        let first_index = all.iter().position(|v| text_views.first().is_some_and(|t| Arc::ptr_eq(t, v)));
        let last_index = all.iter().rposition(|v| text_views.last().is_some_and(|t| Arc::ptr_eq(t, v)));
        if let Some(pre) = first_index.and_then(|i| i.checked_sub(1)).and_then(|i| all.get(i)) {
            if let Some(text) = pre.text_content().filter(|t| !t.is_empty()) {
                pre_content.push(Json::string_utf16(&text.encode_utf16().collect::<Vec<u16>>()));
            }
        }
        if let Some(post) = last_index.and_then(|i| i.checked_add(1)).and_then(|i| all.get(i)) {
            if let Some(text) = post.text_content().filter(|t| !t.is_empty()) {
                post_content.push(Json::string_utf16(&text.encode_utf16().collect::<Vec<u16>>()));
            }
        }
        for item in &text_views {
            if let Some((selected, pre, post)) = item.selected_content() {
                content.push(Json::string_utf16(&selected.encode_utf16().collect::<Vec<u16>>()));
                if !pre_inserted && !pre.is_empty() {
                    pre_content.push(Json::string_utf16(&pre.encode_utf16().collect::<Vec<u16>>()));
                    pre_inserted = true;
                }
                if !post_inserted && !post.is_empty() {
                    post_content.insert(0, Json::string_utf16(&post.encode_utf16().collect::<Vec<u16>>()));
                    post_inserted = true;
                }
            }
        }
        if content.is_empty() {
            pre_content.clear();
            post_content.clear();
        }
        let mut dict = Json::object();
        dict.object_put("preContent", &array_of(pre_content));
        dict.object_put("content", &array_of(content));
        dict.object_put("postContent", &array_of(post_content));
        callback(dict);
    }

    /// `GetSubTextNodes`: rich text views under this view, in reading order.
    fn sub_text_nodes(&self) -> Vec<Arc<dyn View>> {
        let mut result = Vec::new();
        self.collect_sub_text_nodes(self.base.node(), &mut result);
        let container_width = self.base.bounds().width;
        result.sort_by(|a, b| {
            let fa = self.base.subnode_frame(a.node() as Node);
            let fb = self.base.subnode_frame(b.node() as Node);
            (fa.x + fa.y * container_width)
                .partial_cmp(&(fb.x + fb.y * container_width))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        result
    }

    fn collect_sub_text_nodes(&self, node: Node, result: &mut Vec<Arc<dyn View>>) {
        let root = self.base.root();
        let Some(root) = root else { return };
        for i in 0..node::total_child_count(node) {
            let child = node::child_at(node, i as i32);
            let Some(view) = root.get_view_by_node(child as usize) else { continue };
            let name = view.view_name();
            if name == self.base.view_name() && KRView::of(view.as_ref()).is_some_and(|v| !v.is_selectable()) {
                continue;
            }
            if name == "KRGradientRichTextView" || name == "KRRichTextView" {
                result.push(view);
            } else {
                self.collect_sub_text_nodes(child, result);
            }
        }
    }

    /// `HandleClearSelection`.
    fn handle_clear_selection(&self) {
        self.fire_selection_event(SelectionEvent::Cancel);
        let last = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.selection.sent_start_event = false;
            state.selection.visible = false;
            state.last_selected_text_views.clone()
        };
        for item in last {
            item.clear_selection();
        }
        self.update_selection_handles();
    }

    /// `HandleCreateSelectionAll`.
    fn handle_create_selection_all(&self) {
        let bounds = self.base.bounds();
        self.create_selection(
            Point::default(),
            Point::new(bounds.width, bounds.height),
            TEXT_SELECTION_TYPE_ALL,
            true,
        );
    }

    /// `HandleTextSelectionMethods`.
    fn handle_text_selection_methods(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        match method {
            METHOD_CREATE_SELECTION => self.handle_create_selection(params),
            METHOD_GET_SELECTION => {
                if let Some(callback) = callback {
                    self.handle_get_selection(callback);
                }
            }
            METHOD_CLEAR_SELECTION => self.handle_clear_selection(),
            METHOD_CREATE_SELECTION_ALL => self.handle_create_selection_all(),
            _ => return false,
        }
        true
    }

    /// `GetSelectionFrame`.
    fn selection_frame(&self) -> Rect {
        let info = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection;
        let (start, end) = (info.start.origin(), info.end.origin());
        if start.less(&end) {
            Rect::new(
                start.x,
                start.y,
                (info.end.x - info.start.x).abs(),
                (info.end.y - info.start.y).abs() + info.end.height,
            )
        } else {
            Rect::new(
                end.x,
                end.y,
                (info.start.x - info.end.x).abs(),
                (info.start.y - info.end.y).abs() + info.start.height,
            )
        }
    }

    /// `FireSelectionEvent`.
    fn fire_selection_event(&self, kind: SelectionEvent) {
        let rect = self.selection_frame();
        let mut dict = Json::object();
        dict.object_put("x", &Json::float(rect.x));
        dict.object_put("y", &Json::float(rect.y));
        dict.object_put("width", &Json::float(rect.width));
        dict.object_put("height", &Json::float(rect.height));
        let callback = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match kind {
                SelectionEvent::Start => state.select_start.clone(),
                SelectionEvent::Change => state.select_change.clone(),
                SelectionEvent::End => state.select_end.clone(),
                SelectionEvent::Cancel => state.select_cancel.clone(),
            }
        };
        if let Some(callback) = callback {
            callback(dict);
        }
    }

    /// `CleanupHandleNodes`.
    fn cleanup_handle_nodes(&self) {
        let info = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection;
        if !info.handles[0].wrapper.is_null() {
            for handles in &info.handles {
                if !handles.recognizer.is_null() {
                    if let Some(remove) = node::gesture_api().removeGestureFromNode {
                        // SAFETY: the recognizer was attached to the wrapper.
                        unsafe { remove(handles.wrapper, handles.recognizer) };
                    }
                    if let Some(dispose) = node::gesture_api().dispose {
                        // SAFETY: created in `update_selection_handles`.
                        unsafe { dispose(handles.recognizer) };
                    }
                }
            }
        }
        self.state.lock().unwrap_or_else(|p| p.into_inner()).selection = SelectionInfo::default();
    }

    /// `UpdateSelectionHandles`: two cursor handles (head + body) that
    /// can be dragged to change the selection.
    fn update_selection_handles(&self) {
        const SELECTOR_WIDTH: f32 = 20.0;
        const SELECTOR_CAP_WIDTH: f32 = 12.0;
        const SELECTOR_COLOR: u32 = 0xFF0000FF;
        let node = self.base.node();
        let needs_create = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.handles[0].wrapper.is_null();
        if needs_create {
            let mut new_handles = [HandleNodes::default(), HandleNodes::default()];
            for handles in &mut new_handles {
                let wrapper = node::create_node(ArkUI_NodeType_ARKUI_NODE_STACK);
                let head = node::create_node(ArkUI_NodeType_ARKUI_NODE_STACK);
                let body = node::create_node(ArkUI_NodeType_ARKUI_NODE_STACK);
                let cap = SELECTOR_WIDTH / 2.0;
                node::set_border_radius(head, node::BorderRadiuses { top_left: cap, top_right: cap, bottom_left: cap, bottom_right: cap });
                node::set_background_color(head, SELECTOR_COLOR);
                node::set_background_color(body, SELECTOR_COLOR);
                // Above text and image spans so the handles stay visible.
                node::set_z_index(wrapper, 100);
                node::set_visibility(wrapper, 0);
                node::add_child(wrapper, head);
                node::add_child(wrapper, body);
                node::add_child(node, wrapper);
                let recognizer = node::gesture_api().createPanGesture.map_or(ptr::null_mut(), |f| {
                    // SAFETY: NDK call.
                    unsafe { f(1, ArkUI_GestureDirection_GESTURE_DIRECTION_ALL, 5.0) }
                });
                let target = Box::into_raw(Box::new(self.base.self_weak()));
                if let Some(set) = node::gesture_api().setGestureEventTarget {
                    // SAFETY: recognizer and target are live.
                    unsafe {
                        set(
                            recognizer,
                            (crate::events::gesture::ACTION_ACCEPT
                                | crate::events::gesture::ACTION_UPDATE
                                | crate::events::gesture::ACTION_END) as u32,
                            target as *mut c_void,
                            Some(on_selector_pan_gesture),
                        )
                    };
                }
                if let Some(add) = node::gesture_api().addGestureToNode {
                    // SAFETY: as above.
                    unsafe { add(wrapper, recognizer, ArkUI_GesturePriority_NORMAL, ArkUI_GestureMask_NORMAL_GESTURE_MASK) };
                }
                handles.wrapper = wrapper;
                handles.head = head;
                handles.body = body;
                handles.recognizer = recognizer;
            }
            self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.handles = new_handles;
        }
        let (info, frame) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.selection, self.base.frame())
        };
        let wrapper_rect = Rect::new(
            info.start.x - SELECTOR_WIDTH / 2.0,
            info.start.y - SELECTOR_CAP_WIDTH,
            SELECTOR_WIDTH,
            info.start.height + SELECTOR_CAP_WIDTH,
        );
        let end_wrapper_rect = Rect::new(
            info.end.x - SELECTOR_WIDTH / 2.0,
            info.end.y,
            SELECTOR_WIDTH,
            info.end.height + SELECTOR_CAP_WIDTH,
        );
        // Suspend clipping only while a handle sticks out of the frame.
        let outside = |r: &Rect| r.x < 0.0 || r.y < 0.0 || r.x + r.width > frame.width || r.y + r.height > frame.height;
        if let Some(props) = self.base.props() {
            props.set_content_clip_suspended(info.visible && (outside(&wrapper_rect) || outside(&end_wrapper_rect)));
        }
        let handles = info.handles;
        if info.visible {
            let head_rect = Rect::new((SELECTOR_WIDTH - SELECTOR_CAP_WIDTH) / 2.0, 0.0, SELECTOR_CAP_WIDTH, SELECTOR_CAP_WIDTH);
            let body_rect = Rect::new((SELECTOR_WIDTH - info.start.width) / 2.0, SELECTOR_CAP_WIDTH, info.start.width, info.start.height);
            node::set_frame(handles[0].wrapper, &wrapper_rect);
            node::set_frame(handles[0].head, &head_rect);
            node::set_frame(handles[0].body, &body_rect);
            node::set_visibility(handles[0].wrapper, 1);
            let end_head_rect = Rect::new((SELECTOR_WIDTH - SELECTOR_CAP_WIDTH) / 2.0, info.end.height, SELECTOR_CAP_WIDTH, SELECTOR_CAP_WIDTH);
            let end_body_rect = Rect::new((SELECTOR_WIDTH - info.end.width) / 2.0, 0.0, info.end.width, info.end.height);
            node::set_frame(handles[1].wrapper, &end_wrapper_rect);
            node::set_frame(handles[1].head, &end_head_rect);
            node::set_frame(handles[1].body, &end_body_rect);
            node::set_visibility(handles[1].wrapper, 1);
        } else {
            node::set_visibility(handles[0].wrapper, 0);
            node::set_visibility(handles[1].wrapper, 0);
        }
    }

    /// `StopObservingInternalScrollViews`.
    fn stop_observing_internal_scroll_views(&self) {
        let observing = std::mem::take(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()).observing_scroll_views);
        for (view, observer) in observing {
            view.remove_scroll_observer(&observer);
        }
    }

    /// `OnSelectorPanGestureEvent`.
    fn on_selector_pan_gesture(&self, event: *mut ArkUI_GestureEvent) {
        // SAFETY: the event is live for the callback.
        let node = unsafe { OH_ArkUI_GestureEvent_GetNode(event) };
        let data = unsafe { GestureEventData::from_event(event) };
        let dpi = node::dpi();
        let window_point = Point::new(data.window_point.x / dpi, data.window_point.y / dpi);
        let handles = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.handles;
        let first = node == handles[0].wrapper;
        match data.action_type {
            crate::events::gesture::ACTION_ACCEPT => {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.selection.is_panning = true;
                state.selection.panning_start_point_in_window = window_point;
                state.selection.panning_selection_point_when_start =
                    state.selection.selection_points[if first { 0 } else { 1 }];
                drop(state);
                set_recognizer_enabled(handles[if first { 1 } else { 0 }].recognizer as usize, false);
            }
            crate::events::gesture::ACTION_UPDATE => {
                let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let new_point = Point::new(
                    state.selection.panning_selection_point_when_start.x + window_point.x
                        - state.selection.panning_start_point_in_window.x,
                    state.selection.panning_selection_point_when_start.y + window_point.y
                        - state.selection.panning_start_point_in_window.y,
                );
                let points = state.selection.selection_points;
                drop(state);
                if first {
                    self.create_selection(new_point, points[1], 0, false);
                } else {
                    self.create_selection(points[0], new_point, 0, false);
                }
            }
            _ => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.sent_start_event = false;
                set_recognizer_enabled(handles[0].recognizer as usize, true);
                set_recognizer_enabled(handles[1].recognizer as usize, true);
                self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.is_panning = false;
                self.fire_selection_event(SelectionEvent::End);
            }
        }
    }
}

fn array_of(items: Vec<Json>) -> Json {
    let mut array = Json::array();
    for item in &items {
        array.array_append(item);
    }
    array
}

unsafe extern "C" fn on_selector_pan_gesture(event: *mut ArkUI_GestureEvent, extra: *mut c_void) {
    if extra.is_null() {
        return;
    }
    // SAFETY: the box holds a Weak<dyn View> created by `update_selection_handles`.
    let weak = unsafe { &*(extra as *const Option<Weak<dyn View>>) };
    let Some(view) = weak.as_ref().and_then(Weak::upgrade) else { return };
    // SAFETY: the event is live for the callback.
    if let Some(kr_view) = KRView::of(view.as_ref()) {
        kr_view.on_selector_pan_gesture(event);
    }
}

/// `FindChangedPointerIndex`: the pointer that changed, verified by its
/// coordinates; -1 when it cannot be determined.
fn find_changed_pointer_index(input: *mut ArkUI_UIInputEvent, pointer_count: i32) -> i32 {
    if pointer_count == 1 {
        return 0;
    }
    // SAFETY: `input` is live for the call.
    let (changed_x, changed_y) = unsafe { (OH_ArkUI_PointerEvent_GetX(input), OH_ArkUI_PointerEvent_GetY(input)) };
    let is_changed_point = |index: i32| {
        // SAFETY: as above; index < pointer_count.
        let (x, y) = unsafe { (OH_ArkUI_PointerEvent_GetXByIndex(input, index as u32), OH_ArkUI_PointerEvent_GetYByIndex(input, index as u32)) };
        (x - changed_x).abs() <= 0.5 && (y - changed_y).abs() <= 0.5
    };
    if sdk_api_version() >= CHANGED_POINTER_ID_API_LEVEL {
        if let Some(get_changed) = node::changed_pointer_id_fn() {
        // API 15+: try the value as an index, then as a pointer id.
        let mut value = 0u32;
        // SAFETY: `input` is live; `value` is an out parameter.
        if unsafe { get_changed(input, &mut value) } == ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR as i32 {
            let as_index = value as i32;
            if as_index >= 0 && as_index < pointer_count && is_changed_point(as_index) {
                return as_index;
            }
            for i in 0..pointer_count {
                // SAFETY: as above.
                if unsafe { OH_ArkUI_PointerEvent_GetPointerId(input, i as u32) } == value as i32 && is_changed_point(i) {
                    return i;
                }
            }
        }
    }
    }
    let mut matched = -1;
    for i in 0..pointer_count {
        if is_changed_point(i) {
            if matched >= 0 {
                return -1;
            }
            matched = i;
        }
    }
    matched
}

/// `ResolvePressedStates`: per-pointer pressed flags; `None` when unknown.
fn resolve_pressed_states(is_cancel: bool, action_type: i32, pointer_count: i32, changed_index: i32) -> Option<Vec<bool>> {
    let count = pointer_count as usize;
    if is_cancel {
        return Some(vec![false; count]);
    }
    let mut pressed = vec![true; count];
    if action_type == TOUCH_UP {
        if changed_index < 0 {
            return None;
        }
        pressed[changed_index as usize] = false;
    }
    Some(pressed)
}

/// `OH_GetSdkApiVersion()` for the changed-pointer API gate.
fn sdk_api_version() -> u32 {
    // SAFETY: plain NDK query.
    unsafe { kr_ffi::bindings::system::OH_GetSdkApiVersion() as u32 }
}

fn time_value(input: *mut ArkUI_UIInputEvent) -> i64 {
    // SAFETY: `input` is live for the call.
    unsafe { OH_ArkUI_UIInputEvent_GetEventTime(input) }
}

/// Forwards the `ViewHooks` a view built on `KRView` does not override to
/// its `KRView` (`KRHoverView` / `KRMaskView` / `KRModalView` subclass it in
/// C++) for the hooks none of them override (`SetProp`,
/// `ReuseEnable`, `WillRemoveFromParentView` and `OnDestroy` are written per
/// view). Rust rejects duplicate implementations.
macro_rules! delegate_kr_view_hooks {
    ($field:ident) => {
        fn did_set_prop(&self, key: &str) {
            crate::view_hooks::ViewHooks::did_set_prop(&self.$field, key)
        }
        fn reset_prop(&self, key: &str) -> bool {
            crate::view_hooks::ViewHooks::reset_prop(&self.$field, key)
        }
        fn call_method(&self, method: &str, params: kr_core::value::Arg<'_>, callback: Option<kr_core::callback::RenderCallback>) -> bool {
            crate::view_hooks::ViewHooks::call_method(&self.$field, method, params, callback)
        }
        fn on_event(&self, event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent, event_type: u32) {
            crate::view_hooks::ViewHooks::on_event(&self.$field, event, event_type)
        }
        fn will_reuse(&self) {
            crate::view_hooks::ViewHooks::will_reuse(&self.$field)
        }
        fn set_event_sync(&self, event_name: &str, sync: bool) {
            crate::view_hooks::ViewHooks::set_event_sync(&self.$field, event_name, sync)
        }
        fn is_selectable(&self) -> bool {
            crate::view_hooks::ViewHooks::is_selectable(&self.$field)
        }
        fn child_count(&self, base_count: i32) -> i32 {
            crate::view_hooks::ViewHooks::child_count(&self.$field, base_count)
        }
        fn collect_selected(&self, text_views: &mut Vec<std::sync::Arc<dyn kr_core::view::View>>, scroll_views: &mut Vec<std::sync::Arc<dyn kr_core::view::View>>) {
            crate::view_hooks::ViewHooks::collect_selected(&self.$field, text_views, scroll_views)
        }
    };
}
pub(crate) use delegate_kr_view_hooks;

/// Implements `View` for a view built on a `KRView` by forwarding every
/// entry to the embedded `KRView` (`$field`); its `ViewBase` is the shared
/// one, so the hooks bound to the outer view run.
macro_rules! delegate_kr_view_view {
    ($field:ident) => {
        fn set_root_view(&self, root: kr_core::host::RootPtr, instance_id: &str) {
            kr_core::view::View::set_root_view(&self.$field, root, instance_id)
        }
        fn set_view_name(&self, name: &str) {
            kr_core::view::View::set_view_name(&self.$field, name)
        }
        fn view_name(&self) -> String {
            kr_core::view::View::view_name(&self.$field)
        }
        fn set_view_tag(&self, tag: i32) {
            kr_core::view::View::set_view_tag(&self.$field, tag)
        }
        fn view_tag(&self) -> i32 {
            kr_core::view::View::view_tag(&self.$field)
        }
        fn instance_id(&self) -> String {
            kr_core::view::View::instance_id(&self.$field)
        }
        fn to_init(&self) {
            kr_core::view::View::to_init(&self.$field)
        }
        fn to_destroy(&self) {
            kr_core::view::View::to_destroy(&self.$field)
        }
        fn to_insert_sub_render_view(&self, child: &dyn kr_core::view::View, index: i32) {
            kr_core::view::View::to_insert_sub_render_view(&self.$field, child, index)
        }
        fn to_remove_from_super_view(&self) {
            kr_core::view::View::to_remove_from_super_view(&self.$field)
        }
        fn to_reuse(&self) {
            kr_core::view::View::to_reuse(&self.$field)
        }
        fn can_reuse(&self) -> bool {
            kr_core::view::View::can_reuse(&self.$field)
        }
        fn to_set_prop(&self, key: &str, value: kr_core::value::Arg<'_>, event: Option<kr_core::callback::RenderCallback>) {
            kr_core::view::View::to_set_prop(&self.$field, key, value, event)
        }
        fn set_event_sync(&self, event: &str, sync: bool) {
            kr_core::view::View::set_event_sync(&self.$field, event, sync)
        }
        fn set_shadow(&self, shadow: Option<std::sync::Arc<dyn kr_core::host::Shadow>>) {
            kr_core::view::View::set_shadow(&self.$field, shadow)
        }
        fn call_method(&self, method: &str, params: kr_core::value::Arg<'_>, callback: Option<kr_core::callback::RenderCallback>) {
            kr_core::view::View::call_method(&self.$field, method, params, callback)
        }
        fn on_status_bar_clicked(&self) {
            kr_core::view::View::on_status_bar_clicked(&self.$field)
        }
        fn node(&self) -> usize {
            kr_core::view::View::node(&self.$field)
        }
        fn base(&self) -> Option<&dyn std::any::Any> {
            kr_core::view::View::base(&self.$field)
        }
        fn parent_view(&self) -> Option<std::sync::Arc<dyn kr_core::view::View>> {
            kr_core::view::View::parent_view(&self.$field)
        }
        fn is_text_view(&self) -> bool {
            kr_core::view::View::is_text_view(&self.$field)
        }
        fn is_selected(&self) -> bool {
            kr_core::view::View::is_selected(&self.$field)
        }
        fn clear_selection(&self) {
            kr_core::view::View::clear_selection(&self.$field)
        }
        fn update_selection(&self, ancestor: &dyn kr_core::view::View, p1: kr_core::view::Point, p2: kr_core::view::Point, ty: i32) -> bool {
            kr_core::view::View::update_selection(&self.$field, ancestor, p1, p2, ty)
        }
        fn selection_rects(&self) -> Option<kr_core::view::SelectionRects> {
            kr_core::view::View::selection_rects(&self.$field)
        }
        fn text_content(&self) -> Option<String> {
            kr_core::view::View::text_content(&self.$field)
        }
        fn selected_content(&self) -> Option<(String, String, String)> {
            kr_core::view::View::selected_content(&self.$field)
        }
        fn add_scroll_observer(&self, observer: std::sync::Arc<dyn kr_core::view::ScrollObserver>) -> bool {
            kr_core::view::View::add_scroll_observer(&self.$field, observer)
        }
        fn remove_scroll_observer(&self, observer: &std::sync::Arc<dyn kr_core::view::ScrollObserver>) {
            kr_core::view::View::remove_scroll_observer(&self.$field, observer)
        }
        fn content_offset(&self) -> Option<kr_core::view::Point> {
            kr_core::view::View::content_offset(&self.$field)
        }
        fn add_content_scroll_observer(&self, observer: std::sync::Arc<dyn kr_core::view::ContentScrollObserver>) -> bool {
            kr_core::view::View::add_content_scroll_observer(&self.$field, observer)
        }
        fn remove_content_scroll_observer(&self, observer: &std::sync::Arc<dyn kr_core::view::ContentScrollObserver>) {
            kr_core::view::View::remove_content_scroll_observer(&self.$field, observer)
        }
        fn super_touch(&self) -> Option<std::sync::Arc<dyn kr_core::view::SuperTouch>> {
            kr_core::view::View::super_touch(&self.$field)
        }
        fn apply_touch_end_from_descendant(&self, action: i32) {
            kr_core::view::View::apply_touch_end_from_descendant(&self.$field, action)
        }
    };
}
pub(crate) use delegate_kr_view_view;

/// The `KRView` hooks (`SetProp` / `ResetProp` / `OnEvent` / ...).
impl ViewHooks for KRView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn reuse_enable(&self) -> bool {
        true
    }

    /// `KRView::SetProp`.
    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match key {
            TOUCH_DOWN_PROP => {
                drop(state);
                self.ensure_register_touch_event();
                self.state.lock().unwrap_or_else(|p| p.into_inner()).touch_down = event;
                true
            }
            TOUCH_MOVE_PROP => {
                drop(state);
                self.ensure_register_touch_event();
                self.state.lock().unwrap_or_else(|p| p.into_inner()).touch_move = event;
                true
            }
            TOUCH_UP_PROP => {
                drop(state);
                self.ensure_register_touch_event();
                self.state.lock().unwrap_or_else(|p| p.into_inner()).touch_up = event;
                true
            }
            PREVENT_TOUCH => {
                if let Some(handler) = &state.super_touch_handler {
                    handler.set_prevent_touch(value.is_some_and(|v| v.to_bool(false)));
                }
                true
            }
            SUPER_TOUCH => {
                if value.is_some_and(|v| v.to_bool(false)) {
                    if state.super_touch_handler.is_none() {
                        state.super_touch_handler = Some(Arc::new(SuperTouchHandler::new()));
                    }
                } else {
                    state.super_touch_handler = None;
                }
                true
            }
            HIT_TEST_MODE_OHOS => {
                drop(state);
                self.set_target_hit_test_mode(&to_string(value))
            }
            STOP_PROPAGATION => {
                state.stop_propagation = value.is_some_and(|v| v.to_bool(false));
                true
            }
            TEXT_SELECTABLE => {
                state.selectable = match to_int(value) {
                    0 => SelectableOption::Inherit,
                    2 => SelectableOption::Disable,
                    _ => SelectableOption::Enable,
                };
                true
            }
            TEXT_SELECT_START => {
                state.select_start = event;
                true
            }
            TEXT_SELECT_END => {
                state.select_end = event;
                true
            }
            TEXT_SELECT_CHANGE => {
                state.select_change = event;
                true
            }
            TEXT_SELECT_CANCEL => {
                state.select_cancel = event;
                true
            }
            _ => false,
        }
    }

    /// `DidSetProp`.
    fn did_set_prop(&self, _key: &str) {
        self.update_hit_test_mode(self.base.has_base_event() || self.has_touch_event());
    }

    /// `KRView::ResetProp`.
    fn reset_prop(&self, key: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.register_touch_event = false;
        match key {
            TOUCH_DOWN_PROP => state.touch_down = None,
            TOUCH_MOVE_PROP => {
                state.touch_move = None;
                drop(state);
                self.end_touch_session();
                return true;
            }
            TOUCH_UP_PROP => state.touch_up = None,
            // Reset through `superTouch`.
            PREVENT_TOUCH => {}
            SUPER_TOUCH => state.super_touch_handler = None,
            HIT_TEST_MODE_OHOS => {
                state.target_hit_test_mode = ArkUI_HitTestMode_ARKUI_HIT_TEST_MODE_DEFAULT;
                drop(state);
                self.update_hit_test_mode(self.base.has_base_event() || self.has_touch_event());
                return true;
            }
            STOP_PROPAGATION => state.stop_propagation = false,
            TEXT_SELECTABLE => state.selectable = SelectableOption::Enable,
            TEXT_SELECT_START => state.select_start = None,
            TEXT_SELECT_END => state.select_end = None,
            TEXT_SELECT_CHANGE => state.select_change = None,
            TEXT_SELECT_CANCEL => state.select_cancel = None,
            _ => {
                drop(state);
                return crate::view::external_reset_prop(&self.base, key);
            }
        }
        true
    }

    /// `KRView::CallMethod`: text selection methods, then the base.
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        self.handle_text_selection_methods(method, params, callback)
    }

    /// `KRView::OnEvent`.
    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type == ArkUI_NodeEventType_NODE_TOUCH_EVENT {
            self.process_touch_event(event);
        }
    }

    /// `WillReuse`.
    fn will_reuse(&self) {
        self.update_hit_test_mode(true);
    }

    /// `WillRemoveFromParentView`.
    fn will_remove_from_parent_view(&self) {
        self.release_input_sessions();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.parent_super_touch_handler = None;
        state.super_touch_type = SuperTouchType::Unknown;
    }

    /// `OnDestroy`.
    fn on_destroy(&self) {
        self.release_input_sessions();
        self.stop_observing_internal_scroll_views();
        self.cleanup_handle_nodes();
    }

    /// `SetEventSync`: sync `touchMove` drives the input gate session.
    fn set_event_sync(&self, event_name: &str, sync: bool) {
        if event_name == TOUCH_MOVE_PROP {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.touch_move_sync = sync;
            // Switching to async ends the current session.
            if !sync {
                drop(state);
                self.end_touch_session();
            }
        }
    }

    /// `IsSelectable`.
    fn is_selectable(&self) -> bool {
        self.is_selectable()
    }

    /// Descent for `KRView::GetSelectedTextAndScrollViews` through views
    /// built on `KRView`.
    fn collect_selected(&self, text_views: &mut Views, scroll_views: &mut Views) {
        KRView::collect_selected(self, text_views, scroll_views);
    }

    /// `GetChildCount`: the selection handles are not business children.
    fn child_count(&self, base_count: i32) -> i32 {
        let handles = self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.handles;
        let mut count = base_count;
        if !handles[0].wrapper.is_null() {
            count -= handles.len() as i32;
        }
        count.max(0)
    }
}

/// `KRView` as the spine sees it.
impl View for KRView {
    fn set_root_view(&self, root: kr_core::host::RootPtr, instance_id: &str) {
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
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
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
    fn is_text_view(&self) -> bool {
        false
    }
    fn is_selected(&self) -> bool {
        self.base.is_selected()
    }
    fn clear_selection(&self) {
        self.base.set_selected(false);
    }
    fn update_selection(&self, ancestor: &dyn View, p1: Point, p2: Point, ty: i32) -> bool {
        KRView::update_selection(self, ancestor, p1, p2, ty)
    }
    fn super_touch(&self) -> Option<Arc<dyn SuperTouch>> {
        self.super_touch_handler().map(|h| h as Arc<dyn SuperTouch>)
    }
    fn apply_touch_end_from_descendant(&self, action: i32) {
        KRView::apply_touch_end_from_descendant(self, action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressed_states_follow_up_and_cancel() {
        assert_eq!(resolve_pressed_states(true, TOUCH_CANCEL, 2, -1), Some(vec![false, false]));
        assert_eq!(resolve_pressed_states(false, TOUCH_UP, 2, 1), Some(vec![true, false]));
        assert_eq!(resolve_pressed_states(false, TOUCH_UP, 2, -1), None, "unknown up pointer");
        assert_eq!(resolve_pressed_states(false, TOUCH_MOVE, 2, -1), Some(vec![true, true]));
    }

    #[test]
    fn super_touch_stop_propagation_flags() {
        let handler = SuperTouchHandler::new();
        assert!(!handler.process_cancel(), "no consumer yet");
        handler.set_native_touch_consumer(1);
        assert!(handler.process_cancel());
        assert!(handler.is_canceled());
        assert!(!handler.process_cancel(), "already canceled");
        handler.reset_cancel();
        handler.set_stop_propagation(TOUCH_MOVE, true);
        assert!(handler.get_stop_propagation(TOUCH_MOVE));
        assert!(!handler.get_stop_propagation(TOUCH_UP));
        handler.clear_native_touch_consumer(2);
        assert!(handler.native_touch_consumer() != 0);
        handler.clear_native_touch_consumer(1);
        assert_eq!(handler.native_touch_consumer(), 0);
    }

}
