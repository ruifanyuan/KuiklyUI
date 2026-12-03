//! Port of `scheduler/KRInputFirstGate.cpp`.
//!
//! During continuous sync events the vsync frame task is deferred until the
//! frame's input has been processed: input first, then frame tasks, so both
//! do not fight over the context task lock.
//!
//! A continuous sync event runs from the native start marker to the end
//! marker: touch from the first DOWN to the last UP/CANCEL, scroll from
//! start to stop. Counted per (owner, type). Removing or destroying an owner
//! releases all its registered events through `release_sessions`. No time
//! threshold decides start or end.
//!
//! When the first session appears the context worker is parked and its
//! queued tasks are run by the main thread, at most 2 ms per round; the last
//! session ending resumes the worker.
//!
//! Frame tasks are kept per KRVsyncModule, at most one frame each. While an
//! event is active and this frame's input is not processed yet they are
//! held; once the input is done every module's held frame is dispatched. If
//! a module's next vsync arrives while its frame is still held, the two are
//! merged into one dispatch; until the next input frames go out directly.
//!
//! Metrics accumulate while events are active and are logged once when the
//! last one ends. `exec_ms` is the sync callback itself, not the context
//! tasks the main thread ran in that round.
//!
//! Threads: session begin / end on the main thread. `on_input_begin` /
//! `on_input_done` usually on the main thread; when the context task lock
//! could not be taken and the event went async, `on_input_done` runs on the
//! thread executing that task: the main thread while the worker is parked,
//! else the worker. `on_vsync` / `merge_deferred` on the vsync thread;
//! `drop_deferred` on whichever thread unregisters vsync.

use std::collections::{BTreeMap, BTreeSet};
use std::os::raw::c_void;
use std::sync::{Mutex, OnceLock};

use kr_ffi::uv::uv_hrtime;
use kr_thread::context_thread::ContextThread;
use kr_thread::task::Task;

use super::main_thread_puller;

/// `KRInputFirstGate::SessionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i32)]
pub enum SessionType {
    Touch = 0,
    Scroll = 1,
    /// pan / pinch / longPress, once they support sync.
    Gesture = 2,
}

impl SessionType {
    pub fn from_i32(v: i32) -> Option<SessionType> {
        match v {
            0 => Some(SessionType::Touch),
            1 => Some(SessionType::Scroll),
            2 => Some(SessionType::Gesture),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            SessionType::Touch => "touch",
            SessionType::Scroll => "scroll",
            SessionType::Gesture => "gesture",
        }
    }
}

/// `KRInputFirstGate::PullStop`: why a main-thread round stopped (session
/// end is not counted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum PullStop {
    RoundTimeUp = 0,
    QueueEmptyOrBusy = 1,
}

const PULL_STOP_COUNT: usize = 2;

/// At most this many samples per session type, so a long gesture does not
/// grow memory without bound.
const MAX_SAMPLES_PER_SESSION: usize = 4096;

#[derive(Default)]
struct Metrics {
    inputs: u32,
    frame_direct: u32,
    frame_wait_input: u32,
    frame_merged: u32,
    input_idle_entries: u32,
    pull_stops: [u32; PULL_STOP_COUNT],
    latency_ms: Vec<f64>,
    lock_wait_ms: Vec<f64>,
    exec_ms: Vec<f64>,
}

struct State {
    sessions: BTreeSet<(usize, SessionType)>,
    /// Sync continuous events not finished yet; > 1 when a sync UI commit
    /// fires another sync event (nesting).
    inputs_in_flight: u32,
    input_idle: bool,
    last_input_done_ns: u64,
    /// Deferred frame tasks, per KRVsyncModule.
    deferred: BTreeMap<usize, Task>,
    metrics: Metrics,
}

/// `KRInputFirstGate` (process-wide singleton).
pub struct InputFirstGate {
    state: Mutex<State>,
}

static GATE: OnceLock<InputFirstGate> = OnceLock::new();

/// `KRInputFirstGate::GetInstance()`.
pub fn gate() -> &'static InputFirstGate {
    GATE.get_or_init(|| InputFirstGate {
        state: Mutex::new(State {
            sessions: BTreeSet::new(),
            inputs_in_flight: 0,
            input_idle: false,
            last_input_done_ns: 0,
            deferred: BTreeMap::new(),
            metrics: Metrics::default(),
        }),
    })
}

fn now_ns() -> u64 {
    // uv_hrtime, steady_clock and the vsync timestamps all read CLOCK_MONOTONIC.
    // SAFETY: plain clock read.
    unsafe { uv_hrtime() }
}

fn append_sample(samples: &mut Vec<f64>, value: f64) {
    if samples.len() < MAX_SAMPLES_PER_SESSION {
        samples.push(value);
    }
}

/// Nearest-rank percentile (`q` in (0, 1]); 0 without samples.
fn percentile(mut samples: Vec<f64>, q: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let rank = (q * samples.len() as f64).ceil() as usize;
    let rank = rank.clamp(1, samples.len());
    samples[rank - 1]
}

impl InputFirstGate {
    fn take_all_deferred(state: &mut State) -> Vec<Task> {
        let dispatches: Vec<Task> = state
            .deferred
            .values_mut()
            .map(|t| std::mem::replace(t, Box::new(|| {})))
            .collect();
        state.deferred.clear();
        state.metrics.frame_wait_input += dispatches.len() as u32;
        dispatches
    }

    fn take_deferred_if_out_of_session(state: &mut State) -> Vec<Task> {
        if !state.sessions.is_empty() {
            return Vec::new();
        }
        Self::take_all_deferred(state)
    }

    fn take_finished_metrics(state: &mut State) -> Option<Metrics> {
        if !state.sessions.is_empty() {
            return None;
        }
        let m = &state.metrics;
        let has_data =
            m.inputs > 0 || m.frame_direct > 0 || m.frame_wait_input > 0 || m.frame_merged > 0;
        if !has_data {
            return None;
        }
        Some(std::mem::take(&mut state.metrics))
    }

    fn log_metrics(m: &Metrics) {
        let line = format!(
            "[KRInputFirstGate] session metrics: inputs={} latencyMs p50={} p90={} max={} lockWaitMs p50={} p90={} \
             execMs p50={} p90={} frameDirect={} frameWaitInput={} frameMerged={} inputIdleEntries={} \
             round2msUsedUp={} pullQueueEmptyOrBusy={} contextTasksWhileParked={} mainPullTasks={}",
            m.inputs,
            percentile(m.latency_ms.clone(), 0.5),
            percentile(m.latency_ms.clone(), 0.9),
            percentile(m.latency_ms.clone(), 1.0),
            percentile(m.lock_wait_ms.clone(), 0.5),
            percentile(m.lock_wait_ms.clone(), 0.9),
            percentile(m.exec_ms.clone(), 0.5),
            percentile(m.exec_ms.clone(), 0.9),
            m.frame_direct,
            m.frame_wait_input,
            m.frame_merged,
            m.input_idle_entries,
            m.pull_stops[PullStop::RoundTimeUp as usize],
            m.pull_stops[PullStop::QueueEmptyOrBusy as usize],
            ContextThread::exchange_tasks_started_while_parked(),
            main_thread_puller::exchange_main_pull_task_count(),
        );
        kr_ffi::hilog::info(&line);
    }

    /// `BeginSession`.
    pub fn begin_session(&self, owner: *const c_void, ty: SessionType) {
        let became_active;
        let active;
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            became_active = state.sessions.is_empty();
            if became_active {
                state.input_idle = false;
            }
            state.sessions.insert((owner as usize, ty));
            active = state.sessions.len();
        }
        kr_ffi::hilog::info(&format!(
            "[KRInputFirstGate] session begin type={} active={}",
            ty.name(),
            active
        ));
        if became_active {
            ContextThread::exchange_tasks_started_while_parked();
            main_thread_puller::exchange_main_pull_task_count();
            main_thread_puller::on_session_active_changed(true);
        }
    }

    /// `EndSession`.
    pub fn end_session(&self, owner: *const c_void, ty: SessionType) {
        let (dispatches, finished, became_inactive, active) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let was_active = !state.sessions.is_empty();
            state.sessions.remove(&(owner as usize, ty));
            let became_inactive = was_active && state.sessions.is_empty();
            let active = state.sessions.len();
            let dispatches = Self::take_deferred_if_out_of_session(&mut state);
            let finished = Self::take_finished_metrics(&mut state);
            (dispatches, finished, became_inactive, active)
        };
        kr_ffi::hilog::info(&format!(
            "[KRInputFirstGate] session end type={} active={}",
            ty.name(),
            active
        ));
        if became_inactive {
            main_thread_puller::on_session_active_changed(false);
        }
        for dispatch in dispatches {
            dispatch();
        }
        if let Some(finished) = finished {
            Self::log_metrics(&finished);
        }
    }

    /// `ReleaseSessions`: drops every session of `owner`.
    pub fn release_sessions(&self, owner: *const c_void) {
        let (dispatches, finished, became_inactive, active) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let was_active = !state.sessions.is_empty();
            state.sessions.retain(|(o, _)| *o != owner as usize);
            let became_inactive = was_active && state.sessions.is_empty();
            let active = state.sessions.len();
            let dispatches = Self::take_deferred_if_out_of_session(&mut state);
            let finished = Self::take_finished_metrics(&mut state);
            (dispatches, finished, became_inactive, active)
        };
        kr_ffi::hilog::info(&format!(
            "[KRInputFirstGate] session release active={active}"
        ));
        if became_inactive {
            main_thread_puller::on_session_active_changed(false);
        }
        for dispatch in dispatches {
            dispatch();
        }
        if let Some(finished) = finished {
            Self::log_metrics(&finished);
        }
    }

    /// `OnInputBegin`: called before the Kotlin callback of one sync
    /// continuous event; paired with `on_input_done`. Only the outermost
    /// `on_input_done` dispatches the held frames.
    pub fn on_input_begin(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.inputs_in_flight += 1;
        state.input_idle = false;
    }

    /// `OnInputDone`.
    pub fn on_input_done(&self) {
        let dispatches = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.inputs_in_flight > 0 {
                state.inputs_in_flight -= 1;
            }
            // An outer sync event is still running: frames keep waiting.
            if state.inputs_in_flight > 0 {
                return;
            }
            state.last_input_done_ns = now_ns();
            Self::take_all_deferred(&mut state)
        };
        for dispatch in dispatches {
            dispatch();
        }
    }

    /// `IsInSession`.
    pub fn is_in_session(&self) -> bool {
        !self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sessions
            .is_empty()
    }

    /// `OnVsync`: returns `true` when the dispatch was held (the caller must
    /// not dispatch), `false` when the caller should dispatch now.
    pub fn on_vsync(&self, module: *const c_void, vsync_timestamp_ns: i64, dispatch: Task) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.sessions.is_empty() {
            return false;
        }
        // Input idle, or this frame's input finished after the vsync: dispatch now.
        if state.input_idle
            || (state.inputs_in_flight == 0
                && state.last_input_done_ns >= vsync_timestamp_ns.max(0) as u64)
        {
            state.metrics.frame_direct += 1;
            return false;
        }
        state.deferred.insert(module as usize, dispatch);
        true
    }

    /// `DropDeferred`.
    pub fn drop_deferred(&self, module: *const c_void) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .deferred
            .remove(&(module as usize));
    }

    /// `MergeDeferred`: when `module` has a held frame, replace it with the
    /// new dispatch, deliver that and enter input idle. Returns `true` when
    /// merged; `false` when the module had nothing held.
    pub fn merge_deferred(&self, module: *const c_void, dispatch: Task) -> bool {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.deferred.remove(&(module as usize)).is_none() {
                return false;
            }
            // The module saw no input for the whole frame: deliver with the
            // new vsync's frame info, drop the old held one and stop waiting
            // until the next input.
            state.input_idle = true;
            state.metrics.frame_merged += 1;
            state.metrics.input_idle_entries += 1;
        }
        dispatch();
        true
    }

    /// `RecordInput` (only while events are active).
    pub fn record_input(&self, lock_wait_ms: f64, exec_ms: f64, latency_ms: f64) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.sessions.is_empty() {
            return;
        }
        state.metrics.inputs += 1;
        append_sample(&mut state.metrics.lock_wait_ms, lock_wait_ms);
        append_sample(&mut state.metrics.exec_ms, exec_ms);
        if latency_ms >= 0.0 {
            append_sample(&mut state.metrics.latency_ms, latency_ms);
        }
    }

    /// `RecordPullStop` (only while events are active).
    pub fn record_pull_stop(&self, reason: PullStop) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.sessions.is_empty() {
            return;
        }
        state.metrics.pull_stops[reason as usize] += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn gate_for_test() -> &'static InputFirstGate {
        gate()
    }

    #[test]
    fn frames_are_held_until_the_frame_input_is_done() {
        let g = gate_for_test();
        let module = 0x1000usize as *const c_void;
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let dispatch = Box::new(move || {
            h.fetch_add(1, Ordering::SeqCst);
        });
        // Outside a session every vsync goes straight out.
        assert!(!g.on_vsync(module, 0, dispatch));
        // Session + pending input: the frame is held ...
        let owner = 0x2000usize as *const c_void;
        g.begin_session(owner, SessionType::Touch);
        g.on_input_begin();
        let h = hits.clone();
        assert!(g.on_vsync(
            module,
            0,
            Box::new(move || {
                h.fetch_add(1, Ordering::SeqCst);
            })
        ));
        assert!(
            g.merge_deferred(module, Box::new(|| {})),
            "held frame is merged"
        );
        assert!(
            !g.merge_deferred(module, Box::new(|| {})),
            "nothing left to merge"
        );
        // Input idle now: next vsync is direct.
        assert!(!g.on_vsync(module, 0, Box::new(|| {})));
        g.on_input_done();
        g.end_session(owner, SessionType::Touch);
        assert!(!g.is_in_session());
        // The gate is a process singleton: run the nesting scenario in the
        // same test so the two never interleave.
        nested_inputs_dispatch_once_and_metrics_reset();
    }

    fn nested_inputs_dispatch_once_and_metrics_reset() {
        let g = gate_for_test();
        let owner = 0x3000usize as *const c_void;
        let module = 0x4000usize as *const c_void;
        let hits = Arc::new(AtomicUsize::new(0));
        g.begin_session(owner, SessionType::Scroll);
        g.on_input_begin();
        g.on_input_begin();
        let h = hits.clone();
        assert!(g.on_vsync(
            module,
            i64::MAX,
            Box::new(move || {
                h.fetch_add(1, Ordering::SeqCst);
            })
        ));
        g.record_input(1.0, 2.0, 3.0);
        g.record_pull_stop(PullStop::RoundTimeUp);
        g.on_input_done();
        assert_eq!(hits.load(Ordering::SeqCst), 0, "outer input still running");
        g.on_input_done();
        assert_eq!(hits.load(Ordering::SeqCst), 1, "outermost done dispatches");
        g.release_sessions(owner);
        {
            let state = g.state.lock().unwrap();
            assert_eq!(
                state.metrics.inputs, 0,
                "metrics logged and reset at session end"
            );
            assert!(state.deferred.is_empty());
        }
    }

    #[test]
    fn percentile_uses_nearest_rank() {
        assert_eq!(percentile(Vec::new(), 0.5), 0.0);
        let s = vec![5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(s.clone(), 0.5), 3.0);
        assert_eq!(percentile(s.clone(), 0.9), 5.0);
        assert_eq!(percentile(s, 1.0), 5.0);
    }
}
