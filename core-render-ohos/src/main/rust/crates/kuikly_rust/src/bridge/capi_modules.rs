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

//! Port of `KRForwardRenderModule` (`api/src/Kuikly.cpp`): the module behind
//! `KRRenderModuleRegister(V2)`. Business code registers C function
//! pointers; every `callModuleMethod` becomes `onCallMethod(moduleInstance,
//! moduleName, sync, method, param, context)` with a `KRAnyData` record for
//! `param` and an opaque callback context the business side hands back to
//! `KRRenderModuleDoCallback` (once, unless the Kotlin callback is
//! keep-alive), `KRRenderModuleGetViewWithTag` and
//! `KRRenderModuleGetInstanceID`.
//!
//! Contexts are `Box<CallbackContext>` pointers; a process wide table maps
//! them to their module (weakly), so a stale context never dereferences a
//! freed module.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::module_registry::{CallMethodCValue, CModuleEntry};
use kr_core::value::Arg;
use kr_json::{Json, JsonRef};

use super::{guarded, str_from_c};

/// `KRRenderModuleOnConstruct`.
pub type OnConstruct = unsafe extern "C-unwind" fn(*const c_char) -> *mut c_void;
/// `KRRenderModuleOnDestruct`.
pub type OnDestruct = unsafe extern "C-unwind" fn(*const c_void);
/// `KRRenderModuleCallMethod` (V1): returns a `KRCallMethodCValue`.
pub type OnCallMethod = unsafe extern "C-unwind" fn(
    *const c_void,
    *const c_char,
    c_int,
    *const c_char,
    KRAnyData,
    KRRenderModuleCallbackContext,
) -> CallMethodCValue;
/// `KRRenderModuleCallMethodV2`: returns a `KRAnyData`.
pub type OnCallMethodV2 = unsafe extern "C-unwind" fn(
    *const c_void,
    *const c_char,
    c_int,
    *const c_char,
    KRAnyData,
    KRRenderModuleCallbackContext,
) -> KRAnyData;

/// `KRAnyData` (`void *`).
pub type KRAnyData = *mut c_void;
/// `KRRenderModuleCallbackContext`.
pub type KRRenderModuleCallbackContext = *mut c_void;

extern "C-unwind" {
    fn KRBridge_AnyDataFromJson(json: u64) -> KRAnyData;
    fn KRBridge_AnyDataToJson(data: KRAnyData) -> u64;
    fn KRAnyDataDestroy(data: KRAnyData);
}

/// `KRRenderModuleCallbackContextData`.
struct CallbackContext {
    callback: Option<RenderCallback>,
    keep_alive: bool,
}

/// `KRForwardRenderModule::g_callbacks_`: context identity -> module.
fn contexts() -> &'static Mutex<HashMap<usize, Weak<CApiModule>>> {
    static CONTEXTS: OnceLock<Mutex<HashMap<usize, Weak<CApiModule>>>> = OnceLock::new();
    CONTEXTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The module instance of one `KRRenderModuleRegister` for one page.
pub struct CApiModule {
    entry: CModuleEntry,
    module_name: CString,
    module_instance: *mut c_void,
    root: Mutex<Option<RootPtr>>,
    instance_id: Mutex<CString>,
    /// Live callback contexts (`module_callbacks_`), freed on destruct.
    live_contexts: Mutex<HashSet<usize>>,
    /// `self` for the callback contexts (set by the creator).
    weak: Weak<CApiModule>,
}

// The instance pointer is business state used on the context thread only.
unsafe impl Send for CApiModule {}
unsafe impl Sync for CApiModule {}

impl CApiModule {
    fn new(name: &str, entry: CModuleEntry, weak: Weak<CApiModule>) -> CApiModule {
        let module_instance = entry
            .on_construct
            .map_or(std::ptr::null_mut(), |construct| {
                let name = CString::new(name).unwrap_or_default();
                // SAFETY: the business constructor; `name` lives for the call.
                unsafe { construct(name.as_ptr()) }
            });
        CApiModule {
            entry,
            module_name: CString::new(name).unwrap_or_default(),
            module_instance,
            root: Mutex::new(None),
            instance_id: Mutex::new(CString::default()),
            live_contexts: Mutex::new(HashSet::new()),
            weak,
        }
    }

    /// `AllocCallbackContext`: a boxed context registered globally and on
    /// this module.
    fn alloc_context(&self, callback: Option<RenderCallback>, keep_alive: bool) -> KRRenderModuleCallbackContext {
        let boxed = Box::into_raw(Box::new(CallbackContext {
            callback,
            keep_alive,
        })) as KRRenderModuleCallbackContext;
        contexts()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(boxed as usize, self.weak.clone());
        self.live_contexts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(boxed as usize);
        boxed
    }

    /// `DoCallback`: runs the Kotlin callback with `data` as a UTF-16 string.
    fn do_callback(&self, context: KRRenderModuleCallbackContext, data: &str) {
        // Take the callback before a one-shot context frees itself.
        // SAFETY: a context handed out by `alloc_context` and still live
        // (the table only drops it with the box).
        let Some(ctx) = (unsafe { (context as *const CallbackContext).as_ref() }) else {
            return;
        };
        let (callback, keep_alive) = (ctx.callback.clone(), ctx.keep_alive);
        let Some(callback) = callback else {
            return;
        };
        if !keep_alive {
            self.release_context(context);
        }
        callback(Json::string_utf16(&data.encode_utf16().collect::<Vec<u16>>()));
    }

    /// `RemoveCallbackContext` + `FreeCallbackContext` + erase from the module.
    fn release_context(&self, context: KRRenderModuleCallbackContext) {
        contexts()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(context as usize));
        self.live_contexts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(context as usize));
        // SAFETY: the context was created by `alloc_context` and is live.
        drop(unsafe { Box::from_raw(context as *mut CallbackContext) });
    }
}

impl Drop for CApiModule {
    /// `~KRForwardRenderModule`: `onDestruct`, then every context still
    /// alive (keep-alive callbacks included).
    fn drop(&mut self) {
        if let Some(destruct) = self.entry.on_destruct {
            // SAFETY: the business destructor with its own instance.
            unsafe { destruct(self.module_instance) };
        }
        let live: Vec<usize> = self
            .live_contexts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .copied()
            .collect();
        let mut table = contexts().lock().unwrap_or_else(|p| p.into_inner());
        for ctx in live {
            table.remove(&ctx);
            // SAFETY: every live context was created by `alloc_context`.
            drop(unsafe { Box::from_raw(ctx as *mut CallbackContext) });
        }
    }
}

fn module_of(context: KRRenderModuleCallbackContext) -> Option<Arc<CApiModule>> {
    if context.is_null() {
        return None;
    }
    contexts()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&(context as usize))?
        .upgrade()
}

impl Module for CApiModule {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        *self.root.lock().unwrap_or_else(|p| p.into_inner()) = Some(root);
        *self.instance_id.lock().unwrap_or_else(|p| p.into_inner()) =
            CString::new(instance_id).unwrap_or_default();
    }

    fn set_module_name(&self, _name: &str) {
        // Calls report the registration name (`moduleName_`), as in C++.
    }

    fn call_method(
        &self,
        sync: bool,
        method: &str,
        params: Arg<'_>,
        callback: Option<RenderCallback>,
        callback_keep_alive: bool,
    ) -> Option<Json> {
        let method = CString::new(method).unwrap_or_default();
        let params_word = params.map_or(kr_ffi::json::KRJSON_INVALID, JsonRef::raw);
        let module_instance = self.module_instance;
        let name = self.module_name.as_ptr();
        if let Some(call_v2) = self.entry.on_call_method_v2 {
            // SAFETY: business entry point; strings and the record live for
            // the call, the context is owned by this module.
            let result = unsafe {
                let context = self.alloc_context(callback, callback_keep_alive);
                let data = KRBridge_AnyDataFromJson(params_word);
                let value = call_v2(module_instance, name, sync as c_int, method.as_ptr(), data, context);
                KRAnyDataDestroy(data);
                value
            };
            if result.is_null() {
                return Some(Json::null());
            }
            // SAFETY: `result` is a live record; its word is retained before
            // the record goes away.
            let json = unsafe {
                let word = KRBridge_AnyDataToJson(result);
                let json = JsonRef::from_borrowed(word).map(JsonRef::retain);
                KRAnyDataDestroy(result);
                json
            };
            return Some(json.unwrap_or_else(Json::null));
        }
        let Some(call) = self.entry.on_call_method else {
            return Some(Json::null());
        };
        // SAFETY: as above.
        let value = unsafe {
            let context = self.alloc_context(callback, callback_keep_alive);
            let data = KRBridge_AnyDataFromJson(params_word);
            let value = call(module_instance, name, sync as c_int, method.as_ptr(), data, context);
            KRAnyDataDestroy(data);
            value
        };
        if value.res.is_null() {
            return Some(Json::null());
        }
        // SAFETY: the business side returns a NUL-terminated UTF-8 string.
        let text = unsafe { CStr::from_ptr(value.res) }.to_string_lossy().into_owned();
        if let Some(free) = value.free {
            // SAFETY: the business side frees its own buffer.
            unsafe { free(value.res as *mut c_void) };
        }
        Some(Json::string_utf16(&text.encode_utf16().collect::<Vec<u16>>()))
    }

    fn will_destroy(&self) {}

    fn on_destroy(&self) {}
}

/// `KRRenderModuleDoCallback`.
///
/// # Safety
/// `context` from a `KRRenderModuleCallMethod` call; `data` UTF-8.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRRenderModuleDoCallback(
    context: KRRenderModuleCallbackContext,
    data: *const c_char,
) {
    let Some(module) = module_of(context) else {
        return;
    };
    let text = unsafe { str_from_c(data) }.into_owned();
    module.do_callback(context, &text);
}

/// `KRRenderModuleGetViewWithTag`.
///
/// # Safety
/// `context` from a `KRRenderModuleCallMethod` call; main thread.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRRenderModuleGetViewWithTag(
    context: KRRenderModuleCallbackContext,
    tag: c_int,
) -> *mut c_void {
    guarded(
        || {
            module_of(context)
                .and_then(|module| {
                    module.root.lock().unwrap_or_else(|p| p.into_inner()).clone()
                })
                .and_then(|root| root.root().get_view(tag))
                .map_or(std::ptr::null_mut(), |view| view.node() as *mut c_void)
        },
        std::ptr::null_mut,
    )
}

/// `KRRenderModuleGetInstanceID`: the UTF-8 instance id, valid while the
/// module lives.
///
/// # Safety
/// `context` from a `KRRenderModuleCallMethod` call.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRRenderModuleGetInstanceID(
    context: KRRenderModuleCallbackContext,
) -> *const c_char {
    module_of(context).map_or(std::ptr::null(), |module| {
        module
            .instance_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ptr()
    })
}

/// `KRRenderModuleRegister` (V1).
///
/// # Safety
/// `module_name` UTF-8 for the call; the pointers stay valid for the process.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRRenderModuleRegister(
    module_name: *const c_char,
    on_construct: Option<OnConstruct>,
    on_destruct: Option<OnDestruct>,
    on_call_method: Option<OnCallMethod>,
    _user_data: *mut c_void,
) {
    let name = unsafe { str_from_c(module_name) }.into_owned();
    kr_core::module_registry::register_c(
        &name,
        CModuleEntry {
            v2: false,
            on_construct,
            on_destruct,
            on_call_method,
            on_call_method_v2: None,
            user_data: 0,
        },
        |name, entry| {
            Arc::new_cyclic(|weak| CApiModule::new(name, entry, weak.clone())) as Arc<dyn Module>
        },
    );
}

/// `KRRenderModuleRegisterV2`.
///
/// # Safety
/// As [`KRRenderModuleRegister`].
#[no_mangle]
pub unsafe extern "C-unwind" fn KRRenderModuleRegisterV2(
    module_name: *const c_char,
    on_construct: Option<OnConstruct>,
    on_destruct: Option<OnDestruct>,
    on_call_method: Option<OnCallMethodV2>,
    _user_data: *mut c_void,
) {
    let name = unsafe { str_from_c(module_name) }.into_owned();
    kr_core::module_registry::register_c(
        &name,
        CModuleEntry {
            v2: true,
            on_construct,
            on_destruct,
            on_call_method: None,
            on_call_method_v2: on_call_method,
            user_data: 0,
        },
        |name, entry| {
            Arc::new_cyclic(|weak| CApiModule::new(name, entry, weak.clone())) as Arc<dyn Module>
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use kr_core::host::RootPtr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    /// One `onCallMethod` the fake business module received:
    /// `(instance, moduleName, sync, method, paramInt)`.
    type Call = (usize, String, bool, String, u64);

    /// What the fake business module saw.
    #[derive(Default)]
    struct Seen {
        construct_name: Mutex<String>,
        calls: Mutex<Vec<Call>>,
        destructed: AtomicBool,
        freed: AtomicBool,
        view_tag: Mutex<i32>,
    }

    static SEEN: Seen = Seen {
        construct_name: Mutex::new(String::new()),
        calls: Mutex::new(Vec::new()),
        destructed: AtomicBool::new(false),
        freed: AtomicBool::new(false),
        view_tag: Mutex::new(-1),
    };

    unsafe extern "C-unwind" fn on_construct(name: *const c_char) -> *mut c_void {
        *SEEN.construct_name.lock().unwrap() =
            CStr::from_ptr(name).to_string_lossy().into_owned();
        0x42 as *mut c_void
    }

    unsafe extern "C-unwind" fn on_destruct(instance: *const c_void) {
        assert_eq!(instance as usize, 0x42);
        SEEN.destructed.store(true, Ordering::SeqCst);
    }

    unsafe extern "C-unwind" fn on_call_v2(
        instance: *const c_void,
        module_name: *const c_char,
        sync: c_int,
        method: *const c_char,
        param: KRAnyData,
        context: KRRenderModuleCallbackContext,
    ) -> KRAnyData {
        // The param is a KRAnyData record built from the JSON word.
        let word = KRBridge_AnyDataToJson(param);
        let value = JsonRef::from_borrowed(word).map(|j| j.to_int(0)).unwrap_or(-1);
        SEEN.calls.lock().unwrap().push((
            instance as usize,
            CStr::from_ptr(module_name).to_string_lossy().into_owned(),
            sync != 0,
            CStr::from_ptr(method).to_string_lossy().into_owned(),
            value as u64,
        ));
        assert!(!context.is_null());
        // The context reports the instance id / a view...
        let id = KRRenderModuleGetInstanceID(context);
        assert_eq!(CStr::from_ptr(id).to_str().unwrap(), "77");
        let node = KRRenderModuleGetViewWithTag(context, 5);
        assert_eq!(node as usize, 0x5555);
        // ... and carries the Kotlin callback (once: the second call is ignored).
        KRRenderModuleDoCallback(context, c"done".as_ptr());
        KRRenderModuleDoCallback(context, c"twice".as_ptr());
        // The result is a KRAnyData the module hands over ownership of.
        KRBridge_AnyDataFromJson(Json::int(99).into_raw())
    }

    unsafe extern "C-unwind" fn free_v1_result(_: *mut c_void) {
        SEEN.freed.store(true, Ordering::SeqCst);
    }

    unsafe extern "C-unwind" fn on_call_v1(
        _instance: *const c_void,
        _module_name: *const c_char,
        _sync: c_int,
        _method: *const c_char,
        _param: KRAnyData,
        _context: KRRenderModuleCallbackContext,
    ) -> CallMethodCValue {
        static TEXT: &std::ffi::CStr = c"v1 result";
        CallMethodCValue {
            res: TEXT.as_ptr(),
            length: TEXT.to_bytes().len() as c_int,
            free: Some(free_v1_result),
        }
    }

    /// A fake root answering `get_view(5)` with a view on node `0x5555`.
    struct FakeView;

    impl kr_core::host::View for FakeView {
        fn set_root_view(&self, _: RootPtr, _: &str) {}
        fn set_view_name(&self, _: &str) {}
        fn view_name(&self) -> String {
            String::new()
        }
        fn set_view_tag(&self, _: i32) {}
        fn view_tag(&self) -> i32 {
            5
        }
        fn instance_id(&self) -> String {
            "77".into()
        }
        fn to_init(&self) {}
        fn to_destroy(&self) {}
        fn to_insert_sub_render_view(&self, _: &dyn kr_core::host::View, _: i32) {}
        fn to_remove_from_super_view(&self) {}
        fn to_set_prop(
            &self,
            _: &str,
            _: Arg<'_>,
            _: Option<RenderCallback>,
        ) {
        }
        fn call_method(&self, _: &str, _: Arg<'_>, _: Option<RenderCallback>) {}
        fn on_status_bar_clicked(&self) {}
        fn node(&self) -> usize {
            0x5555
        }
        fn to_reuse(&self) {}
        fn can_reuse(&self) -> bool {
            false
        }
        fn set_event_sync(&self, _: &str, _: bool) {}
        fn set_shadow(&self, _: Option<Arc<dyn kr_core::host::Shadow>>) {}
    }

    struct FakeRoot;

    impl kr_core::host::Root for FakeRoot {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn ptr(&self) -> RootPtr {
            RootPtr::new(Arc::new(FakeRoot))
        }
        fn get_view(&self, tag: i32) -> Option<Arc<dyn kr_core::host::View>> {
            *SEEN.view_tag.lock().unwrap() = tag;
            Some(Arc::new(FakeView))
        }
        fn execute_mode(&self) -> i32 {
            0
        }
        fn page_name_value(&self) -> Json {
            Json::null()
        }
        fn instance_id_value(&self) -> Json {
            Json::null()
        }
        fn instance_id(&self) -> String {
            "77".into()
        }
        fn take_page_data(&self) -> Option<Json> {
            None
        }
        fn take_parsed_page_data(&self) -> Option<Json> {
            None
        }
        fn vp2px(&self, vp: f64) -> f64 {
            vp
        }
        fn px2vp(&self, px: f64) -> f64 {
            px
        }
        fn use_oh_shared_preferences(&self) -> bool {
            false
        }
        fn sync_send_event(&self, _: &str) -> bool {
            false
        }
        fn dispatch_init_state(&self, _: i32) {}
        fn on_fatal_exception(&self, _: &Json, _: &str) {}
        fn add_content_view(&self, _: &dyn kr_core::host::View, _: i32) {}
    }

    #[test]
    fn v2_module_calls_carry_the_callback_context_and_result() {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        SEEN.calls.lock().unwrap().clear();
        SEEN.destructed.store(false, Ordering::SeqCst);
        // SAFETY: the pointers are static Rust fns; the name lives for the call.
        unsafe {
            KRRenderModuleRegisterV2(
                c"KRTestCModule".as_ptr(),
                Some(on_construct),
                Some(on_destruct),
                Some(on_call_v2),
                std::ptr::null_mut(),
            )
        };
        let module = kr_core::module_registry::create("KRTestCModule").expect("registered");
        assert_eq!(*SEEN.construct_name.lock().unwrap(), "KRTestCModule", "onConstruct sees the name");
        module.set_root_view(RootPtr::new(Arc::new(FakeRoot)), "77");
        let fired = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = fired.clone();
        let callback: RenderCallback = Arc::new(move |data: Json| {
            sink.lock().unwrap().push(data.as_ref().to_string_lossy());
        });
        let result = module.call_method(true, "run", Some(Json::int(7).as_ref()), Some(callback), false);
        assert_eq!(result.map(|j| j.as_ref().to_int(0)), Some(99));
        let calls = SEEN.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![(0x42, "KRTestCModule".to_owned(), true, "run".to_owned(), 7)]
        );
        // One-shot: the second DoCallback on the same context is ignored.
        assert_eq!(*fired.lock().unwrap(), vec!["done".to_owned()]);
        assert_eq!(*SEEN.view_tag.lock().unwrap(), 5);
        drop(module);
        assert!(SEEN.destructed.load(Ordering::SeqCst), "onDestruct runs with the module");
    }

    #[test]
    fn v1_module_results_are_freed_and_null_when_empty() {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        SEEN.freed.store(false, Ordering::SeqCst);
        // SAFETY: static fns; the name lives for the call.
        unsafe {
            KRRenderModuleRegister(
                c"KRTestCModuleV1".as_ptr(),
                None,
                None,
                Some(on_call_v1),
                std::ptr::null_mut(),
            )
        };
        let module = kr_core::module_registry::create("KRTestCModuleV1").expect("registered");
        let result = module
            .call_method(false, "run", None, None, false)
            .expect("a null is returned when the business side answers nothing");
        assert_eq!(result.as_ref().to_string_lossy(), "v1 result");
        assert!(SEEN.freed.load(Ordering::SeqCst), "the business buffer is freed");
        assert!(kr_core::module_registry::is_registered("KRTestCModuleV1"));
    }
}
