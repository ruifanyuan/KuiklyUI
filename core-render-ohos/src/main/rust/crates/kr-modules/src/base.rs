//! The parts of `export/IKRRenderModuleExport.h` the Rust modules use:
//! root / instance id / module name bookkeeping and the ArkTS forward path.

use std::ffi::CString;
use std::os::raw::c_int;
use std::sync::OnceLock;

use kr_core::callback::RenderCallback;
use kr_core::host::RootPtr;
use kr_core::value::Arg;
use kr_json::Json;

use crate::ffi;

/// `OH_LOG_Print` levels (`hilog/log.h`).
pub const LOG_DEBUG: c_int = 3;
pub const LOG_INFO: c_int = 4;
pub const LOG_ERROR: c_int = 6;

/// Per-instance state every module receives through `set_root_view` /
/// `set_module_name` (`SetRootView` / `SetModuleName` in C++).
#[derive(Default)]
pub struct ModuleBase {
    root: OnceLock<RootPtr>,
    instance_id: OnceLock<String>,
    module_name: OnceLock<String>,
}

impl ModuleBase {
    pub fn new() -> ModuleBase {
        ModuleBase::default()
    }

    pub fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        let _ = self.root.set(root);
        let _ = self.instance_id.set(instance_id.to_owned());
    }

    pub fn set_module_name(&self, name: &str) {
        let _ = self.module_name.set(name.to_owned());
    }

    /// `GetRootView().lock()`: a handle to the page root.
    pub fn root(&self) -> Option<RootPtr> {
        self.root.get().cloned()
    }

    /// `Config()` of the root's context (defaults without a root).
    pub fn config(&self) -> kr_core::context::Config {
        self.root
            .get()
            .map(|root| root.root().config())
            .unwrap_or_default()
    }

    /// `GetInstanceId()`.
    pub fn instance_id(&self) -> &str {
        self.instance_id
            .get()
            .map(String::as_str)
            .unwrap_or_default()
    }

    /// `GetModuleName()`: the name Kotlin used to request this module.
    pub fn module_name(&self) -> &str {
        self.module_name
            .get()
            .map(String::as_str)
            .unwrap_or_default()
    }

    /// `Config()->GetFilesDir()` of the root's context ("" without a root).
    pub fn files_dir(&self) -> String {
        self.config().files_dir
    }

    /// `Config()->GetResfileDir()` of the root's context.
    pub fn resfile_dir(&self) -> String {
        self.config().resfile_dir
    }

    /// `ToCallArkTSMethod(sync, module_name, method, params, callback, keep_alive)`:
    /// `KRArkTSManager::CallModuleMethod` through `kr_core::arkts`. Async
    /// calls return `None` immediately (the C++ `CallArkTSMethod` returned
    /// `nullptr`); sync calls return the ArkTS result. `params` is borrowed
    /// for the call.
    pub fn call_arkts_method_on(
        &self,
        module_name: &str,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
        sync: bool,
    ) -> Option<Json> {
        let instance_id = utf16(self.instance_id());
        kr_core::arkts::call_module_method(
            &instance_id,
            module_name,
            method,
            params,
            callback,
            callback_keep_alive,
            sync,
        )
    }

    /// `CallArkTSMethod`: async call to the ArkTS module of our own name.
    pub fn call_arkts_method(
        &self,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Option<Json> {
        self.call_arkts_method_on(
            self.module_name(),
            method,
            params,
            callback,
            callback_keep_alive,
            false,
        )
    }

    /// `SyncCallArkTSMethod`: blocks for the ArkTS result.
    pub fn sync_call_arkts_method(
        &self,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Option<Json> {
        self.call_arkts_method_on(
            self.module_name(),
            method,
            params,
            callback,
            callback_keep_alive,
            true,
        )
    }

    /// `KRRenderAdapterManager::GetInstance().HasCustomLogAdapter()`.
    pub fn has_custom_log_adapter() -> bool {
        // SAFETY: no arguments; reads a C++ singleton.
        unsafe { ffi::KRCppModule_HasCustomLogAdapter() }
    }
}

/// `ToCallArkTSMethod(sync, module_name, method, params, callback, keep_alive)`
/// for any instance / module pair (used by `kr-perf` through the glue
/// crate): `KRArkTSManager::CallModuleMethod` through `kr_core::arkts`.
/// Async calls return `None` immediately (the C++ `CallArkTSMethod` returned
/// `nullptr`); sync calls return the ArkTS result. `params` is OWNED and
/// consumed by the call.
#[allow(clippy::too_many_arguments)]
pub fn call_arkts_method_on(
    instance_id: &str,
    module_name: &str,
    method: &str,
    params: Option<Json>,
    callback: Option<RenderCallback>,
    callback_keep_alive: bool,
    sync: bool,
) -> Option<Json> {
    let instance_id = utf16(instance_id);
    kr_core::arkts::call_module_method(
        &instance_id,
        module_name,
        method,
        params.as_ref().map(Json::as_ref),
        callback,
        callback_keep_alive,
        sync,
    )
}

/// `CallArkTSMethod` with a UTF-16 string parameter
/// (`KRRenderValue::Make(std::u16string)`), async, no callback.
pub fn call_arkts_method_utf16(
    instance_id: &str,
    module_name: &str,
    method: &str,
    data_utf16: &[u16],
) -> Option<Json> {
    call_arkts_method_on(
        instance_id,
        module_name,
        method,
        Some(Json::string_utf16(data_utf16)),
        None,
        false,
        false,
    )
}

/// `KR_LOG_*_WITH_TAG(tag) << msg` through the adapter manager.
pub fn log_with_tag(level: c_int, tag: &str, msg: &str) {
    let tag = CString::new(tag).unwrap_or_default();
    ffi::adapter_log(level, &tag, msg);
}

/// `KR_LOG_ERROR_WITH_TAG(tag) << msg`.
pub fn log_error(tag: &str, msg: &str) {
    log_with_tag(LOG_ERROR, tag, msg);
}

/// `KRRenderValue::Make(std::u16string)`: a UTF-16 string word.
pub fn utf16(value: &str) -> Json {
    Json::string_utf16(&value.encode_utf16().collect::<Vec<u16>>())
}

/// `KRRenderValue::Make()` / `KREmptyValue()`: JSON null.
pub fn empty_value() -> Json {
    Json::null()
}

/// Builds a map from `(key, value)` pairs (`KRRenderValueMap`).
pub fn map(entries: Vec<(&str, Json)>) -> Json {
    let mut result = Json::object();
    for (key, value) in entries {
        result.object_put(key, &value);
    }
    result
}
