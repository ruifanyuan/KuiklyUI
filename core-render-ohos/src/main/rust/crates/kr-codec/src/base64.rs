//! Base64 migrated from `expand/modules/codec/KRCodec.cpp` (RFC 4648 section 4,
//! standard alphabet, `=` padding).

use base64::alphabet::STANDARD;
use base64::engine::general_purpose::STANDARD as PADDED;
use base64::engine::{DecodePaddingMode, Engine, GeneralPurpose, GeneralPurposeConfig};

// The C decoder ignores padding and non-canonical trailing bits.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Encodes bytes with the standard alphabet and `=` padding
/// (`KRBase64Encode`). Empty input gives an empty string.
pub fn base64_encode(input: &[u8]) -> String {
    PADDED.encode(input)
}

/// Decodes Base64 (`KRBase64Decode`).
///
/// Quirks kept from the C: decoding stops at the first byte outside the
/// alphabet (padding, whitespace or any other garbage ends the input, the
/// rest is dropped), missing padding is accepted, leftover bits of a
/// non-canonical final quantum are ignored, and a lone trailing character
/// yields nothing.
pub fn base64_decode(input: &[u8]) -> Vec<u8> {
    let end = input
        .iter()
        .position(|&b| !is_alphabet_byte(b))
        .unwrap_or(input.len());
    let payload = &input[..end];
    // One character carries 6 bits, fewer than a byte: the C loop emits
    // nothing for it, while the crate rejects the length.
    let payload = match payload.len() % 4 {
        1 => &payload[..payload.len() - 1],
        _ => payload,
    };
    LENIENT
        .decode(payload)
        .expect("alphabet-only payload with a valid length always decodes")
}

fn is_alphabet_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'/'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foo bar"), "Zm9vIGJhcg==");
        assert_eq!(base64_encode(&[0xFB, 0xFF]), "+/8=");
        assert_eq!(base64_encode(&[0x00, 0x00]), "AAA=");
    }

    #[test]
    fn decode_rfc4648_vectors() {
        assert_eq!(base64_decode(b""), b"");
        assert_eq!(base64_decode(b"Zg=="), b"f");
        assert_eq!(base64_decode(b"Zm8="), b"fo");
        assert_eq!(base64_decode(b"Zm9v"), b"foo");
        assert_eq!(base64_decode(b"Zm9vYg=="), b"foob");
        assert_eq!(base64_decode(b"Zm9vYmE="), b"fooba");
        assert_eq!(base64_decode(b"Zm9vIGJhcg=="), b"foo bar");
    }

    #[test]
    fn encode_decode_round_trip() {
        for len in 0..=66 {
            let raw: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
            assert_eq!(base64_decode(base64_encode(&raw).as_bytes()), raw);
        }
    }

    #[test]
    fn decode_tolerates_missing_padding() {
        assert_eq!(base64_decode(b"Zg"), b"f");
        assert_eq!(base64_decode(b"Zm8"), b"fo");
        assert_eq!(base64_decode(b"Zm9vYg"), b"foob");
        assert_eq!(base64_decode(b"Zm9vYmE"), b"fooba");
    }

    #[test]
    fn decode_stops_at_first_non_alphabet_byte() {
        // Whitespace is not skipped: everything from it on is dropped.
        assert_eq!(base64_decode(b"Zm9v\n"), b"foo");
        assert_eq!(base64_decode(b"Zm9v Zm8="), b"foo");
        assert_eq!(base64_decode(b"Zm9vYg==junk"), b"foob");
        assert_eq!(base64_decode(b"Zm9v=Yg=="), b"foo");
        assert_eq!(base64_decode(b"===="), b"");
        assert_eq!(base64_decode(b"!Zm9v"), b"");
        assert_eq!(base64_decode(&[0xFF, b'Z']), b"");
    }

    #[test]
    fn decode_ignores_leftover_bits_and_lone_character() {
        // "QR" and "QS" share the first 8 bits; the C keeps the byte either way.
        assert_eq!(base64_decode(b"QR"), b"A");
        assert_eq!(base64_decode(b"QS"), b"A");
        assert_eq!(base64_decode(b"Zm9"), b"fo");
        assert_eq!(base64_decode(b"Zm8="), b"fo");
        // A single character carries 6 bits: nothing is emitted.
        assert_eq!(base64_decode(b"Q"), b"");
        assert_eq!(base64_decode(b"Q=Zg=="), b"");
    }
}
