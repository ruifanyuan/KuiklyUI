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

//! Port of `foundation/thread/KRDelayThread`: a priority queue of tasks keyed
//! by execution time, drained by one dispatcher thread.
//!
//! Tasks run on the dispatcher thread without `catch_unwind`, matching the
//! C++ policy of letting Kotlin/Native exceptions reach the K/N hook.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::task::Task;

struct ScheduledTask {
    exec_time: Instant,
    /// FIFO among tasks with the same `exec_time`.
    seq: u64,
    task: Task,
}

impl PartialEq for ScheduledTask {
    fn eq(&self, other: &Self) -> bool {
        self.exec_time == other.exec_time && self.seq == other.seq
    }
}

impl Eq for ScheduledTask {}

impl PartialOrd for ScheduledTask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledTask {
    fn cmp(&self, other: &Self) -> Ordering {
        // `BinaryHeap` is a max-heap: reverse so the earliest task is on top.
        other
            .exec_time
            .cmp(&self.exec_time)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

#[derive(Default)]
struct Queue {
    tasks: BinaryHeap<ScheduledTask>,
    stop: bool,
}

struct Inner {
    queue: Mutex<Queue>,
    cond: Condvar,
}

/// Single dispatcher thread executing tasks after their delay.
///
/// Dropping it stops the dispatcher (pending tasks are dropped, as in C++)
/// and joins the thread.
pub struct DelayThread {
    inner: Arc<Inner>,
    worker: Option<JoinHandle<()>>,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

impl DelayThread {
    /// Spawns the dispatcher thread.
    pub fn new() -> DelayThread {
        let inner = Arc::new(Inner {
            queue: Mutex::new(Queue::default()),
            cond: Condvar::new(),
        });
        let worker = {
            let inner = Arc::clone(&inner);
            std::thread::spawn(move || dispatch_loop(&inner))
        };
        DelayThread {
            inner,
            worker: Some(worker),
        }
    }

    /// Runs `task` on the dispatcher thread once `delay_ms` have elapsed.
    /// A negative delay is treated as zero.
    pub fn dispatch_async(&self, task: Task, delay_ms: i32) {
        let exec_time = Instant::now() + Duration::from_millis(delay_ms.max(0) as u64);
        let mut queue = self.inner.queue.lock().unwrap_or_else(|p| p.into_inner());
        queue.tasks.push(ScheduledTask {
            exec_time,
            seq: SEQ.fetch_add(1, AtomicOrdering::Relaxed),
            task,
        });
        drop(queue);
        self.inner.cond.notify_one();
    }
}

impl Default for DelayThread {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DelayThread {
    fn drop(&mut self) {
        {
            let mut queue = self.inner.queue.lock().unwrap_or_else(|p| p.into_inner());
            queue.stop = true;
        }
        self.inner.cond.notify_one();
        if let Some(worker) = self.worker.take() {
            // A panicking task kills the dispatcher; join then returns Err.
            let _ = worker.join();
        }
    }
}

fn dispatch_loop(inner: &Inner) {
    loop {
        let task = {
            let mut queue = inner.queue.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if queue.stop {
                    return;
                }
                let now = Instant::now();
                if let Some(top) = queue.tasks.peek() {
                    if now >= top.exec_time {
                        break queue.tasks.pop().map(|scheduled| scheduled.task);
                    }
                    // Re-check `stop` when the earliest task becomes due.
                    let wait = top.exec_time.saturating_duration_since(now);
                    queue = inner
                        .cond
                        .wait_timeout(queue, wait)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                } else {
                    queue = inner.cond.wait(queue).unwrap_or_else(|p| p.into_inner());
                }
            }
        };
        if let Some(task) = task {
            // No catch: exceptions propagate to the Kotlin/Native hook.
            task();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn tasks_run_in_execution_time_order() {
        let thread = DelayThread::new();
        let (tx, rx) = mpsc::channel();
        for (label, delay) in [("late", 150), ("soon", 40), ("now", 0)] {
            let tx = tx.clone();
            thread.dispatch_async(Box::new(move || tx.send(label).unwrap()), delay);
        }
        drop(tx);
        let started = Instant::now();
        let mut order = Vec::new();
        for _ in 0..3 {
            order.push(rx.recv_timeout(WAIT).expect("task ran within the deadline"));
        }
        assert_eq!(order, ["now", "soon", "late"]);
        assert!(started.elapsed() >= Duration::from_millis(150));
    }

    #[test]
    fn zero_delay_runs_immediately() {
        let thread = DelayThread::new();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        thread.dispatch_async(
            Box::new(move || {
                tx.send((Instant::now(), std::thread::current().id()))
                    .unwrap()
            }),
            0,
        );
        let (at, ran_on) = rx.recv_timeout(WAIT).expect("task ran within the deadline");
        assert!(at - started < Duration::from_millis(200));
        assert_ne!(
            ran_on,
            std::thread::current().id(),
            "task runs on the dispatcher"
        );
    }

    #[test]
    fn many_tasks_all_run() {
        let thread = DelayThread::new();
        let (tx, rx) = mpsc::channel();
        let total = 300;
        for i in 0..total {
            let tx = tx.clone();
            thread.dispatch_async(Box::new(move || tx.send(i).unwrap()), (i % 7) as i32);
        }
        drop(tx);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..total {
            seen.insert(rx.recv_timeout(WAIT).expect("task ran within the deadline"));
        }
        assert_eq!(seen.len(), total);
    }

    #[test]
    fn drop_discards_pending_tasks_and_joins() {
        let thread = DelayThread::new();
        let (tx, rx) = mpsc::channel();
        thread.dispatch_async(Box::new(move || tx.send(()).unwrap()), 60_000);
        let started = Instant::now();
        drop(thread);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "drop must not wait for the delay"
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "pending task must be dropped"
        );
    }
}
