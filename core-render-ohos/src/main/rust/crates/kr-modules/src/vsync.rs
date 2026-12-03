//! `expand/modules/vsync/KRVsyncModule.{h,cpp}` on `OH_NativeVSync_*`.
//!
//! Each system vsync callback re-arms a one-shot request and reports the
//! frame interval (int32 nanoseconds, clamped to 1ms..100ms) through the
//! Kotlin callback. Frames arriving while the previous frame task is still
//! queued on the context thread are dropped, or merged through the input
//! gate when that frame was held back for input.

use std::os::raw::{c_longlong, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::scheduler::{context_scheduler, input_first_gate};
use kr_core::value::Arg;
use kr_ffi::bindings::system::OH_NativeVSync;
use kr_json::Json;
use kr_thread::task::Task;

use crate::base::{log_with_tag, ModuleBase, LOG_INFO};

pub const NAME: &str = "KRVsyncModule";
const METHOD_REGISTER_VSYNC: &str = "registerVsync";
const METHOD_UNREGISTER_VSYNC: &str = "unRegisterVsync";
const MIN_FRAME_INTERVAL_NANOS: i64 = 1_000_000;
const MAX_FRAME_INTERVAL_NANOS: i64 = 100_000_000;

/// User data of an in-flight `OH_NativeVSync_RequestFrame`. The slot in
/// [`State::pending_request`] and the vsync thread each own one reference.
struct VsyncRequestContext {
    weak_module: Weak<VsyncModule>,
    generation: u64,
}

#[derive(Default)]
struct State {
    callback: Option<RenderCallback>,
    running: bool,
    generation: u64,
    last_timestamp_nanos: i64,
    last_interval_nanos: i32,
    pending_request: Option<Arc<VsyncRequestContext>>,
    native_vsync: *mut OH_NativeVSync,
}

pub struct VsyncModule {
    base: ModuleBase,
    self_weak: OnceLock<Weak<VsyncModule>>,
    state: Mutex<State>,
    tick_pending: AtomicBool,
}

// `native_vsync` is created, used and destroyed under `state`.
unsafe impl Send for VsyncModule {}
unsafe impl Sync for VsyncModule {}

impl Default for VsyncModule {
    fn default() -> Self {
        VsyncModule {
            base: ModuleBase::new(),
            self_weak: OnceLock::new(),
            state: Mutex::new(State::default()),
            tick_pending: AtomicBool::new(false),
        }
    }
}

impl VsyncModule {
    /// Creates the module and records the weak self used by the vsync
    /// thread (C++: `shared_from_this`).
    pub fn new_shared() -> Arc<VsyncModule> {
        let module = Arc::new(VsyncModule::default());
        let _ = module.self_weak.set(Arc::downgrade(&module));
        module
    }

    /// `RegisterVsync`.
    pub fn register_vsync(self: &Arc<Self>, callback: RenderCallback) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.callback = Some(callback);
        state.running = true;
        state.generation = state.generation.wrapping_add(1);
        self.tick_pending.store(false, Ordering::SeqCst);
        state.last_timestamp_nanos = 0;
        state.last_interval_nanos = 0;
        if state.native_vsync.is_null() {
            let name = c"KRVsyncModule";
            state.native_vsync = crate::ffi::vsync_create(name, NAME.len());
        }
        self.request_next_locked(&mut state);
    }

    /// `UnRegisterVsync`: bumps the generation so in-flight callbacks
    /// are ignored and drops any frame the input gate held for us.
    pub fn unregister_vsync(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.running = false;
            state.callback = None;
            state.generation = state.generation.wrapping_add(1);
            state.pending_request = None;
        }
        input_first_gate::gate().drop_deferred(self.identity());
    }

    fn identity(self: &Arc<Self>) -> *const c_void {
        Arc::as_ptr(self).cast()
    }

    /// `RequestNextVsyncLocked` (caller holds the state lock).
    fn request_next_locked(self: &Arc<Self>, state: &mut State) {
        if state.native_vsync.is_null() || !state.running {
            return;
        }
        state.pending_request = None;
        let context = Arc::new(VsyncRequestContext {
            weak_module: self.self_weak.get().cloned().unwrap_or_default(),
            generation: state.generation,
        });
        state.pending_request = Some(context.clone());
        crate::ffi::vsync_request_frame(
            state.native_vsync,
            Self::on_vsync,
            Arc::into_raw(context).cast::<c_void>().cast_mut(),
        );
    }

    /// System vsync thread entry (never runs Kotlin: the callback only
    /// queues onto the context thread).
    unsafe extern "C" fn on_vsync(timestamp: c_longlong, data: *mut c_void) {
        // SAFETY: `data` is the `Arc::into_raw` reference from
        // `request_next_locked`; this call consumes it.
        let context = unsafe { Arc::from_raw(data.cast::<VsyncRequestContext>()) };
        let Some(module) = context.weak_module.upgrade() else {
            return;
        };
        let mut interval_nanos = 0;
        let callback;
        {
            let mut state = module.state.lock().unwrap_or_else(|p| p.into_inner());
            let is_pending = state
                .pending_request
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, &context));
            if is_pending {
                state.pending_request = None;
            }
            if !state.running || context.generation != state.generation {
                return;
            }
            if state.last_timestamp_nanos != 0 {
                let diff = timestamp - state.last_timestamp_nanos;
                if (MIN_FRAME_INTERVAL_NANOS..=MAX_FRAME_INTERVAL_NANOS).contains(&diff) {
                    state.last_interval_nanos = diff as i32;
                }
                interval_nanos = state.last_interval_nanos;
            }
            state.last_timestamp_nanos = timestamp;
            module.request_next_locked(&mut state);
            if interval_nanos == 0 {
                return;
            }
            callback = state.callback.clone();
        }
        let tick_was_pending = module.tick_pending.swap(true, Ordering::SeqCst);
        let Some(callback) = callback else {
            if !tick_was_pending {
                module.tick_pending.store(false, Ordering::SeqCst);
            }
            return;
        };
        fn make_dispatch(
            weak: Weak<VsyncModule>,
            generation: u64,
            callback: RenderCallback,
            interval_nanos: i32,
        ) -> Task {
            Box::new(move || {
                let Some(locked) = weak.upgrade() else {
                    return;
                };
                let drop = {
                    let state = locked.state.lock().unwrap_or_else(|p| p.into_inner());
                    !state.running || generation != state.generation
                };
                if drop {
                    log_with_tag(LOG_INFO, NAME, "drop deferred frame");
                    return;
                }
                // Must stay int32: Kotlin reads `(data as? Int)`.
                callback(Json::int32(interval_nanos));
                let weak = weak.clone();
                context_scheduler::schedule_task(
                    0,
                    Some(Box::new(move || {
                        if let Some(locked) = weak.upgrade() {
                            locked.tick_pending.store(false, Ordering::SeqCst);
                        }
                    })),
                );
            })
        }

        let weak = Arc::downgrade(&module);
        let generation = context.generation;
        let gate = input_first_gate::gate();
        let dispatch = make_dispatch(weak.clone(), generation, callback.clone(), interval_nanos);
        if tick_was_pending {
            gate.merge_deferred(module.identity(), dispatch);
        } else if !gate.on_vsync(module.identity(), timestamp, dispatch) {
            // The gate did not store the task (ownership moved into the
            // call), so run a fresh copy with the same captures.
            make_dispatch(weak, generation, callback, interval_nanos)();
        }
    }
}

impl Drop for VsyncModule {
    fn drop(&mut self) {
        input_first_gate::gate().drop_deferred((self as *const VsyncModule).cast());
        let native = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .native_vsync;
        if !native.is_null() {
            crate::ffi::vsync_destroy(native);
        }
    }
}

impl Module for VsyncModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root_view(root, instance_id);
    }
    fn set_module_name(&self, name: &str) {
        self.base.set_module_name(name);
    }
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        _params: Arg<'_>,
        callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        let Some(module) = self.self_weak.get().and_then(Weak::upgrade) else {
            return Some(Json::null());
        };
        match method {
            METHOD_REGISTER_VSYNC => {
                if let Some(callback) = callback {
                    module.register_vsync(callback);
                }
            }
            METHOD_UNREGISTER_VSYNC => module.unregister_vsync(),
            _ => {}
        }
        Some(Json::null())
    }
    fn will_destroy(&self) {
        self.unregister();
    }
    fn on_destroy(&self) {
        self.unregister();
    }
}

impl VsyncModule {
    fn unregister(&self) {
        if let Some(module) = self.self_weak.get().and_then(Weak::upgrade) {
            module.unregister_vsync();
        }
    }
}
