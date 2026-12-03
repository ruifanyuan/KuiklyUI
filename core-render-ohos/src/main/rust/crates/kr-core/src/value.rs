//! `KRAnyValue` helpers: the subset of `KRRenderValue` conversions the spine
//! uses. A missing value (`None`) behaves like an empty `KRAnyValue`.

use kr_json::{Json, JsonRef, JsonType};

/// Argument slot: `None` is the empty (INVALID) `KRAnyValue`, `Some(null)` is
/// a present JSON null.
pub type Arg<'a> = Option<JsonRef<'a>>;

pub fn is_present(arg: Arg<'_>) -> bool {
    arg.is_some()
}

pub fn is_null(arg: Arg<'_>) -> bool {
    arg.is_none_or(|v| v.is_null())
}

pub fn is_map(arg: Arg<'_>) -> bool {
    arg.is_some_and(|v| v.is_object())
}

/// `KRRenderValue::toLong` (truncated to `int32_t` by callers).
pub fn to_long(arg: Arg<'_>) -> i64 {
    let Some(v) = arg else { return 0 };
    match v.ty() {
        JsonType::String | JsonType::Utf16String => {
            // std::stoll: leading whitespace, optional sign, decimal prefix.
            let s = to_ascii_string(arg);
            let s = s.trim_start();
            let bytes = s.as_bytes();
            let mut i = 0;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
            let digits_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == digits_start {
                return 0;
            }
            s[..i].parse::<i64>().unwrap_or(0)
        }
        JsonType::Bool => {
            if v.to_bool(false) {
                1
            } else {
                0
            }
        }
        _ => v.to_int(0),
    }
}

/// `KRRenderValue::toInt`.
pub fn to_int(arg: Arg<'_>) -> i32 {
    to_long(arg) as i32
}

/// `KRRenderValue::toDouble`.
pub fn to_double(arg: Arg<'_>) -> f64 {
    let Some(v) = arg else { return 0.0 };
    match v.ty() {
        JsonType::String | JsonType::Utf16String => {
            let s = to_ascii_string(arg);
            if s.is_empty() {
                return 0.0;
            }
            parse_double_prefix(&s).unwrap_or(0.0)
        }
        JsonType::Bool => {
            if v.to_bool(false) {
                1.0
            } else {
                0.0
            }
        }
        _ => v.to_double(0.0),
    }
}

/// `std::stod`: the longest valid floating-point prefix of `s`.
fn parse_double_prefix(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let mut end = 0;
    for (i, c) in s.char_indices() {
        let ok = c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-');
        if !ok {
            break;
        }
        end = i + c.len_utf8();
    }
    while end > 0 {
        if let Ok(v) = s[..end].parse::<f64>() {
            return Some(v);
        }
        end -= 1;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
    }
    None
}

/// `KRRenderValue::toAsciiString`: U16 boxes narrow without transcoding when
/// all units are ASCII, otherwise the full UTF-8 text.
pub fn to_ascii_string(arg: Arg<'_>) -> String {
    let Some(v) = arg else { return String::new() };
    match v.ty() {
        JsonType::Utf16String => match v.as_utf16() {
            Some(units) if units.iter().all(|&u| u < 0x80) => {
                units.iter().map(|&u| u as u8 as char).collect()
            }
            _ => string_value(arg),
        },
        JsonType::String => v.as_str().unwrap_or_default().to_owned(),
        _ => to_string(arg),
    }
}

/// `KRRenderValue::stringValue`.
pub fn string_value(arg: Arg<'_>) -> String {
    let Some(v) = arg else { return String::new() };
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    match v.as_utf16() {
        Some(units) => String::from_utf16_lossy(units),
        None => String::new(),
    }
}

/// `KRRenderValue::toString` for the types the spine converts to text
/// (event names, exception stacks). Maps / arrays dump as JSON.
pub fn to_string(arg: Arg<'_>) -> String {
    let Some(v) = arg else { return String::new() };
    match v.ty() {
        JsonType::String | JsonType::Utf16String => string_value(arg),
        JsonType::Bool => {
            if v.to_bool(false) {
                "1".to_owned()
            } else {
                "0".to_owned()
            }
        }
        JsonType::Int | JsonType::Long => v.to_int(0).to_string(),
        JsonType::Uint => v.to_uint(0).to_string(),
        JsonType::Float | JsonType::Double => format_double(v.to_double(0.0)),
        JsonType::Object | JsonType::Array => v.dump(),
        _ => String::new(),
    }
}

/// `std::to_chars(general)`: shortest round-trip form.
fn format_double(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e16 {
        return format!("{v:.1}");
    }
    let s = format!("{v}");
    // Rust prints `1e21`; to_chars prints `1e+21`.
    s.replace("e", "e+").replace("e+-", "e-")
}

/// `KRRenderValue::Parsed()`: a string is parsed once as JSON text; any
/// other value is returned as-is; a string that does not parse is empty.
pub fn parsed(arg: Arg<'_>) -> Option<Json> {
    arg?.parsed()
}

/// `kuikly::util::ConvertSizeToString`: `"${width}|${height}"` with the
/// +0.005 upward rounding the C++ applies to avoid layout truncation.
pub fn size_to_string(width: f64, height: f64) -> String {
    format!("{:.2}|{:.2}", width + 0.005, height + 0.005)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_follow_krrendervalue() {
        let int = Json::int(42);
        let text = Json::string("  -17abc");
        let b = Json::bool_(true);
        let units = Json::string_utf16(&"12.5x".encode_utf16().collect::<Vec<u16>>());
        let obj = Json::object();
        assert_eq!(to_int(Some(int.as_ref())), 42);
        assert_eq!(to_long(Some(text.as_ref())), -17);
        assert_eq!(to_int(Some(b.as_ref())), 1);
        assert_eq!(to_double(Some(units.as_ref())), 12.5);
        assert_eq!(to_int(None), 0);
        assert_eq!(to_string(Some(obj.as_ref())), "{}");
        assert_eq!(to_ascii_string(Some(units.as_ref())), "12.5x");
        assert!(is_null(None));
        assert!(!is_present(None));
    }

    #[test]
    fn size_string_rounds_up() {
        assert_eq!(size_to_string(10.999, 0.0), "11.00|0.01");
    }
}
