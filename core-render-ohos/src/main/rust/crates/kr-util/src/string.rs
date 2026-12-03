//! Port of `utils/KRStringUtil.h` (`SplitStringView`, `SplitString`, `isEqual`).
//!
//! The `std::vector<KRAnyValue>` overload is not ported; it depends on the
//! render value type that migrates in a later phase.

/// Port of `SplitStringView`: splits on a whole separator string.
///
/// Quirks kept from C++:
///
/// - the empty string yields no tokens;
/// - a trailing separator yields no trailing empty token (`"a,b,"` -> `["a", "b"]`);
/// - a leading or inner separator yields an empty token (`",a"` -> `["", "a"]`).
///
/// Divergence: C++ loops forever on an empty separator; this returns the whole
/// string as the single token.
pub fn split_string_view<'a>(s: &'a str, separator: &str) -> Vec<&'a str> {
    let mut result = Vec::new();
    if separator.is_empty() {
        result.push(s);
        return result;
    }
    let sz = s.len();
    let mut offset = 0;
    loop {
        let pos = s[offset..].find(separator).map(|p| p + offset);
        match pos {
            Some(pos) if pos < sz => {
                result.push(&s[offset..pos]);
                offset = pos + separator.len();
            }
            _ => break,
        }
        if offset >= sz {
            break;
        }
    }
    if offset < sz {
        result.push(&s[offset..]);
    }
    result
}

/// Port of `SplitString`: same semantics as [`split_string_view`] with owned tokens.
pub fn split_string(s: &str, separator: &str) -> Vec<String> {
    split_string_view(s, separator)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Port of `isEqual2(const char *, const char *)`.
///
/// Quirk kept from C++: `None` (a null pointer) on either side is never equal,
/// even when both sides are `None`.
pub fn is_equal2(str1: Option<&str>, str2: Option<&str>) -> bool {
    match (str1, str2) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Port of `isEqual(const std::string &, const char *)`.
pub fn is_equal(str1: &str, str2: &str) -> bool {
    is_equal2(Some(str1), Some(str2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn splits_normal_input() {
        assert_eq!(split_string_view("a,b,c", ","), vec!["a", "b", "c"]);
        assert_eq!(split_string("a,b,c", ","), owned(&["a", "b", "c"]));
    }

    #[test]
    fn trailing_separator_drops_empty_token_but_leading_keeps_it() {
        assert_eq!(split_string_view("a,b,", ","), vec!["a", "b"]);
        assert_eq!(split_string_view(",a", ","), vec!["", "a"]);
        assert_eq!(split_string_view("a,,b", ","), vec!["a", "", "b"]);
    }

    #[test]
    fn empty_and_missing_separator_cases() {
        assert!(split_string_view("", ",").is_empty());
        assert_eq!(split_string_view("abc", ","), vec!["abc"]);
        assert_eq!(split_string_view("", ""), vec![""]);
        assert_eq!(split_string_view("abc", ""), vec!["abc"]);
    }

    #[test]
    fn multi_character_separator() {
        assert_eq!(split_string_view("1ab2ab", "ab"), vec!["1", "2"]);
        assert_eq!(split_string_view("aaa", "aa"), vec!["", "a"]);
    }

    #[test]
    fn is_equal_helpers_follow_null_semantics() {
        assert!(is_equal("a", "a"));
        assert!(!is_equal("a", "b"));
        assert!(is_equal2(Some("a"), Some("a")));
        assert!(!is_equal2(None, None));
        assert!(!is_equal2(Some("a"), None));
        assert!(!is_equal2(None, Some("")));
    }
}
