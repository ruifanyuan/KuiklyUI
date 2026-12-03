//! libuv subset used by the thread layer (`uv.h` from the OHOS sysroot).
//!
//! Only opaque pointers cross this module: loops and handles are allocated
//! with the sizes libuv reports (`uv_loop_size` / `uv_handle_size`), so the
//! declarations never depend on struct layouts.

#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

pub type uv_loop_t = c_void;
pub type uv_handle_t = c_void;
pub type uv_async_t = c_void;
pub type uv_timer_t = c_void;

/// `uv_handle_type` values from `UV_HANDLE_TYPE_MAP` (stable across libuv 1.x).
pub const UV_ASYNC_T: c_int = 1;
pub const UV_TIMER_T: c_int = 13;

pub const UV_RUN_DEFAULT: c_int = 0;
pub const UV_RUN_ONCE: c_int = 1;
pub const UV_RUN_NOWAIT: c_int = 2;

// Callbacks are `C-unwind` so a C++ task throwing a Kotlin/Native exception
// unwinds through the Rust frames on purpose (see kr-thread/src/task.rs).
pub type uv_close_cb = Option<unsafe extern "C-unwind" fn(handle: *mut uv_handle_t)>;
pub type uv_timer_cb = Option<unsafe extern "C-unwind" fn(handle: *mut uv_timer_t)>;
pub type uv_async_cb = Option<unsafe extern "C-unwind" fn(handle: *mut uv_async_t)>;
pub type uv_walk_cb = Option<unsafe extern "C" fn(handle: *mut uv_handle_t, arg: *mut c_void)>;

unsafe extern "C" {
    pub fn uv_version() -> u32;
    pub fn uv_strerror(err: c_int) -> *const c_char;
    pub fn uv_err_name(err: c_int) -> *const c_char;

    pub fn uv_loop_size() -> usize;
    pub fn uv_loop_init(loop_: *mut uv_loop_t) -> c_int;
    pub fn uv_loop_close(loop_: *mut uv_loop_t) -> c_int;
    pub fn uv_loop_alive(loop_: *const uv_loop_t) -> c_int;
    pub fn uv_run(loop_: *mut uv_loop_t, mode: c_int) -> c_int;
    pub fn uv_stop(loop_: *mut uv_loop_t);
    pub fn uv_ref(handle: *mut uv_handle_t);
    pub fn uv_unref(handle: *mut uv_handle_t);
    pub fn uv_update_time(loop_: *mut uv_loop_t);
    pub fn uv_now(loop_: *const uv_loop_t) -> u64;
    /// Nanoseconds from the monotonic clock (same source as
    /// `std::chrono::steady_clock` and OH_NativeVSync timestamps).
    pub fn uv_hrtime() -> u64;
    pub fn uv_loop_set_data(loop_: *mut uv_loop_t, data: *mut c_void);
    pub fn uv_loop_get_data(loop_: *const uv_loop_t) -> *mut c_void;
    pub fn uv_walk(loop_: *mut uv_loop_t, walk_cb: uv_walk_cb, arg: *mut c_void);

    pub fn uv_handle_size(t: c_int) -> usize;
    pub fn uv_handle_get_data(handle: *const uv_handle_t) -> *mut c_void;
    pub fn uv_handle_set_data(handle: *mut uv_handle_t, data: *mut c_void);
    pub fn uv_handle_get_loop(handle: *const uv_handle_t) -> *mut uv_loop_t;
    pub fn uv_is_closing(handle: *const uv_handle_t) -> c_int;
    pub fn uv_close(handle: *mut uv_handle_t, close_cb: uv_close_cb);

    pub fn uv_async_init(loop_: *mut uv_loop_t, async_: *mut uv_async_t, async_cb: uv_async_cb) -> c_int;
    pub fn uv_async_send(async_: *mut uv_async_t) -> c_int;

    pub fn uv_timer_init(loop_: *mut uv_loop_t, handle: *mut uv_timer_t) -> c_int;
    pub fn uv_timer_start(handle: *mut uv_timer_t, cb: uv_timer_cb, timeout: u64, repeat: u64) -> c_int;
    pub fn uv_timer_stop(handle: *mut uv_timer_t) -> c_int;
    pub fn uv_timer_again(handle: *mut uv_timer_t) -> c_int;
    pub fn uv_timer_set_repeat(handle: *mut uv_timer_t, repeat: u64);
    pub fn uv_timer_get_repeat(handle: *const uv_timer_t) -> u64;
}

/// Allocates zeroed, 16-byte aligned storage for a libuv object of `size`
/// bytes. libuv has no alignment API; 16 covers every field in its structs.
pub struct UvStorage {
    ptr: *mut u8,
    layout: std::alloc::Layout,
}

impl UvStorage {
    pub fn new(size: usize) -> UvStorage {
        let layout = std::alloc::Layout::from_size_align(size.max(1), 16).expect("uv layout");
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        assert!(!ptr.is_null(), "uv allocation failed");
        UvStorage { ptr, layout }
    }

    pub fn as_ptr<T>(&self) -> *mut T {
        self.ptr as *mut T
    }
}

impl Drop for UvStorage {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.ptr, self.layout) }
    }
}
