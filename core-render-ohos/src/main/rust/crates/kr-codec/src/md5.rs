//! MD5 migrated from `expand/modules/codec/KRCodec.cpp` and `codec.c`.

use crate::hex;
use md5::{Digest, Md5};

/// Middle 16 hex characters of the lowercase MD5 (`KRMd5`): hex digits
/// 8..24, i.e. digest bytes 4..12.
pub fn md5(input: &[u8]) -> String {
    let full = md5_with_32(input);
    full[8..24].to_owned()
}

/// Lowercase 32-character hex MD5 (`KRMd5With32`).
pub fn md5_with_32(input: &[u8]) -> String {
    hex::lower(Md5::digest(input).as_slice())
}

/// Uppercase 32-character hex MD5 (`kuikly_md5` in `codec.c`).
pub fn md5_uppercase(input: &[u8]) -> String {
    hex::upper(Md5::digest(input).as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        assert_eq!(md5_with_32(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_with_32(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_with_32(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        assert_eq!(
            md5_with_32(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
        // 56 bytes force the two-block padding form.
        assert_eq!(md5_with_32(&[b'a'; 56]), "3b0c8ac703f828b04c6c197006d17218");
    }

    #[test]
    fn md5_is_middle_slice_of_full_digest() {
        let full = md5_with_32(b"abc");
        assert_eq!(md5(b"abc"), full[8..24]);
        assert_eq!(md5(b"abc"), "3cd24fb0d6963f7d");
        assert_eq!(md5(b""), md5_with_32(b"")[8..24].to_owned());
        assert_eq!(md5(b"").len(), 16);
        assert!(md5(b"x").is_ascii());
        assert!(md5(b"x")
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }

    #[test]
    fn uppercase_matches_codec_c() {
        assert_eq!(md5_uppercase(b"abc"), "900150983CD24FB0D6963F7D28E17F72");
        assert_eq!(md5_uppercase(b""), "D41D8CD98F00B204E9800998ECF8427E");
    }
}
