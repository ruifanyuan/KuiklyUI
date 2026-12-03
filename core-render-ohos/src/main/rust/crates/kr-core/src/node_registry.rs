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

//! Port of the `nodesAlive_` set of `utils/KRViewUtil.cpp`
//! (`ArkUINativeNodeAPI`): every node the renderer created, or adopted
//! from ArkTS, is registered here; `kr-views/src/node.rs` registers and
//! unregisters every node it creates or disposes and asks [`is_alive`]
//! before touching a handle. The remaining C++ island creates no nodes of
//! its own (the adapters wrap Rust nodes).
//!
//! The registry is a process singleton; the mutex keeps `is_alive` usable
//! from any thread (the C++ set was also mutex guarded).

use std::collections::HashSet;
use std::os::raw::c_void;
use std::sync::{Mutex, OnceLock};

/// An `ArkUI_NodeHandle` (opaque outside `kr-ffi`).
pub type NodeHandle = *mut c_void;

static ALIVE: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

fn alive() -> &'static Mutex<HashSet<usize>> {
    ALIVE.get_or_init(|| Mutex::new(HashSet::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashSet<usize>> {
    alive().lock().unwrap_or_else(|p| p.into_inner())
}

/// `createNode` / `registerNodeCreatedFromArkTS`: marks `node` alive.
/// Registering twice is a no-op.
pub fn register(node: NodeHandle) {
    lock().insert(node as usize);
}

/// The bookkeeping half of `disposeNode`: forgets `node`. Returns whether
/// it was alive; the caller disposes the ArkUI node only in that case (the
/// C++ wrapper skipped `impl_->disposeNode` for unknown handles).
pub fn unregister(node: NodeHandle) -> bool {
    lock().remove(&(node as usize))
}

/// `ArkUINativeNodeAPI::IsNodeAlive`.
pub fn is_alive(node: NodeHandle) -> bool {
    lock().contains(&(node as usize))
}

/// Number of live nodes (tests / diagnostics).
pub fn len() -> usize {
    lock().len()
}

/// Whether no node is alive (tests / diagnostics).
pub fn is_empty() -> bool {
    lock().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ptr_of(address: usize) -> NodeHandle {
        address as NodeHandle
    }

    #[test]
    fn registry_tracks_register_unregister_and_reuse() {
        // The registry is a process singleton: start from a clean slate.
        lock().clear();
        let a = ptr_of(0x1000);
        let b = ptr_of(0x2000);
        assert!(!is_alive(a));

        register(a);
        register(b);
        register(a);
        assert_eq!(len(), 2);
        assert!(is_alive(a) && is_alive(b));

        assert!(unregister(a));
        assert!(!is_alive(a));
        // Disposing an unknown node is refused, like the C++ wrapper.
        assert!(!unregister(a));
        assert!(is_alive(b));

        // A recycled handle (ListView reuse) becomes alive again.
        register(a);
        assert!(is_alive(a));
        assert!(unregister(a));
        assert!(unregister(b));
        assert!(is_empty());
    }

    #[test]
    fn null_handle_is_never_alive() {
        lock().clear();
        assert!(!is_alive(std::ptr::null_mut()));
        assert!(!unregister(std::ptr::null_mut()));
        register(std::ptr::null_mut());
        assert!(is_alive(std::ptr::null_mut()), "null is a key like any other once registered");
        assert!(unregister(std::ptr::null_mut()));
    }
}
