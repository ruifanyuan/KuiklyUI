/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! NAPI module `kuikly`, ported from `cpp/napi_init.cpp`.
//!
//! S3 contract (design doc 1.2): ArkTS `KRNative.ets` resolves the exports
//! below by name at library load, so the names and argument counts in
//! [`EXPORTS`] are ABI. The property table is hand written
//! (`napi_property_descriptor`), no `#[napi]` macro. Values cross to
//! `kr-core` as `kr_json::Json` through `kr_core::arkts`; the page lifecycle
//! reaches the Rust `RootView` (`kuikly_rust/src/root.rs`) through the
//! `kr_core::host::Root` trait.
//!
//! Exception policy (design doc 2.3): `onInitRenderView` and `sendEvent*` run
//! Kotlin frames (`DidInit`, sync events) and stay plain `extern "C"` so K/N
//! exceptions unwind through Rust. The data-only entries contain Rust panics
//! (`contained`) and answer `undefined`; `arkTSCallNative` contains its own.
//!
//! Module registration: `napi_module_register` used to run from a C++
//! `__attribute__((constructor))`; here a `.init_array` entry in this object
//! does the same at `libkuikly.so` load.

use std::ffi::CStr;

use kr_ffi::bindings::napi::{napi_callback_info, napi_env, napi_value};
use kr_json::Json;

type NapiCb = unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value;

/// One S3 export: the JS name and the number of arguments the callback reads.
#[derive(Debug, Clone, Copy)]
pub struct Export {
    pub name: &'static CStr,
    pub argc: usize,
    pub method: NapiCb,
}

/// The `kuikly` module property table, in `napi_init.cpp` order.
pub const EXPORTS: [Export; 14] = [
    Export { name: c"onRenderViewSizeChanged", argc: 3, method: on_render_view_size_changed },
    Export { name: c"onDestroyRenderView", argc: 1, method: on_destroy_render_view },
    Export { name: c"onInitRenderView", argc: 10, method: on_init_render_view },
    Export { name: c"arkTSCallNative", argc: 8, method: on_arkts_call_native },
    Export { name: c"sendEvent", argc: 3, method: on_send_event },
    Export { name: c"sendEventSync", argc: 4, method: on_send_event_sync },
    Export { name: c"updateConfig", argc: 2, method: on_update_config },
    Export { name: c"OnLaunchStart", argc: 1, method: on_launch_start },
    Export { name: c"createNativeRoot", argc: 2, method: on_create_native_root },
    Export { name: c"isBackPressConsumed", argc: 2, method: is_back_press_consumed },
    Export { name: c"isKRJSON", argc: 1, method: is_krjson },
    Export { name: c"parseKRJson", argc: 1, method: parse_kr_json },
    Export { name: c"takeKRJsonRoutePayload", argc: 1, method: take_kr_json_route_payload },
    Export { name: c"krJsonWithEntry", argc: 3, method: kr_json_with_entry },
];

/// `pageData` that is neither a map nor an array nor a non-empty string
/// becomes an empty map (`onInitRenderView` normalisation).
pub fn normalize_page_data(data: Json) -> Json {
    let value = data.as_ref();
    let is_text = value.is_string();
    let units = value
        .as_utf16()
        .map(|u| u.len())
        .or_else(|| value.as_str().map(|s| s.len()))
        .unwrap_or(0);
    if !value.is_object() && !value.is_array() && (!is_text || units == 0) {
        Json::object()
    } else {
        data
    }
}

// ---- callbacks: thin so the table compiles on the host; bodies in `imp` ----

unsafe extern "C" fn on_render_view_size_changed(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_render_view_size_changed(env, info)
}
unsafe extern "C" fn on_destroy_render_view(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_destroy_render_view(env, info)
}
unsafe extern "C" fn on_init_render_view(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_init_render_view(env, info)
}
unsafe extern "C" fn on_arkts_call_native(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_arkts_call_native(env, info)
}
unsafe extern "C" fn on_send_event(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_send_event(env, info)
}
unsafe extern "C" fn on_send_event_sync(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_send_event_sync(env, info)
}
unsafe extern "C" fn on_update_config(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_update_config(env, info)
}
unsafe extern "C" fn on_launch_start(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_launch_start(env, info)
}
unsafe extern "C" fn on_create_native_root(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::on_create_native_root(env, info)
}
unsafe extern "C" fn is_back_press_consumed(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::is_back_press_consumed(env, info)
}
unsafe extern "C" fn is_krjson(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::is_krjson(env, info)
}
unsafe extern "C" fn parse_kr_json(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::parse_kr_json(env, info)
}
unsafe extern "C" fn take_kr_json_route_payload(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::take_kr_json_route_payload(env, info)
}
unsafe extern "C" fn kr_json_with_entry(env: napi_env, info: napi_callback_info) -> napi_value {
    imp::kr_json_with_entry(env, info)
}

// ---- module registration (libkuikly.so load) ----

#[cfg(target_env = "ohos")]
mod module {
    use super::*;
    use std::ptr::null_mut;
    use kr_ffi::bindings::napi::{napi_module, napi_module_register, napi_property_descriptor};

    /// `Init`: defines the S3 properties and caches the main thread loop
    /// (`KRMainThread::Export`). Also registers the Rust modules and the
    /// kr-perf platform before the first page (`bridge::modules::init`).
    unsafe extern "C" fn init(env: napi_env, exports: napi_value) -> napi_value {
        crate::bridge::modules::init();
        let descriptors: Vec<napi_property_descriptor> = EXPORTS
            .iter()
            .map(|export| napi_property_descriptor {
                utf8name: export.name.as_ptr(),
                name: null_mut(),
                method: Some(export.method),
                getter: None,
                setter: None,
                value: null_mut(),
                attributes: kr_ffi::bindings::napi::napi_property_attributes_napi_default,
                data: null_mut(),
            })
            .collect();
        // SAFETY: all pointers live for the call; the table has `descriptors.len()` entries.
        let status = unsafe {
            kr_ffi::bindings::napi::napi_define_properties(
                env,
                exports,
                descriptors.len(),
                descriptors.as_ptr(),
            )
        };
        if status != kr_ffi::bindings::napi::napi_status_napi_ok {
            kr_ffi::hilog::error(&format!("napi Init: napi_define_properties failed, status={status}"));
        }
        let status = kr_thread::main_thread::export(env);
        if status != kr_ffi::bindings::napi::napi_status_napi_ok {
            kr_ffi::hilog::error(&format!("KRMainThread::Export failed, status={status}"));
        }
        kr_ffi::hilog::info("[KRBridge] napi module kuikly registered (Rust napi_init)");
        exports
    }

    /// `napi_module` holds raw pointers; the module registry reads it after
    /// registration and never mutates it.
    struct SyncModule(std::cell::UnsafeCell<napi_module>);
    unsafe impl Sync for SyncModule {}

    static MODULE: SyncModule = SyncModule(std::cell::UnsafeCell::new(napi_module {
        nm_version: 1,
        nm_flags: 0,
        nm_filename: std::ptr::null(),
        nm_register_func: Some(init),
        nm_modname: c"kuikly".as_ptr(),
        nm_priv: null_mut(),
        reserved: [null_mut(); 4],
    }));

    unsafe extern "C" fn register_module() {
        // SAFETY: `MODULE` is a static with the documented layout; the
        // registry only reads it.
        unsafe { napi_module_register(MODULE.0.get()) };
    }

    /// Runs `napi_module_register` when `libkuikly.so` is loaded (the C++
    /// version used `__attribute__((constructor))`).
    #[link_section = ".init_array"]
    #[used]
    static REGISTER: [unsafe extern "C" fn(); 1] = [register_module];
}

#[cfg(not(target_env = "ohos"))]
mod imp {
    //! Host stand-ins: no ArkVM on the host.
    use super::*;

    macro_rules! stub {
        ($($name:ident),* $(,)?) => {
            $(#[allow(non_snake_case, unused_variables, clippy::missing_safety_doc)]
            pub(super) unsafe fn $name(env: napi_env, info: napi_callback_info) -> napi_value {
                let _ = (env, info);
                std::ptr::null_mut()
            })*
        };
    }
    stub!(
        on_render_view_size_changed,
        on_destroy_render_view,
        on_init_render_view,
        on_arkts_call_native,
        on_send_event,
        on_send_event_sync,
        on_update_config,
        on_launch_start,
        on_create_native_root,
        is_back_press_consumed,
        is_krjson,
        parse_kr_json,
        take_kr_json_route_payload,
        kr_json_with_entry,
    );
}

#[cfg(target_env = "ohos")]
mod imp {
    use std::ffi::CString;
    use std::ptr::null_mut;

    use kr_ffi::bindings::napi as n;
    use kr_ffi::bindings::media;
    use kr_core::arkts;
    use crate::root::RootView;
    use kr_core::context::ContextParams;
    use kr_core::core::InitState;
    use kr_core::render_manager::{RenderManager, RootHandle};

    use super::*;

    const OK: n::napi_status = n::napi_status_napi_ok;

    /// `KRBackPressState`.
    const BACK_PRESS_UNDEFINED: i32 = 0;
    const BACK_PRESS_CONSUMED: i32 = 1;
    const BACK_PRESS_NOT_CONSUMED: i32 = 2;

    /// Reads up to `N` arguments; returns the values and the actual count.
    fn args<const N: usize>(
        env: napi_env,
        info: napi_callback_info,
    ) -> Result<([napi_value; N], usize), n::napi_status> {
        let mut values = [null_mut::<n::napi_value__>(); N];
        let mut argc = N;
        // SAFETY: `values` has `N` entries, the out-pointers are valid.
        let status = unsafe {
            n::napi_get_cb_info(env, info, &mut argc, values.as_mut_ptr(), null_mut(), null_mut())
        };
        if status != OK {
            return Err(status);
        }
        Ok((values, argc))
    }

    fn throw(env: napi_env, code: &CStr, message: &CStr) -> napi_value {
        // SAFETY: both strings are static.
        unsafe { n::napi_throw_error(env, code.as_ptr(), message.as_ptr()) };
        null_mut()
    }

    fn int32_value(env: napi_env, value: i32) -> napi_value {
        let mut out = null_mut();
        // SAFETY: valid out-pointer.
        unsafe { n::napi_create_int32(env, value, &mut out) };
        out
    }

    fn boolean_value(env: napi_env, value: bool) -> napi_value {
        let mut out = null_mut();
        // SAFETY: valid out-pointer.
        unsafe { n::napi_get_boolean(env, value, &mut out) };
        out
    }

    /// `getNApiArgsStdU16String`.
    fn string_utf16(env: napi_env, value: napi_value) -> Vec<u16> {
        let mut units = 0usize;
        // SAFETY: length query with a NULL buffer.
        if unsafe { n::napi_get_value_string_utf16(env, value, null_mut(), 0, &mut units) } != OK
            || units == 0
        {
            return Vec::new();
        }
        let mut buffer = vec![0u16; units + 1];
        let mut copied = 0usize;
        // SAFETY: `buffer` has room for `units + 1` units as napi requires.
        if unsafe { n::napi_get_value_string_utf16(env, value, buffer.as_mut_ptr(), units + 1, &mut copied) } != OK {
            return Vec::new();
        }
        buffer.truncate(copied);
        buffer
    }

    /// `getNApiArgsAsciiStdString`: UTF-16 read, then narrowed (instance ids
    /// and map keys are ASCII).
    fn ascii_string(env: napi_env, value: napi_value) -> String {
        string_utf16(env, value).into_iter().map(|u| u as u8 as char).collect()
    }

    /// `getNApiArgsStdString`.
    fn string_utf8(env: napi_env, value: napi_value) -> String {
        let mut len = 0usize;
        // SAFETY: length query with a NULL buffer.
        if unsafe { n::napi_get_value_string_utf8(env, value, null_mut(), 0, &mut len) } != OK || len == 0 {
            return String::new();
        }
        let mut buffer = vec![0u8; len + 1];
        // SAFETY: `buffer` has room for `len + 1` bytes (NAPI writes the terminator).
        let status = unsafe {
            n::napi_get_value_string_utf8(env, value, buffer.as_mut_ptr().cast(), len + 1, &mut len)
        };
        if status != OK {
            return String::new();
        }
        buffer.truncate(len);
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn int32(env: napi_env, value: napi_value) -> i32 {
        let mut out = 0;
        // SAFETY: plain value read.
        unsafe { n::napi_get_value_int32(env, value, &mut out) };
        out
    }

    fn double(env: napi_env, value: napi_value) -> f64 {
        let mut out = 0.0;
        // SAFETY: plain value read.
        unsafe { n::napi_get_value_double(env, value, &mut out) };
        out
    }

    fn boolean(env: napi_env, value: napi_value) -> bool {
        let mut out = false;
        // SAFETY: plain value read.
        unsafe { n::napi_get_value_bool(env, value, &mut out) };
        out
    }

    fn type_of(env: napi_env, value: napi_value) -> n::napi_valuetype {
        let mut ty = n::napi_valuetype_napi_undefined;
        // SAFETY: plain type query (NULL is rejected by napi).
        unsafe { n::napi_typeof(env, value, &mut ty) };
        ty
    }

    /// `NapiValue::ToRenderValue()`; a value without a JSON form reads as null.
    fn to_json(env: napi_env, value: napi_value) -> Json {
        // SAFETY: live napi value on the ArkTS thread.
        unsafe { arkts::napi_value_to_json(env.cast(), value.cast()) }.unwrap_or_else(Json::null)
    }

    fn to_json_opt(env: napi_env, value: napi_value) -> Option<Json> {
        // SAFETY: as above.
        unsafe { arkts::napi_value_to_json(env.cast(), value.cast()) }
    }

    fn to_napi(env: napi_env, value: &Json) -> napi_value {
        // SAFETY: `value` lives for the call.
        unsafe { arkts::json_to_napi_value(env.cast(), Some(value.as_ref())) }
            .unwrap_or_else(null_mut)
            .cast()
    }

    /// Contains a Rust panic: logged, then `undefined` (design doc 2.3).
    fn contained(body: impl FnOnce() -> napi_value) -> napi_value {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
            Ok(value) => value,
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "<non-string panic payload>".to_string());
                kr_ffi::hilog::error(&format!("[KRBridge] Rust panic in napi entry (contained): {msg}"));
                null_mut()
            }
        }
    }

    /// A strong reference to the root of `instance_id`, or `None` when the
    /// page has no root yet.
    fn acquire(env: napi_env, instance_id: napi_value) -> Option<RootHandle> {
        let id = ascii_string(env, instance_id);
        RenderManager::global().acquire(&id)
    }

    /// The page root behind a handle, downcast to the Rust `RootView`.
    fn root_view(root: &RootHandle) -> Option<std::sync::Arc<RootView>> {
        root.0
            .as_any()
            .downcast_ref::<crate::root::RootRef>()
            .expect("the instance table only holds RootRef roots")
            .root_view()
    }


    pub(super) unsafe fn on_render_view_size_changed(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([instance_id, width, height, ..], _)) = args::<3>(env, info) else {
                return throw(env, c"-1000", c"napi_get_cb_info error");
            };
            let width = double(env, width);
            let height = double(env, height);
            match acquire(env, instance_id) {
                Some(root) => {
                    if let Some(root) = root_view(&root) {
                        root.on_render_view_size_changed(width as f32, height as f32);
                    }
                    int32_value(env, 1)
                }
                None => throw(env, c"-1006", c"renderView is nil when get render view"),
            }
        })
    }

    pub(super) unsafe fn on_destroy_render_view(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([instance_id, ..], _)) = args::<1>(env, info) else {
                return throw(env, c"-1000", c"napi_get_cb_info error");
            };
            let id = ascii_string(env, instance_id);
            if let Some(root) = acquire(env, instance_id).and_then(|root| root_view(&root)) {
                root.will_destroy(&id);
            }
            null_mut()
        })
    }

    pub(super) unsafe fn on_init_render_view(env: napi_env, info: napi_callback_info) -> napi_value {
        // Runs Kotlin (DidInit): no panic containment, like the C++ entry.
        let Ok((
            [instance_id, page_name, context_code, execute_mode, page_data, width, height, config, ui_context, resources, ..],
            _,
        )) = args::<10>(env, info)
        else {
            return throw(env, c"-1000", c"napi_get_cb_info error");
        };
        let instance_id_value = to_json(env, instance_id);
        let page_name = to_json(env, page_name);
        let context_code = CString::new(string_utf8(env, context_code)).unwrap_or_default();
        let execute_mode = int32(env, execute_mode);
        let page_data = normalize_page_data(to_json(env, page_data));
        let width = double(env, width);
        let height = double(env, height);
        let config = to_json(env, config);
        let id_utf8 = ascii_string(env, instance_id);
        let Some(root) = RenderManager::global().acquire(&id_utf8) else {
            return throw(env, c"-1006", c"renderView is nil when get render view");
        };

        let mut ui_context_handle: n::ArkUI_ContextHandle = null_mut();
        // SAFETY: live napi object / valid out-pointer (the C++ entry also
        // ignored the status).
        unsafe { n::OH_ArkUI_GetContextFromNapiValue(env, ui_context, &mut ui_context_handle) };
        // SAFETY: live napi object.
        let native_resources =
            unsafe { media::OH_ResourceManager_InitNativeResourceManager(env.cast(), resources.cast()) };
        let launch_time = RenderManager::global().launch_start_time(&id_utf8);

        let Some(root) = root_view(&root) else {
            return throw(env, c"-1006", c"renderView is nil when get render view");
        };
        let context = ContextParams::new(
            Some(page_name.as_ref()),
            Some(page_data.as_ref()),
            Some(instance_id_value.as_ref()),
            Some(config.as_ref()),
            context_code.to_str().unwrap_or_default(),
            execute_mode,
        );
        root.init(
            context,
            ui_context_handle.cast(),
            native_resources.cast(),
            width as f32,
            height as f32,
            launch_time,
        );
        null_mut()
    }

    pub(super) unsafe fn on_arkts_call_native(env: napi_env, info: napi_callback_info) -> napi_value {
        let Ok((mut values, argc)) = args::<8>(env, info) else {
            return throw(env, c"-1000", c"napi_get_cb_info error");
        };
        // SAFETY: `values` holds `argc` live napi values; panics contained inside.
        unsafe { arkts::handle_arkts_call_native(env.cast(), values.as_mut_ptr().cast(), argc) };
        null_mut()
    }

    /// `sendEvent` / `sendEventSync` share the body; `sync_flag` carries the
    /// explicit 4th argument of `sendEventSync`.
    unsafe fn send_event(env: napi_env, info: napi_callback_info, sync_flag: bool) -> napi_value {
        let Ok((values, _)) = args::<4>(env, info) else {
            return throw(env, c"-1000", c"ArkTSOnSendEvent napi_get_cb_info error");
        };
        let [instance_id, event, data, sync, ..] = values;
        let event = to_json(env, event);
        let data = to_json_opt(env, data);
        let Some(root) = acquire(env, instance_id) else {
            return null_mut();
        };
        let Some(root) = root_view(&root) else {
            return int32_value(env, 1);
        };
        let Some(core) = root.core() else {
            return int32_value(env, 1);
        };
        let event_name = event.as_ref().to_string_lossy();
        if event_name == "viewDidAppear" {
            root.dispatch_init_state(InitState::Resume);
        } else if event_name == "viewDidDisappear" {
            root.dispatch_init_state(InitState::Pause);
        }
        let need_sync = if sync_flag {
            boolean(env, sync)
        } else {
            RootView::sync_send_event(&event_name)
        };
        core.send_event(event, data, need_sync);
        int32_value(env, 1)
    }

    pub(super) unsafe fn on_send_event(env: napi_env, info: napi_callback_info) -> napi_value {
        send_event(env, info, false)
    }

    pub(super) unsafe fn on_send_event_sync(env: napi_env, info: napi_callback_info) -> napi_value {
        send_event(env, info, true)
    }

    pub(super) unsafe fn on_update_config(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([instance_id, config, ..], _)) = args::<2>(env, info) else {
                return throw(env, c"-1000", c"napi_get_cb_info error");
            };
            let config = to_json(env, config);
            match acquire(env, instance_id) {
                Some(root) => {
                    if let Some(root) = root_view(&root) {
                        root.update_config(&config);
                    }
                }
                None => kr_ffi::hilog::error("Config update failed, no render view"),
            }
            null_mut()
        })
    }

    pub(super) unsafe fn on_launch_start(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([instance_id, ..], _)) = args::<1>(env, info) else {
                return throw(env, c"-1000", c"napi_get_cb_info error");
            };
            RenderManager::global().on_launch_start(&ascii_string(env, instance_id));
            null_mut()
        })
    }

    pub(super) unsafe fn on_create_native_root(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([content, instance_id, ..], _)) = args::<2>(env, info) else {
                return null_mut();
            };
            let mut content_handle: n::ArkUI_NodeContentHandle = null_mut();
            // SAFETY: live napi object / valid out-pointer.
            unsafe { n::OH_ArkUI_GetNodeContentFromNapiValue(env, content, &mut content_handle) };
            let id = ascii_string(env, instance_id);
            if id.is_empty() || content_handle.is_null() {
                return null_mut();
            }
            if RenderManager::global().acquire(&id).is_none() {
                let root = RootView::create(content_handle.cast(), &id);
                RenderManager::global().insert(&id, root);
            }
            null_mut()
        })
    }

    pub(super) unsafe fn is_back_press_consumed(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let mut result = int32_value(env, BACK_PRESS_UNDEFINED);
            let Ok(([instance_id, ..], _)) = args::<2>(env, info) else {
                throw(env, c"-1000", c"napi_get_cb_info error");
                return result;
            };
            if let Some(root) = acquire(env, instance_id) {
                let consumed = root_view(&root).and_then(|root| root.core())
                    .and_then(|core| kr_modules::back_press_module(&core))
                    .map(|module| module.is_back_consumed())
                    .unwrap_or(false);
                result = int32_value(
                    env,
                    if consumed { BACK_PRESS_CONSUMED } else { BACK_PRESS_NOT_CONSUMED },
                );
            }
            result
        })
    }

    pub(super) unsafe fn is_krjson(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([value, ..], argc)) = args::<1>(env, info) else {
                return null_mut();
            };
            // SAFETY: live napi value.
            let wrapped = argc == 1 && unsafe { arkts::try_unwrap_krjson(env.cast(), value.cast()) }.is_some();
            boolean_value(env, wrapped)
        })
    }

    pub(super) unsafe fn parse_kr_json(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([value, ..], argc)) = args::<1>(env, info) else {
                return null_mut();
            };
            if argc != 1 || type_of(env, value) != n::napi_valuetype_napi_string {
                return null_mut();
            }
            let text = string_utf8(env, value);
            match Json::parse(&text) {
                Ok(parsed) if !parsed.as_ref().is_null() => to_napi(env, &parsed),
                _ => null_mut(),
            }
        })
    }

    pub(super) unsafe fn take_kr_json_route_payload(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([token, ..], argc)) = args::<1>(env, info) else {
                return null_mut();
            };
            if argc != 1 {
                return null_mut();
            }
            // SAFETY: live napi value.
            unsafe { arkts::take_route_payload(env.cast(), token.cast()) }.cast()
        })
    }

    /// A new `KRJsonValue` with the members of `value` plus `key = entry`
    /// (`value` is shared and never mutated). Values that are not wrappers
    /// come back unchanged.
    pub(super) unsafe fn kr_json_with_entry(env: napi_env, info: napi_callback_info) -> napi_value {
        contained(|| {
            let Ok(([value, key, entry, ..], argc)) = args::<3>(env, info) else {
                return null_mut();
            };
            if argc != 3 {
                return null_mut();
            }
            // SAFETY: live napi values.
            let Some(source) = (unsafe { arkts::try_unwrap_krjson(env.cast(), value.cast()) }) else {
                return value;
            };
            if !source.as_ref().is_object() {
                return value;
            }
            let key = string_utf16(env, key);
            let entry = string_utf16(env, entry);
            let source = source.as_ref();
            let mut result = Json::object();
            for index in 0..source.size() {
                let Some(member) = source.key_at(index) else { continue };
                if member == key {
                    continue;
                }
                if let Some(value) = source.value_at(index) {
                    result.object_put_utf16(member, &value.retain());
                }
            }
            result.object_put_utf16(&key, &Json::string_utf16(&entry));
            to_napi(env, &result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPECTED: [(&str, usize); 14] = [
        ("onRenderViewSizeChanged", 3),
        ("onDestroyRenderView", 1),
        ("onInitRenderView", 10),
        ("arkTSCallNative", 8),
        ("sendEvent", 3),
        ("sendEventSync", 4),
        ("updateConfig", 2),
        ("OnLaunchStart", 1),
        ("createNativeRoot", 2),
        ("isBackPressConsumed", 2),
        ("isKRJSON", 1),
        ("parseKRJson", 1),
        ("takeKRJsonRoutePayload", 1),
        ("krJsonWithEntry", 3),
    ];

    #[test]
    fn export_table_matches_the_s3_contract() {
        let actual: Vec<(&str, usize)> = EXPORTS
            .iter()
            .map(|e| (e.name.to_str().unwrap(), e.argc))
            .collect();
        assert_eq!(actual, EXPECTED);
        let names: std::collections::HashSet<&str> = actual.iter().map(|(n, _)| *n).collect();
        assert_eq!(names.len(), EXPORTS.len(), "export names are unique");
    }

    #[test]
    fn every_export_is_declared_in_index_d_ts() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../cpp/types/index.d.ts");
        let dts = std::fs::read_to_string(path).expect("types/index.d.ts");
        for export in &EXPORTS {
            let name = export.name.to_str().unwrap();
            let declaration = format!("export const {name}:");
            assert!(dts.contains(&declaration), "{name} missing from types/index.d.ts");
        }
    }

    #[test]
    fn normalize_page_data_matches_the_cpp_entry() {
        let object = Json::parse(r#"{"a":1}"#).unwrap();
        let array = Json::parse("[1]").unwrap();
        assert!(normalize_page_data(object).as_ref().is_object());
        assert!(normalize_page_data(array).as_ref().is_array());
        let text = Json::string_utf16("page".encode_utf16().collect::<Vec<u16>>().as_slice());
        assert_eq!(normalize_page_data(text).as_ref().to_string_lossy(), "page");
        for empty in [Json::null(), Json::int(7), Json::bool_(false), Json::string("")] {
            assert!(normalize_page_data(empty).as_ref().is_object());
        }
    }
}
