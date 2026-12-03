//! `expand/modules/cache/KRMemoryCacheModule.{h,cpp}`: a per-page key/value
//! cache plus a pixelmap cache fed by `cacheImage`.

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_ffi::bindings::image::OH_PixelmapNative;
use kr_json::{Json, JsonType};

use crate::base::{map, utf16, ModuleBase};
use crate::ffi;

pub const NAME: &str = "KRMemoryCacheModule";
const METHOD_SET_OBJECT: &str = "setObject";
const METHOD_CACHE_IMAGE: &str = "cacheImage";
const ASSET_PREFIX: &str = "assets://";
const CACHE_KEY_PREFIX: &str = "data:image_Md5_";
const STATE_COMPLETE: &str = "Complete";
const STATE_IN_PROGRESS: &str = "InProgress";

/// `isNetwork`.
pub fn is_network(src: &str) -> bool {
    src.starts_with("https:") || src.starts_with("http:")
}

/// `isAssets`.
pub fn is_assets(src: &str) -> bool {
    src.starts_with(ASSET_PREFIX)
}

/// `GenerateCacheKey`: base64 for short sources, a hash for long ones.
/// The C++ used `std::hash<std::string>` (implementation defined); the port
/// uses md5 so the key is stable across runs and devices.
pub fn generate_cache_key(src: &str) -> String {
    let suffix = if src.len() > 200 {
        kr_codec::md5::md5(src.as_bytes())
    } else {
        kr_codec::base64::base64_encode(src.as_bytes())
    };
    format!("{CACHE_KEY_PREFIX}{suffix}")
}

/// An `OH_PixelmapNative *` owned by the cache (released in `on_destroy`).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Pixelmap(*mut OH_PixelmapNative);

// The handle is only used through the image NDK, which is thread agnostic.
unsafe impl Send for Pixelmap {}
unsafe impl Sync for Pixelmap {}

pub struct MemoryCacheModule {
    base: ModuleBase,
    cache_map: Mutex<HashMap<String, Json>>,
    image_cache_map: Mutex<HashMap<String, Pixelmap>>,
    self_weak: OnceLock<Weak<MemoryCacheModule>>,
}

impl Default for MemoryCacheModule {
    fn default() -> Self {
        MemoryCacheModule {
            base: ModuleBase::new(),
            cache_map: Mutex::new(HashMap::new()),
            image_cache_map: Mutex::new(HashMap::new()),
            self_weak: OnceLock::new(),
        }
    }
}

impl MemoryCacheModule {
    /// Creates the module and records a weak self reference for the
    /// asynchronous network callback (C++: `shared_from_this`).
    pub fn new_shared() -> Arc<MemoryCacheModule> {
        let module = Arc::new(MemoryCacheModule::default());
        let _ = module.self_weak.set(Arc::downgrade(&module));
        module
    }

    fn weak(&self) -> Weak<MemoryCacheModule> {
        self.self_weak.get().cloned().unwrap_or_default()
    }

    /// `Get`: the stored value (JSON null when absent).
    pub fn get(&self, key: &str) -> Json {
        self.cache_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()
            .unwrap_or_else(Json::null)
    }

    /// `GetImage`: a borrowed pixelmap valid while it stays cached.
    pub fn get_image(&self, key: &str) -> *mut OH_PixelmapNative {
        self.image_cache_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .map(|p| p.0)
            .unwrap_or(std::ptr::null_mut())
    }

    fn take_image(&self, key: &str) -> Option<Pixelmap> {
        self.image_cache_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key)
    }

    /// `SetObject`: `{"key", "value"}`; a cached pixelmap under the same
    /// key is released.
    pub fn set_object(&self, params: Arg<'_>) -> Json {
        let object = value::parsed(params).unwrap_or_else(Json::object);
        let key = object
            .as_ref()
            .get("key")
            .map(|v| value::to_string(Some(v)))
            .unwrap_or_default();
        let value = object.as_ref().get("value").map(|v| v.retain());
        self.cache_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.clone(), value.unwrap_or_else(Json::null));
        if let Some(pixelmap) = self.take_image(&key) {
            // SAFETY: the cache owned exactly one reference to the pixelmap.
            unsafe { ffi::release_pixelmap(pixelmap.0) };
        }
        Json::null()
    }

    /// `SetImage`.
    pub fn set_image(&self, cache_key: &str, pixelmap: *mut OH_PixelmapNative) {
        let existing = self
            .image_cache_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(cache_key.to_owned(), Pixelmap(pixelmap));
        if let Some(existing) = existing {
            // SAFETY: the cache owned exactly one reference to the pixelmap.
            unsafe { ffi::release_pixelmap(existing.0) };
        }
    }

    /// `CacheImage`: `{"src"}` -> `{state, errorCode, errorMsg?, cacheKey?, width?, height?}`.
    /// Local images resolve synchronously; network images return
    /// `InProgress` and deliver the final result through `callback`.
    pub fn cache_image(&self, params: Arg<'_>, callback: Option<RenderCallback>) -> Json {
        let parsed = value::parsed(params).unwrap_or_else(Json::object);
        let src16 = match parsed.as_ref().get("src").map(|v| v.ty()) {
            Some(JsonType::Utf16String) => parsed
                .as_ref()
                .get("src")
                .and_then(|v| v.as_utf16())
                .map(|u| u.to_vec())
                .unwrap_or_default(),
            _ => parsed
                .as_ref()
                .get("src")
                .map(|v| value::to_string(Some(v)))
                .unwrap_or_default()
                .encode_utf16()
                .collect(),
        };
        let mut src = String::from_utf16_lossy(&src16);
        let cache_key = generate_cache_key(&src);

        let cached = self.get_image(&cache_key);
        if !cached.is_null() {
            let result = self.generate_result(&cache_key, cached);
            if let Some(callback) = &callback {
                callback(result.clone());
            }
            return result;
        }

        if is_assets(&src) {
            let resfile_dir = self.base.resfile_dir();
            if !resfile_dir.is_empty() {
                src = format!("{resfile_dir}/{}", &src[ASSET_PREFIX.len()..]);
            }
        }
        if !is_network(&src) {
            let pixelmap = load_pixelmap_from_local(&src);
            let result = if pixelmap.is_null() {
                generate_error(-1, "failed to load image from local: invalid src")
            } else {
                self.set_image(&cache_key, pixelmap);
                self.generate_result(&cache_key, pixelmap)
            };
            if let Some(callback) = &callback {
                callback(result.clone());
            }
            return result;
        }

        // Network source: ask the ArkTS network module, finish in its callback.
        if self.base.root().is_some() {
            let weak = self.weak();
            let cache_key = cache_key.clone();
            let fetch_callback: RenderCallback = Arc::new(move |res: Json| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let mut pixelmap = std::ptr::null_mut();
                let is_string =
                    matches!(res.as_ref().ty(), JsonType::String | JsonType::Utf16String);
                if !res.as_ref().is_null() && is_string {
                    let file_path = res.as_ref().to_string_lossy();
                    if !file_path.is_empty() {
                        pixelmap = load_pixelmap_from_local(&file_path);
                    }
                }
                let result = if pixelmap.is_null() {
                    generate_error(-1, "fetch failed")
                } else {
                    this.set_image(&cache_key, pixelmap);
                    this.generate_result(&cache_key, pixelmap)
                };
                if let Some(callback) = &callback {
                    callback(result.clone());
                }
            });
            let src_value = Json::string_utf16(&src16);
            self.base.call_arkts_method_on(
                crate::network::NAME,
                "FetchFileByDownloadOrCache",
                Some(src_value.as_ref()),
                Some(fetch_callback),
                false,
                false,
            );
            return map(vec![
                ("state", Json::string(STATE_IN_PROGRESS)),
                ("errorCode", Json::int(0)),
                ("errorMsg", utf16("loading async")),
            ]);
        }
        let result = generate_error(-1, "network module required");
        if let Some(callback) = &callback {
            callback(result.clone());
        }
        result
    }

    /// `GenerateResult`.
    pub fn generate_result(&self, cache_key: &str, pixelmap: *mut OH_PixelmapNative) -> Json {
        let (width, height) = ffi::pixelmap_size(pixelmap);
        map(vec![
            ("state", Json::string(STATE_COMPLETE)),
            ("errorCode", Json::int(0)),
            ("cacheKey", utf16(cache_key)),
            ("width", Json::int32(width as i32)),
            ("height", Json::int32(height as i32)),
        ])
    }
}

/// `GenerateError`.
pub fn generate_error(code: i32, message: &str) -> Json {
    map(vec![
        ("state", Json::string(STATE_COMPLETE)),
        ("errorCode", Json::int(i64::from(code))),
        ("errorMsg", utf16(message)),
    ])
}

/// `LoadPixelmapFromLocal` (`OH_ImageSourceNative_CreateFromUri`).
pub fn load_pixelmap_from_local(src: &str) -> *mut OH_PixelmapNative {
    let mut pixelmap: *mut OH_PixelmapNative = std::ptr::null_mut();
    let Ok(c_src) = CString::new(src) else {
        return pixelmap;
    };
    let (source, code) = ffi::image_source_from_uri(&c_src, src.len());
    if code != 0 {
        crate::base::log_error(
            NAME,
            &format!("failed to create image source from uri: {src}, error code: {code}"),
        );
        return pixelmap;
    }
    pixelmap = ffi::image_source_create_pixelmap(source);
    ffi::image_source_release(source);
    pixelmap
}

impl Module for MemoryCacheModule {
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
        Some(match method {
            METHOD_SET_OBJECT => self.set_object(params),
            METHOD_CACHE_IMAGE => self.cache_image(params, callback),
            _ => Json::null(),
        })
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {
        let pixelmaps: Vec<Pixelmap> = {
            let mut cache = self
                .image_cache_map
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let drained: Vec<Pixelmap> = cache.drain().map(|(_, p)| p).collect();
            drained
        };
        for pixelmap in pixelmaps {
            // SAFETY: the cache owned exactly one reference to the pixelmap.
            unsafe { ffi::release_pixelmap(pixelmap.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_uses_base64_for_short_sources_and_md5_for_long_ones() {
        assert_eq!(generate_cache_key("abc"), "data:image_Md5_YWJj");
        let long = "x".repeat(201);
        let key = generate_cache_key(&long);
        assert!(key.starts_with(CACHE_KEY_PREFIX));
        assert_eq!(key.len(), CACHE_KEY_PREFIX.len() + 16);
        assert_eq!(generate_cache_key(&long), key);
    }

    #[test]
    fn source_classification() {
        assert!(is_network("https://a/b.png"));
        assert!(is_network("http://a"));
        assert!(!is_network("file:///a"));
        assert!(is_assets("assets://a.png"));
        assert!(!is_assets("asset://a.png"));
    }

    #[test]
    fn set_object_stores_values_and_reports_errors() {
        let module = MemoryCacheModule::default();
        let params = Json::parse(r#"{"key":"k","value":"data:image/png;base64,AA=="}"#).unwrap();
        assert!(module.set_object(Some(params.as_ref())).as_ref().is_null());
        assert_eq!(
            module.get("k").as_ref().to_string_lossy(),
            "data:image/png;base64,AA=="
        );
        assert!(module.get("missing").as_ref().is_null());
        let err = generate_error(-1, "fetch failed");
        assert_eq!(
            err.as_ref().get("state").unwrap().to_string_lossy(),
            "Complete"
        );
        assert_eq!(err.as_ref().get("errorCode").unwrap().to_int(0), -1);
        assert_eq!(
            err.as_ref().get("errorMsg").unwrap().to_string_lossy(),
            "fetch failed"
        );
    }
}
