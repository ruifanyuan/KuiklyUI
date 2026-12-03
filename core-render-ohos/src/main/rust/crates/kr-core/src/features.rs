//! Port of `core/KRRenderFactories.h` / `KRFeatureRegistry.h`: the default
//! (native) feature plus a registry for optional feature modules.

use std::sync::{Arc, RwLock};

use kr_json::Json;

use crate::context::ExecuteMode;

/// One feature module (`NativeFeature` is the built-in default).
pub trait Feature: Send + Sync {
    /// `kMode` + `CreateMode()`: the execute mode this feature provides.
    fn execute_mode(&self, _mode: i32) -> Option<ExecuteMode> {
        None
    }
    /// `PreparePageDataForKotlin`: return a rewritten object, or `None` to
    /// keep `page_data` (the input is never mutated in place).
    fn prepare_page_data(&self, _page_data: &Json) -> Option<Json> {
        None
    }
    /// `RegisterModules`.
    fn register_modules(&self) {}
    /// `IKRRenderNativeContextHandler::InitContext` / `OnInit` hooks.
    fn init_context(&self) {}
}

static FEATURES: RwLock<Vec<Arc<dyn Feature>>> = RwLock::new(Vec::new());

/// Adds a feature ahead of the built-in defaults (call before the first
/// page is created).
pub fn register(feature: Arc<dyn Feature>) {
    FEATURES
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .push(feature);
}

/// Snapshot of the registered features.
pub fn registry() -> Vec<Arc<dyn Feature>> {
    FEATURES.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// `ExecuteModeFactory::Create(mode)`.
pub fn create_execute_mode(features: &[Arc<dyn Feature>], mode: i32) -> Option<ExecuteMode> {
    features.iter().find_map(|f| f.execute_mode(mode))
}

/// `RegisterFeatureModules`.
pub fn register_modules() {
    for feature in registry() {
        feature.register_modules();
    }
}

/// `IKRRenderNativeContextHandler::InitContext` through the features.
pub fn init_context() {
    for feature in registry() {
        feature.init_context();
    }
}

/// `kuikly::features::PreparePageDataForKotlin`: only objects are offered
/// to the features (as in the C++ registry).
pub fn prepare_page_data_for_kotlin(page_data: Option<&Json>) -> Option<Json> {
    let page_data = page_data?;
    if !page_data.as_ref().is_object() {
        return Some(page_data.clone());
    }
    let mut current = page_data.clone();
    for feature in registry() {
        if let Some(next) = feature.prepare_page_data(&current) {
            current = next;
        }
    }
    Some(current)
}
