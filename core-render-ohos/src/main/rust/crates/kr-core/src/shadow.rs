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

//! The layout shadow protocol (`IKRRenderShadowExport`) every Rust shadow
//! (`kr-views::richtext`) implements. The render spine only talks to this
//! trait.
//!
//! Threads: `set_prop` / `calculate_render_view_size` / `call` run on the
//! context thread, `task_when_will_set_shadow_to_view` and `will_destroy`
//! on the main thread; implementations shared their state themselves.

use crate::host::RootPtr;
use crate::value::Arg;
use kr_json::Json;

/// A layout shadow (`IKRRenderShadowExport`).
pub trait Shadow: std::any::Any + Send + Sync {
    /// `SetRootView`.
    fn set_root_view(&self, root: RootPtr);
    /// `SetProp`.
    fn set_prop(&self, key: &str, value: Arg<'_>);
    /// `CalculateRenderViewSize`: the view size for the constraints.
    fn calculate_render_view_size(&self, width: f64, height: f64) -> (f64, f64);
    /// `TaskToMainQueueWhenWillSetShadowToView`; `None` when there is no task.
    fn task_when_will_set_shadow_to_view(&self) -> Option<Box<dyn FnOnce() + Send>>;
    /// `Call(method, params)`; `None` is a JSON null.
    fn call(&self, method: &str, params: &str) -> Option<Json>;
    /// Hook run when the layer drops the shadow (`RemoveShadow` /
    /// `OnDestroy`); no C++ counterpart (the shared_ptr destructor plays
    /// that role there).
    fn will_destroy(&self) {}
}
