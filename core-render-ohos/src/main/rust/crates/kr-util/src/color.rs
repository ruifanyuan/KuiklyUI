//! Port of `utils/KRColor.h` (`kuikly::graphics::Color::FromString`).

use crate::cppnum::{atoi, strtof, strtoul_radix};
use crate::string::split_string;

/// 8-bit RGBA colour packed as `0xAARRGGBB` (`a << 24 | r << 16 | g << 8 | b`),
/// the same layout as the C++ `Color::value` union on little-endian targets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// Opaque black (`0xFF000000`).
    pub const BLACK: Color = Color::rgba(0, 0, 0, 0xff);
    /// Fully transparent black (`0x00000000`).
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);

    /// Unpacks an `0xAARRGGBB` value.
    pub const fn from_argb(value: u32) -> Color {
        Color {
            a: (value >> 24) as u8,
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    /// Builds a colour from 8-bit channels.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    /// Packs to `0xAARRGGBB`.
    pub const fn to_argb(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// `alpha()`: `a / 255.0`.
    pub fn alpha(self) -> f32 {
        (self.a as f64 / 255.0) as f32
    }

    /// `red()`: `r / 255.0`.
    pub fn red(self) -> f32 {
        (self.r as f64 / 255.0) as f32
    }

    /// `green()`: `g / 255.0`.
    pub fn green(self) -> f32 {
        (self.g as f64 / 255.0) as f32
    }

    /// `blue()`: `b / 255.0`.
    pub fn blue(self) -> f32 {
        (self.b as f64 / 255.0) as f32
    }

    /// Port of `Color::FromString`.
    ///
    /// Accepted forms:
    ///
    /// - `rgba(r,g,b,a)`: `r/g/b` are decimal integers truncated to 8 bits,
    ///   `a` is a float in `[0, 1]` multiplied by 255 and truncated (never
    ///   rounded or clamped). Exactly four comma-separated values are required.
    /// - `#AARRGGBB` (9 chars) or `#RRGGBB` (7 chars): `strtoul` base 16, so
    ///   junk after the digits is ignored and a fully invalid hex yields 0.
    ///   Any other `#` length yields opaque black.
    /// - anything else: `atoi`, i.e. a decimal integer. `rgb(...)` is NOT
    ///   understood and parses to 0.
    ///
    /// Where C++ throws (`std::stoul` / `std::stof` on a non-numeric
    /// component) or reads an uninitialised `Color` (empty string, wrong
    /// `rgba` arity), this returns that component as 0 (alpha as 255 when the
    /// alpha text is empty) and the whole colour as fully transparent black.
    pub fn from_string(color_string: &str) -> Color {
        if color_string.is_empty() {
            return Color::TRANSPARENT;
        }
        if let Some(rest) = color_string.strip_prefix("rgba(") {
            // C++ drops the last character (the closing paren) unconditionally.
            let value_string = rest.get(..rest.len().saturating_sub(1)).unwrap_or("");
            let values = split_string(value_string, ",");
            if values.len() != 4 {
                return Color::TRANSPARENT;
            }
            return Color {
                r: channel(&values[0]),
                g: channel(&values[1]),
                b: channel(&values[2]),
                a: alpha_channel(&values[3]),
            };
        }
        if let Some(hex) = color_string.strip_prefix('#') {
            return match color_string.len() {
                9 => Color::from_argb(strtoul_radix(hex, 16).unwrap_or(0) as u32),
                7 => Color::from_argb(strtoul_radix(hex, 16).unwrap_or(0) as u32 | 0xff00_0000),
                _ => Color::BLACK,
            };
        }
        Color::from_argb(atoi(color_string) as u32)
    }
}

/// `values[i].length() > 0 ? std::stoul(values[i]) & 0xff : 0`
fn channel(text: &str) -> u8 {
    if text.is_empty() {
        return 0;
    }
    strtoul_radix(text, 10).unwrap_or(0) as u8
}

/// `values[3].length() > 0 ? (uint32_t)(std::stof(values[3]) * 0xff) & 0xff : 0xff`
fn alpha_channel(text: &str) -> u8 {
    if text.is_empty() {
        return 0xff;
    }
    match strtof(text) {
        Some(alpha) => (alpha * 255.0) as u32 as u8,
        None => 0xff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_channels_are_truncated_not_rounded() {
        // 0.9411764705882353 == 240 / 255 as sent by the ets side.
        let c = Color::from_string("rgba(0,0,0,0.9411764705882353)");
        assert_eq!(c, Color::rgba(0, 0, 0, 240));
        assert_eq!(c.to_argb(), 0xf000_0000);

        let c = Color::from_string("rgba(255, 128, 1, 0.5)");
        assert_eq!(c, Color::rgba(255, 128, 1, 127));
        assert_eq!(c.to_argb(), 0x7fff_8001);
        assert_eq!(c.alpha(), 127.0 / 255.0);
    }

    #[test]
    fn rgba_quirks_are_preserved() {
        // Values are masked to 8 bits, negative stoul wraps, whitespace and
        // trailing junk are tolerated, alpha above 1 wraps instead of clamping.
        let c = Color::from_string("rgba(300,-1, 5,4)");
        assert_eq!(c, Color::rgba(44, 255, 5, 252));
        // Non-numeric channel: C++ throws; here 0 / 255.
        let c = Color::from_string("rgba(x,2,3,1)");
        assert_eq!(c, Color::rgba(0, 2, 3, 255));
        // Empty channel text is 0, except alpha which defaults to opaque.
        let c = Color::from_string("rgba(,1,2,0.5)");
        assert_eq!(c, Color::rgba(0, 1, 2, 127));
    }

    #[test]
    fn rgba_requires_exactly_four_values() {
        assert_eq!(Color::from_string("rgba(1,2,3)"), Color::TRANSPARENT);
        assert_eq!(Color::from_string("rgba(1,2,3,4,5)"), Color::TRANSPARENT);
        assert_eq!(Color::from_string("rgba("), Color::TRANSPARENT);
        // Trailing separator yields no extra token, so this is still 4 values.
        assert_eq!(
            Color::from_string("rgba(1,2,3,4,)"),
            Color::rgba(1, 2, 3, 252)
        );
    }

    #[test]
    fn hex_forms() {
        assert_eq!(Color::from_string("#FF0000"), Color::rgba(255, 0, 0, 255));
        assert_eq!(Color::from_string("#80FF0000"), Color::rgba(255, 0, 0, 128));
        assert_eq!(Color::from_string("#80ff0000"), Color::rgba(255, 0, 0, 128));
        // strtoul stops at the first invalid digit.
        assert_eq!(Color::from_string("#12ZZZZZZ"), Color::rgba(0, 0, 0x12, 0));
        assert_eq!(Color::from_string("#ZZZZZZZZ"), Color::TRANSPARENT);
    }

    #[test]
    fn wrong_hex_length_is_opaque_black() {
        assert_eq!(Color::from_string("#FFF"), Color::BLACK);
        assert_eq!(Color::from_string("#"), Color::BLACK);
        assert_eq!(Color::from_string("#1234567"), Color::BLACK);
    }

    #[test]
    fn other_strings_go_through_atoi() {
        assert_eq!(Color::from_string("4294967041").to_argb(), 0xffff_ff01);
        assert_eq!(Color::from_string("-1"), Color::rgba(255, 255, 255, 255));
        assert_eq!(Color::from_string(" 12abc"), Color::rgba(0, 0, 0x0c, 0));
        assert_eq!(Color::from_string(""), Color::TRANSPARENT);
        // rgb() is not understood by the C++ parser.
        assert_eq!(Color::from_string("rgb(255,0,0)"), Color::TRANSPARENT);
    }

    #[test]
    fn argb_round_trip_and_accessors() {
        let c = Color::from_argb(0x80_40_c0_10);
        assert_eq!((c.a, c.r, c.g, c.b), (0x80, 0x40, 0xc0, 0x10));
        assert_eq!(c.to_argb(), 0x8040_c010);
        assert_eq!(c.red(), 0x40 as f32 / 255.0);
        assert_eq!(c.green(), 0xc0 as f32 / 255.0);
        assert_eq!(c.blue(), 0x10 as f32 / 255.0);
    }
}
