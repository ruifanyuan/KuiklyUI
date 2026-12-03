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

//! The `IKRRenderViewExport` virtuals a concrete Rust view overrides
//! (C++ subclasses override methods; here a view implements `ViewHooks`
//! for its `ViewBase`).

use std::sync::Arc;

use kr_core::callback::RenderCallback;
use kr_core::value::Arg;
use kr_core::view::{Rect, View};

use crate::events::gesture::{GestureEventData, GestureEventType};
use crate::node::Node;
use crate::view::ViewBase;

/// `GESTURE_INTERRUPT_RESULT_CONTINUE`.
pub const GESTURE_INTERRUPT_RESULT_CONTINUE: i32 =
    kr_ffi::bindings::arkui::ArkUI_GestureInterruptResult_GESTURE_INTERRUPT_RESULT_CONTINUE as i32;

#[allow(unused_variables)]
pub trait ViewHooks: Send + Sync {
    /// The base this view is built on.
    fn base(&self) -> &ViewBase;
    /// `CreateNode`.
    fn create_node(&self) -> Node {
        crate::node::create_node(kr_ffi::bindings::arkui::ArkUI_NodeType_ARKUI_NODE_STACK)
    }
    /// `DidInit`.
    fn did_init(&self) {}
    /// `OnEvent`.
    fn on_event(&self, event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent, event_type: u32) {}
    /// `OnCustomEvent`.
    fn on_custom_event(&self, event: *mut kr_ffi::bindings::arkui::ArkUI_NodeCustomEvent, event_type: u32) {}
    /// `OnGestureEvent`.
    fn on_gesture_event(&self, data: GestureEventData, event_type: GestureEventType) {}
    /// `OnInterruptGestureEvent`.
    fn on_interrupt_gesture(&self, info: *const kr_ffi::bindings::arkui::ArkUI_GestureInterruptInfo) -> i32 {
        GESTURE_INTERRUPT_RESULT_CONTINUE
    }
    /// `SetProp`: the subclass props. `false` leaves the prop unhandled.
    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        false
    }
    /// `DidSetProp`.
    fn did_set_prop(&self, key: &str) {}
    /// `ToSetBaseProp` tail: the base props handler's verdict
    /// (`KRForwardArkTSView::ToSetBaseProp` forwards background props).
    fn did_set_base_prop(&self, key: &str, value: Arg<'_>, handled: bool) {}
    /// A C++ `ToSetProp` override that swallows a key before the base props
    /// handler sees it (`KRGradientRichTextView` drops `backgroundImage`).
    fn intercept_prop_before_base(&self, _key: &str) -> bool {
        false
    }
    /// `ResetProp`.
    fn reset_prop(&self, key: &str) -> bool {
        false
    }
    /// `DestroyNode` (`node::dispose_node` by default; forward V2 hands
    /// the ArkTS-created node back to ArkTS).
    fn destroy_node(&self, node: Node) {
        crate::node::dispose_node(node);
    }
    /// `GetChildCount` override (KRView subtracts its selection handles).
    fn child_count(&self, base_count: i32) -> i32 {
        base_count
    }
    /// The `ArkUI_NodeContentHandle` children attach to
    /// (`KRForwardArkTSViewV2::InsertChildNode`); NULL for plain nodes.
    fn content_handle(&self) -> *mut std::os::raw::c_void {
        std::ptr::null_mut()
    }
    /// Descends into a container for `KRView::GetSelectedTextAndScrollViews`
    /// (views built on `KRView` delegate to it).
    fn collect_selected(&self, _text_views: &mut Vec<Arc<dyn View>>, _scroll_views: &mut Vec<Arc<dyn View>>) {}
    /// `ReuseEnable`.
    fn reuse_enable(&self) -> bool {
        false
    }
    /// `SetRenderViewFrame`.
    fn set_render_view_frame(&self, frame: &Rect) {}
    /// `CustomSetViewFrame`.
    fn custom_set_view_frame(&self) -> bool {
        false
    }
    /// `SetShadow`.
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {}
    /// `CallMethod` override; `true` when the method was consumed (the
    /// base then skips its own handling).
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        false
    }
    /// `FireViewEventFromArkTS`.
    fn fire_view_event_from_ark_ts(&self, event_key: &str, data: Arg<'_>) {}
    /// `OnStatusBarClicked`.
    fn on_status_bar_clicked(&self) {}
    /// `WillMoveToParentView` / `DidMoveToParentView`.
    fn will_move_to_parent_view(&self) {}
    fn did_move_to_parent_view(&self) {}
    /// `DidInsertSubRenderView`.
    fn did_insert_sub_render_view(&self, child: &dyn View, index: i32) {}
    /// `WillRemoveFromParentView` / `DidRemoveFromParentView`.
    fn will_remove_from_parent_view(&self) {}
    fn did_remove_from_parent_view(&self) {}
    /// `OnDestroy`.
    fn on_destroy(&self) {}
    /// `WillReuse`.
    fn will_reuse(&self) {}
    /// `SetEventSync`.
    fn set_event_sync(&self, event_name: &str, sync: bool) {}
    /// `IsSelectable`.
    fn is_selectable(&self) -> bool {
        true
    }
    /// Lets a view decorate the callback of a base gesture event
    /// (`click` / `longPress` / ...) before the base handler binds it, as
    /// `KRRichTextView::ToSetProp` does with `BuildEventParams`.
    fn wrap_event_callback(&self, _key: &str, callback: RenderCallback) -> RenderCallback {
        callback
    }
}
