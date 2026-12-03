//! Thread primitives migrated from `libohos_render/foundation/thread`. The
//! former ffrt queues (`KRDispatchQueue`, `KRFfrt`) are gone: background
//! work runs on Rust threads. The schedulers that build on these primitives
//! live in `kr-core` (`scheduler/`), ported in Phase 3B.

pub mod context_thread;
pub mod delay_thread;
pub mod main_thread;
pub mod task;
