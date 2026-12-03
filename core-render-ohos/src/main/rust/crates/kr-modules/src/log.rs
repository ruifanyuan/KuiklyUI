//! `expand/modules/log/KRLogModule.{h,cpp}`.

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::{log_with_tag, ModuleBase, LOG_DEBUG, LOG_ERROR, LOG_INFO};

pub const NAME: &str = "KRLogModule";
/// ArkTS module that receives logs when no C/C++ log adapter is set.
const ARKTS_LOG_MODULE: &str = "KRLogModuleArkTS";
const METHOD_LOG_INFO: &str = "logInfo";
const METHOD_LOG_DEBUG: &str = "logDebug";
const METHOD_LOG_ERROR: &str = "logError";

#[derive(Default)]
pub struct LogModule {
    base: ModuleBase,
}

/// `FindTag`: the text between `[KLog][` and the next `]:`.
pub fn find_tag(msg: &str) -> &str {
    const PREFIX: &str = "[KLog][";
    const SUFFIX: &str = "]:";
    let Some(start) = msg.find(PREFIX) else {
        return "";
    };
    let body_start = start + PREFIX.len();
    let Some(end) = msg[body_start..].find(SUFFIX) else {
        return "";
    };
    &msg[body_start..body_start + end]
}

impl LogModule {
    fn log(&self, level: i32, params: Arg<'_>) {
        let msg = value::to_string(params);
        log_with_tag(level, find_tag(&msg), &msg);
    }
}

impl Module for LogModule {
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
        // With a C/C++ adapter installed logs go straight to it; otherwise
        // they are forwarded to the ArkTS log module (asynchronously).
        if ModuleBase::has_custom_log_adapter() {
            match method {
                METHOD_LOG_INFO => self.log(LOG_INFO, params),
                METHOD_LOG_DEBUG => self.log(LOG_DEBUG, params),
                METHOD_LOG_ERROR => self.log(LOG_ERROR, params),
                _ => {}
            }
        } else {
            self.base
                .call_arkts_method_on(ARKTS_LOG_MODULE, method, params, None, false, false);
        }
        Some(Json::null())
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_tag_extracts_the_klog_tag() {
        assert_eq!(find_tag("x [KLog][MyTag]: hello"), "MyTag");
        assert_eq!(find_tag("[KLog][no close"), "");
        assert_eq!(find_tag("plain"), "");
    }
}
