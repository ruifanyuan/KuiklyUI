//! C bridge implementations. Keep this module free of business logic; it
//! converts between C conventions and the safe Rust crates.

pub mod any_data;
pub mod knative;
pub mod modules;
pub mod capi_modules;
pub mod external;
pub mod richtext;
pub mod perf;

use std::ffi::CStr;
use std::os::raw::c_char;

/// Reads a UTF-8 `const char *` (NULL or invalid UTF-8 -> empty).
///
/// # Safety
/// `ptr` must be NULL or a valid NUL-terminated string for the call.
pub(crate) unsafe fn str_from_c<'a>(ptr: *const c_char) -> std::borrow::Cow<'a, str> {
    if ptr.is_null() {
        return std::borrow::Cow::Borrowed("");
    }
    CStr::from_ptr(ptr).to_string_lossy()
}

/// Runs an export body with panic containment. `on_panic` produces the
/// failure value for the caller.
pub(crate) fn guarded<T, F: FnOnce() -> T + std::panic::UnwindSafe>(
    body: F,
    on_panic: impl FnOnce() -> T,
) -> T {
    match std::panic::catch_unwind(body) {
        Ok(v) => v,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            kr_ffi::hilog::error(&format!("[KRBridge] Rust panic (contained): {msg}"));
            on_panic()
        }
    }
}
