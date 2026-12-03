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

//! Rust shadow registry (`IKRRenderShadowExport::RegisterShadowCreator`
//! for native shadows), the mirror of [`crate::view_registry`]. Consulted
//! by `LayerHandler::create_shadow` before the C++ creator registry.
//! Populated explicitly by `kr_views::register_builtin_views`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use crate::shadow::Shadow;

/// `fn() -> Arc<dyn Shadow>`: a fresh shadow of one view name.
pub type ShadowCreator = fn() -> Arc<dyn Shadow>;

static REGISTRY: OnceLock<RwLock<HashMap<&'static str, ShadowCreator>>> = OnceLock::new();

fn registry() -> &'static RwLock<HashMap<&'static str, ShadowCreator>> {
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// `RegisterShadowCreator(view_name, creator)`; a later registration
/// replaces an earlier one for the same name.
pub fn register(name: &'static str, creator: ShadowCreator) {
    registry()
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .insert(name, creator);
}

/// `CreateShadow(name)` restricted to Rust shadows; `None` when the name
/// has no Rust shadow (the caller then falls back to the C++ registry).
pub fn create(name: &str) -> Option<Arc<dyn Shadow>> {
    let creator = registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(name)
        .copied();
    creator.map(|create| create())
}

/// Whether a Rust shadow is registered under `name`.
pub fn contains(name: &str) -> bool {
    registry()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .contains_key(name)
}

/// Removes every registration (tests).
pub fn clear() {
    registry()
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::RootPtr;
    use crate::value::Arg;
    use kr_json::Json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Dummy(AtomicUsize);

    impl Shadow for Dummy {
        fn set_root_view(&self, _: RootPtr) {}
        fn set_prop(&self, _: &str, _: Arg<'_>) {}
        fn calculate_render_view_size(&self, w: f64, h: f64) -> (f64, f64) {
            self.0.fetch_add(1, Ordering::SeqCst);
            (w + 1.0, h + 2.0)
        }
        fn task_when_will_set_shadow_to_view(&self) -> Option<Box<dyn FnOnce() + Send>> {
            Some(Box::new(|| {}))
        }
        fn call(&self, _: &str, _: &str) -> Option<Json> {
            Some(Json::string("ok"))
        }
    }

    fn dummy() -> Arc<dyn Shadow> {
        Arc::new(Dummy(AtomicUsize::new(0)))
    }

    #[test]
    fn registry_creates_registered_shadows_only() {
        clear();
        assert!(create("KRRichTextView").is_none());
        assert!(!contains("KRRichTextView"));
        register("KRRichTextView", dummy);
        assert!(contains("KRRichTextView"));
        let shadow = create("KRRichTextView").expect("registered");
        let sized = shadow.calculate_render_view_size(10.0, 20.0);
        assert_eq!(sized, (11.0, 22.0));
        assert!(shadow.task_when_will_set_shadow_to_view().is_some());
        let called = shadow.call("x", "").and_then(|j| j.as_ref().to_string_lossy().into());
        assert_eq!(called, Some("ok".to_owned()));
        // A second registration replaces the first without panicking.
        register("KRRichTextView", dummy);
        assert!(create("KRGradientRichTextView").is_none());
        clear();
        assert!(!contains("KRRichTextView"));
    }
}
