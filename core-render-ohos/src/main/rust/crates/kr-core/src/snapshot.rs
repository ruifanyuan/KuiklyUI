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

//! Port of `manager/KRSnapshotManager.{h,cpp}`: `toImage` asks the ArkTS
//! `KRSnapshotModule` for a snapshot (`OH_ArkUI_ComponentSnapshot` on the
//! ArkTS side) and answers in one of three modes selected by `params.type`:
//! `file` (the written file's URI), `dataUri` (PixelMap -> PNG -> base64) or
//! `cacheKey` (the drawable descriptor is cached per page and a
//! `data:image_Md5_Pixelmap<ptr>` key is returned). One
//! [`SnapshotManager`] lives on every `RenderCore` (`KRRenderView::snapshot_manager_`).

use std::collections::HashMap;
use std::os::raw::c_void;
use std::path::Path;
use std::sync::Arc;

use kr_json::Json;

use crate::arkts::{call_arkts_method, ArkTSCall, NativeMethod};
use crate::callback::RenderCallback;

/// Source prefix of a cached snapshot (`KRImageView::LoadFromBase64`).
pub const SNAPSHOT_SRC_PREFIX: &str = "data:image_Md5_Pixelmap";

/// `TIME_TO_UPDATE_SNAPSHOT_URI_MS`: first wait for the ArkTS file write.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
const TIME_TO_UPDATE_SNAPSHOT_URI_MS: i32 = 100;
/// `MAX_DELAY_DURATION_MS`: the backoff stops doubling past this bound.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
const MAX_DELAY_DURATION_MS: i32 = 1000;

// ---------------------------------------------------------------------------
// Pure helpers (host-testable)
// ---------------------------------------------------------------------------

/// `KRBase64Util::Encode(png)` wrapped as an `<img>` data URI.
pub fn png_data_uri(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", kr_codec::base64::base64_encode(png))
}

/// `ResultData` -> `{code, data | message}` (`KRRenderValue::Map resultMap`).
pub fn result_value(code: i32, data: Option<&[u16]>, message: Option<&str>) -> Json {
    let mut result = Json::object();
    let code_value = Json::int(code as i64);
    result.object_put("code", &code_value);
    if code == 0 {
        if let Some(data) = data {
            let data_value = Json::string_utf16(data);
            result.object_put("data", &data_value);
        }
    } else if let Some(message) = message {
        let message_value = Json::string_utf16(&message.encode_utf16().collect::<Vec<u16>>());
        result.object_put("message", &message_value);
    }
    result
}

/// `params.Parsed().opt(u"type").toString()`.
fn snapshot_type(params: &Json) -> String {
    params
        .as_ref()
        .parsed()
        .unwrap_or_else(|| params.clone())
        .as_ref()
        .get("type")
        .map(|t| t.to_string_lossy())
        .unwrap_or_default()
}

/// Next backoff delay: doubles while below `MAX_DELAY_DURATION_MS`, `None` when done.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
fn next_delay(delay_ms: i32) -> Option<i32> {
    (delay_ms < MAX_DELAY_DURATION_MS).then_some(delay_ms * 2)
}

// ---------------------------------------------------------------------------
// Per-page cache
// ---------------------------------------------------------------------------

/// `KRSnapshotDrawableDescriptor`: a descriptor shared with ArkUI, disposed
/// once the cache entry (and every copy) is gone.
#[cfg(target_env = "ohos")]
pub(crate) struct Drawable(*mut c_void);

#[cfg(target_env = "ohos")]
impl Drop for Drawable {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the descriptor came from OH_ArkUI_GetDrawableDescriptorFromNapiValue.
            unsafe {
                kr_ffi::bindings::arkui::OH_ArkUI_DrawableDescriptor_Dispose(self.0 as *mut _);
            }
        }
    }
}

/// `KRSnapshotItem`.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
struct SnapshotItem {
    #[cfg(target_env = "ohos")]
    descriptor: Option<Drawable>,
    /// The napi env the references were created on (ArkTS main thread).
    env: *mut c_void,
    drawable_descriptor_ref: *mut c_void,
    pixel_map_ref: *mut c_void,
    uri: String,
}

// napi_ref values are only touched on the thread of `env` (main thread).
unsafe impl Send for SnapshotItem {}

impl SnapshotItem {
    #[cfg(target_env = "ohos")]
    fn new(env: *mut c_void, descriptor: Drawable) -> SnapshotItem {
        SnapshotItem {
            descriptor: Some(descriptor),
            env,
            drawable_descriptor_ref: std::ptr::null_mut(),
            pixel_map_ref: std::ptr::null_mut(),
            uri: String::new(),
        }
    }

    #[cfg(not(target_env = "ohos"))]
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
    fn new(env: *mut c_void) -> SnapshotItem {
        SnapshotItem {
            env,
            drawable_descriptor_ref: std::ptr::null_mut(),
            pixel_map_ref: std::ptr::null_mut(),
            uri: String::new(),
        }
    }

    /// `ReleaseDrawableItem`: deletes the two napi references and releases
    /// the descriptor. Main thread (`env`'s thread); run by `Drop`.
    fn release(&mut self) {
        #[cfg(target_env = "ohos")]
        {
            use kr_ffi::bindings::napi::{napi_delete_reference, napi_env, napi_ref};
            if !self.env.is_null() {
                for reference in [&mut self.drawable_descriptor_ref, &mut self.pixel_map_ref] {
                    if !reference.is_null() {
                        // SAFETY: the reference was created on this env and is deleted once.
                        unsafe {
                            napi_delete_reference(self.env as napi_env, *reference as napi_ref);
                        }
                        *reference = std::ptr::null_mut();
                    }
                }
            }
            self.descriptor = None;
        }
        self.env = std::ptr::null_mut();
    }
}

impl Drop for SnapshotItem {
    fn drop(&mut self) {
        self.release();
    }
}

/// `drawableDescriptorCache_`: `<cache key, item>`.
#[derive(Default)]
pub struct SnapshotManager {
    cache: HashMap<String, SnapshotItem>,
}

impl SnapshotManager {
    /// `CacheSnapshot`: replaces the entry for `key` with the ArkTS
    /// drawable / pixelMap references (kept alive by `napi_ref`s) and the
    /// descriptor; `None` erases the entry.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
    pub(crate) fn cache_snapshot(
        &mut self,
        env: *mut c_void,
        drawable_descriptor_ref: *mut c_void,
        pixel_map_ref: *mut c_void,
        #[cfg(target_env = "ohos")] descriptor: Drawable,
        key: &str,
    ) {
        self.cache.remove(key);
        #[cfg(target_env = "ohos")]
        let mut item = SnapshotItem::new(env, descriptor);
        #[cfg(not(target_env = "ohos"))]
        let mut item = SnapshotItem::new(env);
        item.drawable_descriptor_ref = drawable_descriptor_ref;
        item.pixel_map_ref = pixel_map_ref;
        self.cache.insert(key.to_owned(), item);
    }

    /// `UpdateSnapshot`.
    pub fn update_snapshot(&mut self, uri: &str, key: &str) {
        if let Some(item) = self.cache.get_mut(key) {
            item.uri = uri.to_owned();
        }
    }

    /// `SetCachedSnapshotToNode`: the file URI once the snapshot was written,
    /// else the drawable descriptor. `set_src` runs outside the cache lock.
    pub fn set_cached_snapshot_to_node(
        &self,
        node: *mut c_void,
        key: &str,
        set_src: &dyn Fn(*mut c_void, Src<'_>),
    ) -> bool {
        let Some(item) = self.cache.get(key) else {
            return false;
        };
        if !item.uri.is_empty() {
            set_src(node, Src::Uri(&item.uri));
            return true;
        }
        #[cfg(target_env = "ohos")]
        if let Some(descriptor) = &item.descriptor {
            set_src(node, Src::Drawable(descriptor.0));
            return true;
        }
        false
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }


    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Image source for a cached snapshot.
pub enum Src<'a> {
    Uri(&'a str),
    #[cfg(target_env = "ohos")]
    Drawable(*mut c_void),
}

impl Drop for SnapshotManager {
    fn drop(&mut self) {
        // napi references may only be deleted on the env's thread: when the
        // last core reference dies elsewhere, finish on the main thread.
        let mut cache = std::mem::take(&mut self.cache);
        if kr_thread::main_thread::is_current_on_main_thread() {
            for item in cache.values_mut() {
                item.release();
            }
        } else {
            kr_thread::main_thread::run_on_main_thread(
                Box::new(move || {
                    for item in cache.values_mut() {
                        item.release();
                    }
                }),
                0,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// toImage (napi; libkuikly.so only)
// ---------------------------------------------------------------------------

/// `KRSnapshotManager::TakeSnapshot`: asks ArkTS on the main thread and
/// hands `callback` the `{code, data | message}` result. The callback
/// receives the PixelMap sidecar untouched (`arg_prefers_raw_napi_value`).
pub fn take_snapshot(instance_id: Json, method_name: String, node_id: String, params: Json, callback: RenderCallback) {
    let task = Box::new(move || {
        let module_name = "KRSnapshotModule";
        let method_name = method_name;
        let node_id = node_id;
        let params = params;
        let instance_id = instance_id;
        let callback = callback;
        call_arkts_method(ArkTSCall {
            method: NativeMethod::CallModuleMethod,
            instance_id: Some(instance_id.as_ref()),
            args: [
                Some(Json::string_utf16(&module_name.encode_utf16().collect::<Vec<u16>>()).as_ref()),
                Some(Json::string_utf16(&method_name.encode_utf16().collect::<Vec<u16>>()).as_ref()),
                Some(snapshot_params(&node_id, &params).as_ref()),
                None,
                None,
            ],
            callback: Some(Arc::new({
                let instance_id = instance_id.clone();
                move |result: Json| {
                    on_snapshot_result(&instance_id, &params, &callback, result);
                }
            })),
            callback_keep_alive: false,
            arg_prefers_raw_napi_value: true,
            return_node: false,
        });
    });
    crate::scheduler::context_scheduler::schedule_task_on_main_thread(false, Some(task));
}

/// `valueMap[u"node_id"] = nodeId; valueMap[u"params"] = params`.
fn snapshot_params(node_id: &str, params: &Json) -> Json {
    let mut value_map = Json::object();
    let node_id_value = Json::string_utf16(&node_id.encode_utf16().collect::<Vec<u16>>());
    value_map.object_put("node_id", &node_id_value);
    value_map.object_put("params", params);
    value_map
}

/// `toImageCb`: decodes the ArkTS answer. `result` is the raw napi array
/// `[snapshotData]` as an opaque box.
fn on_snapshot_result(instance_id: &Json, params: &Json, callback: &RenderCallback, result: Json) {
    let Some((env, handle)) = result.opaque_parts() else {
        callback(result_value(-1, None, Some("invalid result from arkts")));
        return;
    };
    let snapshot_type = snapshot_type(params);
    if snapshot_type.is_empty() {
        callback(result_value(-1, None, Some("type is required")));
        return;
    }
    let Some(core) = crate::context::core_for(&instance_id.as_ref().to_string_lossy()) else {
        callback(result_value(-1, None, Some("invalid result from arkts")));
        return;
    };
    #[cfg(target_env = "ohos")]
    {
        process_snapshot_result(&core, env as *mut c_void, handle as *mut c_void, &snapshot_type, callback);
    }
    #[cfg(not(target_env = "ohos"))]
    {
        let _ = (core, env, handle, callback);
    }
}

#[cfg(target_env = "ohos")]
fn process_snapshot_result(
    core: &Arc<crate::core::RenderCore>,
    env: *mut c_void,
    handle: *mut c_void,
    snapshot_type: &str,
    callback: &RenderCallback,
) {
    use kr_ffi::bindings::napi::{napi_env, napi_value__};
    use crate::arkts::napi;

    let env = env as napi_env;
    // SAFETY: the sidecar holds a live `{env, value}` pair of this thread.
    let snapshot_napi = handle as *mut napi_value__;
    let snapshot_data = napi::array_element(env, snapshot_napi, 0);

    if snapshot_type == "file" {
        let path = napi::string_utf16(env, napi::object_property(env, snapshot_data, "path"));
        let path_uri = napi::string_utf16(env, napi::object_property(env, snapshot_data, "pathURI"));
        if path.is_empty() {
            callback(result_value(-1, None, Some("snapshot path is empty")));
            return;
        }
        // `ProcessSnapshotResultWithFileType`: the written file's URI.
        callback(result_value(0, Some(&path_uri), None));
        return;
    }

    let drawable_descriptor = napi::object_property(env, snapshot_data, "drawableDescriptor");
    if napi::is_null_or_undefined(env, drawable_descriptor) {
        let message = napi::string_utf16(env, napi::object_property(env, snapshot_data, "message"));
        let message = String::from_utf16_lossy(&message);
        callback(result_value(-1, None, Some(&message)));
        return;
    }
    let pixel_map = napi::object_property(env, snapshot_data, "pixelMap");
    let mut descriptor_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: converts the ArkTS drawable descriptor; NULL when it failed.
    unsafe {
        kr_ffi::bindings::napi::OH_ArkUI_GetDrawableDescriptorFromNapiValue(
            env,
            drawable_descriptor,
            &mut descriptor_ptr as *mut *mut c_void as *mut *mut kr_ffi::bindings::napi::ArkUI_DrawableDescriptor,
        );
    }
    // Shares ownership with the cache; disposed here when it is not cached.
    let descriptor = Drawable(descriptor_ptr);
    if snapshot_type == "dataUri" {
        match pack_to_data_uri(env as *mut c_void, pixel_map as *mut c_void) {
            Some(data) => callback(result_value(0, Some(&data), None)),
            None => callback(result_value(0, None, None)),
        }
        return;
    }
    if snapshot_type == "cacheKey" {
        let path = napi::string_utf16(env, napi::object_property(env, snapshot_data, "path"));
        let path_uri = napi::string_utf16(env, napi::object_property(env, snapshot_data, "pathURI"));
        let key = format!("{SNAPSHOT_SRC_PREFIX}{:p}", descriptor_ptr);
        let path = String::from_utf16_lossy(&path);
        let path_uri = String::from_utf16_lossy(&path_uri);
        let drawable_ref = create_reference(env, drawable_descriptor);
        let pixel_map_ref = create_reference(env, pixel_map);
        {
            let mut manager = core.snapshot_manager();
            manager.cache_snapshot(env as *mut c_void, drawable_ref, pixel_map_ref, descriptor, &key);
        }
        update_cached_snapshot_uri_after_delay(
            TIME_TO_UPDATE_SNAPSHOT_URI_MS,
            key.clone(),
            path,
            path_uri,
            Arc::downgrade(core),
        );
        let data: Vec<u16> = key.encode_utf16().collect();
        callback(result_value(0, Some(&data), None));
    }
}

#[cfg(target_env = "ohos")]
fn create_reference(env: kr_ffi::bindings::napi::napi_env, value: kr_ffi::bindings::napi::napi_value) -> *mut c_void {
    use kr_ffi::bindings::napi::{napi_create_reference, napi_ref};
    let mut reference: napi_ref = std::ptr::null_mut();
    // SAFETY: keeps `value` alive with a reference of count 1.
    unsafe {
        napi_create_reference(env, value, 1, &mut reference);
    }
    reference as *mut c_void
}

/// `ProcessSnapshotResultWithDataType`: PixelMap -> PNG (`OH_ImagePacker_PackToData`,
/// quality 80) -> base64 data URI. `None` when packing failed.
#[cfg(target_env = "ohos")]
fn pack_to_data_uri(env: *mut c_void, pixel_map: *mut c_void) -> Option<Vec<u16>> {
    use kr_ffi::bindings::image::{
        ImagePacker_Opts_, OhosPixelMapInfos, OH_ImagePacker_Create, OH_ImagePacker_InitNative,
        OH_ImagePacker_PackToData, OH_ImagePacker_Release, OH_PixelMap_GetImageInfo, OH_PixelMap_InitNativePixelMap,
    };

    // The image MDK declares its own opaque napi types; same pointers.
    let env = env as *mut kr_ffi::bindings::image::napi_env__;
    let pixel_map = pixel_map as *mut kr_ffi::bindings::image::napi_value__;
    let mut packer: kr_ffi::bindings::image::napi_value = std::ptr::null_mut();
    // SAFETY: every handle is checked before use and released exactly once.
    unsafe {
        let native_pixel_map = OH_PixelMap_InitNativePixelMap(env, pixel_map);
        if native_pixel_map.is_null() {
            return None;
        }
        let mut info = OhosPixelMapInfos {
            width: 0,
            height: 0,
            rowSize: 0,
            pixelFormat: 0,
        };
        OH_PixelMap_GetImageInfo(native_pixel_map, &mut info);
        let capacity = info.width as usize * info.height as usize * 4;
        if capacity == 0 {
            return None;
        }
        let mut out_data = vec![0u8; capacity];
        let mut size = capacity;
        if OH_ImagePacker_Create(env, &mut packer) != 0 {
            return None;
        }
        let image_packer = OH_ImagePacker_InitNative(env, packer);
        let mut opts = ImagePacker_Opts_ {
            format: c"image/png".as_ptr(),
            quality: 80,
        };
        let err = OH_ImagePacker_PackToData(image_packer, pixel_map, &mut opts, out_data.as_mut_ptr(), &mut size);
        OH_ImagePacker_Release(image_packer);
        if err != 0 || size > out_data.len() {
            return None;
        }
        let data_uri = png_data_uri(&out_data[..size]);
        Some(data_uri.encode_utf16().collect())
    }
}

/// `UpdateCachedSnapshotUriAfterDelay`: polls for the file ArkTS writes
/// (`delay`, `2 * delay`, ... up to `MAX_DELAY_DURATION_MS`), then stores
/// its URI in the cache on the main thread.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
fn update_cached_snapshot_uri_after_delay(
    delay_ms: i32,
    key: String,
    path: String,
    path_uri: String,
    core: std::sync::Weak<crate::core::RenderCore>,
) {
    crate::scheduler::context_scheduler::schedule_task(
        delay_ms,
        Some(Box::new(move || {
            if Path::new(&path).exists() {
                // The file exists: publish its URI to the page cache.
                crate::scheduler::context_scheduler::schedule_task_on_main_thread(
                    false,
                    Some(Box::new(move || {
                        if let Some(core) = core.upgrade() {
                            core.snapshot_manager().update_snapshot(&path_uri, &key);
                        }
                    })),
                );
            } else if let Some(next_delay) = next_delay(delay_ms) {
                // Page gone: nothing left to update.
                if core.upgrade().is_some() {
                    update_cached_snapshot_uri_after_delay(next_delay, key, path, path_uri, core);
                }
            }
        })),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_data_uri_matches_the_cpp_format() {
        assert_eq!(
            png_data_uri(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]),
            "data:image/png;base64,iVBORw0KGgo="
        );
        assert_eq!(png_data_uri(b""), "data:image/png;base64,");
    }

    #[test]
    fn result_value_carries_data_or_message() {
        let ok = result_value(0, Some(&[0x61, 0x62]), None);
        assert_eq!(ok.as_ref().get("code").unwrap().to_int(9), 0);
        assert_eq!(ok.as_ref().get("data").unwrap().to_string_lossy(), "ab");
        assert!(ok.as_ref().get("message").is_none());

        let failed = result_value(-1, Some(&[0x61]), Some("type is required"));
        assert_eq!(failed.as_ref().get("code").unwrap().to_int(9), -1);
        assert_eq!(failed.as_ref().get("message").unwrap().to_string_lossy(), "type is required");
        assert!(failed.as_ref().get("data").is_none());
    }

    #[test]
    fn snapshot_type_reads_through_a_json_string() {
        let map = Json::parse(r#"{"type":"cacheKey"}"#).unwrap();
        assert_eq!(snapshot_type(&map), "cacheKey");
        let text = Json::string(r#"{"type":"dataUri"}"#);
        assert_eq!(snapshot_type(&text), "dataUri");
        assert_eq!(snapshot_type(&Json::parse("{}").unwrap()), "");
        assert_eq!(snapshot_type(&Json::null()), "");
    }

    #[test]
    fn backoff_doubles_below_the_cap() {
        assert_eq!(next_delay(100), Some(200));
        assert_eq!(next_delay(500), Some(1000));
        assert_eq!(next_delay(1000), None);
    }

    #[cfg(not(target_env = "ohos"))]
    #[test]
    fn cache_entries_follow_the_cpp_lifecycle_on_host() {
        let mut manager = SnapshotManager::default();
        manager.cache_snapshot(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), "k");
        assert_eq!(manager.len(), 1);
        manager.update_snapshot("file://a.png", "k");
        let applied = std::cell::Cell::new(None);
        let set_src = |node: *mut c_void, src: Src<'_>| {
            applied.set(Some((node as usize, matches!(src, Src::Uri("file://a.png")))));
        };
        let node = 0x10usize as *mut c_void;
        assert!(manager.set_cached_snapshot_to_node(node, "k", &set_src));
        assert_eq!(applied.get(), Some((0x10, true)));
        assert!(!manager.set_cached_snapshot_to_node(node, "missing", &set_src));
        // No descriptor on the host: an entry without a URI has no source.
        manager.update_snapshot("", "k");
        assert!(!manager.set_cached_snapshot_to_node(node, "k", &set_src));
        manager.cache_snapshot(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), "k");
        assert_eq!(manager.len(), 1);
    }
}
