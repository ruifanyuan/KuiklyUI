//! `KRJSON.h` C ABI (core-render-ohos/src/main/cpp/libohos_render/api/include/Kuikly/KRJSON.h).
//!
//! Ownership follows the header comments: constructors return OWNED values,
//! accessors return BORROWED values.

/// A JSON value is a tagged 8-byte word (bits[0..2] = storage tag).
pub type KRJSON = u64;

/// Sentinel for "not a valid KRJSON value". Compare with `==`, never test for null.
pub const KRJSON_INVALID: KRJSON = 0x08;

pub type KRJSONType = i32;
pub const KRJSON_NULL: KRJSONType = 0;
pub const KRJSON_BOOL: KRJSONType = 1;
pub const KRJSON_STRING: KRJSONType = 3;
pub const KRJSON_ARRAY: KRJSONType = 4;
pub const KRJSON_OBJECT: KRJSONType = 5;
pub const KRJSON_BYTES: KRJSONType = 6;
pub const KRJSON_INT: KRJSONType = 8;
pub const KRJSON_DOUBLE: KRJSONType = 9;
pub const KRJSON_FLOAT: KRJSONType = 10;
pub const KRJSON_LONG: KRJSONType = 11;
pub const KRJSON_UINT: KRJSONType = 12;
pub const KRJSON_U16STRING: KRJSONType = 13;

/// Object iteration callback; return false to stop early. `value` is borrowed.
pub type KRJSONObjectVisitor =
    Option<unsafe extern "C" fn(key: *const u8, key_len: usize, value: KRJSON, userdata: *mut core::ffi::c_void) -> bool>;

unsafe extern "C" {
    // ---- lifetime ----
    pub fn KRJSONRetain(value: KRJSON) -> KRJSON;
    pub fn KRJSONRelease(value: KRJSON);
    // ---- parse / serialize ----
    pub fn KRJSONParse(data: *const u8, len: usize, err: *mut *mut u8) -> KRJSON;
    pub fn KRJSONParseUTF16(data: *const u16, unit_count: usize, err: *mut *mut u8) -> KRJSON;
    pub fn KRJSONDump(value: KRJSON) -> *mut u8;
    pub fn KRJSONDumpUTF16(value: KRJSON, out_units: *mut usize) -> *mut u16;
    pub fn KRJSONFreeString(s: *mut u8);
    // ---- type / scalar accessors ----
    pub fn KRJSONGetType(value: KRJSON) -> KRJSONType;
    pub fn KRJSONGetBool(value: KRJSON, default_value: bool) -> bool;
    pub fn KRJSONGetInt(value: KRJSON, default_value: i64) -> i64;
    pub fn KRJSONGetUint(value: KRJSON, default_value: u64) -> u64;
    pub fn KRJSONGetDouble(value: KRJSON, default_value: f64) -> f64;
    pub fn KRJSONGetString(value: KRJSON, out_len: *mut usize) -> *const u8;
    pub fn KRJSONGetStringUTF16(value: KRJSON, out_units: *mut usize) -> *const u16;
    pub fn KRJSONGetBytes(value: KRJSON, out_len: *mut usize) -> *const u8;
    // ---- opaque boxes (OWNED constructor / BORROWED accessors) ----
    pub fn KRJSONNewOpaque(a: *const core::ffi::c_void, b: *const core::ffi::c_void) -> KRJSON;
    pub fn KRJSONGetOpaque(value: KRJSON, a: *mut *const core::ffi::c_void, b: *mut *const core::ffi::c_void) -> bool;
    pub fn KRJSONIsOpaque(value: KRJSON) -> bool;
    pub fn KRJSONEquals(a: KRJSON, b: KRJSON) -> bool;
    pub fn KRJSONStringEquals(a: KRJSON, b: KRJSON) -> bool;
    // ---- containers ----
    pub fn KRJSONGetSize(value: KRJSON) -> usize;
    pub fn KRJSONArrayGet(array: KRJSON, index: usize) -> KRJSON;
    pub fn KRJSONObjectGet(object: KRJSON, key: *const std::os::raw::c_char) -> KRJSON;
    pub fn KRJSONObjectGetUTF16(object: KRJSON, key: *const u16, units: usize) -> KRJSON;
    pub fn KRJSONObjectValueAt(object: KRJSON, index: usize) -> KRJSON;
    pub fn KRJSONObjectKeyAtUTF16(object: KRJSON, index: usize, out_units: *mut usize) -> *const u16;
    pub fn KRJSONObjectForEach(object: KRJSON, visitor: KRJSONObjectVisitor, userdata: *mut core::ffi::c_void);
    // ---- constructors (OWNED) ----
    pub fn KRJSONNewNull() -> KRJSON;
    pub fn KRJSONNewBool(v: bool) -> KRJSON;
    pub fn KRJSONNewInt32(v: i32) -> KRJSON;
    pub fn KRJSONNewInt(v: i64) -> KRJSON;
    pub fn KRJSONNewInt64(v: i64) -> KRJSON;
    pub fn KRJSONNewUint(v: u64) -> KRJSON;
    pub fn KRJSONNewFloat(v: f32) -> KRJSON;
    pub fn KRJSONNewDouble(v: f64) -> KRJSON;
    pub fn KRJSONNewString(data: *const u8, len: usize) -> KRJSON;
    pub fn KRJSONNewStringUTF16(data: *const u16, unit_count: usize) -> KRJSON;
    pub fn KRJSONNewBytes(data: *const u8, len: usize) -> KRJSON;
    pub fn KRJSONNewArray() -> KRJSON;
    pub fn KRJSONNewObject() -> KRJSON;
    pub fn KRJSONArrayAppend(array: KRJSON, child: KRJSON);
    pub fn KRJSONObjectPut(object: KRJSON, key: *const u8, key_len: usize, child: KRJSON);
    pub fn KRJSONObjectPutUTF16(object: KRJSON, key: *const u16, units: usize, child: KRJSON);
}
