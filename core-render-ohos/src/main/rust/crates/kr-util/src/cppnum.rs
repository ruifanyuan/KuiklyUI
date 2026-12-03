//! Hand-written equivalents of the C library prefix parsers that back
//! `std::atoi`, `std::stol`, `std::stoi`, `std::stoul` and `std::stof`.
//!
//! All of them parse the longest valid numeric prefix and ignore the rest,
//! exactly like the C functions. `None` means "no digits", which is the case
//! where the C++ `std::sto*` wrappers throw.

/// Strips the leading whitespace accepted by `strtoul` / `strtol` / `strtof`.
fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    i
}

/// Returns `(negative, index_after_sign)`.
fn read_sign(bytes: &[u8], mut i: usize) -> (bool, usize) {
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        let negative = bytes[i] == b'-';
        i += 1;
        return (negative, i);
    }
    (false, i)
}

/// `strtoul(s, NULL, base)` as seen through `std::stoul`.
///
/// Returns `None` when there are no digits or the value overflows (C++
/// throws `std::invalid_argument` / `std::out_of_range`). A negative result
/// wraps like the C function, so `"-1"` yields `u64::MAX`.
pub(crate) fn strtoul_radix(s: &str, base: u32) -> Option<u64> {
    let bytes = s.as_bytes();
    let i = skip_ws(bytes, 0);
    let (negative, mut i) = read_sign(bytes, i);
    if base == 16
        && i + 1 < bytes.len()
        && bytes[i] == b'0'
        && (bytes[i + 1] | 0x20) == b'x'
        && i + 2 < bytes.len()
        && bytes[i + 2].is_ascii_hexdigit()
    {
        i += 2;
    }
    let start = i;
    let mut value: u64 = 0;
    let mut overflow = false;
    while i < bytes.len() {
        let digit = match (bytes[i] as char).to_digit(base) {
            Some(d) => d,
            None => break,
        };
        match value
            .checked_mul(base as u64)
            .and_then(|v| v.checked_add(digit as u64))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start || overflow {
        return None;
    }
    Some(if negative {
        value.wrapping_neg()
    } else {
        value
    })
}

/// `strtol(s, NULL, 10)`: saturates on overflow like the C function does.
pub(crate) fn strtol(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    let i = skip_ws(bytes, 0);
    let (negative, mut i) = read_sign(bytes, i);
    let start = i;
    let mut value: i64 = 0;
    let mut overflow = false;
    while i < bytes.len() {
        let digit = match (bytes[i] as char).to_digit(10) {
            Some(d) => d as i64,
            None => break,
        };
        let next = if negative {
            value.checked_mul(10).and_then(|v| v.checked_sub(digit))
        } else {
            value.checked_mul(10).and_then(|v| v.checked_add(digit))
        };
        match next {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start {
        return None;
    }
    if overflow {
        return Some(if negative { i64::MIN } else { i64::MAX });
    }
    Some(value)
}

/// `std::atoi`: `strtol` followed by a cast to `int` (wrapping on 64-bit).
pub(crate) fn atoi(s: &str) -> i32 {
    strtol(s).unwrap_or(0) as i32
}

/// `std::stoi`: `strtol` followed by a cast to `int` (wrapping on 64-bit).
pub(crate) fn stoi(s: &str) -> Option<i32> {
    strtol(s).map(|v| v as i32)
}

/// `strtof(s, NULL)` as seen through `std::stof`.
///
/// Accepts decimal floats, `inf` / `infinity` and `nan` with an optional sign.
/// Hexadecimal floats are not supported. Returns `None` when there is no
/// number (C++ throws `std::invalid_argument`).
pub(crate) fn strtof(s: &str) -> Option<f32> {
    let bytes = s.as_bytes();
    let i = skip_ws(bytes, 0);
    let (negative, i) = read_sign(bytes, i);
    let sign = if negative { -1.0f32 } else { 1.0f32 };

    let rest = &s[i..];
    let lower = rest.to_ascii_lowercase();
    if lower.starts_with("infinity") {
        return Some(sign * f32::INFINITY);
    }
    if lower.starts_with("inf") {
        return Some(sign * f32::INFINITY);
    }
    if lower.starts_with("nan") {
        return Some(if negative { -f32::NAN } else { f32::NAN });
    }

    // Longest prefix of the decimal grammar: digits [. digits] [e[sign]digits].
    let mut end = i;
    let int_digits = scan_digits(bytes, &mut end);
    let mut frac_digits = 0;
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        frac_digits = scan_digits(bytes, &mut end);
    }
    if int_digits == 0 && frac_digits == 0 {
        // "", ".", ".e1": strtof consumes nothing and std::stof throws.
        return None;
    }
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut exp_end = end + 1;
        if exp_end < bytes.len() && (bytes[exp_end] == b'+' || bytes[exp_end] == b'-') {
            exp_end += 1;
        }
        if exp_end < bytes.len() && bytes[exp_end].is_ascii_digit() {
            end = exp_end;
            scan_digits(bytes, &mut end);
        }
    }
    let parsed: f32 = s[i..end].parse().ok()?;
    if parsed.is_infinite() {
        // "1e99": C++ reports ERANGE and std::stof throws std::out_of_range.
        return None;
    }
    Some(sign * parsed)
}

fn scan_digits(bytes: &[u8], i: &mut usize) -> usize {
    let start = *i;
    while *i < bytes.len() && bytes[*i].is_ascii_digit() {
        *i += 1;
    }
    *i - start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strtoul_radix_matches_c_prefix_parsing() {
        assert_eq!(strtoul_radix(" 12abc", 10), Some(12));
        assert_eq!(strtoul_radix("-1", 10), Some(u64::MAX));
        assert_eq!(strtoul_radix("", 10), None);
        assert_eq!(strtoul_radix("0x10", 10), Some(0));
        assert_eq!(strtoul_radix("0x10", 16), Some(16));
        assert_eq!(strtoul_radix("#", 16), None);
    }

    #[test]
    fn strtol_saturates_like_c() {
        assert_eq!(strtol("-9223372036854775809"), Some(i64::MIN));
        assert_eq!(strtol("9223372036854775808"), Some(i64::MAX));
        assert_eq!(atoi("4294967041"), -255);
        assert_eq!(stoi("x"), None);
    }

    #[test]
    fn strtof_matches_c_prefix_parsing() {
        assert_eq!(strtof("1.5x"), Some(1.5));
        assert_eq!(strtof("1e"), Some(1.0));
        assert_eq!(strtof("1e5"), Some(100_000.0));
        assert_eq!(strtof(".5"), Some(0.5));
        assert_eq!(strtof("."), None);
        assert_eq!(strtof("1e99"), None);
        assert_eq!(strtof("-inf"), Some(f32::NEG_INFINITY));
        assert!(strtof("nan").unwrap().is_nan());
    }
}
