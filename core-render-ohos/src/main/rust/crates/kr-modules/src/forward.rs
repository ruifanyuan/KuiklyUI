//! `expand/modules/forward/KRForwardArkTSModule.{h,cpp}`: the module every
//! unknown Kotlin module name resolves to; each call goes to the ArkTS
//! module registered under the same name.

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::Arg;
use kr_json::Json;

use crate::base::ModuleBase;

#[derive(Default)]
pub struct ForwardArkTSModule {
    base: ModuleBase,
}

impl Module for ForwardArkTSModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root_view(root, instance_id);
    }
    fn set_module_name(&self, name: &str) {
        self.base.set_module_name(name);
    }
    fn call_method(
        &self,
        sync: bool,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Option<Json> {
        if sync {
            self.base
                .sync_call_arkts_method(method, params, callback, callback_keep_alive)
        } else {
            self.base
                .call_arkts_method(method, params, callback, callback_keep_alive)
        }
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}
