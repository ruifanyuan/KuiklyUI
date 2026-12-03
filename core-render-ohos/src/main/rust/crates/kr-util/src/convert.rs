//! Pure parts of `utils/KRConvertUtil.cpp`.
//!
//! Every function taking or returning an `ArkUI_*` / `OH_Drawing_*` type
//! stays in C++ until Phase 4c. UTF-8 <-> UTF-16 conversion lives in the
//! UTF track, so only `AsciiToUTF16` is ported here.

use crate::cppnum::{strtof, strtol};

/// A colour parser registered by the host, mirroring `IKRColorParseAdapter`.
/// `Some(hex)` is used as-is (truncated to 32 bits), `None` falls back to
/// the decimal fallback.
pub type ColorAdapter<'a> = &'a dyn Fn(&str) -> Option<i64>;

/// Port of `ConvertToHexColor` without the host colour adapter.
///
/// `std::stol` base 10 with the C prefix rules; a non-numeric string (for
/// example `"#FF0000"`) yields 0 because C++ catches the exception.
pub fn convert_to_hex_color(color_str: &str) -> u32 {
    convert_to_hex_color_with(color_str, None)
}

/// Port of `ConvertToHexColor` with the host colour adapter.
pub fn convert_to_hex_color_with(color_str: &str, color_adapter: Option<ColorAdapter<'_>>) -> u32 {
    if let Some(hex) = color_adapter.and_then(|parse| parse(color_str)) {
        return hex as u32;
    }
    strtol(color_str).map(|v| v as u32).unwrap_or(0)
}

/// Port of `ConvertToFloat`: `std::stof` with the C prefix rules, 0 on failure.
pub fn convert_to_float(s: &str) -> f32 {
    strtof(s).unwrap_or(0.0)
}

/// Port of `ToArgb`: `(a, r, g, b)` in `[0, 1]` from [`convert_to_hex_color`].
pub fn to_argb(color_str: &str) -> (f32, f32, f32, f32) {
    to_argb_hex(convert_to_hex_color(color_str))
}

/// `ToArgb` from an already resolved `0xAARRGGBB` value.
pub fn to_argb_hex(hex_color: u32) -> (f32, f32, f32, f32) {
    let ratio = 255.0f32;
    (
        ((hex_color >> 24) & 0xff) as f32 / ratio,
        ((hex_color >> 16) & 0xff) as f32 / ratio,
        ((hex_color >> 8) & 0xff) as f32 / ratio,
        (hex_color & 0xff) as f32 / ratio,
    )
}

/// Port of `ConvertDoubleToString`.
///
/// `KRConvertUtil.h` declares this function but no definition exists in the
/// tree, so the behaviour could not be read off C++. This follows
/// `std::to_string(double)`: fixed notation with exactly six decimals
/// (`1.0` -> `"1.000000"`, `1.5` -> `"1.500000"`).
pub fn convert_double_to_string(value: f64) -> String {
    format!("{value:.6}")
}

/// Port of `ConvertSplit`: splits on any single character of `delimiters`.
///
/// Unlike [`crate::string::split_string`], the trailing token is always kept,
/// so the result has at least one element and `""` yields `[""]`.
pub fn convert_split(s: &str, delimiters: &str) -> Vec<String> {
    let delimiters: Vec<u8> = delimiters.bytes().collect();
    let bytes = s.as_bytes();
    let mut result = Vec::new();
    let mut start = 0;
    while let Some(offset) = bytes[start..].iter().position(|b| delimiters.contains(b)) {
        let end = start + offset;
        result.push(String::from_utf8_lossy(&bytes[start..end]).into_owned());
        start = end + 1;
    }
    result.push(String::from_utf8_lossy(&bytes[start..]).into_owned());
    result
}

/// Port of `AsciiToUTF16(const std::string &)`: widens every byte to a code
/// unit. Bytes above 0x7F are kept as-is (this is not UTF-8 decoding).
pub fn ascii_to_utf16(s: &str) -> Vec<u16> {
    ascii_to_utf16_bytes(s.as_bytes())
}

/// Port of `AsciiToUTF16(const char *, size_t)`.
pub fn ascii_to_utf16_bytes(s: &[u8]) -> Vec<u16> {
    s.iter().map(|b| u16::from(*b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_decimal_fallback() {
        assert_eq!(convert_to_hex_color("4294901760"), 0xffff_0000);
        assert_eq!(convert_to_hex_color(" 12abc"), 12);
        assert_eq!(convert_to_hex_color("-1"), u32::MAX);
    }

    #[test]
    fn hex_color_quirks() {
        // Hex strings are not understood without the host adapter.
        assert_eq!(convert_to_hex_color("#FF0000"), 0);
        assert_eq!(convert_to_hex_color("0xFF0000"), 0);
        assert_eq!(convert_to_hex_color("abc"), 0);
        assert_eq!(convert_to_hex_color(""), 0);
    }

    #[test]
    fn hex_color_with_adapter() {
        let parse = |s: &str| {
            if s == "#FF0000" {
                Some(0xffff_0000)
            } else {
                None
            }
        };
        assert_eq!(
            convert_to_hex_color_with("#FF0000", Some(&parse)),
            0xffff_0000
        );
        assert_eq!(convert_to_hex_color_with("16", Some(&parse)), 16);
    }

    #[test]
    fn to_argb_normalises_channels() {
        let (a, r, g, b) = to_argb("4294901760");
        assert_eq!((a, r, g, b), (1.0, 1.0, 0.0, 0.0));
        let (a, r, g, b) = to_argb_hex(0x80_40_c0_10);
        assert_eq!(
            (a, r, g, b),
            (128.0 / 255.0, 64.0 / 255.0, 192.0 / 255.0, 16.0 / 255.0)
        );
        assert_eq!(to_argb("#FF0000"), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn float_prefix_rules() {
        assert_eq!(convert_to_float("1.5x"), 1.5);
        assert_eq!(convert_to_float("0"), 0.0);
        assert_eq!(convert_to_float(" 3"), 3.0);
        assert_eq!(convert_to_float("-2.5"), -2.5);
        assert_eq!(convert_to_float("1e"), 1.0);
        assert_eq!(convert_to_float("1e99"), 0.0);
        assert_eq!(convert_to_float(""), 0.0);
        assert_eq!(convert_to_float("abc"), 0.0);
        assert_eq!(convert_to_float("inf"), f32::INFINITY);
    }

    #[test]
    fn double_to_string_has_fixed_six_decimals() {
        assert_eq!(convert_double_to_string(1.0), "1.000000");
        assert_eq!(convert_double_to_string(1.5), "1.500000");
        assert_eq!(convert_double_to_string(-0.25), "-0.250000");
        assert_eq!(convert_double_to_string(1.0 / 3.0), "0.333333");
        assert_eq!(convert_double_to_string(2.0 / 3.0), "0.666667");
    }

    #[test]
    fn split_on_delimiter_set_keeps_empty_tokens() {
        assert_eq!(convert_split("a,,b", ","), vec!["a", "", "b"]);
        assert_eq!(convert_split("", ","), vec![""]);
        assert_eq!(convert_split("a", ","), vec!["a"]);
        assert_eq!(convert_split("a b|c", " |"), vec!["a", "b", "c"]);
        assert_eq!(convert_split(",a,", ","), vec!["", "a", ""]);
    }

    #[test]
    fn ascii_to_utf16_widens_bytes() {
        assert_eq!(ascii_to_utf16("Ab~"), vec![0x41, 0x62, 0x7e]);
        assert!(ascii_to_utf16("").is_empty());
        // Not UTF-8 aware: U+00E9 (two UTF-8 bytes) is widened byte by byte.
        assert_eq!(ascii_to_utf16("\u{e9}"), vec![0xc3, 0xa9]);
        assert_eq!(ascii_to_utf16_bytes(&[0xff, 0x00]), vec![0xff, 0x00]);
    }
}
