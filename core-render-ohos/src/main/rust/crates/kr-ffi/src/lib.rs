//! Hand-written FFI declarations for the surfaces Rust touches.
//!
//! Rules (see docs/design/cpp-to-rust-migration.md section 6):
//! - `kr-json` is the only crate allowed to call the `KRJSON*` functions.
//! - Headers under `api/include/Kuikly/` are the contract; keep declarations
//!   in sync by hand and verify with `xtask/header-diff.sh`.
//!
//! `KRJSON` lives in a C++ island inside libkuikly.so. The Rust static library
//! links into the same .so, so these symbols resolve at the final link step.

#![allow(non_camel_case_types)]

pub mod bindings;
pub mod hilog;
pub mod napi;
pub mod qos;
pub mod uv;
pub mod json;
