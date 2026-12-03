//! Safe wrapper over the `KRJSON` C ABI (see `kr-ffi`).
//!
//! Ownership model mirrors the header:
//! - [`Json`] owns one reference (`Drop` = `KRJSONRelease`, `Clone` = `KRJSONRetain`).
//! - [`JsonRef`] borrows a value that someone else keeps alive (C return values
//!   marked BORROWED, or children of a `Json`). Call [`JsonRef::retain`] to keep one.
//! - "Not found" is `None`; JSON `null` is `Some(JsonRef)` with [`JsonRef::is_null`].
//!   `KRJSON_INVALID` never escapes as a value.

#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::os::raw::c_void;

use kr_ffi::json::*;

/// Storage type reported by `KRJSONGetType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum JsonType {
    Null = KRJSON_NULL,
    Bool = KRJSON_BOOL,
    String = KRJSON_STRING,
    Array = KRJSON_ARRAY,
    Object = KRJSON_OBJECT,
    Bytes = KRJSON_BYTES,
    Int = KRJSON_INT,
    Double = KRJSON_DOUBLE,
    Float = KRJSON_FLOAT,
    Long = KRJSON_LONG,
    Uint = KRJSON_UINT,
    Utf16String = KRJSON_U16STRING,
}

impl JsonType {
    fn from_raw(raw: i32) -> JsonType {
        match raw {
            KRJSON_BOOL => JsonType::Bool,
            KRJSON_STRING => JsonType::String,
            KRJSON_ARRAY => JsonType::Array,
            KRJSON_OBJECT => JsonType::Object,
            KRJSON_BYTES => JsonType::Bytes,
            KRJSON_INT => JsonType::Int,
            KRJSON_DOUBLE => JsonType::Double,
            KRJSON_FLOAT => JsonType::Float,
            KRJSON_LONG => JsonType::Long,
            KRJSON_UINT => JsonType::Uint,
            KRJSON_U16STRING => JsonType::Utf16String,
            // Ext (NAPI) boxes report NULL too; that is the C behaviour.
            _ => JsonType::Null,
        }
    }

    pub fn is_number(self) -> bool {
        matches!(
            self,
            JsonType::Int | JsonType::Double | JsonType::Float | JsonType::Long | JsonType::Uint
        )
    }
}

/// Owned `KRJSON` word.
#[repr(transparent)]
pub struct Json(u64);

// Heap boxes are immutable once shared and reference counted with atomics.
unsafe impl Send for Json {}
unsafe impl Sync for Json {}

/// Borrowed `KRJSON` word; valid while the owner keeps it alive.
#[derive(Clone, Copy)]
pub struct JsonRef<'a> {
    raw: u64,
    _life: PhantomData<&'a ()>,
}

unsafe impl Send for JsonRef<'_> {}
unsafe impl Sync for JsonRef<'_> {}

fn c_str(s: &str) -> (*const u8, usize) {
    (s.as_ptr(), s.len())
}

fn take_err(err: *mut *mut u8) -> Option<String> {
    if err.is_null() {
        return None;
    }
    let msg = unsafe {
        let p = *err;
        if p.is_null() {
            return None;
        }
        let s = CStr::from_ptr(p as *const _).to_string_lossy().into_owned();
        KRJSONFreeString(p);
        s
    };
    Some(msg)
}

/// `extern "C"` trampoline for [`JsonRef::for_each`]; `userdata` is `*mut F`.
unsafe extern "C" fn for_each_visit<'a, F: FnMut(&str, JsonRef<'a>) -> bool>(
    key: *const u8,
    key_len: usize,
    value: KRJSON,
    userdata: *mut c_void,
) -> bool {
    let f = unsafe { &mut *(userdata as *mut F) };
    let key = unsafe { std::slice::from_raw_parts(key, key_len) };
    let key = std::str::from_utf8(key).unwrap_or("");
    match JsonRef::<'a>::from_borrowed(value) {
        Some(v) => f(key, v),
        None => true,
    }
}

impl Json {
    /// Takes ownership of an OWNED word returned by C. The caller must not
    /// release it afterwards.
    pub unsafe fn from_owned(raw: u64) -> Json {
        Json(raw)
    }

    /// Hands ownership to C. The caller must not use this `Json` afterwards.
    pub fn into_raw(self) -> u64 {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }

    /// BORROWED word for passing to C while `self` is alive.
    pub fn raw(&self) -> u64 {
        self.0
    }

    pub fn as_ref(&self) -> JsonRef<'_> {
        JsonRef {
            raw: self.0,
            _life: PhantomData,
        }
    }

    pub fn null() -> Json {
        Json(unsafe { KRJSONNewNull() })
    }

    pub fn bool_(v: bool) -> Json {
        Json(unsafe { KRJSONNewBool(v) })
    }

    pub fn int32(v: i32) -> Json {
        Json(unsafe { KRJSONNewInt32(v) })
    }

    pub fn int(v: i64) -> Json {
        Json(unsafe { KRJSONNewInt(v) })
    }

    pub fn uint(v: u64) -> Json {
        Json(unsafe { KRJSONNewUint(v) })
    }

    pub fn float(v: f32) -> Json {
        Json(unsafe { KRJSONNewFloat(v) })
    }

    pub fn double(v: f64) -> Json {
        Json(unsafe { KRJSONNewDouble(v) })
    }

    pub fn string(s: &str) -> Json {
        let (p, n) = c_str(s);
        Json(unsafe { KRJSONNewString(p, n) })
    }

    /// `KRJSON_STRING` from raw bytes (not required to be UTF-8), e.g. the
    /// binary `KRRect` frame payload.
    pub fn string_bytes(b: &[u8]) -> Json {
        Json(unsafe { KRJSONNewString(b.as_ptr(), b.len()) })
    }

    pub fn string_utf16(s: &[u16]) -> Json {
        Json(unsafe { KRJSONNewStringUTF16(s.as_ptr(), s.len()) })
    }

    pub fn bytes(b: &[u8]) -> Json {
        Json(unsafe { KRJSONNewBytes(b.as_ptr(), b.len()) })
    }

    /// `KRJSONNewOpaque`: a box holding two opaque addresses (a NAPI
    /// `{env, value}` sidecar; never dereferenced). Reports `JsonType::Null`;
    /// see [`Json::is_opaque`].
    pub fn opaque(a: usize, b: usize) -> Json {
        Json(unsafe { KRJSONNewOpaque(a as *const c_void, b as *const c_void) })
    }

    pub fn is_opaque(&self) -> bool {
        self.as_ref().is_opaque()
    }

    /// The two pointers of an opaque box (`None` for any other value).
    pub fn opaque_parts(&self) -> Option<(*const c_void, *const c_void)> {
        self.as_ref().opaque_parts()
    }

    pub fn array() -> Json {
        Json(unsafe { KRJSONNewArray() })
    }

    pub fn object() -> Json {
        Json(unsafe { KRJSONNewObject() })
    }

    /// Parses UTF-8 JSON. `Err` carries the message from the C parser.
    pub fn parse(text: &str) -> Result<Json, String> {
        let mut err: *mut u8 = std::ptr::null_mut();
        let raw = unsafe { KRJSONParse(text.as_ptr(), text.len(), &mut err) };
        let message = take_err(&mut err);
        if raw == KRJSON_INVALID {
            Err(message.unwrap_or_default())
        } else {
            Ok(Json(raw))
        }
    }

    /// Parses UTF-16 JSON source (`units` are code units).
    pub fn parse_utf16(units: &[u16]) -> Result<Json, String> {
        let mut err: *mut u8 = std::ptr::null_mut();
        let raw = unsafe { KRJSONParseUTF16(units.as_ptr(), units.len(), &mut err) };
        if raw == KRJSON_INVALID {
            return Err(take_err(&mut err).unwrap_or_default());
        }
        Ok(Json(raw))
    }

    /// Appends `child` (retains it; `child` stays owned by the caller).
    pub fn array_append(&mut self, child: &Json) {
        unsafe { KRJSONArrayAppend(self.0, child.0) }
    }

    /// Puts `key -> child` (retains `child`). Replaces an existing key.
    pub fn object_put(&mut self, key: &str, child: &Json) {
        let (p, n) = c_str(key);
        unsafe { KRJSONObjectPut(self.0, p, n, child.0) }
    }

    pub fn object_put_utf16(&mut self, key: &[u16], child: &Json) {
        unsafe { KRJSONObjectPutUTF16(self.0, key.as_ptr(), key.len(), child.0) }
    }

    pub fn dump(&self) -> String {
        self.as_ref().dump()
    }

    pub fn dump_utf16(&self) -> Vec<u16> {
        self.as_ref().dump_utf16()
    }

    pub fn equals(&self, other: &Json) -> bool {
        self.as_ref().equals(other.as_ref())
    }

    pub fn string_equals(&self, other: &Json) -> bool {
        self.as_ref().string_equals(other.as_ref())
    }
}

impl Clone for Json {
    fn clone(&self) -> Json {
        Json(unsafe { KRJSONRetain(self.0) })
    }
}

impl Drop for Json {
    fn drop(&mut self) {
        unsafe { KRJSONRelease(self.0) }
    }
}

impl fmt::Debug for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.dump())
    }
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.dump())
    }
}

impl PartialEq for Json {
    fn eq(&self, other: &Json) -> bool {
        unsafe { KRJSONEquals(self.0, other.0) }
    }
}

macro_rules! impl_from_scalar {
    ($($t:ty => $ctor:ident),* $(,)?) => {
        $(impl From<$t> for Json {
            fn from(v: $t) -> Json {
                Json::$ctor(v)
            }
        })*
    };
}

impl_from_scalar!(bool => bool_, i32 => int32, i64 => int, u64 => uint, f32 => float, f64 => double);

impl From<&str> for Json {
    fn from(s: &str) -> Json {
        Json::string(s)
    }
}

impl From<String> for Json {
    fn from(s: String) -> Json {
        Json::string(&s)
    }
}

impl From<&[u16]> for Json {
    fn from(s: &[u16]) -> Json {
        Json::string_utf16(s)
    }
}

impl<T: Into<Json>> From<Option<T>> for Json {
    fn from(v: Option<T>) -> Json {
        match v {
            Some(v) => v.into(),
            None => Json::null(),
        }
    }
}

impl<'a> JsonRef<'a> {
    /// Wraps a BORROWED word. `None` when the word is `KRJSON_INVALID`.
    ///
    /// Safety: the owner must keep the value alive for `'a`.
    pub unsafe fn from_borrowed(raw: u64) -> Option<JsonRef<'a>> {
        if raw == KRJSON_INVALID {
            None
        } else {
            Some(JsonRef {
                raw,
                _life: PhantomData,
            })
        }
    }

    fn wrap_child(raw: u64) -> Option<JsonRef<'a>> {
        if raw == KRJSON_INVALID {
            None
        } else {
            Some(JsonRef {
                raw,
                _life: PhantomData,
            })
        }
    }

    pub fn raw(self) -> u64 {
        self.raw
    }

    /// Keeps the value beyond the borrow.
    pub fn retain(self) -> Json {
        Json(unsafe { KRJSONRetain(self.raw) })
    }

    pub fn ty(self) -> JsonType {
        JsonType::from_raw(unsafe { KRJSONGetType(self.raw) })
    }

    pub fn is_null(self) -> bool {
        self.ty() == JsonType::Null
    }
    pub fn is_bool(self) -> bool {
        self.ty() == JsonType::Bool
    }
    pub fn is_number(self) -> bool {
        self.ty().is_number()
    }
    pub fn is_int(self) -> bool {
        self.ty() == JsonType::Int
    }
    pub fn is_long(self) -> bool {
        self.ty() == JsonType::Long
    }
    pub fn is_double(self) -> bool {
        self.ty() == JsonType::Double
    }
    pub fn is_float(self) -> bool {
        self.ty() == JsonType::Float
    }
    /// UTF-8 (`KRJSON_STRING`) or UTF-16 (`KRJSON_U16STRING`) string.
    pub fn is_string(self) -> bool {
        matches!(self.ty(), JsonType::String | JsonType::Utf16String)
    }
    pub fn is_array(self) -> bool {
        self.ty() == JsonType::Array
    }
    pub fn is_object(self) -> bool {
        self.ty() == JsonType::Object
    }
    pub fn is_bytes(self) -> bool {
        self.ty() == JsonType::Bytes
    }
    /// `KRJSONIsOpaque`: a `kTagExt` box (NAPI sidecar), which `ty` reports as Null.
    pub fn is_opaque(self) -> bool {
        unsafe { KRJSONIsOpaque(self.raw) }
    }
    /// `KRJSONGetOpaque`: the two pointers of an opaque box.
    pub fn opaque_parts(self) -> Option<(*const c_void, *const c_void)> {
        let mut a: *const c_void = std::ptr::null();
        let mut b: *const c_void = std::ptr::null();
        let ok = unsafe { KRJSONGetOpaque(self.raw, &mut a, &mut b) };
        ok.then_some((a, b))
    }

    /// `KRRenderValue::toBool()`: a bool as written, a number (or a
    /// numeric string) as `!= 0` (Kotlin sends `scrollEnabled = 1`,
    /// `touchEnable = 0`, ...), anything else yields `default`.
    /// `KRJSONGetBool` alone answers `default` for every non-bool, which
    /// silently turned numeric flags off.
    pub fn to_bool(self, default: bool) -> bool {
        match self.ty() {
            JsonType::Bool => unsafe { KRJSONGetBool(self.raw, default) },
            JsonType::Int | JsonType::Double | JsonType::Float | JsonType::Long | JsonType::Uint => {
                self.to_double(0.0) != 0.0
            }
            JsonType::String | JsonType::Utf16String => self
                .as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .is_some_and(|d| d != 0.0),
            _ => default,
        }
    }

    pub fn to_int(self, default: i64) -> i64 {
        unsafe { KRJSONGetInt(self.raw, default) }
    }
    pub fn to_uint(self, default: u64) -> u64 {
        unsafe { KRJSONGetUint(self.raw, default) }
    }
    pub fn to_double(self, default: f64) -> f64 {
        unsafe { KRJSONGetDouble(self.raw, default) }
    }

    /// UTF-8 string payload. `None` for UTF-16 strings; use [`Self::as_utf16`].
    pub fn as_str(self) -> Option<&'a str> {
        if self.ty() != JsonType::String {
            return None;
        }
        std::str::from_utf8(self.string_bytes()?).ok()
    }

    /// Raw bytes of a `KRJSON_STRING`; `None` for other types. The frame
    /// prop carries four `f32` as string bytes, which are not UTF-8.
    pub fn string_bytes(self) -> Option<&'a [u8]> {
        if self.ty() != JsonType::String {
            return None;
        }
        let mut n = 0usize;
        let p = unsafe { KRJSONGetString(self.raw, &mut n) };
        if p.is_null() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }

    /// UTF-16 string payload (code units, no surrogate validation).
    pub fn as_utf16(self) -> Option<&'a [u16]> {
        if self.ty() != JsonType::Utf16String {
            return None;
        }
        let mut n = 0usize;
        let p = unsafe { KRJSONGetStringUTF16(self.raw, &mut n) };
        if p.is_null() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }

    pub fn as_bytes(self) -> Option<&'a [u8]> {
        if self.ty() != JsonType::Bytes {
            return None;
        }
        let mut n = 0usize;
        let p = unsafe { KRJSONGetBytes(self.raw, &mut n) };
        if p.is_null() {
            // The C side returns NULL for an empty payload.
            return if n == 0 { Some(&[]) } else { None };
        }
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }

    /// Any string (UTF-8 or UTF-16) as owned `String`; non-strings fall back to [`Self::dump`].
    pub fn to_string_lossy(self) -> String {
        if let Some(s) = self.as_str() {
            return s.to_string();
        }
        if let Some(u) = self.as_utf16() {
            return String::from_utf16_lossy(u);
        }
        self.dump()
    }

    /// Mirrors `KRRenderValue::Parsed()`: a string is parsed once as JSON text
    /// (UTF-8 or UTF-16 source); any other value is returned as-is.
    pub fn parsed(self) -> Option<Json> {
        if let Some(s) = self.as_str() {
            return Json::parse(s).ok();
        }
        if let Some(u) = self.as_utf16() {
            return Json::parse_utf16(u).ok();
        }
        Some(self.retain())
    }

    /// Array length, object member count, or byte payload length; else 0.
    pub fn size(self) -> usize {
        unsafe { KRJSONGetSize(self.raw) }
    }

    pub fn at(self, index: usize) -> Option<JsonRef<'a>> {
        Self::wrap_child(unsafe { KRJSONArrayGet(self.raw, index) })
    }

    /// Object member by UTF-8 key. O(n) scan with a UTF-16 transcode per call.
    pub fn get(self, key: &str) -> Option<JsonRef<'a>> {
        let key_c = CString::new(key).ok()?;
        Self::wrap_child(unsafe { KRJSONObjectGet(self.raw, key_c.as_ptr()) })
    }

    /// Object member by UTF-16 key (native storage; no transcode).
    pub fn get_utf16(self, key: &[u16]) -> Option<JsonRef<'a>> {
        Self::wrap_child(unsafe { KRJSONObjectGetUTF16(self.raw, key.as_ptr(), key.len()) })
    }

    /// Object member by insertion index.
    pub fn value_at(self, index: usize) -> Option<JsonRef<'a>> {
        Self::wrap_child(unsafe { KRJSONObjectValueAt(self.raw, index) })
    }

    /// UTF-16 key at insertion index.
    pub fn key_at(self, index: usize) -> Option<&'a [u16]> {
        let mut n = 0usize;
        let p = unsafe { KRJSONObjectKeyAtUTF16(self.raw, index, &mut n) };
        if p.is_null() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }

    /// Iterates object members in insertion order. Return `false` to stop.
    /// `key` is UTF-8; the C ABI reports `key_len` in bytes.
    pub fn for_each<F: FnMut(&str, JsonRef<'a>) -> bool>(self: JsonRef<'a>, mut f: F) {
        // The closure lives on this frame; the pointer is valid for the whole call.
        unsafe {
            KRJSONObjectForEach(
                self.raw,
                Some(for_each_visit::<'a, F>),
                &mut f as *mut F as *mut c_void,
            );
        }
    }

    pub fn dump(self) -> String {
        let p = unsafe { KRJSONDump(self.raw) };
        if p.is_null() {
            return String::new();
        }
        let s = unsafe {
            let s = CStr::from_ptr(p as *const _).to_string_lossy().into_owned();
            KRJSONFreeString(p);
            s
        };
        s
    }

    pub fn dump_utf16(self) -> Vec<u16> {
        let mut n = 0usize;
        let p = unsafe { KRJSONDumpUTF16(self.raw, &mut n) };
        if p.is_null() {
            return Vec::new();
        }
        let v = unsafe {
            let v = std::slice::from_raw_parts(p, n).to_vec();
            KRJSONFreeString(p as *mut u8);
            v
        };
        v
    }

    pub fn equals(self, other: JsonRef<'_>) -> bool {
        unsafe { KRJSONEquals(self.raw, other.raw) }
    }

    pub fn string_equals(self, other: JsonRef<'_>) -> bool {
        unsafe { KRJSONStringEquals(self.raw, other.raw) }
    }
}

impl fmt::Debug for JsonRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.dump())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn opaque_box_round_trips_two_pointers() {
        let a = 0x1234usize as *const c_void;
        let b = 0x5678usize as *const c_void;
        let v = Json::opaque(a as usize, b as usize);
        assert!(v.is_opaque());
        assert_eq!(v.as_ref().ty(), JsonType::Null);
        assert_eq!(v.opaque_parts(), Some((a, b)));
        let retained = v.clone();
        drop(v);
        assert_eq!(retained.opaque_parts(), Some((a, b)));
        assert!(!Json::null().is_opaque());
        assert!(Json::parse("1").unwrap().opaque_parts().is_none());
    }

    #[test]
    fn to_bool_follows_render_value_semantics() {
        let v = Json::parse(r#"{"on":1,"off":0,"neg":-2,"f":0.5,"t":true,"n":null,"s":"x"}"#).unwrap();
        assert!(v.as_ref().get("on").unwrap().to_bool(false));
        assert!(!v.as_ref().get("off").unwrap().to_bool(true));
        assert!(v.as_ref().get("neg").unwrap().to_bool(false));
        assert!(v.as_ref().get("f").unwrap().to_bool(false));
        assert!(v.as_ref().get("t").unwrap().to_bool(false));
        assert!(v.as_ref().get("n").unwrap().to_bool(true));
        assert!(!v.as_ref().get("s").unwrap().to_bool(true));
    }

    #[test]
    fn parse_roundtrip_utf8() {
        let v = Json::parse(r#"{"a":1,"b":[true,null,"x"],"c":"y"}"#).unwrap();
        assert_eq!(v.as_ref().ty(), JsonType::Object);
        assert_eq!(v.as_ref().size(), 3);
        assert_eq!(v.as_ref().get("a").unwrap().to_int(0), 1);
        assert_eq!(v.as_ref().get("a").unwrap().ty(), JsonType::Int);
        let b = v.as_ref().get("b").unwrap();
        assert_eq!(b.size(), 3);
        assert!(b.at(0).unwrap().to_bool(false));
        assert!(b.at(1).unwrap().is_null());
        assert_eq!(b.at(2).unwrap().as_str(), Some("x"));
        assert!(b.at(3).is_none());
        assert_eq!(v.as_ref().get("c").unwrap().as_str(), Some("y"));
        assert_eq!(v.dump(), r#"{"a":1,"b":[true,null,"x"],"c":"y"}"#);
    }

    #[test]
    fn missing_is_none_but_json_null_is_some() {
        let v = Json::parse(r#"{"n":null}"#).unwrap();
        assert!(v.as_ref().get("missing").is_none());
        let n = v.as_ref().get("n").unwrap();
        assert!(n.is_null());
        assert!(!n.is_string());
    }

    #[test]
    fn parse_error_is_reported() {
        let err = Json::parse("{not json").unwrap_err();
        assert!(!err.is_empty(), "parser should explain the failure");
    }

    #[test]
    fn numbers_keep_their_kinds() {
        let v = Json::parse(r#"[1, -5, 2147483648, 1.5, 3.0]"#).unwrap();
        assert_eq!(v.as_ref().at(0).unwrap().ty(), JsonType::Int);
        assert_eq!(v.as_ref().at(1).unwrap().ty(), JsonType::Int);
        assert_eq!(v.as_ref().at(1).unwrap().to_int(0), -5);
        assert_eq!(v.as_ref().at(2).unwrap().ty(), JsonType::Long);
        assert_eq!(v.as_ref().at(3).unwrap().ty(), JsonType::Double);
        assert_eq!(v.as_ref().at(3).unwrap().to_double(0.0), 1.5);
        assert_eq!(v.as_ref().at(4).unwrap().ty(), JsonType::Double);
        let big = Json::int(i64::MAX);
        assert_eq!(big.as_ref().ty(), JsonType::Long);
        assert_eq!(big.as_ref().to_int(0), i64::MAX);
        let f = Json::float(1.5);
        assert_eq!(f.as_ref().ty(), JsonType::Float);
        let u = Json::uint(u64::MAX);
        assert_eq!(u.as_ref().ty(), JsonType::Uint);
        assert_eq!(u.as_ref().to_uint(0), u64::MAX);
    }

    #[test]
    fn utf16_strings_roundtrip() {
        let text = "中文 \u{1F600} emoji";
        let s = Json::string_utf16(&u16s(text));
        assert_eq!(s.as_ref().ty(), JsonType::Utf16String);
        assert!(s.as_ref().as_str().is_none());
        assert_eq!(s.as_ref().as_utf16(), Some(u16s(text).as_slice()));
        assert_eq!(s.as_ref().to_string_lossy(), text);
        let dumped = s.dump_utf16();
        assert_eq!(String::from_utf16_lossy(&dumped), format!("\"{text}\""));
        let back = Json::parse_utf16(&dumped).unwrap();
        assert!(back.as_ref().string_equals(s.as_ref()));
        let utf8 = Json::string(text);
        assert!(
            utf8.as_ref().string_equals(s.as_ref()),
            "UTF-8 and UTF-16 compare as text"
        );
    }

    #[test]
    fn object_keys_are_utf16_and_lookup_works_both_ways() {
        let mut o = Json::object();
        let key = "键";
        o.object_put(key, &Json::int(7));
        o.object_put_utf16(&u16s("k2"), &Json::string("v2"));
        assert_eq!(o.as_ref().size(), 2);
        assert_eq!(o.as_ref().get(key).unwrap().to_int(0), 7);
        assert_eq!(o.as_ref().get_utf16(&u16s(key)).unwrap().to_int(0), 7);
        assert_eq!(
            o.as_ref().get_utf16(&u16s("k2")).unwrap().as_str(),
            Some("v2")
        );
        assert_eq!(o.as_ref().key_at(0), Some(u16s(key).as_slice()));
        assert_eq!(o.as_ref().value_at(1).unwrap().as_str(), Some("v2"));
        o.object_put(key, &Json::int(8));
        assert_eq!(o.as_ref().size(), 2, "put replaces");
        assert_eq!(o.as_ref().get(key).unwrap().to_int(0), 8);
    }

    #[test]
    fn for_each_visits_in_order_and_can_stop() {
        let v = Json::parse(r#"{"a":1,"b":2,"c":3}"#).unwrap();
        let mut seen = Vec::new();
        v.as_ref().for_each(|k, val| {
            seen.push(format!("{k}={}", val.to_int(0)));
            k != "b"
        });
        assert_eq!(seen, vec!["a=1", "b=2"]);
    }

    #[test]
    fn clone_retains_and_drop_releases() {
        let v = Json::parse(r#"{"x":"y"}"#).unwrap();
        let c = v.clone();
        let child = c.as_ref().get("x").unwrap().retain();
        drop(c);
        assert!(v
            .as_ref()
            .equals(Json::parse(r#"{"x":"y"}"#).unwrap().as_ref()));
        assert_eq!(child.as_ref().as_str(), Some("y"));
        drop(v);
        assert_eq!(
            child.as_ref().as_str(),
            Some("y"),
            "retained child outlives parent"
        );
    }

    #[test]
    fn builders_and_bytes() {
        let mut a = Json::array();
        let one = Json::int32(1);
        a.array_append(&one);
        a.array_append(&Json::bytes(&[0, 1, 2, 255]));
        a.array_append(&Json::null());
        assert_eq!(a.as_ref().size(), 3);
        assert_eq!(
            a.as_ref().at(1).unwrap().as_bytes(),
            Some(&[0u8, 1, 2, 255][..])
        );
        assert_eq!(a.as_ref().at(1).unwrap().size(), 4);
        assert!(a.as_ref().at(1).unwrap().is_bytes());
        // Bytes are an in-memory type only; JSON text cannot carry them.
        assert_eq!(Json::bytes(&[]).as_ref().as_bytes(), Some(&[][..]));
        let _ = one;
    }

    #[test]
    fn equality_semantics() {
        let a = Json::parse(r#"{"a":1,"b":2}"#).unwrap();
        let b = Json::parse(r#"{"b":2,"a":1}"#).unwrap();
        assert!(a.as_ref().equals(b.as_ref()), "objects compare by key");
        assert!(
            !Json::int(1).equals(&Json::double(1.0)),
            "int never equals double"
        );
        assert_eq!(
            Json::null(),
            Json::parse("null").unwrap(),
            "JSON null equals JSON null"
        );
    }

    #[test]
    fn parsed_parses_strings_once_and_passes_others_through() {
        let s = Json::string(r#"{"k":[1,2]}"#);
        let p = s.as_ref().parsed().unwrap();
        assert_eq!(p.as_ref().get("k").unwrap().size(), 2);
        let s16 = Json::string_utf16(&u16s("[true]"));
        assert!(s16
            .as_ref()
            .parsed()
            .unwrap()
            .as_ref()
            .at(0)
            .unwrap()
            .to_bool(false));
        let n = Json::int(3);
        assert_eq!(n.as_ref().parsed().unwrap(), n);
        assert!(Json::string("not json").as_ref().parsed().is_none());
    }
}
