//! The host objects the render spine talks to through traits: the page
//! root (`Root`, implemented by `kuikly_rust::root::RootView`), views
//! (`kr-views`), modules (`kr-modules` and the C API modules registered by
//! business code) and shadows. Tests plug in fakes.

use std::os::raw::c_void;
use std::sync::Arc;

use kr_json::Json;

use crate::callback::RenderCallback;
use crate::context::ContextParams;
pub use crate::shadow::Shadow;
use crate::value::Arg;
pub use crate::view::{Point, ScrollObserver, SelectionRects, SuperTouch, View};

/// A module (`IKRRenderModuleExport`): Rust modules and the C API modules
/// registered through `KRRenderModuleRegister(V2)`.
pub trait Module: std::any::Any + Send + Sync {
    fn set_root_view(&self, root: RootPtr, instance_id: &str);
    fn set_module_name(&self, name: &str);
    fn call_method(
        &self,
        sync: bool,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Option<Json>;
    fn will_destroy(&self);
    fn on_destroy(&self);
}

/// A shared handle to the page root (`KRRenderView`): what views and
/// modules receive as `GetRootView()`. Cloning shares the handle; the
/// handle itself does not keep the page root alive (the root view is owned
/// by `render_manager` and the core by the root), it only resolves while
/// the page lives, like the C++ `weak_ptr<IKRRenderView>` did.
#[derive(Clone)]
pub struct RootPtr(pub Arc<dyn Root>);

impl std::fmt::Debug for RootPtr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RootPtr")
    }
}

impl RootPtr {
    pub fn new(root: Arc<dyn Root>) -> RootPtr {
        RootPtr(root)
    }

    pub fn root(&self) -> &Arc<dyn Root> {
        &self.0
    }
}

/// What the spine needs from the root view (`IKRRenderView` calls made by
/// `RenderCore` / `LayerHandler` and by views through `RootPtr`).
pub trait Root: Send + Sync {
    /// The concrete root for downcasting (`RootView` in production).
    fn as_any(&self) -> &dyn std::any::Any;
    /// A handle views and modules keep (`GetRootView()`).
    fn ptr(&self) -> RootPtr;
    /// The `Arc<RenderCore>` the root owns (`KRRenderView::core_`), `None`
    /// before `Init`.
    fn core(&self) -> Option<Arc<crate::core::RenderCore>> {
        None
    }
    /// Hands the page context over to the core being created
    /// (`KRRenderCore(renderView, context)`); `None` lets the core build it
    /// from the accessors below.
    fn take_context(&self) -> Option<ContextParams> {
        None
    }
    /// The config word the page was initialised with (tests / fakes).
    fn config_value(&self) -> Json {
        Json::null()
    }
    /// `KRRenderView::GetView(tag)` (main thread).
    fn get_view(&self, _tag: i32) -> Option<Arc<dyn View>> {
        None
    }
    /// `KRRenderView::GetView(ArkUI_NodeHandle)` (main thread).
    fn get_view_by_node(&self, _node: usize) -> Option<Arc<dyn View>> {
        None
    }
    /// `GetContext()->ExecuteMode()->GetMode()`.
    fn execute_mode(&self) -> i32;
    /// `GetContext()->PageName()`.
    fn page_name(&self) -> String {
        String::new()
    }
    /// Owned copies of the NAPI UTF-16 boxes kept by the context.
    fn page_name_value(&self) -> Json;
    fn instance_id_value(&self) -> Json;
    fn instance_id(&self) -> String;
    /// `GetContext()->ContextCode()`.
    fn context_code(&self) -> String {
        String::new()
    }
    /// `RemovePageData` / `RemoveParsedPageData` (members are emptied).
    fn take_page_data(&self) -> Option<Json>;
    fn take_parsed_page_data(&self) -> Option<Json>;
    /// `GetContext()->Config()` snapshot.
    fn config(&self) -> crate::context::Config {
        crate::context::Config::default()
    }
    /// `GetContext()->Config()` conversions.
    fn vp2px(&self, vp: f64) -> f64;
    fn px2vp(&self, px: f64) -> f64;
    /// `KRConfig::GetDpi()`: the vp -> px scale of the root config.
    fn dpi(&self) -> f64 {
        self.vp2px(1.0)
    }
    fn use_oh_shared_preferences(&self) -> bool;
    /// `syncSendEvent`.
    fn sync_send_event(&self, event_name: &str) -> bool;
    /// `DispatchInitState` (`KRInitState`).
    fn dispatch_init_state(&self, state: i32);
    /// `KRRenderAdapterManager::OnFatalException`.
    fn on_fatal_exception(&self, instance_id: &Json, stack: &str);
    /// `AddContentView` for the root tag (-1).
    fn add_content_view(&self, view: &dyn View, index: i32);
    /// `GetUIContextHandle` (ArkUI animation context).
    fn ui_context_handle(&self) -> *mut c_void {
        std::ptr::null_mut()
    }
    /// `GetRootNodePositionInWindow` (px).
    fn root_node_position_in_window(&self) -> Point {
        Point::default()
    }
    /// `GetNativeResourceManager` (accessibility hints, image resources).
    fn native_resource_manager(&self) -> *mut c_void {
        std::ptr::null_mut()
    }
}
