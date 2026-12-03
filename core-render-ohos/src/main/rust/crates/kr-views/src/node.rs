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

//! ArkUI node helpers: the `ArkUINativeNodeAPI` vtable (with the Rust node
//! liveness registry, `kr_core::node_registry`) and the
//! `kuikly::util::UpdateNode*` subset the base props use. Attribute items
//! are built with safe helpers; the `unsafe` blocks only call the NDK.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;

use kr_ffi::bindings::arkui::*;
use kr_ffi::bindings::media::{NativeResourceManager, OH_ResourceManager_GetStringByName};
use kr_util::{convert_split, convert_to_float, convert_to_hex_color};
use kr_util::{LinearGradient, TransformParser};

use kr_core::view::{Point, Rect};

pub type Node = ArkUI_NodeHandle;

/// `KRBorderRadiuses`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BorderRadiuses {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_left: f32,
    pub bottom_right: f32,
}

impl BorderRadiuses {
    /// `ConverToBorderRadiuses`: `"tl,tr,bl,br"`.
    pub fn parse(s: &str) -> BorderRadiuses {
        let parts = convert_split(s, ",");
        let at = |i: usize| parts.get(i).map(|v| convert_to_float(v)).unwrap_or(0.0);
        BorderRadiuses {
            top_left: at(0),
            top_right: at(1),
            bottom_left: at(2),
            bottom_right: at(3),
        }
    }

    pub fn is_all_zero(&self) -> bool {
        self.top_left == 0.0 && self.top_right == 0.0 && self.bottom_left == 0.0 && self.bottom_right == 0.0
    }
}

pub const ARKUI_OK: i32 = ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR as i32;

fn module_interface(kind: ArkUI_NativeAPIVariantKind, name: &[u8]) -> *mut c_void {
    let name = CStr::from_bytes_with_nul(name).expect("static NUL-terminated name");
    // SAFETY: queries a module interface by its documented struct name.
    let ptr = unsafe { OH_ArkUI_QueryModuleInterfaceByName(kind, name.as_ptr()) };
    if ptr.is_null() {
        kr_ffi::hilog::error(&format!(
            "ArkUI module interface unavailable: kind={kind} name={}",
            name.to_string_lossy()
        ));
    }
    ptr
}

/// Resolves a module interface once (address only; the vtable struct is
/// neither `Send` nor `Sync`, callers use it on the main thread).
fn api_address(kind: ArkUI_NativeAPIVariantKind, name: &[u8]) -> usize {
    static NODE: OnceLock<usize> = OnceLock::new();
    static GESTURE: OnceLock<usize> = OnceLock::new();
    static ANIMATE: OnceLock<usize> = OnceLock::new();
    let slot = if kind == ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_NODE {
        &NODE
    } else if kind == ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_GESTURE {
        &GESTURE
    } else {
        &ANIMATE
    };
    // A lookup that is not ready yet is retried on the next call.
    match slot.get() {
        Some(&address) if address != 0 => address,
        _ => {
            let address = module_interface(kind, name) as usize;
            if address != 0 {
                let _ = slot.set(address);
            }
            address
        }
    }
}

/// `GetNodeApi()` (`ArkUINativeNodeAPI::impl_`).
pub fn node_api() -> &'static ArkUI_NativeNodeAPI_1 {
    let ptr = api_address(
        ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_NODE,
        b"ArkUI_NativeNodeAPI_1\0",
    ) as *const ArkUI_NativeNodeAPI_1;
    assert!(!ptr.is_null(), "ArkUI_NativeNodeAPI_1 unavailable");
    // SAFETY: the module interface lives for the process.
    unsafe { &*ptr }
}

/// `GetGestureApi()`.
pub fn gesture_api() -> &'static ArkUI_NativeGestureAPI_1 {
    let ptr = api_address(
        ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_GESTURE,
        b"ArkUI_NativeGestureAPI_1\0",
    ) as *const ArkUI_NativeGestureAPI_1;
    assert!(!ptr.is_null(), "ArkUI_NativeGestureAPI_1 unavailable");
    // SAFETY: the module interface lives for the process.
    unsafe { &*ptr }
}

/// `GetAnimateApi()`.
pub fn animate_api() -> &'static ArkUI_NativeAnimateAPI_1 {
    let ptr = api_address(
        ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_ANIMATE,
        b"ArkUI_NativeAnimateAPI_1\0",
    ) as *const ArkUI_NativeAnimateAPI_1;
    assert!(!ptr.is_null(), "ArkUI_NativeAnimateAPI_1 unavailable");
    // SAFETY: the module interface lives for the process.
    unsafe { &*ptr }
}

/// `ArkUI_NativeGestureAPI_2`: the interrupter variant with user data
/// (API 18); `gesture_api()` covers everything older.
pub fn gesture_api2() -> Option<&'static ArkUI_NativeGestureAPI_2> {
    static API: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    if API.load(Ordering::Acquire).is_null() {
        let ptr = module_interface(
            ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_GESTURE,
            b"ArkUI_NativeGestureAPI_2\0",
        );
        API.store(ptr, Ordering::Release);
    }
    let ptr = API.load(Ordering::Acquire) as *const ArkUI_NativeGestureAPI_2;
    // SAFETY: the module interface lives for the process; callers use it
    // on the main thread only.
    (!ptr.is_null()).then(|| unsafe { &*ptr })
}

/// Resolves an `OH_*` symbol that is weak in C++ (newer API levels). Returns
/// NULL-able so a missing symbol never breaks loading on older systems.
pub fn weak_symbol(name: &[u8]) -> *mut c_void {
    let name = CStr::from_bytes_with_nul(name).expect("static NUL-terminated name");
    // SAFETY: dlsym with a static name; RTLD_DEFAULT searches loaded libs.
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) }
}

pub(crate) fn position_to_parent_fn() -> Option<unsafe extern "C" fn(ArkUI_NodeHandle, *mut ArkUI_IntOffset) -> i32> {
    let p = weak_symbol(b"OH_ArkUI_NodeUtils_GetPositionToParent\0");
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(ArkUI_NodeHandle, *mut ArkUI_IntOffset) -> i32>(p) })
}

pub(crate) fn layout_size_fn() -> Option<unsafe extern "C" fn(ArkUI_NodeHandle, *mut ArkUI_IntSize) -> i32> {
    let p = weak_symbol(b"OH_ArkUI_NodeUtils_GetLayoutSize\0");
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(ArkUI_NodeHandle, *mut ArkUI_IntSize) -> i32>(p) })
}

pub(crate) fn child_with_expand_mode_fn() -> Option<unsafe extern "C" fn(ArkUI_NodeHandle, i32, *mut ArkUI_NodeHandle, u32) -> i32> {
    let p = weak_symbol(b"OH_ArkUI_NodeUtils_GetChildWithExpandMode\0");
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(ArkUI_NodeHandle, i32, *mut ArkUI_NodeHandle, u32) -> i32>(p) })
}

pub(crate) fn interrupter_user_data_fn() -> Option<unsafe extern "C" fn(*mut ArkUI_GestureInterruptInfo) -> *mut c_void> {
    let p = weak_symbol(b"OH_ArkUI_GestureInterrupter_GetUserData\0");
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut ArkUI_GestureInterruptInfo) -> *mut c_void>(p) })
}

pub(crate) fn changed_pointer_id_fn() -> Option<unsafe extern "C" fn(*const ArkUI_UIInputEvent, *mut u32) -> i32> {
    let p = weak_symbol(b"OH_ArkUI_PointerEvent_GetChangedPointerId\0");
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const ArkUI_UIInputEvent, *mut u32) -> i32>(p) })
}

// ---- attribute items ----

pub(crate) fn num(v: f32) -> ArkUI_NumberValue {
    ArkUI_NumberValue { f32_: v }
}

pub(crate) fn num_i(v: i32) -> ArkUI_NumberValue {
    ArkUI_NumberValue { i32_: v }
}

pub(crate) fn num_u(v: u32) -> ArkUI_NumberValue {
    ArkUI_NumberValue { u32_: v }
}

pub(crate) fn nums(values: &[ArkUI_NumberValue]) -> ArkUI_AttributeItem {
    ArkUI_AttributeItem {
        value: values.as_ptr(),
        size: values.len() as i32,
        string: ptr::null(),
        object: ptr::null_mut(),
    }
}

pub(crate) fn string_item(s: &CStr) -> ArkUI_AttributeItem {
    ArkUI_AttributeItem {
        value: ptr::null(),
        size: 0,
        string: s.as_ptr(),
        object: ptr::null_mut(),
    }
}

pub(crate) fn set_attribute(node: Node, attribute: ArkUI_NodeAttributeType, item: &ArkUI_AttributeItem) {
    if node.is_null() {
        return;
    }
    if let Some(set) = node_api().setAttribute {
        // SAFETY: node is live (main thread); item lives for the call.
        unsafe { set(node, attribute, item) };
    }
}

pub(crate) fn reset_attribute(node: Node, attribute: ArkUI_NodeAttributeType) {
    if node.is_null() {
        return;
    }
    if let Some(reset) = node_api().resetAttribute {
        // SAFETY: node is live.
        unsafe { reset(node, attribute) };
    }
}

// ---- node tree ----

pub fn create_node(ty: ArkUI_NodeType) -> Node {
    let node = match node_api().createNode {
        // SAFETY: plain NDK call; `ty` is a valid node type.
        Some(create) => unsafe { create(ty) },
        None => return ptr::null_mut(),
    };
    // Registered like the C++ `ArkUINativeNodeAPI::createNode` did, so the
    // C++ island's liveness checks accept the nodes Rust created.
    kr_core::node_registry::register(node as *mut c_void);
    node
}

/// `KRMainThread::RunOnMainThreadForNextLoop(disposeNode)`: a node is never
/// freed in the frame that may still dispatch a touch to it.
pub fn dispose_node(node: Node) {
    if node.is_null() {
        return;
    }
    // The handle is an address (a typed pointer is not `Send`).
    let node = node as usize;
    kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
        dispose_node_now(node as Node);
    }));
}

/// `ArkUINativeNodeAPI::disposeNode`: forgets the node, then frees it
/// (only when it was registered, like the C++ wrapper). Main thread.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn dispose_node_now(node: Node) {
    if node.is_null() || !kr_core::node_registry::unregister(node as *mut c_void) {
        return;
    }
    if let Some(dispose) = node_api().disposeNode {
        // SAFETY: the node was created by `create_node` / adopted from
        // ArkTS and is detached from the tree by now.
        unsafe { dispose(node) };
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn add_child(parent: Node, child: Node) {
    if let Some(f) = node_api().addChild {
        // SAFETY: both handles are live.
        unsafe { f(parent, child) };
    }
}

/// `ArkUINativeNodeAPI::insertChildAt` (`InsertChildNode`).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn insert_child_at(parent: Node, child: Node, index: i32) {
    if let Some(f) = node_api().insertChildAt {
        // SAFETY: both handles are live.
        unsafe { f(parent, child, index) };
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn remove_child(parent: Node, child: Node) {
    if parent.is_null() || child.is_null() {
        return;
    }
    if let Some(f) = node_api().removeChild {
        // SAFETY: both handles are live.
        unsafe { f(parent, child) };
    }
}

pub(crate) fn total_child_count(node: Node) -> u32 {
    if node.is_null() {
        return 0;
    }
    // SAFETY: node is live.
    unsafe { node_api().getTotalChildCount.map_or(0, |f| f(node)) }
}

pub(crate) fn parent(node: Node) -> Node {
    if node.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: node is live.
    unsafe { node_api().getParent.map_or(ptr::null_mut(), |f| f(node)) }
}

pub(crate) fn child_at(node: Node, index: i32) -> Node {
    if node.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: node is live.
    unsafe { node_api().getChildAt.map_or(ptr::null_mut(), |f| f(node, index)) }
}

/// `IKRRenderViewExport::GetChildCount`: direct children (NOT_EXPAND when
/// the API is available), the touch interrupter is excluded by the caller.
pub(crate) fn child_count(node: Node) -> i32 {
    if node.is_null() {
        return 0;
    }
    if let Some(f) = child_with_expand_mode_fn() {
        let mut count = 0;
        loop {
            let mut child: Node = ptr::null_mut();
            // SAFETY: node is live; `child` is an out parameter.
            if unsafe { f(node, count, &mut child, 0) } != ARKUI_OK || child.is_null() {
                break;
            }
            count += 1;
        }
        return count;
    }
    total_child_count(node) as i32
}

/// `GetNodeSizePx`.
pub(crate) fn size_px(node: Node) -> ArkUI_IntSize {
    let mut size = ArkUI_IntSize { width: 0, height: 0 };
    if let Some(f) = layout_size_fn() {
        if !node.is_null() {
            // SAFETY: node is live; `size` is an out parameter.
            unsafe { f(node, &mut size) };
        }
    }
    size
}

/// `ConvertPointToAncestorCoordinate` (offsets in vp).
pub(crate) fn point_to_ancestor(point: Point, node: Node, ancestor: Node) -> Point {
    let Some(get_offset) = position_to_parent_fn() else { return point };
    let mut current = node;
    let (mut ox, mut oy) = (0.0f32, 0.0f32);
    if current == ancestor {
        return Point::default();
    }
    loop {
        let mut offset = ArkUI_IntOffset { x: 0, y: 0 };
        // SAFETY: `current` is live; `offset` is an out parameter.
        if unsafe { get_offset(current, &mut offset) } == ARKUI_OK {
            ox += offset.x as f32 / dpi();
            oy += offset.y as f32 / dpi();
        }
        if current == ancestor {
            break;
        }
        current = parent(current);
        if current.is_null() || current == ancestor {
            break;
        }
    }
    Point::new(point.x + ox, point.y + oy)
}

// ---- KRConfig ----

static DPI: OnceLock<f64> = OnceLock::new();

/// `KRConfig::GetDpi()` once a root view set it (`Root::dpi`).
pub fn set_dpi(dpi: f64) {
    if dpi > 0.0 {
        let _ = DPI.set(dpi);
    }
}

pub fn dpi() -> f32 {
    *DPI.get_or_init(|| 3.0) as f32
}

// ---- kuikly::util::UpdateNode* ----

pub(crate) fn set_frame(node: Node, frame: &Rect) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_WIDTH, &nums(&[num(frame.width)]));
    set_attribute(node, ArkUI_NodeAttributeType_NODE_HEIGHT, &nums(&[num(frame.height)]));
    set_attribute(node, ArkUI_NodeAttributeType_NODE_POSITION, &nums(&[num(frame.x), num(frame.y)]));
}

pub(crate) fn set_background_color(node: Node, hex: u32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_BACKGROUND_COLOR, &nums(&[num_u(hex)]));
}

pub(crate) fn set_border_radius(node: Node, r: BorderRadiuses) {
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BORDER_RADIUS,
        &nums(&[num(r.top_left), num(r.top_right), num(r.bottom_left), num(r.bottom_right)]),
    );
}

pub(crate) fn set_opacity(node: Node, opacity: f64) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_OPACITY, &nums(&[num(opacity as f32)]));
}

pub(crate) fn set_visibility(node: Node, visibility: i32) {
    let show = if visibility != 0 { 0 } else { 2 };
    set_attribute(node, ArkUI_NodeAttributeType_NODE_VISIBILITY, &nums(&[num_i(show)]));
}

pub(crate) fn set_overflow(node: Node, overflow: i32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_CLIP, &nums(&[num_i(overflow)]));
}

pub(crate) fn set_z_index(node: Node, z_index: i32) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_Z_INDEX, &nums(&[num_i(z_index)]));
}

pub(crate) fn set_enabled(node: Node, enabled: bool) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_ENABLED, &nums(&[num_i(enabled as i32)]));
}

pub(crate) fn set_hit_test_mode(node: Node, mode: ArkUI_HitTestMode) {
    set_attribute(node, ArkUI_NodeAttributeType_NODE_HIT_TEST_BEHAVIOR, &nums(&[num_i(mode as i32)]));
}

/// `UpdateNodeBoxShadow`: `"x y radius color [fill]"`.
pub(crate) fn set_box_shadow(node: Node, css: &str) {
    let parts = convert_split(css, " ");
    let dpi = dpi();
    let x = parts.first().map(|v| convert_to_float(v)).unwrap_or(0.0) * dpi;
    let y = parts.get(1).map(|v| convert_to_float(v)).unwrap_or(0.0) * dpi;
    let radius = parts.get(2).map(|v| convert_to_float(v)).unwrap_or(0.0) * dpi;
    let color = parts.get(3).map(|v| convert_to_hex_color(v)).unwrap_or(0);
    let fill = if parts.len() > 4 && parts[4] == "0" { 0 } else { 1 };
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_CUSTOM_SHADOW,
        &nums(&[
            num(radius),
            num_i(0),
            num(x),
            num(y),
            num_i(ArkUI_ShadowType_ARKUI_SHADOW_TYPE_COLOR as i32),
            num_u(color),
            num_i(fill),
        ]),
    );
}

/// `UpdateNodeBorder`: `"width style color"`.
pub(crate) fn set_border(node: Node, css: &str) {
    let parts = convert_split(css, " ");
    let width = parts.first().map(|v| convert_to_float(v)).unwrap_or(0.0);
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BORDER_WIDTH,
        &nums(&[num(width), num(width), num(width), num(width)]),
    );
    let color = parts.get(2).map(|v| convert_to_hex_color(v)).unwrap_or(0);
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BORDER_COLOR,
        &nums(&[num_u(color), num_u(color), num_u(color), num_u(color)]),
    );
    let style = match parts.get(1).map(String::as_str).unwrap_or("") {
        "dotted" => ArkUI_BorderStyle_ARKUI_BORDER_STYLE_DOTTED,
        "dashed" => ArkUI_BorderStyle_ARKUI_BORDER_STYLE_DASHED,
        _ => ArkUI_BorderStyle_ARKUI_BORDER_STYLE_SOLID,
    };
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BORDER_STYLE,
        &nums(&[num_u(style), num_u(style), num_u(style), num_u(style)]),
    );
}

/// `UpdateNodeBackgroundImage`: a CSS linear gradient.
pub(crate) fn set_background_image(node: Node, css: &str) {
    let Some(gradient) = LinearGradient::parse_css(css) else { return };
    let mut stops: Vec<f32> = gradient.locations().to_vec();
    if let Some(last) = stops.last_mut() {
        *last = 1.0;
    }
    let color_stop = ArkUI_ColorStop {
        colors: gradient.colors().as_ptr(),
        stops: stops.as_mut_ptr(),
        size: gradient.colors().len() as i32,
    };
    let mut item = nums(&[
        ArkUI_NumberValue { i32_: 0 },
        num_i(gradient.ark_ui_direction()),
        num_i(0),
    ]);
    item.object = &color_stop as *const ArkUI_ColorStop as *mut c_void;
    set_attribute(node, ArkUI_NodeAttributeType_NODE_LINEAR_GRADIENT, &item);
}

/// `ConvertEulerToAxisAngle` (KRViewUtil.cpp).
fn euler_to_axis_angle(x_deg: f64, y_deg: f64, z_deg: f64) -> (f32, f32, f32, f32) {
    const EPSILON: f64 = 1e-10;
    const DEG_TO_RAD: f64 = std::f64::consts::PI / 180.0;
    if x_deg.abs() < EPSILON && y_deg.abs() < EPSILON {
        return (0.0, 0.0, 1.0, z_deg as f32);
    }
    if y_deg.abs() < EPSILON && z_deg.abs() < EPSILON {
        return (1.0, 0.0, 0.0, x_deg as f32);
    }
    if x_deg.abs() < EPSILON && z_deg.abs() < EPSILON {
        return (0.0, 1.0, 0.0, y_deg as f32);
    }
    let (rx, ry, rz) = (x_deg * DEG_TO_RAD / 2.0, y_deg * DEG_TO_RAD / 2.0, z_deg * DEG_TO_RAD / 2.0);
    let (cx, sx) = (rx.cos(), rx.sin());
    let (cy, sy) = (ry.cos(), ry.sin());
    let (cz, sz) = (rz.cos(), rz.sin());
    let w = cz * cy * cx + sz * sy * sx;
    let x = cz * cy * sx - sz * sy * cx;
    let y = cz * sy * cx + sz * cy * sx;
    let z = sz * cy * cx - cz * sy * sx;
    let norm = (w * w + x * x + y * y + z * z).sqrt();
    if norm < EPSILON {
        return (0.0, 0.0, 1.0, 0.0);
    }
    let (w, x, y, z) = (w / norm, x / norm, y / norm, z / norm);
    let total_angle = 2.0 * w.clamp(-1.0, 1.0).acos();
    if total_angle < EPSILON {
        return (0.0, 0.0, 1.0, 0.0);
    }
    let inv_sin = 1.0 / (total_angle / 2.0).sin();
    (
        (x * inv_sin) as f32,
        (y * inv_sin) as f32,
        (z * inv_sin) as f32,
        (total_angle * 180.0 / std::f64::consts::PI) as f32,
    )
}

/// `UpdateNodeTransform`: matrix (translation in px) + rotate, with the
/// anchor as transform centre.
pub(crate) fn set_transform(node: Node, css: &str, size: (f32, f32)) {
    let mut parser = TransformParser::new();
    if !parser.parse_from_css_transform(css) {
        return;
    }
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_TRANSFORM_CENTER,
        &nums(&[num(0.0), num(0.0), num(0.0), num(parser.anchor_x as f32), num(parser.anchor_y as f32)]),
    );
    let mut matrix = parser.matrix_with_no_rotate();
    matrix[12] *= size.0 as f64;
    matrix[13] *= size.1 as f64;
    let values: Vec<ArkUI_NumberValue> = matrix.iter().map(|v| num(*v as f32)).collect();
    set_attribute(node, ArkUI_NodeAttributeType_NODE_TRANSFORM, &nums(&values));
    let (ax, ay, az, angle) =
        euler_to_axis_angle(parser.rotate_x_angle, parser.rotate_y_angle, parser.rotate_angle);
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_ROTATE,
        &nums(&[num(ax), num(ay), num(az), num(angle), num(0.0)]),
    );
}

/// `UpdateNodeAccessibility`.
pub(crate) fn set_accessibility_text(node: Node, text: &str) {
    let text = CString::new(text).unwrap_or_default();
    set_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_TEXT, &string_item(&text));
}

/// `UpdateNodeAccessibilityRole`.
pub(crate) fn set_accessibility_role(node: Node, role: &str) {
    let node_type: Option<u32> = match role {
        "none" => {
            set_attribute(
                node,
                ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_MODE,
                &nums(&[num_i(ArkUI_AccessibilityMode_ARKUI_ACCESSIBILITY_MODE_DISABLED as i32)]),
            );
            reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ROLE);
            reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_GROUP);
            return;
        }
        "button" => Some(ArkUI_NodeType_ARKUI_NODE_BUTTON),
        "text" => Some(ArkUI_NodeType_ARKUI_NODE_TEXT),
        "image" => Some(ArkUI_NodeType_ARKUI_NODE_IMAGE),
        "checkbox" => Some(ArkUI_NodeType_ARKUI_NODE_CHECKBOX),
        // SEARCH maps to TEXT_INPUT (ArkUI_NodeType has no SEARCH).
        "search" => Some(ArkUI_NodeType_ARKUI_NODE_TEXT_INPUT),
        _ => None,
    };
    let Some(node_type) = node_type else {
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ROLE);
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_MODE);
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_GROUP);
        return;
    };
    reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_MODE);
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ROLE,
        &nums(&[num_u(node_type)]),
    );
    set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_GROUP,
        &nums(&[num_i(1)]),
    );
}

/// `FetchAccessibilityHint`: process-wide cache of the two resource strings.
fn accessibility_hint(res_mgr: *mut c_void, clickable: bool) -> String {
    static HINTS: OnceLock<(String, String)> = OnceLock::new();
    HINTS.get_or_init(|| {
        let mut result = (String::new(), String::new());
        if !res_mgr.is_null() {
            let read = |name: &str| -> String {
                let name = CString::new(name).expect("static name");
                let mut value: *mut c_char = ptr::null_mut();
                // SAFETY: res_mgr is the app's NativeResourceManager; the
                // string is owned by the caller (free).
                let err = unsafe {
                    OH_ResourceManager_GetStringByName(
                        res_mgr as *const NativeResourceManager,
                        name.as_ptr(),
                        &mut value,
                    )
                };
                if err == 0 && !value.is_null() {
                    // SAFETY: NUL-terminated string owned by this call.
                    let s = unsafe { CStr::from_ptr(value) }.to_string_lossy().into_owned();
                    // SAFETY: allocated by the resource manager with malloc.
                    unsafe { libc::free(value as *mut c_void) };
                    return s;
                }
                String::new()
            };
            result = (read("kuikly_a11y_hint_clickable"), read("kuikly_a11y_hint_long_clickable"));
        }
        result
    });
    if clickable {
        HINTS.get().map(|h| h.0.clone()).unwrap_or_default()
    } else {
        HINTS.get().map(|h| h.1.clone()).unwrap_or_default()
    }
}

/// `UpdateNodeAccessibilityActions`: `"<clickable> <longClickable>"`.
pub(crate) fn set_accessibility_actions(node: Node, info: &str, res_mgr: *mut c_void) {
    let bytes = info.as_bytes();
    let clickable = bytes.first() == Some(&b'1');
    let long_clickable = bytes.len() >= 3 && bytes[2] == b'1';
    let mut actions = 0u32;
    if clickable {
        actions |= ArkUI_AccessibilityActionType_ARKUI_ACCESSIBILITY_ACTION_CLICK;
    }
    if long_clickable {
        actions |= ArkUI_AccessibilityActionType_ARKUI_ACCESSIBILITY_ACTION_LONG_CLICK;
    }
    if actions == 0 {
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ACTIONS);
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_DESCRIPTION);
        return;
    }
    set_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ACTIONS, &nums(&[num_u(actions)]));
    if res_mgr.is_null() {
        return;
    }
    let mut hint = if clickable { accessibility_hint(res_mgr, true) } else { String::new() };
    if long_clickable {
        let long_hint = accessibility_hint(res_mgr, false);
        if !hint.is_empty() && !long_hint.is_empty() {
            hint.push('\u{ff0c}');
        }
        hint.push_str(&long_hint);
    }
    if hint.is_empty() {
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_DESCRIPTION);
    } else {
        let hint = CString::new(hint).unwrap_or_default();
        set_attribute(node, ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_DESCRIPTION, &string_item(&hint));
    }
}

/// `UpdateNodeClipPath` (an empty command resets the shape).
pub(crate) fn set_clip_path(node: Node, width: f32, height: f32, path: &str) {
    if path.is_empty() {
        reset_attribute(node, ArkUI_NodeAttributeType_NODE_CLIP_SHAPE);
        return;
    }
    let path = CString::new(path).unwrap_or_default();
    let mut item = nums(&[num_i(ArkUI_ClipType_ARKUI_CLIP_TYPE_PATH as i32), num(width), num(height)]);
    item.string = path.as_ptr();
    set_attribute(node, ArkUI_NodeAttributeType_NODE_CLIP_SHAPE, &item);
}

/// `SetViewTag` also stamps `NODE_ID` with the Kuikly node id so ArkTS can
/// match a CAPI node (`IKRRenderViewExport::SetViewTag`).
pub(crate) fn set_node_id(node: Node, id: &str) {
    let id = CString::new(id).unwrap_or_default();
    set_attribute(node, ArkUI_NodeAttributeType_NODE_ID, &string_item(&id));
}

/// `ConvertToPathCommand`: Kuikly path commands (vp) to an SVG path (px).
pub fn convert_to_path_command(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let parts = convert_split(path, " ");
    let dpi = dpi();
    let f = |i: usize| parts.get(i).map(|v| convert_to_float(v)).unwrap_or(0.0);
    let mut out = String::new();
    let mut index = 0;
    while index < parts.len() {
        let command = parts[index].as_str();
        match command {
            "M" | "L" => {
                if parts.len() < index + 3 {
                    break;
                }
                out.push_str(&format!("{command}{},{}", f(index + 1) * dpi, f(index + 2) * dpi));
                index += 3;
            }
            "R" => {
                if parts.len() < index + 7 {
                    break;
                }
                let (cx, cy, radius) = (f(index + 1) * dpi, f(index + 2) * dpi, f(index + 3) * dpi);
                let start_angle = f(index + 4) * 180.0 / std::f32::consts::PI;
                let end_angle = f(index + 5) * 180.0 / std::f32::consts::PI;
                let ccw = parts[index + 6] == "1";
                let mut sweep = end_angle - start_angle;
                if ccw {
                    // Counter-clockwise: the sweep ends up in (-720, 0].
                    if sweep > 0.0 || sweep <= -720.0 {
                        sweep = (sweep % 360.0) - 360.0;
                    }
                } else if !(0.0..720.0).contains(&sweep) {
                    // Clockwise: the sweep ends up in [0, 720).
                    sweep = (sweep % 360.0) + 360.0;
                }
                let rad = std::f32::consts::PI / 180.0;
                let (start_x, start_y) = (
                    cx + radius * (start_angle * rad).cos(),
                    cy + radius * (start_angle * rad).sin(),
                );
                let (end_x, end_y) = (cx + radius * (end_angle * rad).cos(), cy + radius * (end_angle * rad).sin());
                let sweep_flag = if ccw { '0' } else { '1' };
                out.push_str(&format!(
                    "{}{},{}",
                    if index == 0 { 'M' } else { 'L' },
                    start_x,
                    start_y
                ));
                if sweep.abs() < 360.0 {
                    let large_arc = if sweep.abs() < 180.0 { '0' } else { '1' };
                    out.push_str(&format!(
                        "A{},{} 0 {} {} {},{}",
                        radius, radius, large_arc, sweep_flag, end_x, end_y
                    ));
                } else {
                    let half = sweep * 0.5;
                    let (mid_x, mid_y) = (
                        cx + radius * ((start_angle + half) * rad).cos(),
                        cy + radius * ((start_angle + half) * rad).sin(),
                    );
                    out.push_str(&format!(
                        "A{},{} 0 1 {} {},{}",
                        radius, radius, sweep_flag, mid_x, mid_y
                    ));
                    out.push_str(&format!("A{},{} 0 1 {} {},{}", radius, radius, sweep_flag, end_x, end_y));
                }
                index += 7;
            }
            "Z" => {
                out.push('Z');
                index += 1;
            }
            "Q" => {
                if parts.len() < index + 5 {
                    break;
                }
                out.push_str(&format!(
                    "Q{},{} {},{}",
                    f(index + 1) * dpi,
                    f(index + 2) * dpi,
                    f(index + 3) * dpi,
                    f(index + 4) * dpi
                ));
                index += 5;
            }
            "C" => {
                if parts.len() < index + 7 {
                    break;
                }
                out.push_str(&format!(
                    "C{},{} {},{} {},{}",
                    f(index + 1) * dpi,
                    f(index + 2) * dpi,
                    f(index + 3) * dpi,
                    f(index + 4) * dpi,
                    f(index + 5) * dpi,
                    f(index + 6) * dpi
                ));
                index += 7;
            }
            _ => {
                kr_ffi::hilog::error(&format!("[ClipPath] Unknown path command: {command}"));
                return String::new();
            }
        }
    }
    out
}

/// `ARKUI_NOT_EXPAND` (`OH_ArkUI_NodeUtils_GetChildWithExpandMode`).
pub const ARKUI_NOT_EXPAND: u32 = 0;

/// Keeps `c_int` in scope for attribute enums (`ArkUI_NodeAttributeType`).
pub type AttrType = c_int;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_radius_order_follows_krborderradiuses() {
        let r = BorderRadiuses::parse("1,2,3,4");
        assert_eq!((r.top_left, r.top_right, r.bottom_left, r.bottom_right), (1.0, 2.0, 3.0, 4.0));
        assert!(BorderRadiuses::default().is_all_zero());
    }

    #[test]
    fn path_command_scales_by_dpi_and_normalises_arcs() {
        set_dpi(2.0);
        assert_eq!(convert_to_path_command("M 1 2 L 3 4 Z"), "M2,4L6,8Z");
        assert_eq!(convert_to_path_command("Q 1 2 3 4"), "Q2,4 6,8");
        assert_eq!(convert_to_path_command("C 1 2 3 4 5 6"), "C2,4 6,8 10,12");
        let arc = convert_to_path_command("R 0 0 10 0 1.5707963 0");
        assert!(arc.starts_with("M20,0A20,20 0 0 1 "), "{arc}");
        assert_eq!(convert_to_path_command("X 1"), "");
    }

    #[test]
    fn euler_axis_angle_special_cases() {
        assert_eq!(euler_to_axis_angle(0.0, 0.0, 30.0), (0.0, 0.0, 1.0, 30.0));
        assert_eq!(euler_to_axis_angle(30.0, 0.0, 0.0), (1.0, 0.0, 0.0, 30.0));
        assert_eq!(euler_to_axis_angle(0.0, 30.0, 0.0), (0.0, 1.0, 0.0, 30.0));
    }
}
