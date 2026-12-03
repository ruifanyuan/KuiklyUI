//! `performance/frame/{KRFrameMonitor,KRFrameData}`: frame pacing from
//! the system vsync. Every callback measures the interval since the
//! previous one; the part of an interval beyond one 60 fps frame counts
//! as a hitch.

use std::ffi::CStr;
use std::os::raw::c_void;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_ffi::bindings::system::OH_NativeVSync;
use kr_json::Json;

use crate::ffi;
use crate::MonitorHooks;

const TAG: &CStr = c"KRFrameMonitor";
const TAG_TEXT: &str = "KRFrameMonitor";
const FRAME_INTERVAL_NANOS: i64 = 16_666_667;
const ONE_MILLISECOND_IN_NANOS: i64 = 1_000_000;

/// `KRFrameData`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameData {
    /// Total monitored time (ms).
    pub total_duration: i64,
    /// Hitched time (ms).
    pub hitches_duration: i64,
    pub drive_hitches_duration: i64,
    pub frame_count: i64,
    pub drive_frame_count: i64,
}

impl FrameData {
    /// `getFps`: the share of time inside one frame interval, scaled to
    /// 60 (float arithmetic as in C++).
    pub fn get_fps(&self) -> f64 {
        if self.total_duration <= 0 {
            return 0.0;
        }
        (((self.total_duration - self.hitches_duration) as f32) / self.total_duration as f32) as f64
            * 60.0
    }

    /// `ToJSONString`.
    pub fn to_json_string(&self) -> String {
        let mut json = Json::object();
        json.object_put("totalDuration", &Json::int(self.total_duration));
        json.object_put("hitchesDuration", &Json::int(self.hitches_duration));
        json.object_put("frameCount", &Json::int(self.frame_count));
        json.object_put("mainFPS", &Json::double(self.get_fps()));
        json.dump()
    }

    /// `Reset`.
    pub fn reset(&mut self) {
        self.total_duration = 0;
        self.hitches_duration = 0;
        self.frame_count = 0;
    }
}

/// Accounts one vsync interval (`OnVSync`); pure for testing.
pub(crate) fn account_interval(data: &mut FrameData, last_nanos: i64, timestamp_nanos: i64) {
    let frame_duration = timestamp_nanos - last_nanos;
    data.total_duration += frame_duration / ONE_MILLISECOND_IN_NANOS;
    data.frame_count += 1;
    if frame_duration > FRAME_INTERVAL_NANOS {
        data.hitches_duration += (frame_duration - FRAME_INTERVAL_NANOS) / ONE_MILLISECOND_IN_NANOS;
    }
}

#[derive(Default)]
struct State {
    is_started: bool,
    is_resumed: bool,
    last_frame_time_nanos: i64,
    frame_data: FrameData,
    native_vsync: *mut OH_NativeVSync,
    /// The in-flight request's context; dropped with the monitor.
    pending: Option<Arc<VsyncContext>>,
}

/// User data of an in-flight `OH_NativeVSync_RequestFrame`; the vsync
/// thread owns one reference, the monitor slot another.
struct VsyncContext {
    weak: Weak<FrameMonitor>,
}

pub struct FrameMonitor {
    state: Mutex<State>,
    weak: OnceLock<Weak<FrameMonitor>>,
}

// `native_vsync` is created, used and destroyed under `state`.
unsafe impl Send for FrameMonitor {}
unsafe impl Sync for FrameMonitor {}

impl FrameMonitor {
    pub fn new_shared() -> Arc<FrameMonitor> {
        let monitor = Arc::new(FrameMonitor {
            state: Mutex::new(State {
                is_started: false,
                is_resumed: false,
                last_frame_time_nanos: 0,
                frame_data: FrameData::default(),
                native_vsync: std::ptr::null_mut(),
                pending: None,
            }),
            weak: OnceLock::new(),
        });
        let _ = monitor.weak.set(Arc::downgrade(&monitor));
        monitor
    }

    fn request_next_vsync(weak: &Weak<Self>, state: &mut State) {
        if state.native_vsync.is_null() || !state.is_started || !state.is_resumed {
            return;
        }
        let context = Arc::new(VsyncContext {
            weak: weak.clone(),
        });
        state.pending = Some(context.clone());
        ffi::vsync_request_frame(
            state.native_vsync,
            Self::on_vsync,
            Arc::into_raw(context).cast::<c_void>().cast_mut(),
        );
    }

    /// `Start`: begins at the first frame paint.
    fn start(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.is_started {
            crate::platform::info(TAG_TEXT, "has start before.");
            return;
        }
        crate::platform::info(TAG_TEXT, "Start");
        state.is_started = true;
        state.is_resumed = true;
        state.last_frame_time_nanos = 0;
        state.frame_data.reset();
        if state.native_vsync.is_null() {
            state.native_vsync = ffi::vsync_create(TAG, TAG_TEXT.len());
        }
        Self::request_next_vsync(self.weak.get().unwrap_or(&Weak::new()), &mut state);
    }

    /// `Stop`.
    fn stop(state: &mut State) {
        if !state.is_started {
            crate::platform::info(TAG_TEXT, "stop, not start yet.");
            return;
        }
        state.is_started = false;
        state.is_resumed = false;
        state.last_frame_time_nanos = 0;
    }

    /// System vsync thread entry; never runs Kotlin code.
    unsafe extern "C" fn on_vsync(timestamp: i64, data: *mut c_void) {
        // SAFETY: `data` is the `Arc::into_raw` reference handed out by
        // `request_next_vsync`; this call consumes it.
        let context = unsafe { Arc::from_raw(data.cast::<VsyncContext>()) };
        let Some(monitor) = context.weak.upgrade() else {
            return;
        };
        let mut state = monitor.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_started || !state.is_resumed {
            return;
        }
        if state.last_frame_time_nanos > 0 {
            let mut data = state.frame_data;
            account_interval(&mut data, state.last_frame_time_nanos, timestamp);
            state.frame_data = data;
        }
        state.last_frame_time_nanos = timestamp;
        Self::request_next_vsync(monitor.weak.get().unwrap_or(&Weak::new()), &mut state);
    }

    /// `GetMonitorData`.
    pub fn get_monitor_data(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .frame_data
            .to_json_string()
    }
}

impl MonitorHooks for FrameMonitor {
    fn on_first_frame_paint(&self) {
        // `start` needs the shared self reference recorded at creation.
        self.weak
            .get()
            .and_then(Weak::upgrade)
            .inspect(|m| m.start());
    }

    fn on_resume(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_started || state.is_resumed {
            crate::platform::info(
                TAG_TEXT,
                &format!("resume, isStarted: {}isResumed: {}", state.is_started, state.is_resumed),
            );
            return;
        }
        state.is_resumed = true;
        state.last_frame_time_nanos = 0;
        Self::request_next_vsync(self.weak.get().unwrap_or(&Weak::new()), &mut state);
    }

    fn on_pause(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_started || !state.is_resumed {
            crate::platform::info(
                TAG_TEXT,
                &format!("pause, isStarted: {}isResumed: {}", state.is_started, state.is_resumed),
            );
            return;
        }
        state.last_frame_time_nanos = 0;
        state.is_resumed = false;
    }

    fn on_destroy(&self) {
        Self::stop(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

impl Drop for FrameMonitor {
    fn drop(&mut self) {
        let mut state = std::mem::take(&mut self.state).into_inner().unwrap_or_else(|p| p.into_inner());
        Self::stop(&mut state);
        if !state.native_vsync.is_null() {
            ffi::vsync_destroy(state.native_vsync);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_statistics_match_cpp() {
        let mut data = FrameData::default();
        assert_eq!(data.get_fps(), 0.0);
        // One 60 fps frame: whole interval counted, no hitch.
        account_interval(&mut data, 0, FRAME_INTERVAL_NANOS);
        assert_eq!((data.total_duration, data.hitches_duration, data.frame_count), (16, 0, 1));
        // A 50 ms frame: 33 ms beyond one frame interval count as a hitch.
        account_interval(&mut data, FRAME_INTERVAL_NANOS, FRAME_INTERVAL_NANOS + 50_000_000);
        assert_eq!((data.total_duration, data.hitches_duration, data.frame_count), (66, 33, 2));
        assert_eq!(data.get_fps(), 30.0);
        assert_eq!(
            data.to_json_string(),
            r#"{"totalDuration":66,"hitchesDuration":33,"frameCount":2,"mainFPS":30.0}"#
        );
        data.reset();
        assert_eq!(data, FrameData::default());
    }
}
