//! `KRAnyData` C API (`api/include/Kuikly/KRAnyData.h`, the S2 contract).
//!
//! A `KRAnyData` is a `void *` to a Rust-owned [`AnyData`] record: one
//! `kr_json::Json` value (absent for `KRAnyDataCreate()`), the UTF-8 cache for
//! UTF-16 strings and the arena of borrowed child records. Children are boxed
//! so their addresses stay valid for the parent's lifetime, like the C++
//! `KRAnyDataInternal::Borrow` did.

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

use kr_json::{Json, JsonRef, JsonType};

/// `KRAnyData` handle (`void *` to an [`AnyData`]).
pub type KRAnyData = *mut c_void;

/// `KRAnDataErrorCode`.
pub const KRANYDATA_SUCCESS: c_int = 0;
pub const KRANYDATA_NULL_INPUT: c_int = 1;
pub const KRANYDATA_NULL_OUTPUT: c_int = 2;
pub const KRANYDATA_OUT_OF_INDEX: c_int = 3;
pub const KRANYDATA_TYPE_MISMATCH: c_int = 4;
pub const KRANYDATA_INVALID_PARAM: c_int = 5;
pub const KRANYDATA_KEY_NOT_FOUND: c_int = 6;

/// `KRAnyDataMapVisitor`; may unwind a C++ exception back through Rust.
pub type KRAnyDataMapVisitor = Option<
    unsafe extern "C-unwind" fn(key: *const c_char, value: KRAnyData, user_data: *mut c_void),
>;

struct AnyData {
    /// `None` is the "empty" state of `KRAnyDataCreate()` (not JSON null).
    value: Option<Json>,
    // Boxed on purpose: handles handed to C must survive Vec reallocation.
    #[allow(clippy::vec_box)]
    borrowed: RefCell<Vec<Box<AnyData>>>,
    utf8_cache: RefCell<Option<CString>>,
}

impl AnyData {
    fn new(value: Option<Json>) -> AnyData {
        AnyData {
            value,
            borrowed: RefCell::new(Vec::new()),
            utf8_cache: RefCell::new(None),
        }
    }

    fn into_handle(self) -> KRAnyData {
        Box::into_raw(Box::new(self)) as KRAnyData
    }

    /// Keeps `child` alive in this record's arena and returns its handle.
    fn borrow(&self, child: JsonRef<'_>) -> KRAnyData {
        let owned = Box::new(AnyData::new(Some(child.retain())));
        let handle = &*owned as *const AnyData as KRAnyData;
        self.borrowed.borrow_mut().push(owned);
        handle
    }

    /// UTF-8 view of a string value; UTF-16 payloads are cached so the
    /// pointer stays valid. `null` for missing values and non-strings.
    fn utf8(&self) -> *const c_char {
        let Some(value) = &self.value else {
            return std::ptr::null();
        };
        let r = value.as_ref();
        match r.ty() {
            JsonType::String => match r.as_str() {
                Some(s) => s.as_ptr() as *const c_char,
                None => self.cache(&r.to_string_lossy()),
            },
            JsonType::Utf16String => {
                let text = match r.as_utf16() {
                    Some(units) => String::from_utf16_lossy(units),
                    None => String::new(),
                };
                self.cache(&text)
            }
            _ => std::ptr::null(),
        }
    }

    fn cache(&self, text: &str) -> *const c_char {
        let mut cache = self.utf8_cache.borrow_mut();
        let cached = cache.get_or_insert_with(|| {
            // An interior NUL truncates like `std::string::c_str()` did.
            CString::new(text.split('\0').next().unwrap_or_default()).unwrap_or_default()
        });
        cached.as_ptr()
    }
}

/// # Safety
/// `data` must be null or a handle from this module that has not been destroyed.
unsafe fn record(data: KRAnyData) -> Option<&'static AnyData> {
    (data as *const AnyData).as_ref()
}

/// # Safety
/// `data` must be null or a live handle.
unsafe fn value(data: KRAnyData) -> Option<JsonRef<'static>> {
    record(data)?.value.as_ref().map(Json::as_ref)
}

/// # Safety
/// `data` must be null or a live handle.
unsafe fn is_type(data: KRAnyData, check: fn(JsonType) -> bool) -> bool {
    value(data).is_some_and(|r| check(r.ty()))
}

/// UTF-8 text of a string value (`KRRenderValue::toAsciiString` for strings).
fn string_text(r: JsonRef<'_>) -> String {
    if let Some(s) = r.as_str() {
        return s.to_owned();
    }
    match r.as_utf16() {
        Some(units) => String::from_utf16_lossy(units),
        None => String::new(),
    }
}

/// `std::stoll`: longest integer prefix; `None` when there are no digits or
/// the value overflows (both throw in C++, which the caller turns into 0).
fn stoll(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let negative = i < bytes.len() && bytes[i] == b'-';
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let start = i;
    let mut magnitude: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        magnitude = magnitude
            .checked_mul(10)?
            .checked_add((bytes[i] - b'0') as i64)?;
        i += 1;
    }
    if i == start {
        return None;
    }
    Some(if negative { -magnitude } else { magnitude })
}

/// `std::stod`: longest decimal float prefix (no hex floats); `None` when
/// there is no number or the value overflows.
fn stod(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let start = i;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let lower = s[start..].to_ascii_lowercase();
    for word in ["infinity", "inf", "nan"] {
        if lower[i - start..].starts_with(word) {
            let end = i - start + word.len();
            return s[start..start + end].parse().ok();
        }
    }
    let mut digits = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < bytes.len() && (bytes[i] | 0x20) == b'e' {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    match s[start..i].parse::<f64>() {
        Ok(v) if v.is_finite() => Some(v),
        _ => None,
    }
}

/// `KRRenderValue::toLong`.
fn to_long(r: JsonRef<'_>) -> i64 {
    match r.ty() {
        JsonType::String | JsonType::Utf16String => stoll(&string_text(r)).unwrap_or(0),
        JsonType::Bool => i64::from(r.to_bool(false)),
        _ => r.to_int(0),
    }
}

/// `KRRenderValue::toDouble`.
fn to_double(r: JsonRef<'_>) -> f64 {
    match r.ty() {
        JsonType::String | JsonType::Utf16String => {
            let text = string_text(r);
            if text.is_empty() {
                0.0
            } else {
                stod(&text).unwrap_or(0.0)
            }
        }
        JsonType::Bool => {
            if r.to_bool(false) {
                1.0
            } else {
                0.0
            }
        }
        _ => r.to_double(0.0),
    }
}

/// `KRRenderValue::toBool`.
fn to_bool(r: JsonRef<'_>) -> bool {
    if r.is_bool() {
        r.to_bool(false)
    } else {
        to_double(r) != 0.0
    }
}

/// `KRRenderValue::toFloat` (NaN collapses to 0).
fn to_float(r: JsonRef<'_>) -> f32 {
    let f = to_double(r) as f32;
    if f.is_nan() {
        0.0
    } else {
        f
    }
}

/// Rebuilds `src` as a fresh array, optionally replacing `index` (set) or
/// appending `extra` (add). Children are retained unchanged.
fn copy_array(src: JsonRef<'_>, replace: Option<(usize, &Json)>, extra: Option<&Json>) -> Json {
    let mut out = Json::array();
    for i in 0..src.size() {
        let Some(child) = src.at(i) else {
            continue;
        };
        let child = match replace {
            Some((idx, value)) if idx == i => value.clone(),
            _ => child.retain(),
        };
        out.array_append(&child);
    }
    if let Some(value) = extra {
        out.array_append(value);
    }
    out
}

/// Shared prologue of `KRAnyDataSetArrayElement` / `KRAnyDataAddArrayElement`.
///
/// # Safety
/// Both handles must be null or live.
unsafe fn array_args(
    data: KRAnyData,
    value: KRAnyData,
) -> Result<(&'static mut AnyData, Json), c_int> {
    let Some(target) = (data as *mut AnyData).as_mut() else {
        return Err(KRANYDATA_NULL_INPUT);
    };
    let Some(source) = record(value) else {
        return Err(KRANYDATA_NULL_INPUT);
    };
    if target.value.is_none() {
        target.value = Some(Json::null());
    }
    if !target.value.as_ref().is_some_and(|v| v.as_ref().is_array()) {
        return Err(KRANYDATA_TYPE_MISMATCH);
    }
    // An empty source (KRAnyDataCreate()) becomes JSON null, as the C++
    // copy path did through KRRenderValue::Build(Array).
    let element = match &source.value {
        Some(v) => v.clone(),
        None => Json::null(),
    };
    Ok((target, element))
}

fn c_str_or_empty<'a>(ptr: *const c_char) -> std::borrow::Cow<'a, str> {
    if ptr.is_null() {
        std::borrow::Cow::Borrowed("")
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy()
    }
}

// ---- exports ----

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsString(data: KRAnyData) -> bool {
    is_type(data, |t| {
        matches!(t, JsonType::String | JsonType::Utf16String)
    })
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsInt(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Int)
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsLong(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Long)
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsFloat(data: KRAnyData) -> bool {
    is_type(data, |t| matches!(t, JsonType::Float | JsonType::Double))
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsBool(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Bool)
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsBytes(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Bytes)
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsArray(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Array)
}

/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataIsMap(data: KRAnyData) -> bool {
    is_type(data, |t| t == JsonType::Object)
}

/// # Safety
/// `data` must be null or a live handle; `user_data` must be valid for `visitor`.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataVisitMap(
    data: KRAnyData,
    visitor: KRAnyDataMapVisitor,
    user_data: *mut c_void,
) -> c_int {
    let Some(visitor) = visitor else {
        return KRANYDATA_INVALID_PARAM;
    };
    let Some(target) = record(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    let Some(root) = target.value.as_ref().map(Json::as_ref) else {
        return KRANYDATA_NULL_INPUT;
    };
    if !root.is_object() {
        return KRANYDATA_TYPE_MISMATCH;
    }
    for i in 0..root.size() {
        let Some(child) = root.value_at(i) else {
            continue;
        };
        let Some(key) = root.key_at(i) else {
            continue;
        };
        let Ok(key) = CString::new(String::from_utf16_lossy(key)) else {
            continue;
        };
        // The arena borrow ends before the visitor runs: visitors may re-enter
        // this record (nested VisitMap / GetMapValue).
        let borrowed = target.borrow(child);
        visitor(key.as_ptr(), borrowed, user_data);
    }
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `key` a valid C string; `out` writable.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetMapValue(
    data: KRAnyData,
    key: *const c_char,
    out: *mut KRAnyData,
) -> c_int {
    if out.is_null() || key.is_null() {
        return KRANYDATA_NULL_OUTPUT;
    }
    let Some(target) = record(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    let Some(root) = target.value.as_ref().map(Json::as_ref) else {
        return KRANYDATA_NULL_INPUT;
    };
    if !root.is_object() {
        return KRANYDATA_TYPE_MISMATCH;
    }
    let key = c_str_or_empty(key);
    match root.get(&key) {
        Some(child) => {
            *out = target.borrow(child);
            KRANYDATA_SUCCESS
        }
        None => {
            *out = std::ptr::null_mut();
            KRANYDATA_KEY_NOT_FOUND
        }
    }
}

/// # Safety
/// `data` must be null or a live handle. The result is valid while `data` lives.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetString(data: KRAnyData) -> *const c_char {
    record(data).map_or(std::ptr::null(), AnyData::utf8)
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetInt(data: KRAnyData, out: *mut i32) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *out = to_long(r) as i32;
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetLong(data: KRAnyData, out: *mut i64) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *out = to_long(r);
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetFloat(data: KRAnyData, out: *mut f32) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *out = to_float(r);
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetBool(data: KRAnyData, out: *mut bool) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *out = to_bool(r);
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` / `size` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetBytes(
    data: KRAnyData,
    out: *mut *const c_char,
    size: *mut c_int,
) -> c_int {
    let (Some(out), Some(size)) = (out.as_mut(), size.as_mut()) else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    match r.as_bytes() {
        Some(bytes) => {
            *out = bytes.as_ptr() as *const c_char;
            *size = bytes.len() as c_int;
        }
        None => {
            *out = std::ptr::null();
            *size = 0;
        }
    }
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetStr(data: KRAnyData, out: *mut *const c_char) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(target) = record(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *out = target.utf8();
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `size` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetArraySize(data: KRAnyData, size: *mut c_int) -> c_int {
    let Some(size) = size.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(r) = value(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    *size = if r.is_array() { r.size() as c_int } else { 0 };
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` must be null or a live handle; `out` writable or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataGetArrayElement(
    data: KRAnyData,
    out: *mut KRAnyData,
    index: c_int,
) -> c_int {
    let Some(out) = out.as_mut() else {
        return KRANYDATA_NULL_OUTPUT;
    };
    let Some(target) = record(data) else {
        return KRANYDATA_NULL_INPUT;
    };
    let Some(r) = target.value.as_ref().map(Json::as_ref) else {
        return KRANYDATA_NULL_INPUT;
    };
    if !r.is_array() || index < 0 || index as usize >= r.size() {
        return KRANYDATA_OUT_OF_INDEX;
    }
    let Some(child) = r.at(index as usize) else {
        return KRANYDATA_OUT_OF_INDEX;
    };
    *out = target.borrow(child);
    KRANYDATA_SUCCESS
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreate() -> KRAnyData {
    AnyData::new(None).into_handle()
}

/// # Safety
/// `data` must be null or a live handle that is not used afterwards.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataDestroy(data: KRAnyData) {
    if !data.is_null() {
        drop(Box::from_raw(data as *mut AnyData));
    }
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreateInt(value: i32) -> KRAnyData {
    AnyData::new(Some(Json::int32(value))).into_handle()
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreateLong(value: i64) -> KRAnyData {
    AnyData::new(Some(Json::int(value))).into_handle()
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreateFloat(value: f32) -> KRAnyData {
    AnyData::new(Some(Json::float(value))).into_handle()
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreateBool(value: bool) -> KRAnyData {
    AnyData::new(Some(Json::bool_(value))).into_handle()
}

/// # Safety
/// `value` must be null or a valid UTF-8 C string.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataCreateString(value: *const c_char) -> KRAnyData {
    // Strings are stored as UTF-16 (KRRenderValue::MakeUTF16); null -> "".
    let units: Vec<u16> = c_str_or_empty(value).encode_utf16().collect();
    AnyData::new(Some(Json::string_utf16(&units))).into_handle()
}

/// # Safety
/// `value` must point to `size` readable bytes (or be null with `size <= 0`).
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataCreateBytes(
    value: *const c_char,
    size: c_int,
) -> KRAnyData {
    let bytes: &[u8] = if value.is_null() || size <= 0 {
        &[]
    } else {
        std::slice::from_raw_parts(value.cast::<u8>(), size as usize)
    };
    AnyData::new(Some(Json::bytes(bytes))).into_handle()
}

#[no_mangle]
pub extern "C-unwind" fn KRAnyDataCreateArray(size: c_int) -> KRAnyData {
    let mut array = Json::array();
    let null = Json::null();
    for _ in 0..size.max(0) {
        array.array_append(&null);
    }
    AnyData::new(Some(array)).into_handle()
}

/// # Safety
/// `data` / `value` must be null or live handles.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataSetArrayElement(
    data: KRAnyData,
    value: KRAnyData,
    index: c_int,
) -> c_int {
    let (target, element) = match array_args(data, value) {
        Ok(args) => args,
        Err(code) => return code,
    };
    let current = target
        .value
        .as_ref()
        .map(Json::as_ref)
        .unwrap_or_else(|| unreachable!());
    if index < 0 || index as usize >= current.size() {
        return KRANYDATA_OUT_OF_INDEX;
    }
    let replaced = copy_array(current, Some((index as usize, &element)), None);
    target.value = Some(replaced);
    KRANYDATA_SUCCESS
}

/// # Safety
/// `data` / `value` must be null or live handles.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRAnyDataAddArrayElement(
    data: KRAnyData,
    value: KRAnyData,
) -> c_int {
    let (target, element) = match array_args(data, value) {
        Ok(args) => args,
        Err(code) => return code,
    };
    let current = target
        .value
        .as_ref()
        .map(Json::as_ref)
        .unwrap_or_else(|| unreachable!());
    let grown = copy_array(current, None, Some(&element));
    target.value = Some(grown);
    KRANYDATA_SUCCESS
}

/// Creates a record holding (a retained copy of) a `KRJSON` word for the C++
/// callers that used to stack-allocate `KRAnyDataInternal` (`Kuikly.cpp`,
/// `IKRRenderViewExport.cpp`, `KRImageView.cpp`). Free with `KRAnyDataDestroy`.
///
/// # Safety
/// `raw` must be a live borrowed word or `KRJSON_INVALID`.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRBridge_AnyDataFromJson(raw: u64) -> KRAnyData {
    match JsonRef::from_borrowed(raw) {
        Some(r) => AnyData::new(Some(r.retain())).into_handle(),
        None => AnyData::new(None).into_handle(),
    }
}

/// Borrowed `KRJSON` word of a record (`KRJSON_INVALID` when empty); valid
/// while the record lives.
///
/// # Safety
/// `data` must be null or a live handle.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRBridge_AnyDataToJson(data: KRAnyData) -> u64 {
    record(data)
        .and_then(|r| r.value.as_ref())
        .map_or(kr_ffi::json::KRJSON_INVALID, Json::raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn text(ptr: *const c_char) -> String {
        assert!(!ptr.is_null());
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn create_destroy_and_type_checks() {
        unsafe {
            let empty = KRAnyDataCreate();
            assert!(!KRAnyDataIsString(empty) && !KRAnyDataIsMap(empty));
            assert!(KRAnyDataGetString(empty).is_null());
            assert_eq!(
                KRAnyDataGetInt(empty, std::ptr::null_mut()),
                KRANYDATA_NULL_OUTPUT
            );
            KRAnyDataDestroy(empty);
            KRAnyDataDestroy(std::ptr::null_mut());

            let int = KRAnyDataCreateInt(7);
            assert!(KRAnyDataIsInt(int) && !KRAnyDataIsLong(int) && !KRAnyDataIsFloat(int));
            let long = KRAnyDataCreateLong(i64::MAX);
            assert!(KRAnyDataIsLong(long) && !KRAnyDataIsInt(long));
            let float = KRAnyDataCreateFloat(1.5);
            assert!(KRAnyDataIsFloat(float));
            let b = KRAnyDataCreateBool(true);
            assert!(KRAnyDataIsBool(b) && !KRAnyDataIsFloat(b));
            let s = KRAnyDataCreateString(c("hi").as_ptr());
            assert!(KRAnyDataIsString(s));
            let bytes = KRAnyDataCreateBytes(c("ab").as_ptr().cast(), 2);
            assert!(KRAnyDataIsBytes(bytes));
            let arr = KRAnyDataCreateArray(2);
            assert!(KRAnyDataIsArray(arr) && !KRAnyDataIsMap(arr));
            for d in [int, long, float, b, s, bytes, arr] {
                KRAnyDataDestroy(d);
            }
        }
    }

    #[test]
    fn scalar_getters_follow_krrendervalue_semantics() {
        unsafe {
            let mut v: i32 = 0;
            assert_eq!(
                KRAnyDataGetInt(KRAnyDataCreateInt(-3), &mut v),
                KRANYDATA_SUCCESS
            );
            assert_eq!(v, -3);
            assert_eq!(
                KRAnyDataGetInt(std::ptr::null_mut(), &mut v),
                KRANYDATA_NULL_INPUT
            );
            assert_eq!(
                KRAnyDataGetInt(KRAnyDataCreateInt(1), std::ptr::null_mut()),
                KRANYDATA_NULL_OUTPUT
            );

            let mut l: i64 = 0;
            KRAnyDataGetLong(KRAnyDataCreateString(c(" 42abc").as_ptr()), &mut l);
            assert_eq!(l, 42, "stoll parses the leading integer");
            KRAnyDataGetLong(
                KRAnyDataCreateString(c("99999999999999999999").as_ptr()),
                &mut l,
            );
            assert_eq!(l, 0, "stoll overflow throws -> 0");
            KRAnyDataGetLong(KRAnyDataCreateBool(true), &mut l);
            assert_eq!(l, 1);

            let mut f: f32 = 0.0;
            KRAnyDataGetFloat(KRAnyDataCreateString(c("1.5x").as_ptr()), &mut f);
            assert_eq!(f, 1.5);
            KRAnyDataGetFloat(KRAnyDataCreateString(c("nan").as_ptr()), &mut f);
            assert_eq!(f, 0.0, "NaN collapses to 0");
            KRAnyDataGetFloat(KRAnyDataCreateBool(true), &mut f);
            assert_eq!(f, 1.0);
            KRAnyDataGetFloat(AnyData::new(Some(Json::double(2.5))).into_handle(), &mut f);
            assert_eq!(f, 2.5);

            let mut flag = false;
            KRAnyDataGetBool(KRAnyDataCreateInt(0), &mut flag);
            assert!(!flag);
            KRAnyDataGetBool(KRAnyDataCreateString(c("0.0").as_ptr()), &mut flag);
            assert!(!flag);
            KRAnyDataGetBool(KRAnyDataCreateString(c("abc").as_ptr()), &mut flag);
            assert!(!flag, "stod failure -> 0.0 -> false");
        }
    }

    #[test]
    fn utf16_string_is_cached_and_stable() {
        unsafe {
            let s = KRAnyDataCreateString(c("中文 \u{1F600}").as_ptr());
            let p1 = KRAnyDataGetString(s);
            let p2 = KRAnyDataGetString(s);
            assert_eq!(p1, p2, "cache keeps one stable pointer");
            assert_eq!(text(p1), "中文 \u{1F600}");
            let mut out: *const c_char = std::ptr::null();
            assert_eq!(KRAnyDataGetStr(s, &mut out), KRANYDATA_SUCCESS);
            assert_eq!(text(out), "中文 \u{1F600}");
            let null_string = KRAnyDataCreateString(std::ptr::null());
            assert!(KRAnyDataIsString(null_string));
            assert_eq!(text(KRAnyDataGetString(null_string)), "");
            KRAnyDataDestroy(s);
            KRAnyDataDestroy(null_string);
        }
    }

    #[test]
    fn map_visit_and_get() {
        unsafe extern "C-unwind" fn visit(
            key: *const c_char,
            value: KRAnyData,
            user_data: *mut c_void,
        ) {
            let seen = &mut *(user_data as *mut Vec<(String, i64)>);
            let mut n = 0;
            KRAnyDataGetInt(value, &mut n);
            seen.push((text(key), n as i64));
        }

        unsafe {
            let mut object = Json::object();
            object.object_put_utf16(&u16s("a"), &Json::int32(1));
            object.object_put("b", &Json::int32(2));
            let map = KRBridge_AnyDataFromJson(object.raw());
            assert!(KRAnyDataIsMap(map));
            let mut seen: Vec<(String, i64)> = Vec::new();
            assert_eq!(
                KRAnyDataVisitMap(map, Some(visit), &mut seen as *mut _ as *mut c_void),
                KRANYDATA_SUCCESS
            );
            assert_eq!(seen, vec![("a".to_string(), 1), ("b".to_string(), 2)]);
            assert_eq!(
                KRAnyDataVisitMap(map, None, std::ptr::null_mut()),
                KRANYDATA_INVALID_PARAM
            );

            let mut out: KRAnyData = std::ptr::null_mut();
            assert_eq!(
                KRAnyDataGetMapValue(map, c("b").as_ptr(), &mut out),
                KRANYDATA_SUCCESS
            );
            let mut n = 0;
            KRAnyDataGetInt(out, &mut n);
            assert_eq!(n, 2);
            assert!(KRAnyDataIsInt(out));
            assert_eq!(
                KRAnyDataGetMapValue(map, c("zz").as_ptr(), &mut out),
                KRANYDATA_KEY_NOT_FOUND
            );
            assert!(out.is_null());
            assert_eq!(
                KRAnyDataGetMapValue(map, std::ptr::null(), &mut out),
                KRANYDATA_NULL_OUTPUT
            );
            let arr = KRAnyDataCreateArray(0);
            assert_eq!(
                KRAnyDataGetMapValue(arr, c("b").as_ptr(), &mut out),
                KRANYDATA_TYPE_MISMATCH
            );
            assert_eq!(
                KRAnyDataVisitMap(arr, Some(visit), std::ptr::null_mut()),
                KRANYDATA_TYPE_MISMATCH
            );
            assert_eq!(KRBridge_AnyDataToJson(map), object.raw());
            KRAnyDataDestroy(map);
            KRAnyDataDestroy(arr);
            drop(object);
        }
    }

    #[test]
    fn array_get_set_and_add() {
        unsafe {
            let arr = KRAnyDataCreateArray(2);
            let mut size = 0;
            assert_eq!(KRAnyDataGetArraySize(arr, &mut size), KRANYDATA_SUCCESS);
            assert_eq!(size, 2);
            let mut element: KRAnyData = std::ptr::null_mut();
            assert_eq!(
                KRAnyDataGetArrayElement(arr, &mut element, 0),
                KRANYDATA_SUCCESS
            );
            assert!(
                KRAnyDataGetString(element).is_null(),
                "elements start as JSON null"
            );
            assert_eq!(
                KRAnyDataGetArrayElement(arr, &mut element, 2),
                KRANYDATA_OUT_OF_INDEX
            );
            assert_eq!(
                KRAnyDataGetArrayElement(arr, &mut element, -1),
                KRANYDATA_OUT_OF_INDEX
            );

            let seven = KRAnyDataCreateInt(7);
            assert_eq!(KRAnyDataSetArrayElement(arr, seven, 1), KRANYDATA_SUCCESS);
            assert_eq!(
                KRAnyDataSetArrayElement(arr, seven, 5),
                KRANYDATA_OUT_OF_INDEX
            );
            let x = KRAnyDataCreateString(c("x").as_ptr());
            assert_eq!(KRAnyDataAddArrayElement(arr, x), KRANYDATA_SUCCESS);
            KRAnyDataDestroy(x);
            assert_eq!(KRAnyDataGetArraySize(arr, &mut size), KRANYDATA_SUCCESS);
            assert_eq!(size, 3);
            assert_eq!(
                KRAnyDataGetArrayElement(arr, &mut element, 1),
                KRANYDATA_SUCCESS
            );
            let mut n = 0;
            KRAnyDataGetInt(element, &mut n);
            assert_eq!(n, 7);
            assert_eq!(
                KRAnyDataGetArrayElement(arr, &mut element, 2),
                KRANYDATA_SUCCESS
            );
            assert_eq!(text(KRAnyDataGetString(element)), "x");

            assert_eq!(
                KRAnyDataSetArrayElement(seven, seven, 0),
                KRANYDATA_TYPE_MISMATCH
            );
            assert_eq!(
                KRAnyDataAddArrayElement(seven, seven),
                KRANYDATA_TYPE_MISMATCH
            );
            assert_eq!(
                KRAnyDataSetArrayElement(arr, std::ptr::null_mut(), 0),
                KRANYDATA_NULL_INPUT
            );
            KRAnyDataDestroy(seven);
            KRAnyDataDestroy(arr);
        }
    }

    #[test]
    fn bytes_getter() {
        unsafe {
            let bytes = KRAnyDataCreateBytes(b"\0\x01\xff".as_ptr() as *const c_char, 3);
            let mut out: *const c_char = std::ptr::null();
            let mut size = 0;
            assert_eq!(
                KRAnyDataGetBytes(bytes, &mut out, &mut size),
                KRANYDATA_SUCCESS
            );
            assert_eq!(size, 3);
            assert_eq!(
                std::slice::from_raw_parts(out.cast::<u8>(), 3),
                &[0u8, 1, 0xff]
            );
            assert_eq!(
                KRAnyDataGetBytes(bytes, std::ptr::null_mut(), &mut size),
                KRANYDATA_NULL_OUTPUT
            );
            let not_bytes = KRAnyDataCreateInt(1);
            assert_eq!(
                KRAnyDataGetBytes(not_bytes, &mut out, &mut size),
                KRANYDATA_SUCCESS
            );
            assert!(out.is_null());
            assert_eq!(size, 0);
            KRAnyDataDestroy(bytes);
            KRAnyDataDestroy(not_bytes);
        }
    }
}
