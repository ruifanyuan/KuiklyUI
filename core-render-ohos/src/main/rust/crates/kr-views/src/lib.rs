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

//! Rust views: the `IKRRenderViewExport` base (`view::ViewBase`), the common
//! props (`props`), the base events (`events::base`), node animations
//! (`animation`) and the concrete `KRView` (`kr_view`). Everything runs on
//! the main thread, like the C++ it replaces; ArkUI calls are confined to
//! small `unsafe` blocks in `node`, `events` and `animation`.

pub mod activity_indicator;
pub mod animation;
pub mod apng;
pub mod image;
pub mod canvas;
pub mod events;
pub mod forward;
pub mod hover;
pub mod input;
pub mod kr_view;
pub mod mask;
pub mod modal;
pub mod node;
pub mod props;
pub mod richtext;
pub mod scroller;
pub mod view;
pub mod view_hooks;
pub mod view_util;

#[cfg(test)]
pub mod test_support;

#[cfg(all(test, not(target_env = "ohos")))]
mod host_stubs;

use std::sync::Arc;

/// Registers the built-in Rust views in `kr_core::view_registry`.
pub fn register_builtin_views() {
    // `create()` (not `new()`): the view must be wired to its own `Arc` so
    // the hooks (node creation, events) can find it back.
    kr_core::view_registry::register("KRView", || kr_view::KRView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::set_fallback_resolver(forward::create_forward_view);
    kr_core::view_registry::register(forward::FORWARD_ARKTS_VIEW_NAME, || forward::KRForwardArkTSView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register(forward::FORWARD_ARKTS_VIEW_NAME_V2, || forward::KRForwardArkTSViewV2::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRActivityIndicatorView", || activity_indicator::KRActivityIndicatorAnimationView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRHoverView", || hover::KRHoverView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRMaskView", || mask::KRMaskView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRModalView", || modal::KRModalView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRListView", || scroller::KRScrollerView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRScrollView", || scroller::KRScrollerView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRScrollContentView", || {
        scroller::KRScrollerContentView::create() as Arc<dyn kr_core::view::View>
    });
    kr_core::view_registry::register("KRCanvasView", || canvas::KRCanvasView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRImageView", || image::KRImageView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRWrapperImageView", || image::KRImageViewWrapper::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRAPNGView", || apng::KRApngView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("HRAPNGView", || apng::KRApngView::create() as Arc<dyn kr_core::view::View>);
    // rich text (`ComponentsRegisterEntry.h`: both shadow names map to the gradient shadow)
    richtext::register();
    // input (`ComponentsRegisterEntry.h`: the legacy field, and the area view behind the API 24 switch)
    kr_core::view_registry::register("KRTextFieldView", || input::text_field_view::KRTextFieldView::create() as Arc<dyn kr_core::view::View>);
    kr_core::view_registry::register("KRTextAreaView", || {
        if input::text_editor_switch::use_text_editor_area_view() {
            input::text_editor_area_view::KRTextEditorAreaView::create() as Arc<dyn kr_core::view::View>
        } else {
            input::text_area_view::KRTextAreaView::create() as Arc<dyn kr_core::view::View>
        }
    });
}
