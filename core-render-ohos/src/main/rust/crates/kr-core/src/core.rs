//! Port of `core/KRRenderCore.cpp`: routes the 17 `KuiklyRenderNativeMethod`s,
//! sends page events to Kotlin and owns the layer + UI scheduler.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;

use kr_json::{Json, JsonRef};
use kr_thread::main_thread;

use crate::callback::RenderCallback;
use crate::context::{self, ContextMethod, ContextParams, NativeMethod};
use crate::host::Root;
use crate::features;
use crate::layer::{is_continuous_sync_event, Layer, LayerHandler};
use crate::scheduler::{context_scheduler, input_first_gate, ui_scheduler::UiScheduler};
use crate::value::{self, Arg};

/// `KRInitState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum InitState {
    /// Native root view initialised.
    RenderViewInit = 1,
    InitCoreStart = 2,
    InitCoreFinish = 3,
    InitContextStart = 4,
    InitContextFinish = 5,
    CreateInstanceStart = 6,
    CreateInstanceFinish = 7,
    FirstFramePaint = 8,
    Resume = 9,
    Pause = 10,
    Destroy = 11,
}

impl InitState {
    pub fn from_i32(v: i32) -> Option<InitState> {
        Some(match v {
            1 => InitState::RenderViewInit,
            2 => InitState::InitCoreStart,
            3 => InitState::InitCoreFinish,
            4 => InitState::InitContextStart,
            5 => InitState::InitContextFinish,
            6 => InitState::CreateInstanceStart,
            7 => InitState::CreateInstanceFinish,
            8 => InitState::FirstFramePaint,
            9 => InitState::Resume,
            10 => InitState::Pause,
            11 => InitState::Destroy,
            _ => return None,
        })
    }
}

/// Callback flag masks carried in `arg5`.
const SYNC_CALLBACK_MASK: i64 = 1;
const CALLBACK_KEEP_ALIVE_MASK: i64 = 2;

/// Whether the callback is synchronous (`arg5` == sync, or sync + keep-alive).
pub fn is_sync_callback(params: Arg<'_>) -> bool {
    let v = value::to_long(params);
    v == SYNC_CALLBACK_MASK || v == SYNC_CALLBACK_MASK + CALLBACK_KEEP_ALIVE_MASK
}

/// Whether the callback is keep-alive (`arg5` == keep-alive, or sync + keep-alive).
pub fn is_callback_keep_alive(params: Arg<'_>) -> bool {
    let v = value::to_long(params);
    v == CALLBACK_KEEP_ALIVE_MASK || v == SYNC_CALLBACK_MASK + CALLBACK_KEEP_ALIVE_MASK
}

/// `ShouldSyncCallMethod`: methods that run on the calling (context) thread.
fn should_sync_call_method(method: NativeMethod, arg5: Arg<'_>) -> bool {
    match method {
        NativeMethod::CallModuleMethod => is_sync_callback(arg5),
        NativeMethod::CalculateRenderViewSize
        | NativeMethod::CreateShadow
        | NativeMethod::RemoveShadow
        | NativeMethod::SetShadowProp
        | NativeMethod::SetShadowForView
        | NativeMethod::SetTimeout
        | NativeMethod::CallShadowMethod
        | NativeMethod::SyncFlushUI
        | NativeMethod::CallTDFNativeMethod => true,
        _ => false,
    }
}

/// Input timestamp to now in ms; timestamps share the monotonic clock.
/// Negative when the payload has no timestamp.
fn input_latency_ms(res: &Json) -> f64 {
    let timestamp = res.as_ref().get("timestamp");
    let Some(timestamp) = timestamp else {
        return -1.0;
    };
    // SAFETY: plain clock read.
    let now_ns = unsafe { kr_ffi::uv::uv_hrtime() } as f64;
    now_ns / 1_000_000.0 - timestamp.to_double(0.0)
}

/// `KRRenderCore`.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
pub struct RenderCore {
    root: Arc<dyn Root>,
    context: ContextParams,
    ui_scheduler: Arc<UiScheduler>,
    layer: Arc<dyn Layer>,
    is_destroying: AtomicBool,
    /// `KRRenderView::method_arg_callback_map_`: callbacks handed to ArkTS
    /// with a call, fired back through `arkTSCallNative(FireCallback)`.
    arg_callbacks: std::sync::Mutex<crate::arkts::CallbackStore>,
    /// `KRRenderView::snapshot_manager_`: one snapshot cache per page.
    snapshot: std::sync::Mutex<crate::snapshot::SnapshotManager>,
}

impl RenderCore {
    /// `KRRenderCore(renderView, context)`: builds the context from the
    /// root, the UI scheduler, registers this core as the instance's native
    /// callback (formerly `contextHandler_->RegisterCallNative(this)` +
    /// `Init`) and creates the render layer through the feature registry.
    pub fn create(root: Arc<dyn Root>) -> Arc<RenderCore> {
        // `KRRenderCore(renderView, context)`: the root hands over the page
        // context it was initialised with; fakes build one from accessors.
        let context = root
            .take_context()
            .unwrap_or_else(|| ContextParams::from_root(root.as_ref()));
        let layer: Arc<dyn Layer> = Arc::new(LayerHandler::new(root.clone()));
        let core = Arc::new_cyclic(|weak: &Weak<RenderCore>| RenderCore {
            root: root.clone(),
            context,
            ui_scheduler: UiScheduler::new(Some(
                weak.clone() as Weak<dyn crate::scheduler::ui_scheduler::UiSchedulerDelegate>
            )),
            layer,
            is_destroying: AtomicBool::new(false),
            arg_callbacks: std::sync::Mutex::new(crate::arkts::CallbackStore::default()),
            snapshot: std::sync::Mutex::new(crate::snapshot::SnapshotManager::default()),
        });
        context::register_core(&core.context.instance_id, Arc::downgrade(&core));
        features::register_modules();
        features::init_context();
        core
    }

    pub fn context(&self) -> &ContextParams {
        &self.context
    }

    /// `method_arg_callback_map_` (main thread; do not hold the guard while
    /// invoking a callback: ArkTS may answer synchronously).
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
    pub(crate) fn arg_callbacks(&self) -> std::sync::MutexGuard<'_, crate::arkts::CallbackStore> {
        self.arg_callbacks.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `GetSnapshotManager()` (main thread only: it owns NAPI references).
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
    pub fn snapshot_manager(&self) -> std::sync::MutexGuard<'_, crate::snapshot::SnapshotManager> {
        self.snapshot.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The root view (C++ `KRRenderView`), for views that need `GetView`.
    pub fn root(&self) -> &Arc<dyn Root> {
        &self.root
    }

    /// Takes one reference to a core handed out as an `Arc::into_raw`
    /// pointer (`KRRenderView::core_`).
    ///
    /// # Safety
    /// `handle` must be a live `Arc::into_raw(RenderCore)` pointer.
    pub unsafe fn from_handle(handle: *mut std::os::raw::c_void) -> Option<Arc<RenderCore>> {
        if handle.is_null() {
            return None;
        }
        // SAFETY: the pointer was produced by `Arc::into_raw` and is live.
        unsafe {
            Arc::increment_strong_count(handle as *const RenderCore);
            Some(Arc::from_raw(handle as *const RenderCore))
        }
    }

    pub fn ui_scheduler(&self) -> &Arc<UiScheduler> {
        &self.ui_scheduler
    }

    fn notify_init_state(&self, state: InitState) {
        self.root.dispatch_init_state(state as i32);
    }

    /// `CallKotlinMethod`: `arg0` is the instance id word.
    fn call_kotlin(&self, method: ContextMethod, mut args: [Option<Json>; 5]) {
        let instance_id = self.context.instance_id_value();
        // `IKRRenderNativeContextHandler::Call`: while destroying, late
        // callbacks and layout requests are dropped.
        if self.is_destroying.load(Ordering::SeqCst)
            && matches!(
                method,
                ContextMethod::FireCallback | ContextMethod::LayoutView
            )
        {
            return;
        }
        // SAFETY: the K/N entry point was set by `SetCallKotlin`.
        unsafe {
            context::call_kotlin_method(
                method,
                &[
                    Some(instance_id),
                    args[0].take(),
                    args[1].take(),
                    args[2].take(),
                    args[3].take(),
                    args[4].take(),
                ],
            );
        }
    }

    /// `DidInit`: createInstance to Kotlin.
    ///
    /// `arg2` keeps the original pageData; `arg3` carries the parsed object.
    /// When a feature rewrote pageData both carry the same content.
    pub fn did_init(self: &Arc<Self>) {
        let sync = self.context.execute_mode().is_context_sync_init;
        let weak = Arc::downgrade(self);
        context_scheduler::direct_run_on_main_thread(
            sync,
            Some(Box::new(move || {
                let Some(this) = weak.upgrade() else { return };
                let page_name = this.context.page_name_value();
                let mut page_data = this.context.remove_page_data();
                let parsed_page_data = this.context.remove_parsed_page_data();
                let prepared_page_data =
                    features::prepare_page_data_for_kotlin(parsed_page_data.as_ref());
                let mut parsed_page_data = parsed_page_data;
                if prepared_page_data.as_ref().map(Json::raw)
                    != parsed_page_data.as_ref().map(Json::raw)
                {
                    page_data = prepared_page_data.clone();
                    parsed_page_data = prepared_page_data;
                }
                let null = Some(Json::null());
                this.notify_init_state(InitState::InitContextStart);
                features::init_context();
                this.notify_init_state(InitState::InitContextFinish);
                this.notify_init_state(InitState::CreateInstanceStart);
                this.call_kotlin(
                    ContextMethod::CreateInstance,
                    [
                        Some(page_name),
                        page_data,
                        parsed_page_data,
                        null.clone(),
                        null,
                    ],
                );
                this.ui_scheduler
                    .perform_sync_main_queue_tasks_block_if_need(sync);
                this.notify_init_state(InitState::CreateInstanceFinish);
            })),
        );
        self.ui_scheduler
            .perform_main_thread_task_wait_to_sync_block_if_need();
    }

    /// `SendEvent(std::string, const std::string&)`: the JSON text is sent as
    /// a UTF-16 string box. Parsing it into a map would reorder keys
    /// (unordered_map) and Kotlin's JSONObject would no longer match the
    /// original text; `PagerManager` accepts both strings and objects.
    pub fn send_event_json_text(
        self: &Arc<Self>,
        event_name: &str,
        json_text: &str,
        need_sync: Option<bool>,
    ) {
        let need_sync = need_sync.unwrap_or_else(|| self.root.sync_send_event(event_name));
        let data = Json::string_utf16(&json_text.encode_utf16().collect::<Vec<u16>>());
        self.send_event_named(event_name, Some(data), need_sync);
    }

    /// `SendEvent(std::string, const KRAnyValue&)`.
    pub fn send_event_named_auto(self: &Arc<Self>, event_name: &str, data: Option<Json>) {
        let need_sync = self.root.sync_send_event(event_name);
        self.send_event_named(event_name, data, need_sync);
    }

    /// `SendEvent(std::string, data, need_sync)`: the event name becomes a
    /// UTF-16 box.
    pub fn send_event_named(
        self: &Arc<Self>,
        event_name: &str,
        data: Option<Json>,
        need_sync: bool,
    ) {
        let event = Json::string_utf16(&event_name.encode_utf16().collect::<Vec<u16>>());
        self.send_event(event, data, need_sync);
    }

    /// `SendEvent(const KRAnyValue &event, const KRAnyValue &data)`: the
    /// event name is already a NAPI UTF-16 box.
    pub fn send_event_word_auto(self: &Arc<Self>, event: Option<Json>, data: Option<Json>) {
        let name = event
            .as_ref()
            .map(|e| value::to_string(Some(e.as_ref())))
            .unwrap_or_default();
        let need_sync = self.root.sync_send_event(&name);
        self.send_event_words(event, data, need_sync);
    }

    /// `SendEvent(const KRAnyValue &event, const KRAnyValue &data, need_sync)`.
    pub fn send_event(self: &Arc<Self>, event: Json, data: Option<Json>, need_sync: bool) {
        self.send_event_words(Some(event), data, need_sync);
    }

    fn send_event_words(
        self: &Arc<Self>,
        event: Option<Json>,
        data: Option<Json>,
        need_sync: bool,
    ) {
        let weak = Arc::downgrade(self);
        context_scheduler::direct_run_on_main_thread(
            need_sync,
            Some(Box::new(move || {
                let Some(this) = weak.upgrade() else { return };
                // Maps / arrays and strings all reuse their own tagged word.
                let payload = data.unwrap_or_else(Json::object);
                let null = Some(Json::null());
                this.call_kotlin(
                    ContextMethod::UpdateInstance,
                    [event, Some(payload), null.clone(), null.clone(), null],
                );
                if need_sync {
                    this.ui_scheduler
                        .perform_sync_main_queue_tasks_block_if_need(true);
                }
            })),
        );
        if need_sync {
            self.ui_scheduler
                .perform_main_thread_task_wait_to_sync_block_if_need();
        }
    }

    /// `GetView(tag)` (main thread).
    pub fn get_view(&self, tag: i32) -> Option<Arc<dyn crate::host::View>> {
        self.layer.get_render_view(tag)
    }

    /// `GetView(ArkUI_NodeHandle)` (main thread).
    pub fn get_view_by_node(&self, node: usize) -> Option<Arc<dyn crate::host::View>> {
        self.layer.get_render_view_by_node(node)
    }

    /// `ForEachRenderView` (main thread).
    pub fn for_each_render_view(&self, callback: &mut dyn FnMut(&Arc<dyn crate::host::View>)) {
        self.layer.for_each_render_view(callback);
    }

    /// `GetModule` (main thread).
    pub fn get_module(&self, module_name: &str) -> Option<Arc<dyn crate::host::Module>> {
        self.layer.get_module(module_name)
    }

    /// `GetModuleOrCreate` (main thread).
    pub fn get_module_or_create(&self, module_name: &str) -> Option<Arc<dyn crate::host::Module>> {
        self.layer.get_module_or_create(module_name)
    }

    /// `WillDealloc`: tells Kotlin to destroy the instance, then tears the
    /// native side down from the context thread and finally reports the
    /// destroyed instance back to the render manager on the main thread.
    pub fn will_dealloc(self: &Arc<Self>, instance_id: &str) {
        // contextHandler_->WillDestroy(): drop late callbacks / layout calls.
        self.is_destroying.store(true, Ordering::SeqCst);
        self.layer.will_destroy();
        let weak = Arc::downgrade(self);
        let id = instance_id.to_owned();
        context_scheduler::schedule_task(
            0,
            Some(Box::new(move || {
                let Some(this) = weak.upgrade() else { return };
                this.call_kotlin(
                    ContextMethod::DestroyInstance,
                    std::array::from_fn(|_| Some(Json::null())),
                );
                // contextHandler_->OnDestroy(): unregister synchronously so a
                // queued CallNative cannot reach a destroyed core.
                context::unregister_core(&this.context.instance_id);
                let weak = Arc::downgrade(&this);
                this.ui_scheduler
                    .add_task_to_main_queue_with_task(Box::new(move || {
                        if let Some(this) = weak.upgrade() {
                            this.layer.on_destroy();
                        }
                        crate::render_manager::RenderManager::global().instance_destroyed(&id);
                    }));
            })),
        );
    }

    /// `OnDestroy`.
    pub fn on_destroy(&self) {
        self.layer.on_destroy();
    }

    /// `AddTaskToMainQueueWithTask` (context thread).
    pub fn add_task_to_main_queue_with_task(&self, task: Box<dyn FnOnce() + Send>) {
        self.ui_scheduler.add_task_to_main_queue_with_task(task);
    }

    /// `PerformTaskWhenMainThreadEnd`.
    pub fn perform_task_when_main_thread_end(&self, task: Box<dyn FnOnce() + Send>) {
        self.ui_scheduler.perform_task_when_did_end(task);
    }

    /// `IsPerformMainTasking`.
    pub fn is_perform_main_tasking(&self) -> bool {
        self.ui_scheduler.is_perform_main_tasking()
    }

    /// `notifyInitState`.
    pub fn notify_init_state_public(&self, state: i32) {
        self.root.dispatch_init_state(state);
    }

    /// `OnCallNative`: `args` are arg1..arg5 (arg0 is the instance id).
    /// Returns the OWNED result word, or `None` for "no result" (Kotlin
    /// receives JSON null).
    pub fn on_call_native(
        self: &Arc<Self>,
        method: NativeMethod,
        args: &[Option<JsonRef<'_>>; 5],
    ) -> Option<Json> {
        if should_sync_call_method(method, args[4]) {
            return self.perform_native_callback(method, args, true);
        }
        // Asynchronous: run on the main thread through the UI queue.
        let weak = Arc::downgrade(self);
        let args = owned_args(args);
        self.ui_scheduler
            .add_task_to_main_queue_with_task(Box::new(move || {
                if let Some(this) = weak.upgrade() {
                    let refs = args.each_ref().map(|a| a.as_ref().map(|j| j.as_ref()));
                    this.perform_native_callback(method, &refs, false);
                }
            }));
        None
    }

    /// `PerformNativeCallback`.
    pub fn perform_native_callback(
        self: &Arc<Self>,
        method: NativeMethod,
        args: &[Option<JsonRef<'_>>; 5],
        sync: bool,
    ) -> Option<Json> {
        let default_null = || Some(Json::null());
        match method {
            NativeMethod::CreateRenderView => {
                self.layer
                    .create_render_view(value::to_int(args[0]), &value::to_ascii_string(args[1]));
            }
            NativeMethod::RemoveRenderView => {
                self.layer.remove_render_view(value::to_int(args[0]));
            }
            NativeMethod::InsertSubRenderView => {
                self.layer.insert_sub_render_view(
                    value::to_int(args[0]),
                    value::to_int(args[1]),
                    value::to_int(args[2]),
                );
            }
            NativeMethod::SetViewProp => {
                let is_event = value::to_int(args[3]) == 1;
                let tag = value::to_int(args[0]);
                let name = value::to_ascii_string(args[1]);
                if is_event {
                    let event_sync = is_sync_callback(args[4]);
                    let callback = self.make_view_event_callback(tag, &name, event_sync);
                    self.layer.set_event(tag, &name, callback);
                    // Sync is held by the core at registration only; the view
                    // uses it to report this continuous event to the gate.
                    if let Some(view) = self.layer.get_render_view(tag) {
                        view.set_event_sync(&name, event_sync);
                    }
                } else {
                    self.layer.set_prop(tag, &name, args[2]);
                }
            }
            NativeMethod::SetRenderViewFrame => {
                // Align the frame to whole pixels at the frame entry: treat
                // it as [left, top, right, bottom], convert each edge vp -> px,
                // round to the nearest pixel and back to vp; width / height
                // come from the aligned edges so neighbouring nodes (right ==
                // next left) share the same physical pixel, `round` is
                // away-from-zero for negatives too, and downstream prop
                // handling never has to round again. All math in double;
                // only the final KRRect narrows to float.
                let align = |vp: f64| self.root.px2vp((self.root.vp2px(vp)).round());
                let left = align(value::to_double(args[1]));
                let top = align(value::to_double(args[2]));
                let right = align(value::to_double(args[1]) + value::to_double(args[3]));
                let bottom = align(value::to_double(args[2]) + value::to_double(args[4]));
                let rect = [
                    left as f32,
                    top as f32,
                    (right - left) as f32,
                    (bottom - top) as f32,
                ];
                let mut bytes = Vec::with_capacity(20);
                for f in rect {
                    bytes.extend_from_slice(&f.to_ne_bytes());
                }
                // sizeof(KRRect) includes the trailing `isDefault_` flag.
                bytes.extend_from_slice(&[0u8; 4]);
                let value = Json::string_bytes(&bytes);
                self.layer
                    .set_prop(value::to_int(args[0]), "frame", Some(value.as_ref()));
            }
            NativeMethod::CalculateRenderViewSize => {
                let size = self.layer.calculate_render_view_size(
                    value::to_int(args[0]),
                    value::to_double(args[1]),
                    value::to_double(args[2]),
                );
                return Some(Json::string_utf16(
                    &size.encode_utf16().collect::<Vec<u16>>(),
                ));
            }
            NativeMethod::CallViewMethod => {
                let callback_id = value::to_ascii_string(args[3]);
                let callback =
                    (!callback_id.is_empty()).then(|| self.make_fire_callback(&callback_id));
                self.layer.call_view_method(
                    value::to_int(args[0]),
                    &value::to_ascii_string(args[1]),
                    args[2],
                    callback,
                );
            }
            NativeMethod::CallModuleMethod => {
                let mut callback: Option<RenderCallback> = None;
                let mut callback_keep_alive = false;
                // Skip toString() when arg4 is null.
                if !value::is_null(args[3]) {
                    let callback_id = value::to_ascii_string(args[3]);
                    if !callback_id.is_empty() {
                        callback_keep_alive = is_callback_keep_alive(args[4]);
                        callback = Some(self.make_fire_callback(&callback_id));
                    }
                }
                return Some(self.layer.call_module_method(
                    sync,
                    &value::to_ascii_string(args[0]),
                    &value::to_ascii_string(args[1]),
                    args[2],
                    callback,
                    callback_keep_alive,
                ));
            }
            NativeMethod::CreateShadow => {
                self.layer
                    .create_shadow(value::to_int(args[0]), &value::to_ascii_string(args[1]));
                return default_null();
            }
            NativeMethod::RemoveShadow => {
                self.layer.remove_shadow(value::to_int(args[0]));
                return default_null();
            }
            NativeMethod::SetShadowProp => {
                self.layer.set_shadow_prop(
                    value::to_int(args[0]),
                    &value::to_ascii_string(args[1]),
                    args[2],
                );
                return default_null();
            }
            NativeMethod::SetShadowForView => {
                let tag = value::to_int(args[0]);
                let Some(shadow) = self.layer.shadow(tag) else {
                    return default_null();
                };
                let task = shadow.task_when_will_set_shadow_to_view();
                let weak = Arc::downgrade(self);
                self.ui_scheduler
                    .add_task_to_main_queue_with_task(Box::new(move || {
                        if let Some(task) = task {
                            task();
                        }
                        if let Some(this) = weak.upgrade() {
                            this.layer.set_shadow(tag, Some(shadow));
                        }
                    }));
                return default_null();
            }
            NativeMethod::SetTimeout => {
                let weak = Arc::downgrade(self);
                let callback_id = args[1].map(|a| a.retain());
                let delay = value::to_int(args[0]);
                context_scheduler::schedule_task(
                    delay.max(1),
                    Some(Box::new(move || {
                        if let Some(this) = weak.upgrade() {
                            let null = Some(Json::null());
                            this.call_kotlin(
                                ContextMethod::FireCallback,
                                [callback_id, null.clone(), null.clone(), null.clone(), null],
                            );
                        }
                    })),
                );
            }
            NativeMethod::CallShadowMethod => {
                return Some(self.layer.call_shadow_method(
                    value::to_int(args[0]),
                    &value::to_ascii_string(args[1]),
                    &value::to_ascii_string(args[2]),
                ));
            }
            NativeMethod::FireFatalException => {
                let stack = value::to_string(args[0]);
                self.root
                    .on_fatal_exception(&self.context.instance_id_value(), &stack);
            }
            NativeMethod::SyncFlushUI => {
                self.ui_scheduler
                    .perform_sync_main_queue_tasks_block_if_need(false);
                return default_null();
            }
            NativeMethod::CallTDFNativeMethod | NativeMethod::Unknown => {
                // TODO in the C++ original as well.
            }
        }
        default_null()
    }

    /// The `KRRenderCallback` installed for a view event (`SetViewProp` with
    /// `isEvent`).
    fn make_view_event_callback(
        self: &Arc<Self>,
        tag: i32,
        event_name: &str,
        sync: bool,
    ) -> RenderCallback {
        let weak = Arc::downgrade(self);
        let event_name = event_name.to_owned();
        Arc::new(move |res: Json| {
            let fire_event = {
                let weak = weak.clone();
                let res = res.clone();
                let event_name = event_name.clone();
                move |sync_flush: bool| {
                    if let Some(this) = weak.upgrade() {
                        let null = Some(Json::null());
                        this.call_kotlin(
                            ContextMethod::FireViewEvent,
                            [
                                Some(Json::int(tag as i64)),
                                Some(Json::string(&event_name)),
                                Some(res.clone()),
                                null.clone(),
                                null,
                            ],
                        );
                        if sync_flush {
                            this.ui_scheduler
                                .perform_sync_main_queue_tasks_block_if_need(true);
                        }
                    }
                }
            };
            if !sync {
                let fire = fire_event.clone();
                context_scheduler::direct_run_on_main_thread(
                    false,
                    Some(Box::new(move || fire(false))),
                );
                return;
            }
            // A continuous sync event spans from the Kotlin callback to the
            // end of the synchronous UI commit; KRInputFirstGate uses these
            // two points to decide whether this frame's input is finished.
            let continuous = is_continuous_sync_event(&event_name);
            let gate = input_first_gate::gate();
            if continuous {
                gate.on_input_begin();
            }
            let finish_input = move |lock_wait_ms: f64, exec_ms: f64| {
                if !continuous {
                    return;
                }
                let gate = input_first_gate::gate();
                if gate.is_in_session() {
                    gate.record_input(lock_wait_ms, exec_ms, input_latency_ms(&res));
                }
                gate.on_input_done();
            };
            let call_start = metrics_now(continuous);
            let mut lock_wait_ms = 0.0;
            let mut exec_ms = 0.0;
            let ran_on_main = context_scheduler::try_direct_run_on_main_thread(
                context_scheduler::direct_run_fast_fail_window(),
                &mut || {
                    let exec_start = metrics_now(continuous);
                    lock_wait_ms = elapsed_ms(call_start, exec_start);
                    fire_event(true);
                    exec_ms = elapsed_ms(exec_start, metrics_now(continuous));
                },
            );
            if !ran_on_main {
                kr_ffi::hilog::info("DispatchAsync when run sync event");
                // Lock not obtained: run asynchronously. Input only counts as
                // processed once that async run finished, otherwise frame
                // tasks would be posted while the input is still pending.
                let fire = fire_event.clone();
                let finish_input_async = finish_input.clone();
                context_scheduler::schedule_task(
                    0,
                    Some(Box::new(move || {
                        let exec_start = metrics_now(continuous);
                        fire(true);
                        finish_input_async(
                            elapsed_ms(call_start, exec_start),
                            elapsed_ms(exec_start, metrics_now(continuous)),
                        );
                    })),
                );
            }
            if context_scheduler::is_context_task_lock_held_by_current_thread() {
                // Nested call: the outer frame still holds m_taskMutex; run
                // the UI on the next main-thread loop iteration.
                let weak = weak.clone();
                main_thread::run_on_main_thread_for_next_loop(Box::new(move || {
                    if let Some(this) = weak.upgrade() {
                        this.ui_scheduler
                            .perform_main_thread_task_wait_to_sync_block_if_need();
                    }
                }));
            } else if let Some(this) = weak.upgrade() {
                this.ui_scheduler
                    .perform_main_thread_task_wait_to_sync_block_if_need();
            }
            if ran_on_main {
                finish_input(lock_wait_ms, exec_ms);
            }
        })
    }

    /// The `KRRenderCallback` for `callViewMethod` / `callModuleMethod`:
    /// fires `fireCallback(callbackId, res)` on the context thread.
    fn make_fire_callback(self: &Arc<Self>, callback_id: &str) -> RenderCallback {
        let weak = Arc::downgrade(self);
        let callback_id = Json::string(callback_id);
        Arc::new(move |res: Json| {
            if weak.upgrade().is_none() {
                return;
            }
            let weak = weak.clone();
            let callback_id = callback_id.clone();
            context_scheduler::schedule_task(
                0,
                Some(Box::new(move || {
                    if let Some(this) = weak.upgrade() {
                        let null = Some(Json::null());
                        this.call_kotlin(
                            ContextMethod::FireCallback,
                            [
                                Some(callback_id),
                                Some(res),
                                null.clone(),
                                null.clone(),
                                null,
                            ],
                        );
                    }
                })),
            );
        })
    }
}

fn owned_args(args: &[Option<JsonRef<'_>>; 5]) -> [Option<Json>; 5] {
    args.map(|a| a.map(JsonRef::retain))
}

/// Timing helper: no clock read outside continuous events.
fn metrics_now(enabled: bool) -> Option<Instant> {
    enabled.then(Instant::now)
}

fn elapsed_ms(from: Option<Instant>, to: Option<Instant>) -> f64 {
    match (from, to) {
        (Some(from), Some(to)) => to.duration_since(from).as_secs_f64() * 1000.0,
        _ => 0.0,
    }
}

impl crate::scheduler::ui_scheduler::UiSchedulerDelegate for RenderCore {
    /// `WillPerformUITasksWithScheduler` (context thread): ask Kotlin to
    /// layout if needed before the synchronous main-thread tasks, so view
    /// frames are not set at a different time than views are created.
    fn will_perform_ui_tasks_with_scheduler(&self) {
        self.call_kotlin(
            ContextMethod::LayoutView,
            std::array::from_fn(|_| Some(Json::null())),
        );
    }
}

impl Drop for RenderCore {
    fn drop(&mut self) {
        self.ui_scheduler.reset_delegate();
        context::unregister_core(&self.context.instance_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_masks_follow_the_cpp_values() {
        assert!(is_sync_callback(Some(Json::int(1).as_ref())));
        assert!(is_sync_callback(Some(Json::int(3).as_ref())));
        assert!(!is_sync_callback(Some(Json::int(2).as_ref())));
        assert!(!is_sync_callback(Some(Json::int(0).as_ref())));
        assert!(is_callback_keep_alive(Some(Json::int(2).as_ref())));
        assert!(is_callback_keep_alive(Some(Json::int(3).as_ref())));
        assert!(!is_callback_keep_alive(Some(Json::int(1).as_ref())));
        assert!(!is_callback_keep_alive(None));
        let zero = Json::int(0);
        let one = Json::int(1);
        assert!(should_sync_call_method(
            NativeMethod::CallModuleMethod,
            Some(one.as_ref())
        ));
        assert!(!should_sync_call_method(
            NativeMethod::CallModuleMethod,
            Some(zero.as_ref())
        ));
        assert!(should_sync_call_method(
            NativeMethod::SyncFlushUI,
            Some(zero.as_ref())
        ));
        assert!(!should_sync_call_method(
            NativeMethod::CreateRenderView,
            Some(zero.as_ref())
        ));
    }

    #[test]
    fn continuous_sync_events_match_the_cpp_list() {
        for name in ["touchMove", "scroll", "pan", "pinch", "longPress"] {
            assert!(is_continuous_sync_event(name));
        }
        assert!(!is_continuous_sync_event("keyboardHeightChange"));
        assert!(!is_continuous_sync_event("touchStart"));
    }
}
