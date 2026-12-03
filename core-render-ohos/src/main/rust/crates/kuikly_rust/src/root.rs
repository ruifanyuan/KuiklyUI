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

//! Port of `view/KRRenderView.{h,cpp}`: the page root. It owns the Rust
//! [`RenderCore`], the root STACK node mounted into the page's ArkUI
//! `NodeContent`, the page config, the performance manager and the common
//! event subscription. `render_manager` owns the roots; nothing else keeps
//! one alive: the core and the views reach it through [`RootRef`], a weak
//! handle that resolves to `None` once the page is gone (the C++
//! `weak_ptr<IKRRenderView>` the views held).
//!
//! NodeContent lifecycle (unchanged from C++): the root node is added once
//! in `init`; `ON_DETACH_FROM_WINDOW` removes it immediately and remembers
//! the detached state; `ON_ATTACH_TO_WINDOW` re-adds the same node to the
//! handle the event carries (a ContentSlot may hand over a new one). The
//! NodeContent callback stores only the numeric instance id as user data, so
//! it never touches freed memory: it looks the root up in the manager.
//!
//! Threads: `init` / `will_destroy` / size changes / the NodeContent events
//! run on the ArkTS main thread; `send_event` may come from the context
//! thread (the core hops to the main thread itself).

use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::Instant;

use kr_core::arkts;
use kr_core::common_event;
use kr_core::context::{Config, ContextParams};
use kr_core::core::{InitState, RenderCore};
use kr_core::host::{Root, RootPtr, View};
use kr_core::view::Point;
use kr_json::Json;
use kr_perf::{InitState as PerfInitState, PerformanceManager};
use kr_views::node::{self, Node};
use kr_views::view_util;

const PAGE_FIRST_FRAME_PAINT: &str = "pageFirstFramePaint";
const PERF_MODULE: &str = "KRPerformanceModule";
const EXCEPTION_MODULE: &str = "KRExceptionModule";

/// The page root (`KRRenderView`).
pub struct RootView {
    instance_id: String,
    instance_id_value: Mutex<Json>,
    /// `self` as `Weak`, set by [`RootView::new`].
    weak: OnceLock<Weak<RootView>>,
    node_content_handle: AtomicPtr<c_void>,
    root_node: AtomicPtr<c_void>,
    size: Mutex<(f32, f32)>,
    /// The page context, handed to the core in `init` (`take_context`).
    context: Mutex<Option<ContextParams>>,
    config: RwLock<Config>,
    ui_context_handle: AtomicPtr<c_void>,
    native_resource_manager: AtomicPtr<c_void>,
    core: Mutex<Option<Arc<RenderCore>>>,
    perf: Mutex<Option<Arc<PerformanceManager>>>,
    is_load_finish: AtomicBool,
    is_detached: AtomicBool,
    is_common_event_subscribed: AtomicBool,
}

impl RootView {
    /// `KRRenderView(handle, instanceId)`: registers the NodeContent
    /// callback with the numeric instance id as user data. Main thread.
    /// The returned `Arc<dyn Root>` is what the instance table stores.
    pub fn create(content_handle: *mut c_void, instance_id: &str) -> Arc<dyn Root> {
        RootRef::owner(Self::new(content_handle, instance_id))
    }

    fn new(content_handle: *mut c_void, instance_id: &str) -> Arc<RootView> {
        let root = Arc::new_cyclic(|weak: &Weak<RootView>| {
            let view = RootView {
                instance_id: instance_id.to_owned(),
                instance_id_value: Mutex::new(Json::null()),
                weak: OnceLock::new(),
                node_content_handle: AtomicPtr::new(content_handle),
                root_node: AtomicPtr::new(ptr::null_mut()),
                size: Mutex::new((0.0, 0.0)),
                context: Mutex::new(None),
                config: RwLock::new(Config::default()),
                ui_context_handle: AtomicPtr::new(ptr::null_mut()),
                native_resource_manager: AtomicPtr::new(ptr::null_mut()),
                core: Mutex::new(None),
                perf: Mutex::new(None),
                is_load_finish: AtomicBool::new(false),
                is_detached: AtomicBool::new(false),
                is_common_event_subscribed: AtomicBool::new(false),
            };
            let _ = view.weak.set(weak.clone());
            view
        });
        root.register_node_content_callback(content_handle, instance_id);
        root
    }

    fn self_arc(&self) -> Option<Arc<RootView>> {
        self.weak.get()?.upgrade()
    }

    /// `OH_ArkUI_NodeContent_SetUserData(id)` + `RegisterCallback`. The
    /// node API is loaded first: the registration depends on it.
    fn register_node_content_callback(&self, content_handle: *mut c_void, instance_id: &str) {
        if content_handle.is_null() {
            return;
        }
        node::node_api();
        let id = atoi(instance_id) as *mut c_void;
        // SAFETY: main thread, `content_handle` is the NodeContent ArkTS
        // passed to `createNativeRoot`.
        unsafe {
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_SetUserData(
                content_handle.cast(),
                id,
            );
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_RegisterCallback(
                content_handle.cast(),
                Some(c_fn(on_node_content_event)),
            );
        }
    }

    /// `KRRenderView::Init(context, uiContext, resources, width, height,
    /// launchTime)`: stores the page context, subscribes the common events
    /// (before the core: the tree is built synchronously during init), then
    /// creates the perf manager and renders. Main thread; runs Kotlin.
    pub fn init(
        &self,
        context: ContextParams,
        ui_context_handle: *mut c_void,
        native_resource_manager: *mut c_void,
        width: f32,
        height: f32,
        launch_time: i64,
    ) {
        let perf_mask = context.config().performance_monitor_types_mask;
        let core_mode = context.execute_mode().mode_to_core_value;
        let page_name = context.page_name();
        *self.instance_id_value.lock().unwrap_or_else(|p| p.into_inner()) =
            context.instance_id_value();
        *self.config.write().unwrap_or_else(|p| p.into_inner()) = context.config();
        self.ui_context_handle.store(ui_context_handle, Ordering::SeqCst);
        self.native_resource_manager
            .store(native_resource_manager, Ordering::SeqCst);
        *self.context.lock().unwrap_or_else(|p| p.into_inner()) = Some(context);
        self.subscribe_common_events();
        let manager = PerformanceManager::new_shared(perf_mask, &page_name, &self.instance_id, core_mode);
        manager.set_ark_launch_time(launch_time);
        manager.register();
        *self.perf.lock().unwrap_or_else(|p| p.into_inner()) = Some(manager);
        *self.size.lock().unwrap_or_else(|p| p.into_inner()) = (width, height);
        self.init_render(width, height);
    }

    /// `InitRender`: the root STACK node goes into the NodeContent, then the
    /// core is created and Kotlin is asked for the instance (`DidInit`).
    fn init_render(&self, width: f32, height: f32) {
        let content = self.node_content_handle.load(Ordering::SeqCst);
        if !self.root_node.load(Ordering::SeqCst).is_null()
            || content.is_null()
            || self.context.lock().unwrap_or_else(|p| p.into_inner()).is_none()
        {
            return;
        }
        self.dispatch_init_state(InitState::RenderViewInit);
        let start = Instant::now();

        let root_node = node::create_node(kr_ffi::bindings::arkui::ArkUI_NodeType_ARKUI_NODE_STACK);
        self.root_node.store(root_node as *mut c_void, Ordering::SeqCst);
        view_util::update_node_size(root_node, width, height);
        view_util::update_node_background_color(root_node, 0);
        if !content.is_null() {
            // SAFETY: main thread; both handles are live.
            unsafe { kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_AddNode(content.cast(), root_node) };
        }

        self.dispatch_init_state(InitState::InitCoreStart);
        crate::bridge::modules::views_init();
        let Some(root) = self.self_arc() else {
            return;
        };
        let root: Arc<dyn Root> = Arc::new(RootRef::Weak(Arc::downgrade(&root)));
        // `KRRenderCore(renderView, context)`: the core takes the context.
        let core = RenderCore::create(root);
        *self.core.lock().unwrap_or_else(|p| p.into_inner()) = Some(core.clone());
        core.did_init();
        self.dispatch_init_state(InitState::InitCoreFinish);

        kr_ffi::hilog::info(&format!(
            "cost time first screen: {}",
            start.elapsed().as_millis()
        ));
    }

    /// `OnRenderViewSizeChanged`: updates the root node size when it moved
    /// by at least 0.1 vp; ArkTS owns the size event.
    pub fn on_render_view_size_changed(&self, width: f32, height: f32) {
        let root_node = self.root_node.load(Ordering::SeqCst) as Node;
        if root_node.is_null() {
            return;
        }
        let mut size = self.size.lock().unwrap_or_else(|p| p.into_inner());
        if (size.0 - width).abs() >= 0.1 || (size.1 - height).abs() >= 0.1 {
            *size = (width, height);
            view_util::update_node_size(root_node, width, height);
        }
    }

    /// `UpdateConfig`.
    pub fn update_config(&self, config: &Json) {
        self.config
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .update(Some(config.as_ref()));
        if let Some(core) = self.core() {
            core.context().update_config(Some(config.as_ref()));
        }
        // The node helpers read the process wide dpi (KRConfig::GetDpi).
        node::set_dpi(self.config.read().unwrap_or_else(|p| p.into_inner()).vp2px);
    }

    /// `AddContentView(-1)`: the first content view reports the first frame.
    pub fn add_content_view(&self, view: &dyn View, _index: i32) {
        let root_node = self.root_node.load(Ordering::SeqCst) as Node;
        if root_node.is_null() {
            return;
        }
        node::add_child(root_node, view.node() as Node);
        if !self.is_load_finish.swap(true, Ordering::SeqCst) {
            self.on_first_frame_paint();
        }
    }

    fn on_first_frame_paint(&self) {
        self.dispatch_init_state(InitState::FirstFramePaint);
        if let Some(core) = self.core() {
            core.send_event_named_auto(PAGE_FIRST_FRAME_PAINT, Some(Json::object()));
        }
    }

    /// `WillDestroy(instanceId)`: reports the state, drops the common
    /// event subscription, tells the core to tear the instance down and
    /// removes the root node. Main thread.
    pub fn will_destroy(&self, instance_id: &str) {
        self.dispatch_init_state(InitState::Destroy);
        self.unsubscribe_common_events();
        if let Some(core) = self.core() {
            core.will_dealloc(instance_id);
        }
        kr_ffi::hilog::info("KTRenderView WillDestroy");
        self.remove_root_view_from_content(true);
    }

    /// `RemoveRootViewFromContentHandle`: the removal runs at once when
    /// `immediate` or on the main thread, else it is posted.
    fn remove_root_view_from_content(&self, immediate: bool) {
        let content = self.node_content_handle.load(Ordering::SeqCst);
        let root_node = self.root_node.load(Ordering::SeqCst);
        if content.is_null() || root_node.is_null() {
            return;
        }
        let (content, root_node) = (content as usize, root_node as usize);
        let remove = move || {
            // SAFETY: main thread; both handles are live for the removal.
            unsafe {
                kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_RemoveNode(
                    content as kr_ffi::bindings::arkui::ArkUI_NodeContentHandle,
                    root_node as Node,
                )
            };
        };
        if immediate || is_main_thread() {
            remove();
        } else {
            kr_thread::main_thread::run_on_main_thread(Box::new(remove), 0);
        }
        self.node_content_handle.store(ptr::null_mut(), Ordering::SeqCst);
    }

    /// `OnDetachFromWindow` (ContentSlot recycling): the root node leaves
    /// the content at once; the node itself stays alive.
    pub fn on_detach_from_window(&self) {
        if self.is_detached.swap(true, Ordering::SeqCst) {
            return;
        }
        self.remove_root_view_from_content(true);
    }

    /// `OnAttachToWindow` (ContentSlot reuse): the same root node goes
    /// back into the (possibly new) content handle.
    pub fn on_attach_to_window(&self, content_handle: *mut c_void) {
        let root_node = self.root_node.load(Ordering::SeqCst);
        if !self.is_detached.load(Ordering::SeqCst) || root_node.is_null() {
            return;
        }
        self.is_detached.store(false, Ordering::SeqCst);
        self.node_content_handle.store(content_handle, Ordering::SeqCst);
        if content_handle.is_null() {
            return;
        }
        // SAFETY: main thread; both handles are live.
        unsafe {
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_AddNode(
                content_handle.cast(),
                root_node as Node,
            )
        };
    }

    /// `DispatchInitState`: active state, perf monitor and the ArkTS
    /// `KRPerformanceModule.notifyInitState`.
    pub fn dispatch_init_state(&self, state: InitState) {
        match state {
            InitState::Resume => common_event::set_active(&self.instance_id, true),
            InitState::Pause | InitState::Destroy => {
                common_event::set_active(&self.instance_id, false)
            }
            _ => {}
        }
        if let Some(perf) = self.perf.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            if let Some(state) = PerfInitState::from_i32(state as i32) {
                perf.notify_init_state(state);
            }
        }
        let instance_id = self.instance_id_value.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let params = Json::int(state as i64);
        arkts::call_module_method(
            &instance_id,
            PERF_MODULE,
            "notifyInitState",
            Some(params.as_ref()),
            None,
            false,
            false,
        );
    }

    /// `SubscribeCommonEvents` (once per instance, after `Init`).
    fn subscribe_common_events(&self) {
        if self.is_common_event_subscribed.load(Ordering::SeqCst) || self.instance_id.is_empty() {
            return;
        }
        self.is_common_event_subscribed.store(true, Ordering::SeqCst);
        common_event::subscribe(common_event::COMMON_EVENT_CLICK_STATUSBAR, &self.instance_id);
    }

    fn unsubscribe_common_events(&self) {
        if !self.is_common_event_subscribed.swap(false, Ordering::SeqCst) {
            return;
        }
        common_event::unsubscribe(common_event::COMMON_EVENT_CLICK_STATUSBAR, &self.instance_id);
    }

    pub fn core(&self) -> Option<Arc<RenderCore>> {
        self.core.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// `KRRenderView::syncSendEvent`.
    pub fn sync_send_event(event_name: &str) -> bool {
        event_name == "onBackPressed"
    }
}

impl Drop for RootView {
    /// `~KRRenderView`: remove the node, release the core, dispose the root
    /// node (now on the main thread, else posted), unsubscribe, release perf.
    fn drop(&mut self) {
        self.remove_root_view_from_content(false);
        *self.core.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let root_node = self.root_node.swap(ptr::null_mut(), Ordering::SeqCst) as usize;
        if root_node != 0 {
            if is_main_thread() {
                node::dispose_node_now(root_node as Node);
            } else {
                kr_thread::main_thread::run_on_main_thread(
                    Box::new(move || node::dispose_node_now(root_node as Node)),
                    0,
                );
            }
        }
        self.unsubscribe_common_events();
        if let Some(perf) = self.perf.lock().unwrap_or_else(|p| p.into_inner()).take() {
            perf.unregister();
        }
    }
}

/// `kuikly::util::isMainThread`: the ArkTS loop thread recorded by the
/// napi `Export` (false before it, where a posted task runs inline anyway).
fn is_main_thread() -> bool {
    kr_thread::main_thread::is_current_on_main_thread()
}

/// `std::atoi` for the NodeContent user data (leading digits, else 0).
fn atoi(text: &str) -> u64 {
    let digits: String = text
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or(0)
}

/// `NODE_CONTENT_EVENT_*` callback. User data is the numeric instance id,
/// so the root is looked up in the manager and nothing references the
/// `RootView` directly.
#[allow(non_upper_case_globals)]
unsafe extern "C-unwind" fn on_node_content_event(event: *mut kr_ffi::bindings::arkui::ArkUI_NodeContentEvent) {
    use kr_ffi::bindings::arkui::{
        ArkUI_NodeContentEventType_NODE_CONTENT_EVENT_ON_ATTACH_TO_WINDOW,
        ArkUI_NodeContentEventType_NODE_CONTENT_EVENT_ON_DETACH_FROM_WINDOW,
    };
    if event.is_null() {
        return;
    }
    // SAFETY: `event` is live for the callback.
    let (event_type, handle, user_data) = unsafe {
        (
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContentEvent_GetEventType(event),
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContentEvent_GetNodeContentHandle(event),
            kr_ffi::bindings::arkui::OH_ArkUI_NodeContent_GetUserData(
                kr_ffi::bindings::arkui::OH_ArkUI_NodeContentEvent_GetNodeContentHandle(event),
            ),
        )
    };
    let instance_id = (user_data as usize).to_string();
    let Some(root) = kr_core::render_manager::RenderManager::global().acquire(&instance_id) else {
        return;
    };
    let Some(root) = root.0.as_any().downcast_ref::<RootView>() else {
        return;
    };
    match event_type {
        ArkUI_NodeContentEventType_NODE_CONTENT_EVENT_ON_DETACH_FROM_WINDOW => {
            root.on_detach_from_window()
        }
        ArkUI_NodeContentEventType_NODE_CONTENT_EVENT_ON_ATTACH_TO_WINDOW => {
            root.on_attach_to_window(handle.cast())
        }
        _ => {}
    }
}

/// Hands a `C-unwind` trampoline to an NDK field typed `extern "C"`.
fn c_fn<A, R, G>(f: unsafe extern "C-unwind" fn(A) -> R) -> G {
    // SAFETY: both are function pointers of the same size; only the unwind
    // ABI annotation differs.
    unsafe { std::mem::transmute_copy(&f) }
}

/// The page root behind the [`Root`] trait. The instance table holds the
/// [`RootRef::Owner`] variant (it keeps the page alive); the core and the
/// views hold [`RootRef::Weak`] handles, which answer with the neutral
/// default once the page is gone (the C++ `weak_ptr::lock()` returning
/// null).
pub enum RootRef {
    Owner(Arc<RootView>),
    Weak(Weak<RootView>),
}

// The root is only reached on its own thread rules (main thread).
unsafe impl Send for RootRef {}
unsafe impl Sync for RootRef {}

impl RootRef {
    /// The owning handle the instance table stores.
    pub fn owner(root: Arc<RootView>) -> Arc<dyn Root> {
        Arc::new(RootRef::Owner(root))
    }

    fn with<R>(&self, f: impl FnOnce(&RootView) -> R, default: impl FnOnce() -> R) -> R {
        match self {
            RootRef::Owner(root) => f(root),
            RootRef::Weak(weak) => weak.upgrade().map_or_else(default, |root| f(&root)),
        }
    }

    fn weak(&self) -> Weak<RootView> {
        match self {
            RootRef::Owner(root) => Arc::downgrade(root),
            RootRef::Weak(weak) => weak.clone(),
        }
    }

    /// The concrete root when this handle still resolves to one.
    pub fn root_view(&self) -> Option<Arc<RootView>> {
        match self {
            RootRef::Owner(root) => Some(root.clone()),
            RootRef::Weak(weak) => weak.upgrade(),
        }
    }
}

impl Root for RootRef {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn ptr(&self) -> RootPtr {
        RootPtr::new(Arc::new(RootRef::Weak(self.weak())))
    }
    fn core(&self) -> Option<Arc<RenderCore>> {
        self.with(|r| r.core(), || None)
    }
    fn take_context(&self) -> Option<ContextParams> {
        self.with(
            |r| r.context.lock().unwrap_or_else(|p| p.into_inner()).take(),
            || None,
        )
    }
    fn get_view(&self, tag: i32) -> Option<Arc<dyn View>> {
        self.core().and_then(|core| core.get_view(tag))
    }
    fn get_view_by_node(&self, node: usize) -> Option<Arc<dyn View>> {
        self.core()
            .and_then(|core| core.get_view_by_node(node))
    }
    fn execute_mode(&self) -> i32 {
        self.with(
            |r| {
                r.context
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_ref()
                    .map_or(0, |c| c.execute_mode().mode)
            },
            || 0,
        )
    }
    fn page_name(&self) -> String {
        self.with(|r| r.page_name(), String::new)
    }
    fn page_name_value(&self) -> Json {
        self.core()
            .map(|c| c.context().page_name_value())
            .unwrap_or_else(Json::null)
    }
    fn instance_id_value(&self) -> Json {
        self.with(
            |r| r.instance_id_value.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            Json::null,
        )
    }
    fn instance_id(&self) -> String {
        self.with(|r| r.instance_id.clone(), String::new)
    }
    fn context_code(&self) -> String {
        self.core()
            .map(|c| c.context().context_code().to_owned())
            .unwrap_or_default()
    }
    fn take_page_data(&self) -> Option<Json> {
        self.core().and_then(|c| c.context().remove_page_data())
    }
    fn take_parsed_page_data(&self) -> Option<Json> {
        self.core()
            .and_then(|c| c.context().remove_parsed_page_data())
    }
    fn config(&self) -> Config {
        self.with(
            |r| r.config.read().unwrap_or_else(|p| p.into_inner()).clone(),
            Config::default,
        )
    }
    fn vp2px(&self, vp: f64) -> f64 {
        self.with(|r| r.config.read().unwrap_or_else(|p| p.into_inner()).vp2px(vp), || vp)
    }
    fn px2vp(&self, px: f64) -> f64 {
        self.with(|r| r.config.read().unwrap_or_else(|p| p.into_inner()).px2vp(px), || px)
    }
    fn use_oh_shared_preferences(&self) -> bool {
        self.with(
            |r| r
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .use_oh_shared_preferences,
            || true,
        )
    }
    fn sync_send_event(&self, event_name: &str) -> bool {
        RootView::sync_send_event(event_name)
    }
    fn dispatch_init_state(&self, state: i32) {
        if let Some(state) = InitState::from_i32(state) {
            self.with(|r| r.dispatch_init_state(state), || ());
        }
    }
    fn on_fatal_exception(&self, instance_id: &Json, stack: &str) {
        // `KRRenderAdapterManager::OnFatalException` ->
        // `KRExceptionModule.onException({stack})` through the ArkTS channel.
        let mut params = Json::object();
        params.object_put_utf16(
            &"stack".encode_utf16().collect::<Vec<u16>>(),
            &Json::string_utf16(&stack.encode_utf16().collect::<Vec<u16>>()),
        );
        arkts::call_module_method(instance_id, EXCEPTION_MODULE, "onException", Some(params.as_ref()), None, false, false);
    }
    fn add_content_view(&self, view: &dyn View, index: i32) {
        self.with(|r| r.add_content_view(view, index), || ());
    }
    fn ui_context_handle(&self) -> *mut c_void {
        self.with(
            |r| r.ui_context_handle.load(Ordering::SeqCst),
            ptr::null_mut,
        )
    }
    fn root_node_position_in_window(&self) -> Point {
        self.with(
            |r| {
                let node = r.root_node.load(Ordering::SeqCst) as Node;
                if node.is_null() {
                    return Point::default();
                }
                let dpi = r.config.read().unwrap_or_else(|p| p.into_inner()).vp2px;
                view_util::node_position_in_window(node, dpi)
                    .map_or_else(Point::default, |(x, y)| Point::new(x, y))
            },
            Point::default,
        )
    }
    fn native_resource_manager(&self) -> *mut c_void {
        self.with(
            |r| r.native_resource_manager.load(Ordering::SeqCst),
            ptr::null_mut,
        )
    }
}

impl RootView {
    fn page_name(&self) -> String {
        self.core()
            .map(|c| c.context().page_name())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atoi_matches_the_cpp_user_data_conversion() {
        assert_eq!(atoi("123"), 123);
        assert_eq!(atoi(" 42abc"), 42);
        assert_eq!(atoi("p/8"), 0);
        assert_eq!(atoi(""), 0);
    }

    #[test]
    fn only_back_press_is_sync() {
        assert!(RootView::sync_send_event("onBackPressed"));
        assert!(!RootView::sync_send_event("viewDidAppear"));
    }

    #[test]
    fn a_root_without_a_page_answers_neutral_defaults() {
        let root = RootView::new(ptr::null_mut(), "7");
        let handle: Arc<dyn Root> = Arc::new(RootRef::Weak(Arc::downgrade(&root)));
        assert_eq!(handle.instance_id(), "7");
        assert_eq!(handle.execute_mode(), 0);
        assert!(handle.core().is_none());
        assert!(handle.get_view(1).is_none());
        assert!(handle.take_context().is_none());
        // Before `Init` the config scale is 0, like an un-updated KRConfig.
        assert_eq!(handle.vp2px(3.0), 0.0);
        drop(root);
        // The page is gone: the weak handle resolves to nothing and the
        // conversions fall back to the identity.
        assert_eq!(handle.instance_id(), "");
        assert_eq!(handle.execute_mode(), 0);
        assert_eq!(handle.vp2px(3.0), 3.0);
    }
}
