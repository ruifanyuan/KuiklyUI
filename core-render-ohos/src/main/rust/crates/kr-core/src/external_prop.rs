//! The business-side prop handlers registered through the public C API
//! (`KRRenderViewSetExternalPropHandler` / `...V2`). A prop no view handles
//! (`IKRRenderViewExport::ToSetProp` -> `SetProp` false) and every
//! `ResetProp` goes to them. The function pointers are stored here; the
//! `KRAnyData` records handed to them are built by the `KRAnyData*` C ABI,
//! installed as [`AnyDataBridge`] by `kuikly_rust` (kr-core cannot depend
//! on the crate that owns `KRAnyData`).
//!
//! V2 handlers receive the instance id and win over V1 handlers; registering
//! one family clears the other, exactly like the C++ globals did.

use std::ffi::CString;
use std::os::raw::{c_char, c_void};
use std::sync::{Arc, OnceLock, RwLock};

use kr_json::JsonRef;

use crate::value::Arg;

/// `KRRenderViewOnSetProp`: `(ArkUI_NodeHandle, propKey, propValue) -> handled`.
pub type OnSetProp = unsafe extern "C-unwind" fn(*mut c_void, *const c_char, KRAnyData) -> bool;
/// `KRRenderViewOnResetProp`: `(ArkUI_NodeHandle, propKey) -> handled`.
pub type OnResetProp = unsafe extern "C-unwind" fn(*mut c_void, *const c_char) -> bool;
/// `KRRenderViewOnSetPropV2`: `(instanceId, ArkUI_NodeHandle, propKey, propValue)`.
pub type OnSetPropV2 = unsafe extern "C-unwind" fn(u64, *mut c_void, *const c_char, KRAnyData) -> bool;
/// `KRRenderViewOnResetPropV2`.
pub type OnResetPropV2 = unsafe extern "C-unwind" fn(u64, *mut c_void, *const c_char) -> bool;

/// `KRAnyData` (`void *` in `KRAnyData.h`).
pub type KRAnyData = *mut c_void;

/// `KRRenderViewOnSetProp` family: both pointers are set together (either
/// may be NULL, which the C++ code treated as "no handler").
#[derive(Clone, Copy)]
pub struct Handlers {
    pub set: Option<OnSetProp>,
    pub reset: Option<OnResetProp>,
}

#[derive(Clone, Copy)]
pub struct HandlersV2 {
    pub set: Option<OnSetPropV2>,
    pub reset: Option<OnResetPropV2>,
}

#[derive(Default)]
struct Registry {
    v1: Option<Handlers>,
    v2: Option<HandlersV2>,
}

static REGISTRY: OnceLock<RwLock<Registry>> = OnceLock::new();

fn registry() -> &'static RwLock<Registry> {
    REGISTRY.get_or_init(|| RwLock::new(Registry::default()))
}

/// Builds and frees `KRAnyData` records (`KRAnyDataFromJson` /
/// `KRAnyDataDestroy`); installed once by `kuikly_rust`.
pub trait AnyDataBridge: Send + Sync {
    /// `KRAnyDataFromJson`: a record holding `json` (INVALID -> empty).
    fn json_to_any_data(&self, json: u64) -> KRAnyData;
    /// `KRAnyDataDestroy`.
    fn drop_any_data(&self, data: KRAnyData);
}

static ANY_DATA: OnceLock<RwLock<Option<Arc<dyn AnyDataBridge>>>> = OnceLock::new();

/// Installs the `KRAnyData` bridge (idempotent; the last one wins).
pub fn set_any_data_bridge(bridge: Arc<dyn AnyDataBridge>) {
    *ANY_DATA
        .get_or_init(|| RwLock::new(None))
        .write()
        .unwrap_or_else(|p| p.into_inner()) = Some(bridge);
}

fn any_data() -> Option<Arc<dyn AnyDataBridge>> {
    ANY_DATA
        .get_or_init(|| RwLock::new(None))
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// `KRRenderViewSetExternalPropHandler`: registers the V1 handlers and
/// clears the V2 pair.
pub fn set_handlers(set: Option<OnSetProp>, reset: Option<OnResetProp>) {
    registry().write().unwrap_or_else(|p| p.into_inner()).v1 =
        Some(Handlers { set, reset });
    registry().write().unwrap_or_else(|p| p.into_inner()).v2 = None;
}

/// `KRRenderViewSetExternalPropHandlerV2`: registers the V2 handlers and
/// clears the V1 pair.
pub fn set_handlers_v2(set: Option<OnSetPropV2>, reset: Option<OnResetPropV2>) {
    let mut reg = registry().write().unwrap_or_else(|p| p.into_inner());
    reg.v2 = Some(HandlersV2 { set, reset });
    reg.v1 = None;
}

/// For tests: drops every registration.
#[cfg(test)]
pub(crate) fn clear() {
    *registry().write().unwrap_or_else(|p| p.into_inner()) = Registry::default();
}

/// `IKRRenderViewExport::ToSetProp` fallback: the prop `view` did not
/// handle goes to the registered handler (V2 first). No-op without one.
/// `value` is borrowed for the call.
pub fn set_prop(instance_id: u64, node: usize, key: &str, value: Arg<'_>) {
    let (v2, v1) = {
        let reg = registry().read().unwrap_or_else(|p| p.into_inner());
        (reg.v2, reg.v1)
    };
    let Some(bridge) = any_data() else {
        return;
    };
    let key = CString::new(key).unwrap_or_default();
    if let Some(v2) = v2 {
        if let Some(set) = v2.set {
            let data = bridge.json_to_any_data(value.map_or(kr_ffi::json::KRJSON_INVALID, JsonRef::raw));
            // SAFETY: the handler is the business-side function pointer; the
            // record lives for the call.
            unsafe { set(instance_id, node as *mut c_void, key.as_ptr(), data) };
            bridge.drop_any_data(data);
        }
    } else if let Some(v1) = v1 {
        if let Some(set) = v1.set {
            let data = bridge.json_to_any_data(value.map_or(kr_ffi::json::KRJSON_INVALID, JsonRef::raw));
            // SAFETY: as above.
            unsafe { set(node as *mut c_void, key.as_ptr(), data) };
            bridge.drop_any_data(data);
        }
    }
}

/// `IKRRenderViewExport::ResetProp`: the registered handler decides.
pub fn reset_prop(instance_id: u64, node: usize, key: &str) -> bool {
    let (v2, v1) = {
        let reg = registry().read().unwrap_or_else(|p| p.into_inner());
        (reg.v2, reg.v1)
    };
    let key = CString::new(key).unwrap_or_default();
    if let Some(v2) = v2 {
        // SAFETY: the handler is the business-side function pointer.
        let node = node as *mut c_void;
        return v2.reset.is_some_and(|reset| unsafe { reset(instance_id, node, key.as_ptr()) });
    }
    // SAFETY: as above.
    let node = node as *mut c_void;
    v1.and_then(|h| h.reset)
        .is_some_and(|reset| unsafe { reset(node, key.as_ptr()) })
}

/// `InstanceIdToUInt64`: a non-numeric or empty id becomes 0.
pub fn instance_id_to_u64(instance_id: &str) -> u64 {
    if instance_id.is_empty() || !instance_id.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    instance_id.parse().unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;

    /// Records the calls of a fake `KRAnyData` bridge: the record is the
    /// raw word itself.
    pub struct FakeAnyData;

    impl AnyDataBridge for FakeAnyData {
        fn json_to_any_data(&self, json: u64) -> KRAnyData {
            json as KRAnyData
        }
        fn drop_any_data(&self, _: KRAnyData) {}
    }

    pub static SET_CALLS: Mutex<Vec<(u64, usize, String, u64)>> = Mutex::new(Vec::new());
    pub static RESET_CALLS: Mutex<Vec<(u64, usize, String)>> = Mutex::new(Vec::new());

    pub unsafe extern "C-unwind" fn v1_set(
        node: *mut c_void,
        key: *const c_char,
        value: KRAnyData,
    ) -> bool {
        record(0, node, key, value as u64);
        true
    }

    pub unsafe extern "C-unwind" fn v2_set(
        instance_id: u64,
        node: *mut c_void,
        key: *const c_char,
        value: KRAnyData,
    ) -> bool {
        record(instance_id, node, key, value as u64);
        true
    }

    fn record(instance_id: u64, node: *mut c_void, key: *const c_char, value: u64) {
        // SAFETY: the key is a live C string for the call.
        let key = unsafe { std::ffi::CStr::from_ptr(key) }.to_string_lossy().into_owned();
        SET_CALLS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((instance_id, node as usize, key, value));
    }

    pub unsafe extern "C-unwind" fn v1_reset(node: *mut c_void, key: *const c_char) -> bool {
        record_reset(0, node, key);
        true
    }

    pub unsafe extern "C-unwind" fn v2_reset(
        instance_id: u64,
        node: *mut c_void,
        key: *const c_char,
    ) -> bool {
        record_reset(instance_id, node, key);
        true
    }

    fn record_reset(instance_id: u64, node: *mut c_void, key: *const c_char) {
        // SAFETY: the key is a live C string for the call.
        let key = unsafe { std::ffi::CStr::from_ptr(key) }.to_string_lossy().into_owned();
        RESET_CALLS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((instance_id, node as usize, key));
    }

}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use kr_json::Json;

    /// The registry is process wide: one test at a time.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn setup() -> std::sync::MutexGuard<'static, ()> {
        let guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        clear();
        set_any_data_bridge(Arc::new(FakeAnyData));
        SET_CALLS.lock().unwrap().clear();
        RESET_CALLS.lock().unwrap().clear();
        guard
    }

    #[test]
    fn unhandled_props_go_to_the_v1_handler() {
        let _guard = setup();
        set_handlers(Some(v1_set), Some(v1_reset));
        let value = Json::int(42);
        set_prop(7, 0x10, "alpha", Some(value.as_ref()));
        let calls = SET_CALLS.lock().unwrap().clone();
        assert_eq!(calls, vec![(0, 0x10, "alpha".to_owned(), value.raw())]);
        assert!(reset_prop(7, 0x10, "alpha"));
        assert_eq!(
            RESET_CALLS.lock().unwrap().as_slice(),
            &[(0, 0x10, "alpha".to_owned())]
        );
    }

    #[test]
    fn v2_registration_wins_and_receives_the_instance_id() {
        let _guard = setup();
        set_handlers(Some(v1_set), Some(v1_reset));
        set_handlers_v2(Some(v2_set), Some(v2_reset));
        set_prop(9, 0x20, "beta", None);
        assert_eq!(
            SET_CALLS.lock().unwrap().as_slice(),
            &[(9, 0x20, "beta".to_owned(), kr_ffi::json::KRJSON_INVALID)]
        );
        assert!(reset_prop(9, 0x20, "beta"));
        assert_eq!(RESET_CALLS.lock().unwrap().as_slice(), &[(9, 0x20, "beta".to_owned())]);
        // A later V1 registration clears V2 again (C++ setter semantics).
        set_handlers(Some(v1_set), Some(v1_reset));
        SET_CALLS.lock().unwrap().clear();
        set_prop(9, 0x20, "beta", None);
        assert_eq!(SET_CALLS.lock().unwrap()[0].0, 0);
    }

    #[test]
    fn without_handlers_or_bridge_nothing_happens() {
        let _guard = setup();
        set_prop(1, 0, "k", None);
        assert!(!reset_prop(1, 0, "k"));
        assert!(SET_CALLS.lock().unwrap().is_empty());
        set_handlers(Some(v1_set), None);
        assert!(!reset_prop(1, 0, "k"), "no reset handler");
    }

    #[test]
    fn instance_ids_follow_the_cpp_conversion() {
        assert_eq!(instance_id_to_u64("123"), 123);
        assert_eq!(instance_id_to_u64(""), 0);
        assert_eq!(instance_id_to_u64("12a"), 0);
        assert_eq!(instance_id_to_u64("-1"), 0);
    }
}
