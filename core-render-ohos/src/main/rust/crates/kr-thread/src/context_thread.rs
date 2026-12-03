/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Port of `foundation/thread/KRThread`: a worker thread that owns a libuv
//! loop, plus the context task lock shared with external (main thread)
//! callers. See `docs/design/krthread-task-mutex.md` for the lock semantics;
//! every behaviour described there is preserved here.
//!
//! Thread model:
//! - `uv_loop_init`, `uv_run`, timer creation and the shutdown walk all run
//!   on the worker thread; `uv_async_send` is the only cross-thread wake-up.
//! - A task body runs while holding the task lock, either as part of a worker
//!   batch or "borrowed" by an external thread (`try_run_on_cur_thread`).
//! - Exception policy (same as the C++): task bodies run without
//!   `catch_unwind`; a Kotlin/Native exception unwinds through the
//!   `extern "C-unwind"` libuv callbacks to the K/N hook, and the RAII guards
//!   below restore `is_executing_task` / the owner on the way out.
//!
//! All raw libuv access lives in the private [`uv_glue`] module.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use kr_ffi::kr_log_error;
use kr_ffi::uv::UvStorage;

use crate::task::Task;

/// `kuikly::CustomStackSizeThread::kStackSize`: Kotlin/Native call chains on
/// the worker overflow HarmonyOS' default ~1 MB pthread stack.
const WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// `KRThread::kDirectRunFastFailWindow`.
pub const DIRECT_RUN_FAST_FAIL_WINDOW: Duration = Duration::from_micros(100_000);

/// `g_tasksStartedWhileParked`: tasks that still started after the parked
/// flag went up. Cleared at session start, read at session end.
static TASKS_STARTED_WHILE_PARKED: AtomicU32 = AtomicU32::new(0);

struct PendingTimer {
    func: Task,
    delay_ms: i32,
}

/// Both cross-thread queues, guarded by one mutex (`m_queueMutex`).
#[derive(Default)]
struct Queues {
    /// Immediate tasks (`delay_ms <= 0`), FIFO.
    pending: VecDeque<Task>,
    /// Timers requested off the loop thread; `on_async` starts them.
    pending_timers: VecDeque<PendingTimer>,
}

/// State shared between the owner ([`ContextThread`]) and the worker thread.
/// The worker holds an `Arc<Shared>` so the loop storage outlives
/// `uv_loop_close` even while the owner is being dropped.
struct Shared {
    name: String,
    worker_thread_id: OnceLock<ThreadId>,
    loop_: UvStorage,
    async_: UvStorage,
    /// The loop is initialised and the async handle registered.
    loop_ready: AtomicBool,
    stop: AtomicBool,
    queues: Mutex<Queues>,
    /// The context task lock: whoever holds it is the thread running a task
    /// body. Not recursive; same-thread reentry is short-circuited through
    /// `is_executing_task` + worker identity.
    task_mutex: Mutex<()>,
    /// A task body is executing (worker batch or external borrowed run).
    /// Only meaningful together with the thread identity checks.
    is_executing_task: AtomicBool,
    /// The worker is blocked waiting for the main thread (RAII guard).
    worker_awaiting_main_task: AtomicBool,
    /// External threads spinning for the task lock in `try_run_on_cur_thread`.
    external_waiters: AtomicI32,
    parked: AtomicBool,
    /// Repeatable callback, invoked on the worker whenever tasks are pending
    /// while parked. Set once before the first `set_parked(true)`.
    parked_task_notifier: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// External thread currently holding the task lock, if any.
    external_owner: Mutex<Option<ThreadId>>,
}

/// RAII: restores `is_executing_task` on unwind as well.
struct ExecutingFlagGuard<'a>(&'a AtomicBool);

impl<'a> ExecutingFlagGuard<'a> {
    fn new(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        ExecutingFlagGuard(flag)
    }
}

impl Drop for ExecutingFlagGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// `ExternalExecutionGuard`: marks the external holder of the task lock.
struct ExternalExecGuard<'a> {
    executing: &'a AtomicBool,
    owner: &'a Mutex<Option<ThreadId>>,
}

impl<'a> ExternalExecGuard<'a> {
    fn new(executing: &'a AtomicBool, owner: &'a Mutex<Option<ThreadId>>) -> Self {
        executing.store(true, Ordering::SeqCst);
        *owner.lock().unwrap_or_else(|p| p.into_inner()) = Some(thread::current().id());
        ExternalExecGuard { executing, owner }
    }
}

impl Drop for ExternalExecGuard<'_> {
    fn drop(&mut self) {
        *self.owner.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.executing.store(false, Ordering::SeqCst);
    }
}

/// `ExternalWaiterGuard`: counts this thread in `external_waiters` after the
/// first failed `try_lock`, and always subtracts it again.
struct ExternalWaiterGuard<'a> {
    counter: &'a AtomicI32,
    entered: bool,
}

impl<'a> ExternalWaiterGuard<'a> {
    fn new(counter: &'a AtomicI32) -> Self {
        ExternalWaiterGuard {
            counter,
            entered: false,
        }
    }

    fn enter(&mut self) {
        if !self.entered {
            self.counter.fetch_add(1, Ordering::AcqRel);
            self.entered = true;
        }
    }

    fn leave(&mut self) {
        if self.entered {
            self.counter.fetch_sub(1, Ordering::AcqRel);
            self.entered = false;
        }
    }
}

impl Drop for ExternalWaiterGuard<'_> {
    fn drop(&mut self) {
        self.leave();
    }
}

/// `KRThread::WorkerAwaitingMainTaskGuard`: raises `worker_awaiting_main_task`
/// on creation and lowers it on drop, so `try_run_on_cur_thread` callers yield
/// immediately while the worker is blocked on the main thread.
#[must_use = "the flag is only raised while the guard is alive"]
pub struct WorkerAwaitingMainTaskGuard<'a> {
    flag: &'a AtomicBool,
}

impl Drop for WorkerAwaitingMainTaskGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

/// Port of `KRThread`. Created through [`ContextThread::new`]; dropping the
/// last `Arc` stops the loop, closes every handle, closes the loop and joins
/// the worker, in that order (the C++ destructor order).
pub struct ContextThread {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl ContextThread {
    /// Starts the worker and waits until the loop and its async handle are
    /// ready, so an immediate `dispatch_async` cannot race the setup.
    ///
    /// Panics if the worker thread cannot be spawned (the C++ constructor
    /// throws `std::system_error` in that case). If libuv initialisation
    /// fails the object is still returned with the worker stopped; task
    /// submission then logs and drops, like the C++.
    #[must_use]
    pub fn new(name: &str) -> Arc<ContextThread> {
        let shared = Arc::new(Shared {
            name: name.to_string(),
            worker_thread_id: OnceLock::new(),
            loop_: uv_glue::loop_storage(),
            async_: uv_glue::async_storage(),
            loop_ready: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            queues: Mutex::new(Queues::default()),
            task_mutex: Mutex::new(()),
            is_executing_task: AtomicBool::new(false),
            worker_awaiting_main_task: AtomicBool::new(false),
            external_waiters: AtomicI32::new(0),
            parked: AtomicBool::new(false),
            parked_task_notifier: Mutex::new(None),
            external_owner: Mutex::new(None),
        });
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name(name.to_string())
            .stack_size(WORKER_STACK_SIZE)
            .spawn(move || worker_loop(worker_shared, ready_tx))
            .unwrap_or_else(|e| panic!("KRThread[{name}] failed to spawn worker thread: {e}"));
        if !ready_rx.recv().unwrap_or(false) {
            // Start-up failed: the worker has already exited or is exiting.
            shared.stop.store(true, Ordering::Release);
        }
        Arc::new(ContextThread {
            shared,
            worker: Some(worker),
        })
    }

    /// `KRThread::DispatchAsync`. Thread-safe. `delay_ms > 0` goes through a
    /// one-shot libuv timer created on the loop thread.
    pub fn dispatch_async(&self, task: Task, delay_ms: i32) {
        self.shared.dispatch_async(task, delay_ms);
    }

    /// `KRThread::DirectRunOnCurThread`: run inline when the task lock can be
    /// taken within [`DIRECT_RUN_FAST_FAIL_WINDOW`], otherwise degrade to
    /// `dispatch_async`. The task runs exactly once either way.
    pub fn direct_run_on_cur_thread(&self, task: Task) {
        let mut task = Some(task);
        let ran = self.try_run_on_cur_thread(DIRECT_RUN_FAST_FAIL_WINDOW, &mut || {
            if let Some(task) = task.take() {
                task();
            }
        });
        if !ran {
            kr_ffi::hilog::info("DispatchAsync when run DirectRunOnCurThread");
            if let Some(task) = task.take() {
                self.dispatch_async(task, 0);
            }
        }
    }

    /// `KRThread::TryRunOnCurThread`: run `task` inline on the caller when the
    /// task lock is obtained within `window`; otherwise do not run it and
    /// return `false`. Returns `false` without waiting when the caller already
    /// holds the lock, or when the worker is awaiting the main thread.
    pub fn try_run_on_cur_thread(&self, window: Duration, task: &mut dyn FnMut()) -> bool {
        self.shared.try_run_on_cur_thread(window, task)
    }

    /// `KRThread::IsTaskLockHeldByCurrentThread`.
    pub fn is_task_lock_held_by_current_thread(&self) -> bool {
        self.shared.is_task_lock_held_by_current_thread()
    }

    /// `KRThread::IsCurrentThreadWorkerThread`.
    pub fn is_current_thread_worker(&self) -> bool {
        self.shared.is_current_thread_worker()
    }

    /// `KRThread::IsWorkerAwaitingMainTask`.
    pub fn is_worker_awaiting_main_task(&self) -> bool {
        self.shared
            .worker_awaiting_main_task
            .load(Ordering::Acquire)
    }

    /// `KRThread::SetParked`. While parked the worker executes no tasks; a
    /// running batch stops after the current task and puts the rest back at
    /// the queue head. Unparking wakes the worker.
    pub fn set_parked(&self, parked: bool) {
        self.shared.set_parked(parked);
    }

    /// `KRThread::SetParkedTaskNotifier`. Set once, before the first
    /// `set_parked(true)`. Called on the worker thread every time tasks are
    /// pending while parked.
    pub fn set_parked_task_notifier(&self, notifier: Box<dyn Fn() + Send>) {
        *self
            .shared
            .parked_task_notifier
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(notifier);
    }

    /// `KRThread::TryRunNextPendingTaskOnCurThread`: must be called by a
    /// non-worker thread. Takes the lock once, pops the next immediate task
    /// and hands it to `run` while holding the lock. Returns `false` when the
    /// lock is held or the queue is empty.
    pub fn try_run_next_pending_task_on_cur_thread(&self, run: &mut dyn FnMut(Task)) -> bool {
        self.shared.try_run_next_pending_task_on_cur_thread(run)
    }

    /// `KRThread::ExchangeTasksStartedWhileParked` (process-global).
    pub fn exchange_tasks_started_while_parked() -> u32 {
        TASKS_STARTED_WHILE_PARKED.swap(0, Ordering::Relaxed)
    }

    /// `KRThread::WorkerAwaitingMainTaskGuard`.
    pub fn worker_awaiting_main_task_guard(&self) -> WorkerAwaitingMainTaskGuard<'_> {
        self.shared
            .worker_awaiting_main_task
            .store(true, Ordering::Release);
        WorkerAwaitingMainTaskGuard {
            flag: &self.shared.worker_awaiting_main_task,
        }
    }

    /// Flag setter for the C++ `WorkerAwaitingMainTaskGuard` (ctor / dtor
    /// halves live in C++).
    pub fn set_worker_awaiting_main_task(&self, value: bool) {
        self.shared.worker_awaiting_main_task.store(value, Ordering::Release);
    }

    /// Thread name given to [`ContextThread::new`].
    pub fn name(&self) -> &str {
        &self.shared.name
    }
}

impl Drop for ContextThread {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        if self.shared.loop_ready.load(Ordering::Acquire) {
            self.shared.stop.store(true, Ordering::Release);
            // Wake the loop so `on_async` takes the stop path, closes every
            // handle and lets `uv_run` return.
            uv_glue::async_send(&self.shared);
        }
        // On start-up failure the worker has already exited; nothing to stop.
        let _ = worker.join();
    }
}

/// `KRThread::WorkerLoop`.
fn worker_loop(shared: Arc<Shared>, ready_tx: mpsc::Sender<bool>) {
    let _ = shared.worker_thread_id.set(thread::current().id());
    let qos_ret = uv_glue::raise_thread_qos();
    if qos_ret != 0 {
        kr_log_error!(
            "KRThread[{}] OH_QoS_SetThreadQoS failed, err={}",
            shared.name,
            qos_ret
        );
    }

    let ret = uv_glue::loop_init(&shared);
    if ret != 0 {
        kr_log_error!("KRThread[{}] uv_loop_init failed: {}", shared.name, ret);
        shared.stop.store(true, Ordering::Release);
        let _ = ready_tx.send(false);
        return;
    }
    // Lets TimerCb find `self` through uv_loop_get_data, like the C++.
    uv_glue::loop_set_data(&shared);

    let ret = uv_glue::async_init(&shared);
    if ret != 0 {
        kr_log_error!("KRThread[{}] uv_async_init failed: {}", shared.name, ret);
        uv_glue::loop_close(&shared);
        shared.stop.store(true, Ordering::Release);
        let _ = ready_tx.send(false);
        return;
    }

    shared.loop_ready.store(true, Ordering::Release);
    let _ = ready_tx.send(true);

    // Same thread as uv_loop_init, as HarmonyOS libuv requires.
    uv_glue::run_loop(&shared);

    // Every handle should already be closed when uv_run returns; this is the
    // belt-and-braces close of the C++.
    let close_ret = uv_glue::loop_close(&shared);
    if close_ret != 0 {
        kr_log_error!("KRThread[{}] uv_loop_close ret={}", shared.name, close_ret);
    }
}

impl Shared {
    fn is_current_thread_worker(&self) -> bool {
        self.worker_thread_id.get() == Some(&thread::current().id())
    }

    fn is_task_lock_held_by_current_thread(&self) -> bool {
        *self
            .external_owner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            == Some(thread::current().id())
    }

    /// `try_lock` on the task lock. A poisoned lock counts as acquired: the
    /// flag/queue state it guards is restored by RAII on unwind, so the
    /// poison carries no information we can act on.
    fn try_task_lock(&self) -> Option<MutexGuard<'_, ()>> {
        match self.task_mutex.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn dispatch_async(&self, task: Task, delay_ms: i32) {
        if !self.loop_ready.load(Ordering::Acquire) {
            kr_log_error!("KRThread::DispatchAsync before loop ready, drop task");
            return;
        }
        if delay_ms > 0 {
            if self.is_current_thread_worker() {
                // On the loop thread the timer can be started directly.
                uv_glue::start_timer(self, task, delay_ms);
                return;
            }
            self.queue().pending_timers.push_back(PendingTimer {
                func: task,
                delay_ms,
            });
            uv_glue::async_send(self);
            return;
        }
        self.queue().pending.push_back(task);
        uv_glue::async_send(self);
    }

    fn set_parked(&self, parked: bool) {
        self.parked.store(parked, Ordering::Release);
        if !parked && self.loop_ready.load(Ordering::Acquire) {
            // Wake the worker so it resumes from the same queue.
            uv_glue::async_send(self);
        }
    }

    /// Worker thread only: when tasks are pending while parked, tell the main
    /// thread through the notifier so it can run them itself.
    fn notify_parked_if_pending(&self) {
        let has_pending = !self.queue().pending.is_empty();
        if !has_pending {
            return;
        }
        let notifier = self
            .parked_task_notifier
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(notifier) = notifier.as_ref() {
            // Called with no task lock held; the notifier may call back into
            // try_run_next_pending_task_on_cur_thread.
            notifier();
        }
    }

    /// Puts the unexecuted remainder of a batch back in front of the tasks
    /// enqueued meanwhile, preserving global order.
    fn push_front_batch(&self, local: &mut VecDeque<Task>) {
        let mut queues = self.queue();
        while let Some(task) = queues.pending.pop_front() {
            local.push_back(task);
        }
        std::mem::swap(&mut queues.pending, local);
    }

    /// `KRThread::OnAsync`, worker thread only.
    fn on_async(&self) {
        if self.stop.load(Ordering::Acquire) {
            // Stop path: no task is taken; close everything so uv_run exits.
            uv_glue::close_all_handles(self);
            return;
        }

        // Phase 1: start the timers requested off-thread. Only registers
        // handles, no task body runs, so the task lock is not needed.
        let timers = std::mem::take(&mut self.queue().pending_timers);
        for timer in timers {
            uv_glue::start_timer(self, timer.func, timer.delay_ms);
        }

        if self.parked.load(Ordering::Acquire) {
            self.notify_parked_if_pending();
            return;
        }

        // Phase 2: take the task lock first, then drain the immediate queue.
        // The other order would let the main thread run newer tasks while the
        // worker waits for the lock. A blocking lock cannot self-deadlock:
        // nested synchronous submission inside a task takes the reentry
        // fast path instead.
        let task_lock = self.task_mutex.lock().unwrap_or_else(|p| p.into_inner());
        let mut local = std::mem::take(&mut self.queue().pending);
        if local.is_empty() {
            return;
        }
        if self.parked.load(Ordering::Acquire) {
            // Parked while waiting for the lock: put the batch back untouched.
            self.push_front_batch(&mut local);
            drop(task_lock);
            self.notify_parked_if_pending();
            return;
        }

        let mut parked_after_yield = false;
        let mut yielded = false;
        {
            let _executing = ExecutingFlagGuard::new(&self.is_executing_task);
            while let Some(task) = local.pop_front() {
                if self.parked.load(Ordering::Acquire) {
                    TASKS_STARTED_WHILE_PARKED.fetch_add(1, Ordering::Relaxed);
                }
                // Task boundary: no catch, exceptions propagate to the
                // Kotlin/Native hook.
                task();

                // The main thread is waiting for the lock, or the worker is
                // being parked: put the remainder back at the queue head and
                // release the lock so the order survives.
                let parked = self.parked.load(Ordering::Acquire);
                let has_waiters = self.external_waiters.load(Ordering::Acquire) > 0;
                if !local.is_empty() && (parked || has_waiters) {
                    self.push_front_batch(&mut local);
                    parked_after_yield = parked;
                    yielded = true;
                    break;
                }
            }
        }
        drop(task_lock);
        if yielded {
            if parked_after_yield {
                self.notify_parked_if_pending();
                return;
            }
            // std::mutex does not promise who wins next; let the waiter
            // actually take the lock, then re-enter the loop and compete
            // again for whatever is left.
            while self.external_waiters.load(Ordering::Acquire) > 0 {
                thread::yield_now();
            }
            uv_glue::async_send(self);
        }
    }

    fn try_run_on_cur_thread(&self, window: Duration, task: &mut dyn FnMut()) -> bool {
        // This thread already holds the lock (e.g. inside a task it borrowed):
        // the mutex is not recursive, so decline without waiting.
        if self.is_task_lock_held_by_current_thread() {
            return false;
        }
        if self.is_executing_task.load(Ordering::SeqCst) && self.is_current_thread_worker() {
            // Nested synchronous submission from inside a worker task body:
            // the caller is the lock holder, run inline. No catch (see on_async).
            task();
            return true;
        }

        let start = Instant::now();
        let mut waiter = ExternalWaiterGuard::new(&self.external_waiters);
        // Fast-fail while the worker is blocked on the main thread: waiting
        // for its lock would only burn the window.
        while !self.worker_awaiting_main_task.load(Ordering::Acquire) {
            if let Some(_task_lock) = self.try_task_lock() {
                waiter.leave();
                let _exec = ExternalExecGuard::new(&self.is_executing_task, &self.external_owner);
                // Borrowed execution: no catch, exceptions propagate to the
                // Kotlin/Native hook; guards unwind cleanly.
                task();
                return true;
            }
            waiter.enter();
            if start.elapsed() > window {
                break;
            }
            thread::yield_now();
        }
        false
    }

    fn try_run_next_pending_task_on_cur_thread(&self, run: &mut dyn FnMut(Task)) -> bool {
        debug_assert!(
            !self.is_current_thread_worker(),
            "TryRunNextPendingTaskOnCurThread must be called by an external thread"
        );
        debug_assert!(
            !self.is_task_lock_held_by_current_thread(),
            "TryRunNextPendingTaskOnCurThread re-entered while holding the task mutex"
        );
        // A single attempt; the main thread never spins here.
        let Some(_task_lock) = self.try_task_lock() else {
            return false;
        };
        let task = self.queue().pending.pop_front();
        let Some(task) = task else {
            return false;
        };
        // Popped and executed under the task lock, same queue as the worker.
        let _exec = ExternalExecGuard::new(&self.is_executing_task, &self.external_owner);
        run(task);
        true
    }
}

/// Every raw libuv call in this file. The safe wrappers take `&Shared` and
/// document the invariant that makes the call sound; the callbacks recover
/// `&Shared` through the `data` pointers stored here.
///
/// Handle ownership mirrors the C++: `async_` is a field of `Shared` and is
/// never freed by a close callback; every timer is a leaked `Box<TimerHolder>`
/// freed exactly once in `timer_close_cb`.
mod uv_glue {
    use std::os::raw::c_void;

    use kr_ffi::kr_log_error;
    #[cfg(target_env = "ohos")]
    use kr_ffi::qos::{OH_QoS_SetThreadQoS, QOS_USER_INTERACTIVE};
    use kr_ffi::uv::{
        uv_async_init, uv_async_send, uv_async_t, uv_close, uv_handle_get_data, uv_handle_get_loop,
        uv_handle_set_data, uv_handle_size, uv_handle_t, uv_is_closing, uv_loop_close,
        uv_loop_get_data, uv_loop_init, uv_loop_set_data, uv_loop_size, uv_loop_t, uv_run, uv_stop,
        uv_timer_init, uv_timer_start, uv_timer_stop, uv_timer_t, uv_walk, UvStorage, UV_ASYNC_T,
        UV_RUN_DEFAULT, UV_TIMER_T,
    };

    use super::{Shared, Task};

    // SAFETY: `loop_` / `async_` are raw allocations that only the worker
    // thread touches, except `uv_async_send`, which libuv documents as the
    // one thread-safe entry point. `Shared` is kept alive by the owner and by
    // the worker's own `Arc` until after `uv_loop_close`, so the `&Shared`
    // pointers handed to libuv never dangle.
    unsafe impl Send for Shared {}
    // SAFETY: as above; every other field is a standard synchronisation
    // primitive and access to the uv handles goes through this module.
    unsafe impl Sync for Shared {}

    pub(super) fn loop_storage() -> UvStorage {
        // SAFETY: pure size query, no arguments.
        UvStorage::new(unsafe { uv_loop_size() })
    }

    pub(super) fn async_storage() -> UvStorage {
        // SAFETY: pure size query with a valid handle type constant.
        UvStorage::new(unsafe { uv_handle_size(UV_ASYNC_T) })
    }

    /// `OH_QoS_SetThreadQoS` acts on the calling thread; only linked on OHOS.
    #[cfg(target_env = "ohos")]
    pub(super) fn raise_thread_qos() -> i32 {
        // SAFETY: no pointers involved; the function only touches the
        // current thread's scheduling attributes.
        unsafe { OH_QoS_SetThreadQoS(QOS_USER_INTERACTIVE) }
    }

    #[cfg(not(target_env = "ohos"))]
    pub(super) fn raise_thread_qos() -> i32 {
        0
    }

    fn loop_ptr(s: &Shared) -> *mut uv_loop_t {
        s.loop_.as_ptr::<c_void>() as *mut uv_loop_t
    }

    fn async_ptr(s: &Shared) -> *mut uv_async_t {
        s.async_.as_ptr::<c_void>() as *mut uv_async_t
    }

    fn shared_ptr(s: &Shared) -> *mut c_void {
        (s as *const Shared).cast_mut().cast()
    }

    /// # Safety
    /// `ptr` must have been produced by `shared_ptr` for a `Shared` that is
    /// still alive (guaranteed by the module-level `Send`/`Sync` invariant).
    unsafe fn shared_from_ptr<'a>(ptr: *const c_void) -> Option<&'a Shared> {
        ptr.cast::<Shared>().as_ref()
    }

    pub(super) fn loop_init(s: &Shared) -> i32 {
        // SAFETY: `loop_` is zeroed storage of `uv_loop_size()` bytes owned by
        // `s`; called on the worker thread before any other uv call.
        unsafe { uv_loop_init(loop_ptr(s)) }
    }

    pub(super) fn loop_set_data(s: &Shared) {
        // SAFETY: `s` outlives the loop (see module invariant); the loop was
        // just initialised by `loop_init`.
        unsafe { uv_loop_set_data(loop_ptr(s), shared_ptr(s)) }
    }

    pub(super) fn async_init(s: &Shared) -> i32 {
        // SAFETY: loop initialised above; `async_` is zeroed storage of
        // `uv_handle_size(UV_ASYNC_T)` bytes; we are on the loop thread.
        unsafe {
            let ret = uv_async_init(loop_ptr(s), async_ptr(s), Some(async_cb));
            if ret == 0 {
                uv_handle_set_data(async_ptr(s).cast::<uv_handle_t>(), shared_ptr(s));
            }
            ret
        }
    }

    pub(super) fn run_loop(s: &Shared) -> i32 {
        // SAFETY: initialised loop, called on the thread that initialised it.
        unsafe { uv_run(loop_ptr(s), UV_RUN_DEFAULT) }
    }

    pub(super) fn loop_close(s: &Shared) -> i32 {
        // SAFETY: the loop has no live handles any more (every handle was
        // closed on the loop thread before this call).
        unsafe { uv_loop_close(loop_ptr(s)) }
    }

    pub(super) fn async_send(s: &Shared) {
        // SAFETY: `uv_async_send` is the only thread-safe libuv call. The
        // handle stays initialised until `async_close_cb`, which only runs
        // while the owner is being dropped, at which point no caller can
        // still hold an `Arc<ContextThread>`.
        unsafe {
            uv_async_send(async_ptr(s));
        }
    }

    /// A one-shot timer plus the task it will re-queue. Leaked into
    /// `handle->data`; freed in `timer_close_cb`.
    struct TimerHolder {
        task: Option<Task>,
        /// Only exists so the timer memory is released with the holder.
        #[allow(dead_code)]
        timer: UvStorage,
    }

    /// `KRThread::StartTimerInLoop`. Must run on the loop thread.
    pub(super) fn start_timer(s: &Shared, task: Task, delay_ms: i32) {
        // SAFETY: pure size query with a valid handle type constant.
        let timer = UvStorage::new(unsafe { uv_handle_size(UV_TIMER_T) });
        let handle = timer.as_ptr::<c_void>() as *mut uv_timer_t;
        let holder = Box::leak(Box::new(TimerHolder {
            task: Some(task),
            timer,
        }));
        // SAFETY: `handle` is zeroed storage of libuv's reported size and
        // the loop is initialised; we are on the loop thread.
        let ret = unsafe { uv_timer_init(loop_ptr(s), handle) };
        if ret != 0 {
            kr_log_error!("KRThread uv_timer_init failed: {}", ret);
            // SAFETY: `holder` was just leaked from a Box nobody else saw.
            unsafe { drop(Box::from_raw(holder)) };
            return;
        }
        // SAFETY: `handle` is an initialised timer and `holder` outlives it
        // (freed only in `timer_close_cb`).
        unsafe {
            uv_handle_set_data(
                handle.cast::<uv_handle_t>(),
                (holder as *mut TimerHolder).cast(),
            );
            let ret = uv_timer_start(handle, Some(timer_cb), delay_ms.max(0) as u64, 0);
            if ret != 0 {
                // The timer is attached to the loop but never started: close
                // it so the close callback frees holder and timer together.
                kr_log_error!(
                    "KRThread uv_timer_start failed: {}; drop task to avoid leak.",
                    ret
                );
                uv_close(handle.cast::<uv_handle_t>(), Some(timer_close_cb));
            }
        }
    }

    /// `KRThread::OnAsync` stop path: close every live handle on the loop so
    /// `uv_run` returns. Loop thread only.
    pub(super) fn close_all_handles(s: &Shared) {
        // SAFETY: walk runs on the loop thread; `arg` is `shared_ptr(s)`.
        unsafe { uv_walk(loop_ptr(s), Some(walk_cb), shared_ptr(s)) };
    }

    /// Pending timers are not distinguishable from the async handle by type
    /// in the kr-ffi subset (no `uv_handle_get_type`), so the async handle is
    /// recognised by address; the loop's handle set is exactly `async_` plus
    /// timers, so everything else is a timer.
    extern "C" fn walk_cb(handle: *mut uv_handle_t, arg: *mut c_void) {
        // SAFETY: `arg` is `shared_ptr(s)` for a live `Shared`.
        let s = unsafe { &*arg.cast::<Shared>() };
        // SAFETY: libuv passes a live handle of our loop.
        unsafe {
            if uv_is_closing(handle) != 0 {
                return;
            }
            if handle == async_ptr(s).cast::<uv_handle_t>() {
                uv_close(handle, Some(async_close_cb));
            } else {
                uv_timer_stop(handle.cast::<uv_timer_t>());
                uv_close(handle, Some(timer_close_cb));
            }
        }
    }

    /// `KRThread::AsyncCb` -> `on_async`.
    extern "C-unwind" fn async_cb(handle: *mut uv_async_t) {
        // SAFETY: `data` was set by `async_init` to `shared_ptr(s)`.
        let s = unsafe { shared_from_ptr(uv_handle_get_data(handle.cast::<uv_handle_t>())) };
        if let Some(s) = s {
            s.on_async();
        }
    }

    /// `KRThread::AsyncCloseCb`: once the async handle is gone, stop the loop.
    extern "C-unwind" fn async_close_cb(handle: *mut uv_handle_t) {
        // SAFETY: `data` was set by `async_init` to `shared_ptr(s)`.
        let s = unsafe { shared_from_ptr(uv_handle_get_data(handle)) };
        if let Some(s) = s {
            // SAFETY: loop thread, loop initialised.
            unsafe { uv_stop(loop_ptr(s)) };
        }
    }

    /// `KRThread::TimerCb`: re-queue the task as an immediate task (so it
    /// runs under the task lock through `on_async`) and dispose of the timer.
    extern "C-unwind" fn timer_cb(handle: *mut uv_timer_t) {
        // SAFETY: the timer was created by `start_timer` on this loop, whose
        // `data` is `shared_ptr(s)`.
        let s = unsafe {
            shared_from_ptr(uv_loop_get_data(uv_handle_get_loop(
                handle.cast::<uv_handle_t>(),
            )))
        };
        match s {
            Some(s) => {
                // SAFETY: `data` is the leaked `TimerHolder` from
                // `start_timer`, alive until `timer_close_cb`.
                let holder = unsafe {
                    &mut *uv_handle_get_data(handle.cast::<uv_handle_t>()).cast::<TimerHolder>()
                };
                if let Some(task) = holder.task.take() {
                    push_pending_and_wake(s, task);
                }
            }
            None => {
                // Only possible if the loop's data was corrupted; the task
                // is dropped with the holder in `timer_close_cb`, never run
                // outside the task lock.
                kr_log_error!(
                    "KRThread::TimerCb loop data is null, drop task; loop->data was corrupted or KRThread lifecycle broken."
                );
            }
        }
        // SAFETY: one-shot timer; stop then close on the loop thread.
        unsafe {
            uv_timer_stop(handle);
            uv_close(handle.cast::<uv_handle_t>(), Some(timer_close_cb));
        }
    }

    /// Timer expiry: the task goes to the immediate queue and the loop is
    /// woken so `on_async` runs it under the task lock.
    ///
    fn push_pending_and_wake(s: &Shared, task: Task) {
        s.queue().pending.push_back(task);
        async_send(s);
    }

    /// `KRThread::TimerCloseCb`: frees the per-timer allocation.
    extern "C-unwind" fn timer_close_cb(handle: *mut uv_handle_t) {
        // SAFETY: libuv invokes the close callback exactly once per handle,
        // after the handle is no longer referenced; `data` is the leaked
        // `TimerHolder` from `start_timer`.
        unsafe {
            let holder = uv_handle_get_data(handle).cast::<TimerHolder>();
            drop(Box::from_raw(holder));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::mpsc;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    fn recv<T>(rx: &mpsc::Receiver<T>) -> T {
        rx.recv_timeout(WAIT).expect("event within deadline")
    }

    fn wait_until(mut done: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + WAIT;
        while !done() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        done()
    }

    #[test]
    fn context_thread_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Arc<ContextThread>>();
    }

    #[test]
    fn async_tasks_run_on_worker_in_fifo_order() {
        let ctx = ContextThread::new("fifo");
        assert_eq!(ctx.name(), "fifo");
        let order = Arc::new(Mutex::new(Vec::new()));
        let on_worker = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        for i in 0..5 {
            let ctx_task = ctx.clone();
            let order = order.clone();
            let on_worker = on_worker.clone();
            let tx = tx.clone();
            ctx.dispatch_async(
                Box::new(move || {
                    on_worker
                        .lock()
                        .unwrap()
                        .push(ctx_task.is_current_thread_worker());
                    order.lock().unwrap().push(i);
                    tx.send(thread::current().id()).unwrap();
                }),
                0,
            );
        }
        let worker_id = recv(&rx);
        for _ in 0..4 {
            assert_eq!(
                recv(&rx),
                worker_id,
                "every task ran on the same worker thread"
            );
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3, 4]);
        assert!(on_worker.lock().unwrap().iter().all(|w| *w));
        assert_ne!(worker_id, thread::current().id());
        assert!(!ctx.is_current_thread_worker());
    }

    #[test]
    fn delayed_tasks_wait_for_their_delay_and_keep_order() {
        let ctx = ContextThread::new("delayed");
        let (tx, rx) = mpsc::channel::<(&'static str, Instant)>();
        let t0 = Instant::now();
        let schedule = |label: &'static str, delay: i32| {
            let tx = tx.clone();
            ctx.dispatch_async(
                Box::new(move || tx.send((label, Instant::now())).unwrap()),
                delay,
            );
        };
        schedule("a", 80);
        schedule("b", 120);
        // A timer requested from the worker itself takes the direct path.
        let ctx_in = ctx.clone();
        let tx_in = tx.clone();
        ctx.dispatch_async(
            Box::new(move || {
                tx_in.send(("c-queued", Instant::now())).unwrap();
                ctx_in.dispatch_async(
                    Box::new(move || tx_in.send(("c", Instant::now())).unwrap()),
                    40,
                );
            }),
            0,
        );
        let c_queued = recv(&rx).1;
        let mut fired: Vec<_> = (0..3).map(|_| recv(&rx)).collect();
        fired.sort_by_key(|(label, _)| *label);
        assert_eq!(
            fired.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        for (label, at) in fired {
            let enqueued = if label == "c" { c_queued } else { t0 };
            let delay = match label {
                "a" => 80,
                "b" => 120,
                _ => 40,
            };
            // libuv samples the loop time at the start of the iteration that
            // creates the timer; allow 5 ms like the main-thread tests.
            assert!(
                at - enqueued >= Duration::from_millis(delay - 5),
                "{label} fired early"
            );
        }
    }

    #[test]
    fn direct_run_from_external_thread_runs_inline_when_idle() {
        let ctx = ContextThread::new("direct");
        let (tx, rx) = mpsc::channel();
        let ctx_in = ctx.clone();
        ctx.direct_run_on_cur_thread(Box::new(move || {
            tx.send((
                ctx_in.is_task_lock_held_by_current_thread(),
                ctx_in.is_current_thread_worker(),
                thread::current().id(),
            ))
            .unwrap();
        }));
        let (held, on_worker, tid) = rx.try_recv().expect("ran inline before return");
        assert!(held);
        assert!(!on_worker);
        assert_eq!(tid, thread::current().id());
        assert!(!ctx.is_task_lock_held_by_current_thread());
    }

    #[test]
    fn try_run_fails_while_worker_holds_the_task_lock() {
        let ctx = ContextThread::new("busy");
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        ctx.dispatch_async(
            Box::new(move || {
                started_tx.send(()).unwrap();
                thread::sleep(Duration::from_millis(300));
                done_tx.send(()).unwrap();
            }),
            0,
        );
        recv(&started_rx);

        let ran = Arc::new(AtomicBool::new(false));
        let ran_in = ran.clone();
        let started = Instant::now();
        let ok = ctx.try_run_on_cur_thread(Duration::from_millis(20), &mut || {
            ran_in.store(true, Ordering::SeqCst);
        });
        let elapsed = started.elapsed();
        assert!(!ok);
        assert!(!ran.load(Ordering::SeqCst));
        assert!(elapsed >= Duration::from_millis(20));
        assert!(elapsed < Duration::from_millis(250), "waited {elapsed:?}");
        assert!(!ctx.is_task_lock_held_by_current_thread());
        assert!(
            !ctx.try_run_next_pending_task_on_cur_thread(&mut |_task: Task| {
                panic!("must not take a task while the worker holds the lock")
            })
        );
        recv(&done_rx);
    }

    #[test]
    fn direct_run_degrades_to_async_when_worker_stays_busy() {
        let ctx = ContextThread::new("degrade");
        let (busy_tx, busy_rx) = mpsc::channel();
        let (ran_tx, ran_rx) = mpsc::channel();
        ctx.dispatch_async(
            Box::new(move || {
                busy_tx.send(()).unwrap();
                thread::sleep(Duration::from_millis(400));
            }),
            0,
        );
        recv(&busy_rx);
        let ctx_in = ctx.clone();
        let started = Instant::now();
        ctx.direct_run_on_cur_thread(Box::new(move || {
            ran_tx
                .send((ctx_in.is_current_thread_worker(), thread::current().id()))
                .unwrap();
        }));
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(100));
        assert!(elapsed < Duration::from_millis(350), "waited {elapsed:?}");
        let (on_worker, tid) = recv(&ran_rx);
        assert!(on_worker);
        assert_ne!(tid, thread::current().id());
    }

    #[test]
    fn worker_releases_the_lock_for_a_waiter_after_the_current_task() {
        let ctx = ContextThread::new("waiter");
        let (tx, rx) = mpsc::channel::<&'static str>();
        // Enqueue A and B from a worker task so both land in the same batch.
        let ctx_in = ctx.clone();
        let tx_a = tx.clone();
        let tx_b = tx.clone();
        ctx.dispatch_async(
            Box::new(move || {
                ctx_in.dispatch_async(
                    Box::new(move || {
                        tx_a.send("A-start").unwrap();
                        thread::sleep(Duration::from_millis(150));
                        tx_a.send("A-end").unwrap();
                    }),
                    0,
                );
                ctx_in.dispatch_async(Box::new(move || tx_b.send("B").unwrap()), 0);
            }),
            0,
        );
        assert_eq!(recv(&rx), "A-start");
        let started = Instant::now();
        let tx_ext = tx.clone();
        let ok = ctx.try_run_on_cur_thread(Duration::from_secs(2), &mut || {
            tx_ext.send("external").unwrap();
        });
        assert!(ok);
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(recv(&rx), "A-end");
        assert_eq!(recv(&rx), "external");
        assert_eq!(recv(&rx), "B");
    }

    #[test]
    fn parked_thread_defers_tasks_until_unparked() {
        let ctx = ContextThread::new("parked");
        ContextThread::exchange_tasks_started_while_parked();
        let (tx, rx) = mpsc::channel();
        let notifications = Arc::new(AtomicUsize::new(0));
        let ctx_in = ctx.clone();
        let count = notifications.clone();
        ctx.set_parked_task_notifier(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            assert!(ctx_in.is_current_thread_worker());
            tx.send(()).unwrap();
        }));
        ctx.set_parked(true);
        let ran = Arc::new(AtomicBool::new(false));
        let ran_in = ran.clone();
        ctx.dispatch_async(
            Box::new(move || {
                ran_in.store(true, Ordering::SeqCst);
            }),
            0,
        );
        recv(&rx);
        thread::sleep(Duration::from_millis(100));
        assert!(
            !ran.load(Ordering::SeqCst),
            "task must not run while parked"
        );
        assert_eq!(ContextThread::exchange_tasks_started_while_parked(), 0);

        ctx.set_parked(false);
        assert!(wait_until(|| ran.load(Ordering::SeqCst)));
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn running_batch_stops_after_the_current_task_once_parked() {
        let ctx = ContextThread::new("parked-batch");
        let (tx, rx) = mpsc::channel::<&'static str>();
        let ctx_in = ctx.clone();
        let tx_a = tx.clone();
        let tx_b = tx.clone();
        ctx.dispatch_async(
            Box::new(move || {
                ctx_in.set_parked(true);
                tx_a.send("A").unwrap();
            }),
            0,
        );
        ctx.dispatch_async(Box::new(move || tx_b.send("B").unwrap()), 0);
        assert_eq!(recv(&rx), "A");
        thread::sleep(Duration::from_millis(50));
        assert!(rx.try_recv().is_err(), "B must wait while parked");
        ctx.set_parked(false);
        assert_eq!(recv(&rx), "B");
    }

    #[test]
    fn try_run_next_pending_task_runs_on_caller_while_parked() {
        let ctx = ContextThread::new("next");
        ctx.set_parked(true);
        let (tx, rx) = mpsc::channel::<(&'static str, ThreadId)>();
        let enqueue = |label: &'static str| {
            let tx = tx.clone();
            ctx.dispatch_async(
                Box::new(move || tx.send((label, thread::current().id())).unwrap()),
                0,
            );
        };
        assert!(!ctx.try_run_next_pending_task_on_cur_thread(&mut |_task: Task| {}));
        enqueue("task1");
        enqueue("task2");
        thread::sleep(Duration::from_millis(30));

        let ctx_in = ctx.clone();
        let ok = ctx.try_run_next_pending_task_on_cur_thread(&mut |task| {
            assert!(ctx_in.is_task_lock_held_by_current_thread());
            assert!(!ctx_in.is_current_thread_worker());
            let mut reentered = false;
            assert!(!ctx_in.try_run_on_cur_thread(Duration::ZERO, &mut || reentered = true));
            assert!(!reentered, "reentry must not run the task");
            task();
        });
        assert!(ok);
        let (label, tid) = recv(&rx);
        assert_eq!(label, "task1");
        assert_eq!(tid, thread::current().id());

        assert!(ctx.try_run_next_pending_task_on_cur_thread(&mut |task| task()));
        assert_eq!(recv(&rx).0, "task2");
        assert!(!ctx.try_run_next_pending_task_on_cur_thread(&mut |_task: Task| {}));
        assert!(rx.try_recv().is_err());

        // Unparked: the worker resumes from the same queue.
        ctx.set_parked(false);
        enqueue("task3");
        let (label, tid) = recv(&rx);
        assert_eq!(label, "task3");
        assert_ne!(tid, thread::current().id());
    }

    #[test]
    fn drop_with_pending_timers_closes_the_loop_and_joins_quickly() {
        let ctx = ContextThread::new("drop");
        let delayed_ran = Arc::new(AtomicBool::new(false));
        let immediate_ran = Arc::new(AtomicBool::new(false));
        for delay in [10_000, 20_000, 0] {
            let flag = if delay > 0 {
                &delayed_ran
            } else {
                &immediate_ran
            };
            let flag = Arc::clone(flag);
            ctx.dispatch_async(
                Box::new(move || {
                    flag.store(true, Ordering::SeqCst);
                }),
                delay,
            );
        }
        assert!(wait_until(|| immediate_ran.load(Ordering::SeqCst)));
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let started = Instant::now();
            drop(ctx);
            tx.send(started.elapsed()).unwrap();
        });
        let elapsed = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("drop joined the worker within 2 s");
        assert!(!delayed_ran.load(Ordering::SeqCst));
        assert!(elapsed < Duration::from_secs(2));
    }

    #[test]
    fn worker_task_can_reenter_synchronously() {
        let ctx = ContextThread::new("reenter");
        let (tx, rx) = mpsc::channel();
        let ctx_in = ctx.clone();
        ctx.dispatch_async(
            Box::new(move || {
                let ctx = ctx_in;
                let order = Arc::new(Mutex::new(Vec::new()));
                order.lock().unwrap().push("outer");
                let direct_ran = Arc::new(AtomicBool::new(false));
                let direct_ran_in = direct_ran.clone();
                let order_in = order.clone();
                ctx.direct_run_on_cur_thread(Box::new(move || {
                    order_in.lock().unwrap().push("direct");
                    direct_ran_in.store(true, Ordering::SeqCst);
                }));
                assert!(
                    direct_ran.load(Ordering::SeqCst),
                    "direct run must be inline"
                );
                let order_in = order.clone();
                let ok = ctx.try_run_on_cur_thread(Duration::ZERO, &mut || {
                    order_in.lock().unwrap().push("try");
                });
                assert!(ok);
                assert_eq!(*order.lock().unwrap(), vec!["outer", "direct", "try"]);
                assert!(!ctx.is_task_lock_held_by_current_thread());
                tx.send(()).unwrap();
            }),
            0,
        );
        recv(&rx);
    }

    #[test]
    fn worker_awaiting_main_task_guard_makes_try_run_yield_at_once() {
        let ctx = ContextThread::new("awaiting");
        let (up_tx, up_rx) = mpsc::channel();
        let (down_tx, down_rx) = mpsc::channel();
        let ctx_in = ctx.clone();
        ctx.dispatch_async(
            Box::new(move || {
                let _guard = ctx_in.worker_awaiting_main_task_guard();
                up_tx.send(()).unwrap();
                let _ = down_rx.recv_timeout(WAIT);
            }),
            0,
        );
        recv(&up_rx);
        assert!(ctx.is_worker_awaiting_main_task());

        let started = Instant::now();
        let ok = ctx.try_run_on_cur_thread(Duration::from_secs(1), &mut || {
            panic!("must fast-fail while the worker awaits the main thread")
        });
        let elapsed = started.elapsed();
        assert!(!ok);
        assert!(elapsed < Duration::from_millis(100), "waited {elapsed:?}");

        down_tx.send(()).unwrap();
        assert!(wait_until(|| !ctx.is_worker_awaiting_main_task()));
        // Flag cleared: the lock is free, so a direct run succeeds inline.
        assert!(ctx.try_run_on_cur_thread(Duration::ZERO, &mut || {}));
    }
}
