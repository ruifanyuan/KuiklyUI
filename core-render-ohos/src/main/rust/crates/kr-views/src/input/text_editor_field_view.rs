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

//! Port of `expand/components/input/KRTextEditorFieldView.{h,cpp}`: the
//! single-line input built on `ARKUI_NODE_TEXT_EDITOR` (API 24). Like the
//! C++, this view is not registered on its own; `KRTextEditorAreaView`
//! builds on it with `single_line == false` and `intercept_newline == false`.

use std::any::Any;
use std::os::raw::c_void;
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::value::{to_double, to_int, to_string, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;
use kr_ffi::hilog;
use kr_json::Json;
use kr_util::convert_to_hex_color;

use super::text_editor_common::*;
use super::*;
use crate::node;
use crate::view::ViewBase;
use crate::view_util;

/// `OH_ArkUI_NodeEvent_SetReturnNumberValue(event, {value}, 1)`.
fn set_return_number(event: *mut ArkUI_NodeEvent, value: i32) {
    let ret = [ArkUI_NumberValue { i32_: value }];
    // SAFETY: `event` is live for the callback; `ret` is live for the call.
    unsafe { OH_ArkUI_NodeEvent_SetReturnNumberValue(event, ret.as_ptr() as *mut ArkUI_NumberValue, 1) };
}

/// The keyboard listener's context: the callback to fire, boxed so the C
/// trampoline can carry it.
struct KeyboardListener {
    callback: RenderCallback,
}

/// The boxed `KeyboardListener` pointer (main thread only).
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

/// `KRTextEditorFieldView`.
pub struct KRTextEditorFieldView {
    base: ViewBase,
    state: Mutex<TextEditorState>,
    callbacks: Mutex<EditorCallbacks>,
    /// `keyboard_height_changed_callback_` registration (freed on removal).
    keyboard_ctx: Mutex<KeyboardCtx>,
    single_line: bool,
    self_weak: OnceLock<Weak<KRTextEditorFieldView>>,
}

impl KRTextEditorFieldView {
    /// A fresh single-line view; use [`KRTextEditorFieldView::create`] to
    /// wire the hooks.
    pub fn new() -> KRTextEditorFieldView {
        Self::with_mode(true)
    }

    /// `KRTextEditorAreaView` builds on a multi-line field.
    pub(crate) fn with_mode(single_line: bool) -> KRTextEditorFieldView {
        KRTextEditorFieldView {
            base: ViewBase::new(),
            state: Mutex::new(TextEditorState::default()),
            callbacks: Mutex::new(EditorCallbacks::default()),
            keyboard_ctx: Mutex::new(KeyboardCtx(ptr::null_mut())),
            single_line,
            self_weak: OnceLock::new(),
        }
    }

    /// Records the field's own weak handle for the deferred tasks; the
    /// owning area view binds its hooks into `base` separately.
    pub(crate) fn wire_self(view: &Arc<KRTextEditorFieldView>) {
        let _ = view.self_weak.set(Arc::downgrade(view));
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRTextEditorFieldView>`.
    pub fn of(view: &dyn View) -> Option<&KRTextEditorFieldView> {
        (view as &dyn Any).downcast_ref::<KRTextEditorFieldView>()
    }

    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&mut TextEditorState) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// A copy of the styling state (used before every ArkUI call).
    pub(crate) fn style(&self) -> EditorStyle {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).style.clone()
    }

    pub(crate) fn controller(&self) -> Option<Controller> {
        self.style().controller
    }

    fn callbacks(&self) -> EditorCallbacks {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// `IsSingleLine`.
    fn is_single_line(&self) -> bool {
        self.single_line
    }

    /// `InterceptNewline`: single line rejects newlines, multi-line allows them.
    fn intercept_newline(&self) -> bool {
        self.single_line
    }

    /// The page root pointer (for the C++ config / keyboard bridges).
    fn root_ptr(&self) -> Option<RootPtr> {
        self.base.root().map(|r| r.ptr())
    }

    /// `Config()->GetFontWeightScale()` (1.0 without a root).
    pub(crate) fn font_weight_scale(&self) -> f32 {
        let root = self.root_ptr();
        if root.is_none() {
            return 1.0;
        }
        font_weight_scale(&root.unwrap())
    }

    /// The view tag as the keyboard listener key (`GetViewTag()->toString()`).
    fn keyboard_key(&self) -> String {
        self.base.view_tag().to_string()
    }

    // ---- lifecycle ----

    /// `DidInit`.
    pub(crate) fn init(&self) {
        let node = self.base.node();
        if node.is_null() {
            return;
        }
        // Transparent, square, no padding: the system default has an
        // asymmetric vertical padding that would offset the centred text.
        view_util::update_node_background_color(node, 0);
        view_util::update_node_border_radius(node, 0.0, 0.0, 0.0, 0.0);
        view_util::set_padding(node, 0.0, 0.0, 0.0, 0.0);

        update_single_line(node, self.is_single_line());

        self.init_controller_if_needed();

        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE);
        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_COPY);
        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE);
        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_PASTE);

        apply_typing_style(&self.style());

        // Vertical centring of the text container (shared with Text since
        // API 21; a non-zero result just means the node type ignores it).
        node::set_attribute(
            node,
            ArkUI_NodeAttributeType_NODE_TEXT_CONTENT_ALIGN,
            &node::nums(&[node::num_i(ArkUI_TextContentAlign_ARKUI_TEXT_CONTENT_ALIGN_TOP as i32)]),
        );
        hilog::debug("KRTextEditorFieldView initialized (ARKUI_NODE_TEXT_EDITOR)");
    }

    /// `OnDestroy`.
    pub(crate) fn destroy(&self) {
        if self.callbacks().keyboard_height_changed.is_some() {
            self.remove_keyboard_listener();
        }
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).keyboard_height_changed = None;
        let controller = self.with_state(|s| s.style.controller.take());
        if let (Some(api), Some(controller)) = (text_editor_api(), controller) {
            // SAFETY: the controller was created by `init_controller_if_needed`.
            unsafe { (api.controller_destroy)(controller.0) };
        }
    }

    /// `InitControllerIfNeeded`: creates the styled string controller and
    /// binds it to the node.
    fn init_controller_if_needed(&self) {
        if self.controller().is_some() {
            return;
        }
        let Some(api) = text_editor_api() else { return };
        // SAFETY: plain SDK constructor.
        let controller = unsafe { (api.controller_create)() };
        if controller.is_null() {
            return;
        }
        let item = ArkUI_AttributeItem {
            value: ptr::null(),
            size: 0,
            string: ptr::null(),
            object: controller as *mut c_void,
        };
        node::set_attribute(self.base.node(), ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_STYLED_STRING_CONTROLLER, &item);
        let assets_dir = self.assets_dir();
        self.with_state(|s| {
            s.style.controller = Some(Controller(controller));
            s.assets_dir = assets_dir;
        });
    }

    /// `Config()->GetAssetsDir()` through the image bridge (shared helper).
    fn assets_dir(&self) -> String {
        let Some(root) = self.root_ptr() else {
            return String::new();
        };
        assets_dir(&root)
    }

    // ---- text / caret ----

    /// `SetContentText`: writes `text` and replays `textDidChange` (writing
    /// through the controller does not bounce ON_DID_CHANGE back).
    pub(crate) fn set_content_text(&self, text: &str) {
        if self.with_state(|s| s.cached_text == text) {
            return; // idempotent
        }
        let spans = set_styled_text(&self.style(), text);
        self.with_state(|s| {
            s.image_spans = spans;
            s.cached_text = text.to_owned();
        });
        apply_typing_style(&self.style());
        self.on_text_did_changed();
    }

    /// `SetContentTextSilent`: internal write without the callback (the
    // outer `OnTextDidChanged` sends one).
    fn set_content_text_silent(&self, text: &str) {
        if self.with_state(|s| s.cached_text == text) {
            return;
        }
        let spans = set_styled_text(&self.style(), text);
        self.with_state(|s| {
            s.image_spans = spans;
            s.cached_text = text.to_owned();
        });
        apply_typing_style(&self.style());
    }

    /// `GetContentText` (the ArkUI flat text).
    pub(crate) fn get_content_text(&self) -> String {
        get_styled_text(&self.style())
    }

    /// `GetSelectionStartPosition`: the selection start, else the caret.
    pub(crate) fn get_selection_start_position(&self) -> u32 {
        let style = self.style();
        if style.controller.is_none() {
            return 0;
        }
        if let Some((start, end)) = controller_selection(&style) {
            if start != end {
                return start;
            }
        }
        get_caret_offset(&style).max(0) as u32
    }

    /// `SetSelectionStartPosition`.
    pub(crate) fn set_selection_start_position(&self, index: u32) {
        set_caret_offset(&self.style(), index as i32);
    }

    /// `Focus`.
    pub(crate) fn focus(&self) {
        update_focus_status(self.base.node(), true);
    }

    /// `Blur`: `StopEditing` through the controller, else the focus status.
    pub(crate) fn blur(&self) {
        let style = self.style();
        match (text_editor_api(), style.controller) {
            (Some(api), Some(controller)) => {
                // SAFETY: the controller is live.
                unsafe { (api.stop_editing)(controller.0) };
            }
            _ => update_focus_status(self.base.node(), false),
        }
    }

    /// `GetCursorIndex`.
    fn get_cursor_index(&self, callback: Option<RenderCallback>) {
        let Some(callback) = callback else { return };
        let pos = self.get_selection_start_position();
        let mut map = Json::object();
        map.object_put("cursorIndex", &Json::int(pos as i64));
        callback(map);
    }

    /// `SetCursorIndex`.
    pub(crate) fn set_cursor_index(&self, index: u32) {
        self.set_selection_start_position(index);
    }

    // ---- events ----

    /// `OnEvent`.
    #[allow(non_upper_case_globals)]
    pub(crate) fn handle_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        match event_type {
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE => self.on_text_did_changed(),
            ArkUI_NodeEventType_NODE_ON_FOCUS => self.on_input_focus(),
            ArkUI_NodeEventType_NODE_ON_BLUR => self.on_input_blur(),
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SUBMIT => self.on_input_return(),
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE => self.on_will_change_text(event),
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_PASTE => self.on_paste_text(event),
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_COPY => self.on_copy_text(event),
            ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SELECTION_CHANGE => self.on_selection_changed(),
            _ => {}
        }
    }

    /// `OnTextDidChanged`: rebuilds the raw text from the flat text and
    /// fires `textDidChange` + `textInputStateChange`.
    pub(crate) fn on_text_did_changed(&self) {
        let (setting, limit_type, max_length) = self.with_state(|s| (s.is_setting_text_input_state, s.length_limit_type, s.max_length));
        if setting {
            return;
        }
        // No lengthLimitType: the node attribute constrains; otherwise the
        // WILL_CHANGE interception + this post-fix truncate.
        if limit_type == LENGTH_LIMIT_UNSET || max_length != -1 {
            self.limit_input_content_text_in_max_length();
        }

        // Read the flat selection first: on a deletion of consecutive
        // placeholders it tells which one went away.
        let new_flat = self.get_content_text();
        let (mut fs, mut fe) = (u32::MAX, u32::MAX);
        let style = self.style();
        if style.controller.is_some() {
            if let Some((s, e)) = controller_selection(&style) {
                (fs, fe) = (s, e);
                if fs == fe {
                    let caret = get_caret_offset(&style);
                    if caret >= 0 {
                        fs = caret as u32;
                        fe = caret as u32;
                    }
                }
            }
        }
        let text = self.with_state(|s| {
            let text = rebuild_raw_after_user_edit(s, &new_flat, fs, fe);
            s.cached_text = text.clone();
            text
        });
        let callbacks = self.callbacks();
        if let Some(callback) = callbacks.text_did_change.clone() {
            let mut map = Json::object();
            put_utf16(&mut map, "text", &text);
            if limit_type != -1 {
                let spans = self.with_state(|s| s.image_spans.clone());
                let length = calculate_rendered_text_length(limit_type, &spans, &text);
                map.object_put("length", &Json::int(length as i64));
            }
            callback(map);
            self.with_state(|s| s.pending_text_did_change = false);
        } else {
            // Only textDidChange decides the pending flag.
            self.with_state(|s| s.pending_text_did_change = true);
        }
        if callbacks.text_input_state_change.is_some() {
            self.emit_text_input_state_change();
            self.with_state(|s| s.pending_text_input_state_change = false);
        } else {
            self.with_state(|s| s.pending_text_input_state_change = true);
        }
    }

    /// `OnInputFocus`.
    fn on_input_focus(&self) {
        let callback = self.callbacks().input_focus;
        let Some(callback) = callback else { return };
        let mut map = Json::object();
        put_utf16(&mut map, "text", &self.with_state(|s| s.cached_text.clone()));
        callback(map);
    }

    /// `OnInputBlur`.
    fn on_input_blur(&self) {
        let callback = self.callbacks().input_blur;
        let Some(callback) = callback else { return };
        let mut map = Json::object();
        put_utf16(&mut map, "text", &self.with_state(|s| s.cached_text.clone()));
        callback(map);
    }

    /// `OnInputReturn`.
    fn on_input_return(&self) {
        let callbacks = self.callbacks();
        let Some(callback) = callbacks.input_return else { return };
        let (text, enter_key_type) = self.with_state(|s| (s.cached_text.clone(), s.enter_key_type));
        let mut map = Json::object();
        put_utf16(&mut map, "text", &text);
        map.object_put("ime_action", &Json::string(convert_enter_key_type_to_string(enter_key_type)));
        callback(map);
        if self.with_state(|s| s.auto_hide_keyboard_on_ime_action) {
            self.blur();
        }
    }

    /// `OnSelectionChanged`.
    fn on_selection_changed(&self) {
        if self.with_state(|s| s.is_setting_text_input_state) {
            return;
        }
        self.emit_selection_change();
    }

    /// `EmitTextInputStateChange`.
    pub(crate) fn emit_text_input_state_change(&self) {
        let callback = self.callbacks().text_input_state_change;
        let Some(callback) = callback else { return };
        let payload = self.text_input_state_payload();
        callback(payload);
    }

    /// `EmitSelectionChange`.
    pub(crate) fn emit_selection_change(&self) {
        let callback = self.callbacks().selection_change;
        let Some(callback) = callback else { return };
        let payload = self.text_input_state_payload();
        callback(payload);
    }

    /// `BuildTextInputStatePayload`: the node text and selection are read
    /// before the state lock is taken (ArkUI may dispatch events inline).
    fn text_input_state_payload(&self) -> Json {
        let style = self.style();
        let flat = get_styled_text(&style);
        let selection = payload_selection(&style, &flat);
        self.with_state(|s| build_text_input_state_payload(s, &flat, selection))
    }

    // ---- textInputState protocol ----

    /// `SetTextInputStateInternal`.
    pub(crate) fn set_text_input_state_internal(&self, json: &str) {
        let parsed = parse_text_input_state_json(json);

        // Guard: the view writes, so none of the three callbacks may fire.
        self.with_state(|s| s.is_setting_text_input_state = true);

        // 1) Text: skip the write when unchanged (keeps spans / typing style).
        let text_changed = self.with_state(|s| parsed.text != s.cached_text);
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if text_changed && max_length >= 0 && limit_type != -1 && calculate_candidate_rendered_text_length(limit_type, &parsed.text) > max_length {
            self.notify_text_length_beyond_limit();
            self.with_state(|s| s.is_setting_text_input_state = false);
            self.emit_text_input_state_change();
            return;
        }
        if text_changed {
            let spans = set_styled_text(&self.style(), &parsed.text);
            self.with_state(|s| {
                s.image_spans = spans;
                s.cached_text = parsed.text.clone();
            });
            apply_typing_style(&self.style());
        }

        // 2) Selection: the business gives raw UTF-16 offsets; map them onto
        //    the flat text so the caret never lands inside a shortcode.
        let (flat_start, flat_end) = self.with_state(|s| {
            (
                raw_utf16_to_flat_utf16(&s.image_spans, parsed.selection_start),
                raw_utf16_to_flat_utf16(&s.image_spans, parsed.selection_end),
            )
        });

        if text_changed {
            // The SDK resets the caret to the end asynchronously after
            // SetStyledString, swallowing a synchronous SetSelection: defer
            // to the next loop and keep the guard up while doing so.
            let Some(weak) = self.self_weak.get().cloned() else {
                self.with_state(|s| s.is_setting_text_input_state = false);
                return;
            };
            kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
                let Some(me) = weak.upgrade() else { return };
                if me.controller().is_none() {
                    return;
                }
                me.with_state(|s| s.is_setting_text_input_state = true);
                // A pure caret takes the shorter SetCaretOffset path.
                if flat_start == flat_end {
                    set_caret_offset(&me.style(), flat_start as i32);
                } else {
                    set_selection_range(&me.style(), flat_start, flat_end);
                }
                me.with_state(|s| s.is_setting_text_input_state = false);
                if me.with_state(|s| s.length_limit_type) != -1 {
                    me.emit_text_input_state_change();
                }
            }));
        } else {
            // Unchanged text: the selection can be set synchronously.
            if flat_start == flat_end {
                set_caret_offset(&self.style(), flat_start as i32);
            } else {
                set_selection_range(&self.style(), flat_start, flat_end);
            }
        }
        self.with_state(|s| s.is_setting_text_input_state = false);
        // No callback here: the caller already knows the state it set.
    }

    /// `GetTextInputStateInternal`.
    fn get_text_input_state_internal(&self, callback: Option<RenderCallback>) {
        let Some(callback) = callback else { return };
        let payload = self.text_input_state_payload();
        callback(payload);
    }

    /// `OnWillChangeText`: rejects newlines (single line), rebuilds rich
    /// text when the replacement carries shortcodes, filters by length.
    fn on_will_change_text(&self, event: *mut ArkUI_NodeEvent) {
        if self.intercept_newline() {
            // SAFETY: `event` is the live WILL_CHANGE event being dispatched.
            let buf = unsafe { will_change_replacement_text(event) };
            if buf.contains('\n') {
                set_return_number(event, 0); // reject
                return;
            }
        }

        // SAFETY: as above.
        let (r_start, r_end) = unsafe { will_change_range_before(event) };

        // SAFETY: as above.
        let repl_str = unsafe { will_change_replacement_text(event) };
        if !repl_str.is_empty() && contains_image_span(&repl_str) {
            let (raw_start, raw_end) = self.with_state(|s| {
                (
                    flat_utf16_to_raw_utf16(&s.image_spans, r_start),
                    flat_utf16_to_raw_utf16(&s.image_spans, r_end),
                )
            });
            let cached = self.with_state(|s| s.cached_text.clone());
            let candidate_raw = replace_utf16_range(&cached, raw_start, raw_end, &repl_str);
            let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
            if max_length >= 0 && limit_type != -1 && calculate_candidate_rendered_text_length(limit_type, &candidate_raw) > max_length {
                self.notify_text_length_beyond_limit();
                set_return_number(event, 0);
                return;
            }

            let raw_cursor = raw_start + utf16_length(&repl_str) as u32;
            self.with_state(|s| s.is_setting_text_input_state = true);
            let spans = set_styled_text(&self.style(), &candidate_raw);
            self.with_state(|s| {
                s.image_spans = spans;
                s.cached_text = candidate_raw.clone();
            });
            apply_typing_style(&self.style());
            let Some(weak) = self.self_weak.get().cloned() else {
                set_return_number(event, 0);
                return;
            };
            let limit_type = self.with_state(|s| s.length_limit_type);
            kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
                let Some(me) = weak.upgrade() else { return };
                if me.controller().is_none() {
                    return;
                }
                let flat_cursor = me.with_state(|s| raw_utf16_to_flat_utf16(&s.image_spans, raw_cursor));
                set_caret_offset(&me.style(), flat_cursor as i32);
                me.with_state(|s| s.is_setting_text_input_state = false);
                let callbacks = me.callbacks();
                if let Some(callback) = callbacks.text_did_change {
                    let mut map = Json::object();
                    put_utf16(&mut map, "text", &candidate_raw);
                    if limit_type != -1 {
                        let spans = me.with_state(|s| s.image_spans.clone());
                        let length = calculate_rendered_text_length(limit_type, &spans, &candidate_raw);
                        map.object_put("length", &Json::int(length as i64));
                    }
                    callback(map);
                    me.with_state(|s| s.pending_text_did_change = false);
                } else {
                    me.with_state(|s| s.pending_text_did_change = true);
                }
                if callbacks.text_input_state_change.is_some() {
                    me.emit_text_input_state_change();
                    me.with_state(|s| s.pending_text_input_state_change = false);
                } else {
                    me.with_state(|s| s.pending_text_input_state_change = true);
                }
            }));
            set_return_number(event, 0);
            return;
        }

        // Length filter (only with a lengthLimitType): the insert cannot be
        // replaced here, so it is either rejected or truncated afterwards by
        // ON_DID_CHANGE.
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length != -1 && limit_type != -1 {
            // SAFETY: as above.
            let repl_str = unsafe { will_change_replacement_text(event) };
            let mut reject = false;
            if !repl_str.is_empty() {
                let dest = self.get_content_text();
                let mut tmp = repl_str;
                let (max_length, limit_type) = (max_length, limit_type);
                let changed = filter_source(&mut tmp, &dest, r_start as usize, r_end as usize, max_length, limit_type);
                if changed {
                    self.notify_text_length_beyond_limit();
                    if tmp.is_empty() {
                        reject = true;
                    }
                }
            }
            if reject {
                set_return_number(event, 0);
                return;
            }
        }

        // default: allow
        set_return_number(event, 1);
    }

    /// `OnPasteText`: ON_PASTE only allows / denies; shortcode pastes and
    /// length limits are handled by ON_WILL_CHANGE.
    fn on_paste_text(&self, _event: *mut ArkUI_NodeEvent) {}

    /// `OnCopyText`: exports the raw shortcode text of the selection.
    fn on_copy_text(&self, event: *mut ArkUI_NodeEvent) {
        let style = self.style();
        let cached = self.with_state(|s| s.cached_text.clone());
        let (mut flat_start, mut flat_end) = (0, 0);
        read_selection(&style, &cached, Some(&mut flat_start), Some(&mut flat_end));
        if flat_start == flat_end {
            set_return_number(event, 0);
            return;
        }

        let (original_raw, original_spans) = self.with_state(|s| (s.cached_text.clone(), s.image_spans.clone()));
        let raw_start = flat_utf16_to_raw_utf16(&original_spans, flat_start);
        let raw_end = flat_utf16_to_raw_utf16(&original_spans, flat_end);
        let selected_raw = replace_utf16_range(&original_raw, 0, raw_start, "");
        let selected_raw_bytes = utf8_byte_count(&selected_raw, 0, (raw_end - raw_start) as usize);
        let selected_raw = selected_raw[..selected_raw_bytes].to_owned();

        self.with_state(|s| s.is_setting_text_input_state = true);
        set_plain_styled_text(&self.style(), &selected_raw);
        set_selection_range(&self.style(), 0, utf16_length(&selected_raw) as u32);

        let Some(weak) = self.self_weak.get().cloned() else { return };
        kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
            let Some(me) = weak.upgrade() else { return };
            if me.controller().is_none() {
                return;
            }
            set_styled_text(&me.style(), &original_raw);
            me.with_state(|s| {
                // SetStyledText rebuilds the map; restore the recorded one.
                s.image_spans = original_spans.clone();
                s.cached_text = original_raw.clone();
            });
            apply_typing_style(&me.style());
            set_selection_range(&me.style(), flat_start, flat_end);
            me.with_state(|s| s.is_setting_text_input_state = false);
        }));

        set_return_number(event, 0);
    }

    // ---- max length ----

    /// `LimitInputContentTextInMaxLength`.
    pub(crate) fn limit_input_content_text_in_max_length(&self) -> bool {
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        if max_length < 0 {
            return false;
        }
        if limit_type == LENGTH_LIMIT_UNSET {
            // Legacy path: code points.
            let mut points = kr_codec::utf::to_utf32(self.get_content_text().as_bytes());
            if points.len() as i32 > max_length {
                points.truncate(max_length.max(0) as usize);
                self.set_content_text_silent(&kr_codec::utf::utf32_to_utf8(&points));
                self.notify_text_length_beyond_limit();
                return true;
            }
            return false;
        }
        let dest_text = self.get_content_text();
        let cursor = self.get_selection_start_position();
        if calculate_text_length(limit_type, &dest_text, 0, 0) > max_length {
            hilog::debug("InputContent beyond limit");
            self.notify_text_length_beyond_limit();
            let u8position = utf8_byte_count(&dest_text, 0, cursor as usize);
            let head = dest_text[..u8position].to_owned();
            let tail = dest_text[u8position..].to_owned();
            // Truncate the text before the caret against the text after it.
            let mut src = head;
            filter_source(&mut src, &tail, 0, 0, max_length, limit_type);
            let new_head = src;
            self.set_content_text_silent(&format!("{new_head}{tail}"));
            let new_pos = utf16_length(&new_head) as u32;
            let Some(weak) = self.self_weak.get().cloned() else { return true };
            kr_thread::main_thread::run_on_main_thread(Box::new(move || {
                if let Some(me) = weak.upgrade() {
                    me.set_cursor_index(new_pos);
                }
            }), 0);
            return true;
        }
        false
    }

    /// `NotifyTextLengthBeyondLimit`.
    pub(crate) fn notify_text_length_beyond_limit(&self) {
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
        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE);
        self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_PASTE);
    }

    /// `DoResetMaxLength`.
    pub(crate) fn do_reset_max_length(&self) {
        let node = self.base.node();
        let (max_length, limit_type) = self.with_state(|s| (s.max_length, s.length_limit_type));
        let has_callback = self.callbacks().text_length_beyond_limit.is_some();
        if max_length == -1 {
            reset_max_length_attr(node);
        } else if limit_type == LENGTH_LIMIT_UNSET {
            // Simple path: let the callback truncate, or limit directly.
            update_max_length_attr(node, if self.callbacks().text_length_beyond_limit.is_some() { 10000000 } else { max_length });
        } else {
            // The node attribute counts UTF-16 units: convert.
            let mut limit = max_length as usize;
            if limit_type == LENGTH_LIMIT_CHARACTER {
                limit *= 2; // worst case: 2 units per character
            }
            if has_callback {
                limit += 2; // one more character so the callback still fires
            }
            update_max_length_attr(node, limit as i32);
        }
    }

    /// `ApplyKeyboardType`: TEXT_EDITOR has no keyboard type attribute;
    /// anything but the default logs a warning (the legacy INPUT attribute
    /// crashes on this node type).
    pub(crate) fn apply_keyboard_type(&self, ty: &str) {
        if ty != "default" && !ty.is_empty() {
            hilog::debug(&format!(
                "KRTextEditorFieldView: keyboardType={ty} is not supported on ARKUI_NODE_TEXT_EDITOR (API 24+), fallback to default"
            ));
        }
    }

    /// `ApplyReturnKeyType`.
    fn apply_return_key_type(&self, ty: &str) {
        let ek = convert_to_enter_key_type(ty);
        self.with_state(|s| s.enter_key_type = ek);
        update_enter_key_type(self.base.node(), ek);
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
        let ctx = std::mem::replace(&mut *self.keyboard_ctx.lock().unwrap_or_else(|p| p.into_inner()), KeyboardCtx(ptr::null_mut()));
        if ctx.0.is_null() {
            return;
        }
        if let Some(root) = self.root_ptr() {
            let key = self.keyboard_key();
            remove_keyboard_listener(&root, &key);
        }
        // SAFETY: the box was created in `add_keyboard_listener`.
        drop(unsafe { Box::from_raw(ctx.0 as *mut KeyboardListener) });
    }

    // ---- props / methods ----

    /// `SetProp`. Returns `false` for the base props.
    pub(crate) fn handle_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let node = self.base.node();
        match key {
            TEXT => {
                self.set_content_text(&to_string(value));
                true
            }
            PLACEHOLDER => {
                self.with_state(|s| s.style.placeholder_text = to_string(value));
                apply_placeholder(node, &self.style());
                true
            }
            PLACEHOLDER_COLOR => {
                let color = convert_to_hex_color(&to_string(value));
                self.with_state(|s| {
                    s.style.placeholder_color = color;
                    s.style.placeholder_color_set = true;
                });
                apply_placeholder(node, &self.style());
                true
            }
            FONT_SIZE => {
                let size = to_double(value) as f32;
                self.with_state(|s| s.style.font_size = size);
                apply_typing_style(&self.style());
                apply_placeholder(node, &self.style());
                true
            }
            FONT_WEIGHT => {
                let scale = self.font_weight_scale();
                let weight = view_util::convert_font_weight_common(to_int(value), scale) as ArkUI_FontWeight;
                self.with_state(|s| s.style.font_weight = weight);
                apply_typing_style(&self.style());
                apply_placeholder(node, &self.style());
                true
            }
            COLOR => {
                let color = convert_to_hex_color(&to_string(value));
                self.with_state(|s| s.style.font_color = color);
                apply_typing_style(&self.style());
                true
            }
            TINT_COLOR => {
                update_caret_color(node, convert_to_hex_color(&to_string(value)));
                true
            }
            SELECTION_COLOR => {
                let color = view_util::clamp_selection_color_alpha(convert_to_hex_color(&to_string(value)));
                self.with_state(|s| {
                    s.selection_color = color;
                    s.selection_color_set = true;
                });
                node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_SELECTED_BACKGROUND_COLOR, &node::nums(&[node::num_u(color)]));
                true
            }
            TEXT_ALIGN => {
                let (align, node_align) = match to_string(value).as_str() {
                    "center" => (ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER),
                    "right" | "end" => (ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END),
                    _ => (ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START),
                };
                self.with_state(|s| s.style.text_align = align);
                // 1) typing style for text typed from now on
                apply_typing_style(&self.style());
                // 2) rewrite the existing text (typing style does not
                //    touch existing spans); silent, no textDidChange.
                let cached = self.with_state(|s| s.cached_text.clone());
                if !cached.is_empty() {
                    let spans = set_styled_text(&self.style(), &cached);
                    self.with_state(|s| s.image_spans = spans);
                }
                // 3) the placeholder follows NODE_TEXT_ALIGN (the
                //    placeholder options have no text align).
                node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_ALIGN, &node::nums(&[node::num_i(node_align as i32)]));
                true
            }
            EDITABLE => {
                let focusable = value.is_some_and(|v| v.to_bool(true));
                self.with_state(|s| s.focusable = focusable);
                update_focusable(node, focusable);
                true
            }
            KEYBOARD_TYPE => {
                self.apply_keyboard_type(&to_string(value));
                true
            }
            RETURN_KEY_TYPE => {
                self.apply_return_key_type(&to_string(value));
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
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).text_did_change = event.clone();
                self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE);
                // Replay a change that happened before registration.
                if self.with_state(|s| s.pending_text_did_change) && event.is_some() {
                    self.with_state(|s| s.pending_text_did_change = false);
                    self.on_text_did_changed();
                }
                true
            }
            EVENT_TEXT_INPUT_STATE_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).text_input_state_change = event.clone();
                self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE);
                if self.with_state(|s| s.pending_text_input_state_change) && event.is_some() {
                    self.with_state(|s| s.pending_text_input_state_change = false);
                    self.emit_text_input_state_change();
                }
                true
            }
            EVENT_SELECTION_CHANGE => {
                self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).selection_change = event;
                self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SELECTION_CHANGE);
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
                self.base.register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SUBMIT);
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

impl Default for KRTextEditorFieldView {
    fn default() -> Self {
        Self::new()
    }
}
