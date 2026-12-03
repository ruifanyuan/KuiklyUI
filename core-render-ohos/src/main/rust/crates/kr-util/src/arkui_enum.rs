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

//! The ArkUI / Drawing enum conversions of the deleted
//! `utils/KRConvertUtil.cpp`. `kr-util` has no bindgen dependency, so the
//! SDK values are spelled out as `i32` constants (like
//! [`crate::LINEAR_GRADIENT_DIRECTION_TOP`]); `kr-views` asserts them
//! against `kr-ffi` in its tests.

// `ArkUI_TextAlignment`.
pub const ARKUI_TEXT_ALIGNMENT_START: i32 = 0;
pub const ARKUI_TEXT_ALIGNMENT_CENTER: i32 = 1;
pub const ARKUI_TEXT_ALIGNMENT_END: i32 = 2;
pub const ARKUI_TEXT_ALIGNMENT_JUSTIFY: i32 = 3;

// `ArkUI_BorderStyle`.
pub const ARKUI_BORDER_STYLE_SOLID: i32 = 0;
pub const ARKUI_BORDER_STYLE_DASHED: i32 = 1;
pub const ARKUI_BORDER_STYLE_DOTTED: i32 = 2;

// `ArkUI_TextInputType`.
pub const ARKUI_TEXTINPUT_TYPE_NORMAL: i32 = 0;
pub const ARKUI_TEXTINPUT_TYPE_NUMBER: i32 = 2;
pub const ARKUI_TEXTINPUT_TYPE_PHONE_NUMBER: i32 = 3;
pub const ARKUI_TEXTINPUT_TYPE_EMAIL: i32 = 5;
pub const ARKUI_TEXTINPUT_TYPE_PASSWORD: i32 = 7;
pub const ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD: i32 = 8;
pub const ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL: i32 = 12;

// `ArkUI_TextAreaType`.
pub const ARKUI_TEXTAREA_TYPE_NORMAL: i32 = 0;
pub const ARKUI_TEXTAREA_TYPE_NUMBER: i32 = 2;
pub const ARKUI_TEXTAREA_TYPE_PHONE_NUMBER: i32 = 3;
pub const ARKUI_TEXTAREA_TYPE_EMAIL: i32 = 5;

// `ArkUI_EnterKeyType`.
pub const ARKUI_ENTER_KEY_TYPE_GO: i32 = 2;
pub const ARKUI_ENTER_KEY_TYPE_SEARCH: i32 = 3;
pub const ARKUI_ENTER_KEY_TYPE_SEND: i32 = 4;
pub const ARKUI_ENTER_KEY_TYPE_NEXT: i32 = 5;
pub const ARKUI_ENTER_KEY_TYPE_DONE: i32 = 6;
pub const ARKUI_ENTER_KEY_TYPE_PREVIOUS: i32 = 7;
pub const ARKUI_ENTER_KEY_TYPE_NEW_LINE: i32 = 8;

// `ArkUI_FontWeight` / `OH_Drawing_FontWeight`: the same nine buckets.
pub const FONT_WEIGHT_100: i32 = 0;
pub const FONT_WEIGHT_400: i32 = 3;
pub const FONT_WEIGHT_900: i32 = 8;

// `OH_Drawing_TextAlign`.
pub const TEXT_ALIGN_LEFT: i32 = 0;
pub const TEXT_ALIGN_RIGHT: i32 = 1;
pub const TEXT_ALIGN_CENTER: i32 = 2;
pub const TEXT_ALIGN_JUSTIFY: i32 = 3;

// `OH_Drawing_TextDecoration`.
pub const TEXT_DECORATION_NONE: i32 = 0;
pub const TEXT_DECORATION_UNDERLINE: i32 = 1;
pub const TEXT_DECORATION_LINE_THROUGH: i32 = 4;

// `OH_Drawing_EllipsisModal`.
pub const ELLIPSIS_MODAL_HEAD: i32 = 0;
pub const ELLIPSIS_MODAL_MIDDLE: i32 = 1;
pub const ELLIPSIS_MODAL_TAIL: i32 = 2;

// `OH_Drawing_FontStyle`.
pub const FONT_STYLE_NORMAL: i32 = 0;
pub const FONT_STYLE_ITALIC: i32 = 1;

/// `ConvertToArkUITextAlign`: `"left"` (and anything unknown) is `START`.
pub fn convert_to_arkui_text_align(text_align: &str) -> i32 {
    match text_align {
        "center" => ARKUI_TEXT_ALIGNMENT_CENTER,
        "right" => ARKUI_TEXT_ALIGNMENT_END,
        "justify" => ARKUI_TEXT_ALIGNMENT_JUSTIFY,
        _ => ARKUI_TEXT_ALIGNMENT_START,
    }
}

/// `ConverToBorderStyle` (the C++ name kept a typo; solid is the default).
pub fn conver_to_border_style(style: &str) -> i32 {
    match style {
        "dotted" => ARKUI_BORDER_STYLE_DOTTED,
        "dashed" => ARKUI_BORDER_STYLE_DASHED,
        _ => ARKUI_BORDER_STYLE_SOLID,
    }
}

/// `ConvertToInputType`: keyboard type of a single-line text input.
pub fn convert_to_input_type(input_type: &str) -> i32 {
    match input_type {
        "number" => ARKUI_TEXTINPUT_TYPE_NUMBER,
        "phone" => ARKUI_TEXTINPUT_TYPE_PHONE_NUMBER,
        "email" => ARKUI_TEXTINPUT_TYPE_EMAIL,
        "password" => ARKUI_TEXTINPUT_TYPE_PASSWORD,
        "numberPassword" => ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD,
        "decimal" => ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL,
        _ => ARKUI_TEXTINPUT_TYPE_NORMAL,
    }
}

/// `KRTextAreaView::UpdateInputNodeKeyboardType`: a text area only knows
/// NORMAL / NUMBER / PHONE_NUMBER / EMAIL.
pub fn convert_to_text_area_type(input_type: &str) -> i32 {
    match input_type {
        "number" => ARKUI_TEXTAREA_TYPE_NUMBER,
        "phone" => ARKUI_TEXTAREA_TYPE_PHONE_NUMBER,
        "email" => ARKUI_TEXTAREA_TYPE_EMAIL,
        _ => ARKUI_TEXTAREA_TYPE_NORMAL,
    }
}

/// `ConvertToEnterKeyType`: `"none"` is the new-line key; unknown is `DONE`.
pub fn convert_to_enter_key_type(enter_key_type: &str) -> i32 {
    match enter_key_type {
        "search" => ARKUI_ENTER_KEY_TYPE_SEARCH,
        "send" => ARKUI_ENTER_KEY_TYPE_SEND,
        "go" => ARKUI_ENTER_KEY_TYPE_GO,
        "next" => ARKUI_ENTER_KEY_TYPE_NEXT,
        "previous" => ARKUI_ENTER_KEY_TYPE_PREVIOUS,
        "none" => ARKUI_ENTER_KEY_TYPE_NEW_LINE,
        _ => ARKUI_ENTER_KEY_TYPE_DONE,
    }
}

/// `ConvertEnterKeyTypeToString` (empty for anything unmapped).
pub fn convert_enter_key_type_to_string(enter_key_type: i32) -> &'static str {
    match enter_key_type {
        ARKUI_ENTER_KEY_TYPE_SEARCH => "search",
        ARKUI_ENTER_KEY_TYPE_SEND => "send",
        ARKUI_ENTER_KEY_TYPE_GO => "go",
        ARKUI_ENTER_KEY_TYPE_DONE => "done",
        ARKUI_ENTER_KEY_TYPE_NEXT => "next",
        ARKUI_ENTER_KEY_TYPE_PREVIOUS => "previous",
        _ => "",
    }
}

/// `ConvertFontWeightCommon`: CSS weight (default 400) scaled, then bucketed
/// into the nine weight levels (`ARKUI_FONT_WEIGHT_W100` .. `W900` ==
/// `FONT_WEIGHT_100` .. `900`).
pub fn convert_font_weight(font_weight: i32, scale: f32) -> i32 {
    let weight = if font_weight == 0 { 400 } else { font_weight };
    let scale = if scale <= 0.00001 { 1.0 } else { scale };
    let scaled = (weight as f32 * scale) as i32;
    ((scaled + 50) / 100 - 1).clamp(FONT_WEIGHT_100, FONT_WEIGHT_900)
}

/// `ConvertToTextAlign` (`OH_Drawing_TextAlign`).
pub fn convert_to_text_align(text_align: &str) -> i32 {
    match text_align {
        "center" => TEXT_ALIGN_CENTER,
        "right" => TEXT_ALIGN_RIGHT,
        "justify" => TEXT_ALIGN_JUSTIFY,
        _ => TEXT_ALIGN_LEFT,
    }
}

/// `ConvertToTextDecoration`.
pub fn convert_to_text_decoration(text_decoration: &str) -> i32 {
    match text_decoration {
        "underline" => TEXT_DECORATION_UNDERLINE,
        "line-through" => TEXT_DECORATION_LINE_THROUGH,
        _ => TEXT_DECORATION_NONE,
    }
}

/// `ConvertToTextBreakMode` (`OH_Drawing_EllipsisModal`; tail is default).
pub fn convert_to_text_break_mode(break_mode: &str) -> i32 {
    match break_mode {
        "middle" => ELLIPSIS_MODAL_MIDDLE,
        "head" => ELLIPSIS_MODAL_HEAD,
        _ => ELLIPSIS_MODAL_TAIL,
    }
}

/// `ConvertToFontStyle`.
pub fn convert_to_font_style(font_style: &str) -> i32 {
    if font_style == "italic" {
        FONT_STYLE_ITALIC
    } else {
        FONT_STYLE_NORMAL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_align_and_border_style_map_the_cpp_strings() {
        assert_eq!(convert_to_arkui_text_align("center"), ARKUI_TEXT_ALIGNMENT_CENTER);
        assert_eq!(convert_to_arkui_text_align("right"), ARKUI_TEXT_ALIGNMENT_END);
        assert_eq!(convert_to_arkui_text_align("justify"), ARKUI_TEXT_ALIGNMENT_JUSTIFY);
        assert_eq!(convert_to_arkui_text_align("left"), ARKUI_TEXT_ALIGNMENT_START);
        assert_eq!(convert_to_arkui_text_align("Start"), ARKUI_TEXT_ALIGNMENT_START, "unknown -> START");

        assert_eq!(conver_to_border_style("dotted"), ARKUI_BORDER_STYLE_DOTTED);
        assert_eq!(conver_to_border_style("dashed"), ARKUI_BORDER_STYLE_DASHED);
        assert_eq!(conver_to_border_style("solid"), ARKUI_BORDER_STYLE_SOLID);
        assert_eq!(conver_to_border_style(""), ARKUI_BORDER_STYLE_SOLID);
    }

    #[test]
    fn input_types_cover_every_cpp_branch() {
        let cases = [
            ("number", ARKUI_TEXTINPUT_TYPE_NUMBER),
            ("phone", ARKUI_TEXTINPUT_TYPE_PHONE_NUMBER),
            ("email", ARKUI_TEXTINPUT_TYPE_EMAIL),
            ("password", ARKUI_TEXTINPUT_TYPE_PASSWORD),
            ("numberPassword", ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD),
            ("decimal", ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL),
            ("text", ARKUI_TEXTINPUT_TYPE_NORMAL),
        ];
        for (name, value) in cases {
            assert_eq!(convert_to_input_type(name), value, "{name}");
        }
        assert_eq!(convert_to_text_area_type("number"), ARKUI_TEXTAREA_TYPE_NUMBER);
        assert_eq!(convert_to_text_area_type("phone"), ARKUI_TEXTAREA_TYPE_PHONE_NUMBER);
        assert_eq!(convert_to_text_area_type("email"), ARKUI_TEXTAREA_TYPE_EMAIL);
        assert_eq!(convert_to_text_area_type("password"), ARKUI_TEXTAREA_TYPE_NORMAL);
    }

    #[test]
    fn enter_key_types_round_trip() {
        for name in ["search", "send", "go", "done", "next", "previous"] {
            let key = convert_to_enter_key_type(name);
            assert_eq!(convert_enter_key_type_to_string(key), name, "{name}");
        }
        assert_eq!(convert_to_enter_key_type("none"), ARKUI_ENTER_KEY_TYPE_NEW_LINE);
        assert_eq!(convert_enter_key_type_to_string(ARKUI_ENTER_KEY_TYPE_NEW_LINE), "");
        assert_eq!(convert_to_enter_key_type(""), ARKUI_ENTER_KEY_TYPE_DONE);
    }

    #[test]
    fn font_weights_follow_the_cpp_buckets() {
        assert_eq!(convert_font_weight(400, 1.0), 3);
        assert_eq!(convert_font_weight(500, 1.0), 4);
        assert_eq!(convert_font_weight(600, 1.0), 5);
        assert_eq!(convert_font_weight(600, 1.5), 8);
        assert_eq!(convert_font_weight(0, 0.0), 3, "defaults");
        assert_eq!(convert_font_weight(50, 1.0), 0);
        assert_eq!(convert_font_weight(2000, 1.0), 8);
    }

    #[test]
    fn drawing_enums_map_the_cpp_strings() {
        assert_eq!(convert_to_text_align("center"), TEXT_ALIGN_CENTER);
        assert_eq!(convert_to_text_align("right"), TEXT_ALIGN_RIGHT);
        assert_eq!(convert_to_text_align("justify"), TEXT_ALIGN_JUSTIFY);
        assert_eq!(convert_to_text_align("left"), TEXT_ALIGN_LEFT);

        assert_eq!(convert_to_text_decoration("underline"), TEXT_DECORATION_UNDERLINE);
        assert_eq!(convert_to_text_decoration("line-through"), TEXT_DECORATION_LINE_THROUGH);
        assert_eq!(convert_to_text_decoration("none"), TEXT_DECORATION_NONE);

        assert_eq!(convert_to_text_break_mode("middle"), ELLIPSIS_MODAL_MIDDLE);
        assert_eq!(convert_to_text_break_mode("head"), ELLIPSIS_MODAL_HEAD);
        assert_eq!(convert_to_text_break_mode("tail"), ELLIPSIS_MODAL_TAIL);

        assert_eq!(convert_to_font_style("italic"), FONT_STYLE_ITALIC);
        assert_eq!(convert_to_font_style("normal"), FONT_STYLE_NORMAL);
    }
}
