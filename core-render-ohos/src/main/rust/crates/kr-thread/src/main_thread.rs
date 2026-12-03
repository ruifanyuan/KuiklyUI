/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the License of KuiklyUI;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Port of `foundation/thread/KRMainThread`.
//!
//! The ArkTS main thread runs a libuv loop owned by the ArkTS runtime. This
//! module never creates or destroys that loop; it only holds a pointer to it,
//! plus one `uv_async_t` created on that thread and kept alive for the whole
//! process. Cross-thread posts go through the async handle; delayed posts get
//! a one-shot `uv_timer_t` created inside the async callback (that is, on the
//! loop thread, which is the only thread allowed to touch loop handles).
//!
//! Exception policy (same as the C++): user tasks run without
//! `catch_unwind`, so a Kotlin/Native exception thrown by a task propagates
//! through the `extern "C-unwind"` libuv callbacks to the K/N hook.

use std::cell::Cell;
use std::collections::VecDeque;
use std::os::raw::c_void;
use std::sync::{Mutex, OnceLock};
use std::thread::{self, ThreadId};

use kr_ffi::kr_log_error;
#[cfg(target_env = "ohos")]
use kr_ffi::napi::napi_ok;
use kr_ffi::napi::{napi_env, napi_status};
use kr_ffi::uv::{
    uv_async_init, uv_async_send, uv_async_t, uv_close, uv_handle_get_data, uv_handle_set_data,
    uv_handle_size, uv_handle_t, uv_loop_t, uv_timer_init, uv_timer_start, uv_timer_stop,
    uv_timer_t, uv_unref, UvStorage, UV_ASYNC_T, UV_TIMER_T,
};
#[cfg(target_env = "ohos")]
use std::ptr::null_mut;

use crate::task::Task;

/// `napi_generic_failure` (not declared in `kr_ffi::napi`, which only carries
/// what links on OHOS).
const NAPI_GENERIC_FAILURE: napi_status = 1;

struct PendingTask {
    func: Task,
    delay_ms: i32,
}

struct State {
    loop_: *mut uv_loop_t,
    thread_id: ThreadId,
    /// Stable address for the process lifetime (leaked `Box`).
    async_: *mut uv_async_t,
}

// SAFETY: `loop_` is owned by the ArkTS runtime and outlives every caller;
// the async handle is a leaked allocation that libuv only touches on the
// loop thread; `ThreadId` is plain data.
unsafe impl Send for State {}
unsafe impl Sync for State {}

static STATE: OnceLock<State> = OnceLock::new();
static INIT_LOCK: Mutex<()> = Mutex::new(());
static PENDING: Mutex<VecDeque<PendingTask>> = Mutex::new(VecDeque::new());

thread_local! {
    static RUN_IN_NEXT_LOOP: Cell<bool> = const { Cell::new(false) };
}

/// While alive, zero-delay [`run_on_main_thread`] calls made on this thread
/// are deferred to the next loop iteration instead of running inline.
///
/// The C++ version is constructed while the main thread holds the context
/// task mutex: UI operations in the task may synchronously fire events that
/// need that mutex. Nesting is supported; `Drop` restores the previous value.
#[must_use = "the scope only has an effect while it is alive"]
pub struct RunInNextLoopScope {
    previous: bool,
}

impl RunInNextLoopScope {
    pub fn new() -> RunInNextLoopScope {
        let previous = RUN_IN_NEXT_LOOP.replace(true);
        RunInNextLoopScope { previous }
    }

    /// Whether the current thread is inside a [`RunInNextLoopScope`].
    pub fn is_active() -> bool {
        RUN_IN_NEXT_LOOP.with(Cell::get)
    }
}

impl Default for RunInNextLoopScope {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RunInNextLoopScope {
    fn drop(&mut self) {
        RUN_IN_NEXT_LOOP.with(|cell| cell.set(self.previous));
    }
}

/// Owns the one-shot timer plus the task it will run. The `close` callback
/// frees it after libuv has released the handle.
struct TimerHolder {
    task: Option<Task>,
    /// Only exists so the timer memory is released with the holder.
    #[allow(dead_code)]
    timer: UvStorage,
}

// SAFETY: the holder is created on the loop thread, handed to libuv through
// `handle->data`, and only touched again by libuv callbacks on that thread.
unsafe impl Send for TimerHolder {}

/// Registers a one-shot timer on the loop thread. Must be called on the loop
/// thread (`uv_timer_init` is not thread safe).
fn start_timer_on_main_thread(task: Task, delay_ms: i32) {
    let Some(state) = STATE.get() else {
        return;
    };
    let timer = UvStorage::new(unsafe { uv_handle_size(UV_TIMER_T) });
    let handle = timer.as_ptr::<c_void>() as *mut uv_timer_t;
    // SAFETY: `handle` points to zeroed memory of the size libuv reported,
    // and `state.loop_` is a live loop owned by the ArkTS runtime.
    let ret = unsafe { uv_timer_init(state.loop_, handle) };
    if ret != 0 {
        kr_log_error!(
            "KRMainThread::StartTimerOnMainThread uv_timer_init failed, ret={ret}; drop task to avoid leak."
        );
        return;
    }
    let holder = Box::into_raw(Box::new(TimerHolder {
        task: Some(task),
        timer,
    }));
    // SAFETY: the timer is initialised and `holder` outlives the handle
    // (freed in `on_timer_closed`).
    unsafe {
        uv_handle_set_data(handle as *mut uv_handle_t, holder.cast::<c_void>());
        let ret = uv_timer_start(handle, Some(on_timer), delay_ms.max(0) as u64, 0);
        if ret != 0 {
            // The timer is attached to the loop but never started; close it so
            // the loop releases the handle, the close callback frees holder
            // and timer memory together.
            kr_log_error!(
                "KRMainThread::StartTimerOnMainThread uv_timer_start failed, ret={ret}; drop task to avoid leak."
            );
            uv_close(handle as *mut uv_handle_t, Some(on_timer_closed));
        }
    }
}

extern "C-unwind" fn on_timer(handle: *mut uv_timer_t) {
    // SAFETY: `data` was set by `start_timer_on_main_thread` to a live
    // `TimerHolder`; it is only freed from the close callback below.
    unsafe {
        let holder = uv_handle_get_data(handle as *mut uv_handle_t).cast::<TimerHolder>();
        if let Some(task) = (*holder).task.take() {
            // libuv callback boundary: no catch, exceptions propagate to the
            // Kotlin/Native hook.
            task();
        }
        uv_timer_stop(handle);
        uv_close(handle as *mut uv_handle_t, Some(on_timer_closed));
    }
}

extern "C-unwind" fn on_timer_closed(handle: *mut uv_handle_t) {
    // SAFETY: libuv calls the close callback exactly once, after the handle
    // is no longer referenced by the loop.
    unsafe {
        let holder = uv_handle_get_data(handle).cast::<TimerHolder>();
        drop(Box::from_raw(holder));
    }
}

extern "C-unwind" fn on_main_async(_handle: *mut uv_async_t) {
    let local = {
        let mut queue = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut *queue)
    };
    for pending in local {
        if pending.delay_ms <= 0 {
            // libuv callback boundary: no catch, exceptions propagate to the
            // Kotlin/Native hook.
            (pending.func)();
        } else {
            start_timer_on_main_thread(pending.func, pending.delay_ms);
        }
    }
}

/// Pushes the task and wakes the main loop. Callable from any thread.
fn enqueue_and_notify(task: Task, delay_ms: i32) {
    PENDING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push_back(PendingTask {
            func: task,
            delay_ms,
        });
    if let Some(state) = STATE.get() {
        // SAFETY: the async handle was initialised on the loop thread and
        // lives forever; `uv_async_send` is the one thread-safe libuv call.
        // A non-zero return only means the handle is closing, which cannot
        // happen (process lifetime); the C++ ignores it too.
        unsafe {
            uv_async_send(state.async_);
        }
    }
}

/// Binds the main-thread dispatcher to `loop`, owned by `loop_thread`.
///
/// Must be called on `loop_thread` (`uv_async_init` is not thread safe).
/// Idempotent: a second call is a no-op and keeps the first loop. Returns
/// the libuv error code when `uv_async_init` fails.
// `loop_` is never dereferenced here; it is handed to libuv, which requires
// it to be a live loop owned by the caller's runtime.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn init_with_loop(loop_: *mut uv_loop_t, loop_thread: ThreadId) -> Result<(), i32> {
    let _serialised = INIT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if STATE.get().is_some() {
        return Ok(());
    }
    let storage = Box::new(UvStorage::new(unsafe { uv_handle_size(UV_ASYNC_T) }));
    let handle = storage.as_ptr::<c_void>() as *mut uv_async_t;
    // SAFETY: `handle` points to zeroed memory of the size libuv reported,
    // and we run on the thread that owns `loop_`.
    let ret = unsafe { uv_async_init(loop_, handle, Some(on_main_async)) };
    if ret != 0 {
        kr_log_error!("KRMainThread::InitWithLoop uv_async_init failed, ret={ret}");
        return Err(ret);
    }
    // Do not keep the loop alive with this permanent handle.
    // SAFETY: `handle` is an initialised async handle.
    unsafe {
        uv_unref(handle as *mut uv_handle_t);
    }
    let leaked = Box::leak(storage);
    STATE
        .set(State {
            loop_,
            thread_id: loop_thread,
            async_: leaked.as_ptr::<c_void>() as *mut uv_async_t,
        })
        .ok();
    Ok(())
}

/// `KRMainThread::Export`: binds to the ArkTS main loop of `env`. Must be
/// called on the ArkTS main thread.
///
/// Returns [`napi_ok`] on success. On failure the previous (uninitialised)
/// state is kept so a later call can retry. On non-OHOS targets nothing is
/// linked against napi and an error status is returned.
#[cfg(target_env = "ohos")]
// `env` is only forwarded to napi; it is the caller's (napi module's) job to
// pass the env it was invoked with.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn export(env: napi_env) -> napi_status {
    let mut raw_loop: *mut kr_ffi::bindings::napi::uv_loop_s = null_mut();
    // SAFETY: `raw_loop` is a valid out-pointer.
    let status = unsafe { kr_ffi::napi::napi_get_uv_event_loop(env, &mut raw_loop) };
    let loop_: *mut uv_loop_t = raw_loop.cast();
    if status != napi_ok || loop_.is_null() {
        kr_log_error!("KRMainThread::Export napi_get_uv_event_loop failed, status={status}");
        return if status == napi_ok {
            NAPI_GENERIC_FAILURE
        } else {
            status
        };
    }
    match init_with_loop(loop_, thread::current().id()) {
        Ok(()) => napi_ok,
        Err(_) => NAPI_GENERIC_FAILURE,
    }
}

#[cfg(not(target_env = "ohos"))]
pub fn export(_env: napi_env) -> napi_status {
    NAPI_GENERIC_FAILURE
}

/// Whether the loop thread is known (`Export` / [`init_with_loop`] ran).
pub fn is_exported() -> bool {
    STATE.get().is_some()
}

/// Whether the calling thread is the loop thread recorded by
/// [`init_with_loop`]. Always `false` before initialisation.
pub fn is_current_on_main_thread() -> bool {
    STATE
        .get()
        .is_some_and(|state| state.thread_id == thread::current().id())
}

/// `KRMainThread::RunOnMainThread`.
///
/// - On the main thread with `delay_ms <= 0`: runs inline, unless a
///   [`RunInNextLoopScope`] is active, in which case it is queued for the
///   next loop iteration.
/// - On the main thread with `delay_ms > 0`: one-shot timer.
/// - On any other thread: queued and executed on the main thread via
///   `uv_async_send`; a positive delay then starts the timer there.
/// - Before initialisation: logs an error and runs inline on the caller
///   thread so the task is not lost.
pub fn run_on_main_thread(task: Task, delay_ms: i32) {
    let Some(state) = STATE.get() else {
        kr_log_error!("KRMainThread::RunOnMainThread before Export, fallback to inline run");
        task();
        return;
    };
    if state.thread_id == thread::current().id() {
        if delay_ms <= 0 {
            if RunInNextLoopScope::is_active() {
                enqueue_and_notify(task, 0);
                return;
            }
            task();
        } else {
            start_timer_on_main_thread(task, delay_ms);
        }
        return;
    }
    enqueue_and_notify(task, delay_ms);
}

/// `KRMainThread::RunOnMainThreadForNextLoop`: always goes through the async
/// queue, even on the main thread, so the task runs on a later loop
/// iteration. Before initialisation it runs inline like
/// [`run_on_main_thread`].
pub fn run_on_main_thread_for_next_loop(task: Task) {
    if STATE.get().is_none() {
        kr_log_error!(
            "KRMainThread::RunOnMainThreadForNextLoop before Export, fallback to inline run"
        );
        task();
        return;
    }
    enqueue_and_notify(task, 0);
}

#[cfg(test)]
mod tests {
    use std::os::raw::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use kr_ffi::uv::{uv_loop_init, uv_loop_size, uv_run, UvStorage, UV_RUN_DEFAULT};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    /// One libuv loop per process: the dispatcher state is global, so every
    /// test shares this thread. It is never stopped.
    fn fixture() {
        static READY: OnceLock<()> = OnceLock::new();
        READY.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let storage = UvStorage::new(unsafe { uv_loop_size() });
                let loop_ = storage.as_ptr::<c_void>() as *mut uv_loop_t;
                assert_eq!(unsafe { uv_loop_init(loop_) }, 0);
                std::mem::forget(storage);
                init_with_loop(loop_, thread::current().id()).expect("init_with_loop");
                tx.send(()).unwrap();
                // The loop needs one ref'd handle to stay alive; a repeating
                // noop timer does that. Stop is never requested.
                let keepalive = UvStorage::new(unsafe { uv_handle_size(UV_TIMER_T) });
                let timer = keepalive.as_ptr::<c_void>() as *mut uv_timer_t;
                assert_eq!(unsafe { uv_timer_init(loop_, timer) }, 0);
                assert_eq!(unsafe { uv_timer_start(timer, Some(noop_timer), 1, 1) }, 0);
                std::mem::forget(keepalive);
                unsafe { uv_run(loop_, UV_RUN_DEFAULT) };
            });
            rx.recv_timeout(WAIT).expect("loop thread started");
        });
    }

    extern "C-unwind" fn noop_timer(_handle: *mut uv_timer_t) {}

    fn recv<T>(rx: &mpsc::Receiver<T>) -> T {
        rx.recv_timeout(WAIT).expect("task ran within the deadline")
    }

    fn run_on_loop_thread(task: Task) {
        run_on_main_thread(task, 0);
    }

    #[test]
    fn zero_delay_from_other_thread_runs_on_loop_thread() {
        fixture();
        let (tx, rx) = mpsc::channel();
        run_on_main_thread(
            Box::new(move || {
                tx.send((thread::current().id(), is_current_on_main_thread()))
                    .unwrap()
            }),
            0,
        );
        let (id, on_main) = recv(&rx);
        assert!(on_main);
        assert_ne!(id, thread::current().id());
        assert!(!is_current_on_main_thread());
    }

    #[test]
    fn delayed_task_from_other_thread_waits_for_delay() {
        fixture();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        run_on_main_thread(Box::new(move || tx.send(Instant::now()).unwrap()), 120);
        let at = recv(&rx);
        // libuv compares timers against the loop time sampled at the start
        // of the iteration that creates the timer, which can precede the
        // enqueue by up to one iteration; allow 5 ms (the C++ behaves the same).
        assert!(at - started >= Duration::from_millis(120 - 5));
    }

    #[test]
    fn zero_delay_on_loop_thread_runs_inline_and_delayed_does_not() {
        fixture();
        let (tx, rx) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        run_on_loop_thread(Box::new(move || {
            assert!(is_current_on_main_thread());
            let inline = Arc::new(AtomicBool::new(false));
            let flag = inline.clone();
            run_on_main_thread(Box::new(move || flag.store(true, Ordering::SeqCst)), 0);
            assert!(inline.load(Ordering::SeqCst), "zero delay must run inline");

            let delayed = Arc::new(AtomicBool::new(false));
            let flag = delayed.clone();
            let tx2 = tx2.clone();
            let queued_at = Instant::now();
            run_on_main_thread(
                Box::new(move || {
                    flag.store(true, Ordering::SeqCst);
                    tx2.send(Instant::now()).unwrap();
                }),
                80,
            );
            assert!(!delayed.load(Ordering::SeqCst), "timer must not run inline");
            tx.send((queued_at, delayed)).unwrap();
        }));
        let (queued_at, delayed) = recv(&rx);
        assert!(!delayed.load(Ordering::SeqCst));
        let fired_at = recv(&rx2);
        // libuv compares timers against the loop time sampled at the start
        // of the iteration, which precedes `queued_at` by up to one
        // iteration; allow 5 ms for that (the C++ behaves the same).
        assert!(fired_at - queued_at >= Duration::from_millis(80 - 5));
    }

    #[test]
    fn next_loop_scope_defers_zero_delay_on_loop_thread() {
        fixture();
        let (tx, rx) = mpsc::channel();
        run_on_loop_thread(Box::new(move || {
            let ran = Arc::new(AtomicBool::new(false));
            let flag = ran.clone();
            let scope = RunInNextLoopScope::new();
            assert!(RunInNextLoopScope::is_active());
            run_on_main_thread(
                Box::new(move || {
                    assert!(is_current_on_main_thread());
                    flag.store(true, Ordering::SeqCst);
                }),
                0,
            );
            let ran_before_scope_exit = ran.load(Ordering::SeqCst);
            drop(scope);
            assert!(!RunInNextLoopScope::is_active());
            let ran_after_scope_exit = ran.load(Ordering::SeqCst);
            tx.send((ran_before_scope_exit, ran_after_scope_exit, ran))
                .unwrap();
        }));
        let (before, after, ran) = recv(&rx);
        assert!(!before && !after, "deferred task must outlive the scope");
        let deadline = Instant::now() + WAIT;
        while !ran.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            ran.load(Ordering::SeqCst),
            "deferred task runs on a later loop iteration"
        );
    }

    #[test]
    fn for_next_loop_never_runs_inline() {
        fixture();
        let (tx, rx) = mpsc::channel();
        run_on_loop_thread(Box::new(move || {
            let ran = Arc::new(AtomicBool::new(false));
            let flag = ran.clone();
            run_on_main_thread_for_next_loop(Box::new(move || {
                assert!(is_current_on_main_thread());
                flag.store(true, Ordering::SeqCst);
            }));
            let ran_inline = ran.load(Ordering::SeqCst);
            tx.send((ran_inline, ran)).unwrap();
        }));
        let (ran_inline, ran) = recv(&rx);
        assert!(!ran_inline);
        let deadline = Instant::now() + WAIT;
        while !ran.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(ran.load(Ordering::SeqCst));
    }

    #[test]
    fn nested_scopes_restore_previous_value() {
        assert!(!RunInNextLoopScope::is_active());
        let outer = RunInNextLoopScope::new();
        assert!(RunInNextLoopScope::is_active());
        let inner = RunInNextLoopScope::new();
        drop(inner);
        assert!(RunInNextLoopScope::is_active(), "outer scope still active");
        drop(outer);
        assert!(!RunInNextLoopScope::is_active());
    }
}
