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

//! Port of `utils/KRViewUtil.{h,cpp}`: the node attribute helpers shared by
//! the views (frame, background, border, shadow, accessibility, scroll,
//! margin / padding, input, clip path) and the font / text conversions the
//! canvas and the input views need. `node.rs` keeps the copies the Rust
//! `KRView` uses; the Rust views call this module directly (no C entry
//! points remain).
//!
//! The live-node registry lives in `kr_core::node_registry`; the
//! `SetArkUIImage*` helpers moved into `image.rs`.

use std::ffi::CString;
use std::os::raw::c_void;

use kr_ffi::bindings::arkui::*;
use kr_ffi::bindings::drawing::*;
use kr_util::{convert_split, convert_to_float, convert_to_hex_color};

use crate::node::{self, nums, num_i, num_u, set_attribute, Node};

// ---- conversions (KRConvertUtil.cpp -> kr-util/src/arkui_enum.rs) ----

/// `ConvertToArkUITextAlign`.
pub fn convert_to_arkui_text_align(text_align: &str) -> i32 {
    kr_util::convert_to_arkui_text_align(text_align)
}

/// `ConvertToFontStyle`.
pub fn convert_to_font_style(font_style: &str) -> i32 {
    kr_util::convert_to_font_style(font_style)
}

/// `ConverToBorderStyle`.
pub fn conver_to_border_style(style: &str) -> u32 {
    kr_util::conver_to_border_style(style) as u32
}

/// `ConvertFontWeightCommon`: CSS weight (default 400) scaled, then bucketed
/// into the nine ArkUI / Drawing weight levels.
pub fn convert_font_weight_common(font_weight: i32, scale: f32) -> i32 {
    kr_util::convert_font_weight(font_weight, scale)
}

/// `ConvertFontWeight` (`OH_Drawing_FontWeight`).
pub fn convert_font_weight(font_weight: i32, scale: f32) -> i32 {
    convert_font_weight_common(font_weight, scale)
}

// ---- node geometry / appearance ----

/// `UpdateNodeSize`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn update_node_size(node: Node, width: f32, height: f32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_WIDTH, &nums(&[node::num(width)]));
    set_attribute(node, ArkUI_NodeAttributeType_NODE_HEIGHT, &nums(&[node::num(height)]));
}

/// `GetNodePositionInWindow` (px -> vp with `dpi`).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn node_position_in_window(node: Node, dpi: f64) -> Option<(f32, f32)> {
    if node.is_null() {
        return None;
    }
    let mut offset = ArkUI_IntOffset { x: 0, y: 0 };
    // SAFETY: `node` is live; `offset` is a valid out pointer.
    let ret = unsafe { layout_position_in_window(node, &mut offset) };
    if ret != ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR as i32 {
        return None;
    }
    Some((offset.x as f32 / dpi as f32, offset.y as f32 / dpi as f32))
}

/// `OH_ArkUI_NodeUtils_GetLayoutPositionInWindow`.
///
/// # Safety
/// `node` live; `out` a valid pointer.
unsafe fn layout_position_in_window(node: Node, out: *mut ArkUI_IntOffset) -> i32 {
    unsafe { OH_ArkUI_NodeUtils_GetLayoutPositionInWindow(node, out) }
}

/// `UpdateNodeBackgroundColor`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn update_node_background_color(node: Node, hex: u32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_BACKGROUND_COLOR, &nums(&[num_u(hex)]));
}

/// `UpdateNodeBorderRadius` (`KRBorderRadiuses` order: top-left, top-right,
/// bottom-left, bottom-right).
pub(crate) fn update_node_border_radius(node: Node, top_left: f32, top_right: f32, bottom_left: f32, bottom_right: f32) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BORDER_RADIUS,
        &nums(&[node::num(top_left), node::num(top_right), node::num(bottom_left), node::num(bottom_right)]),
    );
}

/// `NODE_CUSTOM_SHADOW` values for `"x y radius color [fill]"` (vp -> px).
#[derive(Debug, PartialEq)]
pub struct BoxShadow {
    pub radius: f32,
    pub x: f32,
    pub y: f32,
    pub color: u32,
    pub fill: bool,
}

/// `UpdateNodeBoxShadow` parsing.
pub fn parse_box_shadow(css: &str, dpi: f32) -> BoxShadow {
    let parts = convert_split(css, " ");
    let f = |i: usize| parts.get(i).map(|v| convert_to_float(v)).unwrap_or(0.0);
    BoxShadow {
        radius: f(2) * dpi,
        x: f(0) * dpi,
        y: f(1) * dpi,
        color: parts.get(3).map(|v| convert_to_hex_color(v)).unwrap_or(0),
        fill: !(parts.len() > 4 && parts[4] == "0"),
    }
}

/// `SetTextShadow` parsing (vp, no dpi scaling: the caller's canvas is
/// already scaled).
#[derive(Debug, PartialEq)]
pub struct TextShadow {
    pub color: u32,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

/// `SetTextShadow` parsing.
pub fn parse_text_shadow(css: &str) -> TextShadow {
    let parts = convert_split(css, " ");
    let f = |i: usize| parts.get(i).map(|v| convert_to_float(v)).unwrap_or(0.0);
    TextShadow {
        x: f(0),
        y: f(1),
        radius: f(2),
        color: parts.get(3).map(|v| convert_to_hex_color(v)).unwrap_or(0),
    }
}

/// `SetTextShadow`: applies a Kuikly `boxShadow` string to a drawing text
/// shadow.
///
/// # Safety
/// `shadow` must be a live `OH_Drawing_TextShadow`.
pub unsafe fn set_text_shadow(shadow: *mut OH_Drawing_TextShadow, css: &str) {
    let s = parse_text_shadow(css);
    // SAFETY: the point is created and destroyed here; `shadow` is live.
    unsafe {
        let offset = OH_Drawing_PointCreate(s.x, s.y);
        OH_Drawing_SetTextShadow(shadow, s.color, offset, s.radius as f64);
        OH_Drawing_PointDestroy(offset);
    }
}

// ---- scroll ----

/// `SetArkUIScrollDirection`.
pub(crate) fn set_scroll_direction(node: Node, direction_row: bool) {
    let direction = if direction_row {
        ArkUI_ScrollDirection_ARKUI_SCROLL_DIRECTION_HORIZONTAL as i32
    } else {
        ArkUI_ScrollDirection_ARKUI_SCROLL_DIRECTION_VERTICAL as i32
    };
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_SCROLL_DIRECTION,
        &nums(&[num_i(direction)]),
    );
}

/// `SetArkUIScrollPagingEnabled`.
pub(crate) fn set_scroll_paging_enabled(node: Node, enable: bool) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_ENABLE_PAGING,
        &nums(&[num_i(enable as i32)]),
    );
}

/// `SetArkUIBouncesEnabled`: spring edge effect (always enabled on the
/// non-scroll axis too, like the C++ helper).
pub(crate) fn set_bounces_enabled(node: Node, enable: bool) {
    let effect = if enable {
        ArkUI_EdgeEffect_ARKUI_EDGE_EFFECT_SPRING as i32
    } else {
        ArkUI_EdgeEffect_ARKUI_EDGE_EFFECT_NONE as i32
    };
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_EDGE_EFFECT,
        &nums(&[num_i(effect), num_i(1)]),
    );
}

/// `SetArkUIShowScrollerIndicator`.
pub(crate) fn set_show_scroller_indicator(node: Node, enable: bool) {
    let mode = if enable {
        ArkUI_ScrollBarDisplayMode_ARKUI_SCROLL_BAR_DISPLAY_MODE_AUTO as i32
    } else {
        ArkUI_ScrollBarDisplayMode_ARKUI_SCROLL_BAR_DISPLAY_MODE_OFF as i32
    };
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_BAR_DISPLAY_MODE,
        &nums(&[num_i(mode)]),
    );
}

/// `ParseOption` (`nestedScroll` modes).
pub fn parse_nested_scroll(option: &str) -> i32 {
    match option {
        "SELF_FIRST" => ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_SELF_FIRST as i32,
        "SELF_ONLY" => ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_SELF_ONLY as i32,
        "PARENT_FIRST" => ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_PARENT_FIRST as i32,
        "PARALLEL" => ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_PARALLEL as i32,
        _ => ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_SELF_ONLY as i32,
    }
}

/// `SetArkUINestedScroll`.
pub(crate) fn set_nested_scroll(node: Node, forward: i32, backward: i32) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_NESTED_SCROLL,
        &nums(&[num_i(forward), num_i(backward)]),
    );
}

/// `ResetArkUINestedScroll`.
pub(crate) fn reset_nested_scroll(node: Node) {
    node::reset_attribute(node, ArkUI_NodeAttributeType_NODE_SCROLL_NESTED_SCROLL);
}

/// `SetArkUIScrollEnabled`.
pub(crate) fn set_scroll_enabled(node: Node, enable: bool) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_ENABLE_SCROLL_INTERACTION,
        &nums(&[num_i(enable as i32)]),
    );
}

/// `GetArkUIScrollContentOffset` (native offset, px).
pub(crate) fn scroll_content_offset(node: Node) -> (f32, f32) {
    if node.is_null() {
        return (0.0, 0.0);
    }
    let item = get_attribute(node, ArkUI_NodeAttributeType_NODE_SCROLL_OFFSET);
    if item.is_null() {
        return (0.0, 0.0);
    }
    // SAFETY: `item` is live for the call.
    unsafe { ((*(*item).value.add(0)).f32_, (*(*item).value.add(1)).f32_) }
}

/// `SetArkUIContentOffset` arguments resolved the way the C++ helper does:
/// `duration` and the "default spring animation" flag depend on the curve
/// and damping.
#[derive(Debug, PartialEq)]
pub struct ContentOffset {
    pub x: f32,
    pub y: f32,
    pub duration: i32,
    pub curve: i32,
    pub default_spring: bool,
}

/// `SetArkUIContentOffset` argument resolution.
pub fn content_offset(x: f32, y: f32, animate: bool, duration: i32, curve: i32, damping: f32) -> ContentOffset {
    let duration = duration.max(0);
    let mut duration_for_arkui = duration;
    let mut default_spring = animate;
    if duration > 0 && animate {
        if curve == 0 && damping == 1.0 {
            // Align with Android: the platform default scroll animation when
            // no extra spring effect is needed.
            duration_for_arkui = 0;
            default_spring = true;
        } else {
            // A custom duration only takes effect without the default spring.
            default_spring = false;
        }
    }
    ContentOffset {
        x,
        y,
        duration: duration_for_arkui,
        curve: if curve == 0 { ArkUI_AnimationCurve_ARKUI_CURVE_EASE as i32 } else { ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR as i32 },
        default_spring,
    }
}

/// `SetArkUIContentOffset`.
pub(crate) fn set_content_offset(node: Node, x: f32, y: f32, animate: bool, duration: i32, curve: i32, damping: f32) {
    let c = content_offset(x, y, animate, duration, curve, damping);
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_SCROLL_OFFSET,
        &nums(&[
            node::num(c.x),
            node::num(c.y),
            num_i(c.duration),
            num_i(c.curve),
            num_i(c.default_spring as i32),
            num_i(1), // may cross the boundary
            num_i(1), // may stop at an overscrolled position (API 20+)
        ]),
    );
}

/// `NODE_SCROLL_BY` (velocity 0 stops the running scroll / fling).
pub(crate) fn scroll_by(node: Node, x: f32, y: f32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_SCROLL_BY, &nums(&[node::num(x), node::num(y)]));
}

/// `GetArkUIScrollerState` (`ArkUI_ScrollState` from the component event).
pub(crate) fn scroll_state(event: *mut ArkUI_NodeEvent, index: usize) -> i32 {
    if event.is_null() {
        return ArkUI_ScrollState_ARKUI_SCROLL_STATE_IDLE as i32;
    }
    // SAFETY: `event` is live for the callback.
    unsafe {
        let data = OH_ArkUI_NodeEvent_GetNodeComponentEvent(event);
        if data.is_null() {
            return ArkUI_ScrollState_ARKUI_SCROLL_STATE_IDLE as i32;
        }
        (*data).data[index].i32_
    }
}

/// `OH_ArkUI_GetModuleInterface(ARKUI_NATIVE_NODE).getAttribute`.
///
/// # Safety
/// `node` live; the returned item is borrowed for the call.
unsafe fn get_attribute_raw(node: Node, attribute: ArkUI_NodeAttributeType) -> *const ArkUI_AttributeItem {
    match node::node_api().getAttribute {
        Some(get) => unsafe { get(node, attribute) },
        None => std::ptr::null(),
    }
}

/// Borrowed attribute item (NULL when unavailable).
fn get_attribute(node: Node, attribute: ArkUI_NodeAttributeType) -> *const ArkUI_AttributeItem {
    // SAFETY: `node` is live for the call; the item is used immediately.
    unsafe { get_attribute_raw(node, attribute) }
}

/// `SetArkUIStackNodeContentAlignment`.
pub(crate) fn set_stack_alignment(node: Node, alignment: i32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_STACK_ALIGN_CONTENT, &nums(&[num_i(alignment)]));
}

/// `SetArkUIMargin` (vp: `NODE_MARGIN` is top, end, bottom, start).
pub(crate) fn set_margin(node: Node, start: f32, top: f32, end: f32, bottom: f32) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_MARGIN,
        &nums(&[node::num(top), node::num(end), node::num(bottom), node::num(start)]),
    );
}

/// `SetArkUIPadding`.
pub(crate) fn set_padding(node: Node, start: f32, top: f32, end: f32, bottom: f32) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_PADDING,
        &nums(&[node::num(top), node::num(end), node::num(bottom), node::num(start)]),
    );
}

// ---- input ----

fn set_i32(node: Node, attribute: ArkUI_NodeAttributeType, value: i32) {
    set_attribute(node, attribute, &nums(&[num_i(value)]));
}

fn set_u32(node: Node, attribute: ArkUI_NodeAttributeType, value: u32) {
    set_attribute(node, attribute, &nums(&[num_u(value)]));
}

fn set_string(node: Node, attribute: ArkUI_NodeAttributeType, text: &str) {
    let text = CString::new(text).unwrap_or_default();
    set_attribute(node, attribute, &node::string_item(&text));
}

/// `UpdateInputNodeFocusStatus`.
pub(crate) fn input_focus_status(node: Node, status: i32) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_FOCUS_STATUS, status);
}

/// `UpdateInputNodeFocusable`.
pub(crate) fn input_focusable(node: Node, enable: i32) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_FOCUSABLE, enable);
}

/// `UpdateInputNodeKeyboardType`.
pub(crate) fn input_keyboard_type(node: Node, input_type: i32) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TYPE, input_type);
}

/// `UpdateInputNodeEnterKeyType`.
pub(crate) fn input_enter_key_type(node: Node, enter_key_type: i32) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_ENTER_KEY_TYPE, enter_key_type);
}

/// `GetInputNodeEnterKeyType`.
pub(crate) fn get_input_enter_key_type(node: Node) -> i32 {
    let item = get_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_ENTER_KEY_TYPE);
    if item.is_null() {
        return ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEW_LINE as i32;
    }
    // SAFETY: as above.
    unsafe { (*(*item).value.add(0)).i32_ }
}

/// `UpdateInputNodeMaxLength`.
pub(crate) fn input_max_length(node: Node, max_length: i32) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_MAX_LENGTH, max_length);
}

/// `ResetInputNodeMaxLength`.
pub(crate) fn reset_input_max_length(node: Node) {
    node::reset_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_MAX_LENGTH);
}

/// `UpdateInputNodeContentText`.
pub(crate) fn input_content_text(node: Node, text: &str) {
    set_string(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TEXT, text);
}

/// `GetInputNodeContentText`.
pub(crate) fn get_input_content_text(node: Node) -> String {
    let item = get_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TEXT);
    if item.is_null() {
        return String::new();
    }
    // SAFETY: `item` is live; the string pointer is read only.
    if unsafe { (*item).string.is_null() } {
        return String::new();
    }
    // SAFETY: the string is NUL terminated and live.
    unsafe { std::ffi::CStr::from_ptr((*item).string).to_string_lossy().into_owned() }
}

/// `UpdateInputNodePlaceholder`.
pub(crate) fn input_placeholder(node: Node, placeholder: &str) {
    set_string(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_PLACEHOLDER, placeholder);
}

/// `UpdateInputNodePlaceholderColor`.
pub(crate) fn input_placeholder_color(node: Node, color: u32) {
    set_u32(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_PLACEHOLDER_COLOR, color);
}

/// `UpdateInputNodeCaretrColor`.
pub(crate) fn input_caret_color(node: Node, color: u32) {
    set_u32(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_CARET_COLOR, color);
}

const COLOR_ALPHA_SHIFT: u32 = 24;
const COLOR_ALPHA_MASK: u32 = 0xFF;
const COLOR_RGB_MASK: u32 = 0x00FFFFFF;
/// Selection highlight alpha cap (0x66 ~ 40%) so the highlight never hides
/// the text (same on every platform).
const SELECTION_COLOR_MAX_ALPHA: u32 = 0x66;

/// `ClampSelectionColorAlpha`: selection highlights never exceed ~40% alpha.
pub fn clamp_selection_color_alpha(color: u32) -> u32 {
    let alpha = (color >> COLOR_ALPHA_SHIFT) & COLOR_ALPHA_MASK;
    if alpha > SELECTION_COLOR_MAX_ALPHA {
        (SELECTION_COLOR_MAX_ALPHA << COLOR_ALPHA_SHIFT) | (color & COLOR_RGB_MASK)
    } else {
        color
    }
}

/// `UpdateInputNodeSelectionColor`.
pub(crate) fn input_selection_color(node: Node, color: u32) {
    set_u32(
        node,
        ArkUI_NodeAttributeType_NODE_TEXT_INPUT_SELECTED_BACKGROUND_COLOR,
        clamp_selection_color_alpha(color),
    );
}

/// `UpdateTextAreaNodeSelectionColor`.
pub(crate) fn text_area_selection_color(node: Node, color: u32) {
    set_u32(
        node,
        ArkUI_NodeAttributeType_NODE_TEXT_AREA_SELECTED_BACKGROUND_COLOR,
        clamp_selection_color_alpha(color),
    );
}

/// `UpdateInputNodeTextAlign`.
pub(crate) fn input_text_align(node: Node, text_align: &str) {
    set_i32(node, ArkUI_NodeAttributeType_NODE_TEXT_ALIGN, convert_to_arkui_text_align(text_align));
}

/// `UpdateInputNodePlaceholderFont` (size, style, weight; px sizing when the
/// font size must not follow the system scale).
pub(crate) fn input_placeholder_font(node: Node,
    font_size: f32,
    font_weight: i32,
    size_scale_follow_system: bool,
    font_size_px: f32,
) {
    let item = nums(&[
        node::num(font_size),
        num_i(OH_Drawing_FontStyle_FONT_STYLE_NORMAL as i32),
        num_i(font_weight),
    ]);
    set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_PLACEHOLDER_FONT, &item);
    set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_SIZE, &item);
    let follow = size_scale_follow_system;
    if !follow {
        if let Some(set_unit) = node::node_api().setLengthMetricUnit {
            // SAFETY: `node` is live.
            unsafe {
                set_unit(node, ArkUI_LengthMetricUnit_ARKUI_LENGTH_METRIC_UNIT_PX);
            }
        }
    }
    let size = if follow { font_size } else { font_size_px };
    set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_SIZE, &nums(&[node::num(size)]));
    if !follow {
        if let Some(set_unit) = node::node_api().setLengthMetricUnit {
            // SAFETY: `node` is live.
            unsafe {
                set_unit(node, ArkUI_LengthMetricUnit_ARKUI_LENGTH_METRIC_UNIT_DEFAULT);
            }
        }
    }
    set_attribute(node, ArkUI_NodeAttributeType_NODE_FONT_WEIGHT, &nums(&[num_i(font_weight)]));
}

/// `UpdateInputNodeColor`.
pub(crate) fn input_color(node: Node, color: u32) {
    set_u32(node, ArkUI_NodeAttributeType_NODE_FONT_COLOR, color);
}

/// `GetInputNodeSelectionStartPosition`.
pub(crate) fn get_input_selection_start(node: Node) -> i32 {
    get_input_selection_range(node).0
}

/// `GetInputNodeSelectionRange` -> `(start, end)`.
pub(crate) fn get_input_selection_range(node: Node) -> (i32, i32) {
    let item = get_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TEXT_SELECTION);
    if item.is_null() {
        return (0, 0);
    }
    // SAFETY: `item` is live for the call.
    if unsafe { (*item).size < 2 } {
        return (0, 0);
    }
    // SAFETY: as above.
    unsafe { ((*(*item).value.add(0)).i32_, (*(*item).value.add(1)).i32_) }
}

/// `UpdateInputNodeSelectionStartPosition` (collapses the selection).
pub(crate) fn input_selection_start(node: Node, index: i32) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_TEXT_INPUT_TEXT_SELECTION,
        &nums(&[num_i(index), num_i(index)]),
    );
}

/// `UpdateTextAreaNodeLineHeight`.
pub(crate) fn text_area_line_height(node: Node, line_height: f32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_LINE_HEIGHT, &nums(&[node::num(line_height)]));
}

// ---- Font collection helpers the canvas needs (implemented in richtext) ----

/// `Config()->GetFontWeightScale()` of the page behind `root`.
pub(crate) fn cpp_font_weight_scale(root: &kr_core::host::RootPtr) -> f32 {
    root.root().config().font_weight_scale
}

/// `Config()->GetFontSizeScale()`.
pub(crate) fn cpp_font_size_scale(root: &kr_core::host::RootPtr) -> f32 {
    root.root().config().font_size_scale
}

/// `KRFontCollectionWrapper::RegisterCustomFont`.
///
/// # Safety
/// `res_mgr` a live `NativeResourceManager`; `family` a valid C string.
pub(crate) unsafe fn cpp_register_custom_font(res_mgr: *mut c_void, family: *const std::ffi::c_char) {
    // The font collection lives in `richtext` since the rich text port.
    let family = unsafe { std::ffi::CStr::from_ptr(family) }.to_string_lossy().into_owned();
    crate::richtext::kr_rich_text_shadow::load_custom_font(&family, res_mgr);
}

/// `CreateTypographyHandler` on the shared font collection.
///
/// # Safety
/// `style` a live `OH_Drawing_TypographyStyle`.
pub(crate) unsafe fn cpp_create_typography_handler(
    style: *mut kr_ffi::bindings::drawing::OH_Drawing_TypographyStyle,
) -> *mut kr_ffi::bindings::drawing::OH_Drawing_TypographyCreate {
    crate::richtext::kr_rich_text_shadow::create_typography_handler(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `kr-util` spells the SDK enum values out by hand; this guards them
    /// against the bindgen output of the current sysroot.
    #[test]
    fn kr_util_enum_values_match_the_bindgen_constants() {
        let pairs: &[(i32, i32)] = &[
            (kr_util::ARKUI_TEXT_ALIGNMENT_START, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START as i32),
            (kr_util::ARKUI_TEXT_ALIGNMENT_CENTER, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER as i32),
            (kr_util::ARKUI_TEXT_ALIGNMENT_END, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END as i32),
            (kr_util::ARKUI_TEXT_ALIGNMENT_JUSTIFY, ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_JUSTIFY as i32),
            (kr_util::ARKUI_BORDER_STYLE_SOLID, ArkUI_BorderStyle_ARKUI_BORDER_STYLE_SOLID as i32),
            (kr_util::ARKUI_BORDER_STYLE_DASHED, ArkUI_BorderStyle_ARKUI_BORDER_STYLE_DASHED as i32),
            (kr_util::ARKUI_BORDER_STYLE_DOTTED, ArkUI_BorderStyle_ARKUI_BORDER_STYLE_DOTTED as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_NORMAL, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NORMAL as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_NUMBER, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_PHONE_NUMBER, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_PHONE_NUMBER as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_EMAIL, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_EMAIL as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_PASSWORD, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_PASSWORD as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER_PASSWORD as i32),
            (kr_util::ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL, ArkUI_TextInputType_ARKUI_TEXTINPUT_TYPE_NUMBER_DECIMAL as i32),
            (kr_util::ARKUI_TEXTAREA_TYPE_NORMAL, ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_NORMAL as i32),
            (kr_util::ARKUI_TEXTAREA_TYPE_NUMBER, ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_NUMBER as i32),
            (kr_util::ARKUI_TEXTAREA_TYPE_PHONE_NUMBER, ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_PHONE_NUMBER as i32),
            (kr_util::ARKUI_TEXTAREA_TYPE_EMAIL, ArkUI_TextAreaType_ARKUI_TEXTAREA_TYPE_EMAIL as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_GO, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_GO as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_SEARCH, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_SEARCH as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_SEND, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_SEND as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_NEXT, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEXT as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_DONE, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_DONE as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_PREVIOUS, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_PREVIOUS as i32),
            (kr_util::ARKUI_ENTER_KEY_TYPE_NEW_LINE, ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_NEW_LINE as i32),
            (kr_util::FONT_WEIGHT_100, ArkUI_FontWeight_ARKUI_FONT_WEIGHT_W100 as i32),
            (kr_util::FONT_WEIGHT_400, ArkUI_FontWeight_ARKUI_FONT_WEIGHT_W400 as i32),
            (kr_util::FONT_WEIGHT_900, ArkUI_FontWeight_ARKUI_FONT_WEIGHT_W900 as i32),
            (kr_util::FONT_WEIGHT_100, OH_Drawing_FontWeight_FONT_WEIGHT_100 as i32),
            (kr_util::FONT_WEIGHT_900, OH_Drawing_FontWeight_FONT_WEIGHT_900 as i32),
            (kr_util::TEXT_ALIGN_LEFT, OH_Drawing_TextAlign_TEXT_ALIGN_LEFT as i32),
            (kr_util::TEXT_ALIGN_RIGHT, OH_Drawing_TextAlign_TEXT_ALIGN_RIGHT as i32),
            (kr_util::TEXT_ALIGN_CENTER, OH_Drawing_TextAlign_TEXT_ALIGN_CENTER as i32),
            (kr_util::TEXT_ALIGN_JUSTIFY, OH_Drawing_TextAlign_TEXT_ALIGN_JUSTIFY as i32),
            (kr_util::TEXT_DECORATION_NONE, OH_Drawing_TextDecoration_TEXT_DECORATION_NONE as i32),
            (kr_util::TEXT_DECORATION_UNDERLINE, OH_Drawing_TextDecoration_TEXT_DECORATION_UNDERLINE as i32),
            (kr_util::TEXT_DECORATION_LINE_THROUGH, OH_Drawing_TextDecoration_TEXT_DECORATION_LINE_THROUGH as i32),
            (kr_util::ELLIPSIS_MODAL_HEAD, OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_HEAD as i32),
            (kr_util::ELLIPSIS_MODAL_MIDDLE, OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_MIDDLE as i32),
            (kr_util::ELLIPSIS_MODAL_TAIL, OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_TAIL as i32),
            (kr_util::FONT_STYLE_NORMAL, OH_Drawing_FontStyle_FONT_STYLE_NORMAL as i32),
            (kr_util::FONT_STYLE_ITALIC, OH_Drawing_FontStyle_FONT_STYLE_ITALIC as i32),
        ];
        for (hand_written, bindgen) in pairs {
            assert_eq!(hand_written, bindgen);
        }
    }

    #[test]
    fn font_weights_follow_the_cpp_buckets() {
        assert_eq!(convert_font_weight_common(400, 1.0), 3);
        assert_eq!(convert_font_weight_common(500, 1.0), 4);
        assert_eq!(convert_font_weight_common(600, 1.0), 5);
        assert_eq!(convert_font_weight_common(600, 1.5), 8);
        assert_eq!(convert_font_weight_common(0, 0.0), 3, "defaults");
        assert_eq!(convert_font_weight_common(50, 1.0), 0);
        assert_eq!(convert_font_weight_common(2000, 1.0), 8);
    }

    #[test]
    fn conversions_map_the_css_keywords() {
        assert_eq!(convert_to_arkui_text_align("center"), ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_CENTER as i32);
        assert_eq!(convert_to_arkui_text_align("right"), ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_END as i32);
        assert_eq!(convert_to_arkui_text_align("justify"), ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_JUSTIFY as i32);
        assert_eq!(convert_to_arkui_text_align("left"), ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START as i32);
        assert_eq!(convert_to_font_style("italic"), OH_Drawing_FontStyle_FONT_STYLE_ITALIC as i32);
        assert_eq!(convert_to_font_style("normal"), OH_Drawing_FontStyle_FONT_STYLE_NORMAL as i32);
        assert_eq!(conver_to_border_style("dotted"), ArkUI_BorderStyle_ARKUI_BORDER_STYLE_DOTTED);
        assert_eq!(conver_to_border_style("solid"), ArkUI_BorderStyle_ARKUI_BORDER_STYLE_SOLID);
        assert_eq!(parse_nested_scroll("PARENT_FIRST"), ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_PARENT_FIRST as i32);
        assert_eq!(parse_nested_scroll("bogus"), ArkUI_ScrollNestedMode_ARKUI_SCROLL_NESTED_MODE_SELF_ONLY as i32);
    }

    #[test]
    fn shadows_scale_offsets_and_keep_the_colour() {
        // Colours are decimal ARGB words (CSS hex is 0, like C++).
        let s = parse_box_shadow("1 2 3 4278190335 0", 3.0);
        assert_eq!(s, BoxShadow { radius: 9.0, x: 3.0, y: 6.0, color: 0xFF0000FF, fill: false });
        assert!(parse_box_shadow("0 0 0 red", 3.0).fill);
        let t = parse_text_shadow("1 2 3 rgba(0,0,0,0.5)");
        assert_eq!((t.x, t.y, t.radius), (1.0, 2.0, 3.0));
    }

    #[test]
    fn content_offset_resolves_duration_and_spring_like_cpp() {
        let plain = content_offset(1.0, 2.0, true, 300, 0, 1.0);
        assert_eq!((plain.duration, plain.default_spring), (0, true));
        let spring = content_offset(1.0, 2.0, true, 300, 0, 0.7);
        assert_eq!((spring.duration, spring.default_spring, spring.curve), (300, false, ArkUI_AnimationCurve_ARKUI_CURVE_EASE as i32));
        let linear = content_offset(1.0, 2.0, true, 300, 1, 0.0);
        assert_eq!(linear.curve, ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR as i32);
        let instant = content_offset(1.0, 2.0, false, -5, 0, 0.0);
        assert_eq!((instant.duration, instant.default_spring), (0, false));
    }

    #[test]
    fn selection_colour_alpha_is_capped() {
        assert_eq!(clamp_selection_color_alpha(0xFF0000FF), 0x660000FF);
        assert_eq!(clamp_selection_color_alpha(0x660000FF), 0x660000FF);
        assert_eq!(clamp_selection_color_alpha(0x120000FF), 0x120000FF);
    }

}
