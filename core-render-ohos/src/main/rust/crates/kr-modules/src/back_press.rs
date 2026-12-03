//! `expand/modules/back_press/KRBackPressModule.{h,cpp}`.

use std::sync::atomic::{AtomicBool, Ordering};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::ModuleBase;

pub const NAME: &str = "KRBackPressModule";
const METHOD_BACK_HANDLE: &str = "backHandle";

/// `KRBackPressState` (napi_init.cpp `isBackPressConsumed`).
pub const STATE_UNDEFINED: i32 = 0;
pub const STATE_CONSUMED: i32 = 1;
pub const STATE_NOT_CONSUMED: i32 = 2;

/// Remembers whether Kotlin consumed the last back press.
#[derive(Default)]
pub struct BackPressModule {
    base: ModuleBase,
    is_back_consumed: AtomicBool,
}

impl BackPressModule {
    pub fn is_back_consumed(&self) -> bool {
        self.is_back_consumed.load(Ordering::SeqCst)
    }

    /// `BackHandle`: `{"consumed": 1}` marks the press as consumed.
    fn back_handle(&self, params: Arg<'_>) {
        let consumed = Json::parse(&value::to_string(params))
            .ok()
            .and_then(|obj| {
                obj.as_ref()
                    .get("consumed")
                    .map(|v| v.to_double(0.0) as i64)
            })
            .unwrap_or(0);
        self.is_back_consumed.store(consumed == 1, Ordering::SeqCst);
    }
}

impl Module for BackPressModule {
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
        params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        if method == METHOD_BACK_HANDLE {
            self.back_handle(params);
        }
        Some(Json::null())
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_consumed(module: &BackPressModule, params: &str) {
        let params = Json::string(params);
        let _ = module.call_method(
            false,
            METHOD_BACK_HANDLE,
            Some(params.as_ref()),
            None,
            false,
        );
    }

    #[test]
    fn back_handle_reads_the_consumed_flag() {
        let module = BackPressModule::default();
        assert!(!module.is_back_consumed());
        set_consumed(&module, r#"{"consumed":1}"#);
        assert!(module.is_back_consumed());
        set_consumed(&module, r#"{"consumed":0}"#);
        assert!(!module.is_back_consumed());
        set_consumed(&module, "not json");
        assert!(!module.is_back_consumed());
    }
}
