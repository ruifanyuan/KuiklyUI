//! Platform services the monitors need: tagged logging and the ArkTS
//! module callback. Injected by the glue crate; without one (host tests)
//! both are no-ops.

use std::sync::{Arc, OnceLock};

/// `LogLevel` values shared with `hilog/log.h` and the C++ log adapters.
pub const LOG_DEBUG: i32 = 3;
pub const LOG_INFO: i32 = 4;
pub const LOG_ERROR: i32 = 6;

pub trait Platform: Send + Sync {
    /// `KR_LOG_<level>_WITH_TAG(tag) << msg`.
    fn log(&self, level: i32, tag: &str, msg: &str);
    /// `CallArkTSMethod(instance_id, CallModuleMethod, module, method,
    /// data_utf16)` scheduled onto the main thread.
    fn call_arkts(&self, instance_id: &str, module_name: &str, method: &str, data_utf16: &[u16]);
}

pub(crate) static PLATFORM: OnceLock<Arc<dyn Platform>> = OnceLock::new();

pub(crate) fn platform() -> Option<&'static Arc<dyn Platform>> {
    PLATFORM.get()
}

pub(crate) fn log(level: i32, tag: &str, msg: &str) {
    if let Some(platform) = platform() {
        platform.log(level, tag, msg);
    }
}

pub(crate) fn info(tag: &str, msg: &str) {
    log(LOG_INFO, tag, msg);
}

pub(crate) fn error(tag: &str, msg: &str) {
    log(LOG_ERROR, tag, msg);
}
