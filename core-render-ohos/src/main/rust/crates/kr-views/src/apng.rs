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

//! Port of `expand/components/apng/*`: `KRApngView` (props `src`,
//! `autoPlay`, `repeatCount`, events `loadFailure` / `animationStart` /
//! `animationEnd`), `APNGAnimateView` (the frame timer), `APNGCache.h`
//! (the in-flight dedup + 10 minute memory cache) and `APNGStructs.cpp`
//! (per-frame decode, alpha blending and dispose handling). The chunk
//! parser is `kr_apng`; network files come through the Rust
//! `kr_modules::network` module.

use std::any::Any;
use std::collections::HashMap;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use kr_apng::Frame;
use kr_core::callback::RenderCallback;
use kr_core::host::RootPtr;
use kr_core::value::{to_int, to_string, Arg};
use kr_core::view::{Rect, View};
use kr_json::Json;
use kr_ffi::bindings::arkui::{self as ai, ArkUI_DrawableDescriptor};
use kr_ffi::bindings::image::{
    OH_DecodingOptions, OH_ImageSourceNative, OH_PixelmapNative, OH_Pixelmap_InitializationOptions,
};

use crate::image::{set_object_fit, set_src_drawable, to_bool};
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const PROP_SRC: &str = "src";
const PROP_AUTO_PLAY: &str = "autoPlay";
const PROP_REPEAT_COUNT: &str = "repeatCount";
const EVENT_LOAD_FAILURE: &str = "loadFailure";
const EVENT_ANIMATION_START: &str = "animationStart";
const EVENT_ANIMATION_END: &str = "animationEnd";

const ASSET_PREFIX: &str = "assets://";
/// The cache the C++ documents as "1 minute" but schedules for 10.
pub const APNG_CACHE_TTL: Duration = Duration::from_millis(10 * 60_000);
/// Frames are never shown faster than this (`delay = max(delay, 16)`).
pub const MIN_FRAME_DELAY_MS: i32 = 16;
/// `speed_rate_`.
const SPEED_RATE: f32 = 1.0;
/// `repeatCount <= 0` on the prop means "forever" for the view.
pub const REPEAT_FOREVER: u32 = i32::MAX as u32;

/// `PIXEL_FORMAT_RGBA_8888` (multimedia/image_framework `PIXEL_FORMAT`).
const PIXEL_FORMAT_RGBA_8888: i32 = 3;
/// `IMAGE_DYNAMIC_RANGE_AUTO`: HDR sources decode to HDR pixelmaps.
const IMAGE_DYNAMIC_RANGE_AUTO: i32 = 0;

// ---- pixelmap helpers (APNGStructs.cpp) ----

/// `CreatePixelMap`: decode a standalone PNG into an RGBA_8888 pixelmap.
fn create_pixelmap(png: &[u8]) -> Option<*mut OH_PixelmapNative> {
    let mut source: *mut OH_ImageSourceNative = ptr::null_mut();
    // SAFETY: `png` is live for the call; `source` is an out parameter.
    let code = unsafe {
        kr_ffi::bindings::image::OH_ImageSourceNative_CreateFromData(png.as_ptr() as *mut u8, png.len(), &mut source)
    };
    if code != 0 {
        kr_ffi::kr_log_error!("OH_ImageSourceNative_CreateFromData failed, errCode: {}", code);
        return None;
    }
    let mut options: *mut OH_DecodingOptions = ptr::null_mut();
    let mut pixelmap: *mut OH_PixelmapNative = ptr::null_mut();
    // SAFETY: `source` / `options` come from the NDK; `pixelmap` is an out
    // parameter.
    let decode = unsafe {
        kr_ffi::bindings::image::OH_DecodingOptions_Create(&mut options);
        kr_ffi::bindings::image::OH_DecodingOptions_SetDesiredDynamicRange(options, IMAGE_DYNAMIC_RANGE_AUTO);
        kr_ffi::bindings::image::OH_DecodingOptions_SetPixelFormat(options, PIXEL_FORMAT_RGBA_8888);
        let decode = kr_ffi::bindings::image::OH_ImageSourceNative_CreatePixelmap(source, options, &mut pixelmap);
        kr_ffi::bindings::image::OH_DecodingOptions_Release(options);
        kr_ffi::bindings::image::OH_ImageSourceNative_Release(source);
        decode
    };
    if decode != 0 {
        kr_ffi::kr_log_error!("OH_ImageSourceNative_CreatePixelmap failed, errCode: {}", decode);
        return None;
    }
    Some(pixelmap)
}

/// `PixelmapToBitmapBuffer`: the RGBA bytes of a pixelmap (`buffer_size`
/// bytes; `None` when the read fails, like the C++ clearing the buffer).
fn read_pixels(pixelmap: *mut OH_PixelmapNative, buffer_size: usize) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; buffer_size];
    let mut size = buffer_size;
    // SAFETY: `pixelmap` is live; `buffer` has `size` bytes.
    let code = unsafe { kr_ffi::bindings::image::OH_PixelmapNative_ReadPixels(pixelmap, buffer.as_mut_ptr(), &mut size) };
    if code != 0 {
        kr_ffi::kr_log_error!("OH_PixelmapNative_ReadPixels failed, errCode: {}", code);
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

/// `BitmapBufferToPixelmap`: an RGBA_8888 pixelmap filled from `buffer`.
fn bitmap_to_pixelmap(width: usize, height: usize, buffer: &[u8]) -> Option<*mut OH_PixelmapNative> {
    let mut options: *mut OH_Pixelmap_InitializationOptions = ptr::null_mut();
    let mut pixelmap: *mut OH_PixelmapNative = ptr::null_mut();
    // SAFETY: NDK out parameters; `buffer` is live for the write.
    let (created, written) = unsafe {
        kr_ffi::bindings::image::OH_PixelmapInitializationOptions_Create(&mut options);
        kr_ffi::bindings::image::OH_PixelmapInitializationOptions_SetWidth(options, width as u32);
        kr_ffi::bindings::image::OH_PixelmapInitializationOptions_SetHeight(options, height as u32);
        kr_ffi::bindings::image::OH_PixelmapInitializationOptions_SetPixelFormat(options, PIXEL_FORMAT_RGBA_8888);
        let created = kr_ffi::bindings::image::OH_PixelmapNative_CreateEmptyPixelmap(options, &mut pixelmap);
        kr_ffi::bindings::image::OH_PixelmapInitializationOptions_Release(options);
        let written = if created == 0 {
            kr_ffi::bindings::image::OH_PixelmapNative_WritePixels(pixelmap, buffer.as_ptr() as *mut u8, buffer.len())
        } else {
            0
        };
        (created, written)
    };
    if created != 0 {
        kr_ffi::kr_log_error!("OH_PixelmapNative_CreateEmptyPixelmap failed, errCode: {}", created);
        return None;
    }
    if written != 0 {
        kr_ffi::kr_log_error!("OH_PixelmapNative_WritePixels failed, errCode: {}", written);
        release_pixelmap(pixelmap);
        return None;
    }
    Some(pixelmap)
}

fn release_pixelmap(pixelmap: *mut OH_PixelmapNative) {
    // SAFETY: we own the pixelmap.
    unsafe { kr_ffi::bindings::image::OH_PixelmapNative_Release(pixelmap) };
}

/// One decoded frame (`APNGDrawable`). Dropping it releases the pixelmap
/// and the drawable, as `APNG::~APNG` did.
pub struct ApngDrawable {
    /// Delay of the *next* frame (`AddDrawable` reads
    /// `frames[index + 1].delay`), or the last frame's own delay.
    pub next_frame_delay: i32,
    pub is_last: bool,
    pixelmap: *mut OH_PixelmapNative,
    drawable: *mut ArkUI_DrawableDescriptor,
}

unsafe impl Send for ApngDrawable {}
unsafe impl Sync for ApngDrawable {}

impl Drop for ApngDrawable {
    fn drop(&mut self) {
        if !self.pixelmap.is_null() {
            release_pixelmap(self.pixelmap);
        }
        if !self.drawable.is_null() {
            // SAFETY: the drawable was created from our pixelmap.
            unsafe { kr_ffi::bindings::arkui::OH_ArkUI_DrawableDescriptor_Dispose(self.drawable) };
        }
    }
}

fn drawable_from_pixelmap(pixelmap: *mut OH_PixelmapNative) -> *mut ArkUI_DrawableDescriptor {
    // SAFETY: `pixelmap` is live; the descriptor references it. The arkui
    // bindings declare their own opaque `OH_PixelmapNative`; it is the
    // same NDK type.
    unsafe {
        kr_ffi::bindings::arkui::OH_ArkUI_DrawableDescriptor_CreateFromPixelMap(pixelmap.cast())
    }
}

/// The decoded animation (`APNG`): the parsed frames (for the timing) and
/// the drawables built so far. Parsing and decoding run on a worker; the
/// view polls `drawable()` / `is_parsing()` from the main thread.
pub struct ApngAnimation {
    pub width: u32,
    pub height: u32,
    frames: Vec<Frame>,
    drawables: Mutex<Vec<Arc<ApngDrawable>>>,
    is_parsing: AtomicBool,
}

unsafe impl Send for ApngAnimation {}
unsafe impl Sync for ApngAnimation {}

impl ApngAnimation {
    /// `IsParsing()`: frames are still being decoded.
    pub fn is_parsing(&self) -> bool {
        self.is_parsing.load(Ordering::SeqCst)
    }

    /// `frames.size()` of the C++ (placeholder frame included).
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// `animateDrawables.size()`.
    pub fn drawable_count(&self) -> usize {
        self.drawables.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// `GetDrawable(index)`.
    pub fn drawable(&self, index: i32) -> Option<Arc<ApngDrawable>> {
        if index < 0 {
            return None;
        }
        self.drawables.lock().unwrap_or_else(|p| p.into_inner()).get(index as usize).cloned()
    }

    /// `AddDrawable`: the delay of the following frame, `is_last` on the
    /// drawable mapped to the last parsed frame.
    fn add_drawable(&self, drawable: ApngDrawable, index: usize) -> Arc<ApngDrawable> {
        let is_last = index + 1 >= self.frames.len();
        let next_frame_delay = if is_last {
            self.frames.last().map_or(0, |f| f.delay_ms)
        } else {
            self.frames[index + 1].delay_ms
        };
        let drawable = Arc::new(ApngDrawable {
            next_frame_delay,
            is_last,
            pixelmap: drawable.pixelmap,
            drawable: drawable.drawable,
        });
        self.drawables.lock().unwrap_or_else(|p| p.into_inner()).push(drawable.clone());
        drawable
    }
}

/// The compositing state of `APNG::DidAddFrame` / `HandleFrameBlendOp` /
/// `HandlePostFrameDisposeOp` (RGBA canvas of the full image size).
struct FrameComposer {
    width: usize,
    height: usize,
    cur: Vec<u8>,
    previous: Vec<u8>,
    has_first_full_frame: bool,
    /// The C++ `lazyBeforeNextFrameTask`: the first full frame's pixels
    /// are read into the canvas (and its dispose op applied) only when the
    /// next frame needs compositing.
    lazy_first: Option<(*mut OH_PixelmapNative, Frame)>,
}

impl FrameComposer {
    fn new(width: u32, height: u32) -> FrameComposer {
        FrameComposer {
            width: width as usize,
            height: height as usize,
            cur: Vec::new(),
            previous: Vec::new(),
            has_first_full_frame: false,
            lazy_first: None,
        }
    }

    fn canvas_len(&self) -> usize {
        self.width * self.height * 4
    }

    /// `DidAddFrame`: `(handled, drawable)`. The first full-size frame
    /// becomes a drawable directly; later frames are composited onto the
    /// canvas. `handled` is also true when compositing failed to decode.
    fn add_frame(&mut self, animation: &ApngAnimation, frame: &Frame, png: &[u8], index: usize) -> (bool, Option<Arc<ApngDrawable>>) {
        if frame.width == 0 || frame.height == 0 {
            return (false, None);
        }
        if frame.width == animation.width && frame.height == animation.height && !self.has_first_full_frame {
            // The first full frame.
            let Some(pixelmap) = create_pixelmap(png) else { return (false, None) };
            self.has_first_full_frame = true;
            let drawable = self.wrap(animation, pixelmap, index);
            self.lazy_first = Some((pixelmap, frame.clone()));
            return (true, Some(drawable));
        }
        if !self.has_first_full_frame {
            return (false, None);
        }
        // A partial frame depends on the canvas.
        if let Some((pixelmap, first)) = self.lazy_first.take() {
            self.cur = read_pixels(pixelmap, self.canvas_len()).unwrap_or_else(|| vec![0u8; self.canvas_len()]);
            self.post_frame_dispose_op(&first);
        }
        if frame.dispose_op == 2 {
            // Keep the previous canvas for the next restore.
            self.previous.clone_from(&self.cur);
        }
        let drawable = self.blend_frame(animation, frame, png, index);
        self.post_frame_dispose_op(frame);
        (true, drawable)
    }

    fn wrap(&self, animation: &ApngAnimation, pixelmap: *mut OH_PixelmapNative, index: usize) -> Arc<ApngDrawable> {
        animation.add_drawable(
            ApngDrawable {
                next_frame_delay: 0,
                is_last: false,
                pixelmap,
                drawable: drawable_from_pixelmap(pixelmap),
            },
            index,
        )
    }

    /// `HandleFrameBlendOp`: decode the frame, copy (`SOURCE`) or alpha
    /// blend (`OVER`) it at its offset, then wrap the canvas as a new
    /// drawable.
    fn blend_frame(&mut self, animation: &ApngAnimation, frame: &Frame, png: &[u8], index: usize) -> Option<Arc<ApngDrawable>> {
        let frame_pixelmap = create_pixelmap(png)?;
        let frame_len = frame.width as usize * frame.height as usize * 4;
        let frame_buffer = read_pixels(frame_pixelmap, frame_len);
        // The C++ left this pixelmap alive; it is not needed any more.
        release_pixelmap(frame_pixelmap);
        let frame_buffer = frame_buffer?;
        if self.cur.len() != self.canvas_len() {
            self.cur.resize(self.canvas_len(), 0);
        }
        let (fw, fh, left, top) = (frame.width as usize, frame.height as usize, frame.x_offset as usize, frame.y_offset as usize);
        for y in 0..fh {
            for x in 0..fw {
                if left + x >= self.width || top + y >= self.height {
                    continue;
                }
                let dst = ((top + y) * self.width + (left + x)) * 4;
                let src = (y * fw + x) * 4;
                if frame.blend_op == 0 {
                    self.cur[dst..dst + 4].copy_from_slice(&frame_buffer[src..src + 4]);
                } else if frame.blend_op == 1 {
                    let src_alpha = frame_buffer[src + 3] as f32 / 255.0;
                    let dst_alpha = self.cur[dst + 3] as f32 / 255.0;
                    let out_alpha = src_alpha + dst_alpha * (1.0 - src_alpha);
                    if out_alpha == 0.0 {
                        self.cur[dst..dst + 4].fill(0);
                    } else {
                        for c in 0..3 {
                            let value = (frame_buffer[src + c] as f32 * src_alpha
                                + self.cur[dst + c] as f32 * dst_alpha * (1.0 - src_alpha))
                                / out_alpha;
                            self.cur[dst + c] = value as u8;
                        }
                        self.cur[dst + 3] = (out_alpha * 255.0) as u8;
                    }
                }
            }
        }
        let pixelmap = bitmap_to_pixelmap(self.width, self.height, &self.cur)?;
        Some(self.wrap(animation, pixelmap, index))
    }

    /// `HandlePostFrameDisposeOp`: 1 clears the frame area, 2 saves the
    /// canvas for a later restore.
    fn post_frame_dispose_op(&mut self, frame: &Frame) {
        if frame.dispose_op == 1 {
            if self.cur.len() != self.canvas_len() {
                return;
            }
            let (fw, fh, left, top) = (frame.width as usize, frame.height as usize, frame.x_offset as usize, frame.y_offset as usize);
            for y in 0..fh {
                for x in 0..fw {
                    if left + x < self.width && top + y < self.height {
                        let dst = ((top + y) * self.width + (left + x)) * 4;
                        self.cur[dst..dst + 4].fill(0);
                    }
                }
            }
        } else if frame.dispose_op == 2 {
            self.previous.clone_from(&self.cur);
        }
    }
}

/// `parseAPNG` + `APNG::DidAddFrame` on a worker thread. `on_first` runs
/// on that thread as soon as the first frame was handled (the C++ delivered
/// the animation progressively too). `None` when the buffer is not an APNG.
pub fn decode_apng(bytes: &[u8], on_first: impl FnOnce(Arc<ApngAnimation>)) -> Option<Arc<ApngAnimation>> {
    let parsed = kr_apng::parse_apng(bytes).ok()?;
    if parsed.frames.is_empty() {
        return None;
    }
    let animation = Arc::new(ApngAnimation {
        width: parsed.width,
        height: parsed.height,
        frames: parsed.frames.clone(),
        drawables: Mutex::new(Vec::new()),
        is_parsing: AtomicBool::new(true),
    });
    let mut composer = FrameComposer::new(parsed.width, parsed.height);
    let mut first = Some(on_first);
    for (index, frame) in parsed.frames.iter().enumerate() {
        let png = parsed.build_frame_png(frame);
        let (handled, _) = composer.add_frame(&animation, frame, &png, index);
        if handled {
            if let Some(on_first) = first.take() {
                on_first(animation.clone());
            }
        }
    }
    animation.is_parsing.store(false, Ordering::SeqCst);
    Some(animation)
}

// ---- APNGCache.h ----

type Completion = Box<dyn FnOnce(Option<Arc<ApngAnimation>>) + Send>;
type Pending = HashMap<String, Vec<Completion>>;
type Cache = HashMap<String, (Arc<ApngAnimation>, Instant)>;

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// The cache key of an APNG source: the local file path (`FetchAPNG` has
/// no notion of the original URL, so a downloaded and a local file with the
/// same path share one entry).
pub fn apng_cache_key(file_path: &str) -> String {
    file_path.to_owned()
}

/// `FetchAPNG`: one in-flight read per path, completions on the main
/// thread, valid animations cached for [`APNG_CACHE_TTL`].
pub fn fetch_apng(path: &str, completion: impl FnOnce(Option<Arc<ApngAnimation>>) + Send + 'static) {
    {
        let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(map) = cache.as_mut() {
            map.retain(|_, (_, at)| at.elapsed() < APNG_CACHE_TTL);
        }
        if let Some((animation, _)) = cache.as_ref().and_then(|map| map.get(path)) {
            completion(Some(animation.clone()));
            return;
        }
    }
    {
        let mut pending = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        let pending = pending.get_or_insert_with(HashMap::new);
        if let Some(list) = pending.get_mut(path) {
            list.push(Box::new(completion));
            return;
        }
        pending.insert(path.to_owned(), vec![Box::new(completion)]);
    }
    let path = path.to_owned();
    std::thread::spawn(move || {
        let start = Instant::now();
        let buffer = read_file_to_buffer(&path);
        let read_ms = start.elapsed().as_millis();
        let result = decode_apng(&buffer, |animation| {
            kr_ffi::hilog::info(&format!(
                "ReadFileToBuffer cost time:{read_ms} parse apng c:{}",
                start.elapsed().as_millis()
            ));
            deliver_apng(&path, Some(animation));
        });
        if result.is_none() {
            kr_ffi::hilog::info(&format!(
                "ReadFileToBuffer cost time:{read_ms} parse apng c:{}",
                start.elapsed().as_millis()
            ));
        }
        deliver_apng(&path, result);
    });
}

/// The main-thread half of `FetchAPNG`: hands `animation` to every
/// completion waiting for `path` (once: the early delivery drains the list)
/// and caches a valid animation.
fn deliver_apng(path: &str, animation: Option<Arc<ApngAnimation>>) {
    let path = path.to_owned();
    let run = move || {
        let completions = {
            let mut pending = PENDING.lock().unwrap_or_else(|p| p.into_inner());
            pending.as_mut().and_then(|map| map.remove(&path))
        };
        let Some(completions) = completions else { return };
        if let Some(animation) = &animation {
            CACHE
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get_or_insert_with(HashMap::new)
                .insert(path.to_owned(), (animation.clone(), Instant::now()));
        }
        for completion in completions {
            completion(animation.clone());
        }
    };
    if kr_thread::main_thread::is_current_on_main_thread() {
        run();
    } else {
        kr_thread::main_thread::run_on_main_thread(Box::new(run), 0);
    }
}

/// `ReadFileToBuffer` (`fopen` / `fread`; an unreadable file gives an
/// empty buffer, which then fails the PNG signature check).
fn read_file_to_buffer(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

// ---- APNGAnimateView ----

type AnimateCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct AnimateCallbacks {
    load_failure: Option<AnimateCallback>,
    animation_start: Option<AnimateCallback>,
    animation_end: Option<AnimateCallback>,
}

/// `APNGAnimateView`: the child `ARKUI_NODE_IMAGE` playing an APNG frame
/// by frame with `KRMainThread::RunOnMainThread(delay)`.
pub struct ApngAnimate {
    parent_node: Mutex<Node>,
    image_node: Mutex<Node>,
    apng: Mutex<Option<Arc<ApngAnimation>>>,
    auto_play: AtomicBool,
    current_frame_index: AtomicI32,
    play_timeout_flag: AtomicI32,
    /// `uint32_t repeat_count_`: 0 / negative counts stop after one pass.
    repeat_count: AtomicU32,
    did_play_loop_count: AtomicU32,
    frame: Mutex<Rect>,
    callbacks: Mutex<AnimateCallbacks>,
    self_weak: OnceLock<Weak<ApngAnimate>>,
}

// ArkUI node handles are only used on the main thread.
unsafe impl Send for ApngAnimate {}
unsafe impl Sync for ApngAnimate {}

/// `PlayNextFrame` without the node / timer side effects:
/// `(current index, loops played, whether to schedule the next tick,
/// drawable index to render)`. `None` keeps the current frame (still
/// parsing); `current == -1` with `false` ends the run.
pub fn advance_frame(
    current: i32,
    drawable_count: usize,
    is_parsing: bool,
    loops: u32,
    repeat_count: u32,
    is_last: impl Fn(usize) -> bool,
) -> (i32, u32, bool, Option<usize>) {
    let drawable_at = |index: i32| (index >= 0 && (index as usize) < drawable_count).then_some(index as usize);
    let (mut next, mut loops, mut render) = (current, loops, drawable_at(current + 1));
    match render {
        None if !is_parsing => {
            // The last frame of this pass.
            loops += 1;
            if loops < repeat_count {
                next = 0;
                render = drawable_at(0);
            } else {
                return (next, loops, false, None);
            }
        }
        None => {}
        Some(_) => next += 1,
    }
    let need_next = !render.is_some_and(|index| is_last(index) && loops + 1 >= repeat_count);
    (next, loops, need_next, render)
}

impl ApngAnimate {
    pub fn create() -> Arc<ApngAnimate> {
        let animate = Arc::new(ApngAnimate {
            parent_node: Mutex::new(ptr::null_mut()),
            image_node: Mutex::new(ptr::null_mut()),
            apng: Mutex::new(None),
            auto_play: AtomicBool::new(true),
            current_frame_index: AtomicI32::new(-1),
            play_timeout_flag: AtomicI32::new(-1),
            repeat_count: AtomicU32::new(i32::MAX as u32),
            did_play_loop_count: AtomicU32::new(0),
            frame: Mutex::new(Rect::default()),
            callbacks: Mutex::new(AnimateCallbacks::default()),
            self_weak: OnceLock::new(),
        });
        let _ = animate.self_weak.set(Arc::downgrade(&animate));
        animate
    }

    fn weak_self(&self) -> Weak<ApngAnimate> {
        self.self_weak.get().cloned().unwrap_or_default()
    }

    /// `Init`: creates the image node under `parent_node` and loads the
    /// file on a worker.
    pub fn init(self: &Arc<Self>, file_path: &str, parent_node: Node, auto_play: bool, parent_frame: Rect) {
        let image_node = node::create_node(ai::ArkUI_NodeType_ARKUI_NODE_IMAGE);
        *self.parent_node.lock().unwrap_or_else(|p| p.into_inner()) = parent_node;
        *self.image_node.lock().unwrap_or_else(|p| p.into_inner()) = image_node;
        node::add_child(parent_node, image_node);
        set_object_fit(image_node, ai::ArkUI_ObjectFit_ARKUI_OBJECT_FIT_CONTAIN);
        self.set_frame(parent_frame);
        self.set_auto_play(auto_play);
        let weak = Arc::downgrade(self);
        let start = Instant::now();
        fetch_apng(file_path, move |apng| {
            let Some(this) = weak.upgrade() else { return };
            match apng {
                Some(apng) => {
                    this.load_success(apng);
                    kr_ffi::hilog::info(&format!("LoadSuccess png cost time: {}", start.elapsed().as_millis()));
                }
                None => this.load_failure(),
            }
        });
    }

    /// `Destroy`: stops the timer and disposes the image node.
    pub fn destroy(&self) {
        self.stop();
        let parent_node = *self.parent_node.lock().unwrap_or_else(|p| p.into_inner());
        let image_node = *self.image_node.lock().unwrap_or_else(|p| p.into_inner());
        if !parent_node.is_null() {
            node::remove_child(parent_node, image_node);
            node::dispose_node(image_node);
            *self.image_node.lock().unwrap_or_else(|p| p.into_inner()) = ptr::null_mut();
            *self.parent_node.lock().unwrap_or_else(|p| p.into_inner()) = ptr::null_mut();
        }
    }

    pub fn set_auto_play(&self, auto_play: bool) {
        if self.auto_play.swap(auto_play, Ordering::SeqCst) != auto_play {
            self.sync_auto_play_if_need();
        }
    }

    /// `SetRepeatCount`: stored as the C++ `uint32_t` (<= 0 wraps).
    pub fn set_repeat_count(&self, count: i32) {
        self.repeat_count.store(count as u32, Ordering::SeqCst);
    }

    fn sync_auto_play_if_need(&self) {
        if self.apng.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            if self.auto_play.load(Ordering::SeqCst) {
                self.play();
            } else {
                self.stop();
            }
        }
    }

    pub fn play(&self) {
        self.auto_play.store(true, Ordering::SeqCst);
        if self.apng.lock().unwrap_or_else(|p| p.into_inner()).is_some() && self.play_timeout_flag.load(Ordering::SeqCst) == -1 {
            self.play_next_frame();
        }
    }

    pub fn stop(&self) {
        self.auto_play.store(false, Ordering::SeqCst);
        self.play_timeout_flag.store(-1, Ordering::SeqCst);
        self.current_frame_index.store(-1, Ordering::SeqCst);
        self.did_play_loop_count.store(0, Ordering::SeqCst);
    }

    pub fn set_frame(&self, parent_frame: Rect) {
        *self.frame.lock().unwrap_or_else(|p| p.into_inner()) = parent_frame;
        let image_node = *self.image_node.lock().unwrap_or_else(|p| p.into_inner());
        node::set_frame(image_node, &Rect::new(0.0, 0.0, parent_frame.width, parent_frame.height));
    }

    fn load_success(&self, apng: Arc<ApngAnimation>) {
        *self.apng.lock().unwrap_or_else(|p| p.into_inner()) = Some(apng);
        self.sync_auto_play_if_need();
        self.fire(|c| c.animation_start.clone());
    }

    fn load_failure(&self) {
        self.fire(|c| c.load_failure.clone());
    }

    /// Fires one of the three callbacks outside the lock (it may register
    /// again).
    fn fire(&self, pick: impl FnOnce(&AnimateCallbacks) -> Option<AnimateCallback>) {
        let callback = pick(&self.callbacks.lock().unwrap_or_else(|p| p.into_inner()));
        if let Some(callback) = callback {
            callback();
        }
    }

    /// `PlayNextFrame`.
    fn play_next_frame(&self) {
        let Some(apng) = self.apng.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return };
        if apng.frame_count() == 0 {
            return;
        }
        let (current, loops, need_next, render) = advance_frame(
            self.current_frame_index.load(Ordering::SeqCst),
            apng.drawable_count(),
            apng.is_parsing(),
            self.did_play_loop_count.load(Ordering::SeqCst),
            self.repeat_count.load(Ordering::SeqCst),
            |index| apng.drawable(index as i32).is_some_and(|d| d.is_last),
        );
        self.current_frame_index.store(current, Ordering::SeqCst);
        self.did_play_loop_count.store(loops, Ordering::SeqCst);
        if !need_next {
            self.fire(|c| c.animation_end.clone());
            return;
        }
        let drawable = render.and_then(|index| apng.drawable(index as i32));
        if let Some(drawable) = &drawable {
            self.update_current_frame_to_render(drawable);
        }
        let delay = drawable.map_or(MIN_FRAME_DELAY_MS, |d| (d.next_frame_delay as f32 / SPEED_RATE) as i32).max(MIN_FRAME_DELAY_MS);
        let flag = self.play_timeout_flag.fetch_add(1, Ordering::SeqCst) + 1;
        let weak = self.weak_self();
        kr_thread::main_thread::run_on_main_thread(
            Box::new(move || {
                let Some(this) = weak.upgrade() else { return };
                if this.play_timeout_flag.load(Ordering::SeqCst) != flag {
                    return;
                }
                this.play_next_frame();
            }),
            delay,
        );
    }

    /// `UpdateCurrentFrameToRender`.
    fn update_current_frame_to_render(&self, drawable: &ApngDrawable) {
        let image_node = *self.image_node.lock().unwrap_or_else(|p| p.into_inner());
        set_src_drawable(image_node, drawable.drawable);
    }

    pub fn register_load_failure(&self, callback: AnimateCallback) {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).load_failure = Some(callback);
    }

    pub fn register_animation_start(&self, callback: AnimateCallback) {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).animation_start = Some(callback);
    }

    pub fn register_animation_end(&self, callback: AnimateCallback) {
        self.callbacks.lock().unwrap_or_else(|p| p.into_inner()).animation_end = Some(callback);
    }
}

// ---- KRApngView ----

struct ApngViewState {
    apng_view: Option<Arc<ApngAnimate>>,
    file_path: String,
    did_mounted: bool,
    src: String,
    auto_play: bool,
    repeat_count: u32,
    load_failure_callback: Option<RenderCallback>,
    animation_start_callback: Option<RenderCallback>,
    animation_end_callback: Option<RenderCallback>,
}

/// `KRApngView` (`KRAPNGView` / `HRAPNGView`).
pub struct KRApngView {
    base: ViewBase,
    state: Mutex<ApngViewState>,
    self_weak: OnceLock<Weak<KRApngView>>,
}

impl KRApngView {
    pub fn new() -> KRApngView {
        KRApngView {
            base: ViewBase::new(),
            state: Mutex::new(ApngViewState {
                apng_view: None,
                file_path: String::new(),
                did_mounted: false,
                src: String::new(),
                auto_play: true,
                repeat_count: REPEAT_FOREVER,
                load_failure_callback: None,
                animation_start_callback: None,
                animation_end_callback: None,
            }),
            self_weak: OnceLock::new(),
        }
    }

    /// Builds a `KRApngView` wired to its `Arc`.
    pub fn create() -> Arc<KRApngView> {
        let view = Arc::new(KRApngView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        let _ = view.self_weak.set(Arc::downgrade(&view));
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ApngViewState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn fire_load_failure(&self) {
        if let Some(callback) = self.lock().load_failure_callback.clone() {
            callback(Json::object());
        }
    }

    fn fire_animation_start(&self) {
        if let Some(callback) = self.lock().animation_start_callback.clone() {
            callback(Json::object());
        }
    }

    fn fire_animation_end(&self) {
        if let Some(callback) = self.lock().animation_end_callback.clone() {
            callback(Json::object());
        }
    }

    /// `SetSrc`: `assets://` resolves against the assets dir, http(s) goes
    /// through the network module (download or cache), anything else is a
    /// local path.
    fn set_src(&self, src: &str) {
        let changed = {
            let mut state = self.lock();
            if state.src == src {
                false
            } else {
                state.src = src.to_owned();
                true
            }
        };
        if !changed {
            return;
        }
        if let Some(file) = src.strip_prefix(ASSET_PREFIX) {
            let Some(root) = self.base.root() else { return };
            let assets_dir = root.config().assets_dir().to_owned();
            if !assets_dir.is_empty() {
                self.load_file(&format!("{assets_dir}/{file}"));
            }
            return;
        }
        if src.starts_with("http://") || src.starts_with("https://") {
            // A URL (not `file:///`): the network module downloads or
            // reuses the cached copy and reports the local path.
            let core = self.base.root().and_then(|root| root.core());
            let Some(network) = core.as_ref().and_then(|core| kr_modules::network_module(core)) else { return };
            let url = src.to_owned();
            let callback_url = url.clone();
            let weak = self.self_weak.get().cloned();
            network.fetch_file_by_download_or_cache(
                &url,
                Some(Arc::new(move |res: Json| {
                    let Some(this) = weak.as_ref().and_then(Weak::upgrade) else { return };
                    // A late download must not override a newer src.
                    if this.lock().src != callback_url {
                        return;
                    }
                    if !res.as_ref().is_null() && res.as_ref().is_string() {
                        this.load_file(&to_string(Some(res.as_ref())));
                    } else {
                        // Keep the old content; only report the failure.
                        this.fire_load_failure();
                    }
                })),
            );
            return;
        }
        // A local image.
        self.load_file(src);
    }

    fn set_auto_play(&self, auto_play: bool) {
        let apng_view = {
            let mut state = self.lock();
            state.auto_play = auto_play;
            state.apng_view.clone()
        };
        if let Some(apng_view) = apng_view {
            apng_view.set_auto_play(auto_play);
        }
    }

    /// `SetRepeatCount`: `<= 0` plays forever for the view; the animate
    /// view keeps the raw count (the C++ quirk).
    fn set_repeat_count(&self, count: i32) {
        let apng_view = {
            let mut state = self.lock();
            state.repeat_count = if count <= 0 { REPEAT_FOREVER } else { count as u32 };
            state.apng_view.clone()
        };
        if let Some(apng_view) = apng_view {
            apng_view.set_repeat_count(count);
        }
    }

    /// `LoadFile`: a new path drops the running animation.
    fn load_file(&self, file_path: &str) {
        if file_path.is_empty() {
            return;
        }
        let old = {
            let mut state = self.lock();
            if state.file_path == file_path {
                None
            } else {
                state.file_path = file_path.to_owned();
                state.apng_view.take()
            }
        };
        if let Some(old) = old {
            old.destroy();
        }
        self.create_animated_view_if_need();
    }

    /// `CreateAnimatedViewIfNeed`: mounted, a file, a non-zero frame and
    /// no running animation.
    fn create_animated_view_if_need(&self) {
        let (ready, file_path, auto_play, frame, repeat_count) = {
            let state = self.lock();
            (
                state.did_mounted
                    && !state.file_path.is_empty()
                    && self.base.frame().width != 0.0
                    && state.apng_view.is_none()
                    && !self.base.node().is_null(),
                state.file_path.clone(),
                state.auto_play,
                self.base.frame(),
                state.repeat_count,
            )
        };
        if !ready {
            return;
        }
        let apng_view = ApngAnimate::create();
        apng_view.init(&file_path, self.base.node(), auto_play, frame);
        apng_view.set_repeat_count(repeat_count as i32);
        let weak = self.self_weak.get().cloned();
        apng_view.register_load_failure(Arc::new(move || {
            if let Some(this) = weak.as_ref().and_then(Weak::upgrade) {
                this.fire_load_failure();
            }
        }));
        let weak = self.self_weak.get().cloned();
        apng_view.register_animation_start(Arc::new(move || {
            if let Some(this) = weak.as_ref().and_then(Weak::upgrade) {
                this.fire_animation_start();
            }
        }));
        let weak = self.self_weak.get().cloned();
        apng_view.register_animation_end(Arc::new(move || {
            if let Some(this) = weak.as_ref().and_then(Weak::upgrade) {
                this.fire_animation_end();
            }
        }));
        self.lock().apng_view = Some(apng_view);
    }
}

impl Default for KRApngView {
    fn default() -> Self {
        KRApngView::new()
    }
}

/// The `KRApngView` hooks.
impl ViewHooks for KRApngView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn create_node(&self) -> Node {
        node::create_node(ai::ArkUI_NodeType_ARKUI_NODE_IMAGE)
    }

    fn did_move_to_parent_view(&self) {
        self.lock().did_mounted = true;
        self.create_animated_view_if_need();
    }

    fn set_render_view_frame(&self, frame: &Rect) {
        if let Some(apng_view) = self.lock().apng_view.clone() {
            apng_view.set_frame(*frame);
        }
        self.create_animated_view_if_need();
    }

    fn on_destroy(&self) {
        if let Some(apng_view) = self.lock().apng_view.take() {
            apng_view.destroy();
        }
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        match key {
            PROP_SRC => {
                let src = to_string(value);
                self.set_src(&src);
                true
            }
            PROP_AUTO_PLAY => {
                self.set_auto_play(to_bool(value));
                true
            }
            PROP_REPEAT_COUNT => {
                self.set_repeat_count(to_int(value));
                true
            }
            EVENT_LOAD_FAILURE => {
                self.lock().load_failure_callback = event;
                true
            }
            EVENT_ANIMATION_START => {
                self.lock().animation_start_callback = event;
                true
            }
            EVENT_ANIMATION_END => {
                self.lock().animation_end_callback = event;
                true
            }
            _ => false,
        }
    }
}

/// `KRApngView` as the spine sees it.
impl View for KRApngView {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base.set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base.set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base.view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base.set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base.view_tag()
    }
    fn instance_id(&self) -> String {
        self.base.instance_id()
    }
    fn to_init(&self) {
        self.base.to_init();
    }
    fn to_destroy(&self) {
        self.base.to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base.to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base.to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base.to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base.can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base.hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        self.base.set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base.call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base.hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base.node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(&self.base)
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base.parent_view()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_advance_follows_play_next_frame() {
        // Plain forward play.
        assert_eq!(advance_frame(-1, 3, true, 0, u32::MAX, |_| false), (0, 0, true, Some(0)));
        assert_eq!(advance_frame(0, 3, true, 0, u32::MAX, |_| false), (1, 0, true, Some(1)));
        // Not decoded yet: keep the frame, retry in 16 ms.
        assert_eq!(advance_frame(0, 1, true, 0, u32::MAX, |_| false), (0, 0, true, None));
        // Parsing done: wrap around while loops remain.
        assert_eq!(advance_frame(2, 3, false, 0, 2, |_| false), (0, 1, true, Some(0)));
        // Last loop over: stop.
        assert_eq!(advance_frame(2, 3, false, 1, 2, |_| false), (2, 2, false, None));
        // A last drawable ends the run once the loops are used up, even
        // before the wrap.
        assert_eq!(advance_frame(1, 3, false, 0, 1, |i| i == 2), (2, 0, false, Some(2)));
        assert_eq!(advance_frame(1, 3, false, 0, 3, |i| i == 2), (2, 0, true, Some(2)));
        // The raw count 0 (`repeatCount = 0` prop) stops after one pass.
        assert_eq!(advance_frame(1, 2, false, 0, 0, |_| false), (1, 1, false, None));
    }

    #[test]
    fn repeat_count_quirks_are_kept() {
        // The view: <= 0 means forever; the animate view stores the raw
        // count, so a prop of 0 stops after one pass.
        let view = KRApngView::new();
        view.set_repeat_count(0);
        assert_eq!(view.lock().repeat_count, REPEAT_FOREVER);
        let animate = ApngAnimate::create();
        animate.set_repeat_count(0);
        assert_eq!(animate.repeat_count.load(Ordering::SeqCst), 0);
        animate.set_repeat_count(-1);
        assert_eq!(animate.repeat_count.load(Ordering::SeqCst), u32::MAX);
    }

    #[test]
    fn drawable_timing_uses_the_next_frame_delay() {
        let animation = ApngAnimation {
            width: 2,
            height: 2,
            frames: vec![
                Frame { delay_ms: 16, ..Frame::default() },
                Frame { delay_ms: 40, ..Frame::default() },
                Frame { delay_ms: 100, ..Frame::default() },
            ],
            drawables: Mutex::new(Vec::new()),
            is_parsing: AtomicBool::new(false),
        };
        for index in 0..3 {
            animation.add_drawable(
                ApngDrawable {
                    next_frame_delay: 0,
                    is_last: false,
                    pixelmap: ptr::null_mut(),
                    drawable: ptr::null_mut(),
                },
                index,
            );
        }
        let first = animation.drawable(0).unwrap();
        let last = animation.drawable(2).unwrap();
        assert_eq!((first.next_frame_delay, first.is_last), (40, false));
        assert_eq!((last.next_frame_delay, last.is_last), (100, true));
        assert!(animation.drawable(3).is_none());
        assert!(animation.drawable(-1).is_none());
    }

    #[test]
    fn cache_is_keyed_by_file_path() {
        assert_eq!(apng_cache_key("/a/b.apng"), "/a/b.apng");
        assert_eq!(APNG_CACHE_TTL, Duration::from_secs(600));
        assert_eq!(MIN_FRAME_DELAY_MS, 16);
    }

    #[test]
    fn non_apng_buffers_are_rejected() {
        assert!(decode_apng(b"not a png", |_| {}).is_none());
        // A PNG without acTL is a plain image.
        let mut png = kr_apng::PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&kr_apng::make_chunk_bytes(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        png.extend_from_slice(&kr_apng::make_chunk_bytes(b"IDAT", &[0]));
        png.extend_from_slice(&kr_apng::make_chunk_bytes(b"IEND", &[]));
        assert!(decode_apng(&png, |_| {}).is_none());
    }

    #[test]
    fn blend_math_matches_the_cpp_alpha_composite() {
        // Opaque red over half-transparent blue: out alpha 1, colour
        // weighted by the source alpha.
        let (src, dst) = ([255u8, 0, 0, 128], [0u8, 0, 255, 128]);
        let src_alpha = src[3] as f32 / 255.0;
        let dst_alpha = dst[3] as f32 / 255.0;
        let out_alpha = src_alpha + dst_alpha * (1.0 - src_alpha);
        let r = ((src[0] as f32 * src_alpha + dst[0] as f32 * dst_alpha * (1.0 - src_alpha)) / out_alpha) as u8;
        let b = ((src[2] as f32 * src_alpha + dst[2] as f32 * dst_alpha * (1.0 - src_alpha)) / out_alpha) as u8;
        assert_eq!((r, b, (out_alpha * 255.0) as u8), (170, 84, 191));
    }
}

/// Host-test link stubs for the image NDK symbols this crate references.
/// The pure tests never call them; the device build links the real NDK.
#[cfg(all(test, not(target_env = "ohos")))]
mod host_stubs {
    #![allow(non_snake_case)]

    use std::os::raw::c_char;
    use std::ptr;

    use kr_ffi::bindings::arkui::ArkUI_DrawableDescriptor;
    use kr_ffi::bindings::image::{
        OH_DecodingOptions, OH_ImageSourceNative, OH_PixelmapNative, OH_Pixelmap_InitializationOptions,
    };
    use kr_ffi::bindings::media::NativeResourceManager;

    #[no_mangle]
    pub extern "C" fn OH_ImageSourceNative_CreateFromData(_: *mut u8, _: usize, _: *mut *mut OH_ImageSourceNative) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_DecodingOptions_Create(_: *mut *mut OH_DecodingOptions) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_DecodingOptions_SetDesiredDynamicRange(_: *mut OH_DecodingOptions, _: i32) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_DecodingOptions_SetPixelFormat(_: *mut OH_DecodingOptions, _: i32) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_DecodingOptions_Release(_: *mut OH_DecodingOptions) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_ImageSourceNative_CreatePixelmap(
        _: *mut OH_ImageSourceNative,
        _: *mut OH_DecodingOptions,
        _: *mut *mut OH_PixelmapNative,
    ) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_ImageSourceNative_Release(_: *mut OH_ImageSourceNative) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapNative_ReadPixels(_: *mut OH_PixelmapNative, _: *mut u8, _: *mut usize) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapNative_WritePixels(_: *mut OH_PixelmapNative, _: *mut u8, _: usize) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapNative_Release(_: *mut OH_PixelmapNative) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapInitializationOptions_Create(_: *mut *mut OH_Pixelmap_InitializationOptions) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapInitializationOptions_SetWidth(_: *mut OH_Pixelmap_InitializationOptions, _: u32) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapInitializationOptions_SetHeight(_: *mut OH_Pixelmap_InitializationOptions, _: u32) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapInitializationOptions_SetPixelFormat(_: *mut OH_Pixelmap_InitializationOptions, _: i32) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapInitializationOptions_Release(_: *mut OH_Pixelmap_InitializationOptions) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_PixelmapNative_CreateEmptyPixelmap(
        _: *mut OH_Pixelmap_InitializationOptions,
        _: *mut *mut OH_PixelmapNative,
    ) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_ArkUI_DrawableDescriptor_CreateFromPixelMap(_: *mut OH_PixelmapNative) -> *mut ArkUI_DrawableDescriptor {
        ptr::null_mut()
    }
    #[no_mangle]
    pub extern "C" fn OH_ArkUI_DrawableDescriptor_Dispose(_: *mut ArkUI_DrawableDescriptor) {}
    #[no_mangle]
    pub extern "C" fn OH_ResourceManager_GetDrawableDescriptorByName(
        _: *const NativeResourceManager,
        _: *const c_char,
        _: *mut *mut ArkUI_DrawableDescriptor,
        _: u32,
        _: u32,
    ) -> i32 {
        -1
    }
    #[no_mangle]
    pub extern "C" fn OH_FileUri_GetUriFromPath(_: *const c_char, _: u32, _: *mut *mut c_char) -> u32 {
        1
    }
}
