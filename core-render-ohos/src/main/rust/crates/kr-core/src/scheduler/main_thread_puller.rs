//! Port of `scheduler/KRMainThreadTaskPuller.cpp`.
//!
//! While a continuous sync event (sync touchMove / sync scroll) is active
//! the context worker is parked and the queued context tasks are run by the
//! main thread in order, holding the context task lock. Each round runs at
//! most 2 ms, then returns to the ArkUI event loop and continues next round.
//! When the event ends the worker resumes on the same queue.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use kr_ffi::uv::uv_hrtime;
use kr_thread::main_thread;

use super::context_scheduler;
use super::input_first_gate::{gate, PullStop};

/// A main-thread round runs at most this long before going back to the
/// ArkUI event loop so input keeps flowing.
const MAX_ROUND_NS: u64 = 2_000_000;

static PARKED: AtomicBool = AtomicBool::new(false);
/// A round was posted and has not started yet (avoids duplicate posts).
static ROUND_POSTED: AtomicBool = AtomicBool::new(false);
static MAIN_PULL_TASKS: AtomicU32 = AtomicU32::new(0);

/// `OnSessionActiveChanged` (main thread): the first session appeared or
/// the last one ended.
pub fn on_session_active_changed(active: bool) {
    if active {
        if PARKED.swap(true, Ordering::SeqCst) {
            return;
        }
        // Park the worker and start draining its queue on the main thread.
        context_scheduler::set_context_thread_parked(true, Box::new(post_main_thread_round));
        post_main_thread_round();
    } else if PARKED.swap(false, Ordering::SeqCst) {
        // Resume the worker. A posted round that has not started yet simply
        // returns in run_main_thread_round.
        context_scheduler::set_context_thread_parked(false, Box::new(post_main_thread_round));
    }
}

/// `ExchangeMainPullTaskCount`: context tasks run by the main thread while
/// parked; reading resets the counter.
pub fn exchange_main_pull_task_count() -> u32 {
    MAIN_PULL_TASKS.swap(0, Ordering::Relaxed)
}

/// `PostMainThreadRound` (any thread; the worker calls it as the parked
/// notifier when tasks are pending).
pub fn post_main_thread_round() {
    if ROUND_POSTED.swap(true, Ordering::SeqCst) {
        return;
    }
    main_thread::run_on_main_thread_for_next_loop(Box::new(run_main_thread_round));
}

/// `RunMainThreadRound` (main thread).
fn run_main_thread_round() {
    ROUND_POSTED.store(false, Ordering::SeqCst);
    if !PARKED.load(Ordering::SeqCst) {
        return;
    }
    let gate = gate();
    // SAFETY: plain clock read.
    let round_end_ns = unsafe { uv_hrtime() } + MAX_ROUND_NS;
    loop {
        // The event ended: the worker handles what is left.
        if !PARKED.load(Ordering::SeqCst) {
            return;
        }
        // SAFETY: plain clock read.
        if unsafe { uv_hrtime() } >= round_end_ns {
            gate.record_pull_stop(PullStop::RoundTimeUp);
            post_main_thread_round();
            return;
        }
        // Queue empty: the worker notifies again when a task arrives while
        // parked. Lock busy: the worker is still finishing the task it
        // started before parking; it then puts the rest back at the queue
        // head and notifies. Neither case needs a retry here.
        if !context_scheduler::try_run_next_context_task_on_main_thread() {
            gate.record_pull_stop(PullStop::QueueEmptyOrBusy);
            return;
        }
        MAIN_PULL_TASKS.fetch_add(1, Ordering::Relaxed);
    }
}
