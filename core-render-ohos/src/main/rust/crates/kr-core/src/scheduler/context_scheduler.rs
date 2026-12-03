//! Port of `scheduler/KRContextScheduler.cpp`.
//!
//! Multi-threaded mode (default): Kotlin logic runs on the `kuikly` context
//! worker; the main thread may borrow the context task lock to run context
//! tasks inline. Single-threaded mode: everything runs on the main thread.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, ThreadId};
use std::time::Duration;

use kr_thread::context_thread::{ContextThread, DIRECT_RUN_FAST_FAIL_WINDOW};
use kr_thread::main_thread::{self, RunInNextLoopScope};
use kr_thread::task::Task;

use crate::context::{sync_main_task_warn_timeout_ms, MAIN_THREAD_CONTEXT_GUARD};

/// `KRContextScheduler::ThreadingMode`.
pub const MULTI_THREAD: i32 = 0;
pub const SINGLE_THREAD: i32 = 1;

static THREADING_MODE: AtomicI32 = AtomicI32::new(MULTI_THREAD);

enum Scheduler {
    Multi {
        thread: Arc<ContextThread>,
    },
    Single {
        main_thread_id: Mutex<Option<ThreadId>>,
    },
}

static INSTANCE: OnceLock<Scheduler> = OnceLock::new();

/// `SetThreadingMode`: only effective before the first scheduler use.
pub fn set_threading_mode(mode: i32) {
    THREADING_MODE.store(mode, Ordering::SeqCst);
}

fn instance() -> &'static Scheduler {
    INSTANCE.get_or_init(|| {
        let multi = THREADING_MODE.load(Ordering::SeqCst) == MULTI_THREAD;
        kr_ffi::hilog::info(&format!(
            "KRContextScheduler created threadingMode={}",
            if multi { "multi" } else { "single" }
        ));
        if multi {
            Scheduler::Multi {
                thread: ContextThread::new("kuikly"),
            }
        } else {
            Scheduler::Single {
                main_thread_id: Mutex::new(None),
            }
        }
    })
}

/// While a context task runs on the main thread, `is_current_on_context_thread`
/// treats the main thread as the context thread (shared by the
/// `DirectRunOnMainThread(sync)` and `ScheduleTaskOnMainThread(sync)` paths).
/// `Drop` restores the previous owner, also while a foreign exception
/// unwinds, so the global state is never left polluted.
pub struct MainThreadContextGuard {
    previous: Option<ThreadId>,
}

impl MainThreadContextGuard {
    fn new() -> MainThreadContextGuard {
        let previous = MAIN_THREAD_CONTEXT_GUARD
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace(thread::current().id());
        MainThreadContextGuard { previous }
    }
}

impl Drop for MainThreadContextGuard {
    fn drop(&mut self) {
        *MAIN_THREAD_CONTEXT_GUARD
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = self.previous;
    }
}

/// `ScheduleTask`: run `task` asynchronously on the context thread.
pub fn schedule_task(delay_ms: i32, task: Option<Task>) {
    let Some(task) = task else { return };
    match instance() {
        Scheduler::Multi { thread } => thread.dispatch_async(task, delay_ms),
        // Asynchronous by contract: delay 0 must not run on the caller's stack
        // (callers may hold locks, e.g. KRUIScheduler::AddTaskToMainQueueWithTask).
        Scheduler::Single { .. } => {
            if delay_ms > 0 {
                main_thread::run_on_main_thread(task, delay_ms);
            } else {
                main_thread::run_on_main_thread_for_next_loop(task);
            }
        }
    }
}

/// `ScheduleTaskOnMainThread` (main or context thread only).
///
/// `sync` on the context worker waits for the main thread (see the comment in
/// the body for the exception policy); `sync` on the main thread runs inline.
pub fn schedule_task_on_main_thread(sync: bool, task: Option<Task>) {
    let Some(task) = task else { return };
    match instance() {
        Scheduler::Multi { thread } => {
            let on_worker = thread.is_current_thread_worker();
            let on_main = main_thread::is_current_on_main_thread();
            if sync {
                if on_main {
                    // Really on the main thread: the caller wants the result
                    // now, even while holding the context task lock.
                    task();
                    return;
                }
                if on_worker {
                    schedule_sync_from_worker(thread, task);
                    return;
                }
                // Neither main nor worker: a contract violation, exposed at
                // the first scene instead of hiding behind the slow path.
                unexpected_thread("ScheduleTaskOnMainThread(sync)");
            }
            if on_main || on_worker {
                // On the main thread this keeps the inline semantics; when the
                // main thread holds the context task lock, RunOnMainThread
                // moves the task to the next loop iteration.
                main_thread::run_on_main_thread(task, 0);
                return;
            }
            unexpected_thread("ScheduleTaskOnMainThread(async)");
        }
        Scheduler::Single { .. } => {
            if sync {
                task();
            } else {
                main_thread::run_on_main_thread(task, 0);
            }
        }
    }
}

/// Worker -> main thread synchronous call with the shared warn timeout.
fn schedule_sync_from_worker(thread: &ContextThread, task: Task) {
    // RAII flag: during the wait DirectRunOnCurThread degrades to async
    // immediately instead of yield-spinning 100 ms.
    let _guard = thread.worker_awaiting_main_task_guard();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    main_thread::run_on_main_thread(
        Box::new(move || {
            let _ctx_guard = MainThreadContextGuard::new();
            task();
            // A Rust panic or Kotlin exception unwinding out of `task` drops
            // `done_tx`; the worker observes the disconnect instead of hanging.
            // The exception itself cannot be moved between threads without
            // catch_unwind (forbidden on task paths), so it keeps unwinding on
            // the main thread.
            let _ = done_tx.send(());
        }),
        0,
    );
    let timeout = Duration::from_millis(sync_main_task_warn_timeout_ms().max(1) as u64);
    match done_rx.recv_timeout(timeout) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => {
            // Same fail-fast as every other path: abort with file:line
            // context so the core dump keeps the caller's stack (no business
            // code could catch this).
            kr_ffi::hilog::error(&format!(
                "ScheduleTaskOnMainThread(sync, worker) wait timeout (>{}ms), \
                 possible main<->worker deadlock; aborting to preserve crash context",
                timeout.as_millis()
            ));
            std::process::abort();
        }
        Err(RecvTimeoutError::Disconnected) => {
            kr_ffi::hilog::error("ScheduleTaskOnMainThread(sync, worker) main-thread task unwound");
        }
    }
}

fn unexpected_thread(api: &str) -> ! {
    kr_ffi::hilog::error(&format!(
        "{api} called from unexpected thread (neither main nor kuikly worker); \
         aborting to expose caller bug"
    ));
    std::process::abort()
}

/// `DirectRunOnMainThread`: run inline on the caller when the context task
/// lock is free within the fast-fail window, otherwise queue to the worker.
pub fn direct_run_on_main_thread(sync: bool, task: Option<Task>) {
    let Some(task) = task else { return };
    match instance() {
        Scheduler::Multi { thread } => {
            if sync {
                thread.direct_run_on_cur_thread(Box::new(move || {
                    let _ctx_guard = MainThreadContextGuard::new();
                    task();
                }));
            } else {
                thread.dispatch_async(task, 0);
            }
        }
        Scheduler::Single { main_thread_id } => {
            *main_thread_id.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(thread::current().id());
            if sync {
                task();
            } else {
                main_thread::run_on_main_thread(task, 0);
            }
        }
    }
}

/// `TryDirectRunOnMainThread`: run `task` inline and return `true` when the
/// context task lock is obtained within `window`; otherwise do nothing and
/// return `false`.
pub fn try_direct_run_on_main_thread(window: Duration, task: &mut dyn FnMut()) -> bool {
    match instance() {
        Scheduler::Multi { thread } => {
            thread.try_run_on_cur_thread(window, &mut || {
                let _ctx_guard = MainThreadContextGuard::new();
                // The synchronous UI commit waits on
                // m_main_thread_task_wait_to_sync_block_, which runs after
                // this function returns and the lock is released. Only the
                // delay-0 RunOnMainThread calls move to the next loop, so no
                // UI is done while holding m_taskMutex.
                let _next_loop = RunInNextLoopScope::new();
                task();
            })
        }
        Scheduler::Single { main_thread_id } => {
            *main_thread_id.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(thread::current().id());
            task();
            true
        }
    }
}

/// `IsContextTaskLockHeldByCurrentThread`; always `false` in single mode.
pub fn is_context_task_lock_held_by_current_thread() -> bool {
    match instance() {
        Scheduler::Multi { thread } => thread.is_task_lock_held_by_current_thread(),
        Scheduler::Single { .. } => false,
    }
}

/// `TryRunNextContextTaskOnMainThread`: on the main thread, hold the context
/// task lock and run the next queued context task. Returns `false` when the
/// queue is empty or the lock is not immediately available.
pub fn try_run_next_context_task_on_main_thread() -> bool {
    match instance() {
        Scheduler::Multi { thread } => {
            thread.try_run_next_pending_task_on_cur_thread(&mut |task| {
                // Like TryDirectRunOnMainThread: once the lock is held the main
                // thread counts as the context thread.
                let _ctx_guard = MainThreadContextGuard::new();
                let _next_loop = RunInNextLoopScope::new();
                task();
            })
        }
        // Single mode already runs context tasks on the main loop.
        Scheduler::Single { .. } => false,
    }
}

static NOTIFIER_INSTALLED: AtomicBool = AtomicBool::new(false);

/// `SetContextThreadParked`: pause / resume the context worker. While parked
/// with pending tasks the worker invokes `notifier` (installed once).
pub fn set_context_thread_parked(parked: bool, notifier: Box<dyn Fn() + Send>) {
    if let Scheduler::Multi { thread } = instance() {
        // The notifier is read on the worker; install it only once, before
        // the first pause, to avoid a concurrent read/write.
        if parked && !NOTIFIER_INSTALLED.swap(true, Ordering::SeqCst) {
            thread.set_parked_task_notifier(notifier);
        }
        thread.set_parked(parked);
    }
}

/// `IsCurrentOnContextThread`.
pub fn is_current_on_context_thread() -> bool {
    match instance() {
        Scheduler::Multi { thread } => {
            let guard = MAIN_THREAD_CONTEXT_GUARD
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(id) = *guard {
                return thread::current().id() == id;
            }
            drop(guard);
            thread.is_current_thread_worker()
        }
        Scheduler::Single { main_thread_id } => {
            *main_thread_id.lock().unwrap_or_else(|p| p.into_inner())
                == Some(thread::current().id())
        }
    }
}

/// `DIRECT_RUN_FAST_FAIL_WINDOW` for callers that pass a window.
pub fn direct_run_fast_fail_window() -> Duration {
    DIRECT_RUN_FAST_FAIL_WINDOW
}
