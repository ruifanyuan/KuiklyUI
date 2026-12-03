//! Page-level performance monitoring: the C++ `performance/**` island
//! (`KRPerformanceManager`, `KRMonitor`, `KRPerformanceData`,
//! `frame/*`, `launch/*`, `memory/*`) plus `KRPageCreateTrace.h`.
//!
//! One [`PerformanceManager`] per render view. The owner (the Rust
//! `RootView`, `kuikly_rust/src/root.rs`) holds
//! an `Arc` handle; Kotlin's `KRPerformanceModule` reaches the same manager
//! by instance id through [`lookup`]. Platform services (logging and the
//! ArkTS callback) are injected once by the glue crate through
//! [`set_platform`], so this crate only depends on `kr-ffi` / `kr-json`.
//!
//! NDK usage: `OH_NativeVSync_*` (frame monitor) and
//! `OH_HiDebug_GetAppNativeMemInfo` (memory monitor). Delayed memory
//! sampling runs on a short-lived `std::thread` instead of an ffrt task.

pub mod data;
pub mod frame;
pub mod launch;
pub mod memory;

mod ffi;
mod platform;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::frame::FrameMonitor;
use crate::launch::LaunchMonitor;
use crate::memory::MemoryMonitor;

pub use platform::{Platform, LOG_DEBUG, LOG_ERROR, LOG_INFO};

/// ArkTS module the data is reported to (`KRPerformanceModuleArkTS.ets`).
pub const ARKTS_MODULE_NAME: &str = "KRPerformanceModule";
const METHOD_ON_GET_LAUNCH_DATA: &str = "onGetLaunchData";
const METHOD_ON_GET_PERFORMANCE_DATA: &str = "onGetPerformanceData";

/// `MonitorTypeMask`.
pub const MONITOR_TYPE_LAUNCH: i32 = 1 << 0;
pub const MONITOR_TYPE_FRAME: i32 = 1 << 1;
pub const MONITOR_TYPE_MEMORY: i32 = 1 << 2;

/// Page initialisation states (`KRInitState`, same numbering as
/// `kr_core::InitState` and the ArkTS `notifyInitState` payload).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitState {
    RenderViewInit = 1,
    InitCoreStart = 2,
    InitCoreFinish = 3,
    InitContextStart = 4,
    InitContextFinish = 5,
    CreateInstanceStart = 6,
    CreateInstanceFinish = 7,
    FirstFramePaint = 8,
    Resume = 9,
    Pause = 10,
    Destroy = 11,
}

impl InitState {
    pub fn from_i32(v: i32) -> Option<InitState> {
        Some(match v {
            1 => InitState::RenderViewInit,
            2 => InitState::InitCoreStart,
            3 => InitState::InitCoreFinish,
            4 => InitState::InitContextStart,
            5 => InitState::InitContextFinish,
            6 => InitState::CreateInstanceStart,
            7 => InitState::CreateInstanceFinish,
            8 => InitState::FirstFramePaint,
            9 => InitState::Resume,
            10 => InitState::Pause,
            11 => InitState::Destroy,
            _ => return None,
        })
    }
}

/// `KRPageCreateTrace`: the eight page-creation timestamps KuiklyCore
/// reports through `KRPerformanceModule.onPageCreateFinish(json)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageCreateTrace {
    pub create_start_time_millis: i64,
    pub new_page_start_time_millis: i64,
    pub new_page_end_time_millis: i64,
    pub build_start_time_millis: i64,
    pub build_end_time_millis: i64,
    pub layout_start_time_millis: i64,
    pub layout_end_time_millis: i64,
    pub create_end_time_millis: i64,
}

/// `KRPageCreateTrace(json)`: the eight page-creation timestamps. Missing
/// or non-numeric fields read as 0, as does a non-object / invalid JSON.
pub fn parse_page_create_trace(json: &str) -> PageCreateTrace {
    let obj = kr_json::Json::parse(json).unwrap_or_else(|_| kr_json::Json::object());
    let get = |key: &str| {
        obj.as_ref()
            .get(key)
            .map(|v| v.to_double(0.0) as i64)
            .unwrap_or(0)
    };
    PageCreateTrace {
        create_start_time_millis: get("on_create_start"),
        new_page_start_time_millis: get("on_new_page_start"),
        new_page_end_time_millis: get("on_new_page_end"),
        build_start_time_millis: get("on_build_start"),
        build_end_time_millis: get("on_build_end"),
        layout_start_time_millis: get("on_layout_start"),
        layout_end_time_millis: get("on_layout_end"),
        create_end_time_millis: get("on_create_end"),
    }
}

/// Whether the process has already reported a page (`cold_launch_flag`).
static COLD_LAUNCH: AtomicBool = AtomicBool::new(true);

/// Pages that have been loaded in this process (`page_record_`).
static PAGE_RECORD: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

/// Live managers by instance id, for Kotlin's `KRPerformanceModule`.
static MANAGERS: OnceLock<Mutex<HashMap<String, Weak<PerformanceManager>>>> = OnceLock::new();

fn managers() -> &'static Mutex<HashMap<String, Weak<PerformanceManager>>> {
    MANAGERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `KRPerformanceManager`: owns the enabled monitors of one page.
pub struct PerformanceManager {
    mask: i32,
    instance_id: String,
    core_mode: i32,
    /// ArkTS page start time (`init_time_stamps_`, epoch ms).
    init_time_stamps: Mutex<i64>,
    is_cold_launch: AtomicBool,
    is_page_cold_launch: bool,
    launch: Option<Arc<LaunchMonitor>>,
    frame: Option<Arc<FrameMonitor>>,
    memory: Option<Arc<MemoryMonitor>>,
}

impl PerformanceManager {
    /// Creates the manager and its monitors (`mask` = `MonitorTypeMask`,
    /// `core_mode` = `KRRenderExecuteMode::ModeToCoreValue()`). Memory
    /// sampling starts right away with the INIT sample.
    pub fn new_shared(
        mask: i32,
        page_name: &str,
        instance_id: &str,
        core_mode: i32,
    ) -> Arc<PerformanceManager> {
        let launch = (mask & MONITOR_TYPE_LAUNCH != 0).then(LaunchMonitor::new_shared);
        let frame = (mask & MONITOR_TYPE_FRAME != 0).then(FrameMonitor::new_shared);
        let memory = (mask & MONITOR_TYPE_MEMORY != 0).then(|| {
            let monitor = MemoryMonitor::new_shared(core_mode);
            monitor.on_init();
            monitor
        });
        let mut record = page_record().lock().unwrap_or_else(|p| p.into_inner());
        let is_page_cold_launch = !record.iter().any(|p| p == page_name);
        if is_page_cold_launch {
            record.insert(0, page_name.to_owned());
        }
        Arc::new(PerformanceManager {
            mask,
            instance_id: instance_id.to_owned(),
            core_mode,
            init_time_stamps: Mutex::new(0),
            is_cold_launch: AtomicBool::new(false),
            is_page_cold_launch,
            launch,
            frame,
            memory,
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Registers `manager` for [`lookup`] by its instance id.
    pub fn register(self: &Arc<Self>) {
        managers()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.instance_id.clone(), Arc::downgrade(self));
    }

    /// Undoes [`register`](Self::register) when `manager` is still the
    /// registered one for its instance id.
    pub fn unregister(self: &Arc<Self>) {
        let mut map = managers().lock().unwrap_or_else(|p| p.into_inner());
        let remove = map
            .get(&self.instance_id)
            .is_some_and(|weak| weak.ptr_eq(&Arc::downgrade(self)));
        if remove {
            map.remove(&self.instance_id);
        }
    }

    /// `SetArkLaunchTime`: the ArkTS page start time (epoch ms).
    pub fn set_ark_launch_time(&self, launch_time: i64) {
        *self.init_time_stamps.lock().unwrap_or_else(|p| p.into_inner()) = launch_time;
        if let Some(launch) = &self.launch {
            launch.set_ark_launch_time(launch_time);
        }
    }

    /// `KRRenderView::DispatchInitState` performance branch. The C++ switch
    /// falls through from `FirstFramePaint` to `Resume`, kept here.
    pub fn notify_init_state(&self, state: InitState) {
        match state {
            InitState::RenderViewInit => {
                if COLD_LAUNCH.swap(false, Ordering::SeqCst) {
                    self.is_cold_launch.store(true, Ordering::SeqCst);
                }
                self.for_each(|m| m.on_render_view_init());
            }
            InitState::InitCoreStart => self.for_each(|m| m.on_init_core_start()),
            InitState::InitCoreFinish => self.for_each(|m| m.on_init_core_finish()),
            InitState::InitContextStart => self.for_each(|m| m.on_init_context_start()),
            InitState::InitContextFinish => self.for_each(|m| m.on_init_context_finish()),
            InitState::CreateInstanceStart => self.for_each(|m| m.on_create_instance_start()),
            InitState::CreateInstanceFinish => self.for_each(|m| m.on_create_instance_finish()),
            InitState::FirstFramePaint | InitState::Resume => {
                if state == InitState::FirstFramePaint {
                    self.for_each(|m| m.on_first_frame_paint());
                }
                self.for_each(|m| m.on_resume());
            }
            InitState::Pause => self.for_each(|m| m.on_pause()),
            InitState::Destroy => self.on_destroy(),
        }
    }

    fn for_each(&self, f: impl Fn(&dyn MonitorHooks)) {
        if let Some(m) = &self.launch {
            f(m.as_ref() as &dyn MonitorHooks);
        }
        if let Some(m) = &self.frame {
            f(m.as_ref() as &dyn MonitorHooks);
        }
        if let Some(m) = &self.memory {
            f(m.as_ref() as &dyn MonitorHooks);
        }
    }

    fn has_monitors(&self) -> bool {
        self.launch.is_some() || self.frame.is_some() || self.memory.is_some()
    }

    /// `OnPageCreateFinish`: KuiklyCore's page-creation trace feeds the
    /// launch monitor, then the launch data is reported to ArkTS.
    pub fn on_page_create_finish(&self, trace: &PageCreateTrace) {
        if let Some(launch) = &self.launch {
            launch.on_page_create_finish(trace);
            self.on_launch_result();
        }
    }

    /// `OnDestroy`: every monitor stops, then all data is reported once.
    pub fn on_destroy(&self) {
        self.for_each(|m| m.on_destroy());
        if self.has_monitors() {
            self.on_result();
        }
    }

    /// `GetLaunchData` (`{}` without a launch monitor).
    pub fn get_launch_data(&self) -> String {
        self.launch.as_deref()
            .map(LaunchMonitor::get_monitor_data)
            .unwrap_or_else(|| "{}".to_owned())
    }

    /// `GetFrameData` ("" without a frame monitor).
    pub fn get_frame_data(&self) -> String {
        self.frame
            .as_deref()
            .map(FrameMonitor::get_monitor_data)
            .unwrap_or_default()
    }

    /// `GetMemoryData` ("" without a memory monitor).
    pub fn get_memory_data(&self) -> String {
        self.memory
            .as_deref()
            .map(MemoryMonitor::get_monitor_data)
            .unwrap_or_default()
    }

    /// `GetPerformanceData`: all data as a JSON object string; "" when no
    /// monitor type is enabled.
    pub fn get_performance_data(&self) -> String {
        if self.mask == 0 {
            return String::new();
        }
        // System clock: the KuiklyCore page-creation events are epoch times.
        let now = system_time_millis();
        let spent_time = now - *self.init_time_stamps.lock().unwrap_or_else(|p| p.into_inner());
        data::performance_data_to_json_string(
            self.core_mode,
            spent_time,
            self.is_cold_launch.load(Ordering::SeqCst),
            self.is_page_cold_launch,
            &self.get_launch_data(),
            &self.get_frame_data(),
            &self.get_memory_data(),
        )
    }

    /// `OnLaunchResult`: reports the launch data to the ArkTS module.
    pub fn on_launch_result(&self) {
        let data = self.get_launch_data();
        self.call_arkts(METHOD_ON_GET_LAUNCH_DATA, &data);
    }

    /// `OnResult`: reports all performance data to the ArkTS module.
    pub fn on_result(&self) {
        let data = self.get_performance_data();
        self.call_arkts(METHOD_ON_GET_PERFORMANCE_DATA, &data);
    }

    fn call_arkts(&self, method: &str, data: &str) {
        if let Some(platform) = platform::platform() {
            let units = data.encode_utf16().collect::<Vec<u16>>();
            platform.call_arkts(&self.instance_id, ARKTS_MODULE_NAME, method, &units);
        }
    }
}

/// The manager of the live render view with `instance_id`.
pub fn lookup(instance_id: &str) -> Option<Arc<PerformanceManager>> {
    managers()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(instance_id)
        .and_then(Weak::upgrade)
}

/// `KRPerformanceModule.onPageCreateFinish(json)` on the manager of
/// `instance_id`; a no-op without a live manager.
pub fn on_page_create_finish(instance_id: &str, trace: &PageCreateTrace) {
    if let Some(manager) = lookup(instance_id) {
        manager.on_page_create_finish(trace);
    }
}

/// `KRPerformanceModule.getPerformanceData()`: the data string, or `None`
/// when there is no manager or no monitor type is enabled.
pub fn get_performance_data(instance_id: &str) -> Option<String> {
    let manager = lookup(instance_id)?;
    let data = manager.get_performance_data();
    (!data.is_empty()).then_some(data)
}

/// Installs the platform services (once, from the glue crate).
pub fn set_platform(platform: Arc<dyn Platform>) {
    let _ = platform::PLATFORM.set(platform);
}

fn page_record() -> &'static Mutex<Vec<String>> {
    PAGE_RECORD.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn system_time_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Lifecycle hooks every monitor implements (`KRMonitor`).
pub trait MonitorHooks {
    fn on_render_view_init(&self) {}
    fn on_init_core_start(&self) {}
    fn on_init_core_finish(&self) {}
    fn on_init_context_start(&self) {}
    fn on_init_context_finish(&self) {}
    fn on_create_instance_start(&self) {}
    fn on_create_instance_finish(&self) {}
    fn on_first_frame_paint(&self) {}
    fn on_resume(&self) {}
    fn on_pause(&self) {}
    fn on_destroy(&self) {}
}
