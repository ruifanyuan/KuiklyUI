//! `KRRenderCallback` across the C boundary.
//!
//! Rust side: `Arc<dyn Fn(Json) + Send + Sync>` (a callback may be invoked
//! many times by a keep-alive listener). C side: the `KRBridgeCallback`
//! record from `kr_bridge_task.h`; `call` receives a BORROWED word valid for
//! the call and `drop` frees the C++ function object exactly once.

use std::os::raw::c_void;
use std::sync::Arc;

use kr_json::{Json, JsonRef};

/// `std::function<void(const KRAnyValue&)>`.
pub type RenderCallback = Arc<dyn Fn(Json) + Send + Sync>;

/// `KRBridgeCallback` (`kr_bridge_task.h`). C-unwind: the Rust closure may
/// raise a Kotlin exception that must unwind into the C++ caller.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CCallback {
    pub call: Option<unsafe extern "C-unwind" fn(ctx: *mut c_void, borrowed_json: u64)>,
    pub drop_: Option<unsafe extern "C-unwind" fn(ctx: *mut c_void)>,
    pub ctx: *mut c_void,
}

// The context is an opaque C++ (or Rust) heap object; `drop_` releases it
// exactly once, also when a foreign exception unwinds through the call.
unsafe impl Send for CCallback {}
unsafe impl Sync for CCallback {}

impl CCallback {
    pub const fn none() -> CCallback {
        CCallback {
            call: None,
            drop_: None,
            ctx: std::ptr::null_mut(),
        }
    }

    pub fn is_none(&self) -> bool {
        self.call.is_none()
    }

    /// Invokes the callback with `value` borrowed for the call.
    ///
    /// # Safety
    /// `self` must come from a live callback record; `value` must stay alive
    /// for the duration of the call.
    pub unsafe fn invoke(&self, value: &Json) {
        if let Some(call) = self.call {
            unsafe { call(self.ctx, value.raw()) };
        }
    }

    /// Releases the callback's context (exactly once, by the owner).
    ///
    /// # Safety
    /// Must be called once by whoever owns the record.
    pub unsafe fn release(&self) {
        if let Some(drop_) = self.drop_ {
            unsafe { drop_(self.ctx) };
        }
    }
}

struct CallbackOwner(CCallback);

impl Drop for CallbackOwner {
    fn drop(&mut self) {
        // SAFETY: the owner is dropped exactly once.
        unsafe { self.0.release() };
    }
}

unsafe extern "C-unwind" fn call_rust(ctx: *mut c_void, borrowed_json: u64) {
    // SAFETY: `ctx` is the boxed `RenderCallback` created by `callback_to_c`.
    let cb = unsafe { &*(ctx as *const RenderCallback) };
    let arg = unsafe { JsonRef::from_borrowed(borrowed_json) }
        .map(JsonRef::retain)
        .unwrap_or_else(Json::null);
    cb(arg);
}

unsafe extern "C-unwind" fn drop_rust(ctx: *mut c_void) {
    // SAFETY: `ctx` was created by `Box::into_raw` in `callback_to_c`.
    drop(unsafe { Box::from_raw(ctx as *mut RenderCallback) });
}

/// Hands a Rust callback to C++. The record owns one `Arc` reference; C++
/// must call `drop` exactly once when it stops storing the callback.
pub fn callback_to_c(callback: Option<RenderCallback>) -> CCallback {
    match callback {
        Some(cb) => CCallback {
            call: Some(call_rust),
            drop_: Some(drop_rust),
            ctx: Box::into_raw(Box::new(cb)) as *mut c_void,
        },
        None => CCallback::none(),
    }
}

/// Wraps a C++ callback record as a Rust callback. The first `Fn` call
/// retains a reference to the record; `drop` runs when the last clone dies.
pub fn callback_from_c(record: CCallback) -> Option<RenderCallback> {
    if record.is_none() {
        // A record with only a `drop` still owns a context.
        // SAFETY: transferred by the caller.
        unsafe { record.release() };
        return None;
    }
    let owner = Arc::new(CallbackOwner(record));
    Some(Arc::new(move |value: Json| {
        // SAFETY: `owner` keeps the record alive for the call.
        unsafe { owner.0.invoke(&value) };
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn rust_callback_round_trips_through_c_record() {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let cb: RenderCallback = Arc::new(move |v: Json| {
            assert_eq!(v.as_ref().to_int(0), 7);
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let record = callback_to_c(Some(cb));
        let value = Json::int(7);
        unsafe {
            record.invoke(&value);
            record.invoke(&value);
            record.release();
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(callback_to_c(None).is_none());
    }
}
