//! `performance/memory/{KRMemoryMonitor,KRMemoryData}`: PSS sampling
//! through `OH_HiDebug_GetAppNativeMemInfo`. One sample at creation, then
//! up to ten more every 10 s while the page is resumed.

use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use kr_json::Json;

use crate::ffi;
use crate::MonitorHooks;

const TAG: &str = "KRMemoryMonitor";
const MAX_DUMP_MEMORY_COUNT: i32 = 10;
/// `UPDATE_MEMORY_INTERVAL` (ms).
pub const UPDATE_MEMORY_INTERVAL_MS: i64 = 10 * 1000;
const BYTES_PER_KILOBYTE: u32 = 1024;

/// `DoDumpMemory` / `OnResume` schedule: while fewer than ten samples
/// were taken, the next dump is due in [`UPDATE_MEMORY_INTERVAL_MS`].
pub(crate) fn next_dump_delay(dump_memory_count: i32) -> Option<i64> {
    (dump_memory_count < MAX_DUMP_MEMORY_COUNT).then_some(UPDATE_MEMORY_INTERVAL_MS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemoryTaskType {
    Init,
    DumpMemory,
}

/// `KRMemoryData`: PSS / heap samples against the initial sample.
#[derive(Default)]
struct MemoryData {
    init_pss: u32,
    init_env_heap: i64,
    samples: Mutex<(Vec<i64>, Vec<i64>)>,
}

impl MemoryData {
    fn on_init(&mut self, pss: i64, env_heap: i64) {
        self.init_pss = pss as u32;
        self.init_env_heap = env_heap;
    }

    fn record(&self, pss: i64, env_heap: i64) {
        let mut samples = self.samples.lock().unwrap_or_else(|p| p.into_inner());
        samples.0.push(pss);
        samples.1.push(env_heap);
    }

    /// `IsValid` (always true in C++).
    fn is_valid(&self) -> bool {
        true
    }

    fn with_pss<R>(&self, f: impl FnOnce(&[i64]) -> R) -> R {
        let samples = self.samples.lock().unwrap_or_else(|p| p.into_inner());
        f(&samples.0)
    }

    /// `ToJSONString` (key order as in C++).
    fn to_json_string(&self) -> String {
        let mut json = Json::object();
        json.object_put("avgIncrement", &Json::int(self.avg_pss_increment()));
        json.object_put("peakIncrement", &Json::int(self.max_pss_increment()));
        json.object_put("appPeak", &Json::int(self.max_pss()));
        json.object_put("appAvg", &Json::int(self.avg_pss()));
        json.dump()
    }

    fn max_pss(&self) -> i64 {
        self.with_pss(|p| p.iter().copied().max().unwrap_or(0))
    }

    fn max_pss_increment(&self) -> i64 {
        let init = self.init_pss as i64;
        self.with_pss(|p| p.iter().map(|v| v - init).max().unwrap_or(0))
    }

    fn avg_pss(&self) -> i64 {
        self.with_pss(|p| {
            if p.is_empty() {
                return 0;
            }
            p.iter().sum::<i64>() / p.len() as i64
        })
    }

    fn avg_pss_increment(&self) -> i64 {
        let init = self.init_pss as i64;
        self.with_pss(|p| {
            if p.is_empty() {
                return 0;
            }
            p.iter().map(|v| v - init).sum::<i64>() / p.len() as i64
        })
    }
}

#[derive(Default)]
struct State {
    is_started: bool,
    is_resumed: bool,
    dump_memory_count: i32,
}

pub struct MemoryMonitor {
    state: Mutex<State>,
    memory_data: Mutex<MemoryData>,
    /// Runtime mode (`KRRenderExecuteMode::GetMode()`); the heap source
    /// does not depend on it yet (C++ `GetEnvHeapSize` todo).
    #[allow(dead_code)]
    mode: i32,
    weak: OnceLock<Weak<MemoryMonitor>>,
}

impl MemoryMonitor {
    pub fn new_shared(mode: i32) -> Arc<MemoryMonitor> {
        let monitor = Arc::new(MemoryMonitor {
            state: Mutex::new(State::default()),
            memory_data: Mutex::new(MemoryData::default()),
            mode,
            weak: OnceLock::new(),
        });
        let _ = monitor.weak.set(Arc::downgrade(&monitor));
        monitor
    }

    /// `OnInit`: the baseline sample (delay 0).
    pub fn on_init(&self) {
        self.submit_monitor_task(MemoryTaskType::Init, 0);
    }

    /// `Start`: the first frame paint starts periodic sampling.
    fn start(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.is_started {
            return;
        }
        crate::platform::info(TAG, "Start");
        state.is_started = true;
        state.is_resumed = true;
        drop(state);
        self.submit_monitor_task(MemoryTaskType::DumpMemory, 0);
    }

    /// `DoDumpMemory`.
    fn do_dump_memory(&self) {
        {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.is_started || !state.is_resumed {
                return;
            }
        }
        let pss = Self::get_pss_size();
        let heap = Self::get_env_heap_size();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        crate::platform::info(
            TAG,
            &format!("dumpMemory[{}]pssSize: {}, EnvHeap: {}", state.dump_memory_count, pss, heap),
        );
        self.memory_data
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .record(pss, heap);
        state.dump_memory_count += 1;
        let next = next_dump_delay(state.dump_memory_count);
        drop(state);
        if let Some(delay) = next {
            self.submit_monitor_task(MemoryTaskType::DumpMemory, delay);
        } else {
            crate::platform::info(TAG, "Dump Memory finished.");
        }
    }

    fn schedule_next_dump(&self) {
        self.submit_monitor_task(MemoryTaskType::DumpMemory, UPDATE_MEMORY_INTERVAL_MS);
    }

    /// `GetPssSize`: `pss` (KB) scaled to bytes, with the C++ 32-bit
    /// multiplication.
    fn get_pss_size() -> i64 {
        (ffi::app_native_mem_info().pss.wrapping_mul(BYTES_PER_KILOBYTE)) as i64
    }

    /// `GetEnvHeapSize` (runtime heap not wired up yet).
    fn get_env_heap_size() -> i64 {
        0
    }

    /// `GetMonitorData`.
    pub fn get_monitor_data(&self) -> String {
        let data = self.memory_data.lock().unwrap_or_else(|p| p.into_inner());
        if data.is_valid() {
            data.to_json_string()
        } else {
            "{}".to_owned()
        }
    }

    /// `SubmitMonitorTask`: a detached thread sleeps `delay_ms`, then
    /// runs the task while the monitor is still alive (`weak_ptr::lock`).
    fn submit_monitor_task(&self, ty: MemoryTaskType, delay_ms: i64) {
        let Some(weak) = self.weak.get().cloned() else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name(TAG.to_owned())
            .spawn(move || {
                if delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(delay_ms as u64));
                }
                let Some(monitor) = weak.upgrade() else {
                    return;
                };
                match ty {
                    MemoryTaskType::Init => {
                        let init_pss = Self::get_pss_size();
                        let init_env_heap = Self::get_env_heap_size();
                        monitor
                            .memory_data
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .on_init(init_pss, init_env_heap);
                    }
                    MemoryTaskType::DumpMemory => monitor.do_dump_memory(),
                }
            });
        if spawned.is_err() {
            crate::platform::error(TAG, "ExecuteMonitorTask error ");
        }
    }
}

impl MonitorHooks for MemoryMonitor {
    fn on_first_frame_paint(&self) {
        self.start();
    }

    fn on_resume(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_started || state.is_resumed {
            return;
        }
        crate::platform::info(TAG, "OnResume");
        state.is_resumed = true;
        let next = next_dump_delay(state.dump_memory_count);
        drop(state);
        if next.is_some() {
            self.schedule_next_dump();
        }
    }

    fn on_pause(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_started {
            return;
        }
        crate::platform::info(TAG, "OnPause");
        state.is_resumed = false;
    }

    fn on_destroy(&self) {
        crate::platform::info(TAG, "OnDestroy");
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.is_started = false;
        state.is_resumed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_schedule_is_ten_dumps_ten_seconds_apart() {
        for count in 0..10 {
            assert_eq!(next_dump_delay(count), Some(10_000));
        }
        assert_eq!(next_dump_delay(10), None);
    }

    #[test]
    fn memory_statistics_match_cpp() {
        let data = MemoryData::default();
        assert!(data.is_valid());
        assert_eq!(data.to_json_string(), r#"{"avgIncrement":0,"peakIncrement":0,"appPeak":0,"appAvg":0}"#);
        let mut data = MemoryData::default();
        data.on_init(100 * 1024, 0);
        for pss_kb in [100, 300, 200] {
            data.record(pss_kb * 1024, 0);
        }
        assert_eq!(data.max_pss(), 300 * 1024);
        assert_eq!(data.max_pss_increment(), 200 * 1024);
        assert_eq!(data.avg_pss(), 200 * 1024);
        assert_eq!(data.avg_pss_increment(), 100 * 1024);
        assert_eq!(
            data.to_json_string(),
            r#"{"avgIncrement":102400,"peakIncrement":204800,"appPeak":307200,"appAvg":204800}"#
        );
    }
}
