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

//! The public C API of the external prop handlers (S2,
//! `api/include/Kuikly/Kuikly.h`): `KRRenderViewSetExternalPropHandler(V2)`
//! store the business function pointers in `kr_core::external_prop`, which
//! every view consults for props it does not handle; `KRRenderViewGetNodeHandle`
//! resolves `(instanceId, tag)` through the instance table and the layer.
//! Same names and C signatures as the C++ globals they replace.

use std::os::raw::{c_int, c_void};
use std::sync::Arc;

use kr_core::external_prop::{
    self, AnyDataBridge, KRAnyData, OnResetProp, OnResetPropV2, OnSetProp, OnSetPropV2,
};

use super::guarded;

extern "C-unwind" {
    fn KRBridge_AnyDataFromJson(json: u64) -> KRAnyData;
    fn KRAnyDataDestroy(data: KRAnyData);
}

/// `KRAnyData*` records for the handlers, built by the C ABI next door.
struct AnyData;

impl AnyDataBridge for AnyData {
    fn json_to_any_data(&self, json: u64) -> KRAnyData {
        // SAFETY: `json` is a live word (or INVALID).
        unsafe { KRBridge_AnyDataFromJson(json) }
    }

    fn drop_any_data(&self, data: KRAnyData) {
        // SAFETY: `data` came from `from_json`.
        unsafe { KRAnyDataDestroy(data) }
    }
}

/// Installs the `KRAnyData` bridge (idempotent; called from napi `Init`).
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]  // only the OHOS napi Init calls it
pub(crate) fn init() {
    external_prop::set_any_data_bridge(Arc::new(AnyData));
}

/// `KRRenderViewSetExternalPropHandler` (V1).
#[no_mangle]
pub extern "C-unwind" fn KRRenderViewSetExternalPropHandler(set: Option<OnSetProp>, reset: Option<OnResetProp>) {
    external_prop::set_handlers(set, reset);
}

/// `KRRenderViewSetExternalPropHandlerV2`.
#[no_mangle]
pub extern "C-unwind" fn KRRenderViewSetExternalPropHandlerV2(
    set: Option<OnSetPropV2>,
    reset: Option<OnResetPropV2>,
) {
    external_prop::set_handlers_v2(set, reset);
}

/// `KRRenderViewGetNodeHandle(instanceId, tag)`: the ArkUI node of `tag`
/// on the page, or NULL. Main thread.
#[no_mangle]
pub extern "C-unwind" fn KRRenderViewGetNodeHandle(instance_id: u64, tag: c_int) -> *mut c_void {
    guarded(
        || {
            assert_main_thread("KRRenderViewGetNodeHandle");
            let id = instance_id.to_string();
            kr_core::render_manager::RenderManager::global()
                .acquire(&id)
                .and_then(|root| root.0.get_view(tag))
                .map_or(std::ptr::null_mut(), |view| view.node() as *mut c_void)
        },
        std::ptr::null_mut,
    )
}

/// `KREnsureMainThread`: a wrong thread is a programming error.
fn assert_main_thread(function: &str) {
    if !kr_thread::main_thread::is_current_on_main_thread() {
        // The loop thread is only known after the napi Export; before it
        // every caller runs on the ArkVM thread anyway.
        if kr_thread::main_thread::is_exported() {
            kr_ffi::hilog::error(&format!("Main Thread Check Failed. {function}"));
            panic!("Main Thread Check Failed: {function}");
        }
    }
}
