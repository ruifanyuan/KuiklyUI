//! `expand/modules/preferences/KROhPreferences.{h,cpp}` on `OH_Preferences*`.

use std::ffi::CString;
use std::sync::Mutex;

use kr_ffi::bindings::system::OH_Preferences;

use super::Preferences;

pub struct DataOhPreferences {
    preferences: Mutex<*mut OH_Preferences>,
}

// The handle is only used under the lock.
unsafe impl Send for DataOhPreferences {}
unsafe impl Sync for DataOhPreferences {}

impl DataOhPreferences {
    /// Opens the preferences named `file_name` for `bundle_name` (an empty
    /// bundle name selects the running application).
    pub fn new(bundle_name: &str, file_name: &str) -> DataOhPreferences {
        let preferences = open(bundle_name, file_name);
        DataOhPreferences {
            preferences: Mutex::new(preferences),
        }
    }

    /// Process-wide instance for `(bundle_name, file_name)`; the first
    /// caller's arguments win, like the C++ function-local static.
    pub fn shared(bundle_name: &str, file_name: &str) -> std::sync::Arc<DataOhPreferences> {
        static INSTANCE: std::sync::OnceLock<std::sync::Arc<DataOhPreferences>> =
            std::sync::OnceLock::new();
        INSTANCE
            .get_or_init(|| std::sync::Arc::new(DataOhPreferences::new(bundle_name, file_name)))
            .clone()
    }

    pub fn is_open(&self) -> bool {
        !self
            .preferences
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_null()
    }
}

fn open(bundle_name: &str, file_name: &str) -> *mut OH_Preferences {
    let (Ok(bundle), Ok(file)) = (CString::new(bundle_name), CString::new(file_name)) else {
        return std::ptr::null_mut();
    };
    crate::ffi::preferences_open(&bundle, &file)
}

impl Preferences for DataOhPreferences {
    fn get_sync(&self, key: &str, default_value: &str) -> String {
        let Ok(key) = CString::new(key) else {
            return default_value.to_owned();
        };
        let handle = *self.preferences.lock().unwrap_or_else(|p| p.into_inner());
        if handle.is_null() {
            return default_value.to_owned();
        }
        crate::ffi::preferences_get_string(handle, &key).unwrap_or_else(|| default_value.to_owned())
    }

    fn set_sync(&self, key: &str, value: &str) {
        let (Ok(key), Ok(value)) = (CString::new(key), CString::new(value)) else {
            return;
        };
        let handle = *self.preferences.lock().unwrap_or_else(|p| p.into_inner());
        if handle.is_null() {
            return;
        }
        crate::ffi::preferences_set_string(handle, &key, &value);
    }
}

impl Drop for DataOhPreferences {
    fn drop(&mut self) {
        let handle = *self.preferences.lock().unwrap_or_else(|p| p.into_inner());
        if !handle.is_null() {
            crate::ffi::preferences_close(handle);
        }
    }
}
