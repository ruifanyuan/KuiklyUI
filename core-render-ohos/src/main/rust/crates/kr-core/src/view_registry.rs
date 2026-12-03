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

//! Rust view registry (`IKRRenderViewExport::RegisterViewCreator` for
//! native views). Consulted by `LayerHandler::create_render_view`. Populated
//! explicitly by `kuikly_rust::bridge::modules::views_init()` before the
//! first page renders; no `#[ctor]` / `inventory`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use crate::view::View;

/// `fn() -> Arc<dyn View>`: a fresh view of one name.
pub type ViewCreator = fn() -> Arc<dyn View>;

static REGISTRY: OnceLock<RwLock<HashMap<&'static str, ViewCreator>>> = OnceLock::new();
/// `fn(&str) -> Option<Arc<dyn View>>`: resolves a name without a registration.
pub type ViewResolver = fn(&str) -> Option<Arc<dyn View>>;
static FALLBACK: OnceLock<RwLock<Option<ViewResolver>>> = OnceLock::new();

fn registry() -> &'static RwLock<HashMap<&'static str, ViewCreator>> {
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

fn fallback() -> &'static RwLock<Option<ViewResolver>> {
    FALLBACK.get_or_init(|| RwLock::new(None))
}

/// `RegisterViewCreator(name, creator)`; a later registration replaces an
/// earlier one for the same name.
pub fn register(name: &'static str, creator: ViewCreator) {
    registry()
        .write()
        .unwrap_or_else(|p| p.into_inner())
        .insert(name, creator);
}

/// Installs the resolver for names without a registration (the Rust
/// `KRForwardArkTSView` / `V2` for ArkTS view names); `None` from the
/// resolver means "unknown".
pub fn set_fallback_resolver(resolver: ViewResolver) {
    *fallback().write().unwrap_or_else(|p| p.into_inner()) = Some(resolver);
}

/// `CreateView(name)` restricted to Rust views; `None` when the name is
/// unknown to both the registry and the fallback resolver (the caller then
/// falls back to the C++ registry).
pub fn create(name: &str) -> Option<Arc<dyn View>> {
    let registered = registry().read().unwrap_or_else(|p| p.into_inner()).get(name).copied();
    match registered {
        Some(creator) => Some(creator()),
        None => {
            let resolver = *fallback().read().unwrap_or_else(|p| p.into_inner());
            resolver.and_then(|resolve| resolve(name))
        }
    }
}

/// Whether a Rust view is registered under `name`.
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
