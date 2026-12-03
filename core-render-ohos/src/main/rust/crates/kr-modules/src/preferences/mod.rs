//! `expand/modules/preferences/*`: two interchangeable implementations of
//! the Kotlin `getItem` / `setItem` preferences module. The layer picks
//! `KROhSharedPreferencesModule` when the page asked for the system
//! preferences (`useOhSharedPreferences`), `KRSharedPreferencesModule`
//! (XML file in `filesDir`) otherwise.

pub mod oh_prefs;
pub mod xml_file;

use std::sync::{Arc, OnceLock};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::{utf16, ModuleBase};

pub const SHARED_PREFERENCES_NAME: &str = "KRSharedPreferencesModule";
pub const OH_SHARED_PREFERENCES_NAME: &str = "KROhSharedPreferencesModule";
const METHOD_GET_ITEM: &str = "getItem";
const METHOD_SET_ITEM: &str = "setItem";

/// `getItem`: the key is the params' string form; the value comes back as
/// a UTF-16 string ("" when absent).
pub fn get_item(prefs: Option<&dyn Preferences>, params: Arg<'_>) -> Json {
    let key = value::to_string(params);
    let value = prefs.map(|p| p.get_sync(&key, "")).unwrap_or_default();
    utf16(&value)
}

/// `setItem`: `{"key", "value"}`; both stored as strings.
pub fn set_item(prefs: Option<&dyn Preferences>, params: Arg<'_>) -> Json {
    let obj = Json::parse(&value::to_string(params)).unwrap_or_else(|_| Json::object());
    let get = |key: &str| {
        obj.as_ref()
            .get(key)
            .map(|v| v.to_string_lossy())
            .unwrap_or_default()
    };
    if let Some(prefs) = prefs {
        prefs.set_sync(&get("key"), &get("value"));
        prefs.flush();
    }
    utf16("")
}

/// What both preference back-ends provide (`DataPreferences` /
/// `DataOhPreferences`).
pub trait Preferences: Send + Sync {
    fn get_sync(&self, key: &str, default_value: &str) -> String;
    fn set_sync(&self, key: &str, value: &str);
    /// `KRSharedPreferencesModule` flushes after `setItem`; the system
    /// preferences persist immediately, so this is a no-op there.
    fn flush(&self) {}
}

/// `InitIfNeeded`: the first call fixes the backing store for the process
/// (both C++ back-ends were function-local singletons).
fn init<'a>(
    base: &ModuleBase,
    slot: &'a OnceLock<Box<dyn Preferences>>,
    oh: bool,
) -> Option<&'a dyn Preferences> {
    if let Some(p) = slot.get() {
        return Some(p.as_ref());
    }
    let files_dir = base.files_dir();
    if files_dir.is_empty() {
        return None;
    }
    let _ = slot.set(if oh {
        Box::new(oh_prefs::DataOhPreferences::shared(
            "",
            OH_SHARED_PREFERENCES_NAME,
        )) as Box<dyn Preferences>
    } else {
        Box::new(xml_file::DataPreferences::shared(
            &files_dir,
            SHARED_PREFERENCES_NAME,
        ))
    });
    slot.get().map(|p| p.as_ref())
}

/// `KRSharedPreferencesModule`: XML file `filesDir/KRSharedPreferencesModule`.
#[derive(Default)]
pub struct SharedPreferencesModule {
    base: ModuleBase,
    prefs: OnceLock<Box<dyn Preferences>>,
}

impl Module for SharedPreferencesModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root_view(root, instance_id);
    }
    fn set_module_name(&self, name: &str) {
        self.base.set_module_name(name);
    }
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        let prefs = init(&self.base, &self.prefs, false);
        Some(match method {
            METHOD_GET_ITEM => get_item(prefs, params),
            METHOD_SET_ITEM => set_item(prefs, params),
            _ => utf16(""),
        })
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

/// `KROhSharedPreferencesModule`: system preferences (`OH_Preferences*`).
#[derive(Default)]
pub struct OhSharedPreferencesModule {
    base: ModuleBase,
    prefs: OnceLock<Box<dyn Preferences>>,
}

impl Module for OhSharedPreferencesModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root_view(root, instance_id);
    }
    fn set_module_name(&self, name: &str) {
        self.base.set_module_name(name);
    }
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        let prefs = init(&self.base, &self.prefs, true);
        Some(match method {
            METHOD_GET_ITEM => get_item(prefs, params),
            METHOD_SET_ITEM => set_item(prefs, params),
            _ => utf16(""),
        })
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

/// `Arc<T>` forwards to the back-end it owns (lets the singletons be boxed).
impl<T: Preferences + ?Sized> Preferences for Arc<T> {
    fn get_sync(&self, key: &str, default_value: &str) -> String {
        (**self).get_sync(key, default_value)
    }
    fn set_sync(&self, key: &str, value: &str) {
        (**self).set_sync(key, value);
    }
    fn flush(&self) {
        (**self).flush();
    }
}
