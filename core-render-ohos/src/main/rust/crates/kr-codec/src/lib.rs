//! UTF conversion, URL / Base64 / MD5 / SHA-256 helpers migrated from
//! `libohos_render/utils/KRUtfUtil.cpp` and `expand/modules/codec/`.
//!
//! The C++ code is the specification, quirks included. `utf` follows the
//! replacement rules of simdutf 9.3.0 (the version the device build uses) so
//! host and device produce identical output for malformed input.
#![forbid(unsafe_code)]

mod hex;

pub mod base64;
pub mod md5;
pub mod sha256;
pub mod url;
pub mod utf;
