//! C entry points the Rust modules call back into (`bridge/kr_cpp_modules.h`)
//! and the `kr-ffi` wrappers, each `unsafe` block documented.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_longlong, c_void};

use kr_ffi::bindings::image::{Image_ErrorCode, OH_ImageSourceNative, OH_PixelmapNative};
use kr_ffi::bindings::system::{OH_NativeVSync, OH_Preferences};

#[cfg(target_env = "ohos")]
extern "C-unwind" {
    // bridge/kr_cpp_modules.cpp
    pub fn KRCppModule_HasCustomLogAdapter() -> bool;
    pub fn KRCppModule_Log(level: c_int, tag: *const c_char, msg: *const c_char);
}

#[cfg(not(target_env = "ohos"))]
mod host {
    //! Host stand-ins: these islands only exist inside libkuikly.so.
    use super::*;
    macro_rules! stub {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty),* $(,)?) => {
            $(#[allow(non_snake_case, unused_variables, clippy::missing_safety_doc)]
            pub unsafe extern "C-unwind" fn $name($($arg: $ty),*) -> $ret {
                panic!("{} requires the C++ renderer", stringify!($name))
            })*
        };
    }
    stub! {
        KRCppModule_HasCustomLogAdapter() -> bool,
        KRCppModule_Log(_1: c_int, _2: *const c_char, _3: *const c_char) -> (),
    }
}

#[cfg(not(target_env = "ohos"))]
pub use host::*;

/// `KRRenderAdapterManager::Log` (custom adapter or hilog, domain 0x7).
pub(crate) fn adapter_log(level: c_int, tag: &CStr, msg: &str) {
    let Ok(msg) = std::ffi::CString::new(msg) else {
        return;
    };
    // SAFETY: both pointers are live NUL-terminated strings for the call.
    unsafe { KRCppModule_Log(level, tag.as_ptr(), msg.as_ptr()) };
}

pub(crate) type DestroyPixelmap =
    unsafe extern "C" fn(pixelmap: *mut *mut OH_PixelmapNative) -> Image_ErrorCode;

/// `OH_PixelmapNative_Destroy` was a weak symbol in the C++ module (absent
/// before API 18); resolve it at runtime so the .so still loads there.
pub(crate) fn pixelmap_destroy_fn() -> Option<DestroyPixelmap> {
    static FN: std::sync::OnceLock<Option<DestroyPixelmap>> = std::sync::OnceLock::new();
    *FN.get_or_init(|| {
        // SAFETY: RTLD_DEFAULT lookup of a C symbol; the signature is the
        // one declared by the NDK header.
        unsafe {
            let p = libc::dlsym(libc::RTLD_DEFAULT, c"OH_PixelmapNative_Destroy".as_ptr());
            (!p.is_null()).then(|| std::mem::transmute::<*mut c_void, DestroyPixelmap>(p))
        }
    })
}

/// Releases a pixelmap the way `KRMemoryCacheModule::ReleasePixelmap` did.
pub(crate) unsafe fn release_pixelmap(pixelmap: *mut OH_PixelmapNative) {
    match pixelmap_destroy_fn() {
        // SAFETY: `pixelmap` is a live `OH_PixelmapNative *` owned by us.
        Some(destroy) => {
            let mut handle = pixelmap;
            unsafe { destroy(&mut handle) };
        }
        // SAFETY: same.
        None => pixelmap_release(pixelmap),
    }
}

// ---- NDK wrappers: the real calls exist only in the OHOS build; host
// builds link the modules for unit tests, so every wrapper has a no-op twin.

pub(crate) type VsyncCallback = unsafe extern "C" fn(timestamp: c_longlong, data: *mut c_void);

/// `OH_NativeVSync_Create`.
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
pub(crate) fn vsync_request_frame(
    handle: *mut OH_NativeVSync,
    callback: VsyncCallback,
    data: *mut c_void,
) {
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

/// `OH_ImageSourceNative_CreateFromUri` -> `(source, code)`; `source` is
/// NULL unless `code == 0`.
pub(crate) fn image_source_from_uri(uri: &CStr, len: usize) -> (*mut OH_ImageSourceNative, i32) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `uri` is a live NUL-terminated string of `len` bytes.
    let out = unsafe {
        let mut source: *mut OH_ImageSourceNative = std::ptr::null_mut();
        let code = kr_ffi::bindings::image::OH_ImageSourceNative_CreateFromUri(
            uri.as_ptr().cast_mut(),
            len,
            &mut source,
        );
        (source, code as i32)
    };
    #[cfg(not(target_env = "ohos"))]
    let out = {
        let _ = (uri, len);
        (std::ptr::null_mut(), -1)
    };
    out
}

/// `OH_ImageSourceNative_CreatePixelmap` with `IMAGE_DYNAMIC_RANGE_AUTO`.
pub(crate) fn image_source_create_pixelmap(
    source: *mut OH_ImageSourceNative,
) -> *mut OH_PixelmapNative {
    #[cfg(target_env = "ohos")]
    // SAFETY: `source` is live; the options handle is checked and released
    // exactly once; the pixelmap (possibly NULL) is returned to the caller.
    let out = unsafe {
        let mut pixelmap: *mut OH_PixelmapNative = std::ptr::null_mut();
        let mut options: *mut kr_ffi::bindings::image::OH_DecodingOptions = std::ptr::null_mut();
        if kr_ffi::bindings::image::OH_DecodingOptions_Create(&mut options) == 0 {
            kr_ffi::bindings::image::OH_DecodingOptions_SetDesiredDynamicRange(
                options,
                kr_ffi::bindings::image::IMAGE_DYNAMIC_RANGE_IMAGE_DYNAMIC_RANGE_AUTO as i32,
            );
            kr_ffi::bindings::image::OH_ImageSourceNative_CreatePixelmap(
                source,
                options,
                &mut pixelmap,
            );
            kr_ffi::bindings::image::OH_DecodingOptions_Release(options);
        }
        pixelmap
    };
    #[cfg(not(target_env = "ohos"))]
    let out = {
        let _ = source;
        std::ptr::null_mut()
    };
    out
}

/// `OH_ImageSourceNative_Release`.
pub(crate) fn image_source_release(source: *mut OH_ImageSourceNative) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `source` was created by `image_source_from_uri`.
    unsafe {
        kr_ffi::bindings::image::OH_ImageSourceNative_Release(source);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = source;
    }
}

/// `OH_PixelmapNative_GetImageInfo` -> `(width, height)` (0, 0 on failure).
pub(crate) fn pixelmap_size(pixelmap: *mut OH_PixelmapNative) -> (u32, u32) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `pixelmap` is live; `info` is released exactly once when created.
    let out = unsafe {
        use kr_ffi::bindings::image::{
            OH_PixelmapImageInfo_Create, OH_PixelmapImageInfo_GetHeight,
            OH_PixelmapImageInfo_GetWidth, OH_PixelmapImageInfo_Release,
            OH_PixelmapNative_GetImageInfo, OH_Pixelmap_ImageInfo,
        };
        let mut width = 0;
        let mut height = 0;
        let mut info: *mut OH_Pixelmap_ImageInfo = std::ptr::null_mut();
        if OH_PixelmapImageInfo_Create(&mut info) == 0 {
            if OH_PixelmapNative_GetImageInfo(pixelmap, info) == 0 {
                OH_PixelmapImageInfo_GetWidth(info, &mut width);
                OH_PixelmapImageInfo_GetHeight(info, &mut height);
            }
            OH_PixelmapImageInfo_Release(info);
        }
        (width, height)
    };
    #[cfg(not(target_env = "ohos"))]
    let out = {
        let _ = pixelmap;
        (0, 0)
    };
    out
}

/// `OH_PixelmapNative_Release` (the pre-API-18 path of `ReleasePixelmap`).
pub(crate) fn pixelmap_release(pixelmap: *mut OH_PixelmapNative) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `pixelmap` is a live handle owned by the caller.
    unsafe {
        kr_ffi::bindings::image::OH_PixelmapNative_Release(pixelmap);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = pixelmap;
    }
}

/// `OH_Preferences_Open` with the option setters of `DataOhPreferences`.
#[allow(clippy::needless_return)] // early returns inside the cfg'd block
pub(crate) fn preferences_open(bundle_name: &CStr, file_name: &CStr) -> *mut OH_Preferences {
    #[cfg(target_env = "ohos")]
    // SAFETY: handles are checked for NULL, used only while valid and the
    // option is destroyed exactly once on every path.
    unsafe {
        use kr_ffi::bindings::system::{
            OH_PreferencesOption_Create, OH_PreferencesOption_Destroy,
            OH_PreferencesOption_SetBundleName, OH_PreferencesOption_SetDataGroupId,
            OH_PreferencesOption_SetFileName, OH_Preferences_ErrCode_PREFERENCES_OK,
        };
        let ok = OH_Preferences_ErrCode_PREFERENCES_OK as i32;
        let option = OH_PreferencesOption_Create();
        if option.is_null() {
            return std::ptr::null_mut();
        }
        if OH_PreferencesOption_SetFileName(option, file_name.as_ptr()) != ok
            || OH_PreferencesOption_SetDataGroupId(option, c"".as_ptr()) != ok
            || OH_PreferencesOption_SetBundleName(option, bundle_name.as_ptr()) != ok
        {
            OH_PreferencesOption_Destroy(option);
            return std::ptr::null_mut();
        }
        let mut err_code = ok;
        let preferences = kr_ffi::bindings::system::OH_Preferences_Open(option, &mut err_code);
        OH_PreferencesOption_Destroy(option);
        if preferences.is_null() || err_code != ok {
            return std::ptr::null_mut();
        }
        return preferences;
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (bundle_name, file_name);
        std::ptr::null_mut()
    }
}

/// `OH_Preferences_Close`.
pub(crate) fn preferences_close(handle: *mut OH_Preferences) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `handle` was opened by `preferences_open`.
    unsafe {
        kr_ffi::bindings::system::OH_Preferences_Close(handle);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = handle;
    }
}

/// `OH_Preferences_SetString`.
pub(crate) fn preferences_set_string(handle: *mut OH_Preferences, key: &CStr, value: &CStr) {
    #[cfg(target_env = "ohos")]
    // SAFETY: `handle` is open; both strings are live and NUL-terminated.
    unsafe {
        kr_ffi::bindings::system::OH_Preferences_SetString(handle, key.as_ptr(), value.as_ptr());
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (handle, key, value);
    }
}

/// `OH_Preferences_GetString` -> `None` when the key is absent.
#[allow(clippy::needless_return)] // early returns inside the cfg'd block
pub(crate) fn preferences_get_string(handle: *mut OH_Preferences, key: &CStr) -> Option<String> {
    #[cfg(target_env = "ohos")]
    // SAFETY: `handle` is open; `value` is only read (and freed with the
    // matching `OH_Preferences_FreeString`) when the call reports success.
    unsafe {
        use kr_ffi::bindings::system::{
            OH_Preferences_ErrCode_PREFERENCES_OK, OH_Preferences_FreeString,
            OH_Preferences_GetString,
        };
        let mut value: *mut c_char = std::ptr::null_mut();
        let mut len = 0;
        let ret = OH_Preferences_GetString(handle, key.as_ptr(), &mut value, &mut len);
        if ret != OH_Preferences_ErrCode_PREFERENCES_OK as i32 || value.is_null() {
            return None;
        }
        let result = CStr::from_ptr(value).to_string_lossy().into_owned();
        OH_Preferences_FreeString(value);
        return Some(result);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (handle, key);
        None
    }
}
