//! Port of `scheduler/KRUIScheduler.cpp`: batches context-thread UI tasks
//! and runs them on the main thread, either synchronously (blocking the
//! context thread until the UI commit finished) or asynchronously.

use std::sync::{Arc, Mutex, Weak};

use kr_thread::main_thread;
use kr_thread::task::Task;

use super::context_scheduler;

/// `KRRenderUISchedulerDelegate`: called before the UI tasks run.
pub trait UiSchedulerDelegate: Send + Sync {
    /// `WillPerformUITasksWithScheduler` (runs on the context thread).
    fn will_perform_ui_tasks_with_scheduler(&self);
}

type SyncBlock = Box<dyn FnOnce(bool) + Send>;

struct State {
    destroyed: bool,
    need_sync_main_queue_tasks_block: Option<SyncBlock>,
    performing_main_queue_task: bool,
    main_thread_tasks_on_context_queue: Vec<Task>,
    main_thread_tasks: Vec<Task>,
    view_did_load_main_thread_tasks: Vec<Task>,
    did_end_main_thread_tasks: Vec<Task>,
    main_thread_task_wait_to_sync_block: Option<Task>,
    view_did_load: bool,
}

/// `KRUIScheduler`.
pub struct UiScheduler {
    state: Mutex<State>,
    delegate: Mutex<Option<Weak<dyn UiSchedulerDelegate>>>,
}

impl UiScheduler {
    /// `KRUIScheduler(delegate)`.
    pub fn new(delegate: Option<Weak<dyn UiSchedulerDelegate>>) -> Arc<UiScheduler> {
        Arc::new(UiScheduler {
            state: Mutex::new(State {
                destroyed: false,
                need_sync_main_queue_tasks_block: None,
                performing_main_queue_task: false,
                main_thread_tasks_on_context_queue: Vec::new(),
                main_thread_tasks: Vec::new(),
                view_did_load_main_thread_tasks: Vec::new(),
                did_end_main_thread_tasks: Vec::new(),
                main_thread_task_wait_to_sync_block: None,
                view_did_load: false,
            }),
            delegate: Mutex::new(delegate),
        })
    }

    /// `ResetDelegate`.
    pub fn reset_delegate(&self) {
        *self.delegate.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    fn delegate(&self) -> Option<Arc<dyn UiSchedulerDelegate>> {
        self.delegate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
    }

    /// `AddTaskToMainQueueWithTask` (context thread): queue a UI task and
    /// make sure the batch is flushed.
    pub fn add_task_to_main_queue_with_task(self: &Arc<Self>, task: Task) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.main_thread_tasks_on_context_queue.push(task);
        drop(state);
        self.set_need_sync_main_queue_tasks();
    }

    /// `PerformSyncMainQueueTasksBlockIfNeed` (context thread): runs the
    /// pending flush block once with `sync`.
    pub fn perform_sync_main_queue_tasks_block_if_need(&self, sync: bool) {
        let block = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .need_sync_main_queue_tasks_block
            .take();
        if let Some(block) = block {
            block(sync);
        }
    }

    /// `PerformWhenViewDidLoad` (main thread).
    pub fn perform_when_view_did_load(&self, task: Task) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.view_did_load {
            drop(state);
            task();
        } else {
            state.view_did_load_main_thread_tasks.push(task);
        }
    }

    /// `IsPerformMainTasking`.
    pub fn is_perform_main_tasking(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .performing_main_queue_task
    }

    /// `PerformTaskWhenDidEnd` (main thread).
    pub fn perform_task_when_did_end(&self, task: Task) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .did_end_main_thread_tasks
            .push(task);
    }

    /// `Destroy`.
    pub fn destroy(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.destroyed = true;
        state.need_sync_main_queue_tasks_block = None;
        state.main_thread_tasks_on_context_queue.clear();
        drop(state);
        self.reset_delegate();
    }

    /// `SetNeedSyncMainQuequeTasks`: installs the flush block once and
    /// schedules it on the context thread (asynchronously, because the caller
    /// may hold the mutex).
    fn set_need_sync_main_queue_tasks(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.need_sync_main_queue_tasks_block.is_some() {
                return;
            }
            let weak = Arc::downgrade(self);
            state.need_sync_main_queue_tasks_block = Some(Box::new(move |sync: bool| {
                let Some(scheduler) = weak.upgrade() else {
                    return;
                };
                scheduler.flush_context_queue(sync, &weak);
            }));
        }
        let weak = Arc::downgrade(self);
        context_scheduler::schedule_task(
            0,
            Some(Box::new(move || {
                if let Some(scheduler) = weak.upgrade() {
                    scheduler.perform_sync_main_queue_tasks_block_if_need(false);
                }
            })),
        );
    }

    /// Body of the flush block: notify the delegate, move the context-side
    /// tasks to the main-thread batch and run that batch.
    fn flush_context_queue(self: &Arc<Self>, sync: bool, weak: &Weak<UiScheduler>) {
        if self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .destroyed
        {
            return;
        }
        if let Some(delegate) = self.delegate() {
            delegate.will_perform_ui_tasks_with_scheduler();
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let perform = std::mem::take(&mut state.main_thread_tasks_on_context_queue);
            state.main_thread_tasks.extend(perform);
        }
        let weak = weak.clone();
        self.perform_on_main_queue_with_task(
            sync,
            Box::new(move || {
                let Some(scheduler) = weak.upgrade() else {
                    return;
                };
                let main_tasks = {
                    let mut state = scheduler.state.lock().unwrap_or_else(|p| p.into_inner());
                    std::mem::take(&mut state.main_thread_tasks)
                };
                scheduler.run_main_queue_tasks(main_tasks);
            }),
        );
    }

    /// `PerformOnMainQueueWithTask`.
    fn perform_on_main_queue_with_task(self: &Arc<Self>, sync: bool, task: Task) {
        if sync {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .main_thread_task_wait_to_sync_block = Some(task);
            let weak = Arc::downgrade(self);
            // Fallback execution one millisecond later.
            main_thread::run_on_main_thread(
                Box::new(move || match weak.upgrade() {
                    Some(scheduler) => {
                        scheduler.perform_main_thread_task_wait_to_sync_block_if_need()
                    }
                    None => kr_ffi::hilog::error("KRUIScheduler deallocated"),
                }),
                1,
            );
        } else {
            // When the main thread holds the context task lock, RunOnMainThread
            // moves the task to the next loop iteration.
            main_thread::run_on_main_thread(task, 0);
        }
    }

    /// `RunMainQueueTasks` (main thread).
    fn run_main_queue_tasks(&self, tasks: Vec<Task>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.performing_main_queue_task = true;
        }
        for task in tasks {
            task();
        }
        let (view_did_load_tasks, did_end_tasks) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.performing_main_queue_task = false;
            let mut view_did_load_tasks = Vec::new();
            if !state.view_did_load {
                state.view_did_load = true;
                view_did_load_tasks = std::mem::take(&mut state.view_did_load_main_thread_tasks);
            }
            let did_end_tasks = std::mem::take(&mut state.did_end_main_thread_tasks);
            (view_did_load_tasks, did_end_tasks)
        };
        for task in view_did_load_tasks {
            task();
        }
        for task in did_end_tasks {
            task();
        }
    }

    /// `PerformMainThreadTaskWaitToSyncBlockIfNeed`: moved out before it
    /// runs, because the UI inside may synchronously fire the next event and
    /// install a new block.
    pub fn perform_main_thread_task_wait_to_sync_block_if_need(&self) {
        let block = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .main_thread_task_wait_to_sync_block
            .take();
        if let Some(block) = block {
            block();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn sync_block_is_installed_once_and_cleared_after_it_runs() {
        let scheduler = UiScheduler::new(None);
        let ran = Arc::new(AtomicUsize::new(0));
        let r = ran.clone();
        scheduler.perform_sync_main_queue_tasks_block_if_need(true);
        assert_eq!(ran.load(Ordering::SeqCst), 0, "nothing to run");
        scheduler.set_need_sync_main_queue_tasks();
        scheduler.set_need_sync_main_queue_tasks();
        {
            let state = scheduler.state.lock().unwrap();
            assert!(
                state.need_sync_main_queue_tasks_block.is_some(),
                "one block only"
            );
        }
        // Move the block out and run it through the public entry so no
        // context thread is needed for this test.
        scheduler
            .state
            .lock()
            .unwrap()
            .need_sync_main_queue_tasks_block = Some(Box::new(move |sync| {
            assert!(sync);
            r.fetch_add(1, Ordering::SeqCst);
        }));
        scheduler.perform_sync_main_queue_tasks_block_if_need(true);
        scheduler.perform_sync_main_queue_tasks_block_if_need(true);
        assert_eq!(ran.load(Ordering::SeqCst), 1);
        assert!(!scheduler.is_perform_main_tasking());
    }

    #[test]
    fn did_end_tasks_are_swapped_before_they_run() {
        let scheduler = UiScheduler::new(None);
        let ran = Arc::new(AtomicUsize::new(0));
        let r = ran.clone();
        scheduler.perform_task_when_did_end(Box::new(move || {
            r.fetch_add(1, Ordering::SeqCst);
        }));
        scheduler.run_main_queue_tasks(Vec::new());
        scheduler.run_main_queue_tasks(Vec::new());
        assert_eq!(
            ran.load(Ordering::SeqCst),
            1,
            "did-end tasks run exactly once"
        );
    }

    #[test]
    fn destroy_clears_delegate_and_pending_context_tasks() {
        struct Delegate;
        impl UiSchedulerDelegate for Delegate {
            fn will_perform_ui_tasks_with_scheduler(&self) {}
        }
        let delegate = Arc::new(Delegate);
        let scheduler = UiScheduler::new(Some(
            Arc::downgrade(&delegate) as Weak<dyn UiSchedulerDelegate>
        ));
        assert!(scheduler.delegate().is_some());
        scheduler.add_task_to_main_queue_with_task(Box::new(|| {}));
        scheduler.destroy();
        assert!(scheduler.delegate().is_none());
        let state = scheduler.state.lock().unwrap();
        assert!(state.destroyed);
        assert!(state.main_thread_tasks_on_context_queue.is_empty());
    }
}
