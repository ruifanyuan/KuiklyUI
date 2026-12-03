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

//! Port of `manager/KRKeyboardManager.{h,cpp}`: keyboard height listeners
//! per window. The heights come from ArkTS through
//! `arkTSCallNative(KeyboardHeightChange, instance, height, duration, windowId)`
//! (see [`crate::arkts`]); the C++ manager used no `OH_ArkUI_*` keyboard API.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// `KRKeyboardCallback`: `(height_vp, duration_ms)`, main thread.
pub type KeyboardCallback = Arc<dyn Fn(f32, i32) + Send + Sync>;

/// `keyboard_listens_`: `<window id, <listener key, callback>>`.
#[derive(Default)]
pub struct KeyboardManager {
    listeners: HashMap<String, HashMap<String, KeyboardCallback>>,
}

impl KeyboardManager {
    /// `AddKeyboardTask`: replaces a listener registered under the same key.
    pub fn add_keyboard_task(&mut self, window_id: &str, key: &str, callback: KeyboardCallback) {
        self.listeners
            .entry(window_id.to_owned())
            .or_default()
            .insert(key.to_owned(), callback);
    }

    /// `RemoveKeyboardTask`; an empty window entry is dropped.
    pub fn remove_keyboard_task(&mut self, window_id: &str, key: &str) {
        if let Some(window_tasks) = self.listeners.get_mut(window_id) {
            window_tasks.remove(key);
            if window_tasks.is_empty() {
                self.listeners.remove(window_id);
            }
        }
    }

    /// `NotifyKeyboardHeightChanged`: fans out to the window's listeners.
    /// The listener list is copied first so a listener may remove itself.
    pub fn notify_keyboard_height_changed(&self, height: f32, duration_ms: i32, window_id: &str) {
        let Some(window_tasks) = self.listeners.get(window_id) else {
            return;
        };
        let listeners: Vec<KeyboardCallback> = window_tasks.values().cloned().collect();
        for listener in listeners {
            listener(height, duration_ms);
        }
    }

    pub fn len(&self) -> usize {
        self.listeners.values().map(HashMap::len).sum()
    }


    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn manager() -> std::sync::MutexGuard<'static, KeyboardManager> {
    static MANAGER: OnceLock<Mutex<KeyboardManager>> = OnceLock::new();
    MANAGER
        .get_or_init(|| Mutex::new(KeyboardManager::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// `KRKeyboardManager::GetInstance().AddKeyboardTask(window_id, key, callback)`.
pub fn add_keyboard_task(window_id: &str, key: &str, callback: KeyboardCallback) {
    manager().add_keyboard_task(window_id, key, callback);
}

/// `RemoveKeyboardTask(window_id, key)`.
pub fn remove_keyboard_task(window_id: &str, key: &str) {
    manager().remove_keyboard_task(window_id, key);
}

/// `NotifyKeyboardHeightChanged(height, duration_ms, window_id)`. Main thread.
pub fn notify_keyboard_height_changed(height: f32, duration_ms: i32, window_id: &str) {
    // The lock is released before any listener runs: listeners touch ArkUI
    // nodes and may register or remove listeners.
    let snapshot: Vec<KeyboardCallback> = {
        let guard = manager();
        guard
            .listeners
            .get(window_id)
            .map(|tasks| tasks.values().cloned().collect())
            .unwrap_or_default()
    };
    for listener in snapshot {
        listener(height, duration_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn listeners_route_by_window_and_empty_windows_are_dropped() {
        let mut manager = KeyboardManager::default();
        let hits = Arc::new(AtomicUsize::new(0));

        manager.add_keyboard_task(
            "w1",
            "a",
            Arc::new({
                let hits = Arc::clone(&hits);
                move |h, d| {
                    assert_eq!((h, d), (12.5, 200));
                    hits.fetch_add(1, Ordering::SeqCst);
                }
            }),
        );
        manager.add_keyboard_task(
            "w2",
            "a",
            Arc::new(|_, _| panic!("other window must not be notified")),
        );
        manager.notify_keyboard_height_changed(12.5, 200, "w1");
        manager.notify_keyboard_height_changed(12.5, 200, "unknown");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        manager.remove_keyboard_task("w1", "a");
        assert_eq!(manager.len(), 1, "empty window entry dropped, other window kept");
        assert!(!manager.listeners.contains_key("w1"));
        manager.remove_keyboard_task("w1", "a");
    }

    #[test]
    fn same_key_is_replaced() {
        let mut manager = KeyboardManager::default();
        manager.add_keyboard_task("w", "k", Arc::new(|_, _| panic!("old listener")));
        manager.add_keyboard_task("w", "k", Arc::new(|h, _| assert_eq!(h, 1.0)));
        assert_eq!(manager.len(), 1);
        manager.notify_keyboard_height_changed(1.0, 0, "w");
    }

    #[test]
    fn global_listener_can_remove_itself_while_notified() {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let key = "test-self-removing";
        add_keyboard_task(
            "test-window",
            key,
            Arc::new(move |h, d| {
                assert_eq!((h, d), (300.0, 250));
                counter.fetch_add(1, Ordering::SeqCst);
                remove_keyboard_task("test-window", key);
            }),
        );
        notify_keyboard_height_changed(300.0, 250, "test-window");
        notify_keyboard_height_changed(300.0, 250, "test-window");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "second notify finds no listener");
    }
}
