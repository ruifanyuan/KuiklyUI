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

//! Render spine ported from `libohos_render/{core,layer,context,scheduler}`:
//! `KRRenderCore`, `KRRenderLayerHandler`, the K/N context handler and the
//! four schedulers. Views, modules and shadows are Rust (`kr-views`,
//! `kr-modules`, the C API module wrapper in `kuikly_rust`); the host
//! traits they implement live in [`host`]. The page root itself
//! (`KRRenderView`: NodeContent mount, perf, common events) is
//! `kuikly_rust::root::RootView`, reached through [`host::Root`].
//!
//! Exception policy (design doc 2.3): nothing on a task or callback path uses
//! `catch_unwind`; every FFI entry that may run a Kotlin frame is
//! `extern "C-unwind"` so K/N exceptions unwind through Rust untouched.

pub mod arkts;
pub mod callback;
pub mod common_event;
pub mod context;
pub mod core;
pub mod external_prop;
pub mod host;
pub mod features;
pub mod keyboard;
pub mod layer;
pub mod module_registry;
pub mod node_registry;
pub mod render_manager;
pub mod scheduler;
pub mod shadow;
pub mod shadow_registry;
pub mod snapshot;
pub mod value;
pub mod view;
pub mod view_registry;

pub use context::{Config, ContextMethod, ContextParams, ExecuteMode, NativeMethod};
pub use core::{InitState, RenderCore};
