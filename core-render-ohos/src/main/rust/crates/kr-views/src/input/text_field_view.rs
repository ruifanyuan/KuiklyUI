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

//! Port of `expand/components/input/KRTextFieldView.{h,cpp}`: the legacy
//! single-line input on `ARKUI_NODE_TEXT_INPUT`. `KRTextAreaView`
//! (`text_area_view`) reuses everything through [`InputKind::Area`], which
//! swaps the node type and the `NODE_TEXT_AREA_*` attributes / events.

use std::any::Any;
use std::ffi::CString;
use std::os::raw::{c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::{to_double, to_int, to_string, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;
use kr_ffi::hilog;
use kr_json::Json;
use kr_util::convert_to_hex_color;

use super::text_editor_common::{calculate_text_length, filter_source, put_utf16, utf16_length, utf8_byte_count};
use super::*;
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;
use crate::view_util;

/// `MAX_INSERT_LENGTH`: the WILL_INSERT text buffer.
const MAX_INSERT_LENGTH: usize = 256;
/// `DelayResetMaxLength` delay (ms): too small and long pastes are not cut.
const DELAY_RESET_MAX_LENGTH_MS: i32 = 100;

/// Which legacy node the view drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Field,
    Area,
}

/// The callbacks of the legacy views.
#[derive(Clone, Default)]
pub struct LegacyCallbacks {
    pub text_did_change: Option<RenderCallback>,
    pub input_focus: Option<RenderCallback>,
    pub input_blur: Option<RenderCallback>,
    pub input_return: Option<RenderCallback>,
    pub text_length_beyond_limit: Option<RenderCallback>,
    pub keyboard_height_changed: Option<RenderCallback>,
    pub text_input_state_change: Option<RenderCallback>,
    pub selection_change: Option<RenderCallback>,
}

/// The private state of `KRTextFieldView`.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyState {
    pub font_size: f32,
    pub font_weight: ArkUI_FontWeight,
    pub focusable: bool,
    pub max_length: i32,
    pub length_limit_type: i32,
    pub length_input_filter: bool,
    pub drag_entered: bool,
    pub auto_hide_keyboard_on_ime_action: bool,
    /// Suppresses the state callbacks while the view writes them itself.
    pub is_setting_text_input_state: bool,
}

impl Default for LegacyState {
    fn default() -> Self {
        LegacyState {
            font_size: 15.0,
            font_weight: ArkUI_FontWeight_ARKUI_FONT_WEIGHT_NORMAL,
            focusable: true,
            max_length: -1,
            length_limit_type: LENGTH_LIMIT_UNSET,
            length_input_filter: false,
            drag_entered: false,
            auto_hide_keyboard_on_ime_action: false,
            is_setting_text_input_state: false,
        }
    }
}

/// The boxed keyboard listener (shared trampoline with the editor views).
struct KeyboardListener {
    callback: RenderCallback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyboardCtx(*mut c_void);

unsafe impl Send for KeyboardCtx {}

unsafe extern "C-unwind" fn on_keyboard_height(ctx: *mut c_void, height: f32, duration_ms: i32) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: the box lives until the listener is removed.
    let listener = unsafe { &*(ctx as *const KeyboardListener) };
    let mut map = Json::object();
    map.object_put("height", &Json::double(height as f64));
    map.object_put("duration", &Json::double(duration_ms as f64 / 1000.0));
    (listener.callback)(map);
}

/// Whether `text` contains a `[shortcode]` (`\[[a-zA-Z0-9_\-]+\]`).
pub fn contains_shortcode(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-') {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b']' {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// `KRTextFieldView` (and, through `InputKind::Area`, `KRTextAreaView`).
pub struct KRTextFieldView {
    base: ViewBase,
    kind: InputKind,
    state: Mutex<LegacyState>,
    callbacks: Mutex<LegacyCallbacks>,
    keyboard_ctx: Mutex<KeyboardCtx>,
    self_weak: OnceLock<Weak<KRTextFieldView>>,
}

impl KRTextFieldView {
    /// A fresh `ARKUI_NODE_TEXT_INPUT` view.
    pub fn new() -> KRTextFieldView {
        Self::with_kind(InputKind::Field)
    }

    pub(crate) fn with_kind(kind: InputKind) -> KRTextFieldView {
        KRTextFieldView {
            base: ViewBase::new(),
            kind,
            state: Mutex::new(LegacyState::default()),
            callbacks: Mutex::new(LegacyCallbacks::default()),
            keyboard_ctx: Mutex::new(KeyboardCtx(ptr::null_mut())),
            self_weak: OnceLock::new(),
        }
    }

    /// Builds a view wired to its `Arc`.
    pub fn create() -> Arc<KRTextFieldView> {
        let view = Arc::new(KRTextFieldView::new());
        Self::bind_hooks(&view);
        view
    }

    pub(crate) fn bind_hooks(view: &Arc<KRTextFieldView>) {
        let weak: Weak<dyn View> = Arc::downgrade(view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
    }

    /// Records the view's own weak handle for the deferred tasks.
    pub(crate) fn wire_self(view: &Arc<KRTextFieldView>) {
        let _ = view.self_weak.set(Arc::downgrade(view));
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRTextFieldView>`.
    pub fn of(view: &dyn View) -> Option<&KRTextFieldView> {
        (view as &dyn Any).downcast_ref::<KRTextFieldView>()
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut LegacyState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn callbacks(&self) -> LegacyCallbacks {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn root_ptr(&self) -> Option<RootPtr> {
        self.base.root().map(|r| r.ptr())
    }

    /// `Config()->GetFontWeightScale()` (1.0 without a root).
    fn font_weight_scale(&self) -> f32 {
        let root = self.root_ptr();
        if root.is_none() {
            return 1.0;
        }
        font_weight_scale(&root.unwrap())
    }

    fn keyboard_key(&self) -> String {
        self.base.view_tag().to_string()
    }

    // ---- node type specific attributes ----

    fn on_submit_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_SUBMIT,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_SUBMIT,
        }
    }

    fn on_change_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_CHANGE,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_CHANGE,
        }
    }

    fn on_will_insert_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_WILL_INSERT,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_WILL_INSERT,
        }
    }

    fn on_paste_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_PASTE,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_PASTE,
        }
    }

    fn on_will_change_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_WILL_CHANGE,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_WILL_CHANGE,
        }
    }

    fn on_text_selection_change_event(&self) -> u32 {
        match self.kind {
            InputKind::Field => ArkUI_NodeEventType_NODE_TEXT_INPUT_ON_TEXT_SELECTION_CHANGE,
            InputKind::Area => ArkUI_NodeEventType_NODE_TEXT_AREA_ON_TEXT_SELECTION_CHANGE,
        }
    }

    fn set_string_attr(node: Node, attribute: ArkUI_NodeAttributeType, text: &str) {
        let text = CString::new(text).unwrap_or_default();
        node::set_attribute(node, attribute, &node::string_item(&text));
    }

    fn get_attr(node: Node, attribute: ArkUI_NodeAttributeType) -> *const ArkUI_AttributeItem {
        // SAFETY: `node` is live; the item is used immediately.
        unsafe { node::node_api().getAttribute.map_or(ptr::null(), |get| get(node, attribute)) }
    }

    /// `UpdateInputNodePlaceholder`.
    pub(crate) fn update_placeholder(&self, text: &str) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_placeholder(node, text),
            InputKind::Area => Self::set_string_attr(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_PLACEHOLDER, text),
        }
    }

    /// `UpdateInputNodePlaceholderColor`.
    fn update_placeholder_color(&self, color: u32) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_placeholder_color(node, color),
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_PLACEHOLDER_COLOR, &node::nums(&[node::num_u(color)])),
        }
    }

    /// `UpdateInputNodeColor`.
    fn update_color(&self, color: u32) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_color(node, color),
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_COLOR, &node::nums(&[node::num_u(color)])),
        }
    }

    /// `UpdateInputNodeCaretrColor`.
    fn update_caret_color(&self, color: u32) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_caret_color(node, color),
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_CARET_COLOR, &node::nums(&[node::num_u(color)])),
        }
    }

    /// `UpdateInputNodeSelectionColor`.
    fn update_selection_color(&self, color: u32) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_selection_color(node, color),
            InputKind::Area => view_util::text_area_selection_color(node, color),
        }
    }

    /// `UpdateInputNodeTextAlign` (both kinds use NODE_TEXT_ALIGN).
    fn update_text_align(&self, text_align: &str) {
        view_util::input_text_align(self.base.node(), text_align);
    }

    /// `UpdateInputNodeFocusable`.
    fn update_focusable(&self, enable: i32) {
        view_util::input_focusable(self.base.node(), enable);
    }

    /// `UpdateInputNodeKeyboardType`.
    fn update_keyboard_type(&self, prop: &str) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_keyboard_type(node, convert_to_input_type(prop) as i32),
            // A text area only knows NORMAL / NUMBER / PHONE_NUMBER / EMAIL.
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_TYPE, &node::nums(&[node::num_i(convert_to_text_area_type(prop) as i32)])),
        }
    }

    /// `UpdateInputNodeEnterKeyType`.
    fn update_enter_key_type(&self, prop: &str) {
        let node = self.base.node();
        let value = convert_to_enter_key_type(prop) as i32;
        match self.kind {
            InputKind::Field => view_util::input_enter_key_type(node, value),
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_ENTER_KEY_TYPE, &node::nums(&[node::num_i(value)])),
        }
    }

    /// `GetInputNodeEnterKeyType` (read back for `ime_action`).
    fn get_enter_key_type(&self) -> ArkUI_EnterKeyType {
        let node = self.base.node();
        let (attribute, default) = match self.kind {
            InputKind::Field => return view_util::get_input_enter_key_type(node) as ArkUI_EnterKeyType,
            InputKind::Area => (ArkUI_NodeAttributeType_NODE_TEXT_AREA_ENTER_KEY_TYPE, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEW_LINE),
        };
        let item = Self::get_attr(node, attribute);
        if item.is_null() {
            return default;
        }
        // SAFETY: `item` is live for the call.
        unsafe { (*(*item).value.add(0)).i32_ as ArkUI_EnterKeyType }
    }

    /// `UpdateInputNodeMaxLength`.
    fn update_max_length(&self, max_length: i32) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_max_length(node, max_length),
            InputKind::Area => node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_MAX_LENGTH, &node::nums(&[node::num_i(max_length)])),
        }
    }

    /// `UpdateInputNodeFocusStatus`.
    fn update_focus_status(&self, status: i32) {
        view_util::input_focus_status(self.base.node(), status);
    }

    /// `GetInputNodeSelectionStartPosition`.
    fn get_selection_start_position(&self) -> u32 {
        match self.kind {
            InputKind::Field => view_util::get_input_selection_start(self.base.node()).max(0) as u32,
            InputKind::Area => {
                let item = Self::get_attr(self.base.node(), ArkUI_NodeAttributeType_NODE_TEXT_AREA_TEXT_SELECTION);
                if item.is_null() {
                    return 0;
                }
                // SAFETY: `item` is live for the call.
                unsafe { (*(*item).value.add(0)).i32_ }.max(0) as u32
            }
        }
    }

    /// `UpdateInputNodeSelectionStartPosition` (collapses the selection).
    fn update_selection_start_position(&self, index: u32) {
        match self.kind {
            InputKind::Field => view_util::input_selection_start(self.base.node(), index as i32),
            InputKind::Area => self.update_selection_range(index as i32, index as i32),
        }
    }

    /// `UpdateInputNodeSelectionRange`.
    fn update_selection_range(&self, start: i32, end: i32) {
        let attribute = match self.kind {
            InputKind::Field => ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TEXT_SELECTION,
            InputKind::Area => ArkUI_NodeAttributeType_NODE_TEXT_AREA_TEXT_SELECTION,
        };
        node::set_attribute(self.base.node(), attribute, &node::nums(&[node::num_i(start), node::num_i(end)]));
    }

    /// `GetInputNodeTextSelectionRange` -> `(start, end)`.
    fn get_selection_range(&self) -> (u32, u32) {
        match self.kind {
            InputKind::Field => {
                let (s, e) = view_util::get_input_selection_range(self.base.node());
                (s.max(0) as u32, e.max(0) as u32)
            }
            InputKind::Area => {
                let item = Self::get_attr(self.base.node(), ArkUI_NodeAttributeType_NODE_TEXT_AREA_TEXT_SELECTION);
                if item.is_null() {
                    return (0, 0);
                }
                // SAFETY: `item` is live for the call.
                unsafe {
                    if (*item).size < 2 {
                        return (0, 0);
                    }
                    ((*(*item).value.add(0)).i32_.max(0) as u32, (*(*item).value.add(1)).i32_.max(0) as u32)
                }
            }
        }
    }

    /// `UpdateInputNodePlaceholderFont` (size, style, weight; px sizing when
    /// the font size must not follow the system scale).
    fn update_placeholder_font(&self, font_size: u32, font_weight: ArkUI_FontWeight) {
        let node = self.base.node();
        let (follow_system, font_size_px) = match self.root_ptr() {
            None => (true, 0.0),
            Some(root) => (
                font_size_scale_follow_system(&root),
                fp2px(&root, font_size as f64) as f32,
            ),
        };
        match self.kind {
            InputKind::Field => view_util::input_placeholder_font(node, font_size as f32, font_weight as i32, follow_system, font_size_px),
            InputKind::Area => {
                let mut size = font_size as f32;
                if !follow_system {
                    // SAFETY: `node` is live.
                    unsafe { node::node_api().setLengthMetricUnit.map(|set| set(node, ArkUI_LengthMetricUnit_ARKUI_LENGTH_METRIC_UNIT_PX)) };
                    size = font_size_px;
                }
                node::set_attribute(
                    node,
                    ArkUI_NodeAttributeType_NODE_TEXT_AREA_PLACEHOLDER_FONT,
                    &node::nums(&[node::num(size), node::num_i(ArkUI_FontStyle_ARKUI_FONT_STYLE_NORMAL as i32), node::num_i(font_weight as i32)]),
                );
                if !follow_system {
                    // SAFETY: `node` is live.
                    unsafe { node::node_api().setLengthMetricUnit.map(|set| set(node, ArkUI_LengthMetricUnit_ARKUI_LENGTH_METRIC_UNIT_DEFAULT)) };
                }
                node::set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_SIZE, &node::nums(&[node::num(font_size as f32)]));
                node::set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_WEIGHT, &node::nums(&[node::num_i(font_weight as i32)]));
            }
        }
    }

    /// `UpdateInputNodeContentText`.
    fn update_content_text(&self, text: &str) {
        let node = self.base.node();
        match self.kind {
            InputKind::Field => view_util::input_content_text(node, text),
            InputKind::Area => Self::set_string_attr(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_TEXT, text),
        }
    }

    /// `GetInputNodeContentText`.
    fn get_input_content_text(&self) -> String {
        match self.kind {
            InputKind::Field => view_util::get_input_content_text(self.base.node()),
            InputKind::Area => {
                let item = Self::get_attr(self.base.node(), ArkUI_NodeAttributeType_NODE_TEXT_AREA_TEXT);
                if item.is_null() {
                    return String::new();
                }
                // SAFETY: `item` is live; the string is NUL terminated.
                unsafe {
                    if (*item).string.is_null() {
                        return String::new();
                    }
                    std::ffi::CStr::from_ptr((*item).string).to_string_lossy().into_owned()
                }
            }
        }
    }

    // ---- lifecycle ----

    /// `DidInit`.
    pub(crate) fn init(&self) {
        let node = self.base.node();
        view_util::update_node_background_color(node, 0);
        view_util::update_node_border_radius(node, 0.0, 0.0, 0.0, 0.0);
        view_util::set_padding(node, 0.0, 0.0, 0.0, 0.0);
        let (font_size, font_weight) = self.with_state(|s| (s.font_size, s.font_weight));
        self.set_font(font_size as u32, font_weight);
        self.base.register_event(self.on_change_event());

        // The soft keyboard stays up on submit by default.
        let attribute = match self.kind {
            InputKind::Field => ArkUI_NodeAttributeType_NODE_TEXT_INPUT_BLUR_ON_SUBMIT,
            InputKind::Area => ArkUI_NodeAttributeType_NODE_TEXT_AREA_BLUR_ON_SUBMIT,
        };
        node::set_attribute(node, attribute, &node::nums(&[node::num_i(0)]));
    }

    /// `OnDestroy`.
    pub(crate) fn destroy(&self) {
        if self.callbacks().keyboard_height_changed.is_some() {
            self.remove_keyboard_listener();
        }
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).keyboard_height_changed = None;
    }

    // ---- text / caret ----

    /// `Focus`.
    pub(crate) fn focus(&self) {
        self.update_focus_status(1);
    }

    /// `Blur`.
    pub(crate) fn blur(&self) {
        self.update_focus_status(0);
    }

    /// `GetCursorIndex`.
    fn get_cursor_index(&self, callback: Option<RenderCallback>) {
        let Some(callback) = callback else { return };
        let mut map = Json::object();
        map.object_put("cursorIndex", &Json::int(self.get_selection_start_position() as i64));
        callback(map);
    }

    /// `SetCursorIndex`.
    fn set_cursor_index(&self, index: u32) {
        self.update_selection_start_position(index);
    }

    /// `GetContentText`.
    fn get_content_text(&self) -> String {
        self.get_input_content_text()
    }

    /// `SetContentText`.
    fn set_content_text(&self, text: &str) {
        self.update_content_text(text);
    }

    /// `SetFont` (including the placeholder font).
    fn set_font(&self, font_size: u32, font_weight: ArkUI_FontWeight) {
        self.update_placeholder_font(font_size, font_weight);
    }

    // ---- textInputState ----

    /// `SetTextInputStateInternal` (legacy nodes).
    fn set_text_input_state_internal(&self, json: &str) {
        let Ok(parsed) = Json::parse(json) else {
            return;
        };
        let parsed = parsed.as_ref();
        let get_string = |key: &str| parsed.get(key).map_or_else(String::new, |v| v.to_string_lossy());
        let get_int = |key: &str, default_value: i64| parsed.get(key).map_or(default_value, |v| v.to_int(default_value));

        let text = get_string(TEXT);
        if self.should_reject_programmatic_shortcode_input(&text) {
            self.notify_text_length_beyond_limit();
            self.notify_text_input_state_change();
            return;
        }

        // selection clamped to the UTF-16 length (like Android).
        let u16_len = utf16_length(&text) as i64;
        let selection_start = get_int("selectionStart", u16_len).clamp(0, u16_len) as i32;
        let selection_end = get_int("selectionEnd", selection_start as i64).clamp(selection_start as i64, u16_len) as i32;

        self.with_state(|s| s.is_setting_text_input_state = true);
        self.set_content_text(&text);

        // The node's setAttribute asynchronously fires onChange and resets
        // the caret to the end, which would swallow a synchronous selection
        // update: post it to the next loop and keep the guard up until then.
        let Some(weak) = self.self_weak.get().cloned() else {
            self.with_state(|s| s.is_setting_text_input_state = false);
            return;
        };
        kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
            let Some(me) = weak.upgrade() else { return };
            me.update_selection_range(selection_start, selection_end);
            me.with_state(|s| s.is_setting_text_input_state = false);
            if me.with_state(|s| s.length_limit_type) != -1 {
                me.notify_text_input_state_change();
            }
        }));
    }

    /// `CreateTextInputStateMap`.
    fn create_text_input_state_map(&self) -> Json {
        let text = self.get_content_text();
        let (range_start, range_end) = self.get_selection_range();
        let u16_len = utf16_length(&text) as i32;
        let selection_start = (range_start as i32).min(u16_len).max(0);
        let selection_end = (range_end as i32).min(u16_len).max(selection_start);

        let mut map = Json::object();
        put_utf16(&mut map, "text", &text);
        map.object_put("selectionStart", &Json::int(selection_start as i64));
        map.object_put("selectionEnd", &Json::int(selection_end as i64));
        map.object_put("compositionStart", &Json::int(NO_COMPOSITION as i64));
        map.object_put("compositionEnd", &Json::int(NO_COMPOSITION as i64));
        let limit_type = self.with_state(|s| s.length_limit_type);
        if limit_type != -1 {
            map.object_put("length", &Json::int(calculate_text_length(limit_type, &text, 0, 0) as i64));
        }
        map
    }

    /// `GetTextInputStateInternal`.
    fn get_text_input_state_internal(&self, callback: Option<RenderCallback>) {
        if let Some(callback) = callback {
            callback(self.create_text_input_state_map());
        }
    }

    /// `NotifyTextInputStateChange`.
    fn notify_text_input_state_change(&self) {
        if self.with_state(|s| s.is_setting_text_input_state) {
            return;
        }
        if let Some(callback) = self.callbacks().text_input_state_change {
            callback(self.create_text_input_state_map());
        }
    }

    /// `NotifySelectionChange`.
    fn notify_selection_change(&self) {
        if self.with_state(|s| s.is_setting_text_input_state) {
            return;
        }
        if let Some(callback) = self.callbacks().selection_change {
            callback(self.create_text_input_state_map());
        }
    }

    /// `OnTextSelectionChange`: the native selection change fires both the
    /// selection and the state callback (the state map re-reads the node).
    fn on_text_selection_change(&self) {
        self.notify_selection_change();
        self.notify_text_input_state_change();
    }

    /// `ShouldRejectProgrammaticShortcodeInput`: a programmatic write with
    /// a shortcode that would exceed the limit is rejected as a whole.
    fn should_reject_programmatic_shortcode_input(&self, text: &str) -> bool {
        let (limit_type, max_length) = self.with_state(|s| (s.length_limit_type, s.max_length));
        if limit_type < 0 || max_length <= 0 {
            return false;
        }
        if !contains_shortcode(text) {
            return false;
        }
        calculate_text_length(limit_type, text, 0, 0) > max_length
    }

    // ---- events ----

    /// `OnEvent`.
    pub(crate) fn handle_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type == self.on_change_event() {
            self.on_text_did_changed();
        } else if event_type == ArkUI_NodeEventType_NODE_ON_FOCUS {
            self.on_input_focus();
        } else if event_type == ArkUI_NodeEventType_NODE_ON_BLUR {
            self.on_input_blur();
        } else if event_type == self.on_submit_event() {
            self.on_input_return();
        } else if event_type == self.on_will_insert_event() {
            self.on_will_insert_text(event);
        } else if event_type == self.on_paste_event() {
            self.on_paste_text(event);
        } else if event_type == self.on_will_change_event() {
            self.on_will_change_text();
        } else if event_type == self.on_text_selection_change_event() {
            self.on_text_selection_change();
        } else if event_type == ArkUI_NodeEventType_NODE_ON_DRAG_ENTER {
            self.with_state(|s| s.drag_entered = true);
        } else if event_type == ArkUI_NodeEventType_NODE_ON_DRAG_LEAVE {
            self.with_state(|s| s.drag_entered = false);
        }
    }

    /// `OnTextDidChanged`.
    fn on_text_did_changed(&self) {
        let (limit_type, max_length, drag_entered) = self.with_state(|s| (s.length_limit_type, s.max_length, s.drag_entered));
        if limit_type == LENGTH_LIMIT_UNSET {
            // legacy behaviour
            self.limit_input_content_text_in_max_length();
        } else if max_length != -1 && (drag_entered || sdk_api_version() < 20) {
            // drag & drop, and API < 20 without ON_WILL_CHANGE
            self.limit_input_content_text_in_max_length();
            self.with_state(|s| s.drag_entered = false);
        }
        let limit_type = self.with_state(|s| s.length_limit_type);
        if let Some(callback) = self.callbacks().text_did_change {
            let text = self.get_content_text();
            let mut map = Json::object();
            put_utf16(&mut map, "text", &text);
            if limit_type != -1 {
                map.object_put("length", &Json::int(calculate_text_length(limit_type, &text, 0, 0) as i64));
            }
            callback(map);
        }
        // Same moment as Android: textInputStateChange follows textDidChange
        // (suppressed while the view writes its own state).
        self.notify_text_input_state_change();
    }

    /// `OnInputFocus`.
    fn on_input_focus(&self) {
        if let Some(callback) = self.callbacks().input_focus {
            let mut map = Json::object();
            put_utf16(&mut map, "text", &self.get_content_text());
            callback(map);
        }
    }

    /// `OnInputBlur`.
    fn on_input_blur(&self) {
        if let Some(callback) = self.callbacks().input_blur {
            let mut map = Json::object();
            put_utf16(&mut map, "text", &self.get_content_text());
            callback(map);
        }
    }

    /// `OnInputReturn`.
    fn on_input_return(&self) {
        let callbacks = self.callbacks();
        let Some(callback) = callbacks.input_return else { return };
        let mut map = Json::object();
        put_utf16(&mut map, "text", &self.get_content_text());
        map.object_put("ime_action", &Json::string(convert_enter_key_type_to_string(self.get_enter_key_type())));
        callback(map);

        // Force the soft keyboard closed.
        if self.with_state(|s| s.auto_hide_keyboard_on_ime_action) {
            self.update_focus_status(0);
        }
    }

    // ---- length limits ----

    /// `LimitInputContentTextInMaxLength`.
    fn limit_input_content_text_in_max_length(&self) -> bool {
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length < 0 {
            return false;
        }
        if limit_type == LENGTH_LIMIT_UNSET {
            // legacy behaviour: code points
            let mut points = kr_codec::utf::to_utf32(self.get_content_text().as_bytes());
            if points.len() as i32 > max_length {
                points.truncate(max_length.max(0) as usize);
                self.set_content_text(&kr_codec::utf::utf32_to_utf8(&points));
                self.notify_text_length_beyond_limit();
                return true;
            }
            return false;
        }
        let dest_text = self.get_content_text();
        let cursor_index = self.get_selection_start_position();
        if calculate_text_length(limit_type, &dest_text, 0, 0) > max_length {
            hilog::debug("InputContent beyond limit");
            self.notify_text_length_beyond_limit();
            let u8position = utf8_byte_count(&dest_text, 0, cursor_index as usize);
            let mut head = dest_text[..u8position].to_owned();
            let tail = dest_text[u8position..].to_owned();
            filter_source(&mut head, &tail, 0, 0, max_length, limit_type);
            self.set_content_text(&format!("{head}{tail}"));
            let pos = utf16_length(&head) as u32;
            let Some(weak) = self.self_weak.get().cloned() else { return true };
            kr_thread::main_thread::run_on_main_thread(
                Box::new(move || {
                    if let Some(me) = weak.upgrade() {
                        me.set_cursor_index(pos);
                    }
                }),
                0,
            );
            return true;
        }
        false
    }

    /// `NotifyTextLengthBeyondLimit`.
    fn notify_text_length_beyond_limit(&self) {
        if let Some(callback) = self.callbacks().text_length_beyond_limit {
            callback(Json::object());
        }
    }

    /// `SetupLengthInputFilter`.
    fn setup_length_input_filter(&self) {
        if self.with_state(|s| s.length_limit_type == LENGTH_LIMIT_UNSET || s.length_input_filter) {
            return;
        }
        self.with_state(|s| s.length_input_filter = true);
        self.base.register_event(self.on_will_insert_event());
        self.base.register_event(self.on_paste_event());
        self.base.register_event(self.on_will_change_event());
        self.base.register_event(ArkUI_NodeEventType_NODE_ON_DRAG_ENTER);
        self.base.register_event(ArkUI_NodeEventType_NODE_ON_DRAG_LEAVE);
    }

    /// `DoResetMaxLength`.
    fn do_reset_max_length(&self) {
        let node = self.base.node();
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length == -1 {
            match self.kind {
                InputKind::Field => view_util::reset_input_max_length(node),
                InputKind::Area => node::reset_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_AREA_MAX_LENGTH),
            }
        } else if limit_type == LENGTH_LIMIT_UNSET {
            // legacy: let the callback truncate, or limit directly
            let has_callback = self.callbacks().text_length_beyond_limit.is_some();
            self.update_max_length(if has_callback { 10000000 } else { max_length });
        } else {
            // The node limits by UTF-16 units: convert.
            let mut limit = max_length as usize;
            if limit_type == LENGTH_LIMIT_CHARACTER {
                limit *= 2; // worst case: two units per character
            }
            if self.callbacks().text_length_beyond_limit.is_some() {
                limit += 2; // one more character so the callback still fires
            }
            self.update_max_length(limit as i32);
        }
    }

    /// `DelayResetMaxLength`: 100 ms later (empirical: shorter does not cut
    /// long pastes on API 20).
    fn delay_reset_max_length(&self) {
        let Some(weak) = self.self_weak.get().cloned() else { return };
        kr_thread::main_thread::run_on_main_thread(
            Box::new(move || {
                if let Some(me) = weak.upgrade() {
                    me.do_reset_max_length();
                }
            }),
            DELAY_RESET_MAX_LENGTH_MS,
        );
    }

    /// `OnWillChangeText`: IME candidate switching can bypass the insert
    /// filter (API >= 20); drag & drop is handled by ON_DID_CHANGE.
    fn on_will_change_text(&self) {
        let (max_length, limit_type, drag_entered) = self.with_state(|s| (s.max_length, s.length_limit_type, s.drag_entered));
        if max_length != -1 && limit_type != -1 && !drag_entered {
            self.limit_input_content_text_in_max_length();
        }
    }

    /// `OnWillInsertText`: filters the typed text before it is inserted.
    fn on_will_insert_text(&self, event: *mut ArkUI_NodeEvent) {
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length != -1 && limit_type != -1 {
            let mut buffer = vec![0u8; MAX_INSERT_LENGTH];
            let mut size = MAX_INSERT_LENGTH as i32;
            let mut p_buffer = buffer.as_mut_ptr() as *mut c_char;
            // SAFETY: `event` is live; the buffer has room for `size` bytes.
            unsafe { OH_ArkUI_NodeEvent_GetStringValue(event, 0, &mut p_buffer, &mut size) };
            // ArkUI copies at most MAX_INSERT_LENGTH - 1 bytes, possibly
            // cutting a UTF-8 tail: drop it before decoding.
            let bytes: Vec<u8> = buffer.iter().take(MAX_INSERT_LENGTH - 1).copied().collect();
            let boundary = kr_codec::utf::scan_utf8_boundary(&bytes);
            // Trimming the tail may shorten the buffer below the cap: keep
            // the "full buffer" state so the temporary limit path still runs.
            let insert_buffer_truncated = boundary.length >= MAX_INSERT_LENGTH - 1;
            let mut source = String::from_utf8_lossy(&bytes[..boundary.boundary]).into_owned();
            let dest_text = self.get_content_text();
            let (range_start, range_end) = self.get_selection_range();
            let filtered = filter_source(&mut source, &dest_text, range_start as usize, range_end as usize, max_length, limit_type);
            if filtered || insert_buffer_truncated {
                if filtered {
                    hilog::debug("OnWillInsertText beyond limit");
                    self.notify_text_length_beyond_limit();
                    if source.is_empty() {
                        // block the insert
                        let ret = [ArkUI_NumberValue { i32_: 0 }];
                        // SAFETY: `event` is live; `ret` is live for the call.
                        unsafe { OH_ArkUI_NodeEvent_SetReturnNumberValue(event, ret.as_ptr() as *mut ArkUI_NumberValue, 1) };
                        return;
                    }
                }
                let real_max_length = (utf16_length(&dest_text) as i64 - (range_end as i64 - range_start as i64) + utf16_length(&source) as i64) as i32;
                self.update_max_length(real_max_length);
                self.delay_reset_max_length();
            }
        }
        // allow the insert
        let ret = [ArkUI_NumberValue { i32_: 1 }];
        // SAFETY: `event` is live; `ret` is live for the call.
        unsafe { OH_ArkUI_NodeEvent_SetReturnNumberValue(event, ret.as_ptr() as *mut ArkUI_NumberValue, 1) };
    }

    /// `OnPasteText`: filters the pasted text (the full buffer; the
    /// semantic truncation happens in `filter_source`).
    fn on_paste_text(&self, event: *mut ArkUI_NodeEvent) {
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length == -1 || limit_type == -1 {
            return;
        }
        // SAFETY: `event` is live for the callback.
        let async_event = unsafe { OH_ArkUI_NodeEvent_GetStringAsyncEvent(event) };
        if async_event.is_null() {
            return;
        }
        // SAFETY: the async event is live and its string NUL terminated.
        let paste_text = unsafe { c_str((*async_event).pStr).into_owned() };
        let mut paste_text = paste_text;
        let dest_text = self.get_content_text();
        let (range_start, range_end) = self.get_selection_range();
        let filtered = filter_source(&mut paste_text, &dest_text, range_start as usize, range_end as usize, max_length, limit_type);
        if filtered {
            hilog::debug("OnPasteText beyond limit");
            self.notify_text_length_beyond_limit();
            let real_max_length =
                (utf16_length(&dest_text) as i64 - (range_end as i64 - range_start as i64) + utf16_length(&paste_text) as i64) as i32;
            self.update_max_length(real_max_length);
            self.delay_reset_max_length();
        }
    }

    // ---- keyboard height ----

    fn add_keyboard_listener(&self, callback: RenderCallback) {
        let Some(root) = self.root_ptr() else {
            return;
        };
        self.remove_keyboard_listener();
        let ctx = Box::into_raw(Box::new(KeyboardListener { callback })) as *mut c_void;
        *self.keyboard_ctx.lock().unwrap_or_else(|p| p.into_inner()) = KeyboardCtx(ctx);
        let key = self.keyboard_key();
        // SAFETY: `ctx` lives until the removal.
        unsafe { add_keyboard_listener(&root, &key, on_keyboard_height, ctx) };
    }

    fn remove_keyboard_listener(&self) {
        let ctx = std::mem::replace(&mut *self.keyboard_ctx.lock().unwrap_or_else(|p| p.into_inner()), KeyboardCtx(ptr::null_mut())).0;
        if ctx.is_null() {
            return;
        }
        if let Some(root) = self.root_ptr() {
            let key = self.keyboard_key();
            remove_keyboard_listener(&root, &key);
        }
        // SAFETY: the box was created in `add_keyboard_listener`.
        drop(unsafe { Box::from_raw(ctx as *mut KeyboardListener) });
    }

    // ---- props / methods ----

    /// `SetProp`. Returns `false` for the base props.
    pub(crate) fn handle_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        match key {
            TEXT => {
                self.set_content_text(&to_string(value));
                true
            }
            PLACEHOLDER => {
                self.update_placeholder(&to_string(value));
                true
            }
            PLACEHOLDER_COLOR => {
                self.update_placeholder_color(convert_to_hex_color(&to_string(value)));
                true
            }
            FONT_SIZE => {
                let font_size = to_double(value) as f32;
                self.with_state(|s| s.font_size = font_size);
                let weight = self.with_state(|s| s.font_weight);
                self.set_font(font_size as u32, weight);
                true
            }
            FONT_WEIGHT => {
                let scale = self.font_weight_scale();
                let weight = view_util::convert_font_weight_common(to_int(value), scale) as ArkUI_FontWeight;
                self.with_state(|s| s.font_weight = weight);
                let font_size = self.with_state(|s| s.font_size);
                self.set_font(font_size as u32, weight);
                true
            }
            COLOR => {
                self.update_color(convert_to_hex_color(&to_string(value)));
                true
            }
            TINT_COLOR => {
                self.update_caret_color(convert_to_hex_color(&to_string(value)));
                true
            }
            SELECTION_COLOR => {
                self.update_selection_color(convert_to_hex_color(&to_string(value)));
                true
            }
            TEXT_ALIGN => {
                self.update_text_align(&to_string(value));
                true
            }
            EDITABLE => {
                let focusable = value.is_some_and(|v| v.to_bool(false));
                self.with_state(|s| s.focusable = focusable);
                self.update_focusable(to_int(value));
                true
            }
            KEYBOARD_TYPE => {
                self.update_keyboard_type(&to_string(value));
                true
            }
            RETURN_KEY_TYPE => {
                self.update_enter_key_type(&to_string(value));
                true
            }
            LENGTH_LIMIT_TYPE => {
                self.with_state(|s| s.length_limit_type = to_int(value));
                if self.with_state(|s| s.max_length != -1) {
                    self.do_reset_max_length();
                    self.limit_input_content_text_in_max_length();
                    self.setup_length_input_filter();
                }
                true
            }
            MAX_TEXT_LENGTH => {
                self.with_state(|s| s.max_length = to_int(value));
                self.do_reset_max_length();
                self.limit_input_content_text_in_max_length();
                self.setup_length_input_filter();
                true
            }
            AUTO_HIDE_KEYBOARD_ON_IME_ACTION => {
                let v = value.is_some_and(|v| v.to_bool(false));
                self.with_state(|s| s.auto_hide_keyboard_on_ime_action = v);
                true
            }
            TEXT_INPUT_STATE => {
                self.set_text_input_state_internal(&to_string(value));
                true
            }
            // ---- events ----
            EVENT_TEXT_DID_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).text_did_change = event;
                self.base.register_event(ArkUI_NodeEventType_NODE_ON_FOCUS);
                self.base.register_event(ArkUI_NodeEventType_NODE_ON_BLUR);
                true
            }
            EVENT_INPUT_FOCUS => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).input_focus = event;
                self.base.register_event(ArkUI_NodeEventType_NODE_ON_FOCUS);
                true
            }
            EVENT_INPUT_BLUR => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).input_blur = event;
                self.base.register_event(ArkUI_NodeEventType_NODE_ON_BLUR);
                true
            }
            EVENT_INPUT_RETURN => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).input_return = event;
                self.base.register_event(self.on_submit_event());
                true
            }
            EVENT_TEXT_LENGTH_BEYOND_LIMIT => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).text_length_beyond_limit = event;
                self.do_reset_max_length();
                true
            }
            EVENT_KEYBOARD_HEIGHT_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).keyboard_height_changed = event.clone();
                if let Some(callback) = event {
                    self.add_keyboard_listener(callback);
                }
                true
            }
            EVENT_TEXT_INPUT_STATE_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).text_input_state_change = event;
                // ON_CHANGE is registered by default.
                true
            }
            EVENT_SELECTION_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).selection_change = event;
                self.base.register_event(self.on_text_selection_change_event());
                true
            }
            _ => false,
        }
    }

    /// `CallMethod`; `false` leaves the method to the base.
    pub(crate) fn handle_call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        match method {
            METHOD_FOCUS => self.focus(),
            METHOD_BLUR => self.blur(),
            METHOD_SET_TEXT => self.set_content_text(&to_string(params)),
            METHOD_GET_CURSOR_INDEX => self.get_cursor_index(callback),
            METHOD_SET_CURSOR_INDEX => self.set_cursor_index(to_int(params).max(0) as u32),
            METHOD_SET_TEXT_INPUT_STATE => self.set_text_input_state_internal(&to_string(params)),
            METHOD_GET_TEXT_INPUT_STATE => self.get_text_input_state_internal(callback),
            _ => return false,
        }
        true
    }
}

impl Default for KRTextFieldView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRTextFieldView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn create_node(&self) -> Node {
        let ty = match self.kind {
            InputKind::Field => ArkUI_NodeType_ARKUI_NODE_TEXT_INPUT,
            InputKind::Area => ArkUI_NodeType_ARKUI_NODE_TEXT_AREA,
        };
        node::create_node(ty)
    }

    fn did_init(&self) {
        self.init();
    }

    fn on_destroy(&self) {
        self.destroy();
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        self.handle_set_prop(key, value, event)
    }

    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        self.handle_event(event, event_type);
    }

    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        self.handle_call_method(method, params, callback)
    }
}

impl View for KRTextFieldView {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcode_detection_matches_the_cpp_regex() {
        assert!(contains_shortcode("a [smile] b"));
        assert!(contains_shortcode("[a-b_C9]"));
        assert!(!contains_shortcode("[]"));
        assert!(!contains_shortcode("[a b]"));
        assert!(!contains_shortcode("[smile"));
        assert!(!contains_shortcode("smile]"));
        assert!(!contains_shortcode("[\u{4e2d}]"));
    }

    #[test]
    fn legacy_state_defaults() {
        let state = LegacyState::default();
        assert_eq!(state.font_size, 15.0);
        assert_eq!(state.max_length, -1);
        assert_eq!(state.length_limit_type, -1);
        assert!(state.focusable);
        assert!(!state.is_setting_text_input_state);
    }
}
