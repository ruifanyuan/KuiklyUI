//! Port of `layer/KRRenderLayerHandler`: tag -> view / shadow / module
//! registries and every `IKRRenderLayer` operation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use kr_json::Json;

use crate::callback::RenderCallback;
use crate::host::{Module, Root, Shadow, View};
use crate::shadow_registry;
use crate::scheduler::context_scheduler;
use crate::value::{self, Arg};
use crate::view_registry;

/// `IKRRenderLayer`.
pub trait Layer: Send + Sync {
    fn create_render_view(&self, tag: i32, view_name: &str);
    fn remove_render_view(&self, tag: i32);
    fn insert_sub_render_view(&self, parent_tag: i32, child_tag: i32, index: i32);
    fn set_prop(&self, tag: i32, prop_key: &str, prop_value: Arg<'_>);
    fn set_event(&self, tag: i32, prop_key: &str, callback: RenderCallback);
    fn set_shadow(&self, tag: i32, shadow: Option<Arc<dyn Shadow>>);
    /// `"${width}|${height}"` for the shadow of `tag`, `"0|0"` when absent.
    fn calculate_render_view_size(&self, tag: i32, width: f64, height: f64) -> String;
    fn call_view_method(
        &self,
        tag: i32,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
    );
    fn call_module_method(
        &self,
        sync: bool,
        module_name: &str,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Json;
    fn create_shadow(&self, tag: i32, view_name: &str);
    fn remove_shadow(&self, tag: i32);
    fn set_shadow_prop(&self, tag: i32, prop_key: &str, prop_value: Arg<'_>);
    fn shadow(&self, tag: i32) -> Option<Arc<dyn Shadow>>;
    fn call_shadow_method(&self, tag: i32, method: &str, params: &str) -> Json;
    fn get_module(&self, name: &str) -> Option<Arc<dyn Module>>;
    fn get_module_or_create(&self, name: &str) -> Option<Arc<dyn Module>>;
    fn get_render_view(&self, tag: i32) -> Option<Arc<dyn View>>;
    /// `GetRenderView(ArkUI_NodeHandle)`: the view owning `node`.
    fn get_render_view_by_node(&self, node: usize) -> Option<Arc<dyn View>>;
    fn for_each_render_view(&self, callback: &mut dyn FnMut(&Arc<dyn View>));
    fn will_destroy(&self) {}
    fn on_destroy(&self);
}

struct Views {
    registry: HashMap<i32, Option<Arc<dyn View>>>,
    handle_to_tag: HashMap<usize, i32>,
    reuse_queue: HashMap<String, Vec<Arc<dyn View>>>,
}

struct Modules {
    destroying: bool,
    registry: HashMap<String, Arc<dyn Module>>,
}

type Shadows = HashMap<i32, Option<Arc<dyn Shadow>>>;

/// `KRRenderLayerHandler`.
pub struct LayerHandler {
    root: Arc<dyn Root>,
    views: Mutex<Views>,
    modules: RwLock<Modules>,
    shadows: Mutex<Shadows>,
}

impl LayerHandler {
    /// `KRRenderLayerHandler::Init` plus the creator registries.
    pub fn new(root: Arc<dyn Root>) -> LayerHandler {
        LayerHandler {
            root,
            views: Mutex::new(Views {
                registry: HashMap::new(),
                handle_to_tag: HashMap::new(),
                reuse_queue: HashMap::new(),
            }),
            modules: RwLock::new(Modules {
                destroying: false,
                registry: HashMap::new(),
            }),
            shadows: Mutex::new(HashMap::new()),
        }
    }

    /// Pops a view from the reuse queue (`PopViewFromReuseQueue`).
    fn pop_view_from_reuse_queue(views: &mut Views, view_name: &str) -> Option<Arc<dyn View>> {
        views.reuse_queue.get_mut(view_name)?.pop()
    }

    /// `PushViewToReuseQueue`.
    fn push_view_to_reuse_queue(views: &mut Views, view: Arc<dyn View>) {
        let view_name = view.view_name();
        view.to_reuse();
        views.reuse_queue.entry(view_name).or_default().push(view);
    }

    /// `GetRenderView(tag)` without inserting a registry entry.
    fn view(&self, tag: i32) -> Option<Arc<dyn View>> {
        self.views
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .registry
            .get(&tag)
            .cloned()
            .flatten()
    }

    /// `KRRenderLayerHandler::GetModuleOrCreate` (caller holds the lock).
    fn get_module_or_create_locked(
        &self,
        modules: &mut Modules,
        module_name: &str,
    ) -> Option<Arc<dyn Module>> {
        if modules.destroying {
            return None;
        }
        // Only KRSharedPreferencesModule needs the root -> GetContext() ->
        // Config() chain.
        let mut target_module_name = module_name.to_owned();
        if module_name == "KRSharedPreferencesModule" && self.root.use_oh_shared_preferences() {
            target_module_name = "KROhSharedPreferencesModule".to_owned();
        }
        if let Some(module) = modules.registry.get(&target_module_name) {
            return Some(module.clone());
        }
        let module = crate::module_registry::create(&target_module_name)?;
        module.set_root_view(self.root.ptr(), &self.root.instance_id());
        module.set_module_name(&target_module_name);
        modules.registry.insert(target_module_name, module.clone());
        Some(module)
    }
}

impl Layer for LayerHandler {
    /// `CreateRenderView`: reuse a queued view of the same name or create one;
    /// a fresh view gets the root, its name and tag before `ToInit`.
    ///
    /// Island calls never run under the registry lock: `ToInit` /
    /// `ToRemoveFromSuperView` resolve the parent through
    /// root -> core -> this registry.
    fn create_render_view(&self, tag: i32, view_name: &str) {
        let mut views = self.views.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(views.registry.get(&tag), Some(Some(_))) {
            return;
        }
        let view = match Self::pop_view_from_reuse_queue(&mut views, view_name) {
            Some(view) => view,
            None => match view_registry::create(view_name) {
                Some(view) => {
                    drop(views);
                    view.set_root_view(self.root.ptr(), &self.root.instance_id());
                    view.set_view_name(view_name);
                    view.set_view_tag(tag);
                    view.to_init();
                    views = self.views.lock().unwrap_or_else(|p| p.into_inner());
                    views.registry.insert(tag, Some(view.clone()));
                    views.handle_to_tag.insert(view.node(), tag);
                    return;
                }
                None => {
                    kr_ffi::hilog::error(&format!(
                        "Failed to create view with name:{view_name}, tag:{tag}"
                    ));
                    return;
                }
            },
        };
        views.handle_to_tag.insert(view.node(), tag);
        views.registry.insert(tag, Some(view.clone()));
        drop(views);
        view.set_view_tag(tag);
    }

    /// `RemoveRenderView`: detach, drop the registry entry and either queue
    /// the view for reuse or destroy it two frames later (touch dispatch on
    /// 5.0.0.102+ may still reference a node that was freed immediately).
    fn remove_render_view(&self, tag: i32) {
        let view = {
            let mut views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            let Some(Some(view)) = views.registry.get(&tag).cloned() else {
                return;
            };
            views.registry.remove(&tag);
            views.handle_to_tag.remove(&view.node());
            view
        };
        view.to_remove_from_super_view();
        let reuse = view.can_reuse();
        let mut views = self.views.lock().unwrap_or_else(|p| p.into_inner());
        if reuse {
            Self::push_view_to_reuse_queue(&mut views, view);
        } else {
            drop(views);
            context_scheduler::schedule_task(
                32,
                Some(Box::new(move || {
                    context_scheduler::schedule_task_on_main_thread(
                        false,
                        Some(Box::new(move || view.to_destroy())),
                    );
                })),
            );
        }
    }

    /// `InsertSubRenderView`; parent -1 is the root content view.
    fn insert_sub_render_view(&self, parent_tag: i32, child_tag: i32, index: i32) {
        let (parent, child) = {
            let views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            (
                views.registry.get(&parent_tag).cloned().flatten(),
                views.registry.get(&child_tag).cloned().flatten(),
            )
        };
        if parent_tag == -1 {
            if let Some(child) = child {
                self.root.add_content_view(child.as_ref(), index);
            }
        } else if let (Some(parent), Some(child)) = (parent, child) {
            parent.to_insert_sub_render_view(child.as_ref(), index);
        }
    }

    /// `SetProp`.
    fn set_prop(&self, tag: i32, prop_key: &str, prop_value: Arg<'_>) {
        if let Some(view) = self.view(tag) {
            view.to_set_prop(prop_key, prop_value, None);
        }
    }

    /// `SetEvent`.
    fn set_event(&self, tag: i32, prop_key: &str, callback: RenderCallback) {
        if let Some(view) = self.view(tag) {
            view.to_set_prop(prop_key, None, Some(callback));
        }
    }

    /// `SetShadow` on the view.
    fn set_shadow(&self, tag: i32, shadow: Option<Arc<dyn Shadow>>) {
        if let Some(view) = self.view(tag) {
            view.set_shadow(shadow);
        }
    }

    /// `CalculateRenderViewSize` through the view's shadow.
    fn calculate_render_view_size(&self, tag: i32, width: f64, height: f64) -> String {
        let shadow = {
            let shadows = self.shadows.lock().unwrap_or_else(|p| p.into_inner());
            shadows.get(&tag).cloned().flatten()
        };
        match shadow {
            Some(shadow) => {
                let (w, h) = shadow.calculate_render_view_size(width, height);
                value::size_to_string(w, h)
            }
            None => "0|0".to_owned(),
        }
    }

    /// `CallViewMethod`.
    fn call_view_method(
        &self,
        tag: i32,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
    ) {
        if let Some(view) = self.view(tag) {
            view.call_method(method, params, callback);
        }
    }

    /// `CallModuleMethod`: a JSON null when the module does not exist.
    fn call_module_method(
        &self,
        sync: bool,
        module_name: &str,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Json {
        match self.get_module_or_create(module_name) {
            Some(module) => module
                .call_method(sync, method, params, callback, callback_keep_alive)
                .unwrap_or_else(Json::null),
            None => Json::null(),
        }
    }

    /// `CreateShadow`: through the Rust shadow registry.
    fn create_shadow(&self, tag: i32, view_name: &str) {
        let mut shadows = self.shadows.lock().unwrap_or_else(|p| p.into_inner());
        if shadows.contains_key(&tag) {
            return;
        }
        if let Some(shadow) = shadow_registry::create(view_name) {
            shadow.set_root_view(self.root.ptr());
            shadows.insert(tag, Some(shadow));
        }
    }

    /// `RemoveShadow`.
    fn remove_shadow(&self, tag: i32) {
        let shadow = self
            .shadows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&tag)
            .flatten();
        if let Some(shadow) = shadow {
            shadow.will_destroy();
        }
    }

    /// `SetShadowProp`.
    fn set_shadow_prop(&self, tag: i32, prop_key: &str, prop_value: Arg<'_>) {
        let shadow = {
            let shadows = self.shadows.lock().unwrap_or_else(|p| p.into_inner());
            shadows.get(&tag).cloned().flatten()
        };
        if let Some(shadow) = shadow {
            shadow.set_prop(prop_key, prop_value);
        }
    }

    /// `Shadow`.
    fn shadow(&self, tag: i32) -> Option<Arc<dyn Shadow>> {
        self.shadows
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&tag)
            .cloned()
            .flatten()
    }

    /// `CallShadowMethod`: a JSON null when the shadow does not exist.
    fn call_shadow_method(&self, tag: i32, method: &str, params: &str) -> Json {
        self.shadow(tag)
            .and_then(|shadow| shadow.call(method, params))
            .unwrap_or_else(Json::null)
    }

    /// `GetModule`: nothing once destruction started.
    fn get_module(&self, name: &str) -> Option<Arc<dyn Module>> {
        let modules = self.modules.read().unwrap_or_else(|p| p.into_inner());
        if modules.destroying {
            return None;
        }
        modules.registry.get(name).cloned()
    }

    /// `GetModuleOrCreate`.
    fn get_module_or_create(&self, name: &str) -> Option<Arc<dyn Module>> {
        if let Some(module) = self.get_module(name) {
            return Some(module);
        }
        let mut modules = self.modules.write().unwrap_or_else(|p| p.into_inner());
        self.get_module_or_create_locked(&mut modules, name)
    }

    /// `GetRenderView(tag)`.
    fn get_render_view(&self, tag: i32) -> Option<Arc<dyn View>> {
        self.view(tag)
    }

    /// `GetRenderView(handle)` through the node -> tag map.
    fn get_render_view_by_node(&self, node: usize) -> Option<Arc<dyn View>> {
        let tag = self
            .views
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .handle_to_tag
            .get(&node)
            .copied();
        tag.and_then(|tag| self.view(tag))
    }

    /// `ForEachRenderView`: iterates a snapshot so callbacks may add or
    /// remove views.
    fn for_each_render_view(&self, callback: &mut dyn FnMut(&Arc<dyn View>)) {
        let snapshot: Vec<Arc<dyn View>> = {
            let views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            views.registry.values().filter_map(|v| v.clone()).collect()
        };
        for view in &snapshot {
            callback(view);
        }
    }

    /// `WillDestroy`.
    fn will_destroy(&self) {}

    /// `OnDestroy`: modules get `WillDestroy` first so KRVsyncModule bumps
    /// its generation before views flush pending frame tasks; then views are
    /// destroyed, registries cleared, modules destroyed, reuse queue drained.
    fn on_destroy(&self) {
        let modules: Vec<Arc<dyn Module>> = {
            let mut modules = self.modules.write().unwrap_or_else(|p| p.into_inner());
            modules.destroying = true;
            modules.registry.values().cloned().collect()
        };
        for module in &modules {
            module.will_destroy();
        }
        let views: Vec<Arc<dyn View>> = {
            let views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            views.registry.values().filter_map(|v| v.clone()).collect()
        };
        for view in &views {
            // Still registered: ToRemoveFromSuperView resolves the parent
            // through the registry.
            view.to_destroy();
        }
        {
            // Views must be gone before the async remove / insert paths run again.
            let mut views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            views.registry.clear();
            views.handle_to_tag.clear();
        }
        {
            let mut modules = self.modules.write().unwrap_or_else(|p| p.into_inner());
            for module in modules.registry.values() {
                module.on_destroy();
            }
            modules.registry.clear();
        }
        let queued: Vec<Arc<dyn View>> = {
            let mut views = self.views.lock().unwrap_or_else(|p| p.into_inner());
            let queued = views.reuse_queue.values().flatten().cloned().collect();
            views.reuse_queue.clear();
            queued
        };
        for view in queued {
            view.to_destroy();
        }
    }
}

/// Whether `event_name` is a continuous sync event (fired every frame during
/// a gesture or animation and delivered synchronously). Start and end are
/// reported by the owning view. `keyboardHeightChange` is pushed once per
/// change without an end marker and is therefore not listed.
pub fn is_continuous_sync_event(event_name: &str) -> bool {
    matches!(
        event_name,
        "touchMove" | "scroll" | "pan" | "pinch" | "longPress"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::RootPtr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeRoot;

    impl Root for FakeRoot {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn ptr(&self) -> RootPtr {
            RootPtr::new(Arc::new(FakeRoot))
        }
        fn execute_mode(&self) -> i32 {
            0
        }
        fn page_name_value(&self) -> Json {
            Json::null()
        }
        fn instance_id_value(&self) -> Json {
            Json::null()
        }
        fn instance_id(&self) -> String {
            "1".into()
        }
        fn take_page_data(&self) -> Option<Json> {
            None
        }
        fn take_parsed_page_data(&self) -> Option<Json> {
            None
        }
        fn vp2px(&self, vp: f64) -> f64 {
            vp
        }
        fn px2vp(&self, px: f64) -> f64 {
            px
        }
        fn use_oh_shared_preferences(&self) -> bool {
            false
        }
        fn sync_send_event(&self, _: &str) -> bool {
            false
        }
        fn dispatch_init_state(&self, _: i32) {}
        fn on_fatal_exception(&self, _: &Json, _: &str) {}
        fn add_content_view(&self, _: &dyn View, _: i32) {}
    }

    #[derive(Default)]
    struct FakeView {
        tag: std::sync::Mutex<i32>,
        name: std::sync::Mutex<String>,
        reused: AtomicUsize,
        destroyed: AtomicUsize,
        props: std::sync::Mutex<Vec<(String, Option<i64>)>>,
        insertions: std::sync::Mutex<Vec<(usize, i32)>>,
        node: usize,
    }

    impl FakeView {
        fn new(node: usize) -> Arc<FakeView> {
            Arc::new(FakeView {
                node,
                ..Default::default()
            })
        }
    }

    impl View for FakeView {
        fn set_root_view(&self, _: RootPtr, _: &str) {}
        fn set_view_name(&self, name: &str) {
            *self.name.lock().unwrap() = name.to_owned();
        }
        fn view_name(&self) -> String {
            self.name.lock().unwrap().clone()
        }
        fn set_view_tag(&self, tag: i32) {
            *self.tag.lock().unwrap() = tag;
        }
        fn to_init(&self) {}
        fn to_destroy(&self) {
            self.destroyed.fetch_add(1, Ordering::SeqCst);
        }
        fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
            self.insertions.lock().unwrap().push((child.node(), index));
        }
        fn to_remove_from_super_view(&self) {}
        fn to_reuse(&self) {
            self.reused.fetch_add(1, Ordering::SeqCst);
        }
        fn can_reuse(&self) -> bool {
            true
        }
        fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
            let v = value.map(|v| v.to_int(0));
            let _ = event;
            self.props.lock().unwrap().push((key.to_owned(), v));
        }
        fn set_event_sync(&self, _: &str, _: bool) {}
        fn set_shadow(&self, _: Option<Arc<dyn Shadow>>) {}
        fn call_method(&self, _: &str, _: Arg<'_>, _: Option<RenderCallback>) {}
        fn on_status_bar_clicked(&self) {}
        fn node(&self) -> usize {
            self.node
        }
    }

    /// Views the fake creators handed out, in creation order.
    static CREATED: Mutex<Vec<Arc<FakeView>>> = Mutex::new(Vec::new());
    /// The view registry is process wide: one layer test at a time.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn fake_view(node: usize) -> Arc<dyn View> {
        let view = FakeView::new(node);
        CREATED.lock().unwrap_or_else(|p| p.into_inner()).push(view.clone());
        view as Arc<dyn View>
    }

    fn fake_kr_view() -> Arc<dyn View> {
        fake_view(100)
    }

    fn fake_kr_text_view() -> Arc<dyn View> {
        fake_view(200)
    }

    fn layer() -> LayerHandler {
        view_registry::clear();
        view_registry::register("KRView", fake_kr_view);
        view_registry::register("KRTextView", fake_kr_text_view);
        CREATED.lock().unwrap_or_else(|p| p.into_inner()).clear();
        LayerHandler::new(Arc::new(FakeRoot))
    }

    /// A Rust shadow that records `WillDestroy`.
    static PROBE_DESTROYED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    struct ProbeShadow;

    impl Shadow for ProbeShadow {
        fn set_root_view(&self, _: RootPtr) {}
        fn set_prop(&self, _: &str, _: Arg<'_>) {}
        fn calculate_render_view_size(&self, w: f64, h: f64) -> (f64, f64) {
            (w / 2.0, h / 2.0)
        }
        fn task_when_will_set_shadow_to_view(&self) -> Option<Box<dyn FnOnce() + Send>> {
            None
        }
        fn call(&self, _: &str, _: &str) -> Option<Json> {
            None
        }
        fn will_destroy(&self) {
            PROBE_DESTROYED.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn create_shadow_prefers_the_rust_shadow_registry() {
        let _guard = test_lock();
        fn probe() -> Arc<dyn Shadow> {
            Arc::new(ProbeShadow)
        }
        shadow_registry::clear();
        shadow_registry::register("KRShadowProbe", probe);
        PROBE_DESTROYED.store(false, Ordering::SeqCst);
        let l = layer();
        // Unknown to the registry: nothing is stored.
        l.create_shadow(1, "KRUnknownShadow");
        assert!(l.shadow(1).is_none());
        l.create_shadow(2, "KRShadowProbe");
        let shadow = l.shadow(2).expect("rust shadow");
        assert_eq!(shadow.calculate_render_view_size(10.0, 8.0), (5.0, 4.0));
        assert_eq!(l.call_shadow_method(2, "spanRect", "0").dump(), "null");
        l.remove_shadow(2);
        assert!(l.shadow(2).is_none());
        assert!(PROBE_DESTROYED.load(Ordering::SeqCst), "RemoveShadow runs WillDestroy");
        shadow_registry::clear();
    }

    fn view_of(l: &LayerHandler, tag: i32) -> Option<Arc<FakeView>> {
        let node = l.get_render_view(tag)?.node();
        CREATED
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|v| v.node == node)
            .cloned()
    }

    #[test]
    fn create_prop_insert_and_reuse_follow_the_registry_rules() {
        let _guard = test_lock();
        let l = layer();
        l.create_render_view(1, "KRView");
        l.create_render_view(2, "KRTextView");
        l.create_render_view(3, "NoSuchView");
        let v2 = view_of(&l, 2).unwrap();
        assert!(
            l.get_render_view(3).is_none(),
            "unknown view name is not registered"
        );
        assert!(l.get_render_view(1).is_some());
        assert_eq!(*view_of(&l, 1).unwrap().name.lock().unwrap(), "KRView");

        l.set_prop(1, "frame", Some(Json::int(7).as_ref()));
        l.set_prop(99, "frame", Some(Json::int(1).as_ref()));
        let props = view_of(&l, 1).unwrap().props.lock().unwrap().clone();
        assert_eq!(props, vec![("frame".to_owned(), Some(7))]);

        l.insert_sub_render_view(1, 2, 0);
        assert_eq!(
            view_of(&l, 1).unwrap().insertions.lock().unwrap()[0],
            (200, 0)
        );

        l.remove_render_view(2);
        assert!(l.get_render_view(2).is_none());
        assert_eq!(
            v2.reused.load(Ordering::SeqCst),
            1,
            "reusable views are queued"
        );

        // Same name -> pops the queued view (tag updated, not re-created).
        l.create_render_view(5, "KRTextView");
        assert_eq!(view_of(&l, 5).unwrap().node, 200);
        assert_eq!(*view_of(&l, 5).unwrap().tag.lock().unwrap(), 5);
        view_registry::clear();
    }

    #[test]
    fn on_destroy_destroys_modules_then_views_and_clears_reuse_queue() {
        let _guard = test_lock();
        let l = layer();
        l.create_render_view(1, "KRView");
        l.create_render_view(2, "KRTextView");
        let v1 = view_of(&l, 1).unwrap();
        let v2 = view_of(&l, 2).unwrap();
        l.remove_render_view(2);
        l.on_destroy();
        assert!(l.get_render_view(1).is_none());
        assert!(l.get_render_view(2).is_none());
        assert_eq!(v1.destroyed.load(Ordering::SeqCst), 1);
        assert_eq!(v2.destroyed.load(Ordering::SeqCst), 1);
        assert!(
            l.get_module_or_create("KRLogModule").is_none(),
            "destroying layer creates nothing"
        );
        assert!(l.get_module("KRLogModule").is_none());
        view_registry::clear();
    }
}
