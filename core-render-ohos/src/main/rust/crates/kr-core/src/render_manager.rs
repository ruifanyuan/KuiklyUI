/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Page instance table, ported from `manager/KRRenderManager.{h,cpp}`.
//!
//! A root handle is the `Arc<dyn Root>` of the page root
//! (`kuikly_rust::root::RootView`: the ArkUI `NodeContent` mount, the Rust
//! core it owns, the common-event subscription); this table is the one
//! owner that keeps the page alive. Every entry point is `Any`; the maps are
//! guarded so the context thread and the ArkTS main thread can share one
//! table. Nothing calls into the root while a lock is held: `acquire`
//! clones the `Arc` under the lock and the caller works with its own
//! [`RootHandle`].

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// One strong reference to a page root.
pub struct RootHandle(pub std::sync::Arc<dyn crate::host::Root>);

/// `KRRenderManager`: `instance_id -> root view` plus the ArkTS launch
/// timestamps `OnLaunchStart` records for `onInitRenderView`.
pub struct RenderManager {
    roots: Mutex<HashMap<String, RootHandle>>,
    launch_times: Mutex<HashMap<String, i64>>,
}

impl Default for RenderManager {
    fn default() -> Self {
        Self {
            roots: Mutex::new(HashMap::new()),
            launch_times: Mutex::new(HashMap::new()),
        }
    }
}

fn lock<T>(map: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    map.lock().unwrap_or_else(|p| p.into_inner())
}

impl RenderManager {
    /// The process wide manager (`KRRenderManager::GetInstance()`).
    pub fn global() -> &'static RenderManager {
        static MANAGER: OnceLock<RenderManager> = OnceLock::new();
        MANAGER.get_or_init(RenderManager::default)
    }

    /// `SetRenderView`: stores a root that is not in the table yet. A root
    /// already present wins; the new handle is released. Returns whether it
    /// was stored.
    pub fn insert(&self, instance_id: &str, root: std::sync::Arc<dyn crate::host::Root>) -> bool {
        let mut roots = lock(&self.roots);
        if roots.contains_key(instance_id) {
            return false;
        }
        roots.insert(instance_id.to_owned(), RootHandle(root));
        true
    }

    /// `GetRenderView`: a strong reference to the root of `instance_id`.
    pub fn acquire(&self, instance_id: &str) -> Option<RootHandle> {
        let roots = lock(&self.roots);
        roots
            .get(instance_id)
            .map(|root| RootHandle(root.0.clone()))
    }

    /// `DestroyRenderViewCallBack`: the core of `instance_id` finished its
    /// teardown; the last `shared_ptr` reference goes with the entry.
    pub fn instance_destroyed(&self, instance_id: &str) {
        lock(&self.roots).remove(instance_id);
        lock(&self.launch_times).remove(instance_id);
    }

    /// `OnLaunchStart`: ArkTS page start time (wall clock, ms), read back by
    /// `onInitRenderView` for the performance monitors.
    pub fn on_launch_start(&self, instance_id: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        lock(&self.launch_times).insert(instance_id.to_owned(), now);
    }

    /// `GetLaunchStartTime` (0 when ArkTS did not report a launch).
    pub fn launch_start_time(&self, instance_id: &str) -> i64 {
        lock(&self.launch_times).get(instance_id).copied().unwrap_or(0)
    }

    /// Number of live instances.
    pub fn len(&self) -> usize {
        lock(&self.roots).len()
    }

    /// Whether no page is alive.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A manager for tests (no renderer).
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            roots: Mutex::new(HashMap::new()),
            launch_times: Mutex::new(HashMap::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeRoot;

    impl crate::host::Root for FakeRoot {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn ptr(&self) -> crate::host::RootPtr {
            unimplemented!()
        }
        fn execute_mode(&self) -> i32 {
            0
        }
        fn page_name_value(&self) -> kr_json::Json {
            kr_json::Json::null()
        }
        fn instance_id_value(&self) -> kr_json::Json {
            kr_json::Json::null()
        }
        fn instance_id(&self) -> String {
            "7".into()
        }
        fn take_page_data(&self) -> Option<kr_json::Json> {
            None
        }
        fn take_parsed_page_data(&self) -> Option<kr_json::Json> {
            None
        }
        fn vp2px(&self, vp: f64) -> f64 {
            vp
        }
        fn px2vp(&self, px: f64) -> f64 {
            px
        }
        fn use_oh_shared_preferences(&self) -> bool {
            false
        }
        fn sync_send_event(&self, _: &str) -> bool {
            false
        }
        fn dispatch_init_state(&self, _: i32) {}
        fn on_fatal_exception(&self, _: &kr_json::Json, _: &str) {}
        fn add_content_view(&self, _: &dyn crate::host::View, _: i32) {}
    }

    fn fake() -> std::sync::Arc<dyn crate::host::Root> {
        std::sync::Arc::new(FakeRoot)
    }

    #[test]
    fn instance_table_tracks_root_lifecycle() {
        let manager = RenderManager::for_test();
        assert!(manager.is_empty());
        assert!(manager.acquire("7").is_none());

        assert!(manager.insert("7", fake()));
        assert!(!manager.insert("7", fake()), "first root wins");
        assert_eq!(manager.len(), 1);
        let root = manager.acquire("7").unwrap();
        assert!(std::sync::Arc::ptr_eq(&root.0, &manager.acquire("7").unwrap().0));
        drop(root);

        manager.instance_destroyed("7");
        assert!(manager.is_empty());
        assert!(manager.acquire("7").is_none());
    }

    #[test]
    fn launch_time_is_recorded_and_cleared_with_the_instance() {
        let manager = RenderManager::for_test();
        assert_eq!(manager.launch_start_time("42"), 0);
        manager.on_launch_start("42");
        let first = manager.launch_start_time("42");
        assert!(first > 1_600_000_000_000, "wall clock ms: {first}");
        manager.on_launch_start("42");
        assert!(manager.launch_start_time("42") >= first);

        manager.instance_destroyed("42");
        assert_eq!(manager.launch_start_time("42"), 0);
    }

    #[test]
    fn instances_are_independent() {
        let manager = RenderManager::for_test();
        manager.insert("1", fake());
        manager.insert("2", fake());
        manager.on_launch_start("1");
        manager.instance_destroyed("1");
        assert!(manager.acquire("1").is_none());
        assert!(manager.acquire("2").is_some());
        assert_eq!(manager.launch_start_time("2"), 0);
    }
}
