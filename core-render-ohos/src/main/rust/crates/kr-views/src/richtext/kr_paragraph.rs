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

//! Port of `expand/components/richtext/KRParagraph.{h,cpp}`: the
//! `ArkUI_StyledString` paragraph (`KR_TEXT_RENDER_V2_ENABLED` path and
//! the measuring pass a gradient span runs before its shader is built).

use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Arc;

use kr_ffi::bindings::arkui::{
    OH_ArkUI_StyledString_AddPlaceholder, OH_ArkUI_StyledString_AddText, OH_ArkUI_StyledString_Create,
    OH_ArkUI_StyledString_CreateTypography, OH_ArkUI_StyledString_Destroy, OH_ArkUI_StyledString_PopTextStyle,
    OH_ArkUI_StyledString_PushTextStyle, ArkUI_StyledString,
};
use kr_ffi::bindings::drawing::*;
use kr_json::Json;

use super::kr_rich_text_shadow::{
    add_text_style_shadows_and_stroke, font_collection, shader_for_gradient,
    weak_set_typography_vertical_alignment, SHADER_EFFECT_DESTROY_API_LEVEL,
};
use super::{
    convert_to_text_align, convert_to_text_break_mode, convert_to_text_decoration, get_value,
    to_float, to_string,
};
use crate::node;
use crate::view_util::{convert_font_weight, convert_to_font_style};
use kr_util::convert_to_hex_color;

/// `KRParagraph`.
pub struct KRParagraph {
    /// `TEXT_DIRECTION_LTR`.
    text_direction: u32,
    spans: Vec<Json>,
    props: Json,
    font_size_scale: f32,
    font_weight_scale: f32,
    density: f32,
    char_offset: i32,
    placeholder_count: i32,
    span_index: i32,
    placeholder_index_map: HashMap<i32, i32>,
    /// `(span_index, begin, end)`.
    span_offsets: Vec<(i32, i32, i32)>,
    styled_string: *mut ArkUI_StyledString,
    typography: *mut OH_Drawing_Typography,
    linear_gradient: Option<Arc<kr_util::LinearGradient>>,
    measured_width: f32,
    measured_height: f32,
    resource_manager: *mut c_void,
}

// The paragraph is used by one thread at a time (context thread while
// measuring, main thread for hit tests), like the C++ object.
unsafe impl Send for KRParagraph {}
unsafe impl Sync for KRParagraph {}

impl Drop for KRParagraph {
    fn drop(&mut self) {
        // SAFETY: both pointers were created by this paragraph.
        unsafe {
            if !self.styled_string.is_null() {
                OH_ArkUI_StyledString_Destroy(self.styled_string);
                self.styled_string = std::ptr::null_mut();
            }
            if !self.typography.is_null() {
                OH_Drawing_DestroyTypography(self.typography);
                self.typography = std::ptr::null_mut();
            }
        }
    }
}

impl KRParagraph {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        spans: Vec<Json>,
        props: Json,
        font_size_scale: f32,
        font_weight_scale: f32,
        density: f32,
        resource_manager: *mut c_void,
        gradient: Option<Arc<kr_util::LinearGradient>>,
    ) -> KRParagraph {
        KRParagraph {
            text_direction: OH_Drawing_TextDirection_TEXT_DIRECTION_LTR,
            spans,
            props,
            font_size_scale,
            font_weight_scale,
            density,
            char_offset: 0,
            placeholder_count: 0,
            span_index: 0,
            placeholder_index_map: HashMap::new(),
            span_offsets: Vec::new(),
            styled_string: std::ptr::null_mut(),
            typography: std::ptr::null_mut(),
            linear_gradient: gradient,
            measured_width: 0.0,
            measured_height: 0.0,
            resource_manager,
        }
    }

    /// `Measure(max_width_pt)`.
    pub fn measure(&mut self, max_width_pt: f32) -> (f32, f32) {
        let mut styled_string = self.build_styled_string(0.0, 0.0);
        let mut result = self.measure_styled(styled_string, max_width_pt, f32::INFINITY);
        self.measured_width = result.0;
        self.measured_height = result.1;
        if self.linear_gradient.is_some() {
            // SAFETY: the first string was created above and is replaced.
            unsafe {
                OH_ArkUI_StyledString_Destroy(styled_string);
            }
            styled_string = self.build_styled_string(result.0, result.1);
            self.styled_string = styled_string;
            result = self.measure_styled(styled_string, result.0, result.1);
            self.measured_width = result.0;
            self.measured_height = result.1;
            self.typography = result.2;
            return (result.0, result.1);
        }
        self.styled_string = styled_string;
        self.typography = result.2;
        (result.0, result.1)
    }

    /// `Measure(styled_string, max_width_pt, max_height_pt)`.
    fn measure_styled(
        &self,
        styled_string: *mut ArkUI_StyledString,
        max_width_pt: f32,
        _max_height_pt: f32,
    ) -> (f32, f32, *mut OH_Drawing_Typography) {
        if styled_string.is_null() {
            return (0.0, 0.0, std::ptr::null_mut());
        }
        // SAFETY: `styled_string` is live for the call; `typo` is owned by
        // the caller.
        // The styled-string API declares its own opaque typography type.
        let typo = unsafe { OH_ArkUI_StyledString_CreateTypography(styled_string) as *mut OH_Drawing_Typography };
        // headIndent: first element indents the first line, 0 the rest.
        let head_indent = to_float(self.props.as_ref().get("headIndent"));
        if head_indent > 0.0 {
            let indents = [head_indent * self.density, 0.0f32];
            // SAFETY: `typo` live; the array has the announced length.
            unsafe { OH_Drawing_TypographySetIndents(typo, 2, indents.as_ptr()) };
        }
        // SAFETY: layout / queries on the live typography.
        unsafe {
            OH_Drawing_TypographyLayout(typo, max_width_pt as f64 * self.density as f64);
            let paragraph_height = OH_Drawing_TypographyGetHeight(typo) as f32 / self.density;
            let max_width = max_width_pt as f64 * self.density as f64;
            let longest_line_width = (OH_Drawing_TypographyGetLongestLine(typo).ceil()).clamp(0.0, max_width);
            let paragraph_width = longest_line_width as f32 / self.density;
            (paragraph_width, paragraph_height, typo)
        }
    }

    /// `GetStyledString()`.
    pub fn styled_string(&self) -> *mut ArkUI_StyledString {
        self.styled_string
    }

    /// `CreateTypographyStyle`.
    fn create_typography_style(&self) -> *mut OH_Drawing_TypographyStyle {
        let props = self.props.as_ref();
        // SAFETY: the style is created and owned by the caller.
        let style = unsafe { OH_Drawing_CreateTypographyStyle() };
        // Centre vertically when the system offers the API (20+).
        if let Some(set) = weak_set_typography_vertical_alignment() {
            // SAFETY: `style` live.
            unsafe {
                set(
                    style,
                    OH_Drawing_TextVerticalAlignment_TEXT_VERTICAL_ALIGNMENT_CENTER as c_int,
                )
            };
        }
        let mut number_of_lines = kr_core::value::to_int(props.get("numberOfLines"));
        if number_of_lines == 0 {
            number_of_lines = i32::MAX;
        }
        let text_align = convert_to_text_align(&to_string(props.get("textAlign")));
        let line_break_mode_str = to_string(props.get("lineBreakMode"));
        let line_break_mode = convert_to_text_break_mode(&line_break_mode_str);
        let work_break = if number_of_lines == 1 {
            OH_Drawing_WordBreakType_WORD_BREAK_TYPE_BREAK_ALL
        } else {
            OH_Drawing_WordBreakType_WORD_BREAK_TYPE_BREAK_WORD
        };
        let ellipsis: &std::ffi::CStr = if line_break_mode_str == "clip" { c"" } else { c"…" };
        // SAFETY: plain setters on the live style.
        unsafe {
            OH_Drawing_SetTypographyTextMaxLines(style, number_of_lines as i32);
            OH_Drawing_SetTypographyTextDirection(style, self.text_direction as i32);
            OH_Drawing_SetTypographyTextAlign(style, text_align as i32);
            OH_Drawing_SetTypographyTextEllipsisModal(style, line_break_mode as i32);
            OH_Drawing_SetTypographyTextEllipsis(style, ellipsis.as_ptr());
            OH_Drawing_SetTypographyTextWordBreakType(style, work_break as i32);
        }
        style
    }

    /// `AddSpanToStyledString`.
    fn add_span_to_styled_string(&mut self, span: &Json, styled_string: *mut ArkUI_StyledString) {
        let dpi = node::dpi();
        let props = self.props.as_ref();
        let span_ref = Some(span.as_ref());
        let font_size = {
            let fs = to_float(get_value("fontSize", span_ref, Some(props)));
            (if fs == 0.0 { 15.0 } else { fs }) * dpi * self.font_size_scale
        };
        let mut text_value = get_value("value", span_ref, None);
        let mut text = to_string(text_value);
        if text.is_empty() {
            text_value = get_value("text", span_ref, None);
            text = to_string(text_value);
        }
        let font_weight = convert_font_weight(
            kr_core::value::to_int(get_value("fontWeight", span_ref, Some(props))),
            self.font_weight_scale,
        );
        let color_str = to_string(get_value("color", span_ref, Some(props)));
        let font_family = to_string(get_value("fontFamily", span_ref, Some(props)));
        let color = if color_str.is_empty() { 0xff000000 } else { convert_to_hex_color(&color_str) };
        let mut line_height = to_float(get_value("lineHeight", span_ref, Some(props))) / (font_size / dpi);
        let line_spacing = to_float(get_value("lineSpacing", span_ref, Some(props))) / (font_size / dpi);
        let _text_align = convert_to_text_align(&to_string(get_value("textAlign", span_ref, Some(props))));
        let text_decoration = convert_to_text_decoration(&to_string(get_value(
            "textDecoration",
            span_ref,
            Some(props),
        )));
        let font_style = convert_to_font_style(&to_string(get_value("fontStyle", span_ref, Some(props))));
        let letter_spacing = kr_core::value::to_double(get_value("letterSpacing", span_ref, Some(props)));
        let text_shadow_str = to_string(get_value("textShadow", span_ref, Some(props)));
        let stroke_width = to_float(get_value("strokeWidth", span_ref, Some(props)));
        let stroke_color_str = to_string(get_value("strokeColor", span_ref, Some(props)));
        let placeholder_width = kr_core::value::to_double(get_value("placeholderWidth", span_ref, None));

        // SAFETY: the text style and brush are created here and destroyed below.
        let txt_style = unsafe { OH_Drawing_CreateTextStyle() };
        let text_foreground_brush = unsafe { OH_Drawing_BrushCreate() };
        unsafe {
            OH_Drawing_SetTextStyleColor(txt_style, color);
            add_text_style_shadows_and_stroke(
                txt_style,
                &text_shadow_str,
                &stroke_color_str,
                stroke_width,
            );
            let shader_effect = shader_for_gradient(self.linear_gradient.as_deref(), self.measured_width, self.measured_height, self.density);
            match shader_effect {
                Some(shader) => OH_Drawing_BrushSetShaderEffect(text_foreground_brush, shader),
                None => OH_Drawing_BrushSetColor(text_foreground_brush, color),
            }
            OH_Drawing_SetTextStyleForegroundBrush(txt_style, text_foreground_brush);
            OH_Drawing_BrushDestroy(text_foreground_brush);
            if let Some(shader) = shader_effect {
                if kr_ffi::bindings::system::OH_GetSdkApiVersion() as u32 >= SHADER_EFFECT_DESTROY_API_LEVEL {
                    OH_Drawing_ShaderEffectDestroy(shader);
                }
            }
            OH_Drawing_SetTextStyleFontSize(txt_style, font_size as f64);
            OH_Drawing_SetTextStyleFontWeight(txt_style, font_weight);
            OH_Drawing_SetTextStyleBaseLine(txt_style, OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC as i32);
            OH_Drawing_SetTextStyleDecoration(txt_style, text_decoration as i32);
            OH_Drawing_SetTextStyleFontStyle(txt_style, font_style);
            if letter_spacing > 0.0 {
                OH_Drawing_SetTextStyleLetterSpacing(txt_style, letter_spacing * dpi as f64);
            }
            if line_spacing > 0.0 {
                OH_Drawing_SetTextStyleFontHeight(txt_style, (line_spacing + line_height.max(1.0)) as f64);
            } else if line_height > 0.0 {
                line_height = line_height.max(1.0);
                OH_Drawing_SetTextStyleFontHeight(txt_style, line_height as f64);
            }
            if !font_family.is_empty() {
                let family = std::ffi::CString::new(font_family.as_str()).unwrap_or_default();
                let families = [family.as_ptr() as *const c_char];
                OH_Drawing_SetTextStyleFontFamilies(txt_style, 1, families.as_ptr() as *mut *const c_char);
                super::kr_rich_text_shadow::load_custom_font(&font_family, self.resource_manager);
            }

            OH_ArkUI_StyledString_PushTextStyle(styled_string, txt_style as *mut _);
            if placeholder_width != 0.0 {
                let placeholder_height = kr_core::value::to_double(get_value("placeholderHeight", span_ref, None));
                let mut inline_view = OH_Drawing_PlaceholderSpan {
                    width: placeholder_width * dpi as f64,
                    height: placeholder_height * dpi as f64,
                    alignment: OH_Drawing_PlaceholderVerticalAlignment_ALIGNMENT_CENTER_OF_ROW_BOX,
                    baseline: OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC,
                    baselineOffset: 0.0,
                };
                let placeholder: *mut OH_Drawing_PlaceholderSpan = &mut inline_view;
                OH_ArkUI_StyledString_AddPlaceholder(styled_string, placeholder as *mut _);
                self.placeholder_index_map.insert(self.span_index, self.placeholder_count);
                self.placeholder_count += 1;
                self.char_offset += 1;
            } else {
                let text_c = std::ffi::CString::new(text.as_str()).unwrap_or_default();
                OH_ArkUI_StyledString_AddText(styled_string, text_c.as_ptr());
                let code_point_count = match text_value.and_then(|v| v.as_utf16()) {
                    Some(u) => u.len(),
                    None => text.encode_utf16().count(),
                } as i32;
                self.span_offsets
                    .push((self.span_index, self.char_offset, self.char_offset + code_point_count));
                self.char_offset += code_point_count;
            }
            self.span_index += 1;
            OH_ArkUI_StyledString_PopTextStyle(styled_string);
            OH_Drawing_DestroyTextStyle(txt_style);
        }
    }

    /// `BuildStyledString(width, height)`.
    fn build_styled_string(&mut self, _width: f32, _height: f32) -> *mut ArkUI_StyledString {
        self.char_offset = 0;
        self.span_index = 0;
        self.placeholder_count = 0;
        self.span_offsets.clear();
        self.placeholder_index_map.clear();
        // SAFETY: the style is destroyed below; the styled string is owned by the caller.
        unsafe {
            let typography_style = self.create_typography_style();
            let styled_string = OH_ArkUI_StyledString_Create(typography_style as *mut _, font_collection() as *mut _);
            let spans = std::mem::take(&mut self.spans);
            for span in &spans {
                let parsed = span.as_ref().parsed().unwrap_or_else(|| span.clone());
                self.add_span_to_styled_string(&parsed, styled_string);
            }
            self.spans = spans;
            OH_Drawing_DestroyTypographyStyle(typography_style);
            styled_string
        }
    }

    /// `SpanRect(spanIndex)`: `(x, y, width, height)` in px.
    pub fn span_rect(&self, span_index: i32) -> (f32, f32, f32, f32) {
        if self.typography.is_null() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let Some(&placeholder_index) = self.placeholder_index_map.get(&span_index) else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        // SAFETY: `typography` is live; the text box array is destroyed here.
        unsafe {
            let rects = OH_Drawing_TypographyGetRectsForPlaceholders(self.typography);
            let (x, y) = (
                OH_Drawing_GetLeftFromTextBox(rects, placeholder_index),
                OH_Drawing_GetTopFromTextBox(rects, placeholder_index),
            );
            let width = OH_Drawing_GetRightFromTextBox(rects, placeholder_index) - x;
            let height = OH_Drawing_GetBottomFromTextBox(rects, placeholder_index) - y;
            OH_Drawing_TypographyDestroyTextBox(rects);
            (x, y, width, height)
        }
    }

    /// `SpanIndexAt(spanX, spanY)` (vp).
    pub fn span_index_at(&self, span_x: f32, span_y: f32) -> i32 {
        if self.typography.is_null() {
            return -1;
        }
        let dpi = node::dpi();
        for &(span_index, begin, end) in &self.span_offsets {
            // SAFETY: `typography` live; the text box array is destroyed here.
            let hit = unsafe {
                let bbox = OH_Drawing_TypographyGetRectsForRange(
                    self.typography,
                    begin as usize,
                    end as usize,
                    OH_Drawing_RectHeightStyle_RECT_HEIGHT_STYLE_MAX,
                    OH_Drawing_RectWidthStyle_RECT_WIDTH_STYLE_MAX,
                );
                let n = OH_Drawing_GetSizeOfTextBox(bbox) as i32;
                let mut hit = false;
                for box_index in 0..n {
                    let left = OH_Drawing_GetLeftFromTextBox(bbox, box_index) / dpi;
                    let right = OH_Drawing_GetRightFromTextBox(bbox, box_index) / dpi;
                    let top = OH_Drawing_GetTopFromTextBox(bbox, box_index) / dpi;
                    let bottom = OH_Drawing_GetBottomFromTextBox(bbox, box_index) / dpi;
                    if span_x >= left && span_x < right && span_y >= top && span_y < bottom {
                        hit = true;
                        break;
                    }
                }
                OH_Drawing_TypographyDestroyTextBox(bbox);
                hit
            };
            if hit {
                return span_index;
            }
        }
        -1
    }
}
