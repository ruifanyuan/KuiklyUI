//! Entry crate linked into libkuikly.so as a static library.
//!
//! Exports the S1 / S2 / S3 C symbols plus the small `KRBridge_*` surface
//! the remaining C++ islands call (declared in
//! `cpp/libohos_render/bridge/kr_bridge.h`).
//!
//! Bridge rules (docs/design/cpp-to-rust-migration.md section 6):
//! - every export is `extern "C"` (or `C-unwind` on Kotlin frames) and
//!   declared in `cpp/libohos_render/bridge/kr_bridge.h` or the public
//!   `api/include/Kuikly/*.h`;
//! - strings cross as UTF-8 `*const c_char` valid for the call; strings
//!   returned to C++ come from `CString::into_raw` and go back through
//!   [`KRBridge_StringFree`];
//! - `KRJSON` words are the only structured value type;
//! - Rust panics never cross the boundary: exports that only move data run
//!   through `catch_unwind`, log, and return a failure value. Exports on a
//!   task / callback / `CallKotlin` path are plain `C-unwind` (design doc
//!   2.3) so K/N exceptions unwind through Rust untouched.

mod bridge;
pub mod root;

#[cfg(not(target_env = "ohos"))]
mod host_stubs;
pub mod napi_init;

use std::os::raw::c_char;

/// Frees a string returned by a `KRBridge_*` function (today: none; the
/// C++ islands and `kr-views` keep the pair for adapters that return one).
///
/// # Safety
/// `s` must be a pointer obtained from this library and not freed before.
#[no_mangle]
pub unsafe extern "C" fn KRBridge_StringFree(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { std::ffi::CString::from_raw(s) });
    }
}
