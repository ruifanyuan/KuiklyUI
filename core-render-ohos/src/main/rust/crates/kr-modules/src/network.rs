//! `expand/modules/network/KRNetworkModule.{h,cpp}`: the ArkTS network
//! module behind `KRNetworkModule` (`FetchFileByDownloadOrCache`).

use std::sync::Arc;

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::Arg;
use kr_json::Json;

use crate::base::ModuleBase;

pub const NAME: &str = "KRNetworkModule";
const METHOD_FETCH_FILE: &str = "FetchFileByDownloadOrCache";

#[derive(Default)]
pub struct NetworkModule {
    base: ModuleBase,
}

impl NetworkModule {
    /// `FetchFileByDownloadOrCache(cdn_url, callback)`: async; the callback
    /// receives the local file path (or null) once the download finished.
    pub fn fetch_file_by_download_or_cache(&self, cdn_url: &str, callback: Option<RenderCallback>) {
        let url = crate::base::utf16(cdn_url);
        self.base.call_arkts_method_on(
            NAME,
            METHOD_FETCH_FILE,
            Some(url.as_ref()),
            callback,
            false,
            false,
        );
    }
}

/// Wraps a `KRNetworkModule` handle for callers that only hold the layer
/// (`kr_modules::network_module`).
pub fn fetch_file(module: &Arc<NetworkModule>, url: &str, callback: Option<RenderCallback>) {
    module.fetch_file_by_download_or_cache(url, callback);
}

impl Module for NetworkModule {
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
        // KRNetworkModule inherits KRForwardArkTSModule::CallMethod.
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
