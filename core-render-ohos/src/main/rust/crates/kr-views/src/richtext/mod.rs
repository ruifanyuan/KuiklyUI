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

//! Port of `expand/components/richtext/**`: the rich text shadow
//! (`KRRichTextShadow`, pre-layout text measurement with
//! `OH_Drawing_Typography`), its view (`KRRichTextView`, an
//! `ARKUI_NODE_CUSTOM` drawn from `OnForegroundDraw`), the gradient
//! variants, the styled-string paragraph (`KRParagraph`), the custom emoji
//! pixelmap cache and the font adapter registry. Shared helpers live here;
//! each C++ file has its own module.

pub mod kr_custom_emoji_pixmap_cache;
pub mod kr_font_adapter_manager;
pub mod kr_gradient_rich_text_shadow;
pub mod kr_gradient_rich_text_view;
pub mod kr_paragraph;
pub mod kr_rich_text_shadow;
pub mod kr_rich_text_view;

use kr_json::{Json, JsonRef};
use std::os::raw::{c_char, c_void};
use std::sync::Arc;

pub use kr_custom_emoji_pixmap_cache::{KRCustomEmojiPixmapCache, Pixmap};
pub use kr_font_adapter_manager::KRFontAdapterManager;
pub use kr_gradient_rich_text_shadow::KRGradientRichTextShadow;
pub use kr_gradient_rich_text_view::KRGradientRichTextView;
pub use kr_paragraph::KRParagraph;
pub use kr_rich_text_shadow::{KRRichTextShadow, TypographyHandle};
pub use kr_rich_text_view::{KRRichTextView, ParagraphSelectionInfo};

/// `kuikly::util::UTF8ToUTF16` for Rust strings.
pub(crate) fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `KR_TEXT_RENDER_V2_ENABLED`: the styled-string (`ARKUI_NODE_TEXT`) path
/// is compiled in but switched off, as in C++.
pub const KR_TEXT_RENDER_V2_ENABLED: bool = false;

/// `kuikly::richtext::kInternalImageSrcKey`: the built-in span prop the
/// `richtext` post processor image segments carry (double underscores keep
/// it clear of business fields).
pub const INTERNAL_IMAGE_SRC_KEY: &str = "__kr_image_src__";

/// `KRTextSelectionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum TextSelectionType {
    Character = 0,
    Word = 1,
    Paragraph = 2,
    Sentence = 3,
    Span = 4,
    All = 9999,
}

/// `GetKRValue(key, span, props)`: the span member, else the prop, else
/// none (an empty `KRAnyValue`).
pub(crate) fn get_value<'a>(key: &str, span: Option<JsonRef<'a>>, props: Option<JsonRef<'a>>) -> Option<JsonRef<'a>> {
    span.and_then(|s| s.get(key)).or_else(|| props.and_then(|p| p.get(key)))
}

/// `ConvertToTextAlign` (`KRConvertUtil.cpp`).
pub(crate) fn convert_to_text_align(text_align: &str) -> u32 {
    kr_util::convert_to_text_align(text_align) as u32
}

/// `ConvertToTextDecoration`.
pub(crate) fn convert_to_text_decoration(text_decoration: &str) -> u32 {
    kr_util::convert_to_text_decoration(text_decoration) as u32
}

/// `ConvertToTextBreakMode` (`OH_Drawing_EllipsisModal`).
pub(crate) fn convert_to_text_break_mode(break_mode: &str) -> u32 {
    kr_util::convert_to_text_break_mode(break_mode) as u32
}

/// `IsEmptyTextBox`: a missing value or an empty string.
pub(crate) fn is_empty_text_box(value: Option<JsonRef<'_>>) -> bool {
    match value {
        None => true,
        Some(v) => {
            if let Some(u) = v.as_utf16() {
                return u.is_empty();
            }
            if let Some(s) = v.as_str() {
                return s.is_empty();
            }
            true
        }
    }
}

/// `KRRenderValue::toFloat()` (`toDouble` truncated to `f32`).
pub(crate) fn to_float(value: Option<JsonRef<'_>>) -> f32 {
    kr_core::value::to_double(value) as f32
}

/// `KRRenderValue::toString()` of an optional value ("" when absent).
pub(crate) fn to_string(value: Option<JsonRef<'_>>) -> String {
    kr_core::value::to_string(value)
}

/// `LinearGradientParser` stops -> `(colors, stops)` for
/// `OH_Drawing_ShaderEffectCreateLinearGradient`; the last stop is forced
/// to `1.0`, as in C++.
pub(crate) fn shader_stops(gradient: &kr_util::LinearGradient) -> (Vec<u32>, Vec<f32>) {
    let mut stops = gradient.locations().to_vec();
    if let Some(last) = stops.last_mut() {
        *last = 1.0;
    }
    (gradient.colors().to_vec(), stops)
}

/// Copies the members `keys` of `src` into a fresh object (`CopyParamIfPresent`).
pub(crate) fn copy_params(src: &Json, keys: &[&str]) -> Json {
    let mut params = Json::object();
    for key in keys {
        if let Some(v) = src.as_ref().get(key) {
            params.object_put(key, &v.retain());
        }
    }
    params
}

/// `new_map.erase(key)`: a copy of the object without `keys`.
pub(crate) fn object_without(src: &Json, keys: &[&str]) -> Json {
    let mut out = Json::object();
    src.as_ref().for_each(|key, value| {
        if !keys.contains(&key) {
            out.object_put(key, &value.retain());
        }
        true
    });
    out
}

/// The root's `NativeResourceManager *` (`GetNativeResourceManager`).
pub(crate) fn root_native_resource_manager(root: kr_core::host::RootPtr) -> *mut c_void {
    root.root().native_resource_manager()
}

// ---- text post processor island (api/src/Kuikly.cpp through bridge/kr_cpp_richtext.cpp) ----

/// `KRRenderView::IsPerformMainTasking()` through the root's core.
pub(crate) fn core_is_perform_main_tasking(core: &kr_core::core::RenderCore) -> bool {
    core.is_perform_main_tasking()
}

/// `kuikly::text::KRTextPostProcessSpan::Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPostProcessSpanType {
    Text,
    Image,
}

/// `kuikly::text::KRTextPostProcessSpan`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPostProcessSpan {
    pub ty: TextPostProcessSpanType,
    /// Text: UTF-8 text. Image: addressable URI.
    pub text_or_src: String,
    /// Image only: `<= 0` means "adapt to the font size".
    pub width: f32,
    pub height: f32,
}

// `KRCppText_RunPostProcessor(name, text)` (`bridge/kr_cpp_text.h`, the
// input track's entry into `kuikly::text::RunTextPostProcessor`): an
// OWNED KRJSON array of `{type, text, raw, width, height}` objects,
// INVALID without a result.
#[cfg(target_env = "ohos")]
extern "C-unwind" {
    fn KRCppText_RunPostProcessor(name: *const c_char, text_utf8: *const c_char) -> u64;
}

#[cfg(not(target_env = "ohos"))]
#[allow(non_snake_case)]
unsafe extern "C-unwind" fn KRCppText_RunPostProcessor(_name: *const c_char, _text_utf8: *const c_char) -> u64 {
    kr_ffi::json::KRJSON_INVALID
}

/// `kuikly::text::RunTextPostProcessor(name, text, out_spans)`: `None`
/// when no adapter is registered or it produced nothing.
pub(crate) fn run_text_post_processor(name: &str, text: &str) -> Option<Vec<TextPostProcessSpan>> {
    let name = std::ffi::CString::new(name).unwrap_or_default();
    let text = std::ffi::CString::new(text).unwrap_or_default();
    // SAFETY: both strings are live for the call; the array is OWNED.
    let raw = unsafe { KRCppText_RunPostProcessor(name.as_ptr(), text.as_ptr()) };
    if raw == kr_ffi::json::KRJSON_INVALID {
        return None;
    }
    // SAFETY: the word is OWNED.
    let spans = unsafe { Json::from_owned(raw) };
    let spans_ref = spans.as_ref();
    if !spans_ref.is_array() || spans_ref.size() == 0 {
        return None;
    }
    Some(
        (0..spans_ref.size())
            .filter_map(|i| spans_ref.at(i))
            .map(|span| TextPostProcessSpan {
                ty: if span.get("type").is_some_and(|t| t.to_int(0) == 1) {
                    TextPostProcessSpanType::Image
                } else {
                    TextPostProcessSpanType::Text
                },
                text_or_src: span.get("text").map_or_else(String::new, |v| v.to_string_lossy()),
                width: span.get("width").map_or(0.0, |v| v.to_double(0.0) as f32),
                height: span.get("height").map_or(0.0, |v| v.to_double(0.0) as f32),
            })
            .collect(),
    )
}

/// Registers the richtext views and shadows (`ComponentsRegisterEntry.h`).
/// Called from `kr_views::register_builtin_views`.
pub fn register() {
    use kr_core::shadow::Shadow;
    use kr_core::view::View;
    kr_core::shadow_registry::register("KRRichTextView", || {
        KRGradientRichTextShadow::create() as Arc<dyn Shadow>
    });
    kr_core::shadow_registry::register("KRGradientRichTextView", || {
        KRGradientRichTextShadow::create() as Arc<dyn Shadow>
    });
    kr_core::view_registry::register("KRRichTextView", || KRRichTextView::create() as Arc<dyn View>);
    kr_core::view_registry::register("KRGradientRichTextView", || {
        KRGradientRichTextView::create() as Arc<dyn View>
    });
}

/// Resolves a weak `OnceLock` of a `dlsym` address to a typed function.
pub(crate) fn weak_fn<T: Copy>(cell: &std::sync::OnceLock<usize>, name: &[u8]) -> Option<T> {
    let addr = *cell.get_or_init(|| crate::node::weak_symbol(name) as usize);
    (addr != 0).then(|| unsafe { std::mem::transmute_copy::<usize, T>(&addr) })
}

/// Declares an accessor for a weakly linked SDK symbol (API compatibility
/// on older systems: a null address means "not available").
macro_rules! weak_drawing_fn {
    ($(#[$m:meta])* fn $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty, $symbol:literal) => {
        $(#[$m])*
        pub(crate) fn $name() -> Option<unsafe extern "C" fn($($ty),*) -> $ret> {
            static ADDR: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            crate::richtext::weak_fn(&ADDR, concat!($symbol, "\0").as_bytes())
        }
    };
}
pub(crate) use weak_drawing_fn;

#[cfg(test)]
mod tests {
    use super::*;
    use kr_util::LinearGradient;

    #[test]
    fn converters_match_the_cpp_tables() {
        use kr_ffi::bindings::drawing::*;
        assert_eq!(convert_to_text_align("center"), OH_Drawing_TextAlign_TEXT_ALIGN_CENTER);
        assert_eq!(convert_to_text_align("justify"), OH_Drawing_TextAlign_TEXT_ALIGN_JUSTIFY);
        assert_eq!(convert_to_text_align(""), OH_Drawing_TextAlign_TEXT_ALIGN_LEFT);
        assert_eq!(convert_to_text_decoration("underline"), OH_Drawing_TextDecoration_TEXT_DECORATION_UNDERLINE);
        assert_eq!(convert_to_text_decoration("x"), OH_Drawing_TextDecoration_TEXT_DECORATION_NONE);
        assert_eq!(convert_to_text_break_mode("head"), OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_HEAD);
        assert_eq!(convert_to_text_break_mode("clip"), OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_TAIL);
    }

    #[test]
    fn shader_stops_force_the_last_location_to_one() {
        let g = LinearGradient::parse_css("linear-gradient(1,#FF0000 0.2,#00FF00 0.5)").expect("parsed");
        let (colors, stops) = shader_stops(&g);
        assert_eq!(colors.len(), 2);
        assert_eq!(stops, vec![0.2, 1.0]);
    }

    #[test]
    fn empty_text_box_detection() {
        let empty = Json::string("");
        let text = Json::string("a");
        let parsed = Json::parse(r#"{"text":"a","value":""}"#).unwrap();
        assert!(is_empty_text_box(None));
        assert!(is_empty_text_box(Some(empty.as_ref())));
        assert!(!is_empty_text_box(Some(text.as_ref())));
        let span = parsed.as_ref();
        assert!(is_empty_text_box(get_value("value", Some(span), None)));
        assert_eq!(to_string(get_value("text", Some(span), None)), "a");
        assert_eq!(get_value("missing", Some(span), None).map(|v| v.dump()), None);
        let props = Json::parse(r#"{"fontSize":18}"#).unwrap();
        assert_eq!(to_float(get_value("fontSize", Some(span), Some(props.as_ref()))), 18.0);
    }
}
