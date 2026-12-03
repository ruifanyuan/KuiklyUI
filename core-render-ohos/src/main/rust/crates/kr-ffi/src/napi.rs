//! NAPI (`napi/native_api.h`). The declarations live in
//! [`crate::bindings::napi`]; this module re-exports the few names the thread
//! layer uses so call sites stay short.

pub use crate::bindings::napi::{napi_env, napi_get_uv_event_loop, napi_status};

#[allow(non_upper_case_globals)]
pub const napi_ok: napi_status = 0;
