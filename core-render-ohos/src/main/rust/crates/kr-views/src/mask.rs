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

//! Port of `expand/components/mask/KRMaskView.{h,cpp}`: a `KRView` that
//! masks its content with the alpha of its first child.

use std::any::Any;
use std::sync::{Arc, Weak};

use kr_core::view::View;
use kr_ffi::bindings::arkui::*;

use crate::kr_view::{delegate_kr_view_hooks, delegate_kr_view_view, KRView};
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

/// 遮罩视图：使用 BlendMode SRC_IN 实现，目标内容只在遮罩 alpha > 0 的区域显示
///
/// Mask view: implemented with BlendMode SRC_IN; the target content only
/// shows where the mask alpha is > 0.
pub struct KRMaskView {
    kr_view: KRView,
}

impl KRMaskView {
    /// A fresh mask view; use [`KRMaskView::create`] to wire the hooks.
    pub fn new() -> KRMaskView {
        KRMaskView { kr_view: KRView::new() }
    }

    /// Builds a `KRMaskView` whose `KRView` base is bound to this `Arc`.
    pub fn create() -> Arc<KRMaskView> {
        let view = Arc::new(KRMaskView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.kr_view.base().bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    /// `dynamic_pointer_cast<KRMaskView>`.
    pub fn of(view: &dyn View) -> Option<&KRMaskView> {
        (view as &dyn Any).downcast_ref::<KRMaskView>()
    }
}

impl Default for KRMaskView {
    fn default() -> Self {
        Self::new()
    }
}

/// `SetNodeBlendMode`: `NODE_BLEND_MODE` = { blend mode, apply type }.
fn set_node_blend_mode(node: Node, blend_mode: ArkUI_BlendMode, apply_type: ArkUI_BlendApplyType) {
    if node.is_null() {
        return;
    }
    node::set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_BLEND_MODE,
        &node::nums(&[node::num_i(blend_mode as i32), node::num_i(apply_type as i32)]),
    );
}

impl ViewHooks for KRMaskView {
    delegate_kr_view_hooks!(kr_view);

    fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    fn reuse_enable(&self) -> bool {
        ViewHooks::reuse_enable(&self.kr_view)
    }

    fn set_prop(&self, key: &str, value: kr_core::value::Arg<'_>, event: Option<kr_core::callback::RenderCallback>) -> bool {
        ViewHooks::set_prop(&self.kr_view, key, value, event)
    }

    fn will_remove_from_parent_view(&self) {
        ViewHooks::will_remove_from_parent_view(&self.kr_view)
    }

    fn on_destroy(&self) {
        ViewHooks::on_destroy(&self.kr_view)
    }

    fn did_init(&self) {
        // 开启裁剪，防止子节点内容溢出 MaskView 边界
        // Clip so children never draw outside the mask bounds.
        node::set_overflow(self.base().node(), 1);
        // OFFSCREEN 让所有子节点先渲染到同一离屏缓冲区再混合，确保设置 BlendMode 在KTView上后，其子view也可以响应混合的效果
        // OFFSCREEN renders every child into one offscreen buffer before
        // blending, so a BlendMode set on a KTView also applies to its
        // children.
        set_node_blend_mode(
            self.base().node(),
            ArkUI_BlendMode_ARKUI_BLEND_MODE_SRC_OVER,
            ArkUI_BlendApplyType_BLEND_APPLY_TYPE_OFFSCREEN,
        );
    }

    fn did_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        // index=0: maskFromView 容器（遮罩源，提供 alpha 通道）, 不做处理
        // index=0 is the mask source (provides the alpha channel): untouched.

        // index=1: maskToView 容器（目标内容），设置 SRC_IN 混合模式
        // index=1 is the masked content: SRC_IN.
        if index == 1 {
            set_node_blend_mode(
                child.node() as Node,
                ArkUI_BlendMode_ARKUI_BLEND_MODE_SRC_IN,
                ArkUI_BlendApplyType_BLEND_APPLY_TYPE_OFFSCREEN,
            );
        }
    }
}

impl View for KRMaskView {
    delegate_kr_view_view!(kr_view);
}
