//! SHA-256 migrated from `expand/modules/codec/KRCodec.cpp` and `codec.c`.

use crate::hex;
use sha2::{Digest, Sha256};

/// Lowercase 64-character hex SHA-256 (`KRSha256`).
pub fn sha256(input: &[u8]) -> String {
    hex::lower(Sha256::digest(input).as_slice())
}

/// Uppercase 64-character hex SHA-256 (`kuikly_sha256` in `codec.c`).
pub fn sha256_uppercase(input: &[u8]) -> String {
    hex::upper(Sha256::digest(input).as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' characters (NIST CAVP test).
        assert_eq!(
            sha256(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn uppercase_matches_codec_c() {
        assert_eq!(
            sha256_uppercase(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
        assert_eq!(sha256_uppercase(b"").len(), 64);
        assert!(sha256(b"x")
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }
}
