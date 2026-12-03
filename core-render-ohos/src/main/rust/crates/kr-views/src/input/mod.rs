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

//! Port of `expand/components/input/*`: the legacy `ARKUI_NODE_TEXT_INPUT` /
//! `ARKUI_NODE_TEXT_AREA` views (`text_field_view`, `text_area_view`), the
//! API 24 `ARKUI_NODE_TEXT_EDITOR` views (`text_editor_field_view`,
//! `text_editor_area_view`) and what they share (`text_editor_common`).
//! `text_editor_switch` keeps the compile-time / runtime gate that picks the
//! implementation for `KRTextAreaView`.
//!
//! Everything here runs on the main thread like the C++ it replaces. The
//! API 24 entry points are resolved with `dlsym` at runtime so the library
//! keeps loading on systems without them (the C++ used weak redeclarations
//! for the same reason).

pub mod text_area_view;
pub mod text_editor_area_view;
pub mod text_editor_common;
pub mod text_editor_field_view;
pub mod text_editor_switch;
pub mod text_field_view;

use std::ffi::CStr;
use kr_core::host::RootPtr;
use std::os::raw::{c_char, c_void};
use std::sync::OnceLock;

use kr_ffi::bindings::arkui::*;

// ---- protocol keys, event and method names (shared by every input view) ----

pub const TEXT: &str = "text";
pub const PLACEHOLDER: &str = "placeholder";
pub const PLACEHOLDER_COLOR: &str = "placeholderColor";
pub const FONT_SIZE: &str = "fontSize";
pub const FONT_WEIGHT: &str = "fontWeight";
pub const COLOR: &str = "color";
pub const EDITABLE: &str = "editable";
pub const TINT_COLOR: &str = "tintColor";
pub const TEXT_ALIGN: &str = "textAlign";
pub const KEYBOARD_TYPE: &str = "keyboardType";
pub const RETURN_KEY_TYPE: &str = "returnKeyType";
pub const MAX_TEXT_LENGTH: &str = "maxTextLength";
pub const LENGTH_LIMIT_TYPE: &str = "lengthLimitType";
pub const AUTO_HIDE_KEYBOARD_ON_IME_ACTION: &str = "autoHideKeyboardOnImeAction";
/// TextArea only.
pub const LINE_HEIGHT: &str = "lineHeight";
/// Atomic text / selection state, set through the `textInputState` prop and
/// the `setTextInputState` method alike.
pub const TEXT_INPUT_STATE: &str = "textInputState";
pub const SELECTION_COLOR: &str = "selectionColor";

pub const METHOD_FOCUS: &str = "focus";
pub const METHOD_BLUR: &str = "blur";
pub const METHOD_SET_TEXT: &str = "setText";
pub const METHOD_GET_CURSOR_INDEX: &str = "getCursorIndex";
pub const METHOD_SET_CURSOR_INDEX: &str = "setCursorIndex";
pub const METHOD_SET_TEXT_INPUT_STATE: &str = "setTextInputState";
pub const METHOD_GET_TEXT_INPUT_STATE: &str = "getTextInputState";

pub const EVENT_TEXT_DID_CHANGE: &str = "textDidChange";
pub const EVENT_INPUT_FOCUS: &str = "inputFocus";
pub const EVENT_INPUT_BLUR: &str = "inputBlur";
pub const EVENT_INPUT_RETURN: &str = "inputReturn";
pub const EVENT_TEXT_LENGTH_BEYOND_LIMIT: &str = "textLengthBeyondLimit";
pub const EVENT_KEYBOARD_HEIGHT_CHANGE: &str = "keyboardHeightChange";
pub const EVENT_TEXT_INPUT_STATE_CHANGE: &str = "textInputStateChange";
pub const EVENT_SELECTION_CHANGE: &str = "selectionChange";

/// `kuikly::text_editor::kTextPostProcessorNameInput`.
pub const TEXT_POST_PROCESSOR_NAME_INPUT: &str = "input";

/// `kNoComposition`: OHOS does not expose the IME composition range.
pub const NO_COMPOSITION: i32 = -1;

/// Length limit types (`lengthLimitType`): unset / BYTE / CHARACTER / VISUAL_WIDTH.
pub const LENGTH_LIMIT_UNSET: i32 = -1;
pub const LENGTH_LIMIT_BYTE: i32 = 0;
pub const LENGTH_LIMIT_CHARACTER: i32 = 1;
pub const LENGTH_LIMIT_VISUAL_WIDTH: i32 = 2;

// ---- `KRConvertUtil` input conversions (kr-util/src/arkui_enum.rs) ----

/// `ConvertToInputType` (`ARKUI_NODE_TEXT_INPUT` keyboard types).
pub fn convert_to_input_type(input_type: &str) -> ArkUI_TextInputType {
    kr_util::convert_to_input_type(input_type) as ArkUI_TextInputType
}

/// `KRTextAreaView::UpdateInputNodeKeyboardType`: a text area only knows
/// NORMAL / NUMBER / PHONE_NUMBER / EMAIL.
pub fn convert_to_text_area_type(input_type: &str) -> ArkUI_TextAreaType {
    kr_util::convert_to_text_area_type(input_type) as ArkUI_TextAreaType
}

/// `ConvertToEnterKeyType`.
pub fn convert_to_enter_key_type(enter_key_type: &str) -> ArkUI_EnterKeyType {
    kr_util::convert_to_enter_key_type(enter_key_type) as ArkUI_EnterKeyType
}

/// `ConvertEnterKeyTypeToString` (empty for anything unmapped).
#[allow(non_upper_case_globals)]
pub fn convert_enter_key_type_to_string(enter_key_type: ArkUI_EnterKeyType) -> &'static str {
    kr_util::convert_enter_key_type_to_string(enter_key_type as i32)
}

// ---- C++ islands (bridge/kr_cpp_text.h) ----

/// A span produced by the business text post processor
/// (`kuikly::text::KRTextPostProcessSpan`).
#[derive(Clone, Debug, PartialEq)]
pub struct PostProcessSpan {
    pub is_image: bool,
    /// Text segment, or the image src.
    pub text_or_src: String,
    /// The image's literal in the raw text (`"[smile]"`); empty for text and
    /// for images appended without a raw literal.
    pub raw_literal: String,
    pub width: f32,
    pub height: f32,
}

/// `kuikly::text::RunTextPostProcessor("input", text)`: `None` when no adapter
/// is registered or it produced no span (MainThread).
pub fn run_text_post_processor(text: &str) -> Option<Vec<PostProcessSpan>> {
    spans_from_word(run_post_processor_raw(TEXT_POST_PROCESSOR_NAME_INPUT, text))
}

/// Decodes the OWNED array word produced by `KRCppText_RunPostProcessor`
/// (INVALID or an empty array -> `None`). The word is released here.
pub(crate) fn spans_from_word(word: u64) -> Option<Vec<PostProcessSpan>> {
    // SAFETY: the word is OWNED by this call (or INVALID).
    let array = unsafe { kr_json::JsonRef::from_borrowed(word) }?;
    let spans: Vec<PostProcessSpan> = (0..array.size())
        .filter_map(|i| {
            let item = array.at(i)?;
            Some(PostProcessSpan {
                is_image: item.get("type").is_some_and(|v| v.to_int(0) == 1),
                text_or_src: item.get("text").map_or_else(String::new, |v| v.to_string_lossy()),
                raw_literal: item.get("raw").map_or_else(String::new, |v| v.to_string_lossy()),
                width: item.get("width").map_or(0.0, |v| v.to_double(0.0)) as f32,
                height: item.get("height").map_or(0.0, |v| v.to_double(0.0)) as f32,
            })
        })
        .collect();
    // The bridge handed us an owned word: release it whatever we return.
    drop(unsafe { kr_json::Json::from_owned(word) });
    (!spans.is_empty()).then_some(spans)
}

/// `ContainsImageSpanAfterTextPostProcessor`.
pub fn contains_image_span(text: &str) -> bool {
    run_text_post_processor(text).is_some_and(|spans| spans.iter().any(|s| s.is_image))
}

#[cfg(target_env = "ohos")]
mod cpp {
    use std::os::raw::{c_char, c_void};

    pub type KeyboardCallback = unsafe extern "C-unwind" fn(ctx: *mut c_void, height: f32, duration_ms: i32);

    extern "C-unwind" {
        pub fn KRCppText_RunPostProcessor(name: *const c_char, text_utf8: *const c_char) -> u64;
    }
}

#[cfg(not(target_env = "ohos"))]
mod cpp {
    use std::os::raw::{c_char, c_void};

    pub type KeyboardCallback = unsafe extern "C-unwind" fn(ctx: *mut c_void, height: f32, duration_ms: i32);

    #[allow(non_snake_case)]
    pub unsafe extern "C-unwind" fn KRCppText_RunPostProcessor(_: *const c_char, _: *const c_char) -> u64 {
        kr_ffi::json::KRJSON_INVALID
    }
}

pub(crate) use cpp::KeyboardCallback;

/// `KRCppText_RunPostProcessor` (returns an OWNED word or INVALID).
fn run_post_processor_raw(name: &str, text: &str) -> u64 {
    let (name, text) = (std::ffi::CString::new(name).unwrap_or_default(), std::ffi::CString::new(text).unwrap_or_default());
    // SAFETY: both strings are live for the call; the result is owned.
    unsafe { cpp::KRCppText_RunPostProcessor(name.as_ptr(), text.as_ptr()) }
}

/// `(callback, ctx)` carried into the Rust keyboard manager; the trampoline
/// and the boxed context are only used on the main thread.
struct RawKeyboardListener(KeyboardCallback, *mut c_void);

unsafe impl Send for RawKeyboardListener {}
unsafe impl Sync for RawKeyboardListener {}

impl RawKeyboardListener {
    fn fire(&self, height: f32, duration_ms: i32) {
        // SAFETY: `ctx` outlives the registration (removed by the view).
        unsafe { (self.0)(self.1, height, duration_ms) }
    }
}

/// `Config()->WindowId()` of the page behind `root` ("" without a context).
fn window_id_of(root: &RootPtr) -> String {
    root.root().config().window_id
}

/// `KRKeyboardManager::AddKeyboardTask(window_id, key, callback)` for the
/// page behind `root`, now `kr_core::keyboard`.
///
/// # Safety
/// `ctx` lives until the listener is removed.
pub(crate) unsafe fn add_keyboard_listener(root: &RootPtr, key: &str, on_height: KeyboardCallback, ctx: *mut c_void) {
    let raw = RawKeyboardListener(on_height, ctx);
    let callback: kr_core::keyboard::KeyboardCallback = std::sync::Arc::new(move |height, duration_ms| {
        raw.fire(height, duration_ms);
    });
    kr_core::keyboard::add_keyboard_task(&window_id_of(root), key, callback);
}

/// `KRKeyboardManager::RemoveKeyboardTask`.
///
pub(crate) fn remove_keyboard_listener(root: &RootPtr, key: &str) {
    kr_core::keyboard::remove_keyboard_task(&window_id_of(root), key);
}

/// `Config()->GetFontSizeScaleFollowSystem()`.
///
pub(crate) fn font_size_scale_follow_system(root: &RootPtr) -> bool {
    root.root().config().font_size_scale_follow_system
}

/// `Config()->fp2px()`.
///
pub(crate) fn fp2px(root: &RootPtr, fp: f64) -> f64 {
    root.root().config().fp2px(fp)
}

/// `Config()->GetAssetsDir()` (assets dir, else resfile dir).
pub(crate) fn assets_dir(root: &RootPtr) -> String {
    root.root().config().assets_dir().to_owned()
}

/// `Config()->GetFontWeightScale()`.
pub(crate) fn font_weight_scale(root: &RootPtr) -> f32 {
    root.root().config().font_weight_scale
}

// ---- API 24 entry points (`OH_ArkUI_TextEditor*` / `OH_ArkUI_StyledString*`) ----

/// The API 24 functions the text editor uses, resolved once with `dlsym`.
/// `None` as long as any of them is missing on the running system.
pub(crate) struct TextEditorApi {
    pub controller_create: unsafe extern "C" fn() -> *mut OH_ArkUI_TextEditorStyledStringController,
    pub controller_destroy: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorStyledStringController),
    pub set_typing_style:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorStyledStringController, *mut OH_ArkUI_TextEditorTextStyle) -> ArkUI_ErrorCode,
    pub set_typing_paragraph_style: unsafe extern "C" fn(
        *mut OH_ArkUI_TextEditorStyledStringController,
        *mut OH_ArkUI_TextEditorParagraphStyle,
    ) -> ArkUI_ErrorCode,
    pub set_styled_string: unsafe extern "C" fn(
        *const OH_ArkUI_TextEditorStyledStringController,
        *const ArkUI_StyledString_Descriptor,
    ) -> ArkUI_ErrorCode,
    pub get_styled_string: unsafe extern "C" fn(
        *const OH_ArkUI_TextEditorStyledStringController,
        *mut ArkUI_StyledString_Descriptor,
    ) -> ArkUI_ErrorCode,
    pub get_selection:
        unsafe extern "C" fn(*const OH_ArkUI_TextEditorStyledStringController, *mut u32, *mut u32) -> ArkUI_ErrorCode,
    pub set_selection: unsafe extern "C" fn(
        *mut OH_ArkUI_TextEditorStyledStringController,
        u32,
        u32,
        ArkUI_MenuPolicy,
    ) -> ArkUI_ErrorCode,
    pub get_caret_offset:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorStyledStringController, *mut i32) -> ArkUI_ErrorCode,
    pub set_caret_offset:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorStyledStringController, i32) -> ArkUI_ErrorCode,
    pub stop_editing: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorStyledStringController) -> ArkUI_ErrorCode,
    pub typing_style_create: unsafe extern "C" fn() -> *mut OH_ArkUI_TextEditorTextStyle,
    pub typing_style_destroy: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorTextStyle),
    pub typing_style_set_font_color: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorTextStyle, u32) -> ArkUI_ErrorCode,
    pub typing_style_set_font_size: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorTextStyle, f32) -> ArkUI_ErrorCode,
    pub typing_style_set_font_weight: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorTextStyle, u32) -> ArkUI_ErrorCode,
    pub typing_style_set_line_height: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorTextStyle, i32) -> ArkUI_ErrorCode,
    pub paragraph_style_create: unsafe extern "C" fn() -> *mut OH_ArkUI_TextEditorParagraphStyle,
    pub paragraph_style_destroy: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorParagraphStyle),
    pub paragraph_style_set_text_align:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorParagraphStyle, ArkUI_TextAlignment) -> ArkUI_ErrorCode,
    pub paragraph_style_set_text_vertical_align: unsafe extern "C" fn(
        *mut OH_ArkUI_TextEditorParagraphStyle,
        ArkUI_TextVerticalAlignment,
    ) -> ArkUI_ErrorCode,
    pub placeholder_create: unsafe extern "C" fn() -> *mut OH_ArkUI_TextEditorPlaceholderOptions,
    pub placeholder_destroy: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorPlaceholderOptions),
    pub placeholder_set_value: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorPlaceholderOptions, *const c_char) -> ArkUI_ErrorCode,
    pub placeholder_set_font_size:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorPlaceholderOptions, f32) -> ArkUI_ErrorCode,
    pub placeholder_set_font_weight:
        unsafe extern "C" fn(*mut OH_ArkUI_TextEditorPlaceholderOptions, u32) -> ArkUI_ErrorCode,
    pub placeholder_set_font_color: unsafe extern "C" fn(*mut OH_ArkUI_TextEditorPlaceholderOptions, u32) -> ArkUI_ErrorCode,
    /// Probed for availability only (one of the three keys the C++ probe
    /// compared against NULL).
    #[allow(dead_code)]
    pub descriptor_create: unsafe extern "C" fn() -> *mut ArkUI_StyledString_Descriptor,
    pub descriptor_destroy: unsafe extern "C" fn(*mut ArkUI_StyledString_Descriptor),
    pub descriptor_create_with_string: unsafe extern "C" fn(
        *const c_char,
        *mut *const OH_ArkUI_SpanStyle,
        i32,
    ) -> *mut ArkUI_StyledString_Descriptor,
    pub descriptor_create_with_image_attachment:
        unsafe extern "C" fn(*const OH_ArkUI_ImageAttachment) -> *mut ArkUI_StyledString_Descriptor,
    pub descriptor_append: unsafe extern "C" fn(
        *mut ArkUI_StyledString_Descriptor,
        *const ArkUI_StyledString_Descriptor,
    ) -> ArkUI_ErrorCode,
    pub descriptor_get_string: unsafe extern "C" fn(
        *const ArkUI_StyledString_Descriptor,
        *mut c_char,
        i32,
        *mut i32,
    ) -> ArkUI_ErrorCode,
    pub image_attachment_create: unsafe extern "C" fn() -> *mut OH_ArkUI_ImageAttachment,
    pub image_attachment_destroy: unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment),
    pub image_attachment_set_resource:
        unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, *const c_char) -> ArkUI_ErrorCode,
    pub image_attachment_set_size_width: unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, f32) -> ArkUI_ErrorCode,
    pub image_attachment_set_size_height: unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, f32) -> ArkUI_ErrorCode,
    pub image_attachment_set_vertical_align:
        unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, ArkUI_ImageSpanAlignment) -> ArkUI_ErrorCode,
    pub image_attachment_set_object_fit: unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, ArkUI_ObjectFit) -> ArkUI_ErrorCode,
    /// Probed for availability: the emoji cache fast path needs it.
    #[allow(dead_code)]
    pub image_attachment_set_pixel_map:
        unsafe extern "C" fn(*mut OH_ArkUI_ImageAttachment, *mut OH_PixelmapNative) -> ArkUI_ErrorCode,
    pub text_style_create: unsafe extern "C" fn() -> *mut OH_ArkUI_TextStyle,
    pub text_style_destroy: unsafe extern "C" fn(*mut OH_ArkUI_TextStyle),
    pub text_style_set_font_color: unsafe extern "C" fn(*mut OH_ArkUI_TextStyle, u32) -> ArkUI_ErrorCode,
    pub text_style_set_font_size: unsafe extern "C" fn(*mut OH_ArkUI_TextStyle, f32) -> ArkUI_ErrorCode,
    pub text_style_set_font_weight: unsafe extern "C" fn(*mut OH_ArkUI_TextStyle, u32) -> ArkUI_ErrorCode,
    pub span_style_create: unsafe extern "C" fn() -> *mut OH_ArkUI_SpanStyle,
    pub span_style_destroy: unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle),
    pub span_style_set_start: unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle, i32) -> ArkUI_ErrorCode,
    pub span_style_set_length: unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle, i32) -> ArkUI_ErrorCode,
    pub span_style_set_text_style:
        unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle, *const OH_ArkUI_TextStyle) -> ArkUI_ErrorCode,
    pub span_style_set_paragraph_style:
        unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle, *const OH_ArkUI_ParagraphStyle) -> ArkUI_ErrorCode,
    pub span_style_set_line_height_style:
        unsafe extern "C" fn(*mut OH_ArkUI_SpanStyle, *const OH_ArkUI_LineHeightStyle) -> ArkUI_ErrorCode,
    pub paragraph_create: unsafe extern "C" fn() -> *mut OH_ArkUI_ParagraphStyle,
    pub paragraph_destroy: unsafe extern "C" fn(*mut OH_ArkUI_ParagraphStyle),
    pub paragraph_set_text_align: unsafe extern "C" fn(*mut OH_ArkUI_ParagraphStyle, ArkUI_TextAlignment) -> ArkUI_ErrorCode,
    pub paragraph_set_text_vertical_align:
        unsafe extern "C" fn(*mut OH_ArkUI_ParagraphStyle, ArkUI_TextVerticalAlignment) -> ArkUI_ErrorCode,
    pub line_height_create: unsafe extern "C" fn() -> *mut OH_ArkUI_LineHeightStyle,
    pub line_height_destroy: unsafe extern "C" fn(*mut OH_ArkUI_LineHeightStyle),
    pub line_height_set: unsafe extern "C" fn(*mut OH_ArkUI_LineHeightStyle, f32) -> ArkUI_ErrorCode,
    pub get_will_change_event: unsafe extern "C" fn(*mut ArkUI_NodeEvent) -> *mut OH_ArkUI_TextEditorChangeEvent,
    pub change_get_replacement: unsafe extern "C" fn(
        *const OH_ArkUI_TextEditorChangeEvent,
        *mut ArkUI_StyledString_Descriptor,
    ) -> ArkUI_ErrorCode,
    pub change_get_range_before:
        unsafe extern "C" fn(*const OH_ArkUI_TextEditorChangeEvent, *mut u32, *mut u32) -> ArkUI_ErrorCode,
}

/// Reads a `dlsym` address as the function pointer type `T` (an 8-byte fn
/// pointer); `None` when the symbol is missing.
fn symbol<T: Copy>(name: &[u8]) -> Option<T> {
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
    let address = crate::node::weak_symbol(name);
    if address.is_null() {
        return None;
    }
    // SAFETY: `*mut c_void` and every fn pointer are pointer-sized; `T` is
    // only ever instantiated with fn pointer types below.
    Some(unsafe { std::mem::transmute_copy(&address) })
}

macro_rules! api {
    ($($field:ident : $name:literal),* $(,)?) => {
        (|| {
            Some(TextEditorApi {
                $( $field: symbol(concat!($name, "\0").as_bytes())? , )*
            })
        })()
    };
}

static TEXT_EDITOR_API: OnceLock<Option<&'static TextEditorApi>> = OnceLock::new();

/// The API 24 table, probed once per process. `None` on a system that lacks
/// any of the entry points (`KRIsTextEditorRuntimeAvailable() == 0`).
pub(crate) fn text_editor_api() -> Option<&'static TextEditorApi> {
    TEXT_EDITOR_API.get_or_init(|| {
        let api = api! {
            controller_create: "OH_ArkUI_TextEditorStyledStringController_Create",
            controller_destroy: "OH_ArkUI_TextEditorStyledStringController_Destroy",
            set_typing_style: "OH_ArkUI_TextEditorStyledStringController_SetTypingStyle",
            set_typing_paragraph_style: "OH_ArkUI_TextEditorStyledStringController_SetTypingParagraphStyle",
            set_styled_string: "OH_ArkUI_TextEditorStyledStringController_SetStyledString",
            get_styled_string: "OH_ArkUI_TextEditorStyledStringController_GetStyledString",
            get_selection: "OH_ArkUI_TextEditorStyledStringController_GetSelection",
            set_selection: "OH_ArkUI_TextEditorStyledStringController_SetSelection",
            get_caret_offset: "OH_ArkUI_TextEditorStyledStringController_GetCaretOffset",
            set_caret_offset: "OH_ArkUI_TextEditorStyledStringController_SetCaretOffset",
            stop_editing: "OH_ArkUI_TextEditorStyledStringController_StopEditing",
            typing_style_create: "OH_ArkUI_TextEditorTextStyle_Create",
            typing_style_destroy: "OH_ArkUI_TextEditorTextStyle_Destroy",
            typing_style_set_font_color: "OH_ArkUI_TextEditorTextStyle_SetFontColor",
            typing_style_set_font_size: "OH_ArkUI_TextEditorTextStyle_SetFontSize",
            typing_style_set_font_weight: "OH_ArkUI_TextEditorTextStyle_SetFontWeight",
            typing_style_set_line_height: "OH_ArkUI_TextEditorTextStyle_SetLineHeight",
            paragraph_style_create: "OH_ArkUI_TextEditorParagraphStyle_Create",
            paragraph_style_destroy: "OH_ArkUI_TextEditorParagraphStyle_Destroy",
            paragraph_style_set_text_align: "OH_ArkUI_TextEditorParagraphStyle_SetTextAlign",
            paragraph_style_set_text_vertical_align: "OH_ArkUI_TextEditorParagraphStyle_SetTextVerticalAlign",
            placeholder_create: "OH_ArkUI_TextEditorPlaceholderOptions_Create",
            placeholder_destroy: "OH_ArkUI_TextEditorPlaceholderOptions_Destroy",
            placeholder_set_value: "OH_ArkUI_TextEditorPlaceholderOptions_SetValue",
            placeholder_set_font_size: "OH_ArkUI_TextEditorPlaceholderOptions_SetFontSize",
            placeholder_set_font_weight: "OH_ArkUI_TextEditorPlaceholderOptions_SetFontWeight",
            placeholder_set_font_color: "OH_ArkUI_TextEditorPlaceholderOptions_SetFontColor",
            descriptor_create: "OH_ArkUI_StyledString_Descriptor_Create",
            descriptor_destroy: "OH_ArkUI_StyledString_Descriptor_Destroy",
            descriptor_create_with_string: "OH_ArkUI_StyledString_Descriptor_CreateWithString",
            descriptor_create_with_image_attachment: "OH_ArkUI_StyledString_Descriptor_CreateWithImageAttachment",
            descriptor_append: "OH_ArkUI_StyledString_Descriptor_AppendStyledString",
            descriptor_get_string: "OH_ArkUI_StyledString_Descriptor_GetString",
            image_attachment_create: "OH_ArkUI_ImageAttachment_Create",
            image_attachment_destroy: "OH_ArkUI_ImageAttachment_Destroy",
            image_attachment_set_resource: "OH_ArkUI_ImageAttachment_SetResource",
            image_attachment_set_size_width: "OH_ArkUI_ImageAttachment_SetSizeWidth",
            image_attachment_set_size_height: "OH_ArkUI_ImageAttachment_SetSizeHeight",
            image_attachment_set_vertical_align: "OH_ArkUI_ImageAttachment_SetVerticalAlign",
            image_attachment_set_object_fit: "OH_ArkUI_ImageAttachment_SetObjectFit",
            image_attachment_set_pixel_map: "OH_ArkUI_ImageAttachment_SetPixelMap",
            text_style_create: "OH_ArkUI_TextStyle_Create",
            text_style_destroy: "OH_ArkUI_TextStyle_Destroy",
            text_style_set_font_color: "OH_ArkUI_TextStyle_SetFontColor",
            text_style_set_font_size: "OH_ArkUI_TextStyle_SetFontSize",
            text_style_set_font_weight: "OH_ArkUI_TextStyle_SetFontWeight",
            span_style_create: "OH_ArkUI_SpanStyle_Create",
            span_style_destroy: "OH_ArkUI_SpanStyle_Destroy",
            span_style_set_start: "OH_ArkUI_SpanStyle_SetStart",
            span_style_set_length: "OH_ArkUI_SpanStyle_SetLength",
            span_style_set_text_style: "OH_ArkUI_SpanStyle_SetTextStyle",
            span_style_set_paragraph_style: "OH_ArkUI_SpanStyle_SetParagraphStyle",
            span_style_set_line_height_style: "OH_ArkUI_SpanStyle_SetLineHeightStyle",
            paragraph_create: "OH_ArkUI_ParagraphStyle_Create",
            paragraph_destroy: "OH_ArkUI_ParagraphStyle_Destroy",
            paragraph_set_text_align: "OH_ArkUI_ParagraphStyle_SetTextAlign",
            paragraph_set_text_vertical_align: "OH_ArkUI_ParagraphStyle_SetTextVerticalAlign",
            line_height_create: "OH_ArkUI_LineHeightStyle_Create",
            line_height_destroy: "OH_ArkUI_LineHeightStyle_Destroy",
            line_height_set: "OH_ArkUI_LineHeightStyle_SetLineHeight",
            get_will_change_event: "OH_ArkUI_NodeEvent_GetTextEditorOnWillChangeEvent",
            change_get_replacement: "OH_ArkUI_TextEditorChangeEvent_GetReplacementStyledString",
            change_get_range_before: "OH_ArkUI_TextEditorChangeEvent_GetRangeBefore",
        };
        api.map(|api| &*Box::leak(Box::new(api)))
    }).as_deref()
}

/// `OH_GetSdkApiVersion()` (`deviceinfo.h`).
pub fn sdk_api_version() -> i32 {
    // SAFETY: plain NDK query.
    unsafe { kr_ffi::bindings::system::OH_GetSdkApiVersion() }
}

/// A NUL-terminated UTF-8 string for the NDK (`CString::new` drops interior
/// NULs like the C++ `c_str()` would truncate).
pub(crate) fn c_text(text: &str) -> std::ffi::CString {
    std::ffi::CString::new(text).unwrap_or_default()
}

/// Reads a borrowed NUL-terminated UTF-8 C string (NULL -> "").
///
/// # Safety
/// `s` NULL or a live NUL-terminated string.
pub(crate) unsafe fn c_str<'a>(s: *const c_char) -> std::borrow::Cow<'a, str> {
    if s.is_null() {
        return std::borrow::Cow::Borrowed("");
    }
    // SAFETY: the caller guarantees a live NUL-terminated string.
    unsafe { CStr::from_ptr(s) }.to_string_lossy()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_and_enter_key_types_follow_krconvertutil() {
        assert_eq!(convert_to_input_type("number"), ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER);
        assert_eq!(convert_to_input_type("numberPassword"), ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD);
        assert_eq!(convert_to_input_type("decimal"), ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL);
        assert_eq!(convert_to_input_type("bogus"), ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NORMAL);
        assert_eq!(convert_to_text_area_type("phone"), ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_PHONE_NUMBER);
        assert_eq!(convert_to_text_area_type("password"), ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_NORMAL);
        assert_eq!(convert_to_enter_key_type("none"), ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEW_LINE);
        assert_eq!(convert_to_enter_key_type("x"), ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_DONE);
        assert_eq!(convert_enter_key_type_to_string(ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_SEND), "send");
        assert_eq!(convert_enter_key_type_to_string(ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEW_LINE), "");
    }

    #[test]
    fn post_processor_spans_come_back_as_a_json_array() {
        // The host has no adapter: INVALID word -> no spans.
        assert!(run_text_post_processor("a[smile]").is_none());
        assert!(!contains_image_span("abc"));
        // The word the C++ bridge builds: text / image(text, raw, size) / text.
        let mut array = kr_json::Json::array();
        let text = kr_json::Json::object();
        let mut text = text;
        text.object_put("type", &kr_json::Json::int(0));
        text.object_put("text", &kr_json::Json::string("a"));
        text.object_put("raw", &kr_json::Json::string(""));
        array.array_append(&text);
        let mut image = kr_json::Json::object();
        image.object_put("type", &kr_json::Json::int(1));
        image.object_put("text", &kr_json::Json::string("file:///tmp/smile.png"));
        image.object_put("raw", &kr_json::Json::string("[smile]"));
        image.object_put("width", &kr_json::Json::double(20.0));
        image.object_put("height", &kr_json::Json::double(12.5));
        array.array_append(&image);
        let spans = spans_from_word(array.into_raw()).expect("two spans");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0], PostProcessSpan { is_image: false, text_or_src: "a".into(), raw_literal: String::new(), width: 0.0, height: 0.0 });
        assert_eq!(spans[1], PostProcessSpan {
            is_image: true,
            text_or_src: "file:///tmp/smile.png".into(),
            raw_literal: "[smile]".into(),
            width: 20.0,
            height: 12.5,
        });
    }
}
