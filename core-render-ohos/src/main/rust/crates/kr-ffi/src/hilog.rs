/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the License of KuiklyUI;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! `hilog/log.h` (`OH_LOG_Print`, `libhilog_ndk.z.so`).
//!
//! On non-OHOS targets the symbol does not exist; [`log`] then writes to
//! stderr so host tests still show the message.

#![allow(non_camel_case_types)]

use std::ffi::CStr;
#[cfg(target_env = "ohos")]
use std::os::raw::c_char;
use std::os::raw::{c_int, c_uint};

/// `LogType` from `hilog/log.h`.
pub type LogType = c_int;
/// `LogLevel` from `hilog/log.h`.
pub type LogLevel = c_int;
/// `LogDomain`: 0x0..=0xFFFF, identifies the subsystem / module.
pub type LogDomain = c_uint;

/// Third-party application logs (the only type available to apps).
pub const LOG_APP: LogType = 0;

pub const LOG_DEBUG: LogLevel = 3;
pub const LOG_INFO: LogLevel = 4;
pub const LOG_WARN: LogLevel = 5;
pub const LOG_ERROR: LogLevel = 6;
pub const LOG_FATAL: LogLevel = 7;

/// Domain used by `KRRenderAdapterManager::Log*` when no adapter is set.
pub const DOMAIN: LogDomain = 0x7;
/// Default tag used by `KR_LOG_*` in `KRRenderLoger.h`.
pub const TAG: &CStr = c"KRRender";

#[cfg(target_env = "ohos")]
unsafe extern "C" {
    fn OH_LOG_Print(
        type_: LogType,
        level: LogLevel,
        domain: LogDomain,
        tag: *const c_char,
        fmt: *const c_char,
        ...
    );
}

/// Format string that keeps the message visible in release logs (every
/// argument is private by default).
#[cfg(target_env = "ohos")]
const PUBLIC_S: &CStr = c"%{public}s";

/// Writes `msg` at `level` with the given `domain` and `tag`.
///
/// An interior NUL truncates the message, as `std::string::c_str()` does on
/// the C++ side.
#[cfg(target_env = "ohos")]
pub fn log(level: LogLevel, domain: LogDomain, tag: &CStr, msg: &str) {
    let msg = match std::ffi::CString::new(msg.split('\0').next().unwrap_or_default()) {
        Ok(msg) => msg,
        Err(_) => return,
    };
    // SAFETY: all pointers are valid NUL-terminated C strings, the varargs
    // match the fixed "%{public}s" format, and OH_LOG_Print copies its inputs
    // before returning.
    unsafe {
        OH_LOG_Print(
            LOG_APP,
            level,
            domain,
            tag.as_ptr(),
            PUBLIC_S.as_ptr(),
            msg.as_ptr(),
        );
    }
}

#[cfg(not(target_env = "ohos"))]
pub fn log(level: LogLevel, domain: LogDomain, tag: &CStr, msg: &str) {
    let level_char = match level {
        LOG_DEBUG => 'D',
        LOG_INFO => 'I',
        LOG_WARN => 'W',
        LOG_ERROR => 'E',
        LOG_FATAL => 'F',
        _ => '?',
    };
    eprintln!("{level_char} {domain:#x}/{}: {msg}", tag.to_string_lossy());
}

/// `log(LOG_INFO, DOMAIN, TAG, msg)`.
pub fn info(msg: &str) {
    log(LOG_INFO, DOMAIN, TAG, msg);
}

/// `log(LOG_DEBUG, DOMAIN, TAG, msg)`.
pub fn debug(msg: &str) {
    log(LOG_DEBUG, DOMAIN, TAG, msg);
}

/// `log(LOG_ERROR, DOMAIN, TAG, msg)`.
pub fn error(msg: &str) {
    log(LOG_ERROR, DOMAIN, TAG, msg);
}

/// Formatted hilog (see design doc section 6, rule 9).
#[macro_export]
macro_rules! kr_log {
    ($level:expr, $($arg:tt)*) => {
        $crate::hilog::log($level, $crate::hilog::DOMAIN, $crate::hilog::TAG, &format!($($arg)*))
    };
}

/// Formatted error log with the `KRRender` tag.
#[macro_export]
macro_rules! kr_log_error {
    ($($arg:tt)*) => {
        $crate::hilog::error(&format!($($arg)*))
    };
}
