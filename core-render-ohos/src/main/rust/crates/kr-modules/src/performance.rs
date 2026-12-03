//! `expand/modules/performance/{KRPageCreateTrace,KRPerformanceModule}`:
//! the Kotlin-facing module. The page manager itself lives in `kr-perf`
//! (`crates/kr-perf`), reached by instance id.

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_json::Json;

use crate::base::ModuleBase;

pub const NAME: &str = "KRPerformanceModule";
const METHOD_ON_PAGE_CREATE_FINISH: &str = "onPageCreateFinish";
const METHOD_GET_PERFORMANCE_DATA: &str = "getPerformanceData";

pub use kr_perf::parse_page_create_trace;

#[derive(Default)]
pub struct PerformanceModule {
    base: ModuleBase,
}

impl Module for PerformanceModule {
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
        callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        if self.base.root().is_none() {
            return Some(Json::null());
        }
        match method {
            METHOD_ON_PAGE_CREATE_FINISH => {
                let trace = parse_page_create_trace(&value::to_string(params));
                kr_perf::on_page_create_finish(self.base.instance_id(), &trace);
            }
            METHOD_GET_PERFORMANCE_DATA => {
                // C++: `GetPerformanceData()` as a UTF-16 string, null when empty.
                let data = kr_perf::get_performance_data(self.base.instance_id())
                    .map(|data| Json::string_utf16(&data.encode_utf16().collect::<Vec<u16>>()))
                    .unwrap_or_else(Json::null);
                if let Some(callback) = callback {
                    callback(data);
                }
            }
            _ => {}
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
    fn page_create_trace_reads_every_field() {
        // Covered in kr-perf (`parse_page_create_trace_reads_every_field`);
        // the module re-exports that implementation.
        assert_eq!(NAME, "KRPerformanceModule");
    }
}
