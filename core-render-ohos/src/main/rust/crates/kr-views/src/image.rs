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

//! Port of `expand/components/image/KRImageView.{h,cpp}` and
//! `KRImageViewWrapper.{h,cpp}` plus the image helpers of
//! `utils/KRViewUtil.cpp` / `KREventUtil.cpp` they use. The business image
//! adapters (`KRRegisterImageAdapter*`), the snapshot drawable cache and two
//! context config values stay in C++ behind `bridge/kr_cpp_image.h`; the
//! memory cache module is `kr_modules::cache` (Rust) and is called directly.

use std::any::Any;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::RootPtr;
use kr_core::value::{parsed, to_ascii_string, to_double, to_string, Arg};
use kr_core::view::{Rect, View};
use kr_json::Json;
use kr_util::{convert_split, convert_to_float, to_argb};

use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

use kr_ffi::bindings::arkui::{self as ai, ArkUI_AttributeItem, ArkUI_DrawableDescriptor, ArkUI_NodeEvent};
use kr_ffi::bindings::drawing::{OH_Drawing_ErrorCode, OH_Drawing_Lattice, OH_Drawing_LatticeRectType, OH_Drawing_Rect};

const PROP_SRC: &str = "src";
const PROP_RESIZE: &str = "resize";
const PROP_DRAG_ENABLE: &str = "dragEnable";
const PROP_BLUR_RADIUS: &str = "blurRadius";
const PROP_TINT_COLOR: &str = "tintColor";
const PROP_COLOR_FILTER: &str = "colorFilter";
const PROP_CAP_INSETS: &str = "capInsets";
const PROP_DOT_NINE_IMAGE: &str = "dotNineImage";
const PROP_IMAGE_PARAMS: &str = "imageParams";
const PROP_MASK_LINEAR_GRADIENT: &str = "maskLinearGradient";
const PROP_PLACEHOLDER: &str = "placeholder";
const EVENT_LOAD_SUCCESS: &str = "loadSuccess";
const EVENT_LOAD_RESOLUTION: &str = "loadResolution";
const EVENT_LOAD_FAILURE: &str = "loadFailure";

const RESIZE_COVER: &str = "cover";
const RESIZE_CONTAIN: &str = "contain";
const RESIZE_STRETCH: &str = "stretch";

const BASE64_PREFIX: &str = "data:image";
const SNAPSHOT_SRC_PREFIX: &str = "data:image_Md5_Pixelmap";
const ASSET_PREFIX: &str = "assets://";

/// `KRImageSrcType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageSrcType {
    Unknown = 0,
    Network = 1,
    File = 2,
    Base64 = 3,
    ResourceMedia = 4,
    Assets = 5,
}

impl ImageSrcType {
    fn from_i32(value: i32) -> ImageSrcType {
        match value {
            1 => ImageSrcType::Network,
            2 => ImageSrcType::File,
            3 => ImageSrcType::Base64,
            4 => ImageSrcType::ResourceMedia,
            5 => ImageSrcType::Assets,
            _ => ImageSrcType::Unknown,
        }
    }
}

/// `isBase64` / `isNetwork` / `isFile` / `isAssets` in the C++ order.
pub fn classify_src(src: &str) -> ImageSrcType {
    if src.starts_with(BASE64_PREFIX) {
        ImageSrcType::Base64
    } else if src.starts_with("http:") || src.starts_with("https:") {
        ImageSrcType::Network
    } else if src.starts_with("file:") {
        ImageSrcType::File
    } else if src.starts_with("assets:") {
        ImageSrcType::Assets
    } else {
        ImageSrcType::Unknown
    }
}

/// `KRRenderValue::toBool`: a bool box, otherwise `toDouble() != 0`.
pub(crate) fn to_bool(value: Arg<'_>) -> bool {
    match value {
        Some(v) if v.ty() == kr_json::JsonType::Bool => v.to_bool(false),
        _ => to_double(value) != 0.0,
    }
}

/// `std::stoi(instance_id)`: the longest numeric prefix (0 when there is
/// none; the C++ throws on an empty / non-numeric id).
pub fn stoi_prefix(s: &str) -> i32 {
    let s = s.trim_start();
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() || (end == 0 && (c == '-' || c == '+')) {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    s[..end].parse().unwrap_or(0)
}

/// `KRViewContext(instance_id, tag)`: the two ints boxed into the pointer
/// handed to the image adapters.
pub fn view_context(instance_id: &str, tag: i32) -> usize {
    (stoi_prefix(instance_id) as u32 as usize) | ((tag as u32 as usize) << 32)
}

/// The `colorFilter` prop: `|` separated floats with `std::stof` prefix
/// rules, 0 for a token that does not parse.
pub fn color_filter_matrix(matrix_str: &str) -> Vec<f32> {
    // `std::getline` yields no token for an empty string.
    if matrix_str.is_empty() {
        return Vec::new();
    }
    matrix_str.split('|').map(convert_to_float).collect()
}

// ---- C++ islands (bridge/kr_cpp_image.h) ----

type SetImageCallback = unsafe extern "C" fn(*const c_void, *const c_char, *mut ArkUI_DrawableDescriptor, *const c_char);
type ApplyV1 = unsafe extern "C" fn(*mut c_void, *mut ArkUI_DrawableDescriptor, *const c_char);

#[repr(C)]
pub(crate) struct CppLoadOption {
    src_type: i32,
    src: *const c_char,
    src_out: *mut c_char,
    tint_color_out: *mut c_char,
    resource_drawable: *mut ArkUI_DrawableDescriptor,
}

#[cfg(target_env = "ohos")]
pub(crate) mod cpp {
    use super::*;
    extern "C" {
        pub fn KRCppImage_AdapterV3(context: *const c_void, src: *const c_char, params_json: u64, callback: SetImageCallback) -> i32;
        pub fn KRCppImage_AdapterV2(context: *const c_void, src: *const c_char, callback: SetImageCallback) -> i32;
        pub fn KRCppImage_AdapterV1(src: *const c_char, apply: ApplyV1, ctx: *mut c_void) -> i32;
        pub fn KRCppImage_ConvertLoadOption(resources: *mut c_void, option: *mut CppLoadOption, params_json: u64);
        pub fn KRBridge_StringFree(s: *mut c_char);
    }
}

#[cfg(not(target_env = "ohos"))]
pub(crate) mod cpp {
    //! Host stand-ins: these islands only exist inside libkuikly.so.
    use super::*;

    macro_rules! stub {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty),* $(,)?) => {
            $(#[allow(non_snake_case, unused_variables)]
            pub unsafe fn $name($($arg: $ty),*) -> $ret {
                let _ = ($($arg,)*);
                Default::default()
            })*
        };
    }
    stub! {
        KRCppImage_AdapterV3(_1: *const c_void, _2: *const c_char, _3: u64, _4: SetImageCallback) -> i32,
        KRCppImage_AdapterV2(_1: *const c_void, _2: *const c_char, _3: SetImageCallback) -> i32,
        KRCppImage_AdapterV1(_1: *const c_char, _2: ApplyV1, _3: *mut c_void) -> i32,
    }
    #[allow(non_snake_case, unused_variables)]
    pub unsafe fn KRCppImage_ConvertLoadOption(_root: *mut c_void, option: *mut CppLoadOption, _params_json: u64) {
        (*option).src_out = ptr::null_mut();
        (*option).tint_color_out = ptr::null_mut();
        (*option).resource_drawable = ptr::null_mut();
    }
    #[allow(non_snake_case, unused_variables)]
    pub unsafe fn KRBridge_StringFree(_s: *mut c_char) {}
}

fn cstr(s: &str) -> CString {
    CString::new(s.split('\0').next().unwrap_or_default()).unwrap_or_default()
}

unsafe fn cstr_to_string(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees a NUL-terminated string for the call.
    Some(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
}

/// Takes a string C++ allocated for us (`KRBridge_StringFree`).
unsafe fn take_cpp_string(s: *mut c_char) -> Option<String> {
    let out = unsafe { cstr_to_string(s) };
    if !s.is_null() {
        // SAFETY: the string was allocated by the C++ side for us.
        unsafe { cpp::KRBridge_StringFree(s) };
    }
    out
}

// ---- image node helpers (KRViewUtil.cpp) ----

fn src_item_string(src: &CStr) -> ArkUI_AttributeItem {
    ArkUI_AttributeItem {
        value: ptr::null(),
        size: 0,
        string: src.as_ptr(),
        object: ptr::null_mut(),
    }
}

fn src_item_drawable(drawable: *mut ArkUI_DrawableDescriptor) -> ArkUI_AttributeItem {
    ArkUI_AttributeItem {
        value: ptr::null(),
        size: 0,
        string: ptr::null(),
        object: drawable as *mut c_void,
    }
}

fn set_src_string(node: Node, src: &str) {
    let src = cstr(src);
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_SRC, &src_item_string(&src));
}

pub(crate) fn set_src_drawable(node: Node, drawable: *mut ArkUI_DrawableDescriptor) {
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_SRC, &src_item_drawable(drawable));
}

/// `KRSnapshotManager::SetCachedSnapshotToNode(node, key)` for the page
/// behind `root` (`kr_core::snapshot`): a cached
/// snapshot URI or drawable descriptor becomes the image source.
fn set_cached_snapshot_to_node(root: &Arc<dyn kr_core::host::Root>, node: Node, key: &str) -> bool {
    let Some(core) = root.core() else {
        return false;
    };
    let manager = core.snapshot_manager();
    manager.set_cached_snapshot_to_node(node as *mut c_void, key, &|node, src| match src {
        kr_core::snapshot::Src::Uri(uri) => set_src_string(node as Node, uri),
        #[cfg(target_env = "ohos")]
        kr_core::snapshot::Src::Drawable(drawable) => set_src_drawable(node as Node, drawable.cast()),
    })
}

fn reset_src(node: Node) {
    node::reset_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_SRC);
}

pub(crate) fn set_object_fit(node: Node, fit: ai::ArkUI_ObjectFit) {
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_OBJECT_FIT, &node::nums(&[node::num_i(fit as i32)]));
}

fn set_draggable(node: Node, draggable: bool) {
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_DRAGGABLE, &node::nums(&[node::num_i(draggable as i32)]));
}

fn set_blur_radius(node: Node, radius: f32) {
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_BLUR, &node::nums(&[node::num(radius)]));
}

fn reset_blur_radius(node: Node) {
    node::reset_attribute(node, ai::ArkUI_NodeAttributeType_NODE_BLUR);
}

fn set_color_filter(node: Node, matrix: &[f32]) {
    if matrix.len() < 20 {
        return;
    }
    let values: Vec<_> = matrix[..20].iter().map(|v| node::num(*v)).collect();
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_COLOR_FILTER, &node::nums(&values));
}

fn reset_color_filter(node: Node) {
    node::reset_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_COLOR_FILTER);
}

/// `SetArkUIImageTintColor`: the colour filter that tints the image with
/// `(a, r, g, b)` in `[0, 1]`.
fn set_tint_color(node: Node, (a, r, g, b): (f32, f32, f32, f32)) {
    let (na, z, o) = (node::num(1.0 - a), node::num(0.0), node::num(1.0));
    let values = [
        na, z, z, z, node::num(r * a),
        z, na, z, z, node::num(g * a),
        z, z, na, z, node::num(b * a),
        z, z, z, o, z,
    ];
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_COLOR_FILTER, &node::nums(&values));
}

/// `SetArkUIImageCapInsets`: the four vp values of `NODE_IMAGE_RESIZABLE`
/// (left, top, right, bottom).
fn set_cap_insets(node: Node, top: f32, left: f32, bottom: f32, right: f32) {
    node::set_attribute(
        node,
        ai::ArkUI_NodeAttributeType_NODE_IMAGE_RESIZABLE,
        &node::nums(&[node::num(left), node::num(top), node::num(right), node::num(bottom)]),
    );
}

fn reset_cap_insets(node: Node) {
    node::reset_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_RESIZABLE);
}

fn set_blend_mode(node: Node, mode: ai::ArkUI_BlendMode) {
    node::set_attribute(
        node,
        ai::ArkUI_NodeAttributeType_NODE_BLEND_MODE,
        &node::nums(&[
            node::num_i(mode as i32),
            node::num_i(kr_ffi::bindings::arkui::ArkUI_BlendApplyType_BLEND_APPLY_TYPE_OFFSCREEN as i32),
        ]),
    );
}

fn reset_blend_mode(node: Node) {
    node::reset_attribute(node, ai::ArkUI_NodeAttributeType_NODE_BLEND_MODE);
}

fn sdk_api_version() -> i32 {
    // SAFETY: plain NDK query.
    unsafe { kr_ffi::bindings::system::OH_GetSdkApiVersion() }
}

/// `SetArkUIImageSourceSize`: `NODE_IMAGE_SOURCE_SIZE` needs API 21 (the
/// compatible library jumps to a null `setSourceSizeWithPX` before that).
fn set_source_size(node: Node, width_px: f32, height_px: f32) {
    if sdk_api_version() < 21 || width_px <= 0.0 || height_px <= 0.0 {
        return;
    }
    node::set_attribute(
        node,
        ai::ArkUI_NodeAttributeType_NODE_IMAGE_SOURCE_SIZE,
        &node::nums(&[node::num_i(width_px as i32), node::num_i(height_px as i32)]),
    );
}

// ---- OH_Drawing_Lattice (API 24, weak symbols) ----

type LatticeCreateFn = unsafe extern "C" fn(
    *const c_int,
    *const c_int,
    u32,
    u32,
    *const OH_Drawing_Rect,
    *const OH_Drawing_LatticeRectType,
    u32,
    *const u32,
    u32,
    *mut *mut OH_Drawing_Lattice,
) -> OH_Drawing_ErrorCode;
type LatticeDestroyFn = unsafe extern "C" fn(*mut OH_Drawing_Lattice) -> OH_Drawing_ErrorCode;
type RectCreateFn = unsafe extern "C" fn(f32, f32, f32, f32) -> *mut OH_Drawing_Rect;
type RectDestroyFn = unsafe extern "C" fn(*mut OH_Drawing_Rect);

struct LatticeApi {
    create: LatticeCreateFn,
    destroy: LatticeDestroyFn,
    rect_create: Option<RectCreateFn>,
    rect_destroy: Option<RectDestroyFn>,
}

/// `IsArkUIImageLatticeAvailable`: API 24+ and both weak symbols resolved.
fn lattice_api() -> Option<&'static LatticeApi> {
    static API: OnceLock<Option<LatticeApi>> = OnceLock::new();
    API.get_or_init(|| {
        if sdk_api_version() < 24 {
            return None;
        }
        let (create, destroy) = (
            node::weak_symbol(b"OH_Drawing_LatticeCreate\0"),
            node::weak_symbol(b"OH_Drawing_LatticeDestroy\0"),
        );
        if create.is_null() || destroy.is_null() {
            return None;
        }
        // SAFETY: the looked-up symbols have the NDK signatures above.
        unsafe {
            let rect_create = node::weak_symbol(b"OH_Drawing_RectCreate\0");
            let rect_destroy = node::weak_symbol(b"OH_Drawing_RectDestroy\0");
            Some(LatticeApi {
                create: std::mem::transmute::<*mut c_void, LatticeCreateFn>(create),
                destroy: std::mem::transmute::<*mut c_void, LatticeDestroyFn>(destroy),
                rect_create: (!rect_create.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, RectCreateFn>(rect_create)),
                rect_destroy: (!rect_destroy.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, RectDestroyFn>(rect_destroy)),
            })
        }
    })
    .as_ref()
}

/// `SetArkUIImageCapInsetsWithLattice`: the exact nine-patch on API 24+, the
/// four-value `NODE_IMAGE_RESIZABLE` (vp = px / dpi) otherwise. The four
/// insets are in image pixel coordinates. Returns the lattice the caller
/// keeps alive until the view is destroyed (ArkUI reads it asynchronously).
fn set_cap_insets_with_lattice(
    node: Node,
    top: f32,
    left: f32,
    bottom: f32,
    right: f32,
    image_width_px: f32,
    image_height_px: f32,
) -> Option<*mut OH_Drawing_Lattice> {
    let dpi = node::dpi() as f64;
    let old_path = || {
        set_cap_insets(
            node,
            (top as f64 / dpi) as f32,
            (left as f64 / dpi) as f32,
            (bottom as f64 / dpi) as f32,
            (right as f64 / dpi) as f32,
        );
        None
    };
    let Some(api) = lattice_api() else {
        return old_path();
    };
    if image_width_px <= 0.0 || image_height_px <= 0.0 {
        return old_path();
    }
    let round_i = |v: f32| (v + 0.5) as i32;
    let img_w = (image_width_px + 0.5) as i32;
    let img_h = (image_height_px + 0.5) as i32;
    let left_px = round_i(left).clamp(0, img_w);
    let right_px = (img_w - round_i(right)).clamp(0, img_w);
    let top_px = round_i(top).clamp(0, img_h);
    let bottom_px = (img_h - round_i(bottom)).clamp(0, img_h);
    // Dividers must stay strictly increasing; overlapping insets fall back.
    if left_px >= right_px || top_px >= bottom_px {
        return old_path();
    }
    let x_divs = [left_px, right_px];
    let y_divs = [top_px, bottom_px];
    // Explicit bounds and 9 DEFAULT cell types, as in the drawing_lattice.h
    // sample: the "nullptr + count 0" shortcut drew unstably for users.
    let mut bounds: *mut OH_Drawing_Rect = ptr::null_mut();
    if let Some(rect_create) = api.rect_create {
        // SAFETY: NDK call with plain floats.
        bounds = unsafe { rect_create(0.0, 0.0, img_w as f32, img_h as f32) };
    }
    let rect_types = [0 as OH_Drawing_LatticeRectType; 9];
    let mut lattice: *mut OH_Drawing_Lattice = ptr::null_mut();
    // SAFETY: the arrays live for the call; `lattice` is an out parameter.
    let ret = unsafe {
        (api.create)(
            x_divs.as_ptr(),
            y_divs.as_ptr(),
            2,
            2,
            bounds,
            rect_types.as_ptr(),
            9,
            ptr::null(),
            0,
            &mut lattice,
        )
    };
    // `bounds` only describes the image rectangle at creation time.
    if let (Some(rect_destroy), false) = (api.rect_destroy, bounds.is_null()) {
        // SAFETY: `bounds` came from `rect_create`.
        unsafe { rect_destroy(bounds) };
    }
    if ret != 0 || lattice.is_null() {
        if !lattice.is_null() {
            // SAFETY: the lattice was created above.
            unsafe { (api.destroy)(lattice) };
        }
        return old_path();
    }
    // Only `.object`: with `.value` set as well ArkUI prefers the four-value
    // path and silently ignores the lattice.
    let item = ArkUI_AttributeItem {
        value: ptr::null(),
        size: 0,
        string: ptr::null(),
        object: lattice as *mut c_void,
    };
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_RESIZABLE, &item);
    node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_IMAGE_AUTO_RESIZE, &node::nums(&[node::num_i(1)]));
    if let Some(mark) = node::node_api().markDirty {
        // SAFETY: node is live.
        unsafe { mark(node, kr_ffi::bindings::arkui::ArkUI_NodeDirtyFlag_NODE_NEED_RENDER) };
    }
    Some(lattice)
}

fn destroy_lattice(lattice: *mut OH_Drawing_Lattice) {
    if let Some(api) = lattice_api() {
        // SAFETY: the lattice came from `set_cap_insets_with_lattice`.
        unsafe { (api.destroy)(lattice) };
    }
}

// ---- image events (KREventUtil.cpp) ----

/// `IsImageLoadSuccessStatus`: `data[0].i32 == 0` (0 = loaded, 1 = decoded;
/// an invisible image only reports 0).
fn image_component_data(event: *mut ArkUI_NodeEvent) -> Option<(i32, f32, f32)> {
    // SAFETY: the event is live for the callback.
    let component = unsafe { kr_ffi::bindings::arkui::OH_ArkUI_NodeEvent_GetNodeComponentEvent(event) };
    if component.is_null() {
        return None;
    }
    // SAFETY: as above.
    Some(unsafe { ((*component).data[0].i32_, (*component).data[1].f32_, (*component).data[2].f32_) })
}

// ---- adapter callback routing ----

type AdapterTargets = HashMap<usize, Weak<dyn ViewHooks>>;
static ADAPTER_TARGETS: Mutex<Option<AdapterTargets>> = Mutex::new(None);

fn remember_adapter_target(context: usize, hooks: Option<Weak<dyn ViewHooks>>) {
    if let Some(hooks) = hooks {
        ADAPTER_TARGETS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(context, hooks);
    }
}

fn forget_adapter_target(context: usize) {
    if let Some(map) = ADAPTER_TARGETS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        map.remove(&context);
    }
}

/// An `Arc<dyn View>` that is known to be a `KRImageView`.
struct ImageViewRef(Arc<dyn View>);

impl std::ops::Deref for ImageViewRef {
    type Target = KRImageView;
    fn deref(&self) -> &KRImageView {
        KRImageView::of(self.0.as_ref()).expect("checked at construction")
    }
}

fn image_view_for_context(context: usize) -> Option<ImageViewRef> {
    let hooks = ADAPTER_TARGETS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()?
        .get(&context)?
        .upgrade()?;
    let view = hooks.base().self_view()?;
    KRImageView::of(view.as_ref()).is_some().then_some(ImageViewRef(view))
}

/// An `ArkUI_DrawableDescriptor *` handed to the main thread by an adapter
/// callback (the NDK object is thread agnostic; the node is not).
struct DrawablePtr(*mut ArkUI_DrawableDescriptor);

unsafe impl Send for DrawablePtr {}
unsafe impl Sync for DrawablePtr {}

/// `KRImageView::AdapterSetImageCallback` (the `KRSetImageCallback` the
/// business adapters report through). The C++ asserted the main thread; an
/// off-thread report is queued to the main thread instead.
unsafe extern "C" fn adapter_set_image_callback(
    context: *const c_void,
    src: *const c_char,
    descriptor: *mut ArkUI_DrawableDescriptor,
    new_src: *const c_char,
) {
    // SAFETY: the strings are live for the callback.
    let (src, new_src) = unsafe { (cstr_to_string(src), cstr_to_string(new_src)) };
    let context = context as usize;
    let tag = (context >> 32) as u32 as i32;
    let descriptor = DrawablePtr(descriptor);
    let apply = move || {
        let Some(view) = image_view_for_context(context) else { return };
        view.adapter_set_image(tag, src.as_deref(), descriptor, new_src.as_deref());
    };
    if kr_thread::main_thread::is_current_on_main_thread() {
        apply();
    } else {
        kr_thread::main_thread::run_on_main_thread(Box::new(apply), 0);
    }
}

/// V1 adapter result applied synchronously (before the deallocator runs).
unsafe extern "C" fn apply_v1_result(
    ctx: *mut c_void,
    descriptor: *mut ArkUI_DrawableDescriptor,
    src: *const c_char,
) {
    // SAFETY: `ctx` is the `&KRImageView` that started the adapter call and
    // outlives it.
    let view = unsafe { &*(ctx as *const KRImageView) };
    if !descriptor.is_null() {
        set_src_drawable(view.base.node(), descriptor);
    } else if let Some(src) = unsafe { cstr_to_string(src) } {
        view.load_from_src(&src);
    }
}

// ---- KRImageView ----

/// The C++ `KRImageView` fields (`KRSize` pairs are tuples here).
#[derive(Default)]
struct ImageState {
    image_src: String,
    image_src_value: Option<Json>,
    image_params: Option<Json>,
    load_success_callback: Option<RenderCallback>,
    load_resolution_callback: Option<RenderCallback>,
    load_failure_callback: Option<RenderCallback>,
    has_loaded_image: bool,
    loaded_image_size: (f32, f32),
    original_image_size: (f32, f32),
    has_original_image_size: bool,
    had_register_on_complete_event: bool,
    had_register_on_error_event: bool,
    is_dot_nine_image: bool,
    has_cap_insets: bool,
    /// top, left, bottom, right.
    cap_insets: [f32; 4],
    source_size_applied: bool,
    adapter_context: Option<usize>,
}

/// `KRImageView`: the image component (`ARKUI_NODE_IMAGE`).
pub struct KRImageView {
    base: ViewBase,
    state: Mutex<ImageState>,
    /// Lattices created for this instance; freed in `on_destroy` because
    /// ArkUI keeps reading them after `setAttribute` returns.
    lattice_pool: Mutex<Vec<*mut OH_Drawing_Lattice>>,
    mask_gradient_node: AtomicPtr<c_void>,
}

// ArkUI node / drawing handles are only touched on the main thread.
unsafe impl Send for KRImageView {}
unsafe impl Sync for KRImageView {}

impl KRImageView {
    pub fn new() -> KRImageView {
        KRImageView {
            base: ViewBase::new(),
            state: Mutex::new(ImageState::default()),
            lattice_pool: Mutex::new(Vec::new()),
            mask_gradient_node: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Builds a `KRImageView` wired to its `Arc` (hooks need a weak self).
    pub fn create() -> Arc<KRImageView> {
        let view = Arc::new(KRImageView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRImageView>`.
    pub fn of(view: &dyn View) -> Option<&KRImageView> {
        (view as &dyn Any).downcast_ref::<KRImageView>()
    }

    fn node(&self) -> Node {
        self.base.node()
    }

    fn root_ptr(&self) -> Option<RootPtr> {
        self.base.root().map(|root| root.ptr())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ImageState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `ReuseEnable`: decided once per process. Before API 20 a page in IME
    /// mode does not reuse image views.
    fn reuse_enable_cached(&self) -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| {
            if sdk_api_version() >= 20 {
                return true;
            }
            // `root` resolves to the page config (or none).
            !self.root_ptr().is_some_and(|root| root.root().config().ime_mode)
        })
    }

    // ---- props ----

    /// `SetImageSrc`.
    fn set_image_src(&self, value: Arg<'_>) -> bool {
        {
            let state = self.lock();
            if let (Some(prev), Some(v)) = (state.image_src_value.as_ref(), value) {
                if prev.string_equals(&v.retain()) {
                    return true;
                }
            }
        }
        let src = to_ascii_string(value);
        reset_src(self.node());
        {
            let mut state = self.lock();
            state.image_src = src.clone();
            state.image_src_value = value.map(|v| v.retain());
            state.has_loaded_image = false;
            state.loaded_image_size = (0.0, 0.0);
            // A new src: the original-size snapshot is void and one
            // `NODE_IMAGE_SOURCE_SIZE` may be sent again.
            state.has_original_image_size = false;
            state.original_image_size = (0.0, 0.0);
            state.source_size_applied = false;
        }
        // V3 first (image params), then V2, then V1; a registered adapter
        // that declines (`0`) still skips the lower versions.
        let context = view_context(&self.base.instance_id(), self.base.view_tag());
        let c_src = cstr(&src);
        let params = self.lock().image_params.as_ref().map(|p| p.raw());
        let hooks = self.base.hooks().map(|h| Arc::downgrade(&h));
        // SAFETY: the strings live for the calls; the params word is borrowed.
        let handled_v3 = unsafe {
            cpp::KRCppImage_AdapterV3(
                context as *const c_void,
                c_src.as_ptr(),
                params.unwrap_or(kr_ffi::json::KRJSON_INVALID),
                adapter_set_image_callback,
            )
        };
        if handled_v3 != 0 {
            remember_adapter_target(context, hooks);
            self.lock().adapter_context = Some(context);
            return true;
        }
        // SAFETY: as above.
        let handled_v2 = unsafe { cpp::KRCppImage_AdapterV2(context as *const c_void, c_src.as_ptr(), adapter_set_image_callback) };
        if handled_v2 != 0 {
            remember_adapter_target(context, hooks);
            self.lock().adapter_context = Some(context);
            return true;
        }
        // SAFETY: `self` outlives the synchronous adapter call.
        let has_v1 = unsafe {
            cpp::KRCppImage_AdapterV1(c_src.as_ptr(), apply_v1_result, self as *const KRImageView as *mut c_void) != 0
        };
        if has_v1 {
            return true;
        }
        self.load_from_src(&src);
        true
    }

    /// `AdapterSetImageCallback` once the view is resolved.
    fn adapter_set_image(
        &self,
        tag: i32,
        src: Option<&str>,
        descriptor: DrawablePtr,
        new_src: Option<&str>,
    ) {
        if self.base.view_tag() != tag {
            return;
        }
        let current = self.lock().image_src.clone();
        if src != Some(current.as_str()) {
            kr_ffi::kr_log_error!("Image src mismatch, src in callback:{:?}, current src of image view:{}", src, current);
            return;
        }
        if !descriptor.0.is_null() {
            set_src_drawable(self.node(), descriptor.0);
        } else if let Some(new_src) = new_src {
            self.load_from_src(new_src);
        } else {
            kr_ffi::hilog::info("Neither image descriptor nor new_src is returned");
        }
    }

    /// `SetImageParams`: kept for the V3 adapter only (no `__scale__`).
    fn set_image_params(&self, value: Arg<'_>) -> bool {
        let params = parsed(value).filter(|p| p.as_ref().is_object() && p.as_ref().size() > 0);
        self.lock().image_params = params;
        true
    }

    fn set_resize_mode_value(&self, mode: &str) -> bool {
        use kr_ffi::bindings::arkui::{
            ArkUI_ObjectFit_ARKUI_OBJECT_FIT_CONTAIN as ARKUI_OBJECT_FIT_CONTAIN,
            ArkUI_ObjectFit_ARKUI_OBJECT_FIT_COVER as ARKUI_OBJECT_FIT_COVER,
            ArkUI_ObjectFit_ARKUI_OBJECT_FIT_FILL as ARKUI_OBJECT_FIT_FILL,
        };
        let fit = match mode {
            RESIZE_COVER => ARKUI_OBJECT_FIT_COVER,
            RESIZE_CONTAIN => ARKUI_OBJECT_FIT_CONTAIN,
            RESIZE_STRETCH => ARKUI_OBJECT_FIT_FILL,
            _ => ARKUI_OBJECT_FIT_COVER,
        };
        set_object_fit(self.node(), fit);
        true
    }

    fn set_resize_mode(&self, value: Arg<'_>) -> bool {
        self.set_resize_mode_value(&to_ascii_string(value))
    }

    fn set_drag_enable(&self, value: Arg<'_>) -> bool {
        set_draggable(self.node(), to_bool(value));
        true
    }

    fn set_blur_radius(&self, value: Arg<'_>) -> bool {
        // Tuned to match the Android / iOS gaussian blur.
        set_blur_radius(self.node(), (150.0 * (to_double(value) / 10.0)) as f32);
        true
    }

    /// `SetTintColor` from a colour string (empty resets).
    fn apply_tint_color(&self, value_str: &str) -> bool {
        if value_str.is_empty() {
            reset_color_filter(self.node());
        } else {
            set_tint_color(self.node(), to_argb(value_str));
        }
        true
    }

    fn set_tint_color(&self, value: Arg<'_>) -> bool {
        self.apply_tint_color(&to_ascii_string(value))
    }

    fn set_color_filter(&self, value: Arg<'_>) -> bool {
        let matrix_str = to_ascii_string(value);
        if matrix_str.is_empty() {
            reset_color_filter(self.node());
            return true;
        }
        let matrix = color_filter_matrix(&matrix_str);
        set_color_filter(self.node(), &matrix);
        true
    }

    fn reset_color_filter(&self) -> bool {
        reset_color_filter(self.node());
        true
    }

    /// `SetCapInsets`: only recorded here; applied once the image loaded
    /// (the lattice path needs the pixel size).
    fn set_cap_insets(&self, value: Arg<'_>) -> bool {
        let value_str = to_ascii_string(value);
        if value_str.is_empty() {
            {
                let mut state = self.lock();
                state.has_cap_insets = false;
                state.cap_insets = [0.0; 4];
            }
            reset_cap_insets(self.node());
            return true;
        }
        let items = convert_split(&value_str, " ");
        if items.len() >= 4 {
            {
                // Units are image vp (iOS capInsets / Android .9.png
                // semantics). Nothing is sent here: the exact lattice needs
                // the real pixel size, and the old four-value path stretched
                // badly, so the plain image shows briefly instead of a
                // wrong result.
                let mut state = self.lock();
                state.has_cap_insets = true;
                state.cap_insets = [
                    convert_to_float(&items[0]),
                    convert_to_float(&items[1]),
                    convert_to_float(&items[2]),
                    convert_to_float(&items[3]),
                ];
            }
            self.ensure_load_complete_event_registered();
            // capInsets arriving after an already loaded src (synchronous
            // base64 cache hit): apply right away.
            if self.lock().has_loaded_image {
                self.apply_cap_insets_with_lattice();
            }
        }
        true
    }

    fn set_dot_nine_image(&self, value: Arg<'_>) -> bool {
        let dot_nine = to_bool(value);
        self.lock().is_dot_nine_image = dot_nine;
        if dot_nine {
            self.ensure_load_complete_event_registered();
        }
        true
    }

    fn ensure_load_complete_event_registered(&self) {
        let register = {
            let mut state = self.lock();
            if state.had_register_on_complete_event {
                false
            } else {
                state.had_register_on_complete_event = true;
                true
            }
        };
        if register {
            self.base.register_event(ai::ArkUI_NodeEventType_NODE_IMAGE_ON_COMPLETE);
        }
    }

    // ---- mask gradient ----

    /// `CreateNodeBackgroundImage`: a full-size stack blended `DST_IN`.
    fn create_mask_gradient_node(css: &str) -> Node {
        let node = node::create_node(ai::ArkUI_NodeType_ARKUI_NODE_STACK);
        let one = node::nums(&[node::num(1.0)]);
        node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_WIDTH_PERCENT, &one);
        node::set_attribute(node, ai::ArkUI_NodeAttributeType_NODE_HEIGHT_PERCENT, &one);
        set_blend_mode(node, ai::ArkUI_BlendMode_ARKUI_BLEND_MODE_DST_IN);
        node::set_background_image(node, css);
        node
    }

    fn reset_mask_gradient_node(&self) {
        let node = self.mask_gradient_node.swap(ptr::null_mut(), Ordering::SeqCst) as Node;
        if !node.is_null() {
            node::remove_child(self.node(), node);
            node::dispose_node(node);
        }
    }

    fn set_mask_linear_gradient(&self, value: Arg<'_>) -> bool {
        let value_str = to_ascii_string(value);
        if value_str.is_empty() {
            return true;
        }
        self.reset_mask_gradient_node();
        let node = Self::create_mask_gradient_node(&value_str);
        self.mask_gradient_node.store(node as *mut c_void, Ordering::SeqCst);
        node::add_child(self.node(), node);
        // Let the content below show through (otherwise the transparent
        // area renders black).
        set_blend_mode(self.node(), ai::ArkUI_BlendMode_ARKUI_BLEND_MODE_SRC_OVER);
        true
    }

    // ---- cap insets ----

    /// `ApplyCapInsetsWithLattice`. Three coordinate systems: the view frame
    /// in vp, the image in px, the insets in image units. The first
    /// `ON_COMPLETE` snapshot of the original size is always used (the source
    /// size resamples the pixmap, so later sizes would collapse), and
    /// `NODE_IMAGE_SOURCE_SIZE` is sent once per src to break the
    /// re-decode -> `ON_COMPLETE` -> apply loop.
    fn apply_cap_insets_with_lattice(&self) {
        // The capInsets image scale is fixed at 1 ("1 image px = 1 vp").
        const CAPINSET_IMAGE_SCALE: f32 = 1.0;
        let frame = self.base.frame();
        let (view_w_vp, view_h_vp) = (frame.width, frame.height);
        let (img_size, insets) = {
            let state = self.lock();
            let img = if state.has_original_image_size { state.original_image_size } else { state.loaded_image_size };
            (img, state.cap_insets)
        };
        if CAPINSET_IMAGE_SCALE > 0.0 && view_w_vp > 0.0 && view_h_vp > 0.0 && img_size.0 > 0.0 && img_size.1 > 0.0 {
            // source_px = original_px * dpi / scale: the pixmap matches the
            // screen dpi and is never stretched to the view size.
            let source_scale = node::dpi() / CAPINSET_IMAGE_SCALE;
            let source_w_px = img_size.0 * source_scale;
            let source_h_px = img_size.1 * source_scale;
            let already_applied = self.lock().source_size_applied;
            if !already_applied {
                set_source_size(self.node(), source_w_px, source_h_px);
                self.lock().source_size_applied = true;
            }
            self.send_cap_insets_with_lattice(
                insets[0] * source_scale,
                insets[1] * source_scale,
                insets[2] * source_scale,
                insets[3] * source_scale,
                source_w_px,
                source_h_px,
            );
            return;
        }
        // No view frame / image size: insets in original pixels, one image
        // unit = one pixel; without an image size the helper falls back to
        // the four-value path.
        self.send_cap_insets_with_lattice(insets[0], insets[1], insets[2], insets[3], img_size.0, img_size.1);
    }

    fn send_cap_insets_with_lattice(&self, top: f32, left: f32, bottom: f32, right: f32, w: f32, h: f32) {
        if let Some(lattice) = set_cap_insets_with_lattice(self.node(), top, left, bottom, right, w, h) {
            self.lattice_pool.lock().unwrap_or_else(|p| p.into_inner()).push(lattice);
        }
    }

    // ---- load callbacks ----

    fn src_value(&self) -> Json {
        let state = self.lock();
        state.image_src_value.clone().unwrap_or_else(|| {
            let units: Vec<u16> = state.image_src.encode_utf16().collect();
            Json::string_utf16(&units)
        })
    }

    fn register_load_success_callback(&self, callback: Option<RenderCallback>) -> bool {
        let fire_now = {
            let mut state = self.lock();
            state.load_success_callback = callback.clone();
            state.has_loaded_image
        };
        self.ensure_load_complete_event_registered();
        if let (Some(callback), true) = (callback, fire_now) {
            let mut map = Json::object();
            map.object_put("src", &self.src_value());
            callback(map);
        }
        true
    }

    fn register_load_resolution_callback(&self, callback: Option<RenderCallback>) -> bool {
        let fire_now = {
            let mut state = self.lock();
            state.load_resolution_callback = callback.clone();
            state.has_loaded_image.then(|| state.loaded_image_size)
        };
        self.ensure_load_complete_event_registered();
        if let (Some(callback), Some(size)) = (callback, fire_now) {
            callback(resolution_event(size));
        }
        true
    }

    fn register_load_failure_callback(&self, callback: Option<RenderCallback>) -> bool {
        let register = {
            let mut state = self.lock();
            state.load_failure_callback = callback;
            if state.had_register_on_error_event {
                false
            } else {
                state.had_register_on_error_event = true;
                true
            }
        };
        if register {
            self.base.register_event(ai::ArkUI_NodeEventType_NODE_IMAGE_ON_ERROR);
        }
        true
    }

    fn fire_on_image_error_event(&self, event: *mut ArkUI_NodeEvent) {
        let callback = self.lock().load_failure_callback.clone();
        if let Some(callback) = callback {
            let mut map = Json::object();
            map.object_put("src", &self.src_value());
            map.object_put("errorCode", &Json::int32(image_component_data(event).map_or(-1, |d| d.0)));
            callback(map);
        }
    }

    fn fire_on_image_complete_event(&self, event: *mut ArkUI_NodeEvent) {
        let Some((status, width, height)) = image_component_data(event) else { return };
        if status != 0 {
            return;
        }
        let (size, success, resolution, dot_nine, cap_insets) = {
            let mut state = self.lock();
            state.loaded_image_size = (width, height);
            state.has_loaded_image = true;
            // First snapshot of the original pixel size: never overwritten
            // until the src changes (the loaded size keeps following the
            // current pixmap for `loadResolution`).
            if !state.has_original_image_size {
                state.original_image_size = state.loaded_image_size;
                state.has_original_image_size = true;
            }
            (
                state.loaded_image_size,
                state.load_success_callback.clone(),
                state.load_resolution_callback.clone(),
                state.is_dot_nine_image,
                state.has_cap_insets,
            )
        };
        if dot_nine {
            // dotNine keeps the original path: a one pixel stretchable
            // centre in vp (px / dpi) on `NODE_IMAGE_RESIZABLE`.
            let dpi = node::dpi();
            set_cap_insets(
                self.node(),
                size.1 * 0.5 / dpi,
                size.0 * 0.5 / dpi,
                (size.1 * 0.5 - 1.0) / dpi,
                (size.0 * 0.5 - 1.0) / dpi,
            );
        } else if cap_insets {
            self.apply_cap_insets_with_lattice();
        }
        if let Some(callback) = success {
            let mut map = Json::object();
            map.object_put("src", &self.src_value());
            callback(map);
        }
        if let Some(callback) = resolution {
            callback(resolution_event(size));
        }
    }

    // ---- loading ----

    /// `ToImageLoadOption` + the business `IKRImageAdapter` conversion:
    /// `(src type, final src, tint colour, resource drawable)`.
    fn to_image_load_option(&self, src: &str) -> (ImageSrcType, String, String, *mut ArkUI_DrawableDescriptor) {
        let c_src = cstr(src);
        let mut option = CppLoadOption {
            src_type: classify_src(src) as i32,
            src: c_src.as_ptr(),
            src_out: ptr::null_mut(),
            tint_color_out: ptr::null_mut(),
            resource_drawable: ptr::null_mut(),
        };
        let params = self.lock().image_params.as_ref().map(|p| p.raw());
        let resources = self.root_ptr().map_or(ptr::null_mut(), |r| r.root().native_resource_manager());
        // SAFETY: `option.src` is a live C string; `params` is borrowed for
        // the call; `resources` is the page's NativeResourceManager or NULL.
        unsafe {
            cpp::KRCppImage_ConvertLoadOption(
                resources,
                &mut option,
                params.unwrap_or(kr_ffi::json::KRJSON_INVALID),
            );
            let final_src = take_cpp_string(option.src_out).unwrap_or_else(|| src.to_owned());
            let tint = take_cpp_string(option.tint_color_out).unwrap_or_default();
            (ImageSrcType::from_i32(option.src_type), final_src, tint, option.resource_drawable)
        }
    }

    /// `LoadFromSrc`.
    fn load_from_src(&self, image_src: &str) {
        let (src_type, src, tint_color, resource_drawable) = self.to_image_load_option(image_src);
        {
            let mut state = self.lock();
            state.image_src = src.clone();
            // Keep the Kotlin U16 box unless the adapter rewrote the src.
            let keep = state.image_src_value.as_ref().is_some_and(|v| to_string(Some(v.as_ref())) == src);
            if !keep {
                let units: Vec<u16> = src.encode_utf16().collect();
                state.image_src_value = Some(Json::string_utf16(&units));
            }
        }
        match src_type {
            ImageSrcType::Base64 => self.load_from_base64(&src),
            ImageSrcType::File | ImageSrcType::Network => set_src_string(self.node(), &src),
            ImageSrcType::ResourceMedia => self.load_from_resource_media(&src, resource_drawable),
            ImageSrcType::Assets => self.load_from_assets(&src),
            ImageSrcType::Unknown => {}
        }
        if !tint_color.is_empty() {
            self.apply_tint_color(&tint_color);
        }
    }

    /// `LoadFromBase64`: snapshot keys go to the snapshot manager, every
    /// other key to the memory cache module's string cache.
    fn load_from_base64(&self, src: &str) {
        let Some(root) = self.root_ptr() else { return };
        if src.starts_with(SNAPSHOT_SRC_PREFIX) {
            let key = cstr(src);
            set_cached_snapshot_to_node(root.root(), self.node(), &key.to_string_lossy());
            return;
        }
        let core = root.root().core();
        let Some(core) = core else { return };
        if let Some(cache) = kr_modules::memory_cache(&core) {
            let base64 = to_string(Some(cache.get(src).as_ref()));
            if !base64.is_empty() {
                set_src_string(self.node(), &base64);
            }
        }
    }

    /// `LoadFromResourceMedia`: a drawable the adapter produced, else the
    /// media resource of that name.
    fn load_from_resource_media(&self, src: &str, resource_drawable: *mut ArkUI_DrawableDescriptor) {
        if !resource_drawable.is_null() {
            set_src_drawable(self.node(), resource_drawable);
            return;
        }
        let Some(root) = self.base.root() else { return };
        let res_mgr = root.native_resource_manager();
        if res_mgr.is_null() {
            return;
        }
        let name = cstr(src);
        let mut drawable: *mut kr_ffi::bindings::media::ArkUI_DrawableDescriptor = ptr::null_mut();
        // SAFETY: `res_mgr` is the page's `NativeResourceManager`; `name` is
        // a C string; `drawable` is an out parameter.
        unsafe {
            kr_ffi::bindings::media::OH_ResourceManager_GetDrawableDescriptorByName(
                res_mgr.cast(),
                name.as_ptr(),
                &mut drawable,
                0,
                0,
            )
        };
        if !drawable.is_null() {
            set_src_drawable(self.node(), drawable.cast());
        }
    }

    /// `LoadFromAssets`: `<assets dir>/<file>` as a `file://` URI.
    fn load_from_assets(&self, src: &str) {
        let Some(root) = self.root_ptr() else { return };
        let assets_dir = root.root().config().assets_dir().to_owned();
        if assets_dir.is_empty() {
            return;
        }
        let uri = uri_for_res_file(&src[ASSET_PREFIX.len()..], &assets_dir);
        set_src_string(self.node(), &uri);
    }

    /// `ResetProp`.
    fn reset_image_prop(&self, key: &str) -> bool {
        let mut state = self.lock();
        match key {
            PROP_SRC => {
                state.image_src = String::new();
                state.image_src_value = Some(Json::string_utf16(&[]));
                state.has_loaded_image = false;
                state.loaded_image_size = (0.0, 0.0);
                state.has_original_image_size = false;
                state.original_image_size = (0.0, 0.0);
                state.source_size_applied = false;
                drop(state);
                reset_src(self.node());
                true
            }
            PROP_RESIZE => self.set_resize_mode_value(RESIZE_COVER),
            PROP_BLUR_RADIUS => {
                reset_blur_radius(self.node());
                true
            }
            PROP_TINT_COLOR => {
                reset_color_filter(self.node());
                true
            }
            PROP_COLOR_FILTER => self.reset_color_filter(),
            PROP_CAP_INSETS => {
                state.has_cap_insets = false;
                state.cap_insets = [0.0; 4];
                drop(state);
                reset_cap_insets(self.node());
                true
            }
            PROP_DOT_NINE_IMAGE => {
                state.is_dot_nine_image = false;
                true
            }
            PROP_MASK_LINEAR_GRADIENT => {
                drop(state);
                self.reset_mask_gradient_node();
                reset_blend_mode(self.node());
                true
            }
            EVENT_LOAD_SUCCESS => {
                state.had_register_on_complete_event = false;
                state.load_success_callback = None;
                true
            }
            EVENT_LOAD_RESOLUTION => {
                state.had_register_on_complete_event = false;
                state.load_resolution_callback = None;
                true
            }
            EVENT_LOAD_FAILURE => {
                state.had_register_on_error_event = false;
                state.load_failure_callback = None;
                true
            }
            PROP_IMAGE_PARAMS => {
                state.image_params = None;
                true
            }
            _ => false,
        }
    }
}

impl Default for KRImageView {
    fn default() -> Self {
        KRImageView::new()
    }
}

fn resolution_event(size: (f32, f32)) -> Json {
    let mut map = Json::object();
    map.object_put("imageWidth", &Json::float(size.0));
    map.object_put("imageHeight", &Json::float(size.1));
    map
}

/// `KRURIHelper::URIForResFile`: the `file://` prefix of the device (cached
/// after the first `OH_FileUri_GetUriFromPath("")`) + dir + "/" + file.
fn uri_for_res_file(file: &str, dir: &str) -> String {
    static PREFIX: OnceLock<Option<String>> = OnceLock::new();
    let prefix = PREFIX.get_or_init(|| {
        let mut result: *mut c_char = ptr::null_mut();
        // SAFETY: empty input; `result` is an out parameter the API asks
        // the caller to `free()`.
        let code = unsafe { kr_ffi::bindings::system::OH_FileUri_GetUriFromPath(c"".as_ptr().cast(), 0, &mut result) };
        if code != 0 || result.is_null() {
            return None;
        }
        // SAFETY: the API returned a NUL-terminated string.
        let prefix = unsafe { CStr::from_ptr(result) }.to_string_lossy().into_owned();
        // SAFETY: the API documents `free()` for the result.
        unsafe { libc::free(result as *mut c_void) };
        Some(prefix)
    });
    match prefix {
        Some(prefix) => format!("{prefix}{dir}/{file}"),
        None => file.to_owned(),
    }
}

/// The `KRImageView` hooks (`SetProp` / `ResetProp` / `OnEvent` / ...).
impl ViewHooks for KRImageView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn create_node(&self) -> Node {
        node::create_node(ai::ArkUI_NodeType_ARKUI_NODE_IMAGE)
    }

    fn did_init(&self) {
        self.set_resize_mode_value(RESIZE_COVER);
        set_draggable(self.node(), false);
        node::set_frame(self.node(), &Rect::default());
    }

    fn reuse_enable(&self) -> bool {
        self.reuse_enable_cached()
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        match key {
            PROP_SRC => self.set_image_src(value),
            PROP_RESIZE => self.set_resize_mode(value),
            PROP_BLUR_RADIUS => self.set_blur_radius(value),
            PROP_TINT_COLOR => self.set_tint_color(value),
            PROP_COLOR_FILTER => self.set_color_filter(value),
            PROP_CAP_INSETS => self.set_cap_insets(value),
            PROP_DOT_NINE_IMAGE => self.set_dot_nine_image(value),
            PROP_MASK_LINEAR_GRADIENT => self.set_mask_linear_gradient(value),
            EVENT_LOAD_SUCCESS => self.register_load_success_callback(event),
            EVENT_LOAD_RESOLUTION => self.register_load_resolution_callback(event),
            EVENT_LOAD_FAILURE => self.register_load_failure_callback(event),
            PROP_DRAG_ENABLE => self.set_drag_enable(value),
            PROP_IMAGE_PARAMS => self.set_image_params(value),
            _ => false,
        }
    }

    fn reset_prop(&self, key: &str) -> bool {
        self.reset_image_prop(key)
    }

    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type == ai::ArkUI_NodeEventType_NODE_IMAGE_ON_COMPLETE {
            self.fire_on_image_complete_event(event);
        } else if event_type == ai::ArkUI_NodeEventType_NODE_IMAGE_ON_ERROR {
            self.fire_on_image_error_event(event);
        }
    }

    fn on_destroy(&self) {
        self.reset_mask_gradient_node();
        // Free the lattices only now: ArkUI may still read them after
        // `setAttribute` returned.
        for lattice in std::mem::take(&mut *self.lattice_pool.lock().unwrap_or_else(|p| p.into_inner())) {
            destroy_lattice(lattice);
        }
        if let Some(context) = self.lock().adapter_context.take() {
            forget_adapter_target(context);
        }
    }
}

/// `KRImageView` as the spine sees it.
impl View for KRImageView {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base.set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base.view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base.set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base.view_tag()
    }
    fn instance_id(&self) -> String {
        self.base.instance_id()
    }
    fn to_init(&self) {
        self.base.to_init();
    }
    fn to_destroy(&self) {
        self.base.to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base.to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base.to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base.to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base.can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base.hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        self.base.set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base.call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base.hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base.node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(&self.base)
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base.parent_view()
    }
}

// ---- KRImageViewWrapper ----

#[derive(Default)]
struct WrapperState {
    placeholder: Option<Arc<KRImageView>>,
    image: Option<Arc<KRImageView>>,
    did_insert_image_view: bool,
}

/// `KRImageViewWrapper`: a stack holding the placeholder image view and the
/// image view; `placeholder` is the placeholder's `src`, every other prop
/// goes to the main image view (`resize` to both).
pub struct KRImageViewWrapper {
    base: ViewBase,
    state: Mutex<WrapperState>,
}

impl KRImageViewWrapper {
    pub fn new() -> KRImageViewWrapper {
        KRImageViewWrapper {
            base: ViewBase::new(),
            state: Mutex::new(WrapperState::default()),
        }
    }

    /// Builds a `KRImageViewWrapper` wired to its `Arc`.
    pub fn create() -> Arc<KRImageViewWrapper> {
        let view = Arc::new(KRImageViewWrapper::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `InitImageView`: the child shares the wrapper's root, name and tag.
    fn init_image_view(&self, image_view: &KRImageView) {
        if let Some(root) = self.base.root() {
            image_view.set_root_view(root.ptr(), &self.base.instance_id());
        }
        image_view.set_view_name(&self.base.view_name());
        image_view.set_view_tag(self.base.view_tag());
        image_view.to_init();
    }
}

impl Default for KRImageViewWrapper {
    fn default() -> Self {
        KRImageViewWrapper::new()
    }
}

impl ViewHooks for KRImageViewWrapper {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn did_init(&self) {
        let placeholder = KRImageView::create();
        let image = KRImageView::create();
        self.init_image_view(&placeholder);
        self.init_image_view(&image);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.placeholder = Some(placeholder);
        state.image = Some(image);
    }

    fn reuse_enable(&self) -> bool {
        true
    }

    fn did_move_to_parent_view(&self) {
        let (placeholder, image, insert) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let insert = !state.did_insert_image_view;
            state.did_insert_image_view = true;
            (state.placeholder.clone(), state.image.clone(), insert)
        };
        if insert {
            if let Some(placeholder) = &placeholder {
                self.base.to_insert_sub_render_view(placeholder.as_ref(), -1);
            }
            if let Some(image) = &image {
                self.base.to_insert_sub_render_view(image.as_ref(), -1);
            }
        }
        let tag = self.base.view_tag();
        for view in [image, placeholder].into_iter().flatten() {
            view.set_view_tag(tag);
        }
    }

    fn on_destroy(&self) {
        let (placeholder, image) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.placeholder.take(), state.image.take())
        };
        if let Some(placeholder) = placeholder {
            placeholder.to_destroy();
        }
        if let Some(image) = image {
            image.to_destroy();
        }
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(image) = &state.image else { return false };
        let mut handled = image.set_prop(key, value, event.clone());
        if let Some(placeholder) = &state.placeholder {
            if key == PROP_RESIZE {
                placeholder.set_prop(key, value, event);
            } else if key == PROP_PLACEHOLDER {
                placeholder.set_prop(PROP_SRC, value, event);
                handled = true;
            }
        }
        handled
    }

    fn reset_prop(&self, key: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut handled = state.image.as_ref().is_some_and(|image| image.reset_prop(key));
        if let Some(placeholder) = &state.placeholder {
            if key == PROP_RESIZE {
                placeholder.reset_prop(PROP_RESIZE);
            } else if key == PROP_PLACEHOLDER {
                placeholder.reset_prop(PROP_SRC);
                handled = true;
            }
        }
        handled
    }

    fn set_render_view_frame(&self, frame: &Rect) {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let child_frame = Rect::new(0.0, 0.0, frame.width, frame.height);
        for view in [state.image.as_ref(), state.placeholder.as_ref()].into_iter().flatten() {
            node::set_frame(view.node(), &child_frame);
        }
    }
}

impl View for KRImageViewWrapper {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base.set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base.view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base.set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base.view_tag()
    }
    fn instance_id(&self) -> String {
        self.base.instance_id()
    }
    fn to_init(&self) {
        self.base.to_init();
    }
    fn to_destroy(&self) {
        self.base.to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base.to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base.to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base.to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base.can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base.hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        self.base.set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base.call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base.hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base.node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(&self.base)
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base.parent_view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sources_in_the_cpp_order() {
        assert_eq!(classify_src("data:image/png;base64,AAA"), ImageSrcType::Base64);
        assert_eq!(classify_src("data:image_Md5_Pixelmap_abc"), ImageSrcType::Base64);
        assert_eq!(classify_src("https://a/b.png"), ImageSrcType::Network);
        assert_eq!(classify_src("http://a/b.png"), ImageSrcType::Network);
        assert_eq!(classify_src("file:///data/a.png"), ImageSrcType::File);
        assert_eq!(classify_src("assets://a.png"), ImageSrcType::Assets);
        assert_eq!(classify_src("media_png"), ImageSrcType::Unknown);
        assert_eq!(classify_src(""), ImageSrcType::Unknown);
    }

    #[test]
    fn color_filter_uses_stof_prefix_rules() {
        assert_eq!(color_filter_matrix("1|2.5|x|-3|"), vec![1.0, 2.5, 0.0, -3.0, 0.0]);
        assert_eq!(color_filter_matrix("1.5abc"), vec![1.5]);
        assert!(color_filter_matrix("").is_empty());
    }

    #[test]
    fn view_context_boxes_instance_and_tag_like_krviewcontext() {
        assert_eq!(stoi_prefix("12345"), 12345);
        assert_eq!(stoi_prefix("12a"), 12);
        assert_eq!(stoi_prefix(""), 0);
        let ctx = view_context("7", 9);
        assert_eq!((ctx & 0xffff_ffff) as u32 as i32, 7);
        assert_eq!((ctx >> 32) as u32 as i32, 9);
        let negative = view_context("1", -2);
        assert_eq!((negative >> 32) as u32 as i32, -2);
    }

}
