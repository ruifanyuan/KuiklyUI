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

//! Host-test link stubs for the ArkUI symbols the crate references. The
//! pure tests never call them; the device build links the real NDK.

#![allow(non_snake_case)]

use kr_ffi::bindings::arkui::*;
use kr_ffi::bindings::drawing::*;
use kr_ffi::bindings::image::*;
use kr_ffi::bindings::media::NativeResourceManager;
use kr_ffi::bindings::drawing::{
    OH_Drawing_TextStyle, OH_Drawing_Typography, OH_Drawing_TypographyCreate, OH_Drawing_TypographyStyle,
};
use kr_ffi::bindings::image::OH_PixelmapNative;
use std::os::raw::{c_char, c_int, c_void};

#[no_mangle]
pub extern "C" fn OH_ArkUI_QueryModuleInterfaceByName(_: c_int, _: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_AddNode(_: ArkUI_NodeContentHandle, _: ArkUI_NodeHandle) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_RemoveNode(_: ArkUI_NodeContentHandle, _: ArkUI_NodeHandle) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeEvent_GetNodeComponentEvent(_: *mut ArkUI_NodeEvent) -> *mut ArkUI_NodeComponentEvent {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeEvent_GetStringValue(
    _: *mut ArkUI_NodeEvent,
    _: i32,
    _: *mut *mut c_char,
    _: *mut i32,
) -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeEvent_GetStringAsyncEvent(_: *mut ArkUI_NodeEvent) -> *mut ArkUI_StringAsyncEvent {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeEvent_SetReturnNumberValue(_: *mut ArkUI_NodeEvent, _: *mut ArkUI_NumberValue, _: i32) -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_Create() -> *mut ArkUI_AnimateOption {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetDuration(_: *mut ArkUI_AnimateOption, _: i32) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_Dispose(_: *mut ArkUI_AnimateOption) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetExpectedFrameRateRange(
    _: *mut ArkUI_AnimateOption,
    _: *mut ArkUI_ExpectedFrameRateRange,
) {
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetDelay(_: *mut ArkUI_AnimateOption, _: i32) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetIterations(_: *mut ArkUI_AnimateOption, _: i32) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetTempo(_: *mut ArkUI_AnimateOption, _: f32) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetPlayMode(_: *mut ArkUI_AnimateOption, _: ArkUI_AnimationPlayMode) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetCurve(_: *mut ArkUI_AnimateOption, _: ArkUI_AnimationCurve) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimateOption_SetICurve(_: *mut ArkUI_AnimateOption, _: ArkUI_CurveHandle) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_Curve_CreateCubicBezierCurve(_: f32, _: f32, _: f32, _: f32) -> ArkUI_CurveHandle {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_Curve_CreateSpringCurve(_: f32, _: f32, _: f32, _: f32) -> ArkUI_CurveHandle {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_Curve_DisposeCurve(_: ArkUI_CurveHandle) {}

#[no_mangle]
pub extern "C" fn OH_ArkUI_GestureEvent_GetRawInputEvent(_: *mut ArkUI_GestureEvent) -> *mut ArkUI_UIInputEvent {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_GestureEvent_GetActionType(_: *mut ArkUI_GestureEvent) -> ArkUI_GestureEventActionType {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_PinchGesture_GetScale(_: *mut ArkUI_GestureEvent) -> f32 {
    1.0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_PointerEvent_GetX(_: *const ArkUI_UIInputEvent) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_PointerEvent_GetY(_: *const ArkUI_UIInputEvent) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_PointerEvent_GetWindowX(_: *const ArkUI_UIInputEvent) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_PointerEvent_GetWindowY(_: *const ArkUI_UIInputEvent) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_GetSdkApiVersion() -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ResourceManager_GetStringByName(
    _: *const NativeResourceManager,
    _: *const c_char,
    _: *mut *mut c_char,
) -> c_int {
    -1
}

// ---- scroller / canvas / view_util symbols (never called by the pure tests) ----

#[no_mangle]
pub extern "C" fn OH_ArkUI_Animator_Cancel(_animatorHandle: ArkUI_AnimatorHandle) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_Animator_Play(_animatorHandle: ArkUI_AnimatorHandle) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorEvent_GetUserData(_event: *mut ArkUI_AnimatorEvent) -> *mut ::core::ffi::c_void { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOnFrameEvent_GetUserData(_event: *mut ArkUI_AnimatorOnFrameEvent) -> *mut ::core::ffi::c_void { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_Create(_keyframeSize: i32) -> *mut ArkUI_AnimatorOption { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_Dispose(_option: *mut ArkUI_AnimatorOption) { }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_RegisterOnFinishCallback(_option: *mut ArkUI_AnimatorOption, _userData: *mut ::core::ffi::c_void, _callback: ::core::option::Option<unsafe extern "C" fn(event: *mut ArkUI_AnimatorEvent)>) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_RegisterOnFrameCallback(_option: *mut ArkUI_AnimatorOption, _userData: *mut ::core::ffi::c_void, _callback: ::core::option::Option< unsafe extern "C" fn(event: *mut ArkUI_AnimatorOnFrameEvent), >) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_SetBegin(_option: *mut ArkUI_AnimatorOption, _value: f32) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_SetDuration(_option: *mut ArkUI_AnimatorOption, _value: i32) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_SetEnd(_option: *mut ArkUI_AnimatorOption, _value: f32) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_AnimatorOption_SetIterations(_option: *mut ArkUI_AnimatorOption, _value: i32) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_DrawContext_GetCanvas(_context: *mut ArkUI_DrawContext) -> *mut ::core::ffi::c_void { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeCustomEvent_GetDrawContextInDraw(_event: *mut ArkUI_NodeCustomEvent) -> *mut ArkUI_DrawContext { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeCustomEvent_GetEventType(_event: *mut ArkUI_NodeCustomEvent) -> ArkUI_NodeCustomEventType { 0 }

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeUtils_GetLayoutPositionInWindow(_node: ArkUI_NodeHandle, _globalOffset: *mut ArkUI_IntOffset) -> i32 { 0 }

#[no_mangle]
pub extern "C" fn OH_Drawing_BrushCreate() -> *mut OH_Drawing_Brush { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_BrushDestroy(_brush: *mut OH_Drawing_Brush) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_BrushSetAntiAlias(_brush: *mut OH_Drawing_Brush, _antiAlias: bool) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_BrushSetColor(_brush: *mut OH_Drawing_Brush, _color: u32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_BrushSetShaderEffect(_brush: *mut OH_Drawing_Brush, _shaderEffect: *mut OH_Drawing_ShaderEffect) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasAttachBrush(_canvas: *mut OH_Drawing_Canvas, _brush: *const OH_Drawing_Brush) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasAttachPen(_canvas: *mut OH_Drawing_Canvas, _pen: *const OH_Drawing_Pen) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasClipPath(_canvas: *mut OH_Drawing_Canvas, _path: *const OH_Drawing_Path, _clipOp: OH_Drawing_CanvasClipOp, _doAntiAlias: bool) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasClipRect(_canvas: *mut OH_Drawing_Canvas, _rect: *const OH_Drawing_Rect, _clipOp: OH_Drawing_CanvasClipOp, _doAntiAlias: bool) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasConcatMatrix(_canvas: *mut OH_Drawing_Canvas, _matrix: *mut OH_Drawing_Matrix) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasDetachBrush(_canvas: *mut OH_Drawing_Canvas) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasDetachPen(_canvas: *mut OH_Drawing_Canvas) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasDrawPath(_canvas: *mut OH_Drawing_Canvas, _path: *const OH_Drawing_Path) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasDrawPixelMapRect(_canvas: *mut OH_Drawing_Canvas, _pixelMap: *mut OH_Drawing_PixelMap, _src: *const OH_Drawing_Rect, _dst: *const OH_Drawing_Rect, _samplingOptions: *const OH_Drawing_SamplingOptions) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasRestore(_canvas: *mut OH_Drawing_Canvas) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasRotate(_canvas: *mut OH_Drawing_Canvas, _degrees: f32, _px: f32, _py: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasSave(_canvas: *mut OH_Drawing_Canvas) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasSaveLayer(_canvas: *mut OH_Drawing_Canvas, _rect: *const OH_Drawing_Rect, _brush: *const OH_Drawing_Brush) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasScale(_canvas: *mut OH_Drawing_Canvas, _sx: f32, _sy: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasSkew(_canvas: *mut OH_Drawing_Canvas, _sx: f32, _sy: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CanvasTranslate(_canvas: *mut OH_Drawing_Canvas, _dx: f32, _dy: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_CreateDashPathEffect(_intervals: *mut f32, _count: ::core::ffi::c_int, _phase: f32) -> *mut OH_Drawing_PathEffect { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_CreateTextStyle() -> *mut OH_Drawing_TextStyle { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_CreateTypography() -> *mut OH_Drawing_TypographyStyle { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_CreateTypographyStyle() -> *mut OH_Drawing_TypographyStyle { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_DestroyTextStyle(_style: *mut OH_Drawing_TextStyle) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_DestroyTypography(_style: *mut OH_Drawing_TypographyStyle) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_DestroyTypographyHandler(_handler: *mut OH_Drawing_TypographyCreate) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_DestroyTypographyStyle(_style: *mut OH_Drawing_TypographyStyle) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_MatrixCreate() -> *mut OH_Drawing_Matrix { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_MatrixDestroy(_matrix: *mut OH_Drawing_Matrix) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_MatrixSetMatrix(_matrix: *mut OH_Drawing_Matrix, _scaleX: f32, _skewX: f32, _transX: f32, _skewY: f32, _scaleY: f32, _transY: f32, _persp0: f32, _persp1: f32, _persp2: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathArcTo(_path: *mut OH_Drawing_Path, _x1: f32, _y1: f32, _x2: f32, _y2: f32, _startDeg: f32, _sweepDeg: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathClose(_path: *mut OH_Drawing_Path) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathCreate() -> *mut OH_Drawing_Path { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathCubicTo(_path: *mut OH_Drawing_Path, _ctrlX1: f32, _ctrlY1: f32, _ctrlX2: f32, _ctrlY2: f32, _endX: f32, _endY: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathDestroy(_path: *mut OH_Drawing_Path) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathEffectDestroy(_pathEffect: *mut OH_Drawing_PathEffect) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathLineTo(_path: *mut OH_Drawing_Path, _x: f32, _y: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathMoveTo(_path: *mut OH_Drawing_Path, _x: f32, _y: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PathQuadTo(_path: *mut OH_Drawing_Path, _ctrlX: f32, _ctrlY: f32, _endX: f32, _endY: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenCreate() -> *mut OH_Drawing_Pen { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenDestroy(_pen: *mut OH_Drawing_Pen) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetAntiAlias(_pen: *mut OH_Drawing_Pen, _antiAlias: bool) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetCap(_pen: *mut OH_Drawing_Pen, _capStyle: OH_Drawing_PenLineCapStyle) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetColor(_pen: *mut OH_Drawing_Pen, _color: u32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetPathEffect(_pen: *mut OH_Drawing_Pen, _pathEffect: *mut OH_Drawing_PathEffect) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetShaderEffect(_pen: *mut OH_Drawing_Pen, _shaderEffect: *mut OH_Drawing_ShaderEffect) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PenSetWidth(_pen: *mut OH_Drawing_Pen, _width: f32) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_PixelMapGetFromOhPixelMapNative(_pixelmapNative: *mut OH_PixelmapNative) -> *mut OH_Drawing_PixelMap { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_PointCreate(_x: f32, _y: f32) -> *mut OH_Drawing_Point { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_PointDestroy(_point: *mut OH_Drawing_Point) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_RectCreate(_left: f32, _top: f32, _right: f32, _bottom: f32) -> *mut OH_Drawing_Rect { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_RectDestroy(_rect: *mut OH_Drawing_Rect) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextShadow(_shadow: *mut OH_Drawing_TextShadow, _color: u32, _offset: *mut OH_Drawing_Point, _blurRadius: f64) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleBaseLine(_style: *mut OH_Drawing_TextStyle, _baseline: ::core::ffi::c_int) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleFontFamilies(_style: *mut OH_Drawing_TextStyle, _fontFamiliesNumber: ::core::ffi::c_int, _fontFamilies: *mut *const ::core::ffi::c_char) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleFontHeight(_style: *mut OH_Drawing_TextStyle, _fontHeight: f64) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleFontSize(_style: *mut OH_Drawing_TextStyle, _fontSize: f64) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleFontStyle(_style: *mut OH_Drawing_TextStyle, _fontStyle: ::core::ffi::c_int) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleFontWeight(_style: *mut OH_Drawing_TextStyle, _fontWeight: ::core::ffi::c_int) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleForegroundBrush(_style: *mut OH_Drawing_TextStyle, _foregroundBrush: *mut OH_Drawing_Brush) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleForegroundPen(_style: *mut OH_Drawing_TextStyle, _foregroundPen: *mut OH_Drawing_Pen) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTextStyleLocale(_style: *mut OH_Drawing_TextStyle, _locale: *const ::core::ffi::c_char) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTypographyTextAlign(_style: *mut OH_Drawing_TypographyStyle, _align: ::core::ffi::c_int) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_SetTypographyTextDirection(_style: *mut OH_Drawing_TypographyStyle, _direction: ::core::ffi::c_int) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_ShaderEffectCreateLinearGradient(_startPt: *const OH_Drawing_Point, _endPt: *const OH_Drawing_Point, _colors: *const u32, _pos: *const f32, _size: u32, _tileMode: OH_Drawing_TileMode) -> *mut OH_Drawing_ShaderEffect { std::ptr::null_mut() }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyGetAlphabeticBaseline(_typography: *mut OH_Drawing_Typography) -> f64 { 0.0 }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyGetLongestLine(_typography: *mut OH_Drawing_Typography) -> f64 { 0.0 }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyHandlerAddText(_handler: *mut OH_Drawing_TypographyCreate, _text: *const ::core::ffi::c_char) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyHandlerPopTextStyle(_handler: *mut OH_Drawing_TypographyCreate) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyHandlerPushTextStyle(_handler: *mut OH_Drawing_TypographyCreate, _style: *mut OH_Drawing_TextStyle) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyLayout(_typography: *mut OH_Drawing_Typography, _maxWidth: f64) { }

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyPaint(_typography: *mut OH_Drawing_Typography, _canvas: *mut OH_Drawing_Canvas, _positionX: f64, _positionY: f64) { }

#[no_mangle]
pub extern "C" fn OH_PixelmapImageInfo_Create(_info: *mut *mut OH_Pixelmap_ImageInfo) -> Image_ErrorCode { 0 }

#[no_mangle]
pub extern "C" fn OH_PixelmapImageInfo_GetHeight(_info: *mut OH_Pixelmap_ImageInfo, _height: *mut u32) -> Image_ErrorCode { 0 }

#[no_mangle]
pub extern "C" fn OH_PixelmapImageInfo_GetWidth(_info: *mut OH_Pixelmap_ImageInfo, _width: *mut u32) -> Image_ErrorCode { 0 }

#[no_mangle]
pub extern "C" fn OH_PixelmapImageInfo_Release(_info: *mut OH_Pixelmap_ImageInfo) -> Image_ErrorCode { 0 }

#[no_mangle]
pub extern "C" fn OH_PixelmapNative_GetImageInfo(_pixelmap: *mut OH_PixelmapNative, _imageInfo: *mut OH_Pixelmap_ImageInfo) -> Image_ErrorCode { 0 }

// ---- rich text (kr-views/src/richtext) ----

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyGetRectsForRange(
    _typography: *mut OH_Drawing_Typography,
    _start: usize,
    _end: usize,
    _heightStyle: kr_ffi::bindings::drawing::OH_Drawing_RectHeightStyle,
    _widthStyle: kr_ffi::bindings::drawing::OH_Drawing_RectWidthStyle,
) -> *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyGetRectsForPlaceholders(_typography: *mut OH_Drawing_Typography) -> *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_Drawing_TypographyDestroyTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox) {}

#[no_mangle]
pub extern "C" fn OH_Drawing_GetSizeOfTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox) -> usize {
    0
}

#[no_mangle]
pub extern "C" fn OH_Drawing_GetLeftFromTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox, _index: i32) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_Drawing_GetRightFromTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox, _index: i32) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_Drawing_GetTopFromTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox, _index: i32) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_Drawing_GetBottomFromTextBox(_textBox: *mut kr_ffi::bindings::drawing::OH_Drawing_TextBox, _index: i32) -> f32 {
    0.0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_StyledString_Destroy(_handle: *mut ArkUI_StyledString) {}

#[no_mangle]
pub extern "C" fn OH_ImageSourceNative_CreateFromUri(
    _uri: *mut c_char,
    _uriSize: usize,
    _res: *mut *mut OH_ImageSourceNative,
) -> Image_ErrorCode {
    1
}
