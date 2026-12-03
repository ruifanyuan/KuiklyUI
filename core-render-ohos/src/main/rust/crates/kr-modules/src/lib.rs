//! Kotlin-facing modules (`expand/modules/*` in C++), implemented in Rust
//! on top of the `Module` trait from `kr-core`. Every module keeps the C++
//! method names, parameter shapes and callback semantics: Kotlin addresses
//! them by string (`IKuiklyRenderContextHandler` module-name constants).
//!
//! Platform services (ArkTS forwarding, the log adapter, context
//! directories) stay behind the narrow `KRCppModule_*` entry points in
//! `bridge/kr_cpp_modules.h`; NDK calls (`OH_NativeVSync_*`,
//! `OH_Preferences*`, pixelmap) go through `kr-ffi`. The page performance
//! manager is `kr-perf`, reached by instance id.

pub mod back_press;
pub mod base;
pub mod cache;
pub mod calendar;
pub mod codec;
pub mod ffi;
pub mod file;
pub mod forward;
pub mod log;
pub mod log_test;
pub mod network;
pub mod performance;
pub mod preferences;
pub mod vsync;

use std::sync::Arc;

use kr_core::host::Module;
use kr_core::module_registry::{self, FORWARD_MODULE_NAME};

/// Registers every built-in module under the exact name used by Kotlin
/// (`expand/modules/ModulesRegisterEntry.h`). Idempotent.
pub fn register_all() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        register(FORWARD_MODULE_NAME, || {
            Arc::new(forward::ForwardArkTSModule::default())
        });
        register(cache::NAME, || {
            cache::MemoryCacheModule::new_shared() as Arc<dyn Module>
        });
        register(log::NAME, || Arc::new(log::LogModule::default()));
        register(
            network::NAME,
            || Arc::new(network::NetworkModule::default()),
        );
        register(preferences::SHARED_PREFERENCES_NAME, || {
            Arc::new(preferences::SharedPreferencesModule::default())
        });
        register(codec::NAME, || Arc::new(codec::CodecModule));
        register(calendar::NAME, || Arc::new(calendar::CalendarModule));
        register(performance::NAME, || {
            Arc::new(performance::PerformanceModule::default())
        });
        register(back_press::NAME, || {
            Arc::new(back_press::BackPressModule::default())
        });
        register(log_test::NAME, || {
            Arc::new(log_test::LogTestModule::default())
        });
        register(preferences::OH_SHARED_PREFERENCES_NAME, || {
            Arc::new(preferences::OhSharedPreferencesModule::default())
        });
        register(file::NAME, || Arc::new(file::FileModule::default()));
        register(vsync::NAME, || {
            vsync::VsyncModule::new_shared() as Arc<dyn Module>
        });
    });
}

fn register(name: &'static str, creator: module_registry::ModuleCreator) {
    module_registry::register(name, creator);
}

/// Downcasts a registry module to its concrete Rust type (the Rust
/// replacement for `std::dynamic_pointer_cast<KRXxxModule>`).
pub fn downcast<T: 'static>(module: Arc<dyn Module>) -> Option<Arc<T>> {
    if !(module.as_ref() as &dyn std::any::Any).is::<T>() {
        return None;
    }
    // SAFETY: `module` is an `Arc<dyn Module>` whose value has type `T`
    // (checked above); the raw pointer addresses that value, so the new
    // `Arc<T>` owns the same allocation.
    Some(unsafe { Arc::from_raw(Arc::into_raw(module) as *const T) })
}

/// The `KRMemoryCacheModule` of a layer (created on first use).
pub fn memory_cache(core: &kr_core::core::RenderCore) -> Option<Arc<cache::MemoryCacheModule>> {
    downcast(core.get_module_or_create(cache::NAME)?)
}

/// The `KRNetworkModule` of a layer (created on first use).
pub fn network_module(core: &kr_core::core::RenderCore) -> Option<Arc<network::NetworkModule>> {
    downcast(core.get_module_or_create(network::NAME)?)
}

/// The `KRBackPressModule` of a layer when it exists.
pub fn back_press_module(
    core: &kr_core::core::RenderCore,
) -> Option<Arc<back_press::BackPressModule>> {
    downcast(core.get_module(back_press::NAME)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_module_name_matches_the_cpp_registry() {
        register_all();
        let names = module_registry::registered_names();
        for name in [
            FORWARD_MODULE_NAME,
            "KRMemoryCacheModule",
            "KRLogModule",
            "KRNetworkModule",
            "KRSharedPreferencesModule",
            "KRCodecModule",
            "KRCalendarModule",
            "KRPerformanceModule",
            "KRBackPressModule",
            "KRLogTestModule",
            "KROhSharedPreferencesModule",
            "KRFileModule",
            "KRVsyncModule",
        ] {
            assert!(names.contains(&name), "{name} missing");
        }
        assert_eq!(names.len(), 13);
        assert!(
            module_registry::create("KRTextViewModule").is_some(),
            "forward fallback"
        );
    }
}
