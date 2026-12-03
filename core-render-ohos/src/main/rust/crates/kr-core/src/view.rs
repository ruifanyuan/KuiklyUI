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

//! The native view protocol (`IKRRenderViewExport`) every Rust view
//! (`kr-views`) implements. The render spine only talks to this trait.

use std::any::Any;

use std::sync::Arc;

use crate::callback::RenderCallback;
use crate::host::{RootPtr, Shadow};
use crate::value::Arg;

/// `KRDisableViewReuse()` (exported by `kuikly_rust::bridge::knative`).
pub fn view_reuse_disabled() -> bool {
    #[cfg(target_env = "ohos")]
    // SAFETY: plain C ABI flag read.
    {
        extern "C-unwind" {
            fn KRBridge_IsViewReuseDisabled() -> bool;
        }
        // SAFETY: as above.
        unsafe { KRBridge_IsViewReuseDisabled() }
    }
    #[cfg(not(target_env = "ohos"))]
    {
        false
    }
}

/// `KRPoint`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    /// `KRPoint::operator<`: y first, then x.
    pub fn less(&self, other: &Point) -> bool {
        if self.y < other.y {
            return true;
        }
        if self.y == other.y {
            return self.x < other.x;
        }
        false
    }
}

/// `KRRect`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn from_points(top_left: Point, bottom_right: Point) -> Rect {
        Rect::new(
            top_left.x,
            top_left.y,
            bottom_right.x - top_left.x,
            bottom_right.y - top_left.y,
        )
    }

    pub fn origin(&self) -> Point {
        Point::new(self.x, self.y)
    }

    pub fn is_valid(&self) -> bool {
        self.width >= 0.0 && self.height >= 0.0
    }

    pub fn is_intersect(&self, other: &Rect) -> bool {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        x <= right && y <= bottom
    }
}

/// `IKRScrollObserver` (scroller -> text selection handles).
pub trait ScrollObserver: Send + Sync {
    fn on_did_scroll(&self, offset_x: f32, offset_y: f32);
}

/// `IKRContentScrollObserver` (`KRScrollerContentView` -> hover views).
pub trait ContentScrollObserver: Send + Sync {
    /// `ContentViewDidInsertSubview`.
    fn content_view_did_insert_subview(&self) {}
    /// `ContentViewDidMoveToParentView`.
    fn content_view_did_move_to_parent_view(&self) {}
    /// `ContentViewWillRemoveFromParentView`.
    fn content_view_will_remove_from_parent_view(&self) {}
}

/// `SuperTouchHandler` surface other views need.
pub trait SuperTouch: Send + Sync {
    fn get_stop_propagation(&self, action: i32) -> bool;
    fn set_stop_propagation(&self, action: i32, value: bool);
    /// `PreventTouch`: enable / disable every collected recognizer.
    fn set_prevent_touch(&self, _prevent: bool) {}
    fn is_prevent_touch(&self) -> bool {
        false
    }
    /// The native scroller consuming the current touch (opaque identity).
    fn set_native_touch_consumer(&self, _consumer: usize) {}
    fn clear_native_touch_consumer(&self, _consumer: usize) {}
    /// `CollectGestureRecognizer` (opaque recognizer identity).
    fn collect_gesture_recognizer(&self, _recognizer: usize) {}
    fn is_canceled(&self) -> bool {
        false
    }
    fn process_cancel(&self) -> bool {
        false
    }
    fn reset_cancel(&self) {}
}

/// `KRRichTextView` selection geometry used by `KRView` text selection.
#[derive(Clone, Copy, Debug, Default)]
pub struct SelectionRects {
    pub first: Rect,
    pub last: Rect,
    pub first_char_width: f32,
    pub last_char_width: f32,
}

/// A view in the renderer (`IKRRenderViewExport`).
pub trait View: Any + Send + Sync {
    /// `ViewBase` for Rust views (`kr_views::view::ViewBase`); C++ views
    /// have none. Lets helpers reach the base without a dependency on
    /// `kr-views`.
    fn base(&self) -> Option<&dyn Any> {
        None
    }
    fn set_root_view(&self, root: RootPtr, instance_id: &str);
    fn set_view_name(&self, name: &str);
    fn view_name(&self) -> String;
    fn set_view_tag(&self, tag: i32);
    /// `GetViewTag`.
    fn view_tag(&self) -> i32 {
        0
    }
    /// `GetInstanceId`.
    fn instance_id(&self) -> String {
        String::new()
    }
    fn to_init(&self);
    fn to_destroy(&self);
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32);
    fn to_remove_from_super_view(&self);
    fn to_reuse(&self);
    fn can_reuse(&self) -> bool;
    /// `event` is `None` for a plain prop and `Some` for a bound event.
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>);
    fn set_event_sync(&self, event: &str, sync: bool);
    fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>);
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>);
    /// `FireViewEventFromArkTS`: an ArkTS view answered an event the Rust
    /// side fired (`arkTSCallNative(FireViewEvent)`). Only ArkTS forward
    /// views react; the C++ base is a no-op like this default.
    fn fire_view_event_from_ark_ts(&self, _event_key: &str, _data: Arg<'_>) {}
    fn on_status_bar_clicked(&self);
    /// Identity used for the node -> tag map (`ArkUI_NodeHandle`).
    fn node(&self) -> usize;

    /// `GetParentView()` through the root registry (main thread).
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        None
    }

    // ---- text selection (`KRView` drives these on its descendants) ----

    /// `IsTextView`.
    fn is_text_view(&self) -> bool {
        false
    }
    /// `IsScrollView`.
    fn is_scroll_view(&self) -> bool {
        false
    }
    /// `IsSelected`.
    fn is_selected(&self) -> bool {
        false
    }
    /// `ClearSelection`.
    fn clear_selection(&self) {}
    /// `UpdateSelection(ancestor, p1, p2, type)`.
    fn update_selection(&self, _ancestor: &dyn View, _p1: Point, _p2: Point, _ty: i32) -> bool {
        false
    }
    /// `KRRichTextView::{First,Last}SelectionRect` and char widths.
    fn selection_rects(&self) -> Option<SelectionRects> {
        None
    }
    /// `KRRichTextView::GetTextContent`.
    fn text_content(&self) -> Option<String> {
        None
    }
    /// `KRRichTextView::GetSelectedContent(pre, post)`.
    fn selected_content(&self) -> Option<(String, String, String)> {
        None
    }
    /// `KRScrollerView::AddScrollObserver`; false when the view is no scroller.
    fn add_scroll_observer(&self, _observer: Arc<dyn ScrollObserver>) -> bool {
        false
    }
    /// `KRScrollerView::RemoveScrollObserver`.
    fn remove_scroll_observer(&self, _observer: &Arc<dyn ScrollObserver>) {}
    /// `KRScrollerView::GetContentOffset` (`NODE_SCROLL_OFFSET`, px);
    /// `None` when the view is no scroller.
    fn content_offset(&self) -> Option<Point> {
        None
    }
    /// `KRScrollerContentView::AddContentScrollObserver`; false when the
    /// view is no scroller content view.
    fn add_content_scroll_observer(&self, _observer: Arc<dyn ContentScrollObserver>) -> bool {
        false
    }
    /// `KRScrollerContentView::RemoveContentScrollObserver`.
    fn remove_content_scroll_observer(&self, _observer: &Arc<dyn ContentScrollObserver>) {}

    // ---- super touch (`KRView::SuperTouchHandler`) ----

    /// `KRView::GetSuperTouchHandler` for ancestors.
    fn super_touch(&self) -> Option<Arc<dyn SuperTouch>> {
        None
    }
    /// `KRView::ApplyTouchEndFromDescendant`.
    fn apply_touch_end_from_descendant(&self, _action: i32) {}
}
