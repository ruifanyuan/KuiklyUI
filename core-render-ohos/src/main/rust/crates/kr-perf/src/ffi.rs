//! The few NDK calls the monitors make, each `unsafe` block documented.
//! Host builds get zeroed / null stand-ins so the pure logic stays testable.

use std::ffi::CStr;
use std::os::raw::c_void;

use kr_ffi::bindings::system::{HiDebug_NativeMemInfo, OH_NativeVSync};

pub(crate) type VsyncCallback = unsafe extern "C" fn(i64, *mut c_void);

/// `OH_NativeVSync_Create(name, len)`; NULL on host builds.
pub(crate) fn vsync_create(name: &CStr, len: usize) -> *mut OH_NativeVSync {
    #[cfg(target_env = "ohos")]
    // SAFETY: `name` is a live NUL-terminated string of `len` bytes.
    let out = unsafe { kr_ffi::bindings::system::OH_NativeVSync_Create(name.as_ptr(), len as u32) };
    #[cfg(not(target_env = "ohos"))]
    let out = {
        let _ = (name, len);
        std::ptr::null_mut()
    };
    out
}

/// `OH_NativeVSync_Destroy`.
pub(crate) fn vsync_destroy(handle: *mut OH_NativeVSync) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `handle` came from `vsync_create` and is destroyed once.
    unsafe {
        kr_ffi::bindings::system::OH_NativeVSync_Destroy(handle);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = handle;
    }
}

/// `OH_NativeVSync_RequestFrame`.
pub(crate) fn vsync_request_frame(handle: *mut OH_NativeVSync, callback: VsyncCallback, data: *mut c_void) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `handle` is live; `data` is owned by the callback.
    unsafe {
        kr_ffi::bindings::system::OH_NativeVSync_RequestFrame(handle, Some(callback), data);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (handle, callback, data);
    }
}

/// `OH_HiDebug_GetAppNativeMemInfo`; all zero on host builds.
pub(crate) fn app_native_mem_info() -> HiDebug_NativeMemInfo {
    #[cfg(target_env = "ohos")]
    // SAFETY: `info` is a valid, writable `HiDebug_NativeMemInfo`.
    let info = unsafe {
        let mut info: HiDebug_NativeMemInfo = std::mem::zeroed();
        kr_ffi::bindings::system::OH_HiDebug_GetAppNativeMemInfo(&mut info);
        info
    };
    #[cfg(not(target_env = "ohos"))]
    let info = HiDebug_NativeMemInfo {
        pss: 0,
        vss: 0,
        rss: 0,
        sharedDirty: 0,
        privateDirty: 0,
        sharedClean: 0,
        privateClean: 0,
    };
    info
}
