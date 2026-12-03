//! URL component percent-encoding migrated from `expand/modules/codec/KRCodec.cpp`.

/// RFC 3986 producers use uppercase hexadecimal digits.
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Percent-encodes every byte that is not in the `encodeURIComponent` safe
/// set (`KREncodeURLComponent`).
///
/// Unescaped: `A-Z a-z 0-9 - _ . ! ~ * ' ( )`. Every other byte, including
/// each byte of a multi-byte character, becomes `%XX` (uppercase).
pub fn encode_url_component(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input {
        if is_unreserved(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX_UPPER[(b >> 4) as usize] as char);
            out.push(HEX_UPPER[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Decodes `%XX` escapes (`KRDecodeURLComponent`).
///
/// A `%` that is not followed by two hex digits is copied verbatim; the
/// following bytes are then processed normally. Case of the digits is
/// ignored. The result is raw bytes, exactly like the C++ `std::string`.
pub fn decode_url_component(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' && i + 2 < input.len() {
            if let (Some(high), Some(low)) = (hex_value(input[i + 1]), hex_value(input[i + 2])) {
                out.push(high << 4 | low);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
        )
}

/// `std::isxdigit` restricted to ASCII, which is the only well-defined part
/// of the C behaviour.
fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_keeps_encodeuricomponent_safe_set() {
        assert_eq!(encode_url_component(b""), "");
        assert_eq!(encode_url_component(b"AZaz09-_.!~*'()"), "AZaz09-_.!~*'()");
        assert_eq!(encode_url_component(b"a b"), "a%20b");
        assert_eq!(encode_url_component(b"100%"), "100%25");
        // JavaScript's reserved set is escaped too.
        assert_eq!(
            encode_url_component(b"a+b/c=d&e?f#g"),
            "a%2Bb%2Fc%3Dd%26e%3Ff%23g"
        );
        assert_eq!(encode_url_component(b";:@,$[]"), "%3B%3A%40%2C%24%5B%5D");
        assert_eq!(encode_url_component(b"\xE4\xB8\xAD"), "%E4%B8%AD");
        assert_eq!(
            encode_url_component(&[0x00, 0x7F, 0x80, 0xFF]),
            "%00%7F%80%FF"
        );
    }

    #[test]
    fn decode_decodes_hex_pairs_case_insensitively() {
        assert_eq!(decode_url_component(b""), b"");
        assert_eq!(decode_url_component(b"abc"), b"abc");
        assert_eq!(decode_url_component(b"a%20b"), b"a b");
        assert_eq!(decode_url_component(b"%E4%B8%AD"), "\u{4E2D}".as_bytes());
        assert_eq!(decode_url_component(b"%e4%b8%ad"), "\u{4E2D}".as_bytes());
        assert_eq!(decode_url_component(b"%ff"), &[0xFF]);
        assert_eq!(decode_url_component(b"%41%4a"), b"AJ");
    }

    #[test]
    fn decode_keeps_malformed_escapes_verbatim() {
        assert_eq!(decode_url_component(b"%"), b"%");
        assert_eq!(decode_url_component(b"a%"), b"a%");
        assert_eq!(decode_url_component(b"a%2"), b"a%2");
        assert_eq!(decode_url_component(b"%zz"), b"%zz");
        assert_eq!(decode_url_component(b"%%%41"), b"%%A");
        assert_eq!(decode_url_component(b"%4%41"), b"%4A");
        assert_eq!(decode_url_component(b"100%"), b"100%");
        // A valid escape right after a malformed one is still decoded.
        assert_eq!(decode_url_component(b"%xG%20"), b"%xG ");
        // Only ASCII hex digits count; non-ASCII bytes pass through.
        assert_eq!(decode_url_component(b"%\xC3%A9"), b"%\xC3\xA9");
    }

    #[test]
    fn round_trip() {
        let raw = "a b&c=\u{4E2D}\u{1F600}";
        let encoded = encode_url_component(raw.as_bytes());
        assert_eq!(encoded, "a%20b%26c%3D%E4%B8%AD%F0%9F%98%80");
        assert_eq!(decode_url_component(encoded.as_bytes()), raw.as_bytes());
    }
}
