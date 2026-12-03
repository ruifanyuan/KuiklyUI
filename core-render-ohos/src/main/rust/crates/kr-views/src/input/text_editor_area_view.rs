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

//! Port of `expand/components/input/KRTextEditorAreaView.{h,cpp}`: the
//! multi-line `ARKUI_NODE_TEXT_EDITOR` view. It shares everything with
//! [`KRTextEditorFieldView`] and adds: no single line / newline interception,
//! a `lineHeight` prop, the `values` prop (per-span styled segments whose
//! ranges follow the user's edits) and the password keyboard warning.

use std::any::Any;
use std::os::raw::c_void;
use std::sync::{Arc, Mutex, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::{parsed, to_double, to_int, to_string, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;
use kr_ffi::hilog;
use kr_json::{Json, JsonRef};
use kr_util::convert_to_hex_color;

use super::text_editor_common::*;
use super::text_editor_field_view::KRTextEditorFieldView;
use super::*;
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;
use crate::view_util;

const VALUES: &str = "values";
const VALUE: &str = "value";

/// `KRTextEditorAreaView::ValuesSpanStyle`: one styled segment of a
/// `values` text; ranges are UTF-16 offsets into the cached text.
#[derive(Clone, Debug, PartialEq)]
struct ValuesSpanStyle {
    start: i32,
    length: i32,
    font_size: f32,
    font_weight: ArkUI_FontWeight,
    font_color: u32,
    text_align: ArkUI_TextAlignment,
    line_height: f32,
    line_height_set: bool,
}

#[derive(Default)]
struct ValuesState {
    has_values_content: bool,
    span_styles: Vec<ValuesSpanStyle>,
    last_values_typing_style_selection: Option<u32>,
    values_rewrite_next_did_change: bool,
}

impl ValuesState {
    /// `last_values_typing_style_selection_` starts at `(uint32_t)-1`.
    fn new() -> ValuesState {
        ValuesState::default()
    }
}

/// `FindValuesSpanStyleForOffset`: the span containing `offset`, else the
/// first (offset 0) or the last one.
fn find_values_span(styles: &[ValuesSpanStyle], offset: u32) -> Option<usize> {
    if styles.is_empty() {
        return None;
    }
    for (i, span) in styles.iter().enumerate() {
        let start = span.start.max(0) as u32;
        let end = start + span.length.max(0) as u32;
        if (offset == start && span.length > 0) || (offset > start && offset <= end) {
            return Some(i);
        }
    }
    if offset == 0 {
        return Some(0);
    }
    Some(styles.len() - 1)
}

/// `KRTextEditorAreaView`.
pub struct KRTextEditorAreaView {
    field: Arc<KRTextEditorFieldView>,
    values: Mutex<ValuesState>,
}

/// `GetSpanValue`: a span member, or null.
fn span_value<'a>(span: JsonRef<'a>, key: &str) -> Option<JsonRef<'a>> {
    span.get(key)
}

/// `HasSpanValue`.
fn has_span_value(span: JsonRef<'_>, key: &str) -> bool {
    span_value(span, key).is_some_and(|v| !v.is_null())
}

/// `GetSpanText`: `value`, falling back to `text`.
fn span_text(span: JsonRef<'_>) -> String {
    let text = span_value(span, VALUE).map_or_else(String::new, |v| v.to_string_lossy());
    if text.is_empty() {
        return span_value(span, TEXT).map_or_else(String::new, |v| v.to_string_lossy());
    }
    text
}

/// `ResolveSpanFontWeight`.
fn resolve_span_font_weight(span: JsonRef<'_>, fallback: ArkUI_FontWeight, font_weight_scale: f32) -> ArkUI_FontWeight {
    match span_value(span, FONT_WEIGHT) {
        Some(v) if !v.is_null() => view_util::convert_font_weight_common(v.to_int(0) as i32, font_weight_scale) as ArkUI_FontWeight,
        _ => fallback,
    }
}

/// `ResolveSpanTextAlign`.
fn resolve_span_text_align(span: JsonRef<'_>, fallback: ArkUI_TextAlignment) -> ArkUI_TextAlignment {
    let Some(v) = span_value(span, TEXT_ALIGN) else { return fallback };
    if v.is_null() {
        return fallback;
    }
    match v.to_string_lossy().as_str() {
        "center" => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER,
        "right" | "end" => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END,
        "left" | "start" => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START,
        _ => fallback,
    }
}

impl KRTextEditorAreaView {
    /// A fresh view; use [`KRTextEditorAreaView::create`] to wire it.
    pub fn new() -> KRTextEditorAreaView {
        KRTextEditorAreaView {
            field: Arc::new(KRTextEditorFieldView::with_mode(false)),
            values: Mutex::new(ValuesState::new()),
        }
    }

    /// Builds a view wired to its `Arc` (the field's base carries the hooks).
    pub fn create() -> Arc<KRTextEditorAreaView> {
        let view = Arc::new(KRTextEditorAreaView::new());
        KRTextEditorFieldView::wire_self(&view.field);
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.field.base().bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.field.base()
    }

    /// `dynamic_pointer_cast<KRTextEditorAreaView>`.
    pub fn of(view: &dyn View) -> Option<&KRTextEditorAreaView> {
        (view as &dyn Any).downcast_ref::<KRTextEditorAreaView>()
    }

    fn with_values<R>(&self, f: impl FnOnce(&mut ValuesState) -> R) -> R {
        f(&mut self.values.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn field_state<R>(&self, f: impl FnOnce(&mut TextEditorState) -> R) -> R {
        self.field.with_state(f)
    }

    /// `ResetControllerForValuesMode`: a fresh controller bound to the node.
    fn reset_controller_for_values_mode(&self) -> bool {
        let node = self.base().node();
        if node.is_null() {
            return false;
        }
        let Some(api) = text_editor_api() else { return false };
        let old = self.field_state(|s| s.style.controller.take());
        if let Some(controller) = old {
            // SAFETY: the controller was created by the field view.
            unsafe { (api.controller_destroy)(controller.0) };
        }
        // SAFETY: plain SDK constructor.
        let controller = unsafe { (api.controller_create)() };
        if controller.is_null() {
            return false;
        }
        let item = ArkUI_AttributeItem {
            value: std::ptr::null(),
            size: 0,
            string: std::ptr::null(),
            object: controller as *mut c_void,
        };
        node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_STYLED_STRING_CONTROLLER, &item);
        self.field_state(|s| s.style.controller = Some(Controller(controller)));
        true
    }

    /// `HandleValuesModeStyleProp`: in `values` mode the style props only
    /// feed the placeholder / node alignment (the spans carry the styles).
    fn handle_values_mode_style_prop(&self, key: &str, value: Arg<'_>) -> bool {
        let node = self.base().node();
        match key {
            FONT_SIZE => {
                let size = to_double(value) as f32;
                self.field_state(|s| s.style.font_size = size);
                apply_placeholder(node, &self.field.style());
                true
            }
            FONT_WEIGHT => {
                let scale = self.field.font_weight_scale();
                let weight = view_util::convert_font_weight_common(to_int(value), scale) as ArkUI_FontWeight;
                self.field_state(|s| s.style.font_weight = weight);
                apply_placeholder(node, &self.field.style());
                true
            }
            COLOR => {
                let color = convert_to_hex_color(&to_string(value));
                self.field_state(|s| s.style.font_color = color);
                true
            }
            TEXT_ALIGN => {
                let node_align = match to_string(value).as_str() {
                    "center" => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER,
                    "right" | "end" => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END,
                    _ => ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START,
                };
                self.field_state(|s| s.style.text_align = node_align);
                node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_ALIGN, &node::nums(&[node::num_i(node_align as i32)]));
                true
            }
            LINE_HEIGHT => {
                let lh = to_double(value) as f32;
                self.field_state(|s| {
                    s.style.line_height = lh;
                    s.style.line_height_set = lh > 0.0;
                });
                true
            }
            _ => false,
        }
    }

    /// `FindValuesSpanStyleForOffset`: the span containing `offset`, else
    /// the first / last one.
    fn find_values_span_style_for_offset(&self, offset: u32) -> Option<ValuesSpanStyle> {
        self.with_values(|v| find_values_span(&v.span_styles, offset).map(|i| v.span_styles[i].clone()))
    }

    /// `SyncTypingStyleForValuesSelection`: the typing style follows the
    /// span the caret is in.
    fn sync_typing_style_for_values_selection(&self) -> bool {
        if !self.with_values(|v| v.has_values_content) || self.field.controller().is_none() {
            return false;
        }
        let selection_start = self.field.get_selection_start_position();
        let Some(span) = self.find_values_span_style_for_offset(selection_start) else {
            return false;
        };
        let mut typing_state = self.field.style();
        typing_state.font_size = span.font_size;
        typing_state.font_weight = span.font_weight;
        typing_state.font_color = span.font_color;
        typing_state.text_align = span.text_align;
        typing_state.line_height = span.line_height;
        typing_state.line_height_set = span.line_height_set;
        apply_typing_style(&typing_state);
        self.with_values(|v| v.last_values_typing_style_selection = Some(selection_start));
        true
    }

    /// `RewriteValuesStyledStringFromCache`: re-applies every span to the
    /// cached text and restores the caret.
    fn rewrite_values_styled_string_from_cache(&self) -> bool {
        let (has_content, spans) = self.with_values(|v| (v.has_values_content, v.span_styles.clone()));
        let Some(api) = text_editor_api() else { return false };
        if !has_content || spans.is_empty() || self.field.controller().is_none() {
            return false;
        }

        let cached = self.field_state(|s| s.cached_text.clone());
        let cached_utf16_len = utf16_length(&cached) as i32;
        let style = self.field.style();
        let mut bag = SpanStyleBag::default();
        for span in &spans {
            let span_start = span.start.clamp(0, cached_utf16_len);
            let span_length = span.length.clamp(0, cached_utf16_len - span_start);
            if span_length <= 0 {
                continue;
            }
            let mut span_style = style.clone();
            span_style.font_size = span.font_size;
            span_style.font_weight = span.font_weight;
            span_style.font_color = span.font_color;
            span_style.text_align = span.text_align;
            span_style.line_height = span.line_height;
            span_style.line_height_set = span.line_height_set;
            bag.push_styled_span(api, &span_style, span_start, span_length);
        }

        let selection = self.field.get_selection_start_position();
        let mut rewrite_ret = false;
        if !bag.refs.is_empty() {
            let text = c_text(&cached);
            // SAFETY: the descriptor is built from `bag` and destroyed here.
            unsafe {
                let desc = (api.descriptor_create_with_string)(text.as_ptr(), bag.refs.as_ptr() as *mut *const OH_ArkUI_SpanStyle, bag.refs.len() as i32);
                if !desc.is_null() {
                    let set_ret = (api.set_styled_string)(self.field.controller().unwrap().0, desc);
                    (api.descriptor_destroy)(desc);
                    self.field.set_selection_start_position(selection.min(utf16_length(&cached) as u32));
                    rewrite_ret = set_ret == ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR;
                }
            }
        }
        bag.destroy(api);
        rewrite_ret
    }

    /// `UpdateValuesSpanRangesAfterTextChange`: grows the span the caret
    /// typed in, or shrinks / drops the spans a deletion touched.
    fn update_values_span_ranges_after_text_change(&self, old_length: i32, new_length: i32, selection_after: u32) {
        let delta = new_length - old_length;
        if delta == 0 {
            return;
        }
        self.with_values(|v| {
            if v.span_styles.is_empty() {
                return;
            }
            if delta > 0 {
                let insert_start = (selection_after as i32 - delta).max(0);
                // The span the caret typed in grows.
                let target_index = find_values_span(&v.span_styles, insert_start as u32);
                if let Some(index) = target_index {
                    v.span_styles[index].length += delta;
                }
                for (i, item) in v.span_styles.iter_mut().enumerate() {
                    if Some(i) != target_index && item.start >= insert_start {
                        item.start += delta;
                    }
                }
            } else {
                let delete_start = (selection_after as i32).max(0);
                let delete_end = delete_start - delta;
                for span in v.span_styles.iter_mut() {
                    let (span_start, span_end) = (span.start, span.start + span.length);
                    if span_end <= delete_start {
                        continue;
                    }
                    if span_start >= delete_end {
                        span.start += delta;
                        continue;
                    }
                    let overlap_start = span_start.max(delete_start);
                    let overlap_end = span_end.min(delete_end);
                    span.length = (span.length - (overlap_end - overlap_start).max(0)).max(0);
                    if span_start >= delete_start {
                        span.start = delete_start;
                    }
                }
                v.span_styles.retain(|span| span.length > 0);
            }
        });
    }

    /// `ApplyValues`: the `values` prop: styled segments replacing the text.
    fn apply_values(&self, prop_value: Arg<'_>) -> bool {
        if self.field.controller().is_none() {
            return true;
        }
        let Some(spans) = parsed(prop_value) else {
            self.clear_values_mode();
            self.field.set_content_text("");
            return true;
        };
        let spans = spans.as_ref();
        if spans.size() == 0 {
            self.clear_values_mode();
            self.field.set_content_text("");
            return true;
        }
        self.clear_values_mode();

        let selection_start = self.field.get_selection_start_position();
        if !self.reset_controller_for_values_mode() {
            return true;
        }
        let Some(api) = text_editor_api() else { return true };
        let font_weight_scale = self.field.font_weight_scale();
        let base_style = self.field.style();
        let mut bag = SpanStyleBag::default();
        let mut plain_text = String::new();
        let mut utf16_cursor = 0i32;
        for i in 0..spans.size() {
            let Some(item) = spans.at(i) else { continue };
            let span_json = parsed(Some(item)).unwrap_or_else(Json::null);
            let span_ref = span_json.as_ref();
            let text = span_text(span_ref);
            let span_utf16_len = utf16_length(&text) as i32;
            plain_text.push_str(&text);

            let mut span_state = base_style.clone();
            if has_span_value(span_ref, FONT_SIZE) {
                span_state.font_size = span_value(span_ref, FONT_SIZE).map_or(0.0, |v| v.to_double(0.0)) as f32;
            }
            if has_span_value(span_ref, COLOR) {
                span_state.font_color = convert_to_hex_color(&span_value(span_ref, COLOR).map_or_else(String::new, |v| v.to_string_lossy()));
            }
            span_state.font_weight = resolve_span_font_weight(span_ref, base_style.font_weight, font_weight_scale);
            span_state.text_align = resolve_span_text_align(span_ref, base_style.text_align);
            if has_span_value(span_ref, LINE_HEIGHT) {
                let line_height = span_value(span_ref, LINE_HEIGHT).map_or(0.0, |v| v.to_double(0.0)) as f32;
                span_state.line_height = line_height;
                span_state.line_height_set = line_height > 0.0;
            }
            self.with_values(|v| {
                v.span_styles.push(ValuesSpanStyle {
                start: utf16_cursor,
                length: span_utf16_len,
                font_size: span_state.font_size,
                font_weight: span_state.font_weight,
                font_color: span_state.font_color,
                text_align: span_state.text_align,
                line_height: span_state.line_height,
                line_height_set: span_state.line_height_set,
                })
            });
            bag.push_styled_span(api, &span_state, utf16_cursor, span_utf16_len);
            utf16_cursor += span_utf16_len;
        }

        if plain_text.is_empty() {
            self.field.set_content_text("");
        } else if !bag.refs.is_empty() {
            apply_typing_style(&self.field.style());
            let text = c_text(&plain_text);
            // SAFETY: the descriptor is built from `bag` and destroyed here.
            let written = unsafe {
                let desc = (api.descriptor_create_with_string)(text.as_ptr(), bag.refs.as_ptr() as *mut *const OH_ArkUI_SpanStyle, bag.refs.len() as i32);
                if desc.is_null() {
                    false
                } else {
                    (api.set_styled_string)(self.field.controller().unwrap().0, desc);
                    (api.descriptor_destroy)(desc);
                    true
                }
            };
            if written {
                self.field_state(|s| {
                    s.image_spans.clear();
                    s.cached_text = plain_text.clone();
                });
                self.with_values(|v| v.has_values_content = true);
                let final_selection = selection_start.min(utf16_length(&plain_text) as u32);
                self.field.set_selection_start_position(final_selection);
                self.sync_typing_style_for_values_selection();
                self.field.on_text_did_changed();
            }
        }

        bag.destroy(api);
        true
    }

    fn clear_values_mode(&self) {
        self.with_values(|v| {
            v.has_values_content = false;
            v.span_styles.clear();
            v.values_rewrite_next_did_change = false;
            v.last_values_typing_style_selection = None;
        });
    }

    /// `ApplyKeyboardType`: a text area has no password keyboard.
    fn apply_keyboard_type(&self, ty: &str) {
        if ty == "password" {
            hilog::debug("KRTextEditorAreaView: multi-line does not support password keyboard");
            return;
        }
        if ty != "default" && !ty.is_empty() {
            hilog::debug(&format!(
                "KRTextEditorAreaView: keyboardType={ty} is not supported on ARKUI_NODE_TEXT_EDITOR (API 24+), fallback to default"
            ));
        }
    }
}

impl Default for KRTextEditorAreaView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRTextEditorAreaView {
    fn base(&self) -> &ViewBase {
        self.field.base()
    }

    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_TEXT_EDITOR)
    }

    fn did_init(&self) {
        self.field.init();
        self.base().register_event(ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE);
    }

    fn on_destroy(&self) {
        self.field.destroy();
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        if key == VALUES {
            return self.apply_values(value);
        }
        if self.with_values(|v| v.has_values_content) && self.handle_values_mode_style_prop(key, value) {
            return true;
        }
        if key == TEXT {
            self.clear_values_mode();
        }
        // `lineHeight`: stored on the state (so ApplyTypingStyle keeps it)
        // and applied to the existing text at once.
        if key == LINE_HEIGHT {
            let lh = to_double(value) as f32;
            self.field_state(|s| {
                s.style.line_height = lh;
                s.style.line_height_set = lh > 0.0;
            });
            if self.field.controller().is_some() {
                apply_typing_style(&self.field.style());
                let cached = self.field_state(|s| s.cached_text.clone());
                let spans = set_styled_text(&self.field.style(), &cached);
                self.field_state(|s| s.image_spans = spans);
            }
            return true;
        }
        if key == KEYBOARD_TYPE {
            self.apply_keyboard_type(&to_string(value));
            return true;
        }
        self.field.handle_set_prop(key, value, event)
    }

    #[allow(non_upper_case_globals)]
    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        let values_event = self.with_values(|v| v.has_values_content)
            && matches!(
                event_type,
                ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE
                    | ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE
                    | ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SELECTION_CHANGE
            );
        let old_utf16_len = if values_event { utf16_length(&self.field_state(|s| s.cached_text.clone())) as i32 } else { 0 };
        let selection_before = if values_event { self.field.get_selection_start_position() } else { 0 };
        if values_event && event_type == ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_WILL_CHANGE {
            if self.with_values(|v| v.last_values_typing_style_selection) != Some(selection_before) {
                self.with_values(|v| v.values_rewrite_next_did_change = true);
            }
            self.sync_typing_style_for_values_selection();
        }

        self.field.handle_event(event, event_type);
        if !values_event || !self.with_values(|v| v.has_values_content) {
            return;
        }

        let selection_start = self.field.get_selection_start_position();
        let new_utf16_len = utf16_length(&self.field_state(|s| s.cached_text.clone())) as i32;
        if event_type == ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_DID_CHANGE {
            let should_rewrite = self.with_values(|v| v.values_rewrite_next_did_change);
            self.update_values_span_ranges_after_text_change(old_utf16_len, new_utf16_len, selection_start);
            if should_rewrite {
                self.rewrite_values_styled_string_from_cache();
                self.with_values(|v| v.values_rewrite_next_did_change = false);
            }
        } else if event_type == ArkUI_NodeEventType_NODE_TEXT_EDITOR_ON_SELECTION_CHANGE
            && self.with_values(|v| v.last_values_typing_style_selection) != Some(selection_start)
        {
            self.with_values(|v| v.values_rewrite_next_did_change = true);
        }
        self.sync_typing_style_for_values_selection();
    }

    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        self.field.handle_call_method(method, params, callback)
    }
}

impl View for KRTextEditorAreaView {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base().set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base().set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base().view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base().set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base().view_tag()
    }
    fn instance_id(&self) -> String {
        self.base().instance_id()
    }
    fn to_init(&self) {
        self.base().to_init();
    }
    fn to_destroy(&self) {
        self.base().to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base().to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base().to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base().to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base().can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base().to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base().hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>) {
        self.base().set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base().call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base().hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base().node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(self.base())
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base().parent_view()
    }
}
