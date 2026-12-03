//! S1: the Kotlin/Native bridge entry points declared in
//! `foundation/type/KRRenderCValue.h`, plus the C-API data symbols and flags
//! that used to live in `api/src/Kuikly.cpp`.
//!
//! Since 3B the render -> Kotlin path (`CallKotlin` storage, instance
//! routing of `CallNative`, the context scheduler) lives in `kr-core`; this
//! module only exposes the C symbols.
//!
//! Exception policy: every export here is `extern "C-unwind"` and none of them
//! uses `catch_unwind`. A Kotlin exception raised inside `CallKotlin` must
//! unwind through the Rust `CallNative` frame untouched so the K/N
//! unhandled-exception hook still fires (design doc section 2.3).

use std::ffi::CString;
use std::os::raw::{c_char, c_int};
use std::sync::atomic::{AtomicI32, Ordering};

use kr_core::context::{self, CallKotlin};
use kr_core::scheduler::context_scheduler;
use kr_ffi::hilog;
use kr_json::{Json, JsonRef};

/// `KRSetThreadingMode` (KUIKLY_EXPORT; before the first scheduler use).
#[no_mangle]
pub extern "C-unwind" fn KRSetThreadingMode(mode: c_int) {
    context_scheduler::set_threading_mode(if mode != 0 { 1 } else { 0 });
}

/// `KRCppContextTask` callback type (`com_tencent_kuikly_ScheduleContextTask`).
pub type KRCppContextTask = unsafe extern "C-unwind" fn(pager_id: *const c_char);

/// `com_tencent_kuikly_SetCallKotlin` (K/N, once at init; `Any` thread).
///
/// # Safety
/// `call_kotlin` must be null or a valid K/N function pointer.
#[no_mangle]
pub unsafe extern "C-unwind" fn com_tencent_kuikly_SetCallKotlin(
    call_kotlin: Option<CallKotlin>,
) -> c_int {
    context::set_call_kotlin(call_kotlin);
    0
}

/// `com_tencent_kuikly_CallNative` (K/N -> render; `ContextThread`).
///
/// Rust routes on the instance id word and owns the returned word; an
/// invalid word (no result) becomes an owned JSON null.
///
/// # Safety
/// Arguments must be live words borrowed for the duration of the call.
#[no_mangle]
pub unsafe extern "C-unwind" fn com_tencent_kuikly_CallNative(
    method_id: c_int,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> u64 {
    // SAFETY: arguments come straight from the K/N caller.
    let raw = unsafe { context::dispatch_call_native(method_id, a0, a1, a2, a3, a4, a5) };
    match unsafe { JsonRef::from_borrowed(raw) } {
        Some(r) if !r.is_null() => raw,
        _ => Json::null().into_raw(),
    }
}

/// `com_tencent_kuikly_ScheduleContextTask` (`Any` thread). The `pagerId`
/// is copied before the task is queued.
///
/// # Safety
/// `pager_id` must be a valid UTF-8 C string; `on_schedule` a valid callback.
#[no_mangle]
pub unsafe extern "C-unwind" fn com_tencent_kuikly_ScheduleContextTask(
    pager_id: *const c_char,
    on_schedule: KRCppContextTask,
) {
    let pager_id = if pager_id.is_null() {
        CString::default()
    } else {
        // SAFETY: valid for the call.
        unsafe { std::ffi::CStr::from_ptr(pager_id) }.to_owned()
    };
    context_scheduler::schedule_task(
        0,
        Some(Box::new(move || {
            // SAFETY: the callee only reads the string during the call.
            unsafe { on_schedule(pager_id.as_ptr()) };
        })),
    );
}

/// `com_tencent_kuikly_IsCurrentOnContextThread` (`Any` thread).
///
/// # Safety
/// `pager_id` must be a valid UTF-8 C string.
#[no_mangle]
pub unsafe extern "C-unwind" fn com_tencent_kuikly_IsCurrentOnContextThread(
    _pager_id: *const c_char,
) -> bool {
    context_scheduler::is_current_on_context_thread()
}

// ---- bridge surface for the C++ renderer (kr_bridge.h) ----

/// `IKRRenderViewExport::CanReuse` reads the flag here.
#[no_mangle]
pub extern "C-unwind" fn KRBridge_IsViewReuseDisabled() -> bool {
    VIEW_REUSE_DISABLED.load(Ordering::Relaxed) != 0
}

static VIEW_REUSE_DISABLED: AtomicI32 = AtomicI32::new(0);

// ---- C-API data symbols and flags (api/include/Kuikly/Kuikly.h) ----

/// `LogLevel::LOG_INFO` (read-only data symbol).
#[no_mangle]
pub static KRLogLevelInfo: c_int = hilog::LOG_INFO;
/// `LogLevel::LOG_DEBUG` (read-only data symbol).
#[no_mangle]
pub static KRLogLevelDebug: c_int = hilog::LOG_DEBUG;
/// `LogLevel::LOG_ERROR` (read-only data symbol).
#[no_mangle]
pub static KRLogLevelError: c_int = hilog::LOG_ERROR;

/// `KRDisableViewReuse` (`Any` thread).
#[no_mangle]
pub extern "C-unwind" fn KRDisableViewReuse() {
    VIEW_REUSE_DISABLED.store(1, Ordering::Relaxed);
}

/// `KRSetSyncMainTaskWarnTimeout`; `<= 0` keeps the default (10 s).
#[no_mangle]
pub extern "C-unwind" fn KRSetSyncMainTaskWarnTimeout(ms: c_int) {
    context::set_sync_main_task_warn_timeout(ms as i64);
}

/// `KRSetUseNewTextInputComponent`: selects the `ARKUI_NODE_TEXT_EDITOR`
/// text area (API 24) for `KRTextAreaView` (default 0: the legacy view).
/// The state lives in `kr_views::input::text_editor_switch` next to the
/// runtime probe, so the registry closure reads the same word.
#[no_mangle]
pub extern "C-unwind" fn KRSetUseNewTextInputComponent(value: c_int) {
    kr_views::input::text_editor_switch::set_use_new_text_input_component(value);
}

/// `KRGetUseNewTextInputComponent`.
#[no_mangle]
pub extern "C-unwind" fn KRGetUseNewTextInputComponent() -> c_int {
    kr_views::input::text_editor_switch::get_use_new_text_input_component()
}

/// `KRIsTextEditorRuntimeAvailable`: whether the API 24 text editor entry
/// points resolved on this device (address probe, nothing is called).
#[no_mangle]
pub extern "C-unwind" fn KRIsTextEditorRuntimeAvailable() -> c_int {
    kr_views::input::text_editor_switch::is_text_editor_runtime_available() as c_int
}

#[cfg(test)]
mod tests {
    use super::*;
    use kr_ffi::json::KRJSON_INVALID;
    use kr_json::JsonType;

    unsafe extern "C-unwind" fn kotlin_entry(
        _method_id: c_int,
        _a0: u64,
        _a1: u64,
        _a2: u64,
        _a3: u64,
        _a4: u64,
        _a5: u64,
    ) {
    }

    fn dispatch(id: &str) -> u64 {
        let id = Json::string_utf16(&id.encode_utf16().collect::<Vec<u16>>());
        unsafe {
            com_tencent_kuikly_CallNative(
                7,
                id.raw(),
                id.raw(),
                id.raw(),
                id.raw(),
                id.raw(),
                id.raw(),
            )
        }
    }

    #[test]
    fn call_native_normalizes_results_and_routes_by_instance() {
        unsafe {
            assert_eq!(
                JsonRef::from_borrowed(dispatch("kn-test-page"))
                    .unwrap()
                    .ty(),
                JsonType::Null,
                "no core for the instance -> owned null"
            );
            let root: std::sync::Arc<dyn kr_core::host::Root> =
                crate::root::RootView::create(std::ptr::null_mut(), "kn-test-page");
            let core = kr_core::core::RenderCore::create(root);
            // A root without `Init` carries an empty instance id word
            // (`ContextParams::from_root`), so register the core under the
            // id this test dispatches to, as `RenderCore::create` does for
            // an initialised page.
            context::register_core("kn-test-page", std::sync::Arc::downgrade(&core));
            assert!(context::is_registered("kn-test-page"));
            assert!(
                Json::from_owned(dispatch("kn-test-page"))
                    .as_ref()
                    .is_null(),
                "core without view 1 -> queued, owned null"
            );
            let id = Json::string("kn-test-page");
            assert!(
                JsonRef::from_borrowed(context::dispatch_call_native(
                    99,
                    id.raw(),
                    KRJSON_INVALID,
                    KRJSON_INVALID,
                    KRJSON_INVALID,
                    KRJSON_INVALID,
                    KRJSON_INVALID,
                ))
                .is_none(),
                "unknown method -> INVALID"
            );
        }
    }

    #[test]
    fn instance_id_accepts_utf8_and_utf16_words() {
        let utf8 = Json::string("p/8");
        let utf16 = Json::string_utf16(&"p/\u{4e2d}".encode_utf16().collect::<Vec<u16>>());
        unsafe {
            assert_eq!(context::instance_id_word(utf8.raw()), "p/8");
            assert_eq!(context::instance_id_word(utf16.raw()), "p/\u{4e2d}");
            assert_eq!(context::instance_id_word(KRJSON_INVALID), "");
        }
    }

    #[test]
    fn call_kotlin_pointer_round_trips() {
        assert!(context::call_kotlin().is_none());
        unsafe {
            assert_eq!(com_tencent_kuikly_SetCallKotlin(Some(kotlin_entry)), 0);
        }
        assert!(context::call_kotlin().is_some());
        unsafe {
            com_tencent_kuikly_SetCallKotlin(None);
        }
        assert!(context::call_kotlin().is_none());
    }

    #[test]
    fn flags_keep_their_defaults_and_validation() {
        assert_eq!(hilog::LOG_INFO, 4);
        assert_eq!(hilog::LOG_DEBUG, 3);
        assert_eq!(hilog::LOG_ERROR, 6);
        assert_eq!(context::sync_main_task_warn_timeout_ms(), 10_000);
        KRSetSyncMainTaskWarnTimeout(0);
        KRSetSyncMainTaskWarnTimeout(-5);
        assert_eq!(context::sync_main_task_warn_timeout_ms(), 10_000);
        KRSetSyncMainTaskWarnTimeout(2500);
        assert_eq!(context::sync_main_task_warn_timeout_ms(), 2500);
        assert!(!KRBridge_IsViewReuseDisabled());
        KRDisableViewReuse();
        assert!(KRBridge_IsViewReuseDisabled());
    }
}
