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

//! The Native <-> ArkTS channel, ported from `manager/KRArkTSManager.{h,cpp}`,
//! `foundation/ark_ts.cpp`, `foundation/type/KRRenderValueNapi.cpp`,
//! `utils/KRNapiHandleScope.h` and `foundation/KRCallbackData.h`.
//!
//! Three kinds of state:
//! - process wide: the ArkTS callback reference registered by ArkTS
//!   (`arkTSCallNative(Register)`), the ArkTS view-name registry and the
//!   route-payload tokens behind `KRJsonValue.toJSON`;
//! - per page: [`CallbackStore`] on `RenderCore` (`method_arg_callback_map_`),
//!   holding the callbacks handed to ArkTS until it fires them back;
//! - per call: napi values, which never outlive the handle scope opened by
//!   [`call_arkts_method`] except through the `napi_ref`s the snapshot
//!   manager keeps.
//!
//! Threading: every napi entry runs on the ArkTS main thread. Callers on
//! other threads use [`call_module_method`], which hops through
//! `context_scheduler::schedule_task_on_main_thread`.

use std::collections::{HashMap, HashSet};
use std::os::raw::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kr_json::{Json, JsonRef};

use crate::callback::RenderCallback;
use crate::value::Arg;

/// `KRNativeCallArkTSMethod`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum NativeMethod {
    Unknown = 0,
    CallModuleMethod = 1,
    CreateView = 2,
    CreateArkUINode = 3,
    SetViewProp = 4,
    SetViewEvent = 5,
    CallViewMethod = 6,
    RemoveView = 7,
    SetViewSize = 8,
    DidMoveToParentView = 9,
}

impl NativeMethod {
    /// The method id ArkTS receives (`KRNativeCallArkTSMethod`); `Unknown`
    /// for anything else.
    pub fn from_raw(id: i32) -> NativeMethod {
        match id {
            1 => NativeMethod::CallModuleMethod,
            2 => NativeMethod::CreateView,
            3 => NativeMethod::CreateArkUINode,
            4 => NativeMethod::SetViewProp,
            5 => NativeMethod::SetViewEvent,
            6 => NativeMethod::CallViewMethod,
            7 => NativeMethod::RemoveView,
            8 => NativeMethod::SetViewSize,
            9 => NativeMethod::DidMoveToParentView,
            _ => NativeMethod::Unknown,
        }
    }
}

/// `KRArkTSCallNativeMethod` (ArkTS -> Native).
pub const CALL_GENERAL: i64 = 0;
pub const CALL_REGISTER: i64 = 1;
pub const CALL_FIRE_CALLBACK: i64 = 2;
pub const CALL_KEYBOARD_HEIGHT_CHANGE: i64 = 3;
pub const CALL_FIRE_VIEW_EVENT: i64 = 4;

/// `KRGenralMessageKind::RegisterCreateor`.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
const MESSAGE_REGISTER_CREATOR: i64 = 0;

/// Maximum nesting of an ArkTS object converted to JSON (`kMaxBridgeDepth`).
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
const MAX_BRIDGE_DEPTH: i32 = 256;

// ---------------------------------------------------------------------------
// Per-page callback records (`KRArkTsCallbackWrapper` + `method_arg_callback_map_`)
// ---------------------------------------------------------------------------

struct CallbackEntry {
    callback: RenderCallback,
    keep_alive: bool,
    prefers_raw_napi_value: bool,
}

/// `KRRenderView::method_arg_callback_map_`: callbacks handed to ArkTS with
/// a call, keyed by the id ArkTS echoes back in `FireCallback`.
#[derive(Default)]
pub struct CallbackStore {
    next_id: u64,
    map: HashMap<String, CallbackEntry>,
}

impl CallbackStore {
    /// `GenerateArgCallbackId`: registers `callback` and returns its id.
    pub fn generate_id(&mut self, callback: RenderCallback, keep_alive: bool, prefers_raw: bool) -> String {
        self.next_id += 1;
        let id = self.next_id.to_string();
        self.map.insert(
            id.clone(),
            CallbackEntry {
                callback,
                keep_alive,
                prefers_raw_napi_value: prefers_raw,
            },
        );
        id
    }

    /// `GetArgCallback`: a one-shot callback is removed, a keep-alive one
    /// stays for the next call. Returns the callback and its raw-value flag.
    pub fn take(&mut self, id: &str) -> Option<(RenderCallback, bool)> {
        let entry = self.map.get(id)?;
        let result = (entry.callback.clone(), entry.prefers_raw_napi_value);
        if !entry.keep_alive {
            self.map.remove(id);
        }
        Some(result)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }


    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Route payload tokens (`KRJsonValue.toJSON` -> `takeKRJsonRoutePayload`)
// ---------------------------------------------------------------------------

struct RouteEntry {
    value: Json,
    expires_at: Instant,
    /// Registrations not yet taken; the entry is erased when the last one is
    /// taken or it expires.
    pending: u32,
}

/// `g_krjson_route_payloads`: page data handed to the ArkTS router without
/// serialising it. `toJSON` runs on every `JSON.stringify` of a wrapper, so
/// one entry per value carries a pending count.
#[derive(Default)]
pub struct RoutePayloads {
    next_id: u64,
    map: HashMap<String, RouteEntry>,
}

impl RoutePayloads {
    const MAX_AGE: Duration = Duration::from_secs(60);

    fn prune_expired(&mut self, now: Instant) {
        self.map.retain(|_, entry| entry.expires_at >= now);
    }

    /// `RegisterKRJSONRoutePayload`: the token for `value` (the same token
    /// while an entry for that value is still pending).
    pub fn register(&mut self, value: &Json) -> String {
        let now = Instant::now();
        self.prune_expired(now);
        let existing = self
            .map
            .iter_mut()
            .find(|(_, entry)| entry.value.raw() == value.raw())
            .map(|(token, entry)| {
                entry.expires_at = now + Self::MAX_AGE;
                entry.pending += 1;
                token.clone()
            });
        if let Some(token) = existing {
            return token;
        }
        self.next_id += 1;
        let token = format!(
            "{}-{}",
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()),
            self.next_id
        );
        self.map.insert(
            token.clone(),
            RouteEntry {
                value: value.clone(),
                expires_at: now + Self::MAX_AGE,
                pending: 1,
            },
        );
        token
    }

    /// `TakeKRJSONRoutePayloadByToken`: an owned copy, `None` when the token
    /// is unknown or expired.
    pub fn take(&mut self, token: &str) -> Option<Json> {
        let now = Instant::now();
        self.prune_expired(now);
        let entry = self.map.get_mut(token)?;
        if entry.pending > 1 {
            entry.pending -= 1;
            return Some(entry.value.clone());
        }
        Some(self.map.remove(token)?.value)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }


    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
fn route_payloads() -> std::sync::MutexGuard<'static, RoutePayloads> {
    static ROUTE_PAYLOADS: OnceLock<Mutex<RoutePayloads>> = OnceLock::new();
    ROUTE_PAYLOADS
        .get_or_init(|| Mutex::new(RoutePayloads::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------
// ArkTS view-name registry (`KRArkTSViewNameRegistry`)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ViewNames {
    v1: HashSet<String>,
    v2: HashSet<String>,
}

static VIEW_NAMES: Mutex<Option<ViewNames>> = Mutex::new(None);

/// `AddViewName` from `arkTSCallNative(General, RegisterCreateor, name, version)`.
pub fn register_view_name(name: &str, version: i64) {
    let mut guard = VIEW_NAMES.lock().unwrap_or_else(|p| p.into_inner());
    let names = guard.get_or_insert_with(ViewNames::default);
    if version == 1 {
        names.v1.insert(name.to_owned());
    } else if version == 2 {
        names.v2.insert(name.to_owned());
    }
}

/// `KindOfView`: 0 not an ArkTS view, 1 V1 (`KRForwardArkTSView`), 2 V2.
pub fn view_kind(name: &str) -> i32 {
    let guard = VIEW_NAMES.lock().unwrap_or_else(|p| p.into_inner());
    let Some(names) = guard.as_ref() else {
        return 0;
    };
    if names.v1.contains(name) {
        1
    } else if names.v2.contains(name) {
        2
    } else {
        0
    }
}

// ---------------------------------------------------------------------------
// Module calls with the main-thread hop (`IKRRenderModuleExport::ToCallArkTSMethod`,
// `KRCppModule_CallArkTSMethod`)
// ---------------------------------------------------------------------------

/// Result of one `CallArkTSMethod`.
#[derive(Default)]
pub struct ArkTSResult {
    /// The ArkTS return value (`None` when the call failed or only a node
    /// was requested).
    pub value: Option<Json>,
    /// `ArkUI_NodeHandle` of a `CreateArkUINode` answer.
    pub node: *mut c_void,
    /// `ArkUI_NodeContentHandle` of a `CreateArkUINode` answer.
    pub content: *mut c_void,
}

/// One `KRArkTSManager::CallArkTSMethod` request. Main thread only.
pub struct ArkTSCall<'a> {
    pub method: NativeMethod,
    pub instance_id: Arg<'a>,
    /// `arg0..arg4`; `None` crosses as JS `null`.
    pub args: [Arg<'a>; 5],
    pub callback: Option<RenderCallback>,
    pub callback_keep_alive: bool,
    /// `arg_prefers_raw_napi_value`: the callback receives the raw napi
    /// value (PixelMap / drawable) as an opaque box instead of JSON.
    pub arg_prefers_raw_napi_value: bool,
    /// Ask for the ArkUI node / NodeContent of the answer instead of its value.
    pub return_node: bool,
}

/// `KRArkTSManager::CallArkTSMethod`. Main thread; the ArkTS callback may
/// answer synchronously through `handle_arkts_call_native`.
pub fn call_arkts_method(call: ArkTSCall<'_>) -> ArkTSResult {
    #[cfg(target_env = "ohos")]
    {
        napi::call_arkts_method(call)
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = call;
        ArkTSResult::default()
    }
}

/// `ToCallArkTSMethod(sync, module, method, params, callback, keep_alive)`
/// for a module: `CallModuleMethod` on `instance_id`. Safe from the context
/// thread: the call is scheduled to the main thread. `sync` blocks until the
/// ArkTS result is in (main thread: runs inline). Returns `None` for an
/// async call, a failed call, or when no ArkTS callback was registered.
pub fn call_module_method(
    instance_id: &Json,
    module: &str,
    method: &str,
    params: Arg<'_>,
    callback: Option<RenderCallback>,
    callback_keep_alive: bool,
    sync: bool,
) -> Option<Json> {
    let call = ModuleCall {
        module: utf16(module),
        method: utf16(method),
        params: params.map(JsonRef::retain),
        callback,
        callback_keep_alive,
    };
    if !sync {
        let instance_id = instance_id.clone();
        let task = Box::new(move || {
            call_arkts_method(call.make_call(&instance_id));
        });
        crate::scheduler::context_scheduler::schedule_task_on_main_thread(false, Some(task));
        return None;
    }
    let result = Arc::new(Mutex::new(None));
    let task = {
        let result = Arc::clone(&result);
        let instance_id = instance_id.clone();
        Box::new(move || {
            let value = call_arkts_method(call.make_call(&instance_id)).value;
            *result.lock().unwrap_or_else(|p| p.into_inner()) = value;
        })
    };
    crate::scheduler::context_scheduler::schedule_task_on_main_thread(true, Some(task));
    let value = result.lock().unwrap_or_else(|p| p.into_inner()).take();
    value
}

/// The owned arguments of a module call, moved into the main-thread task.
struct ModuleCall {
    module: Json,
    method: Json,
    params: Option<Json>,
    callback: Option<RenderCallback>,
    callback_keep_alive: bool,
}

impl ModuleCall {
    fn make_call<'a>(&'a self, instance_id: &'a Json) -> ArkTSCall<'a> {
        ArkTSCall {
            method: NativeMethod::CallModuleMethod,
            instance_id: Some(instance_id.as_ref()),
            args: [
                Some(self.module.as_ref()),
                Some(self.method.as_ref()),
                self.params.as_ref().map(Json::as_ref),
                None,
                None,
            ],
            callback: self.callback.clone(),
            callback_keep_alive: self.callback_keep_alive,
            arg_prefers_raw_napi_value: false,
            return_node: false,
        }
    }
}

/// `KRRenderValue::Make(std::u16string)`.
fn utf16(text: &str) -> Json {
    Json::string_utf16(&text.encode_utf16().collect::<Vec<u16>>())
}

/// `GetEnv()`: the napi env the ArkTS callback was registered on.
pub fn env() -> *mut c_void {
    #[cfg(target_env = "ohos")]
    {
        napi::registered_callback().map_or(std::ptr::null_mut(), |c| c.env as *mut c_void)
    }
    #[cfg(not(target_env = "ohos"))]
    {
        std::ptr::null_mut()
    }
}

// ---------------------------------------------------------------------------
// NAPI layer (libkuikly.so only; the host has no ArkVM)
// ---------------------------------------------------------------------------

#[cfg(target_env = "ohos")]
pub(crate) mod napi {
    #![allow(non_upper_case_globals)]

    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;
    use std::ptr;

    use kr_ffi::bindings::napi::*;
    use kr_ffi::json::KRJSON_INVALID;
    use kr_json::{Json, JsonRef, JsonType};

    use super::*;

    const KRJSON_WRAP_MAGIC: u32 = 0x4B52_4A53; // 'KRJS'
    const ROUTE_PAYLOAD_TOKEN_KEY: &CStr = c"__kuiklyKRJsonPayloadId";
    const KRJSON_TYPE_TAG: napi_type_tag = napi_type_tag {
        lower: 0x4B75_696B_6C79_4A53,
        upper: 0x4F4E_5772_6170_4B52,
    };

    // ---- KRNapiHandleScope ----

    /// `KRNapiHandleScope`: pairs `napi_open_handle_scope` / `napi_close_handle_scope`.
    pub(super) struct HandleScope {
        env: napi_env,
        scope: Option<napi_handle_scope>,
    }

    impl HandleScope {
        pub(super) fn new(env: napi_env) -> HandleScope {
            let mut scope: napi_handle_scope = ptr::null_mut();
            let opened = !env.is_null()
                && unsafe { napi_open_handle_scope(env, &mut scope) } == napi_status_napi_ok
                && !scope.is_null();
            HandleScope {
                env,
                scope: opened.then_some(scope),
            }
        }
    }

    impl Drop for HandleScope {
        fn drop(&mut self) {
            if let Some(scope) = self.scope {
                unsafe { napi_close_handle_scope(self.env, scope) };
            }
        }
    }

    // ---- KRCallbackData ----

    /// `KRCallbackData`: the ArkTS closure registered through
    /// `arkTSCallNative(Register)`, kept alive by a reference of count 1.
    #[derive(Clone, Copy)]
    pub(super) struct RegisteredCallback {
        pub env: napi_env,
        pub callback_ref: napi_ref,
    }

    // Only read on the ArkTS main thread; the static just owns the slot.
    unsafe impl Send for RegisteredCallback {}
    unsafe impl Sync for RegisteredCallback {}

    static ARKTS_CALLBACK: Mutex<Option<RegisteredCallback>> = Mutex::new(None);

    pub(super) fn registered_callback() -> Option<RegisteredCallback> {
        *ARKTS_CALLBACK.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn register_callback(callback: RegisteredCallback) {
        let mut slot = ARKTS_CALLBACK.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = Some(callback);
        }
    }

    // ---- small helpers ----

    pub(super) fn arg(args: *mut napi_value, index: usize) -> napi_value {
        // SAFETY: `args` has `argc` entries and `index < argc` (checked by callers).
        unsafe { *args.add(index) }
    }

    pub(crate) fn type_of(env: napi_env, value: napi_value) -> napi_valuetype {
        let mut ty = napi_valuetype_napi_undefined;
        // SAFETY: `value` is a live napi value (or NULL, which napi_typeof rejects).
        unsafe {
            napi_typeof(env, value, &mut ty);
        }
        ty
    }

    pub(crate) fn is_null_or_undefined(env: napi_env, value: napi_value) -> bool {
        matches!(type_of(env, value), napi_valuetype_napi_null | napi_valuetype_napi_undefined)
    }

    /// `ArkTS::GetStringUTF16`.
    pub(crate) fn string_utf16(env: napi_env, value: napi_value) -> Vec<u16> {
        let mut units = 0usize;
        // SAFETY: length query with a NULL buffer.
        if unsafe { napi_get_value_string_utf16(env, value, ptr::null_mut(), 0, &mut units) } != napi_status_napi_ok
            || units == 0
        {
            return Vec::new();
        }
        let mut buffer = vec![0u16; units + 1];
        // SAFETY: `buffer` has room for `units + 1` units as napi requires.
        let status = unsafe {
            napi_get_value_string_utf16(env, value, buffer.as_mut_ptr(), units + 1, &mut units)
        };
        if status != napi_status_napi_ok {
            return Vec::new();
        }
        buffer.truncate(units);
        buffer
    }

    /// `ArkTS::GetString` (UTF-8).
    fn string_utf8(env: napi_env, value: napi_value) -> String {
        let mut len = 0usize;
        // SAFETY: length query with a NULL buffer.
        if unsafe { napi_get_value_string_utf8(env, value, ptr::null_mut(), 0, &mut len) } != napi_status_napi_ok
            || len == 0
        {
            return String::new();
        }
        let mut buffer = vec![0u8; len + 1];
        // SAFETY: `buffer` has room for `len + 1` bytes (NAPI writes the terminator).
        let status = unsafe {
            napi_get_value_string_utf8(
                env,
                value,
                buffer.as_mut_ptr() as *mut c_char,
                len + 1,
                &mut len,
            )
        };
        if status != napi_status_napi_ok {
            return String::new();
        }
        buffer.truncate(len);
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn int32(env: napi_env, value: napi_value) -> i32 {
        let mut out = 0i32;
        // SAFETY: plain value read.
        unsafe {
            napi_get_value_int32(env, value, &mut out);
        }
        out
    }

    fn double(env: napi_env, value: napi_value) -> f64 {
        let mut out = 0f64;
        // SAFETY: plain value read.
        unsafe {
            napi_get_value_double(env, value, &mut out);
        }
        out
    }

    pub(crate) fn array_element(env: napi_env, array: napi_value, index: u32) -> napi_value {
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: `array` is a JS array; a failed read leaves NULL.
        unsafe {
            napi_get_element(env, array, index, &mut out);
        }
        out
    }

    fn array_length(env: napi_env, array: napi_value) -> u32 {
        let mut len = 0u32;
        // SAFETY: plain length read.
        unsafe {
            napi_get_array_length(env, array, &mut len);
        }
        len
    }

    pub(crate) fn object_property(env: napi_env, object: napi_value, key: &str) -> napi_value {
        let key = CString::new(key).unwrap_or_default();
        let mut key_value: napi_value = ptr::null_mut();
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: both strings live for the calls.
        unsafe {
            napi_create_string_utf8(env, key.as_ptr(), key.as_bytes().len(), &mut key_value);
            napi_get_property(env, object, key_value, &mut out);
        }
        out
    }

    // ---- KRJsonValue wrapper (`WrapKRJSON` / `TryUnwrapKRJSON`) ----

    /// `KRJSONWrap`: one retained reference owned by the JS object.
    struct JsonWrap {
        magic: u32,
        value: Json,
    }

    unsafe extern "C" fn finalize_json_wrap(_env: napi_env, data: *mut c_void, _hint: *mut c_void) {
        // SAFETY: `data` is the `Box<JsonWrap>` from `wrap_krjson`, delivered once.
        drop(unsafe { Box::from_raw(data as *mut JsonWrap) });
    }

    fn wrap_value(env: napi_env, info: napi_callback_info, argc: usize, args: *mut napi_value) -> Option<&'static Json> {
        if env.is_null() {
            return None;
        }
        let mut this: napi_value = ptr::null_mut();
        let mut argc = argc;
        // SAFETY: reads the callback `this` and at most `argc` arguments.
        if unsafe { napi_get_cb_info(env, info, &mut argc, args, &mut this, ptr::null_mut()) } != napi_status_napi_ok
            || this.is_null()
        {
            return None;
        }
        let mut matches = false;
        // SAFETY: type-tag check on the JS `this`.
        if unsafe { napi_check_object_type_tag(env, this, &KRJSON_TYPE_TAG, &mut matches) } != napi_status_napi_ok
            || !matches
        {
            return None;
        }
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: unwraps the pointer stored by `napi_wrap`.
        if unsafe { napi_unwrap(env, this, &mut raw) } != napi_status_napi_ok || raw.is_null() {
            return None;
        }
        // SAFETY: the wrap lives as long as the JS object; the magic guards
        // against a foreign object carrying our type tag.
        let wrap = unsafe { &*(raw as *const JsonWrap) };
        (wrap.magic == KRJSON_WRAP_MAGIC).then_some(&wrap.value)
    }

    fn undefined(env: napi_env) -> napi_value {
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: creates a singleton value.
        unsafe {
            napi_get_undefined(env, &mut out);
        }
        out
    }

    fn from_krjson(env: napi_env, value: &Json) -> napi_value {
        to_napi(env, Some(value.as_ref())).unwrap_or_else(|| undefined(env))
    }

    /// `MakeNapiFromKRJSON` for a BORROWED child word (INVALID -> undefined).
    fn from_raw_child(env: napi_env, raw: u64) -> napi_value {
        // SAFETY: `raw` is a BORROWED child word valid while its parent lives.
        match unsafe { JsonRef::from_borrowed(raw) } {
            Some(child) => from_krjson(env, &child.retain()),
            None => undefined(env),
        }
    }

    unsafe extern "C" fn json_get(env: napi_env, info: napi_callback_info) -> napi_value {
        let mut args: [napi_value; 1] = [ptr::null_mut()];
        let Some(value) = wrap_value(env, info, 1, args.as_mut_ptr()) else {
            return undefined(env);
        };
        let key = string_utf16(env, args[0]);
        if key.is_empty() || type_of(env, args[0]) != napi_valuetype_napi_string || value.as_ref().ty() != JsonType::Object
        {
            return undefined(env);
        }
        let child = value.as_ref().get_utf16(&key).map(|c| c.raw()).unwrap_or(KRJSON_INVALID);
        from_raw_child(env, child)
    }

    unsafe extern "C" fn json_has(env: napi_env, info: napi_callback_info) -> napi_value {
        let mut args: [napi_value; 1] = [ptr::null_mut()];
        let value = wrap_value(env, info, 1, args.as_mut_ptr());
        let has = value.is_some_and(|v| {
            let key = string_utf16(env, args[0]);
            type_of(env, args[0]) == napi_valuetype_napi_string
                && v.as_ref().ty() == JsonType::Object
                && v.as_ref().get_utf16(&key).is_some()
        });
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: creates a boolean value.
        unsafe {
            napi_get_boolean(env, has, &mut out);
        }
        out
    }

    unsafe extern "C" fn json_at(env: napi_env, info: napi_callback_info) -> napi_value {
        let mut args: [napi_value; 1] = [ptr::null_mut()];
        let Some(value) = wrap_value(env, info, 1, args.as_mut_ptr()) else {
            return undefined(env);
        };
        let index = int32(env, args[0]);
        if args[0].is_null() || index < 0 || value.as_ref().ty() != JsonType::Array {
            return undefined(env);
        }
        let child = value.as_ref().at(index as usize).map(|c| c.raw()).unwrap_or(KRJSON_INVALID);
        from_raw_child(env, child)
    }

    unsafe extern "C" fn json_to_json_string(env: napi_env, info: napi_callback_info) -> napi_value {
        let text = wrap_value(env, info, 0, ptr::null_mut())
            .map(|v| v.dump())
            .unwrap_or_default();
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: `text` lives for the call; napi copies it.
        unsafe {
            napi_create_string_utf8(env, text.as_ptr() as *const c_char, text.len(), &mut out);
        }
        out
    }

    /// `toJSON`: hands the router a token it exchanges for the wrapped value.
    unsafe extern "C" fn json_to_json(env: napi_env, info: napi_callback_info) -> napi_value {
        let mut out: napi_value = ptr::null_mut();
        let Some(value) = wrap_value(env, info, 0, ptr::null_mut()) else {
            return out;
        };
        // SAFETY: creates an empty object.
        if unsafe { napi_create_object(env, &mut out) } != napi_status_napi_ok {
            return ptr::null_mut();
        }
        let token = route_payloads().register(value);
        let mut token_value: napi_value = ptr::null_mut();
        // SAFETY: both strings live for the calls.
        let ok = unsafe {
            napi_create_string_utf8(env, token.as_ptr() as *const c_char, token.len(), &mut token_value)
                == napi_status_napi_ok
                && napi_set_named_property(env, out, ROUTE_PAYLOAD_TOKEN_KEY.as_ptr(), token_value)
                    == napi_status_napi_ok
        };
        if ok {
            out
        } else {
            ptr::null_mut()
        }
    }

    unsafe extern "C" fn json_type(env: napi_env, info: napi_callback_info) -> napi_value {
        let ty = wrap_value(env, info, 0, ptr::null_mut())
            .map_or(kr_ffi::json::KRJSON_NULL, |v| v.as_ref().ty() as i32);
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: creates an int32 value.
        unsafe {
            napi_create_int32(env, ty, &mut out);
        }
        out
    }

    unsafe extern "C" fn json_size(env: napi_env, info: napi_callback_info) -> napi_value {
        let size = wrap_value(env, info, 0, ptr::null_mut()).map_or(0.0, |v| v.as_ref().size() as f64);
        let mut out: napi_value = ptr::null_mut();
        // SAFETY: creates a double value.
        unsafe {
            napi_create_double(env, size, &mut out);
        }
        out
    }

    /// `WrapKRJSON`: a JS object `{get, has, at, toJSONString, toJSON, type, size}`
    /// wrapping one retained reference to `value` (arrays / objects cross
    /// the bridge wrapped, never deep-copied into ArkVM).
    pub(super) fn wrap_krjson(env: napi_env, value: &Json) -> napi_value {
        let mut result: napi_value = ptr::null_mut();
        if env.is_null() || unsafe { napi_create_object(env, &mut result) } != napi_status_napi_ok {
            kr_ffi::kr_log_error!("stage=wrap_create_object_failed");
            return ptr::null_mut();
        }
        let wrap = Box::into_raw(Box::new(JsonWrap {
            magic: KRJSON_WRAP_MAGIC,
            value: value.clone(),
        })) as *mut c_void;
        // SAFETY: `wrap` is a fresh box; napi hands it to the finalizer once.
        if unsafe { napi_wrap(env, result, wrap, Some(finalize_json_wrap), ptr::null_mut(), ptr::null_mut()) }
            != napi_status_napi_ok
        {
            kr_ffi::kr_log_error!("stage=wrap_napi_wrap_failed");
            drop(unsafe { Box::from_raw(wrap as *mut JsonWrap) });
            return ptr::null_mut();
        }
        // SAFETY: tags the object we just created.
        unsafe {
            napi_type_tag_object(env, result, &KRJSON_TYPE_TAG);
        }
        let descriptors: [napi_property_descriptor; 7] = [
            descriptor(c"get", json_get, false),
            descriptor(c"has", json_has, false),
            descriptor(c"at", json_at, false),
            descriptor(c"toJSONString", json_to_json_string, false),
            descriptor(c"toJSON", json_to_json, false),
            descriptor(c"type", json_type, true),
            descriptor(c"size", json_size, true),
        ];
        // SAFETY: `descriptors` is a contiguous array of live descriptors.
        if unsafe { napi_define_properties(env, result, descriptors.len(), descriptors.as_ptr()) }
            != napi_status_napi_ok
        {
            kr_ffi::kr_log_error!("stage=wrap_define_properties_failed");
            return ptr::null_mut();
        }
        result
    }

    type NapiCb = unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value;

    fn descriptor(name: &CStr, method: NapiCb, getter: bool) -> napi_property_descriptor {
        napi_property_descriptor {
            utf8name: name.as_ptr(),
            name: ptr::null_mut(),
            method: if getter { None } else { Some(method) },
            getter: getter.then_some(method),
            setter: None,
            value: ptr::null_mut(),
            attributes: napi_property_attributes_napi_default,
            data: ptr::null_mut(),
        }
    }

    /// `TryUnwrapKRJSON`: the retained value behind a `KRJsonValue` object.
    pub(super) fn try_unwrap_krjson(env: napi_env, value: napi_value) -> Option<Json> {
        if env.is_null() || value.is_null() || type_of(env, value) != napi_valuetype_napi_object {
            return None;
        }
        let mut matches = false;
        // SAFETY: type-tag check on a live object.
        if unsafe { napi_check_object_type_tag(env, value, &KRJSON_TYPE_TAG, &mut matches) } != napi_status_napi_ok
            || !matches
        {
            return None;
        }
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: unwraps the pointer stored by `wrap_krjson`.
        if unsafe { napi_unwrap(env, value, &mut raw) } != napi_status_napi_ok || raw.is_null() {
            return None;
        }
        // SAFETY: the wrap lives as long as the JS object.
        let wrap = unsafe { &*(raw as *const JsonWrap) };
        (wrap.magic == KRJSON_WRAP_MAGIC).then(|| wrap.value.clone())
    }

    /// `TakeKRJSONRoutePayload(env, token)` -> `WrapKRJSON(value)`.
    pub(super) fn take_route_payload(env: napi_env, token: napi_value) -> napi_value {
        if env.is_null() || token.is_null() || type_of(env, token) != napi_valuetype_napi_string {
            return undefined(env);
        }
        let token = string_utf8(env, token);
        match route_payloads().take(&token) {
            Some(value) => wrap_krjson(env, &value),
            None => undefined(env),
        }
    }

    // ---- ArkTS value -> KRJSON (`FromNapi`) ----

    /// `json::NewIntIfSafeIntegral`: JS integers within +-2^53 keep integer form.
    fn int_if_safe_integral(d: f64) -> Json {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if d.is_finite() && d.trunc() == d && d.abs() <= MAX_SAFE_INTEGER {
            Json::int(d as i64)
        } else {
            Json::double(d)
        }
    }

    /// `NapiValue::ToRenderValue()`: walks an ArkTS value into a JSON tree.
    /// `KRJsonValue` wrappers come back as their retained value; array
    /// buffers become bytes; nested numbers keep integer form.
    pub(super) fn from_napi(env: napi_env, value: napi_value) -> Json {
        from_napi_depth(env, value, 0)
    }

    fn from_napi_depth(env: napi_env, value: napi_value, depth: i32) -> Json {
        if depth > MAX_BRIDGE_DEPTH {
            return Json::null();
        }
        if let Some(wrapped) = try_unwrap_krjson(env, value) {
            return wrapped;
        }
        match type_of(env, value) {
            napi_valuetype_napi_boolean => {
                let mut b = false;
                // SAFETY: plain value read.
                unsafe {
                    napi_get_value_bool(env, value, &mut b);
                }
                Json::bool_(b)
            }
            napi_valuetype_napi_number => {
                // Top-level numbers stay double as before; inside containers
                // integral numbers keep JSON integer form (JSON.stringify parity).
                let d = double(env, value);
                if depth > 0 {
                    int_if_safe_integral(d)
                } else {
                    Json::double(d)
                }
            }
            napi_valuetype_napi_string => Json::string_utf16(&string_utf16(env, value)),
            napi_valuetype_napi_object => {
                let mut is_array_buffer = false;
                // SAFETY: type checks on a live object.
                unsafe {
                    napi_is_arraybuffer(env, value, &mut is_array_buffer);
                }
                if is_array_buffer {
                    let mut data: *mut c_void = ptr::null_mut();
                    let mut size = 0usize;
                    // SAFETY: the buffer belongs to `value`, which lives for the copy.
                    unsafe {
                        napi_get_arraybuffer_info(env, value, &mut data, &mut size);
                    }
                    let bytes: &[u8] = if data.is_null() || size == 0 {
                        &[]
                    } else {
                        // SAFETY: `size` bytes readable while `value` is alive.
                        unsafe { std::slice::from_raw_parts(data as *const u8, size) }
                    };
                    return Json::bytes(bytes);
                }
                let mut is_typed = false;
                // SAFETY: as above.
                unsafe {
                    napi_is_typedarray(env, value, &mut is_typed);
                }
                if is_typed {
                    let mut typed_type = napi_typedarray_type_napi_int8_array;
                    let mut length = 0usize;
                    let mut data: *mut c_void = ptr::null_mut();
                    let mut array_buffer: napi_value = ptr::null_mut();
                    let mut byte_offset = 0usize;
                    // SAFETY: every out pointer is a live local.
                    let ok = unsafe {
                        napi_get_typedarray_info(
                            env,
                            value,
                            &mut typed_type,
                            &mut length,
                            &mut data,
                            &mut array_buffer,
                            &mut byte_offset,
                        ) == napi_status_napi_ok
                    };
                    if ok && typed_type == napi_typedarray_type_napi_int8_array {
                        let bytes: &[u8] = if data.is_null() || length == 0 {
                            &[]
                        } else {
                            // SAFETY: `length` bytes readable while `value` is alive.
                            unsafe { std::slice::from_raw_parts(data as *const u8, length) }
                        };
                        return Json::bytes(bytes);
                    }
                }
                let mut is_array = false;
                // SAFETY: as above.
                unsafe {
                    napi_is_array(env, value, &mut is_array);
                }
                if is_array {
                    let mut result = Json::array();
                    for i in 0..array_length(env, value) {
                        let child = from_napi_depth(env, array_element(env, value, i), depth + 1);
                        result.array_append(&child);
                    }
                    return result;
                }
                let mut result = Json::object();
                let mut names: napi_value = ptr::null_mut();
                // SAFETY: enumerates the object's own keys.
                if unsafe { napi_get_property_names(env, value, &mut names) } == napi_status_napi_ok {
                    for i in 0..array_length(env, names) {
                        let key_value = array_element(env, names, i);
                        let key = string_utf16(env, key_value);
                        let mut property: napi_value = ptr::null_mut();
                        // SAFETY: reads one property.
                        unsafe {
                            napi_get_property(env, value, key_value, &mut property);
                        }
                        let child = from_napi_depth(env, property, depth + 1);
                        result.object_put_utf16(&key, &child);
                    }
                }
                result
            }
            _ => Json::null(),
        }
    }

    // ---- KRJSON -> ArkTS value (`NapiValue::FromRenderValue`) ----

    /// `NapiValue::RawHandle`: the `{env, value}` of an opaque box.
    pub(super) fn raw_handle(value: &Json) -> Option<napi_value> {
        let (_, handle) = value.opaque_parts()?;
        Some(handle as *mut napi_value__)
    }

    fn to_napi_bytes(env: napi_env, bytes: &[u8]) -> Option<napi_value> {
        let mut data: *mut c_void = ptr::null_mut();
        let mut array_buffer: napi_value = ptr::null_mut();
        // SAFETY: allocates an ArrayBuffer of `bytes.len()` and copies into it.
        let mut status = unsafe { napi_create_arraybuffer(env, bytes.len(), &mut data, &mut array_buffer) };
        if status == napi_status_napi_ok && !bytes.is_empty() && !data.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), data as *mut u8, bytes.len());
            }
        }
        let mut result: napi_value = ptr::null_mut();
        if status == napi_status_napi_ok {
            // SAFETY: wraps the ArrayBuffer we just created.
            status = unsafe {
                napi_create_typedarray(
                    env,
                    napi_typedarray_type_napi_int8_array,
                    bytes.len(),
                    array_buffer,
                    0,
                    &mut result,
                )
            };
        }
        (status == napi_status_napi_ok).then_some(result)
    }

    /// `NapiValue::FromRenderValue`. `None` crosses as JS `null`.
    pub(super) fn to_napi(env: napi_env, value: Option<JsonRef<'_>>) -> Option<napi_value> {
        let mut result: napi_value = ptr::null_mut();
        let Some(value) = value else {
            // SAFETY: creates the null singleton.
            unsafe {
                napi_get_null(env, &mut result);
            }
            return Some(result);
        };
        let status = if value.is_opaque() {
            return raw_handle(&value.retain());
        } else {
            match value.ty() {
                JsonType::Bool => unsafe { napi_get_boolean(env, value.to_bool(false), &mut result) },
                JsonType::Int if value.is_int() => unsafe {
                    napi_create_int32(env, value.to_int(0) as i32, &mut result)
                },
                JsonType::Int | JsonType::Long => unsafe {
                    napi_create_int64(env, value.to_int(0), &mut result)
                },
                JsonType::Float | JsonType::Double | JsonType::Uint => unsafe {
                    napi_create_double(env, value.to_double(0.0), &mut result)
                },
                JsonType::Utf16String => {
                    if let Some(units) = value.as_utf16() {
                        unsafe { napi_create_string_utf16(env, units.as_ptr(), units.len(), &mut result) }
                    } else {
                        napi_status_napi_generic_failure
                    }
                }
                JsonType::String => {
                    let bytes = value.string_bytes().unwrap_or_default();
                    unsafe { napi_create_string_utf8(env, bytes.as_ptr() as *const c_char, bytes.len(), &mut result) }
                }
                JsonType::Bytes => {
                    return to_napi_bytes(env, value.as_bytes().unwrap_or_default());
                }
                JsonType::Array | JsonType::Object => {
                    let wrapped = wrap_krjson(env, &value.retain());
                    return (!wrapped.is_null()).then_some(wrapped);
                }
                JsonType::Null => unsafe { napi_get_null(env, &mut result) },
            }
        };
        (status == napi_status_napi_ok).then_some(result)
    }

    // ---- `KRArkTSManager::CallArkTSMethod` ----

    pub(super) fn call_arkts_method(call: ArkTSCall<'_>) -> ArkTSResult {
        let Some(registered) = registered_callback() else {
            return ArkTSResult::default();
        };
        let env = registered.env;
        let _scope = HandleScope::new(env);
        let mut callback_fn: napi_value = ptr::null_mut();
        // SAFETY: the reference is alive for the process.
        if unsafe { napi_get_reference_value(env, registered.callback_ref, &mut callback_fn) } != napi_status_napi_ok
            || callback_fn.is_null()
        {
            return ArkTSResult::default();
        }
        let mut argv: [napi_value; 8] = [ptr::null_mut(); 8];
        argv[0] = to_napi(env, call.instance_id).unwrap_or_default();
        // SAFETY: creates an int32 value.
        unsafe {
            napi_create_int32(env, call.method as i32, &mut argv[1]);
        }
        for (slot, arg) in argv[2..7].iter_mut().zip(call.args) {
            *slot = to_napi(env, arg).unwrap_or_default();
        }
        argv[7] = match call.callback {
            Some(callback) => {
                let callback_arg = crate::context::core_for(&instance_id_string(call.instance_id))
                    .map(|core| {
                        let id = core
                            .arg_callbacks()
                            .generate_id(callback, call.callback_keep_alive, call.arg_prefers_raw_napi_value);
                        Json::string_utf16(&id.encode_utf16().collect::<Vec<u16>>())
                    });
                to_napi(env, callback_arg.as_ref().map(Json::as_ref)).unwrap_or_default()
            }
            None => to_napi(env, None).unwrap_or_default(),
        };
        let mut result: napi_value = ptr::null_mut();
        // SAFETY: `callback_fn` is the registered closure; `argv` has 8 entries.
        let status = unsafe {
            napi_call_function(env, ptr::null_mut(), callback_fn, argv.len(), argv.as_ptr(), &mut result)
        };
        if status != napi_status_napi_ok {
            return ArkTSResult::default();
        }
        if call.return_node {
            let mut out = ArkTSResult::default();
            let component = array_element(env, result, 0);
            let mut node: ArkUI_NodeHandle = ptr::null_mut();
            // SAFETY: converts the ArkTS FrameNode answer; a failed conversion leaves NULL.
            unsafe {
                OH_ArkUI_GetNodeHandleFromNapiValue(env, component, &mut node);
            }
            out.node = node as *mut c_void;
            let node_content = array_element(env, result, 1);
            let mut content: ArkUI_NodeContentHandle = ptr::null_mut();
            // SAFETY: converts the ArkTS NodeContent answer.
            unsafe {
                OH_ArkUI_GetNodeContentFromNapiValue(env, node_content, &mut content);
            }
            out.content = content as *mut c_void;
            return out;
        }
        ArkTSResult {
            value: Some(from_napi(env, result)),
            ..ArkTSResult::default()
        }
    }

    fn instance_id_string(instance_id: Arg<'_>) -> String {
        instance_id.map(|v| v.to_string_lossy()).unwrap_or_default()
    }

    /// `KRArkTSManager::HandleArkTSCallNative`.
    pub(super) fn handle_call_native(env: napi_env, args: *mut napi_value, argc: usize) {
        if env.is_null() || args.is_null() || argc < 3 {
            return;
        }
        let method = from_napi(env, arg(args, 1)).as_ref().to_int(-1);
        match method {
            CALL_REGISTER => register_arkts_callback(env, args, argc),
            CALL_FIRE_CALLBACK => fire_callback_from_arkts(env, args),
            CALL_KEYBOARD_HEIGHT_CHANGE => keyboard_height_change(env, args),
            CALL_FIRE_VIEW_EVENT => fire_view_event_from_arkts(env, args),
            CALL_GENERAL => handle_general_message(env, args, argc),
            _ => {}
        }
    }

    /// `RegisterArkTSCallback`: keeps the closure alive with a reference of count 1.
    fn register_arkts_callback(env: napi_env, args: *mut napi_value, argc: usize) {
        if registered_callback().is_some() {
            return;
        }
        let mut callback_ref: napi_ref = ptr::null_mut();
        // SAFETY: the last argument is the ArkTS closure.
        if unsafe { napi_create_reference(env, arg(args, argc - 1), 1, &mut callback_ref) } == napi_status_napi_ok
            && !callback_ref.is_null()
        {
            register_callback(RegisteredCallback { env, callback_ref });
        }
    }

    fn fire_callback_from_arkts(env: napi_env, args: *mut napi_value) {
        let pager_id = from_napi(env, arg(args, 0)).as_ref().to_string_lossy();
        let callback_id = from_napi(env, arg(args, 2)).as_ref().to_string_lossy();
        let Some(core) = crate::context::core_for(&pager_id) else {
            return;
        };
        // Taken before the call: ArkTS may fire the same id again from inside
        // the callback, and the guard must not be held across user code.
        let Some((callback, prefers_raw)) = core.arg_callbacks().take(&callback_id) else {
            return;
        };
        let data = if prefers_raw {
            Json::opaque(env as usize, arg(args, 3) as usize)
        } else {
            from_napi(env, arg(args, 3))
        };
        callback(data);
    }

    fn fire_view_event_from_arkts(env: napi_env, args: *mut napi_value) {
        let pager_id = from_napi(env, arg(args, 0)).as_ref().to_string_lossy();
        let tag = from_napi(env, arg(args, 2)).as_ref().to_int(0) as i32;
        let event_key = from_napi(env, arg(args, 3)).as_ref().to_string_lossy();
        let Some(core) = crate::context::core_for(&pager_id) else {
            return;
        };
        if let Some(view) = core.get_view(tag) {
            let data = from_napi(env, arg(args, 4));
            view.fire_view_event_from_ark_ts(&event_key, Some(data.as_ref()));
        }
    }

    fn keyboard_height_change(env: napi_env, args: *mut napi_value) {
        let height = from_napi(env, arg(args, 2)).as_ref().to_double(0.0) as f32;
        let duration_ms = from_napi(env, arg(args, 3)).as_ref().to_int(0) as i32;
        let window_id = from_napi(env, arg(args, 4)).as_ref().to_string_lossy();
        crate::keyboard::notify_keyboard_height_changed(height, duration_ms, &window_id);
    }

    /// `HandleGeneralMessage(RegisterCreateor, viewName, version)`.
    fn handle_general_message(env: napi_env, args: *mut napi_value, argc: usize) {
        if argc < 5 {
            return;
        }
        let kind = from_napi(env, arg(args, 2)).as_ref().to_int(-1);
        if kind == MESSAGE_REGISTER_CREATOR {
            let name = from_napi(env, arg(args, 3)).as_ref().to_string_lossy();
            let version = from_napi(env, arg(args, 4)).as_ref().to_int(0);
            register_view_name(&name, version);
        }
    }
}

/// `KRArkTSManager::HandleArkTSCallNative`: the `arkTSCallNative` napi entry.
/// Panics are contained (design doc 2.3): logged, then the call is dropped.
///
/// # Safety
/// `args` must hold `argc` live napi values of `env`'s thread.
pub unsafe fn handle_arkts_call_native(env: *mut c_void, args: *mut c_void, argc: usize) {
    #[cfg(target_env = "ohos")]
    {
        let body = std::panic::AssertUnwindSafe(|| {
            napi::handle_call_native(
                env as kr_ffi::bindings::napi::napi_env,
                args as *mut *mut kr_ffi::bindings::napi::napi_value__,
                argc,
            );
        });
        if let Err(payload) = std::panic::catch_unwind(body) {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            kr_ffi::kr_log_error!("[KRBridge] Rust panic in arkTSCallNative (contained): {msg}");
        }
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (env, args, argc);
    }
}

/// `NapiValue::ToRenderValue()` for napi glue in C++ (`napi_init.cpp`).
///
/// # Safety
/// `env` / `value` must be live on the current (ArkTS main) thread.
pub unsafe fn napi_value_to_json(env: *mut c_void, value: *mut c_void) -> Option<Json> {
    #[cfg(target_env = "ohos")]
    {
        Some(napi::from_napi(
            env as kr_ffi::bindings::napi::napi_env,
            value as kr_ffi::bindings::napi::napi_value,
        ))
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (env, value);
        None
    }
}

/// `NapiValue::FromRenderValue` / `WrapKRJSON` for the napi glue in C++.
/// `None` when napi refused to build the value.
///
/// # Safety
/// `env` must be live on the current thread; `value` must be live for the call.
pub unsafe fn json_to_napi_value(env: *mut c_void, value: Option<JsonRef<'_>>) -> Option<*mut c_void> {
    #[cfg(target_env = "ohos")]
    {
        napi::to_napi(
            env as kr_ffi::bindings::napi::napi_env,
            value,
        )
        .map(|v| v as *mut c_void)
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (env, value);
        None
    }
}

/// `TryUnwrapKRJSON`: the retained value of a `KRJsonValue` object.
///
/// # Safety
/// `env` / `value` live on the current thread.
pub unsafe fn try_unwrap_krjson(env: *mut c_void, value: *mut c_void) -> Option<Json> {
    #[cfg(target_env = "ohos")]
    {
        napi::try_unwrap_krjson(
            env as kr_ffi::bindings::napi::napi_env,
            value as kr_ffi::bindings::napi::napi_value,
        )
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (env, value);
        None
    }
}

/// `TakeKRJSONRoutePayload(env, token)`.
///
/// # Safety
/// `env` / `token` live on the current thread.
pub unsafe fn take_route_payload(env: *mut c_void, token: *mut c_void) -> *mut c_void {
    #[cfg(target_env = "ohos")]
    {
        napi::take_route_payload(
            env as kr_ffi::bindings::napi::napi_env,
            token as kr_ffi::bindings::napi::napi_value,
        ) as *mut c_void
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (env, token);
        std::ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counting_hits() -> (RenderCallback, Arc<AtomicUsize>) {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let cb: RenderCallback = Arc::new(move |v: Json| {
            counter.fetch_add(1, Ordering::SeqCst);
            assert_eq!(v.as_ref().to_int(0), 1);
        });
        (cb, hits)
    }

    #[test]
    fn one_shot_callback_is_consumed_and_keep_alive_stays() {
        let mut store = CallbackStore::default();
        let (cb, hits) = counting_hits();
        let one_shot = store.generate_id(cb, false, false);
        let counter = Arc::clone(&hits);
        let cb: RenderCallback = Arc::new(move |v: Json| {
            counter.fetch_add(1, Ordering::SeqCst);
            assert_eq!(v.as_ref().to_int(0), 1);
        });
        let keep_alive = store.generate_id(cb, true, true);
        assert_eq!(store.len(), 2);

        let (fired, raw) = store.take(&one_shot).unwrap();
        assert!(!raw);
        fired(Json::int(1));
        assert!(store.take(&one_shot).is_none(), "one-shot entry is removed");

        for _ in 0..3 {
            let (fired, raw) = store.take(&keep_alive).unwrap();
            assert!(raw, "keep-alive keeps the raw napi flag");
            fired(Json::int(1));
        }
        assert_eq!(store.len(), 1);
        assert_eq!(hits.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn route_payload_token_counts_registrations() {
        let mut payloads = RoutePayloads::default();
        let value = Json::parse(r#"{"page":"demo"}"#).unwrap();
        let first = payloads.register(&value);
        let again = payloads.register(&value);
        assert_eq!(first, again, "toJSON of the same value reuses the token");
        let taken = payloads.take(&first).unwrap();
        assert!(taken.equals(&value));
        assert_eq!(payloads.len(), 1, "one registration is still pending");
        let last = payloads.take(&first).unwrap();
        assert!(last.equals(&value));
        assert!(payloads.take(&first).is_none());
        assert_eq!(payloads.len(), 0);

        let other = Json::parse("[1]").unwrap();
        let second = payloads.register(&other);
        assert_ne!(first, second);
        assert!(payloads.take("no-such-token").is_none());
    }

    #[test]
    fn arkts_view_names_route_to_the_forwarder_kind() {
        register_view_name("TestV1View", 1);
        register_view_name("TestV2View", 2);
        register_view_name("TestBrokenView", 7);
        assert_eq!(view_kind("TestV1View"), 1);
        assert_eq!(view_kind("TestV2View"), 2);
        assert_eq!(view_kind("TestBrokenView"), 0);
        assert_eq!(view_kind("UnknownView"), 0);
    }
}
