//! The task type every queue in this crate carries: an owned, sendable
//! closure.

pub type Task = Box<dyn FnOnce() + Send + 'static>;
