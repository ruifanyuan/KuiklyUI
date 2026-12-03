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

//! Port of `expand/components/richtext/KRCustomEmojiPixmapCache.{h,cpp}`:
//! the process-wide LRU (128) of decoded `OH_PixelmapNative` emoji images
//! with asynchronous pre-decoding. The C++ ran the decode jobs on its ffrt
//! serial queue (`KRDispatchQueue`); the jobs now run on a Rust serial
//! background queue ([`SerialQueue`], one lazily started `std::thread`).

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use kr_ffi::bindings::image::{
    OH_DecodingOptions_Create, OH_DecodingOptions_Release, OH_DecodingOptions_SetDesiredDynamicRange, OH_ImageSourceNative_CreateFromUri,
    OH_ImageSourceNative_CreatePixelmap, OH_ImageSourceNative_Release, OH_PixelmapNative, OH_PixelmapNative_Release,
};
use kr_thread::main_thread::run_on_main_thread;

/// Decoding complete callback: run on the main thread, also when the
/// decode failed.
pub type LoadedCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// A `OH_PixelmapNative` strong reference (`PixmapPtr`): the last
/// `Arc` releases the pixelmap.
pub struct Pixmap(pub *mut OH_PixelmapNative);

unsafe impl Send for Pixmap {}
unsafe impl Sync for Pixmap {}

impl Drop for Pixmap {
    fn drop(&mut self) {
        // SAFETY: the pointer was created by `OH_ImageSourceNative_CreatePixelmap`.
        unsafe { OH_PixelmapNative_Release(self.0) };
    }
}

/// `WrapPixmap`.
fn wrap_pixmap(raw: *mut OH_PixelmapNative) -> Option<Arc<Pixmap>> {
    (!raw.is_null()).then(|| Arc::new(Pixmap(raw)))
}

struct Entry {
    pixmap: Arc<Pixmap>,
}

struct Cache {
    /// uri -> entry; `lru` holds the same keys, front = most recent.
    cache: HashMap<String, Entry>,
    lru: Vec<String>,
    /// uri -> callbacks waiting for the in-flight decode.
    waiters: HashMap<String, Vec<LoadedCallback>>,
}

/// A serial FIFO background queue on one lazily started `std::thread`
/// (`kuikly::dispatch::KRDispatchQueue` serial replacement).
pub struct SerialQueue {
    shared: Arc<QueueShared>,
}

struct QueueShared {
    tasks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
    started: Mutex<bool>,
    closed: Mutex<bool>,
    wake: Condvar,
}

impl Default for SerialQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl SerialQueue {
    pub fn new() -> SerialQueue {
        SerialQueue {
            shared: Arc::new(QueueShared {
                tasks: Mutex::new(Vec::new()),
                started: Mutex::new(false),
                closed: Mutex::new(false),
                wake: Condvar::new(),
            }),
        }
    }

    /// `Async`: appends a job; the worker thread is started with the first
    /// job and lives until the queue is dropped (pending jobs are dropped).
    pub fn async_(&self, task: impl FnOnce() + Send + 'static) {
        if *self.shared.closed.lock().unwrap_or_else(|p| p.into_inner()) {
            return;
        }
        self.shared.tasks.lock().unwrap_or_else(|p| p.into_inner()).push(Box::new(task));
        let mut started = self.shared.started.lock().unwrap_or_else(|p| p.into_inner());
        if !*started {
            *started = true;
            let shared = self.shared.clone();
            std::thread::spawn(move || Self::run(&shared));
        }
        drop(started);
        self.shared.wake.notify_one();
    }

    fn run(shared: &QueueShared) {
        loop {
            let task = {
                let mut tasks = shared.tasks.lock().unwrap_or_else(|p| p.into_inner());
                loop {
                    if *shared.closed.lock().unwrap_or_else(|p| p.into_inner()) {
                        return;
                    }
                    if !tasks.is_empty() {
                        break;
                    }
                    tasks = shared.wake.wait(tasks).unwrap_or_else(|p| p.into_inner());
                }
                tasks.remove(0)
            };
            task();
        }
    }
}

impl Drop for SerialQueue {
    fn drop(&mut self) {
        *self.shared.closed.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.shared.wake.notify_all();
    }
}

/// `KRCustomEmojiPixmapCache` (process singleton).
pub struct KRCustomEmojiPixmapCache {
    cache: Mutex<Cache>,
    decode_queue: SerialQueue,
}

impl Default for KRCustomEmojiPixmapCache {
    fn default() -> Self {
        Self::new()
    }
}

impl KRCustomEmojiPixmapCache {
    /// `kCapacity`.
    pub const CAPACITY: usize = 128;

    /// A fresh cache with its own decode queue (tests); use
    /// [`KRCustomEmojiPixmapCache::instance`] for the process singleton.
    pub fn new() -> KRCustomEmojiPixmapCache {
        KRCustomEmojiPixmapCache {
            cache: Mutex::new(Cache {
                cache: HashMap::new(),
                lru: Vec::new(),
                waiters: HashMap::new(),
            }),
            decode_queue: SerialQueue::new(),
        }
    }

    /// `GetInstance()`.
    pub fn instance() -> &'static KRCustomEmojiPixmapCache {
        static INSTANCE: OnceLock<KRCustomEmojiPixmapCache> = OnceLock::new();
        INSTANCE.get_or_init(KRCustomEmojiPixmapCache::new)
    }

    /// `Get(uri)`: the decoded pixmap, or `None` when not cached (yet).
    /// Touches the LRU order.
    pub fn get(&self, uri: &str) -> Option<Arc<Pixmap>> {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let pixmap = cache.cache.get(uri)?.pixmap.clone();
        Self::touch_locked(&mut cache, uri);
        Some(pixmap)
    }

    /// `Prefetch(uri, on_loaded)`: cached -> callback on the main thread;
    /// in flight -> appended to the waiters; otherwise a decode job is
    /// queued and every waiter is notified on the main thread when it ends.
    pub fn prefetch(&self, uri: &str, on_loaded: Option<LoadedCallback>) {
        if uri.is_empty() {
            if let Some(cb) = on_loaded {
                let uri = uri.to_owned();
                run_on_main_thread(Box::new(move || cb(&uri)), 0);
            }
            return;
        }
        let need_decode = {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.cache.contains_key(uri) {
                Self::touch_locked(&mut cache, uri);
                drop(cache);
                if let Some(cb) = on_loaded {
                    let uri = uri.to_owned();
                    run_on_main_thread(Box::new(move || cb(&uri)), 0);
                }
                return;
            }
            match cache.waiters.get_mut(uri) {
                None => {
                    cache.waiters.insert(uri.to_owned(), on_loaded.into_iter().collect());
                    true
                }
                Some(waiters) => {
                    waiters.extend(on_loaded);
                    false
                }
            }
        };
        if !need_decode {
            return;
        }
        let uri = uri.to_owned();
        self.decode_queue.async_(move || {
            // ---- background thread: decode ----
            let pm = Self::decode_from_uri(&uri);
            run_on_main_thread(
                Box::new(move || {
                    // ---- main thread: cache + notify ----
                    let this = KRCustomEmojiPixmapCache::instance();
                    let to_notify = {
                        let mut cache = this.cache.lock().unwrap_or_else(|p| p.into_inner());
                        let waiters = cache.waiters.remove(&uri).unwrap_or_default();
                        if let Some(pm) = pm {
                            Self::insert_locked(&mut cache, &uri, pm);
                        }
                        waiters
                    };
                    // Outside the lock: a callback may call back into the cache.
                    for cb in to_notify {
                        cb(&uri);
                    }
                }),
                0,
            );
        });
    }

    /// `Evict(uri)`: drops the cache's reference; callers keep theirs.
    pub fn evict(&self, uri: &str) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        Self::remove_locked(&mut cache, uri);
    }

    /// `Clear()`: empties the cache (waiters stay: their decode completes
    /// into an empty cache).
    pub fn clear(&self) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.cache.clear();
        cache.lru.clear();
    }

    fn remove_locked(cache: &mut Cache, uri: &str) {
        if cache.cache.remove(uri).is_some() {
            cache.lru.retain(|k| k != uri);
        }
    }

    /// `TouchLocked`: move `uri` to the front.
    fn touch_locked(cache: &mut Cache, uri: &str) {
        if !cache.cache.contains_key(uri) {
            return;
        }
        cache.lru.retain(|k| k != uri);
        cache.lru.insert(0, uri.to_owned());
    }

    /// `TrimLocked`: evict from the back while over capacity.
    fn trim_locked(cache: &mut Cache) {
        while cache.cache.len() > Self::CAPACITY {
            let Some(oldest) = cache.lru.pop() else { break };
            cache.cache.remove(&oldest);
        }
    }

    fn insert_locked(cache: &mut Cache, uri: &str, pixmap: Arc<Pixmap>) {
        if let Some(entry) = cache.cache.get_mut(uri) {
            entry.pixmap = pixmap;
        } else {
            cache.cache.insert(uri.to_owned(), Entry { pixmap });
        }
        cache.lru.retain(|k| k != uri);
        cache.lru.insert(0, uri.to_owned());
        Self::trim_locked(cache);
    }

    /// `DecodeFromUri`: `OH_ImageSourceNative_CreateFromUri` +
    /// `OH_ImageSourceNative_CreatePixelmap` with
    /// `IMAGE_DYNAMIC_RANGE_AUTO` (HDR / SDR adaptive, like
    /// `KRMemoryCacheModule`). `None` on failure.
    pub fn decode_from_uri(uri: &str) -> Option<Arc<Pixmap>> {
        if uri.is_empty() {
            return None;
        }
        let mut pixelmap: *mut OH_PixelmapNative = std::ptr::null_mut();
        let mut source = std::ptr::null_mut();
        // The API takes a mutable `char *`: copy the uri (API 12 signature).
        let mut mutable_uri = uri.as_bytes().to_vec();
        mutable_uri.push(0);
        // SAFETY: `mutable_uri` is NUL-terminated and outlives the call.
        let code = unsafe {
            OH_ImageSourceNative_CreateFromUri(
                mutable_uri.as_ptr() as *mut _,
                uri.len(),
                &mut source,
            )
        };
        if code != kr_ffi::bindings::image::Image_ErrorCode_IMAGE_SUCCESS || source.is_null() {
            kr_ffi::kr_log_error!("[KRCustomEmojiPixmapCache] CreateFromUri failed, uri={} code={}", uri, code);
            return None;
        }
        let mut ops = std::ptr::null_mut();
        // SAFETY: out pointers are live for the calls; `source` is valid.
        unsafe {
            if OH_DecodingOptions_Create(&mut ops) == kr_ffi::bindings::image::Image_ErrorCode_IMAGE_SUCCESS
                && !ops.is_null()
            {
                // AUTO: HDR resources decode to HDR pixmaps, others keep
                // their colour space; same as `KRMemoryCacheModule`.
                OH_DecodingOptions_SetDesiredDynamicRange(
                    ops,
                    kr_ffi::bindings::image::IMAGE_DYNAMIC_RANGE_IMAGE_DYNAMIC_RANGE_AUTO as i32,
                );
                OH_ImageSourceNative_CreatePixelmap(source, ops, &mut pixelmap);
                OH_DecodingOptions_Release(ops);
            }
            OH_ImageSourceNative_Release(source);
        }
        wrap_pixmap(pixelmap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_order_and_capacity() {
        let cache = KRCustomEmojiPixmapCache::new();
        {
            let mut state = cache.cache.lock().unwrap_or_else(|p| p.into_inner());
            for i in 0..(KRCustomEmojiPixmapCache::CAPACITY + 3) {
                let uri = format!("emoji://{i}");
                let pixmap = Arc::new(Pixmap(std::ptr::null_mut()));
                KRCustomEmojiPixmapCache::insert_locked(&mut state, &uri, pixmap);
            }
            assert_eq!(state.cache.len(), KRCustomEmojiPixmapCache::CAPACITY);
            assert!(!state.cache.contains_key("emoji://0"), "oldest evicted first");
            assert!(state.cache.contains_key("emoji://130"));
            assert_eq!(state.lru[0], "emoji://130");
            // Touching the oldest keeps it when the next insert trims.
            KRCustomEmojiPixmapCache::touch_locked(&mut state, "emoji://3");
            assert_eq!(state.lru[0], "emoji://3");
            let pixmap = Arc::new(Pixmap(std::ptr::null_mut()));
            KRCustomEmojiPixmapCache::insert_locked(&mut state, "emoji://new", pixmap);
            assert!(state.cache.contains_key("emoji://3"));
            assert!(!state.cache.contains_key("emoji://4"));
            KRCustomEmojiPixmapCache::remove_locked(&mut state, "emoji://3");
            assert!(!state.lru.iter().any(|k| k == "emoji://3"));
        }
    }

    #[test]
    fn empty_uri_and_misses() {
        let cache = KRCustomEmojiPixmapCache::new();
        assert!(cache.get("missing").is_none());
        assert!(KRCustomEmojiPixmapCache::decode_from_uri("").is_none());
        // The host stubs have no image stack: a real uri decodes to none.
        assert!(KRCustomEmojiPixmapCache::decode_from_uri("file:///nope.png").is_none());
        cache.prefetch("", Some(Arc::new(|_| {})));
        assert!(cache.cache.lock().unwrap_or_else(|p| p.into_inner()).waiters.is_empty());
    }

    #[test]
    fn serial_queue_runs_jobs_in_order_on_one_worker() {
        let queue = SerialQueue::new();
        let (tx, rx) = std::sync::mpsc::channel();
        let order = Arc::new(Mutex::new(Vec::new()));
        for i in 0..4 {
            let (tx, order) = (tx.clone(), order.clone());
            queue.async_(move || {
                order.lock().unwrap_or_else(|p| p.into_inner()).push(i);
                tx.send(()).unwrap();
            });
        }
        for _ in 0..4 {
            rx.recv_timeout(std::time::Duration::from_secs(5)).expect("job ran");
        }
        assert_eq!(*order.lock().unwrap_or_else(|p| p.into_inner()), vec![0, 1, 2, 3]);
        drop(queue);
    }
}
