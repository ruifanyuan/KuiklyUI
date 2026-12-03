//! Registry of the Kotlin-facing modules: those implemented in Rust
//! (`crates/kr-modules`) and those business code registers through the
//! public C API (`KRRenderModuleRegister(V2)`, wrapped by
//! `kuikly_rust::bridge::capi_modules`). `LayerHandler::get_module_or_create`
//! consults it before falling back to the ArkTS forward module.
//!
//! Registration is explicit (`kuikly_rust::bridge::modules::init`, called
//! from the napi `Init`): no `inventory` / `linkme`, the OHOS linker behaviour
//! for those is unverified (design doc 2.5).

use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::{Arc, OnceLock, RwLock};

use crate::host::Module;

/// Name a module is registered under when Kotlin asks for a module nobody
/// implemented natively (`FOAWARD_ARTKS_MODULE_NAME` in C++): every call is
/// forwarded to the ArkTS module of the requested name.
pub const FORWARD_MODULE_NAME: &str = "FOAWARD_ARTKS_MODULE_NAME";

pub type ModuleCreator = fn() -> Arc<dyn Module>;

static REGISTRY: OnceLock<RwLock<HashMap<&'static str, ModuleCreator>>> = OnceLock::new();

/// The C entry points of one `KRRenderModuleRegister(V2)` registration.
#[derive(Clone, Copy)]
pub struct CModuleEntry {
    pub v2: bool,
    pub on_construct: Option<unsafe extern "C-unwind" fn(*const c_char) -> *mut c_void>,
    pub on_destruct: Option<unsafe extern "C-unwind" fn(*const c_void)>,
    pub on_call_method: Option<unsafe extern "C-unwind" fn(*const c_void, *const c_char, c_int, *const c_char, *mut c_void, *mut c_void) -> CallMethodCValue>,
    pub on_call_method_v2: Option<unsafe extern "C-unwind" fn(*const c_void, *const c_char, c_int, *const c_char, *mut c_void, *mut c_void) -> *mut c_void>,
    pub user_data: usize,
}

/// `KRCallMethodCValue` (V1 return value).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct CallMethodCValue {
    pub res: *const c_char,
    pub length: c_int,
    pub free: Option<unsafe extern "C-unwind" fn(*mut c_void)>,
}

/// Builds the Rust wrapper for one C registration.
pub type CModuleCreator = fn(&str, CModuleEntry) -> Arc<dyn Module>;

static C_REGISTRY: OnceLock<RwLock<HashMap<String, (CModuleEntry, CModuleCreator)>>> = OnceLock::new();

fn c_registry() -> &'static RwLock<HashMap<String, (CModuleEntry, CModuleCreator)>> {
    C_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// `KRRenderModuleRegister(V2)`: a later registration for `name` replaces
/// the earlier one (`RegisterModuleCreator` map assignment).
pub fn register_c(name: &str, entry: CModuleEntry, creator: CModuleCreator) {
    c_registry()
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .insert(name.to_owned(), (entry, creator));
}

fn registry() -> &'static RwLock<HashMap<&'static str, ModuleCreator>> {
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Registers `creator` under `name`. A duplicate name is a programming
/// error and panics, like a double `RegisterModuleCreator` would silently
/// overwrite in C++.
pub fn register(name: &'static str, creator: ModuleCreator) {
    let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
    if reg.insert(name, creator).is_some() {
        panic!("module '{name}' registered twice");
    }
}

/// Creates a module for `name`; an unknown name falls back to the forward
/// module (the `IKRRenderModuleExport::CreateModule` rule).
pub fn create(name: &str) -> Option<Arc<dyn Module>> {
    let creator = {
        let reg = registry().read().unwrap_or_else(|p| p.into_inner());
        reg.get(name).copied()
    };
    if let Some(creator) = creator {
        return Some(creator());
    }
    let c_entry = c_registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(name)
        .map(|(entry, creator)| (*entry, *creator));
    if let Some((entry, creator)) = c_entry {
        return Some(creator(name, entry));
    }
    registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(FORWARD_MODULE_NAME)
        .copied()
        .map(|c| c())
}

/// Whether `name` has its own Rust implementation (no forward fallback).
pub fn is_registered(name: &str) -> bool {
    registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .contains_key(name)
        || c_registry()
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(name)
}

/// Names with a dedicated Rust implementation (diagnostics / tests).
pub fn registered_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .keys()
        .copied()
        .collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callback::RenderCallback;
    use crate::host::RootPtr;
    use crate::value::Arg;
    use kr_json::Json;

    struct Dummy;

    impl Module for Dummy {
        fn set_root_view(&self, _: RootPtr, _: &str) {}
        fn set_module_name(&self, _: &str) {}
        fn call_method(
            &self,
            _: bool,
            _: &str,
            _: Arg<'_>,
            _: Option<RenderCallback>,
            _: bool,
        ) -> Option<Json> {
            None
        }
        fn will_destroy(&self) {}
        fn on_destroy(&self) {}
    }

    fn dummy() -> Arc<dyn Module> {
        Arc::new(Dummy)
    }

    #[test]
    fn unknown_names_fall_back_to_the_forward_module() {
        register("KRTestDummyModule", dummy);
        register(FORWARD_MODULE_NAME, dummy);
        assert!(create("KRTestDummyModule").is_some());
        assert!(
            create("No such module").is_some(),
            "forward module handles it"
        );
        assert!(is_registered("KRTestDummyModule"));
        assert!(!is_registered("No such module"));
        assert!(registered_names().contains(&"KRTestDummyModule"));
    }
}
