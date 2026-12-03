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

//! Port of `expand/components/richtext/KRRichTextShadow.{h,cpp}`: the
//! pre-layout rich text shadow. `CalculateRenderViewSize` builds an
//! `OH_Drawing_Typography` from the `values` spans on the context thread
//! and lays it out; `TaskToMainQueueWhenWillSetShadowToView` hands the
//! typography to the main thread for `KRRichTextView::OnForegroundDraw`.
//! Also holds the font collection wrapper (`KRFontCollectionWrapper` /
//! `KRFontCollectionManager`, merged: both wrapped the same global
//! collection with the same registered set).

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::host::RootPtr;
use kr_core::shadow::Shadow;
use kr_core::value::Arg;
use kr_ffi::bindings::drawing::*;
use kr_json::{Json, JsonRef};
use kr_util::{convert_to_hex_color, LinearGradient};

use super::kr_font_adapter_manager::KRFontAdapterManager;

use super::kr_custom_emoji_pixmap_cache::KRCustomEmojiPixmapCache;
use super::kr_paragraph::KRParagraph;
use super::{
    convert_to_text_align, convert_to_text_break_mode, convert_to_text_decoration, get_value, is_empty_text_box,
    shader_stops, to_float, to_string, weak_drawing_fn, INTERNAL_IMAGE_SRC_KEY, KR_TEXT_RENDER_V2_ENABLED,
};
use crate::node;
use crate::view_util::{convert_font_weight, convert_to_font_style, cpp_font_size_scale, cpp_font_weight_scale, set_text_shadow};

/// `SHADER_EFFECT_DESTROY_API_LEVEL`.
pub const SHADER_EFFECT_DESTROY_API_LEVEL: u32 = 19;
/// `kAddEncodedTextApiLevel`.
const ADD_ENCODED_TEXT_API_LEVEL: u32 = 20;
const RAW_FILE_PREFIX: &str = "rawfile:";

// ---- weakly linked SDK symbols (API compatibility) ----

weak_drawing_fn! {
    /// `OH_Drawing_GetFontCollectionGlobalInstance` (API 14+).
    fn oh_drawing_get_font_collection_global_instance() -> *mut OH_Drawing_FontCollection,
    "OH_Drawing_GetFontCollectionGlobalInstance"
}
weak_drawing_fn! {
    /// `OH_Drawing_SetTypographyVerticalAlignment` (API 20+).
    fn weak_set_typography_vertical_alignment(style: *mut OH_Drawing_TypographyStyle, alignment: c_int) -> (),
    "OH_Drawing_SetTypographyVerticalAlignment"
}
weak_drawing_fn! {
    /// `OH_Drawing_TypographyHandlerAddEncodedText` (API 20+).
    fn oh_drawing_typography_handler_add_encoded_text(
        handler: *mut OH_Drawing_TypographyCreate,
        text: *const c_void,
        byte_length: usize,
        encoding: c_int
    ) -> (),
    "OH_Drawing_TypographyHandlerAddEncodedText"
}
weak_drawing_fn! {
    /// `OH_Drawing_TypographyGetTextLines`.
    fn oh_drawing_typography_get_text_lines(typography: *mut OH_Drawing_Typography) -> *mut OH_Drawing_Array,
    "OH_Drawing_TypographyGetTextLines"
}
weak_drawing_fn! {
    /// `OH_Drawing_DestroyTextLines`.
    fn oh_drawing_destroy_text_lines(lines: *mut OH_Drawing_Array) -> (),
    "OH_Drawing_DestroyTextLines"
}
weak_drawing_fn! {
    /// `OH_Drawing_TypographyGetLineTextRange`.
    fn oh_drawing_typography_get_line_text_range(typography: *mut OH_Drawing_Typography, index: c_int, include_new_line: bool) -> *mut OH_Drawing_Range,
    "OH_Drawing_TypographyGetLineTextRange"
}
weak_drawing_fn! {
    /// `OH_Drawing_GetStartFromRange`.
    fn oh_drawing_get_start_from_range(range: *mut OH_Drawing_Range) -> usize,
    "OH_Drawing_GetStartFromRange"
}
weak_drawing_fn! {
    /// `OH_Drawing_GetEndFromRange`.
    fn oh_drawing_get_end_from_range(range: *mut OH_Drawing_Range) -> usize,
    "OH_Drawing_GetEndFromRange"
}
weak_drawing_fn! {
    /// `OH_Drawing_TextLineCreateTruncatedLine`.
    fn oh_drawing_text_line_create_truncated_line(line: *mut OH_Drawing_TextLine, width: f64, mode: c_int, ellipsis: *const c_char) -> *mut OH_Drawing_TextLine,
    "OH_Drawing_TextLineCreateTruncatedLine"
}
weak_drawing_fn! {
    /// `OH_Drawing_TextLinePaint`.
    fn oh_drawing_text_line_paint(line: *mut OH_Drawing_TextLine, canvas: *mut OH_Drawing_Canvas, x: f64, y: f64) -> (),
    "OH_Drawing_TextLinePaint"
}
weak_drawing_fn! {
    /// `OH_Drawing_GetTextLineByIndex`.
    fn oh_drawing_get_text_line_by_index(lines: *mut OH_Drawing_Array, index: usize) -> *mut OH_Drawing_TextLine,
    "OH_Drawing_GetTextLineByIndex"
}
weak_drawing_fn! {
    /// `OH_Drawing_DestroyTextLine`.
    fn oh_drawing_destroy_text_line(line: *mut OH_Drawing_TextLine) -> (),
    "OH_Drawing_DestroyTextLine"
}
weak_drawing_fn! {
    /// `OH_Drawing_GetDrawingArraySize`.
    fn oh_drawing_get_drawing_array_size(array: *mut OH_Drawing_Array) -> usize,
    "OH_Drawing_GetDrawingArraySize"
}

pub(crate) fn sdk_api_version() -> u32 {
    // SAFETY: plain SDK query.
    unsafe { kr_ffi::bindings::system::OH_GetSdkApiVersion() as u32 }
}

fn can_add_encoded_text() -> bool {
    sdk_api_version() >= ADD_ENCODED_TEXT_API_LEVEL && oh_drawing_typography_handler_add_encoded_text().is_some()
}

/// `KRTypographyHandle`: a `OH_Drawing_Typography` kept alive by every
/// holder (`shared_ptr` with `OH_Drawing_DestroyTypography` deleter). The
/// context thread replaces its slot while the main thread may still paint
/// the previous one; the last reference destroys it.
pub struct Typography(pub *mut OH_Drawing_Typography);

// Like the C++ shared_ptr: the pointer is handed between threads, used by
// one thread at a time.
unsafe impl Send for Typography {}
unsafe impl Sync for Typography {}

impl Drop for Typography {
    fn drop(&mut self) {
        // SAFETY: created by `OH_Drawing_CreateTypography`.
        unsafe { OH_Drawing_DestroyTypography(self.0) };
    }
}

/// `KRTypographyHandle`.
pub type TypographyHandle = Arc<Typography>;

/// `KRMakeTypographyHandle`.
pub fn make_typography_handle(raw: *mut OH_Drawing_Typography) -> Option<TypographyHandle> {
    (!raw.is_null()).then(|| Arc::new(Typography(raw)))
}

// ---- font collection ----

struct FontCollection {
    collection: *mut OH_Drawing_FontCollection,
    registered: Mutex<HashSet<String>>,
}

unsafe impl Send for FontCollection {}
unsafe impl Sync for FontCollection {}

static FONT_COLLECTION: OnceLock<FontCollection> = OnceLock::new();

fn font_collection_state() -> &'static FontCollection {
    FONT_COLLECTION.get_or_init(|| {
        // Prefer the global instance (API >= 14), else a shared one.
        match oh_drawing_get_font_collection_global_instance() {
            Some(get) => {
                // SAFETY: returns the process-wide collection.
                let collection = unsafe { get() };
                FontCollection {
                    collection,
                    registered: Mutex::new(HashSet::new()),
                }
            }
            None => {
                // SAFETY: creates an owned shared collection.
                let collection = unsafe { OH_Drawing_CreateSharedFontCollection() };
                FontCollection {
                    collection,
                    registered: Mutex::new(HashSet::new()),
                }
            }
        }
    })
}

/// `KRFontCollectionWrapper::GetFontCollection()`.
pub(crate) fn font_collection() -> *mut OH_Drawing_FontCollection {
    font_collection_state().collection
}

/// `CreateTypographyHandler(typoStyle)` on the shared collection.
pub(crate) fn create_typography_handler(style: *mut OH_Drawing_TypographyStyle) -> *mut OH_Drawing_TypographyCreate {
    // SAFETY: both pointers are live.
    unsafe { OH_Drawing_CreateTypographyHandler(style, font_collection()) }
}

/// `isRawFilePath`.
fn is_raw_file_path(src: &str) -> bool {
    src.starts_with(RAW_FILE_PREFIX)
}

/// `KRFontCollectionWrapper::RegisterCustomFont` /
/// `KRFontCollectionManager::LoadCustomFont`: ask the registered font
/// adapter for `font_family` and register the result once.
pub(crate) fn load_custom_font(font_family: &str, res_mgr: *mut c_void) {
    let state = font_collection_state();
    let Some(adapter) = KRFontAdapterManager::all_adapters().get(font_family).copied() else { return };
    if state
        .registered
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(font_family)
    {
        return;
    }
    let family_c = CString::new(font_family).unwrap_or_default();
    let mut font_buffer: *mut c_char = std::ptr::null_mut();
    let mut len: usize = 0;
    let mut deallocator: Option<super::kr_font_adapter_manager::KRFontDataDeallocator> = None;
    // SAFETY: the adapter is the public `KRFontAdapter` contract; out
    // pointers are live for the call.
    let font_src = unsafe { adapter(family_c.as_ptr(), &mut font_buffer, &mut len, &mut deallocator) };
    let mut mark = false;
    if !font_src.is_null() {
        // SAFETY: the adapter returns a NUL-terminated path.
        let font_str = unsafe { std::ffi::CStr::from_ptr(font_src) }.to_string_lossy().into_owned();
        let error = if is_raw_file_path(&font_str) {
            read_raw_file_font(res_mgr, &font_str[RAW_FILE_PREFIX.len()..], |data, size| {
                // SAFETY: the collection and the buffer are live.
                unsafe { OH_Drawing_RegisterFontBuffer(state.collection, family_c.as_ptr(), data as *mut u8, size) }
            })
        } else {
            // SAFETY: the collection is live; `font_src` is a C string.
            unsafe { OH_Drawing_RegisterFont(state.collection, family_c.as_ptr(), font_src) }
        };
        mark = error == 0;
        if let Some(dealloc) = deallocator {
            // SAFETY: the adapter's contract pairs `font_src` with `deallocator`.
            unsafe { dealloc(font_src) };
        }
    } else if !font_buffer.is_null() && len > 0 {
        // SAFETY: `font_buffer[0..len]` is the adapter's font data.
        let error = unsafe {
            OH_Drawing_RegisterFontBuffer(state.collection, family_c.as_ptr(), font_buffer.cast::<u8>(), len)
        };
        mark = error == 0;
        if let Some(dealloc) = deallocator {
            // SAFETY: as above, for the buffer.
            unsafe { dealloc(font_buffer) };
        }
    }
    if mark {
        state
            .registered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(font_family.to_owned());
    }
}

/// Reads `rawfile:<path>` through the resource manager and calls `register`
/// with the bytes; `0` when the file could not be opened.
fn read_raw_file_font(res_mgr: *mut c_void, path: &str, register: impl FnOnce(*const u8, usize) -> u32) -> u32 {
    use kr_ffi::bindings::media::{
        OH_ResourceManager_CloseRawFile, OH_ResourceManager_GetRawFileSize, OH_ResourceManager_OpenRawFile,
        OH_ResourceManager_ReadRawFile,
    };
    let Ok(path_c) = CString::new(path) else { return 1 };
    // SAFETY: raw file API on a live resource manager.
    unsafe {
        let raw_file = OH_ResourceManager_OpenRawFile(res_mgr as *mut _, path_c.as_ptr());
        if raw_file.is_null() {
            return 1;
        }
        let len = OH_ResourceManager_GetRawFileSize(raw_file);
        let mut data = vec![0u8; len.max(0) as usize];
        let _ = OH_ResourceManager_ReadRawFile(raw_file, data.as_mut_ptr() as *mut c_void, len as usize);
        OH_ResourceManager_CloseRawFile(raw_file);
        register(data.as_ptr(), data.len())
    }
}

// ---- text style helpers shared with the paragraph ----

/// The shadow / stroke part of the text style (`textShadow`, `strokeColor`
/// + `strokeWidth`): the pen is created only when needed and destroyed here.
pub(crate) fn add_text_style_shadows_and_stroke(
    txt_style: *mut OH_Drawing_TextStyle,
    text_shadow_str: &str,
    stroke_color_str: &str,
    stroke_width: f32,
) {
    if !text_shadow_str.is_empty() {
        // SAFETY: the shadow object is created and destroyed here.
        unsafe {
            let shadow = OH_Drawing_CreateTextShadow();
            set_text_shadow(shadow, text_shadow_str);
            OH_Drawing_TextStyleAddShadow(txt_style, shadow);
            OH_Drawing_DestroyTextShadow(shadow);
        }
    }
    let mut text_foreground_pen: *mut OH_Drawing_Pen = std::ptr::null_mut();
    if !stroke_color_str.is_empty() && stroke_width > 0.0 {
        // SAFETY: the pen is created here and destroyed below.
        unsafe {
            text_foreground_pen = OH_Drawing_PenCreate();
            OH_Drawing_PenSetAntiAlias(text_foreground_pen, true);
            OH_Drawing_PenSetColor(text_foreground_pen, convert_to_hex_color(stroke_color_str));
            OH_Drawing_PenSetWidth(text_foreground_pen, stroke_width);
        }
    }
    if !text_foreground_pen.is_null() {
        // SAFETY: `txt_style` live; the pen is destroyed after the style copied it.
        unsafe {
            OH_Drawing_SetTextStyleForegroundPen(txt_style, text_foreground_pen);
            OH_Drawing_PenDestroy(text_foreground_pen);
        }
    }
}

/// `OH_Drawing_ShaderEffectCreateLinearGradient` for `gradient` over a
/// `width x height` px box; `None` without a gradient.
pub(crate) fn shader_for_gradient(
    gradient: Option<&LinearGradient>,
    width: f32,
    height: f32,
    density: f32,
) -> Option<*mut OH_Drawing_ShaderEffect> {
    let gradient = gradient?;
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let (colors, stops) = shader_stops(gradient);
    let (sx, sy) = gradient.start_point(width as f64 * density as f64, height as f64 * density as f64);
    let (ex, ey) = gradient.end_point(width as f64 * density as f64, height as f64 * density as f64);
    // SAFETY: points are created and destroyed here; arrays are live.
    unsafe {
        let start = OH_Drawing_PointCreate(sx as f32, sy as f32);
        let end = OH_Drawing_PointCreate(ex as f32, ey as f32);
        let shader =
            OH_Drawing_ShaderEffectCreateLinearGradient(start, end, colors.as_ptr(), stops.as_ptr(), colors.len() as u32, OH_Drawing_TileMode_CLAMP);
        OH_Drawing_PointDestroy(start);
        OH_Drawing_PointDestroy(end);
        (!shader.is_null()).then_some(shader)
    }
}

/// The main thread text line cache pointer (`OH_Drawing_Array *`):
/// only ever touched on the main thread.
struct TextLines(*mut OH_Drawing_Array);

unsafe impl Send for TextLines {}
unsafe impl Sync for TextLines {}

/// `KRImageDrawRecord`.
#[derive(Clone, Debug, PartialEq)]
pub struct KRImageDrawRecord {
    /// Placeholder index inside the typography.
    pub placeholder_index: i32,
    /// Normalised addressable URI.
    pub src_uri: String,
    pub width_vp: f32,
    pub height_vp: f32,
}

pub(crate) type ImageLoadedCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub(crate) struct ShadowState {
    pub text_content: Vec<u16>,
    /// `props_`: an object keyed by prop name.
    pub props: Json,
    /// `values_`.
    pub values: Vec<Json>,
    /// `text_lines_` cache (main thread).
    text_lines: TextLines,
    pub did_exceed_max_lines: bool,
    pub main_thread_typography: Option<TypographyHandle>,
    pub context_thread_typography: Option<TypographyHandle>,
    pub context_thread_draw_offset_x: f32,
    pub context_thread_draw_offset_y: f32,
    pub main_thread_draw_offset_x: f32,
    pub main_thread_draw_offset_y: f32,
    pub context_thread_text_align: u32,
    pub main_thread_text_align: u32,
    pub context_measure_size: (f64, f64),
    pub main_measure_size: (f64, f64),
    pub placeholder_index_map: HashMap<i32, i32>,
    pub span_offsets: Vec<(i32, i32, i32)>,
    pub paragraph: Option<Arc<KRParagraph>>,
    pub text_linear_gradient: Option<Arc<LinearGradient>>,
    pub image_draw_records: Vec<KRImageDrawRecord>,
    pub active_long_press_span_index: i32,
    /// `KRGradientRichTextShadow::calculate_width_ / _height_`.
    pub calculate_size: (f64, f64),
}

impl Default for ShadowState {
    fn default() -> Self {
        ShadowState {
            text_content: Vec::new(),
            props: Json::object(),
            values: Vec::new(),
            text_lines: TextLines(std::ptr::null_mut()),
            did_exceed_max_lines: false,
            main_thread_typography: None,
            context_thread_typography: None,
            context_thread_draw_offset_x: 0.0,
            context_thread_draw_offset_y: 0.0,
            main_thread_draw_offset_x: 0.0,
            main_thread_draw_offset_y: 0.0,
            context_thread_text_align: OH_Drawing_TextAlign_TEXT_ALIGN_LEFT,
            main_thread_text_align: OH_Drawing_TextAlign_TEXT_ALIGN_LEFT,
            context_measure_size: (0.0, 0.0),
            main_measure_size: (0.0, 0.0),
            placeholder_index_map: HashMap::new(),
            span_offsets: Vec::new(),
            paragraph: None,
            text_linear_gradient: None,
            image_draw_records: Vec::new(),
            active_long_press_span_index: -1,
            calculate_size: (0.0, 0.0),
        }
    }
}

/// Which C++ class the shadow behaves as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowVariant {
    /// `KRRichTextShadow`.
    Plain,
    /// `KRGradientRichTextShadow`.
    Gradient,
}

/// `KRRichTextShadow` (and, with [`ShadowVariant::Gradient`],
/// `KRGradientRichTextShadow`).
pub struct KRRichTextShadow {
    variant: ShadowVariant,
    root: Mutex<Option<RootPtr>>,
    state: Mutex<ShadowState>,
    image_loaded_callback: Mutex<Option<ImageLoadedCallback>>,
    self_weak: OnceLock<Weak<KRRichTextShadow>>,
}

impl KRRichTextShadow {
    /// A fresh shadow; use [`KRRichTextShadow::create`] to wire the weak
    /// self reference the image prefetch callbacks need.
    pub fn new(variant: ShadowVariant) -> KRRichTextShadow {
        KRRichTextShadow {
            variant,
            root: Mutex::new(None),
            state: Mutex::new(ShadowState::default()),
            image_loaded_callback: Mutex::new(None),
            self_weak: OnceLock::new(),
        }
    }

    /// `std::make_shared<KRRichTextShadow>()`.
    pub fn create() -> Arc<KRRichTextShadow> {
        Self::create_variant(ShadowVariant::Plain)
    }

    /// `std::make_shared<KRGradientRichTextShadow>()`.
    pub fn create_gradient() -> Arc<KRRichTextShadow> {
        Self::create_variant(ShadowVariant::Gradient)
    }

    fn create_variant(variant: ShadowVariant) -> Arc<KRRichTextShadow> {
        let shadow = Arc::new(KRRichTextShadow::new(variant));
        let _ = shadow.self_weak.set(Arc::downgrade(&shadow));
        shadow
    }

    /// `dynamic_pointer_cast<KRRichTextShadow>`.
    pub fn of(shadow: &Arc<dyn Shadow>) -> Option<&KRRichTextShadow> {
        let any: &dyn std::any::Any = shadow.as_ref();
        any.downcast_ref::<KRRichTextShadow>()
    }

    /// The `Arc` owning this shadow (set by `create_variant`).
    pub fn strong(&self) -> Option<Arc<KRRichTextShadow>> {
        self.self_weak.get()?.upgrade()
    }

    pub fn variant(&self) -> ShadowVariant {
        self.variant
    }

    fn root(&self) -> Option<RootPtr> {
        self.root.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ShadowState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ---- accessors used by the view (main thread) ----

    /// `MainThreadTypography()`: the raw pointer. Prefer
    /// [`Self::main_thread_typography_handle`], which keeps it alive.
    pub fn main_thread_typography(&self) -> *mut OH_Drawing_Typography {
        self.lock()
            .main_thread_typography
            .as_ref()
            .map_or(std::ptr::null_mut(), |t| t.0)
    }

    /// `MainThreadTypographyHandle()`.
    pub fn main_thread_typography_handle(&self) -> Option<TypographyHandle> {
        self.lock().main_thread_typography.clone()
    }

    pub fn draw_offset_y(&self) -> f32 {
        self.lock().main_thread_draw_offset_y
    }

    pub fn draw_offset_x(&self) -> f32 {
        self.lock().main_thread_draw_offset_x
    }

    pub fn text_align(&self) -> u32 {
        self.lock().main_thread_text_align
    }

    /// `ResetTextAlign`.
    pub fn reset_text_align(&self) {
        self.lock().main_thread_text_align = OH_Drawing_TextAlign_TEXT_ALIGN_LEFT;
    }

    /// `GetTextContent()`.
    pub fn text_content(&self) -> Vec<u16> {
        self.lock().text_content.clone()
    }

    /// `MainMeasureSize()`.
    pub fn main_measure_size(&self) -> (f64, f64) {
        self.lock().main_measure_size
    }

    pub fn did_exceed_max_lines(&self) -> bool {
        self.lock().did_exceed_max_lines
    }

    pub fn span_offsets(&self) -> Vec<(i32, i32, i32)> {
        self.lock().span_offsets.clone()
    }

    /// `GetImageDrawRecords()`.
    pub fn image_draw_records(&self) -> Vec<KRImageDrawRecord> {
        self.lock().image_draw_records.clone()
    }

    /// `HasImageSpans()`.
    pub fn has_image_spans(&self) -> bool {
        !self.lock().image_draw_records.is_empty()
    }

    /// `StyledStringEnabled()`: image spans force the V1 draw path.
    pub fn styled_string_enabled(&self) -> bool {
        if self.has_image_spans() {
            return false;
        }
        KR_TEXT_RENDER_V2_ENABLED
    }

    /// `SetImageLoadedCallback(cb)`.
    pub fn set_image_loaded_callback(&self, cb: Option<ImageLoadedCallback>) {
        *self.image_loaded_callback.lock().unwrap_or_else(|p| p.into_inner()) = cb;
    }

    fn fire_image_loaded(&self, uri: &str) {
        let cb = self
            .image_loaded_callback
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        // Outside the lock: the view callback may call back into the shadow.
        if let Some(cb) = cb {
            cb(uri);
        }
    }

    /// `GetParagraph()`.
    pub fn paragraph(&self) -> Option<Arc<KRParagraph>> {
        self.lock().paragraph.clone()
    }

    /// `GetTextLines()`: the cached `OH_Drawing_TypographyGetTextLines`
    /// array of the main thread typography (main thread).
    pub fn text_lines(&self) -> *mut OH_Drawing_Array {
        let Some(get_lines) = oh_drawing_typography_get_text_lines() else {
            return std::ptr::null_mut();
        };
        let mut state = self.lock();
        if state.text_lines.0.is_null() {
            let Some(typo) = state.main_thread_typography.clone() else {
                return std::ptr::null_mut();
            };
            // SAFETY: the handle keeps the typography alive for the call.
            state.text_lines = TextLines(unsafe { get_lines(typo.0) });
        }
        state.text_lines.0
    }

    /// `DestroyCachedTextLines()`.
    fn destroy_cached_text_lines(state: &mut ShadowState) {
        if !state.text_lines.0.is_null() {
            if let Some(destroy) = oh_drawing_destroy_text_lines() {
                // SAFETY: the array was produced by `GetTextLines`.
                unsafe { destroy(state.text_lines.0) };
            }
            state.text_lines = TextLines(std::ptr::null_mut());
        }
    }

    // ---- measurement (context thread) ----

    /// `CalculateRenderViewSizeWithStyledString`: measures through a
    /// `KRParagraph` (`ARKUI_NODE_TEXT` path).
    fn calculate_styled_locked(&self, state: &mut ShadowState, constraint_width: f64, _constraint_height: f64) -> (f64, f64) {
        let Some(root) = self.root() else {
            return (0.0, 0.0);
        };
        let (font_size_scale, font_weight_scale) =
            (cpp_font_size_scale(&root), cpp_font_weight_scale(&root));
        state.span_offsets.clear();
        state.placeholder_index_map.clear();
        let mut spans = state.values.clone();
        if spans.is_empty() {
            spans.push(state.props.clone());
        }
        let res_mgr = self.root().map_or(std::ptr::null_mut(), super::root_native_resource_manager);
        let mut paragraph = KRParagraph::new(
            spans,
            state.props.clone(),
            font_size_scale,
            font_weight_scale,
            node::dpi(),
            res_mgr,
            state.text_linear_gradient.clone(),
        );
        let size = paragraph.measure(constraint_width as f32);
        state.paragraph = Some(Arc::new(paragraph));
        (size.0 as f64, size.1 as f64)
    }

    /// `CalculateRenderViewSizeWithStyledString` (public form).
    pub fn calculate_render_view_size_with_styled_string(&self, constraint_width: f64, constraint_height: f64) -> (f64, f64) {
        let mut state = self.lock();
        self.calculate_styled_locked(&mut state, constraint_width, constraint_height)
    }

    /// `BuildTextTypography` (context thread).
    #[allow(clippy::explicit_counter_loop)]
    fn build_text_typography(
        &self,
        state: &mut ShadowState,
        constraint_width: f64,
        constraint_height: f64,
    ) -> Option<TypographyHandle> {
        let root = self.root()?;
        let (font_size_scale, font_weight_scale) =
            (cpp_font_size_scale(&root), cpp_font_weight_scale(&root));
        let dpi = node::dpi() as f64;
        state.span_offsets.clear();
        state.placeholder_index_map.clear();
        state.image_draw_records.clear();
        let mut spans = state.values.clone();
        if spans.is_empty() {
            spans.push(state.props.clone());
        }
        spans = self.expand_post_processor_spans(state, spans);
        let props = state.props.clone();
        let props_ref = props.as_ref();
        let mut number_of_lines = kr_core::value::to_int(props_ref.get("numberOfLines"));
        let line_break_mode_str = to_string(props_ref.get("lineBreakMode"));
        let line_break_mode = convert_to_text_break_mode(&line_break_mode_str);
        if number_of_lines == 0 {
            number_of_lines = 10000;
        }
        let mut typo_style: *mut OH_Drawing_TypographyStyle = std::ptr::null_mut();
        let mut handler: *mut OH_Drawing_TypographyCreate = std::ptr::null_mut();
        let mut is_first = true;
        let mut span_index: i32 = 0;
        let mut placeholder_count: i32 = 0;
        let mut text_align: u32 = OH_Drawing_TextAlign_TEXT_ALIGN_LEFT;
        let mut char_offset: i32 = 0;
        let mut text_content: Vec<u16> = Vec::new();
        for raw_span in &spans {
            let span = raw_span.as_ref().parsed().unwrap_or_else(|| raw_span.clone());
            let span_ref = Some(span.as_ref());
            let font_size = {
                let fs = to_float(get_value("fontSize", span_ref, Some(props_ref)));
                (if fs == 0.0 { 15.0 } else { fs }) * dpi as f32 * font_size_scale
            };
            let mut text_val = get_value("value", span_ref, None);
            if is_empty_text_box(text_val) {
                text_val = get_value("text", span_ref, None);
            }
            let font_weight = convert_font_weight(
                kr_core::value::to_int(get_value("fontWeight", span_ref, Some(props_ref))),
                font_weight_scale,
            );
            let color_str = to_string(get_value("color", span_ref, Some(props_ref)));
            let background_color_str = to_string(get_value("backgroundColor", span_ref, None));
            let background_image = to_string(get_value("backgroundImage", span_ref, Some(props_ref)));
            let mut color_shader_effect: *mut OH_Drawing_ShaderEffect = std::ptr::null_mut();
            let mut linear_gradient = LinearGradient::new();
            let has_background_image = linear_gradient.parse_from_css_linear_gradient(&background_image);
            let font_family = to_string(get_value("fontFamily", span_ref, Some(props_ref)));
            let color = if color_str.is_empty() { 0xff000000 } else { convert_to_hex_color(&color_str) };
            let background_color = if background_color_str.is_empty() {
                0x00000000
            } else {
                convert_to_hex_color(&background_color_str)
            };
            let mut line_height = to_float(get_value("lineHeight", span_ref, Some(props_ref))) / (font_size / dpi as f32);
            let line_spacing = to_float(get_value("lineSpacing", span_ref, Some(props_ref))) / (font_size / dpi as f32);
            let span_text_align = convert_to_text_align(&to_string(get_value("textAlign", span_ref, Some(props_ref))));
            let text_decoration = convert_to_text_decoration(&to_string(get_value(
                "textDecoration",
                span_ref,
                Some(props_ref),
            )));
            let font_style = convert_to_font_style(&to_string(get_value("fontStyle", span_ref, Some(props_ref))));
            let letter_spacing = kr_core::value::to_double(get_value("letterSpacing", span_ref, Some(props_ref)));
            let text_shadow_str = to_string(get_value("textShadow", span_ref, Some(props_ref)));
            let stroke_width = to_float(get_value("strokeWidth", span_ref, Some(props_ref)));
            let stroke_color_str = to_string(get_value("strokeColor", span_ref, Some(props_ref)));
            let placeholder_width = kr_core::value::to_double(get_value("placeholderWidth", span_ref, None));
            let placeholder_height = kr_core::value::to_double(get_value("placeholderHeight", span_ref, None));
            let image_src = to_string(get_value(INTERNAL_IMAGE_SRC_KEY, span_ref, None));

            // SAFETY: every drawing object below is created in this
            // iteration and destroyed at its end; the handler / style live
            // until `OH_Drawing_CreateTypography`.
            unsafe {
                let txt_style = OH_Drawing_CreateTextStyle();
                let text_foreground_brush = OH_Drawing_BrushCreate();
                let mut text_background_brush: *mut OH_Drawing_Brush = std::ptr::null_mut();
                OH_Drawing_SetTextStyleColor(txt_style, color);
                if !background_color_str.is_empty() && background_color != 0x00000000 {
                    text_background_brush = OH_Drawing_BrushCreate();
                    OH_Drawing_BrushSetColor(text_background_brush, background_color);
                    OH_Drawing_SetTextStyleBackgroundBrush(txt_style, text_background_brush);
                }
                add_text_style_shadows_and_stroke(txt_style, &text_shadow_str, &stroke_color_str, stroke_width);

                if has_background_image {
                    let (colors, stops) = shader_stops(&linear_gradient);
                    // Estimate the text box first.
                    let calculate_size = self.calculate_styled_locked(state, constraint_width, constraint_height);
                    let (sx, sy) =
                        linear_gradient.start_point(calculate_size.0 * dpi, calculate_size.1 * dpi);
                    let (ex, ey) = linear_gradient.end_point(calculate_size.0 * dpi, calculate_size.1 * dpi);
                    let start_pt = OH_Drawing_PointCreate(sx as f32, sy as f32);
                    let end_pt = OH_Drawing_PointCreate(ex as f32, ey as f32);
                    color_shader_effect = OH_Drawing_ShaderEffectCreateLinearGradient(
                        start_pt,
                        end_pt,
                        colors.as_ptr(),
                        stops.as_ptr(),
                        colors.len() as u32,
                        OH_Drawing_TileMode_CLAMP,
                    );
                    OH_Drawing_PointDestroy(start_pt);
                    OH_Drawing_PointDestroy(end_pt);
                }
                if has_background_image {
                    OH_Drawing_BrushSetShaderEffect(text_foreground_brush, color_shader_effect);
                } else {
                    OH_Drawing_BrushSetColor(text_foreground_brush, color);
                }
                OH_Drawing_SetTextStyleForegroundBrush(txt_style, text_foreground_brush);
                OH_Drawing_SetTextStyleFontSize(txt_style, font_size as f64);
                OH_Drawing_SetTextStyleFontWeight(txt_style, font_weight);
                OH_Drawing_SetTextStyleBaseLine(txt_style, OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC as c_int);
                OH_Drawing_SetTextStyleDecoration(txt_style, text_decoration as c_int);
                OH_Drawing_SetTextStyleFontStyle(txt_style, font_style);
                if letter_spacing > 0.0 {
                    OH_Drawing_SetTextStyleLetterSpacing(txt_style, letter_spacing * dpi);
                }
                if line_spacing > 0.0 {
                    OH_Drawing_SetTextStyleFontHeight(txt_style, (line_spacing + line_height.max(1.0)) as f64);
                } else if line_height > 0.0 {
                    line_height = line_height.max(1.0);
                    OH_Drawing_SetTextStyleFontHeight(txt_style, line_height as f64);
                    // Work around for systems without
                    // `OH_Drawing_SetTypographyVerticalAlignment`: the cai
                    // system draws with an offset, so centre by hand.
                    if weak_set_typography_vertical_alignment().is_none() {
                        state.context_thread_draw_offset_y = (font_size * line_height - font_size) / 4.0;
                    }
                }
                if !font_family.is_empty() {
                    let family = CString::new(font_family.as_str()).unwrap_or_default();
                    let families = [family.as_ptr()];
                    OH_Drawing_SetTextStyleFontFamilies(txt_style, 1, families.as_ptr() as *mut *const c_char);
                    load_custom_font(&font_family, self.root().map_or(std::ptr::null_mut(), super::root_native_resource_manager));
                }

                if typo_style.is_null() {
                    typo_style = OH_Drawing_CreateTypographyStyle();
                    OH_Drawing_SetTypographyTextMaxLines(typo_style, number_of_lines as c_int);
                    OH_Drawing_SetTypographyTextDirection(
                        typo_style,
                        OH_Drawing_TextDirection_TEXT_DIRECTION_LTR as c_int,
                    );
                    OH_Drawing_SetTypographyTextAlign(typo_style, span_text_align as c_int);
                    text_align = span_text_align;
                    OH_Drawing_SetTypographyTextEllipsisModal(typo_style, line_break_mode as c_int);
                    let ellipsis: &std::ffi::CStr = if line_break_mode_str == "clip" { c"" } else { c"…" };
                    OH_Drawing_SetTypographyTextEllipsis(typo_style, ellipsis.as_ptr());
                    let work_break = if number_of_lines == 1 {
                        OH_Drawing_WordBreakType_WORD_BREAK_TYPE_BREAK_ALL
                    } else {
                        OH_Drawing_WordBreakType_WORD_BREAK_TYPE_BREAK_WORD
                    };
                    OH_Drawing_SetTypographyTextWordBreakType(typo_style, work_break as c_int);
                    if line_spacing != 0.0 {
                        // Drawing's own spacing scale still leaves space
                        // around the paragraph; use font height and drop
                        // the first / last line spacing instead.
                        OH_Drawing_TypographyTextSetHeightBehavior(
                            typo_style,
                            OH_Drawing_TextHeightBehavior_TEXT_HEIGHT_DISABLE_ALL,
                        );
                    }
                    if let Some(set) = weak_set_typography_vertical_alignment() {
                        set(
                            typo_style,
                            OH_Drawing_TextVerticalAlignment_TEXT_VERTICAL_ALIGNMENT_CENTER as c_int,
                        );
                    }
                    handler = create_typography_handler(typo_style);
                } else {
                    is_first = false;
                }
                // (quirk kept) the parsed `fontStyle` is overwritten.
                OH_Drawing_SetTextStyleFontStyle(txt_style, OH_Drawing_FontStyle_FONT_STYLE_NORMAL as c_int);
                if !is_first {
                    OH_Drawing_TypographyHandlerPopTextStyle(handler);
                }
                // `KRGradientRichTextShadow::DidBuildTextStyle`: a whole-text
                // gradient from the `backgroundImage` prop.
                self.did_build_text_style(state, txt_style, dpi);
                OH_Drawing_TypographyHandlerPushTextStyle(handler, txt_style);

                if placeholder_width != 0.0 {
                    let mut inline_view = OH_Drawing_PlaceholderSpan {
                        width: placeholder_width * dpi,
                        height: placeholder_height * dpi,
                        alignment: OH_Drawing_PlaceholderVerticalAlignment_ALIGNMENT_CENTER_OF_ROW_BOX,
                        baseline: OH_Drawing_TextBaseline_TEXT_BASELINE_ALPHABETIC,
                        baselineOffset: 0.0,
                    };
                    OH_Drawing_TypographyHandlerAddPlaceholder(handler, &mut inline_view);
                    state.placeholder_index_map.insert(span_index, placeholder_count);
                    // Only image spans produced by the `richtext` post
                    // processor are drawn by the view; business `ImageSpan`s
                    // keep the parent `ImageView` path.
                    if !image_src.is_empty() {
                        state.image_draw_records.push(KRImageDrawRecord {
                            placeholder_index: placeholder_count,
                            src_uri: image_src.clone(),
                            width_vp: placeholder_width as f32,
                            height_vp: placeholder_height as f32,
                        });
                    }
                    placeholder_count += 1;
                    // Drawing counts a placeholder as one unit; the
                    // selection cache stores U+FFFC so indices line up.
                    text_content.push(0xFFFC);
                    char_offset += 1;
                } else {
                    add_typography_span_text(
                        handler,
                        text_val,
                        &mut text_content,
                        &mut char_offset,
                        span_index,
                        &mut state.span_offsets,
                    );
                }
                OH_Drawing_DestroyTextStyle(txt_style);
                OH_Drawing_BrushDestroy(text_foreground_brush);
                if !text_background_brush.is_null() {
                    OH_Drawing_BrushDestroy(text_background_brush);
                }
                if !color_shader_effect.is_null() {
                    destroy_shader_effect(color_shader_effect);
                }
            }
            span_index += 1;
        }
        // SAFETY: `handler` is live (or null).
        let Some(typography) = make_typography_handle(unsafe { OH_Drawing_CreateTypography(handler) }) else {
            if !handler.is_null() {
                // SAFETY: created above.
                unsafe { OH_Drawing_DestroyTypographyHandler(handler) };
            }
            if !typo_style.is_null() {
                // SAFETY: created above.
                unsafe { OH_Drawing_DestroyTypographyStyle(typo_style) };
            }
            return None;
        };
        let typography_raw = typography.0;
        let mut constraint_width = constraint_width;
        if constraint_width == 0.0 {
            constraint_width = 10000000.0; // unlimited
        }
        // headIndent: first element indents the first line, 0 the rest.
        let head_indent = to_float(props_ref.get("headIndent"));
        let max_width = constraint_width * dpi;
        // SAFETY: layout / queries on the live typography.
        unsafe {
            if head_indent > 0.0 {
                let indents = [head_indent * dpi as f32, 0.0f32];
                OH_Drawing_TypographySetIndents(typography_raw, 2, indents.as_ptr());
            }
            OH_Drawing_TypographyLayout(typography_raw, max_width);
            state.did_exceed_max_lines = OH_Drawing_TypographyDidExceedMaxLines(typography_raw);
            let height = OH_Drawing_TypographyGetHeight(typography_raw).ceil();
            let output_measure_height = height / dpi;
            let longest_line_width = OH_Drawing_TypographyGetLongestLine(typography_raw)
                .ceil()
                .clamp(0.0, max_width);
            state.context_thread_text_align = text_align;
            let output_measure_width = longest_line_width / dpi;
            if cfg!(debug_assertions) && output_measure_width < 0.01 {
                kr_ffi::kr_log_error!(
                    "Measure size:{}, {}, in shadow view",
                    output_measure_width,
                    output_measure_height
                );
            }
            state.context_measure_size = (output_measure_width, output_measure_height);
            OH_Drawing_DestroyTypographyHandler(handler);
            OH_Drawing_DestroyTypographyStyle(typo_style);
        }
        state.text_content = text_content;
        Some(typography)
    }

    /// `DidBuildTextStyle(textStyle, dpi)` virtual: the gradient variant
    /// paints the whole text with the `backgroundImage` gradient.
    fn did_build_text_style(&self, state: &ShadowState, txt_style: *mut OH_Drawing_TextStyle, dpi: f64) {
        if self.variant != ShadowVariant::Gradient {
            return;
        }
        let (cw, ch) = state.calculate_size;
        let Some(gradient) = state.text_linear_gradient.as_deref() else { return };
        if cw == 0.0 || ch == 0.0 {
            return;
        }
        let Some(shader) = shader_for_gradient(Some(gradient), cw as f32, ch as f32, dpi as f32) else {
            return;
        };
        // SAFETY: brush / shader created here; the brush is destroyed after
        // the style copied it, the shader after the brush used it.
        unsafe {
            let brush = OH_Drawing_BrushCreate();
            OH_Drawing_BrushSetAntiAlias(brush, true);
            OH_Drawing_BrushSetShaderEffect(brush, shader);
            OH_Drawing_SetTextStyleForegroundBrush(txt_style, brush);
            OH_Drawing_BrushDestroy(brush);
        }
        destroy_shader_effect(shader);
    }

    /// Post processor pass: `textPostProcessor` prop -> run the registered
    /// adapter on every plain text span and replace it by the returned
    /// text / image segments.
    fn expand_post_processor_spans(&self, state: &ShadowState, spans: Vec<Json>) -> Vec<Json> {
        let processor_name = to_string(state.props.as_ref().get("textPostProcessor"));
        if processor_name.is_empty() {
            return spans;
        }
        let props_ref = state.props.as_ref();
        let mut expanded = Vec::with_capacity(spans.len());
        for raw_span in spans {
            let span = raw_span.as_ref().parsed().unwrap_or_else(|| raw_span.clone());
            let span_ref = Some(span.as_ref());
            let declared_ph_w = kr_core::value::to_double(get_value("placeholderWidth", span_ref, None));
            let already_image_src = to_string(get_value(INTERNAL_IMAGE_SRC_KEY, span_ref, None));
            if declared_ph_w != 0.0 || !already_image_src.is_empty() {
                expanded.push(span);
                continue;
            }
            let mut raw_text = to_string(get_value("value", span_ref, None));
            if raw_text.is_empty() {
                raw_text = to_string(get_value("text", span_ref, None));
            }
            if raw_text.is_empty() {
                expanded.push(span);
                continue;
            }
            let Some(segs) = super::run_text_post_processor(&processor_name, &raw_text) else {
                expanded.push(span);
                continue;
            };
            for seg in segs {
                let new_map = match seg.ty {
                    super::TextPostProcessSpanType::Text => {
                        let mut m = super::object_without(
                            &span,
                            &["placeholderWidth", "placeholderHeight", INTERNAL_IMAGE_SRC_KEY],
                        );
                        m.object_put("value", &Json::string_utf16(&super::utf16(&seg.text_or_src)));
                        m.object_put("text", &Json::string_utf16(&super::utf16(&seg.text_or_src)));
                        m
                    }
                    super::TextPostProcessSpanType::Image => {
                        // Sizes are vp (like `ImageSpan` / `TextEditor`);
                        // a missing size falls back to the font size.
                        let mut w = if seg.width > 0.0 { seg.width } else { 0.0 };
                        let mut h = if seg.height > 0.0 { seg.height } else if w > 0.0 { w } else { 0.0 };
                        if w <= 0.0 {
                            let mut fs_vp = to_float(get_value("fontSize", span_ref, Some(props_ref)));
                            if fs_vp <= 0.0 {
                                fs_vp = 16.0;
                            }
                            w = fs_vp;
                            h = fs_vp;
                        }
                        let mut m = span.clone();
                        m.object_put("value", &Json::string_utf16(&[]));
                        m.object_put("text", &Json::string_utf16(&[]));
                        m.object_put("placeholderWidth", &Json::double(w as f64));
                        m.object_put("placeholderHeight", &Json::double(h as f64));
                        m.object_put(
                            INTERNAL_IMAGE_SRC_KEY,
                            &Json::string_utf16(&super::utf16(&seg.text_or_src)),
                        );
                        m
                    }
                };
                expanded.push(new_map);
            }
        }
        expanded
    }

    /// `ReleaseLastTypography`.
    fn release_last_typography(&self, state: &mut ShadowState) {
        state.context_thread_typography = None;
        state.context_thread_draw_offset_y = 0.0;
        state.context_thread_draw_offset_x = 0.0;
        state.context_thread_text_align = OH_Drawing_TextAlign_TEXT_ALIGN_LEFT;
        state.context_measure_size = (0.0, 0.0);
    }

    /// `TriggerImagePrefetchIfNeed`: pre-decode every image span; the
    /// loaded callback (main thread) tells the view to redraw.
    fn trigger_image_prefetch_if_need(&self) {
        let records = self.image_draw_records();
        if records.is_empty() {
            return;
        }
        let Some(weak) = self.self_weak.get().cloned() else { return };
        for rec in records {
            if rec.src_uri.is_empty() {
                continue;
            }
            let weak = weak.clone();
            KRCustomEmojiPixmapCache::instance().prefetch(
                &rec.src_uri,
                Some(Arc::new(move |uri: &str| {
                    // The shadow may be gone: a dangling access is skipped.
                    if let Some(strong) = weak.upgrade() {
                        strong.fire_image_loaded(uri);
                    }
                })),
            );
        }
    }

    // ---- span hit testing ----

    /// `SpanRect(spanIndex)`: `"x y w h"` in vp (rounded).
    pub fn span_rect(&self, span_index: i32) -> Json {
        let state = self.lock();
        let dpi = node::dpi() as f64;
        let (x, y, w, h) = if let Some(paragraph) = state.paragraph.as_ref() {
            let (x, y, w, h) = paragraph.span_rect(span_index);
            (x as f64, y as f64, w as f64, h as f64)
        } else if let Some(&placeholder_index) = state.placeholder_index_map.get(&span_index) {
            // A strong copy for this call stack: a concurrent release on
            // another thread cannot free the typography under us.
            let Some(typo) = state.context_thread_typography.clone() else {
                return Json::string_utf16(&super::utf16("0 0 0 0"));
            };
            // SAFETY: `typo` is alive; the text box array is destroyed here.
            unsafe {
                let rects = OH_Drawing_TypographyGetRectsForPlaceholders(typo.0);
                let left = OH_Drawing_GetLeftFromTextBox(rects, placeholder_index);
                let top = OH_Drawing_GetTopFromTextBox(rects, placeholder_index);
                let right = OH_Drawing_GetRightFromTextBox(rects, placeholder_index);
                let bottom = OH_Drawing_GetBottomFromTextBox(rects, placeholder_index);
                OH_Drawing_TypographyDestroyTextBox(rects);
                (left as f64, top as f64, (right - left) as f64, (bottom - top) as f64)
            }
        } else {
            return Json::string_utf16(&super::utf16("0 0 0 0"));
        };
        // `%.2f` has parsing problems upstream, so the values are rounded.
        Json::string_utf16(&super::utf16(&format!(
            "{:.0} {:.0} {:.0} {:.0}",
            x / dpi,
            y / dpi,
            w / dpi,
            h / dpi
        )))
    }

    /// `SpanIndexAt(spanX, spanY)` (vp).
    pub fn span_index_at(&self, span_x: f32, span_y: f32) -> i32 {
        let state = self.lock();
        if let Some(paragraph) = state.paragraph.as_ref() {
            return paragraph.span_index_at(span_x, span_y);
        }
        let Some(typo) = state.main_thread_typography.clone() else { return -1 };
        let dpi = node::dpi();
        for &(_, begin, end) in &state.span_offsets {
            // SAFETY: `typo` alive; the text box array is destroyed here.
            let hit = unsafe {
                let bbox = OH_Drawing_TypographyGetRectsForRange(
                    typo.0,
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
                return state
                    .span_offsets
                    .iter()
                    .find(|&&(_, b, e)| b == begin && e == end)
                    .map_or(-1, |&(s, _, _)| s);
            }
        }
        -1
    }

    /// `BuildEventParams(res)`: copies the point / state members and adds
    /// the span `index` under the touch.
    pub fn build_event_params(&self, res: &Json) -> Json {
        if !res.as_ref().is_object() {
            return res.clone();
        }
        let mut params = super::copy_params(res, &["x", "y", "pageX", "pageY", "state", "isCancel"]);
        let res_ref = res.as_ref();
        let x = to_float(res_ref.get("x"));
        if res_ref.get("x").is_some() && res_ref.get("y").is_some() {
            params.object_put("index", &Json::int(self.span_index_at(x, to_float(res_ref.get("y"))) as i64));
        }
        params
    }

    /// `BuildLongPressEventParams(res)`.
    pub fn build_long_press_event_params(&self, res: &Json) -> Json {
        let params_value = self.build_event_params(res);
        if !params_value.as_ref().is_object() {
            return params_value;
        }
        let mut params = super::copy_params(
            &params_value,
            &["x", "y", "pageX", "pageY", "state", "isCancel"],
        );
        params.object_put(
            "index",
            &Json::int(self.resolve_long_press_span_index(&params_value) as i64),
        );
        if self.is_long_press_terminal_state(&params_value) {
            self.clear_active_long_press_span_index();
        }
        params
    }

    /// `ResolveLongPressSpanIndex`: the span under the start point, kept
    /// for the following move / end events.
    pub fn resolve_long_press_span_index(&self, params: &Json) -> i32 {
        let params_ref = params.as_ref();
        if to_string(params_ref.get("state")) == "start" {
            let x = params_ref.get("x");
            let y = params_ref.get("y");
            let span_index = match (x, y) {
                (Some(x), Some(y)) => self.span_index_at(to_float(Some(x)), to_float(Some(y))),
                _ => -1,
            };
            self.lock().active_long_press_span_index = span_index;
            return span_index;
        }
        self.lock().active_long_press_span_index
    }

    /// `IsLongPressTerminalState`.
    fn is_long_press_terminal_state(&self, params: &Json) -> bool {
        let params_ref = params.as_ref();
        if params_ref.get("isCancel").is_some_and(|v| v.to_bool(false)) {
            return true;
        }
        to_string(params_ref.get("state")) == "end"
    }

    /// `ClearActiveLongPressSpanIndex`.
    pub fn clear_active_long_press_span_index(&self) {
        self.lock().active_long_press_span_index = -1;
    }
}

/// `OH_Drawing_ShaderEffectDestroy` has known crashes on API 13 / 17
/// (`ColorFilter::Serialize`), works from 19: skip below.
fn destroy_shader_effect(shader: *mut OH_Drawing_ShaderEffect) {
    if sdk_api_version() >= SHADER_EFFECT_DESTROY_API_LEVEL {
        // SAFETY: `shader` was created by the shader factory.
        unsafe { OH_Drawing_ShaderEffectDestroy(shader) };
    }
}

/// `AddTypographySpanText`: feed the span text (UTF-16 when the system
/// accepts it, UTF-8 otherwise) and record its `[begin, end)` range.
fn add_typography_span_text(
    handler: *mut OH_Drawing_TypographyCreate,
    text_val: Option<JsonRef<'_>>,
    text_content: &mut Vec<u16>,
    char_offset: &mut i32,
    span_index: i32,
    span_offsets: &mut Vec<(i32, i32, i32)>,
) {
    let u16 = text_val.and_then(|v| v.as_utf16()).map(<[u16]>::to_vec);
    let text = to_string(text_val);
    if let (Some(add_encoded), Some(units)) = (oh_drawing_typography_handler_add_encoded_text(), u16.as_ref()) {
        if can_add_encoded_text() {
            // SAFETY: `handler` live; `units` is live for the call.
            unsafe {
                add_encoded(
                    handler,
                    units.as_ptr() as *const c_void,
                    units.len() * std::mem::size_of::<u16>(),
                    OH_Drawing_TextEncoding_TEXT_ENCODING_UTF16 as c_int,
                );
            }
            let units_n = units.len() as i32;
            span_offsets.push((span_index, *char_offset, *char_offset + units_n));
            text_content.extend_from_slice(units);
            *char_offset += units_n;
            return;
        }
    }
    let text_c = CString::new(text.as_str()).unwrap_or_default();
    // SAFETY: `handler` live; `text_c` is live for the call.
    unsafe { OH_Drawing_TypographyHandlerAddText(handler, text_c.as_ptr()) };
    if let Some(units) = u16 {
        let units_n = units.len() as i32;
        text_content.extend_from_slice(&units);
        span_offsets.push((span_index, *char_offset, *char_offset + units_n));
        *char_offset += units_n;
        return;
    }
    let str16 = super::utf16(&text);
    let code_point_count = str16.len() as i32;
    text_content.extend_from_slice(&str16);
    span_offsets.push((span_index, *char_offset, *char_offset + code_point_count));
    *char_offset += code_point_count;
}

impl Shadow for KRRichTextShadow {
    fn set_root_view(&self, root: RootPtr) {
        *self.root.lock().unwrap_or_else(|p| p.into_inner()) = Some(root);
    }

    /// `SetProp`: `values` is the span array, everything else a prop
    /// (`KRGradientRichTextShadow`: `backgroundImage` becomes the text
    /// gradient).
    fn set_prop(&self, key: &str, value: Arg<'_>) {
        if self.variant == ShadowVariant::Gradient && key == "backgroundImage" {
            let mut gradient = LinearGradient::new();
            let parsed = gradient.parse_from_css_linear_gradient(&to_string(value));
            let mut state = self.lock();
            state.text_linear_gradient = parsed.then(|| Arc::new(gradient));
            return;
        }
        let value = value.map(|v| v.retain());
        let mut state = self.lock();
        if key == "values" {
            // `KRRenderValue::toArray()`: a JSON text is parsed first.
            let parsed = value.as_ref().and_then(|v| v.as_ref().parsed());
            state.values = parsed
                .as_ref()
                .and_then(|v| v.as_ref().is_array().then_some(v))
                .map(|v| (0..v.as_ref().size()).filter_map(|i| v.as_ref().at(i).map(|j| j.retain())).collect())
                .unwrap_or_default();
            return;
        }
        let null = Json::null();
        state.props.object_put(key, value.as_ref().unwrap_or(&null));
    }

    /// `Call`: `spanRect(index)` and `isLineBreakMargin`.
    fn call(&self, method: &str, params: &str) -> Option<Json> {
        if method == "spanRect" {
            // `NewKRRenderValue(params)->toInt()`: the params are JSON text.
            let index = kr_core::value::to_int(Json::parse(params).ok().as_ref().map(|j| j.as_ref()));
            return Some(self.span_rect(index));
        }
        if method == "isLineBreakMargin" {
            let exceeded = self.did_exceed_max_lines() && oh_drawing_destroy_text_lines().is_some();
            return Some(Json::string_utf16(&super::utf16(if exceeded { "1" } else { "0" })));
        }
        None
    }

    /// `CalculateRenderViewSize`.
    fn calculate_render_view_size(&self, constraint_width: f64, constraint_height: f64) -> (f64, f64) {
        if self.variant == ShadowVariant::Gradient {
            // `KRGradientRichTextShadow`: measure, record the box, measure
            // again so `DidBuildTextStyle` can size the shader from it.
            self.lock().calculate_size = (0.0, 0.0);
            let size = self.measure(constraint_width, constraint_height);
            if self.lock().text_linear_gradient.is_none() {
                return size;
            }
            self.lock().calculate_size = size;
            let _ = self.measure(constraint_width, constraint_height);
            return size;
        }
        self.measure(constraint_width, constraint_height)
    }


    /// `TaskToMainQueueWhenWillSetShadowToView`: move the context thread
    /// typography, offsets, size and alignment to the main thread slots.
    fn task_when_will_set_shadow_to_view(&self) -> Option<Box<dyn FnOnce() + Send>> {
        let this = self.self_weak.get()?.upgrade()?;
        let (typography, offset_y, offset_x, measure_size, text_align) = {
            let state = self.lock();
            (
                state.context_thread_typography.clone(),
                state.context_thread_draw_offset_y,
                state.context_thread_draw_offset_x,
                state.context_measure_size,
                state.context_thread_text_align,
            )
        };
        Some(Box::new(move || {
            let mut state = this.lock();
            this.set_main_thread_typography_locked(&mut state, typography);
            state.main_thread_draw_offset_y = offset_y;
            state.main_thread_draw_offset_x = offset_x;
            state.main_thread_text_align = text_align;
            state.main_measure_size = measure_size;
        }))
    }

    fn will_destroy(&self) {
        let mut state = self.lock();
        Self::destroy_cached_text_lines(&mut state);
        state.main_thread_typography = None;
        state.context_thread_typography = None;
        drop(state);
        // The pixmap cache is process-wide and outlives the shadow.
        *self.image_loaded_callback.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl KRRichTextShadow {
    /// The `KRRichTextShadow::CalculateRenderViewSize` body.
    pub(crate) fn measure(&self, constraint_width: f64, constraint_height: f64) -> (f64, f64) {
        if self.styled_string_enabled() {
            return self.calculate_render_view_size_with_styled_string(constraint_width, constraint_height);
        }
        {
            let mut state = self.lock();
            state.paragraph = None;
            self.release_last_typography(&mut state);
            state.context_thread_typography = self.build_text_typography(&mut state, constraint_width, constraint_height);
        }
        // Prefetch outside the state lock: the decode callback may run
        // inline on the main thread and reach back into this shadow.
        self.trigger_image_prefetch_if_need();
        self.lock().context_measure_size
    }

    fn set_main_thread_typography_locked(&self, state: &mut ShadowState, typography: Option<TypographyHandle>) {
        if state.main_thread_typography.as_ref().map(Arc::as_ptr) == typography.as_ref().map(Arc::as_ptr) {
            return;
        }
        state.main_thread_typography = typography;
        Self::destroy_cached_text_lines(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shadow() -> Arc<KRRichTextShadow> {
        KRRichTextShadow::create()
    }

    #[test]
    fn props_and_values_split_like_the_cpp() {
        let s = shadow();
        let values = Json::parse(r#"[{"value":"a"},{"text":"b"}]"#).unwrap();
        Shadow::set_prop(&*s, "values", Some(values.as_ref()));
        Shadow::set_prop(&*s, "fontSize", Some(Json::int(18).as_ref()));
        Shadow::set_prop(&*s, "empty", None);
        let state = s.lock();
        assert_eq!(state.values.len(), 2);
        assert_eq!(state.props.as_ref().get("fontSize").unwrap().to_int(0), 18);
        // A missing value is stored as JSON null (an empty `KRAnyValue`).
        assert!(state.props.as_ref().get("empty").is_some_and(|v| v.is_null()));
    }

    #[test]
    fn image_spans_force_the_draw_path_and_ellipsis_query() {
        let s = shadow();
        assert!(!s.has_image_spans());
        assert!(!s.styled_string_enabled());
        let answer = Shadow::call(&*s, "isLineBreakMargin", "").unwrap();
        assert_eq!(answer.as_ref().to_string_lossy(), "0");
        assert!(Shadow::call(&*s, "unknown", "").is_none());
        let rect = Shadow::call(&*s, "spanRect", "0").unwrap();
        assert_eq!(rect.as_ref().to_string_lossy(), "0 0 0 0");
    }

    #[test]
    fn event_params_carry_the_span_index() {
        let s = shadow();
        let res = Json::parse(r#"{"x":1,"y":2,"pageX":3,"pageY":4,"state":"start","extra":1}"#).unwrap();
        let params = s.build_event_params(&res);
        assert_eq!(params.dump(), r#"{"x":1,"y":2,"pageX":3,"pageY":4,"state":"start","index":-1}"#);
        let long = s.build_long_press_event_params(&res);
        assert!(long.as_ref().get("index").is_some());
        let end = Json::parse(r#"{"x":1,"y":2,"state":"end"}"#).unwrap();
        let _ = s.build_long_press_event_params(&end);
        assert_eq!(s.lock().active_long_press_span_index, -1);
        let scalar = Json::int(3);
        assert!(s.build_event_params(&scalar).as_ref().is_int());
    }

    #[test]
    fn gradient_shadow_turns_background_image_into_a_text_gradient() {
        let plain = shadow();
        Shadow::set_prop(&*plain, "backgroundImage", Some(Json::string("linear-gradient(1,16711680 0,65280 1)").as_ref()));
        assert!(plain.lock().text_linear_gradient.is_none());
        let gradient = KRRichTextShadow::create_gradient();
        Shadow::set_prop(
            &*gradient,
            "backgroundImage",
            Some(Json::string("linear-gradient(1,16711680 0,65280 1)").as_ref()),
        );
        let parsed = gradient.lock().text_linear_gradient.clone().expect("gradient");
        assert_eq!(parsed.colors(), &[0xFF0000, 0x00FF00]);
        Shadow::set_prop(&*gradient, "backgroundImage", Some(Json::string("nope").as_ref()));
        assert!(gradient.lock().text_linear_gradient.is_none());
        assert_eq!(gradient.variant(), ShadowVariant::Gradient);
    }
}
