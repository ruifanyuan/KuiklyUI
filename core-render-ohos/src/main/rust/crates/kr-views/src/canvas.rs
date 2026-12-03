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

//! Port of `expand/components/canvas/KRCanvasView.{h,cpp}`: the `KRCanvasView`
//! (`ARKUI_NODE_CUSTOM`) that replays the queued drawing commands on every
//! `ON_DRAW` with `OH_Drawing_*`. Like the C++ class it extends `KRView`, so
//! every `KRView` prop / method (touch, selection, super touch) keeps
//! working through an inner `KRView`.

use std::any::Any;
use std::ffi::CString;
use std::os::raw::c_char;
use std::ptr;
use std::sync::{Arc, Mutex, Weak};

use kr_core::callback::RenderCallback;
use kr_core::value::{to_string, Arg};
use kr_core::view::{Rect, View};
use kr_ffi::bindings::arkui::*;
use kr_ffi::bindings::drawing::*;
use kr_ffi::bindings::drawing::OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC;
use kr_ffi::bindings::image::{
    OH_PixelmapNative_GetImageInfo, OH_PixelmapImageInfo_Create, OH_PixelmapImageInfo_GetHeight,
    OH_PixelmapImageInfo_GetWidth, OH_PixelmapImageInfo_Release, OH_Pixelmap_ImageInfo,
};
use kr_json::Json;
use kr_util::{convert_split, convert_to_hex_color, Color};

use crate::kr_view::{delegate_kr_view_view, KRView};
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;
use crate::view_util::{convert_font_weight, convert_to_font_style};

const LINE_CAP: &str = "lineCap";
const LINE_WIDTH: &str = "lineWidth";
const LINE_DASH: &str = "lineDash";
const STROKE_STYLE: &str = "strokeStyle";
const FILL_STYLE: &str = "fillStyle";
const BEGIN_PATH: &str = "beginPath";
const MOVE_TO: &str = "moveTo";
const LINE_TO: &str = "lineTo";
const ARC: &str = "arc";
const CLOSE_PATH: &str = "closePath";
const STROKE: &str = "stroke";
const FILL: &str = "fill";
const CREATE_LINEAR_GRADIENT: &str = "createLinearGradient";
const QUADRATIC_CURVE_TO: &str = "quadraticCurveTo";
const TEXT_ALIGN: &str = "textAlign";
const FONT: &str = "font";
const FILL_TEXT: &str = "fillText";
const STROKE_TEXT: &str = "strokeText";
const BEZIER_CURVE_TO: &str = "bezierCurveTo";
const RESET: &str = "reset";
const LINEAR_GRADIENT: &str = "linear-gradient";
const SAVE: &str = "save";
const SAVE_LAYER: &str = "saveLayer";
const RESTORE: &str = "restore";
const CLIP: &str = "clip";
const TRANSLATE: &str = "translate";
const SCALE: &str = "scale";
const ROTATE: &str = "rotate";
const SKEW: &str = "skew";
const TRANSFORM: &str = "transform";
const DRAW_IMAGE: &str = "drawImage";
const BATCH_DRAW: &str = "batchDraw";

const CACHABLE_METHODS: &[&str] = &[
    LINE_CAP, LINE_WIDTH, LINE_DASH, STROKE_STYLE, FILL_STYLE, BEGIN_PATH, MOVE_TO, LINE_TO, ARC, CLOSE_PATH, STROKE,
    FILL, CREATE_LINEAR_GRADIENT, QUADRATIC_CURVE_TO, TEXT_ALIGN, FONT, FILL_TEXT, STROKE_TEXT, BEZIER_CURVE_TO,
    SAVE, SAVE_LAYER, RESTORE, CLIP, TRANSLATE, SCALE, ROTATE, SKEW, TRANSFORM, DRAW_IMAGE,
];

/// `ShouldCacheOp`.
pub fn is_cachable_method(method: &str) -> bool {
    CACHABLE_METHODS.contains(&method)
}

/// `MarkDirtyIfNeeded`: only the commands that change pixels repaint.
pub fn marks_dirty(method: &str) -> bool {
    matches!(method, STROKE | FILL | RESET)
}

/// `TextFeature`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextFeature {
    pub font_size: f64,
    pub font_family: String,
    pub text_align: u32,
    pub font_style: u32,
    pub font_weight: u32,
}

impl Default for TextFeature {
    fn default() -> Self {
        TextFeature {
            font_size: 15.0,
            font_family: String::new(),
            text_align: OH_Drawing_TextAlign_TEXT_ALIGN_LEFT,
            font_style: OH_Drawing_FontStyle_FONT_STYLE_NORMAL,
            font_weight: OH_Drawing_FontWeight_FONT_WEIGHT_400,
        }
    }
}

/// `SetTextAlign`.
pub fn parse_text_align(params: &str) -> Option<u32> {
    match params {
        "left" => Some(OH_Drawing_TextAlign_TEXT_ALIGN_LEFT),
        "center" => Some(OH_Drawing_TextAlign_TEXT_ALIGN_CENTER),
        "right" => Some(OH_Drawing_TextAlign_TEXT_ALIGN_RIGHT),
        _ => None,
    }
}

/// `SetLineCap`.
pub fn parse_line_cap(style: &str) -> u32 {
    match style {
        "round" => OH_Drawing_PenLineCapStyle_LINE_ROUND_CAP,
        "square" => OH_Drawing_PenLineCapStyle_LINE_SQUARE_CAP,
        _ => OH_Drawing_PenLineCapStyle_LINE_FLAT_CAP,
    }
}

/// `processColorStops`: `"#f00 0, #00f 1"` -> colours and locations.
pub fn parse_color_stops(color_stops: &str) -> (Vec<u32>, Vec<f32>) {
    let mut colors = Vec::new();
    let mut locations = Vec::new();
    for stop in convert_split(color_stops, ",") {
        if stop.is_empty() {
            continue;
        }
        let pair = convert_split(&stop, " ");
        if pair.len() < 2 {
            continue;
        }
        colors.push(convert_to_hex_color(&pair[0]));
        if let Ok(location) = pair[1].parse::<f32>() {
            locations.push(location);
        }
    }
    (colors, locations)
}

/// `Arc`: normalises the sweep into (-720, 0] (counter-clockwise) or
/// [0, 720) (clockwise) and splits a full circle into two arcs.
pub fn arc_sweep(start_angle_deg: f32, end_angle_deg: f32, ccw: bool) -> (f32, Option<f32>) {
    let mut sweep = end_angle_deg - start_angle_deg;
    if ccw {
        if sweep > 0.0 || sweep <= -720.0 {
            sweep = sweep % 360.0 - 360.0;
        }
    } else if !(0.0..720.0).contains(&sweep) {
        sweep = sweep % 360.0 + 360.0;
    }
    if sweep.abs() < 360.0 {
        (sweep, None)
    } else {
        (sweep * 0.5, Some(sweep * 0.5))
    }
}

/// `BatchDraw` items: `[{m: "method", p: "params"}]`.
pub fn parse_batch_ops(params: &str) -> Vec<(String, String)> {
    let mut ops = Vec::new();
    let Ok(array) = Json::parse(params) else { return ops };
    for i in 0..array.as_ref().size() {
        let Some(item) = array.as_ref().at(i) else { continue };
        let Some(method) = item.get("m") else { continue };
        let method = method.to_string_lossy();
        let p = item.get("p").map(|v| v.to_string_lossy()).unwrap_or_default();
        if is_cachable_method(&method) {
            ops.push((method, p));
        }
    }
    ops
}

struct CanvasState {
    canvas: *mut OH_Drawing_Canvas,
    path: *mut OH_Drawing_Path,
    brush: *mut OH_Drawing_Brush,
    pen: *mut OH_Drawing_Pen,
    ops: Vec<(String, String)>,
    text: TextFeature,
}

impl Drop for CanvasState {
    fn drop(&mut self) {
        // SAFETY: the drawing objects were created by this view.
        unsafe {
            if !self.path.is_null() {
                OH_Drawing_PathDestroy(self.path);
            }
            if !self.pen.is_null() {
                OH_Drawing_PenDestroy(self.pen);
            }
            if !self.brush.is_null() {
                OH_Drawing_BrushDestroy(self.brush);
            }
        }
    }
}

/// `KRCanvasView`.
pub struct KRCanvasView {
    view: KRView,
    canvas: Mutex<CanvasState>,
}

unsafe impl Send for KRCanvasView {}
unsafe impl Sync for KRCanvasView {}

fn obj_num(obj: &Json, key: &str, default: f64) -> f64 {
    obj.as_ref().get(key).map(|v| v.to_double(default)).unwrap_or(default)
}

fn obj_str(obj: &Json, key: &str) -> String {
    obj.as_ref().get(key).map(|v| v.to_string_lossy()).unwrap_or_default()
}

fn obj_numbers(obj: &Json, key: &str) -> Vec<f64> {
    let Some(array) = obj.as_ref().get(key) else { return Vec::new() };
    (0..array.size()).filter_map(|i| array.at(i)).map(|v| v.to_double(0.0)).collect()
}

impl KRCanvasView {
    pub fn new() -> KRCanvasView {
        KRCanvasView {
            view: KRView::new(),
            canvas: Mutex::new(CanvasState {
                canvas: ptr::null_mut(),
                path: ptr::null_mut(),
                brush: ptr::null_mut(),
                pen: ptr::null_mut(),
                ops: Vec::new(),
                text: TextFeature::default(),
            }),
        }
    }

    /// Builds a `KRCanvasView` wired to its `Arc`.
    pub fn create() -> Arc<KRCanvasView> {
        let view = Arc::new(KRCanvasView::new());
        view.view.base().bind(Arc::downgrade(&view) as Weak<dyn View>, Arc::downgrade(&view) as Weak<dyn ViewHooks>);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.view.base()
    }

    /// `dynamic_pointer_cast<KRCanvasView>`.
    pub fn of(view: &dyn View) -> Option<&KRCanvasView> {
        (view as &dyn Any).downcast_ref::<KRCanvasView>()
    }

    fn parse(params: &str) -> Option<Json> {
        Json::parse(params).ok()
    }

    // ---- command executors (all take the JSON `params` string) ----

    fn set_line_cap(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let style = parse_line_cap(&obj_str(&obj, "style"));
        Self::create_pen_if_needed(state);
        // SAFETY: the pen was created above.
        unsafe { OH_Drawing_PenSetCap(state.pen, style) };
    }

    fn set_line_width(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let width = obj_num(&obj, "width", 0.0) as f32;
        Self::create_pen_if_needed(state);
        // SAFETY: the pen was created above.
        unsafe { OH_Drawing_PenSetWidth(state.pen, width) };
    }

    fn set_line_dash(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let intervals: Vec<f32> = obj_numbers(&obj, "intervals").iter().map(|v| *v as f32).collect();
        Self::create_pen_if_needed(state);
        // SAFETY: the pen / path effect are live; the effect is destroyed
        // after the pen copied it (as the C++ helper does).
        unsafe {
            if intervals.is_empty() {
                OH_Drawing_PenSetPathEffect(state.pen, ptr::null_mut());
                return;
            }
            let mut intervals = intervals;
            let effect = OH_Drawing_CreateDashPathEffect(intervals.as_mut_ptr(), intervals.len() as i32, 0.0);
            OH_Drawing_PenSetPathEffect(state.pen, effect);
            OH_Drawing_PathEffectDestroy(effect);
        }
    }

    /// `parseGradientStyle`: a linear gradient shader from
    /// `"linear-gradient{...}"`.
    fn gradient_shader(style: &str) -> *mut OH_Drawing_ShaderEffect {
        let Some(obj) = Self::parse(&style[LINEAR_GRADIENT.len()..]) else { return ptr::null_mut() };
        let (x0, y0, x1, y1) = (
            obj_num(&obj, "x0", 0.0) as f32,
            obj_num(&obj, "y0", 0.0) as f32,
            obj_num(&obj, "x1", 0.0) as f32,
            obj_num(&obj, "y1", 0.0) as f32,
        );
        let (mut colors, mut locations) = parse_color_stops(&obj_str(&obj, "colorStops"));
        // SAFETY: the points are created and destroyed here; the arrays are
        // live for the call (the shader copies them).
        unsafe {
            let start = OH_Drawing_PointCreate(x0, y0);
            let end = OH_Drawing_PointCreate(x1, y1);
            let shader = OH_Drawing_ShaderEffectCreateLinearGradient(
                start,
                end,
                colors.as_mut_ptr(),
                locations.as_mut_ptr(),
                colors.len() as u32,
                OH_Drawing_TileMode_CLAMP,
            );
            OH_Drawing_PointDestroy(start);
            OH_Drawing_PointDestroy(end);
            shader
        }
    }

    fn set_stroke_style(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let style = obj_str(&obj, "style");
        Self::create_pen_if_needed(state);
        // SAFETY: the pen is live; the shader is owned by the pen afterwards.
        unsafe {
            if style.starts_with(LINEAR_GRADIENT) {
                OH_Drawing_PenSetShaderEffect(state.pen, Self::gradient_shader(&style));
            } else {
                OH_Drawing_PenSetShaderEffect(state.pen, ptr::null_mut());
                OH_Drawing_PenSetColor(state.pen, convert_to_hex_color(&style));
            }
        }
    }

    fn set_fill_style(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let style = obj_str(&obj, "style");
        Self::create_brush_if_needed(state);
        // SAFETY: the brush is live; the shader is owned by the brush.
        unsafe {
            if style.starts_with(LINEAR_GRADIENT) {
                OH_Drawing_BrushSetShaderEffect(state.brush, Self::gradient_shader(&style));
            } else {
                OH_Drawing_BrushSetShaderEffect(state.brush, ptr::null_mut());
                OH_Drawing_BrushSetColor(state.brush, Color::from_string(&style).to_argb());
            }
        }
    }

    fn begin_path(state: &mut CanvasState) {
        // SAFETY: the previous path was created here.
        unsafe {
            if !state.path.is_null() {
                OH_Drawing_PathDestroy(state.path);
            }
            state.path = OH_Drawing_PathCreate();
        }
    }

    fn move_to(state: &mut CanvasState, params: &str) {
        let (Some(obj), false) = (Self::parse(params), state.path.is_null()) else { return };
        // SAFETY: the path is live.
        unsafe { OH_Drawing_PathMoveTo(state.path, obj_num(&obj, "x", 0.0) as f32, obj_num(&obj, "y", 0.0) as f32) };
    }

    fn line_to(state: &mut CanvasState, params: &str) {
        let (Some(obj), false) = (Self::parse(params), state.path.is_null()) else { return };
        // SAFETY: the path is live.
        unsafe { OH_Drawing_PathLineTo(state.path, obj_num(&obj, "x", 0.0) as f32, obj_num(&obj, "y", 0.0) as f32) };
    }

    fn arc(state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        if state.path.is_null() {
            return;
        }
        let (x, y, r) = (
            obj_num(&obj, "x", 0.0) as f32,
            obj_num(&obj, "y", 0.0) as f32,
            obj_num(&obj, "r", 0.0) as f32,
        );
        let start_angle = obj_num(&obj, "sAngle", 0.0) as f32 * 180.0 / std::f32::consts::PI;
        let end_angle = obj_num(&obj, "eAngle", 0.0) as f32 * 180.0 / std::f32::consts::PI;
        let ccw = obj_num(&obj, "counterclockwise", 0.0) != 0.0;
        let (sweep, second) = arc_sweep(start_angle, end_angle, ccw);
        // SAFETY: the path is live.
        unsafe {
            OH_Drawing_PathArcTo(state.path, x - r, y - r, x + r, y + r, start_angle, sweep);
            if let Some(half) = second {
                OH_Drawing_PathArcTo(state.path, x - r, y - r, x + r, y + r, start_angle + half, half);
            }
        }
    }

    fn close_path(state: &mut CanvasState) {
        // SAFETY: the path is live.
        unsafe { OH_Drawing_PathClose(state.path) };
    }

    fn stroke(state: &mut CanvasState) {
        if state.canvas.is_null() || state.path.is_null() {
            return;
        }
        // SAFETY: canvas, pen and path are live.
        unsafe {
            if !state.pen.is_null() {
                OH_Drawing_CanvasAttachPen(state.canvas, state.pen);
            }
            OH_Drawing_CanvasDrawPath(state.canvas, state.path);
            if !state.pen.is_null() {
                OH_Drawing_CanvasDetachPen(state.canvas);
            }
        }
    }

    fn fill(state: &mut CanvasState) {
        if state.canvas.is_null() || state.path.is_null() {
            return;
        }
        // SAFETY: canvas, brush and path are live.
        unsafe {
            if !state.brush.is_null() {
                OH_Drawing_CanvasAttachBrush(state.canvas, state.brush);
            }
            OH_Drawing_CanvasDrawPath(state.canvas, state.path);
            if !state.brush.is_null() {
                OH_Drawing_CanvasDetachBrush(state.canvas);
            }
        }
    }

    fn set_text_align(state: &mut CanvasState, params: &str) {
        if let Some(align) = parse_text_align(params) {
            state.text.text_align = align;
        }
    }

    /// `SetFont` (custom font weight follows the root's weight scale).
    fn set_font(&self, state: &mut CanvasState, params: &str) {
        let Some(obj) = Self::parse(params) else { return };
        let scale = self.font_weight_scale();
        state.text.font_size = obj_num(&obj, "size", 15.0);
        state.text.font_style = convert_to_font_style(&obj_str(&obj, "style")) as u32;
        state.text.font_weight = convert_font_weight(obj_str(&obj, "weight").parse::<i32>().unwrap_or(0), scale) as u32;
        state.text.font_family = obj_str(&obj, "family");
    }

    /// `Config()->GetFontWeightScale()` through the C++ root.
    fn font_weight_scale(&self) -> f32 {
        let Some(root) = self.base().root() else { return 1.0 };
        crate::view_util::cpp_font_weight_scale(&root.ptr())
    }

    /// `Config()->GetFontSizeScale()` through the C++ root.
    fn font_size_scale(&self) -> f32 {
        let Some(root) = self.base().root() else { return 1.0 };
        crate::view_util::cpp_font_size_scale(&root.ptr())
    }

    fn draw_text(&self, state: &mut CanvasState, params: &str, stroke: bool) {
        let Some(root) = self.base().root() else { return };
        let Some(obj) = Self::parse(params) else { return };
        let text_feature = state.text.clone();
        let (canvas, brush, pen) = (state.canvas, state.brush, state.pen);
        let text = CString::new(obj_str(&obj, "text")).unwrap_or_default();
        let mut x = obj_num(&obj, "x", 0.0);
        let mut y = obj_num(&obj, "y", 0.0);
        let family = CString::new(text_feature.font_family.clone()).unwrap_or_default();
        let res_mgr = root.native_resource_manager();
        // The font size is not scaled by dpi here: the canvas is scaled
        // as a whole.
        let font_size = text_feature.font_size * self.font_size_scale() as f64;
        // SAFETY: every object below is created here and destroyed before
        // returning; `canvas` is live for the draw callback.
        unsafe {
            let style = OH_Drawing_CreateTextStyle();
            OH_Drawing_SetTextStyleFontSize(style, font_size);
            OH_Drawing_SetTextStyleFontWeight(style, text_feature.font_weight as i32);
            OH_Drawing_SetTextStyleBaseLine(style, OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC as i32);
            OH_Drawing_SetTextStyleFontHeight(style, 1.0);
            OH_Drawing_SetTextStyleFontStyle(style, text_feature.font_style as i32);
            OH_Drawing_SetTextStyleLocale(style, c"en".as_ptr());
            if !text_feature.font_family.is_empty() {
                let families = [family.as_ptr()];
                OH_Drawing_SetTextStyleFontFamilies(style, 1, families.as_ptr() as *mut *const c_char);
                crate::view_util::cpp_register_custom_font(res_mgr, family.as_ptr());
            }
            let typo_style = OH_Drawing_CreateTypographyStyle();
            OH_Drawing_SetTypographyTextDirection(typo_style, OH_Drawing_TextDirection_TEXT_DIRECTION_LTR as i32);
            // Left aligned: the alignment offset is applied below.
            OH_Drawing_SetTypographyTextAlign(typo_style, OH_Drawing_TextAlign_TEXT_ALIGN_LEFT as i32);
            if stroke {
                Self::create_pen_if_needed(state);
                OH_Drawing_SetTextStyleForegroundPen(style, pen);
            } else {
                Self::create_brush_if_needed(state);
                OH_Drawing_SetTextStyleForegroundBrush(style, brush);
            }
            let handler = crate::view_util::cpp_create_typography_handler(typo_style);
            OH_Drawing_TypographyHandlerPushTextStyle(handler, style);
            OH_Drawing_TypographyHandlerAddText(handler, text.as_ptr());
            OH_Drawing_TypographyHandlerPopTextStyle(handler);
            let typography = OH_Drawing_CreateTypography(handler);
            // Effectively unlimited width.
            OH_Drawing_TypographyLayout(typography, 10000000.0);
            let text_width = OH_Drawing_TypographyGetLongestLine(typography);
            let baseline = OH_Drawing_TypographyGetAlphabeticBaseline(typography);
            let left = match text_feature.text_align {
                a if a == OH_Drawing_TextAlign_TEXT_ALIGN_CENTER => text_width / 2.0,
                a if a == OH_Drawing_TextAlign_TEXT_ALIGN_RIGHT => text_width,
                _ => 0.0,
            };
            x -= left;
            // `y` is the baseline position on screen.
            y -= baseline;
            OH_Drawing_TypographyPaint(typography, canvas, x, y);
            OH_Drawing_DestroyTypography(typography);
            OH_Drawing_DestroyTypographyHandler(handler);
            OH_Drawing_DestroyTypographyStyle(typo_style);
            OH_Drawing_DestroyTextStyle(style);
        }
    }

    fn quadratic_curve_to(state: &mut CanvasState, params: &str) {
        let (Some(obj), false) = (Self::parse(params), state.path.is_null()) else { return };
        // SAFETY: the path is live.
        unsafe {
            OH_Drawing_PathQuadTo(
                state.path,
                obj_num(&obj, "cpx", 0.0) as f32,
                obj_num(&obj, "cpy", 0.0) as f32,
                obj_num(&obj, "x", 0.0) as f32,
                obj_num(&obj, "y", 0.0) as f32,
            );
        }
    }

    fn bezier_curve_to(state: &mut CanvasState, params: &str) {
        let (Some(obj), false) = (Self::parse(params), state.path.is_null()) else { return };
        // SAFETY: the path is live.
        unsafe {
            OH_Drawing_PathCubicTo(
                state.path,
                obj_num(&obj, "cp1x", 0.0) as f32,
                obj_num(&obj, "cp1y", 0.0) as f32,
                obj_num(&obj, "cp2x", 0.0) as f32,
                obj_num(&obj, "cp2y", 0.0) as f32,
                obj_num(&obj, "x", 0.0) as f32,
                obj_num(&obj, "y", 0.0) as f32,
            );
        }
    }

    fn save(state: &mut CanvasState) {
        // SAFETY: the canvas is live for the draw callback.
        if !state.canvas.is_null() {
            unsafe { OH_Drawing_CanvasSave(state.canvas) };
        }
    }

    fn save_layer(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        let (x, y, w, h) = (
            obj_num(&obj, "x", 0.0) as f32,
            obj_num(&obj, "y", 0.0) as f32,
            obj_num(&obj, "width", 0.0) as f32,
            obj_num(&obj, "height", 0.0) as f32,
        );
        // SAFETY: the rect is created and destroyed here.
        unsafe {
            let rect = OH_Drawing_RectCreate(x, y, x + w, y + h);
            OH_Drawing_CanvasSaveLayer(state.canvas, rect, state.brush);
            OH_Drawing_RectDestroy(rect);
        }
    }

    fn restore(state: &mut CanvasState) {
        // SAFETY: the canvas is live for the draw callback.
        if !state.canvas.is_null() {
            unsafe { OH_Drawing_CanvasRestore(state.canvas) };
        }
    }

    fn clip(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() || state.path.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        let op = if obj_num(&obj, "intersect", 0.0) != 0.0 {
            OH_Drawing_CanvasClipOp_INTERSECT
        } else {
            OH_Drawing_CanvasClipOp_DIFFERENCE
        };
        // SAFETY: the canvas and path are live.
        unsafe { OH_Drawing_CanvasClipPath(state.canvas, state.path, op, true) };
    }

    fn translate(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        // SAFETY: the canvas is live.
        unsafe { OH_Drawing_CanvasTranslate(state.canvas, obj_num(&obj, "x", 0.0) as f32, obj_num(&obj, "y", 0.0) as f32) };
    }

    fn scale(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        // SAFETY: the canvas is live.
        unsafe { OH_Drawing_CanvasScale(state.canvas, obj_num(&obj, "x", 0.0) as f32, obj_num(&obj, "y", 0.0) as f32) };
    }

    fn rotate(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        let degrees = obj_num(&obj, "angle", 0.0) as f32 * 180.0 / std::f32::consts::PI;
        // SAFETY: the canvas is live.
        unsafe { OH_Drawing_CanvasRotate(state.canvas, degrees, 0.0, 0.0) };
    }

    fn skew(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        // SAFETY: the canvas is live.
        unsafe { OH_Drawing_CanvasSkew(state.canvas, obj_num(&obj, "x", 0.0) as f32, obj_num(&obj, "y", 0.0) as f32) };
    }

    fn transform(state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        let values = obj_numbers(&obj, "values");
        if values.len() < 9 {
            return;
        }
        let v: Vec<f32> = values.iter().map(|x| *x as f32).collect();
        // SAFETY: the matrix is created and destroyed here.
        unsafe {
            let matrix = OH_Drawing_MatrixCreate();
            OH_Drawing_MatrixSetMatrix(
                matrix, v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8],
            );
            OH_Drawing_CanvasConcatMatrix(state.canvas, matrix);
            OH_Drawing_MatrixDestroy(matrix);
        }
    }

    /// `DrawImage`: the pixel map comes from the Rust memory cache module.
    fn draw_image(&self, state: &mut CanvasState, params: &str) {
        if state.canvas.is_null() {
            return;
        }
        let Some(obj) = Self::parse(params) else { return };
        let cache_key = obj_str(&obj, "cacheKey");
        let Some(root) = self.base().root() else { return };
        let pixelmap = root
            .core()
            .and_then(|core| kr_modules::memory_cache(&core))
            .map(|cache| cache.get_image(&cache_key))
            .unwrap_or(ptr::null_mut());
        if pixelmap.is_null() {
            return;
        }
        let (sx, sy) = (obj_num(&obj, "sx", 0.0) as f32, obj_num(&obj, "sy", 0.0) as f32);
        let (mut s_width, mut s_height) = (obj_num(&obj, "sWidth", -1.0) as f32, obj_num(&obj, "sHeight", -1.0) as f32);
        if s_width < 0.0 || s_height < 0.0 {
            // SAFETY: the image info is created and released here.
            unsafe {
                let mut info: *mut OH_Pixelmap_ImageInfo = ptr::null_mut();
                OH_PixelmapImageInfo_Create(&mut info);
                let mut width = 0u32;
                let mut height = 0u32;
                OH_PixelmapNative_GetImageInfo(pixelmap, info);
                OH_PixelmapImageInfo_GetWidth(info, &mut width);
                OH_PixelmapImageInfo_GetHeight(info, &mut height);
                OH_PixelmapImageInfo_Release(info);
                s_width = width as f32;
                s_height = height as f32;
            }
        }
        let (dx, dy) = (obj_num(&obj, "dx", 0.0) as f32, obj_num(&obj, "dy", 0.0) as f32);
        let d_width = obj_num(&obj, "dWidth", s_width as f64) as f32;
        let d_height = obj_num(&obj, "dHeight", s_height as f64) as f32;
        // SAFETY: the rects are created and destroyed here; the pixel map
        // wrapper borrows the native pixel map.
        unsafe {
            let drawing_pixel_map = OH_Drawing_PixelMapGetFromOhPixelMapNative(pixelmap.cast());
            let src = OH_Drawing_RectCreate(sx, sy, sx + s_width, sy + s_height);
            let dst = OH_Drawing_RectCreate(dx, dy, dx + d_width, dy + d_height);
            OH_Drawing_CanvasDrawPixelMapRect(state.canvas, drawing_pixel_map, src, dst, ptr::null());
            OH_Drawing_RectDestroy(src);
            OH_Drawing_RectDestroy(dst);
        }
    }

    fn create_pen_if_needed(state: &mut CanvasState) {
        if state.pen.is_null() {
            // SAFETY: the pen is created here and destroyed with the state.
            unsafe {
                state.pen = OH_Drawing_PenCreate();
                OH_Drawing_PenSetAntiAlias(state.pen, true);
            }
        }
    }

    fn create_brush_if_needed(state: &mut CanvasState) {
        if state.brush.is_null() {
            // SAFETY: the brush is created here and destroyed with the state.
            unsafe {
                state.brush = OH_Drawing_BrushCreate();
                OH_Drawing_BrushSetAntiAlias(state.brush, true);
            }
        }
    }

    /// `Reset`.
    fn reset(state: &mut CanvasState) {
        state.ops.clear();
        // SAFETY: the objects were created by this view.
        unsafe {
            if !state.path.is_null() {
                OH_Drawing_PathDestroy(state.path);
                state.path = ptr::null_mut();
            }
            if !state.pen.is_null() {
                OH_Drawing_PenDestroy(state.pen);
                state.pen = ptr::null_mut();
            }
            if !state.brush.is_null() {
                OH_Drawing_BrushDestroy(state.brush);
                state.brush = ptr::null_mut();
            }
        }
    }

    /// `OnDraw`: scale by the root dpi, clip to the frame, replay the ops.
    fn on_draw(&self, event: *mut ArkUI_NodeCustomEvent) {
        let mut state = self.canvas.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: the draw context is borrowed for the callback.
        state.canvas = unsafe {
            let draw_context = OH_ArkUI_NodeCustomEvent_GetDrawContextInDraw(event);
            OH_ArkUI_DrawContext_GetCanvas(draw_context) as *mut OH_Drawing_Canvas
        };
        let density = self.base().root().map_or(1.0, |r| r.dpi()) as f32;
        // SAFETY: the canvas is live for the callback; the rect is local.
        unsafe {
            OH_Drawing_CanvasScale(state.canvas, density, density);
            let frame = self.base().frame();
            let rect = OH_Drawing_RectCreate(0.0, 0.0, frame.width, frame.height);
            OH_Drawing_CanvasClipRect(state.canvas, rect, OH_Drawing_CanvasClipOp_INTERSECT, false);
            OH_Drawing_RectDestroy(rect);
        }
        let ops = state.ops.clone();
        for (method, params) in &ops {
            self.run_op(&mut state, method, params);
        }
    }

    /// The `OnDraw` dispatch over one queued op.
    fn run_op(&self, state: &mut CanvasState, method: &str, params: &str) {
        match method {
            LINE_CAP => self.set_line_cap(state, params),
            LINE_WIDTH => self.set_line_width(state, params),
            LINE_DASH => self.set_line_dash(state, params),
            STROKE_STYLE => self.set_stroke_style(state, params),
            FILL_STYLE => self.set_fill_style(state, params),
            BEGIN_PATH => Self::begin_path(state),
            MOVE_TO => Self::move_to(state, params),
            LINE_TO => Self::line_to(state, params),
            ARC => Self::arc(state, params),
            CLOSE_PATH => Self::close_path(state),
            STROKE => Self::stroke(state),
            FILL => Self::fill(state),
            CREATE_LINEAR_GRADIENT => {}
            QUADRATIC_CURVE_TO => Self::quadratic_curve_to(state, params),
            TEXT_ALIGN => Self::set_text_align(state, params),
            FONT => self.set_font(state, params),
            FILL_TEXT => self.draw_text(state, params, false),
            STROKE_TEXT => self.draw_text(state, params, true),
            BEZIER_CURVE_TO => Self::bezier_curve_to(state, params),
            RESET => Self::reset(state),
            SAVE => Self::save(state),
            SAVE_LAYER => Self::save_layer(state, params),
            RESTORE => Self::restore(state),
            CLIP => Self::clip(state, params),
            TRANSLATE => Self::translate(state, params),
            SCALE => Self::scale(state, params),
            ROTATE => Self::rotate(state, params),
            SKEW => Self::skew(state, params),
            TRANSFORM => Self::transform(state, params),
            DRAW_IMAGE => self.draw_image(state, params),
            _ => {}
        }
    }
}

/// `OH_ArkUI_NodeCustomEvent_GetEventType`.
///
/// # Safety
/// `event` must be live for the callback.
unsafe fn custom_event_type(event: *mut ArkUI_NodeCustomEvent) -> u32 {
    unsafe { OH_ArkUI_NodeCustomEvent_GetEventType(event) }
}

/// Whether the custom event is the draw callback.
fn is_draw_event(event: *mut ArkUI_NodeCustomEvent) -> bool {
    // SAFETY: `event` is live for the callback.
    let ty = unsafe { custom_event_type(event) };
    ty == ArkUI_NodeCustomEventType_ARKUI_NODE_CUSTOM_EVENT_ON_DRAW
}

impl Default for KRCanvasView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRCanvasView {
    fn base(&self) -> &ViewBase {
        self.view.base()
    }

    /// `CreateNode`: a custom draw node.
    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_CUSTOM)
    }

    /// `DidMoveToParentView`: draw events arrive once attached.
    fn did_move_to_parent_view(&self) {
        ViewHooks::did_move_to_parent_view(&self.view);
        self.base().register_custom_event(ArkUI_NodeCustomEventType_ARKUI_NODE_CUSTOM_EVENT_ON_DRAW);
    }

    /// `CallMethod`: `batchDraw`, the cacheable ops and `reset`.
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        if method == BATCH_DRAW {
            let ops = parse_batch_ops(&to_string(params));
            let mut state = self.canvas.lock().unwrap_or_else(|p| p.into_inner());
            state.ops.extend(ops);
            // The whole batch repaints once.
            drop(state);
            self.mark_dirty();
            return true;
        }
        if is_cachable_method(method) {
            let params = to_string(params);
            let dirty = marks_dirty(method);
            self.canvas.lock().unwrap_or_else(|p| p.into_inner()).ops.push((method.to_owned(), params));
            if dirty {
                self.mark_dirty();
            }
            return true;
        }
        if method == RESET {
            Self::reset(&mut self.canvas.lock().unwrap_or_else(|p| p.into_inner()));
            self.mark_dirty();
            return true;
        }
        ViewHooks::call_method(&self.view, method, params, callback)
    }

    /// `OnCustomEvent`: the draw callback.
    fn on_custom_event(&self, event: *mut ArkUI_NodeCustomEvent, _event_type: u32) {
        ViewHooks::on_custom_event(&self.view, event, _event_type);
        if is_draw_event(event) {
            self.on_draw(event);
        }
    }

    fn did_set_prop(&self, key: &str) {
        ViewHooks::did_set_prop(&self.view, key);
    }
    fn reset_prop(&self, key: &str) -> bool {
        ViewHooks::reset_prop(&self.view, key)
    }
    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        ViewHooks::on_event(&self.view, event, event_type);
    }
    fn will_reuse(&self) {
        ViewHooks::will_reuse(&self.view);
    }
    fn set_event_sync(&self, event_name: &str, sync: bool) {
        ViewHooks::set_event_sync(&self.view, event_name, sync);
    }
    fn is_selectable(&self) -> bool {
        ViewHooks::is_selectable(&self.view)
    }
    fn child_count(&self, base_count: i32) -> i32 {
        ViewHooks::child_count(&self.view, base_count)
    }
    fn collect_selected(
        &self,
        text_views: &mut Vec<Arc<dyn View>>,
        scroll_views: &mut Vec<Arc<dyn View>>,
    ) {
        ViewHooks::collect_selected(&self.view, text_views, scroll_views);
    }
    fn set_render_view_frame(&self, frame: &Rect) {
        ViewHooks::set_render_view_frame(&self.view, frame);
    }
    fn custom_set_view_frame(&self) -> bool {
        ViewHooks::custom_set_view_frame(&self.view)
    }
    fn on_interrupt_gesture(&self, info: *const ArkUI_GestureInterruptInfo) -> i32 {
        ViewHooks::on_interrupt_gesture(&self.view, info)
    }
    fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {
        ViewHooks::fire_view_event_from_ark_ts(&self.view, event_key, data);
    }
    fn on_status_bar_clicked(&self) {
        ViewHooks::on_status_bar_clicked(&self.view);
    }
    fn will_move_to_parent_view(&self) {
        ViewHooks::will_move_to_parent_view(&self.view);
    }
    fn did_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        ViewHooks::did_insert_sub_render_view(&self.view, child, index);
    }
    fn will_remove_from_parent_view(&self) {
        ViewHooks::will_remove_from_parent_view(&self.view);
    }
    fn did_remove_from_parent_view(&self) {
        ViewHooks::did_remove_from_parent_view(&self.view);
    }
    fn on_destroy(&self) {
        ViewHooks::on_destroy(&self.view);
    }
}

impl KRCanvasView {
    fn mark_dirty(&self) {
        if let Some(mark) = node::node_api().markDirty {
            // SAFETY: the node is live.
            unsafe { mark(self.base().node(), ArkUI_NodeDirtyFlag_NODE_NEED_RENDER) };
        }
    }
}

impl View for KRCanvasView {
    delegate_kr_view_view!(view);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cachable_methods_and_dirty_triggers_follow_the_cpp_sets() {
        assert!(!is_cachable_method("fillRect"));
        assert!(is_cachable_method("lineTo"));
        assert!(is_cachable_method("drawImage"));
        assert!(!is_cachable_method("reset") && !is_cachable_method("batchDraw"));
        assert!(marks_dirty("stroke") && marks_dirty("fill") && marks_dirty("reset"));
        assert!(!marks_dirty("moveTo") && !marks_dirty("save"));
    }

    #[test]
    fn batch_draw_parses_method_and_params() {
        let ops = parse_batch_ops(r#"[{"m":"moveTo","p":"{\"x\":1}"},{"m":"reset","p":""},{"p":"x"}]"#);
        assert_eq!(ops, vec![("moveTo".to_owned(), "{\"x\":1}".to_owned())]);
        assert!(parse_batch_ops("not json").is_empty());
    }

    #[test]
    fn arcs_normalise_the_sweep_and_split_full_circles() {
        // Clockwise absolute angles: negative sweep becomes (0, 360].
        assert_eq!(arc_sweep(350.0, 10.0, false), (20.0, None));
        // Counter-clockwise: positive sweep becomes [-360, 0).
        assert_eq!(arc_sweep(10.0, 350.0, true), (-20.0, None));
        // More than two turns clockwise is folded into [360, 720) and
        // split into two halves.
        assert_eq!(arc_sweep(0.0, 725.0, false), (182.5, Some(182.5)));
        assert_eq!(arc_sweep(0.0, -725.0, true), (-182.5, Some(-182.5)));
        // Exactly two turns is folded to one turn, then split in halves.
        assert_eq!(arc_sweep(0.0, 720.0, false), (180.0, Some(180.0)));
    }

    #[test]
    fn colour_stops_and_line_caps_parse() {
        // Colours are decimal ARGB words (or adapter names); CSS hex is 0
        // like the C++ `ConvertToHexColor`.
        let (colors, locations) = parse_color_stops("4278190335 0,4278255360 0.5,bad");
        assert_eq!(colors, vec![0xFF0000FF, 0xFF00FF00]);
        assert_eq!(locations, vec![0.0, 0.5]);
        assert_eq!(parse_line_cap("round"), OH_Drawing_PenLineCapStyle_LINE_ROUND_CAP);
        assert_eq!(parse_line_cap("square"), OH_Drawing_PenLineCapStyle_LINE_SQUARE_CAP);
        assert_eq!(parse_line_cap("butt"), OH_Drawing_PenLineCapStyle_LINE_FLAT_CAP);
        assert_eq!(parse_text_align("center"), Some(OH_Drawing_TextAlign_TEXT_ALIGN_CENTER));
        assert_eq!(parse_text_align("justify"), None);
    }
}
