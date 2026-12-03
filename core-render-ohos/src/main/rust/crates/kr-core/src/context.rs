//! Port of `context/*`: the K/N method enums, `KRRenderContextParams`,
//! `KRRenderExecuteMode` and the `CallKotlin` plumbing that
//! `DefaultRenderNativeContextHandler` owned.

use std::os::raw::c_int;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, RwLock};

use kr_json::{Json, JsonRef};

use crate::core::RenderCore;
use crate::value::{self, Arg};

/// `KuiklyRenderContextMethod`: render -> Kotlin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ContextMethod {
    Unknown = 0,
    CreateInstance = 1,
    UpdateInstance = 2,
    DestroyInstance = 3,
    FireCallback = 4,
    FireViewEvent = 5,
    LayoutView = 6,
}

impl ContextMethod {
    pub fn from_i32(v: i32) -> Option<ContextMethod> {
        Some(match v {
            0 => ContextMethod::Unknown,
            1 => ContextMethod::CreateInstance,
            2 => ContextMethod::UpdateInstance,
            3 => ContextMethod::DestroyInstance,
            4 => ContextMethod::FireCallback,
            5 => ContextMethod::FireViewEvent,
            6 => ContextMethod::LayoutView,
            _ => return None,
        })
    }
}

/// `KuiklyRenderNativeMethod`: Kotlin -> render (17 methods).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum NativeMethod {
    Unknown = 0,
    CreateRenderView = 1,
    RemoveRenderView = 2,
    InsertSubRenderView = 3,
    SetViewProp = 4,
    SetRenderViewFrame = 5,
    CalculateRenderViewSize = 6,
    CallViewMethod = 7,
    CallModuleMethod = 8,
    CreateShadow = 9,
    RemoveShadow = 10,
    SetShadowProp = 11,
    SetShadowForView = 12,
    SetTimeout = 13,
    CallShadowMethod = 14,
    FireFatalException = 15,
    SyncFlushUI = 16,
    CallTDFNativeMethod = 17,
}

impl NativeMethod {
    pub fn from_i32(v: i32) -> Option<NativeMethod> {
        Some(match v {
            0 => NativeMethod::Unknown,
            1 => NativeMethod::CreateRenderView,
            2 => NativeMethod::RemoveRenderView,
            3 => NativeMethod::InsertSubRenderView,
            4 => NativeMethod::SetViewProp,
            5 => NativeMethod::SetRenderViewFrame,
            6 => NativeMethod::CalculateRenderViewSize,
            7 => NativeMethod::CallViewMethod,
            8 => NativeMethod::CallModuleMethod,
            9 => NativeMethod::CreateShadow,
            10 => NativeMethod::RemoveShadow,
            11 => NativeMethod::SetShadowProp,
            12 => NativeMethod::SetShadowForView,
            13 => NativeMethod::SetTimeout,
            14 => NativeMethod::CallShadowMethod,
            15 => NativeMethod::FireFatalException,
            16 => NativeMethod::SyncFlushUI,
            17 => NativeMethod::CallTDFNativeMethod,
            _ => return None,
        })
    }
}

/// `KRRenderExecuteMode` + `KRRenderNativeMode` (mode 0): Kotlin initialises
/// the context synchronously; core value 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecuteMode {
    pub mode: i32,
    pub is_context_sync_init: bool,
    pub mode_to_core_value: i32,
}

impl ExecuteMode {
    /// `ExecuteModeFactory::Create`: the registered feature for `mode`, else
    /// the native mode.
    pub fn create(mode: i32) -> ExecuteMode {
        crate::features::create_execute_mode(&crate::features::registry(), mode).unwrap_or(
            ExecuteMode {
                mode,
                is_context_sync_init: true,
                mode_to_core_value: 4,
            },
        )
    }
}

/// `KRConfig`: the page config ArkTS hands over with `onInitRenderView`
/// (`KRRenderContextParams::Config()`), re-read through `updateConfig`.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// vp -> px scale; 0 until the first config carrying `vp2px`.
    pub vp2px: f64,
    pub font_weight_scale: f32,
    pub font_size_scale: f32,
    pub screen_density: f32,
    /// vp units.
    pub screen_width: f32,
    pub screen_height: f32,
    pub resfile_dir: String,
    pub files_dir: String,
    pub assets_dir: String,
    pub window_id: String,
    pub ime_mode: bool,
    pub font_size_scale_follow_system: bool,
    pub performance_monitor_types_mask: i32,
    pub use_oh_shared_preferences: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            vp2px: 0.0,
            font_weight_scale: 1.0,
            font_size_scale: 1.0,
            screen_density: 1.0,
            screen_width: 0.0,
            screen_height: 0.0,
            resfile_dir: String::new(),
            files_dir: String::new(),
            assets_dir: String::new(),
            window_id: String::new(),
            ime_mode: false,
            font_size_scale_follow_system: true,
            performance_monitor_types_mask: 0,
            use_oh_shared_preferences: true,
        }
    }
}

impl Config {
    /// `KRConfig::Update`: reads the keys that are present, keeps the rest.
    /// The ArkTS `JSON.stringify` text is parsed here so the leaf encoding
    /// matches the source.
    pub fn update(&mut self, config: Arg<'_>) {
        let Some(cfg) = value::parsed(config) else {
            return;
        };
        let cfg = cfg.as_ref();
        if let Some(v) = cfg.get("vp2px") {
            self.vp2px = v.to_double(0.0);
        }
        if let Some(v) = cfg.get("screen_width") {
            self.screen_width = v.to_double(0.0) as f32;
        }
        if let Some(v) = cfg.get("screen_height") {
            self.screen_height = v.to_double(0.0) as f32;
        }
        if let Some(v) = cfg.get("resfile_dir") {
            self.resfile_dir = v.to_string_lossy();
        }
        if let Some(v) = cfg.get("files_dir") {
            self.files_dir = v.to_string_lossy();
        }
        if let Some(v) = cfg.get("assets_dir") {
            self.assets_dir = v.to_string_lossy();
        }
        if let Some(v) = cfg.get("useOhSharedPreferences") {
            self.use_oh_shared_preferences = value::to_string(Some(v)) == "1";
        }
        if let Some(v) = cfg.get("screenDensity") {
            self.screen_density = v.to_double(1.0) as f32;
        }
        if let Some(v) = cfg.get("fontWeightScale") {
            self.font_weight_scale = v.to_double(1.0) as f32;
        }
        if let Some(v) = cfg.get("fontSizeScale") {
            self.font_size_scale = v.to_double(1.0) as f32;
        }
        if let Some(v) = cfg.get("imeMode") {
            self.ime_mode = v.to_bool(false);
        }
        if let Some(v) = cfg.get("windowId") {
            self.window_id = v.to_string_lossy();
        }
        if let Some(v) = cfg.get("fontSizeScaleFollowSystem") {
            self.font_size_scale_follow_system = v.to_bool(true);
        }
        if let Some(v) = cfg.get("performanceMonitorTypesMask") {
            self.performance_monitor_types_mask = v.to_int(0) as i32;
        }
    }

    pub fn vp2px(&self, vp: f64) -> f64 {
        vp * self.vp2px
    }

    pub fn px2vp(&self, px: f64) -> f64 {
        px / self.vp2px
    }

    /// `fp2px`: font units follow the font size scale.
    pub fn fp2px(&self, fp: f64) -> f64 {
        fp * self.font_size_scale as f64 * self.vp2px
    }

    /// `GetAssetsDir`: the assets dir, else the resfile dir.
    pub fn assets_dir(&self) -> &str {
        if !self.assets_dir.is_empty() {
            &self.assets_dir
        } else {
            &self.resfile_dir
        }
    }
}

/// `KRRenderContextParams` for the core: the NAPI UTF-16 boxes are kept for
/// `CallKotlin`; the UTF-8 copies serve lookup / logs.
pub struct ContextParams {
    pub instance_id: String,
    instance_id_cstr: std::ffi::CString,
    page_name: String,
    page_name_value: Json,
    instance_id_value: Json,
    execute_mode: ExecuteMode,
    context_code: String,
    config: RwLock<Config>,
    /// `pageData` handed over by `DidInit` (`RemovePageData`).
    page_data: Mutex<Option<Json>>,
    parsed_page_data: Mutex<Option<Json>>,
}

impl ContextParams {
    /// `KRRenderContextParams(pageName, pageData, instanceId, config,
    /// contextCode, executeMode)`. The words are the NAPI UTF-16 boxes
    /// (retained); the parsed page data is computed once like the C++ did.
    pub fn new(
        page_name: Arg<'_>,
        page_data: Arg<'_>,
        instance_id: Arg<'_>,
        config: Arg<'_>,
        context_code: &str,
        execute_mode: i32,
    ) -> ContextParams {
        let page_data = page_data.map(JsonRef::retain);
        let parsed_page_data = page_data.as_ref().and_then(|d| d.as_ref().parsed());
        let mut cfg = Config::default();
        cfg.update(config);
        let instance_id_utf8 = value::to_ascii_string(instance_id);
        ContextParams {
            instance_id_cstr: std::ffi::CString::new(instance_id_utf8.as_str()).unwrap_or_default(),
            instance_id: instance_id_utf8,
            page_name: value::to_string(page_name),
            page_name_value: page_name.map(JsonRef::retain).unwrap_or_else(Json::null),
            instance_id_value: instance_id.map(JsonRef::retain).unwrap_or_else(Json::null),
            execute_mode: ExecuteMode::create(execute_mode),
            context_code: context_code.to_owned(),
            config: RwLock::new(cfg),
            page_data: Mutex::new(page_data),
            parsed_page_data: Mutex::new(parsed_page_data),
        }
    }

    pub fn from_root(root: &dyn crate::host::Root) -> ContextParams {
        ContextParams::new(
            Some(root.page_name_value().as_ref()),
            root.take_page_data().as_ref().map(Json::as_ref),
            Some(root.instance_id_value().as_ref()),
            Some(root.config_value().as_ref()),
            "",
            root.execute_mode(),
        )
    }

    /// `PageName()` (UTF-8 copy).
    pub fn page_name(&self) -> String {
        self.page_name.clone()
    }

    pub fn page_name_value(&self) -> Json {
        self.page_name_value.clone()
    }

    /// `InstanceId()` as a C string that lives with the context.
    pub fn instance_id_cstr(&self) -> &std::ffi::CString {
        &self.instance_id_cstr
    }

    pub fn instance_id_value(&self) -> Json {
        self.instance_id_value.clone()
    }

    pub fn execute_mode(&self) -> ExecuteMode {
        self.execute_mode
    }

    /// `ContextCode()`.
    pub fn context_code(&self) -> &str {
        &self.context_code
    }

    /// `Config()` snapshot.
    pub fn config(&self) -> Config {
        self.config.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// `updateConfig`: `Config()->Update(json)`.
    pub fn update_config(&self, config: Arg<'_>) {
        self.config.write().unwrap_or_else(|p| p.into_inner()).update(config);
    }

    /// `RemovePageData`: takes the original pageData (usually a JSON string).
    pub fn remove_page_data(&self) -> Option<Json> {
        self.page_data
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// `RemoveParsedPageData`: takes the parsed JSON object.
    pub fn remove_parsed_page_data(&self) -> Option<Json> {
        self.parsed_page_data
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// `PageData` (read-only peek).
    pub fn page_data(&self) -> Option<Json> {
        self.page_data
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// `CallKotlin` from `foundation/type/KRRenderCValue.h`; Kotlin exceptions
/// unwind through the Rust frames (`C-unwind`, never caught).
pub type CallKotlin = unsafe extern "C-unwind" fn(
    method_id: c_int,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
);

static CALL_KOTLIN: RwLock<Option<CallKotlin>> = RwLock::new(None);

/// `com_tencent_kuikly_SetCallKotlin` stores the entry here.
pub fn set_call_kotlin(entry: Option<CallKotlin>) {
    *CALL_KOTLIN.write().unwrap_or_else(|p| p.into_inner()) = entry;
}

/// `CallKotlinEntry()`.
pub fn call_kotlin() -> Option<CallKotlin> {
    *CALL_KOTLIN.read().unwrap_or_else(|p| p.into_inner())
}

/// `DefaultRenderNativeContextHandler::CallKotlinMethod`.
///
/// No `catch_unwind` anywhere on this path: the K/N runtime only fires its
/// unhandled-exception hook when it observes that no frame caught the
/// exception, so the Kotlin stack is preserved (a previous C++ catch + log
/// + rethrow silently disabled the hook).
///
/// CREATE_INSTANCE: `DidInit` passes the original pageData in `arg2` and the
/// parsed object in `arg3`. Native Kotlin prefers the object (no string
/// copy / `JSONObject(str)`); other methods carry business payloads in
/// `arg3` and must not use this substitution.
///
/// # Safety
/// `call_kotlin` must be a live K/N entry point.
pub unsafe fn call_kotlin_method(method: ContextMethod, args: &[Option<Json>; 6]) {
    let Some(call_kotlin) = call_kotlin() else {
        // Same contract as the C++ __assert_fail: initKuikly() must have run.
        kr_ffi::hilog::error("Tips: make sure initKuikly() has been called!");
        std::process::abort();
    };
    let word = |i: usize| {
        args[i]
            .as_ref()
            .map_or_else(|| Json::null().into_raw(), Json::raw)
    };
    let kotlin_arg2 = if method == ContextMethod::CreateInstance
        && args[3].is_some()
        && !value::is_null(args[3].as_ref().map(|j| j.as_ref()))
        && value::is_map(args[3].as_ref().map(|j| j.as_ref()))
    {
        word(3)
    } else {
        word(2)
    };
    // SAFETY: arguments are live words; the callee retains what it keeps.
    unsafe {
        call_kotlin(
            method as c_int,
            word(0),
            word(1),
            kotlin_arg2,
            word(3),
            word(4),
            word(5),
        );
    }
}

/// Per-instance cores behind `com_tencent_kuikly_CallNative`, registered
/// by `RenderCore::create` and removed by `WillDealloc` / `OnDestroy`.
static CALLBACKS: Mutex<Vec<(String, std::sync::Weak<RenderCore>)>> = Mutex::new(Vec::new());

fn callbacks() -> std::sync::MutexGuard<'static, Vec<(String, std::sync::Weak<RenderCore>)>> {
    CALLBACKS.lock().unwrap_or_else(|p| p.into_inner())
}

/// `KRRenderManager::GetInstance().GetRenderView(instance_id)` for Rust
/// callers: the live core of a page (main thread), `None` once it is gone.
pub fn core_for(instance_id: &str) -> Option<std::sync::Arc<RenderCore>> {
    let weak = {
        let list = callbacks();
        list.iter()
            .find(|(id, _)| id == instance_id)
            .map(|(_, core)| core.clone())
    };
    weak.and_then(|weak| weak.upgrade())
}

/// Registers the core for its instance id (replaces any earlier entry).
pub fn register_core(instance_id: &str, core: std::sync::Weak<RenderCore>) {
    let mut list = callbacks();
    list.retain(|(id, _)| id != instance_id);
    list.push((instance_id.to_owned(), core));
}

/// `IKRRenderNativeContextHandler::OnDestroy`: removes the entry at once so
/// a queued `CallNative` cannot reach a destroyed core.
pub fn unregister_core(instance_id: &str) {
    callbacks().retain(|(id, _)| id != instance_id);
}

/// `IKRRenderNativeContextHandler::instance_id_` lookup for tests.
pub fn is_registered(instance_id: &str) -> bool {
    callbacks().iter().any(|(id, _)| id == instance_id)
}

/// `IKRRenderNativeContextHandler::OnCallNative` trampoline: routes on the
/// instance id word (`a0`) and returns an OWNED word, or INVALID when the
/// core produced no result (Kotlin then receives JSON null).
///
/// # Safety
/// Arguments must be live words for the duration of the call.
pub unsafe fn dispatch_call_native(
    method_id: c_int,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
) -> u64 {
    let instance_id = instance_id_word(a0);
    // The lock is released before the handler runs: handlers re-enter
    // CallNative through CallKotlin.
    let core = callbacks()
        .iter()
        .find(|(id, _)| *id == instance_id)
        .map(|(_, core)| core.clone());
    let Some(core) = core else {
        return kr_ffi::json::KRJSON_INVALID;
    };
    let Some(core) = core.upgrade() else {
        return kr_ffi::json::KRJSON_INVALID;
    };
    // SAFETY: borrowed for the call.
    let words = unsafe { [a1, a2, a3, a4, a5].map(|w| JsonRef::from_borrowed(w)) };
    let Some(method) = NativeMethod::from_i32(method_id) else {
        return kr_ffi::json::KRJSON_INVALID;
    };
    let result = core.on_call_native(method, &words);
    match result {
        Some(json) => json.into_raw(),
        None => kr_ffi::json::KRJSON_INVALID,
    }
}

/// `KRRenderValue::toAsciiString` of the instance id argument.
///
/// # Safety
/// `a0` must be a live word (or INVALID).
pub unsafe fn instance_id_word(a0: u64) -> String {
    // SAFETY: borrowed for the call.
    let arg: Arg<'_> = unsafe { JsonRef::from_borrowed(a0) };
    value::to_ascii_string(arg)
}

static SYNC_MAIN_TASK_WARN_TIMEOUT_MS: AtomicI64 = AtomicI64::new(10_000);

/// `KRSetSyncMainTaskWarnTimeout`.
pub fn set_sync_main_task_warn_timeout(ms: i64) {
    if ms > 0 {
        SYNC_MAIN_TASK_WARN_TIMEOUT_MS.store(ms, Ordering::Relaxed);
    }
}

/// Warn timeout for a synchronous main-thread task requested from the
/// context worker; default 10 s.
pub fn sync_main_task_warn_timeout_ms() -> i64 {
    SYNC_MAIN_TASK_WARN_TIMEOUT_MS.load(Ordering::Relaxed)
}

/// Owner of the main thread while it runs a context task (see
/// `context_scheduler::MainThreadContextGuard`).
pub static MAIN_THREAD_CONTEXT_GUARD: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
