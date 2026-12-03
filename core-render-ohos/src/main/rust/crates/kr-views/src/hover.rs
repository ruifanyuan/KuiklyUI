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

//! Port of `expand/components/hover/KRHoverView.{h,cpp}`: a `KRView` that
//! sticks to the top of its scroller content while the content scrolls
//! past it (`hoverMarginTop`), and is re-layered among its hover siblings
//! by `bringIndex` / `zIndex`.

use std::any::Any;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::value::{to_double, to_int, Arg};
use kr_core::view::{ContentScrollObserver, Point, Rect, ScrollObserver, View};

use crate::kr_view::{delegate_kr_view_hooks, delegate_kr_view_view, KRView};
use crate::node;
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const HOVER_MARGIN_TOP: &str = "hoverMarginTop";
const BRING_INDEX: &str = "bringIndex";

struct HoverState {
    /// `css_frame_`: the frame from the `frame` prop.
    css_frame: Rect,
    css_hover_margin_top: f32,
    css_bring_index: i32,
    frame_changed: bool,
}

/// `KRHoverView`.
pub struct KRHoverView {
    kr_view: KRView,
    state: Mutex<HoverState>,
    scroll_observer: OnceLock<Arc<dyn ScrollObserver>>,
    content_observer: OnceLock<Arc<dyn ContentScrollObserver>>,
}

impl KRHoverView {
    /// A fresh hover view; use [`KRHoverView::create`] to wire the hooks.
    pub fn new() -> KRHoverView {
        KRHoverView {
            kr_view: KRView::new(),
            state: Mutex::new(HoverState {
                css_frame: Rect::default(),
                css_hover_margin_top: 0.0,
                css_bring_index: 0,
                frame_changed: false,
            }),
            scroll_observer: OnceLock::new(),
            content_observer: OnceLock::new(),
        }
    }

    /// Builds a `KRHoverView` whose `KRView` base is bound to this `Arc`.
    pub fn create() -> Arc<KRHoverView> {
        let view = Arc::new(KRHoverView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.kr_view.base().bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    /// `dynamic_pointer_cast<KRHoverView>`.
    pub fn of(view: &dyn View) -> Option<&KRHoverView> {
        (view as &dyn Any).downcast_ref::<KRHoverView>()
    }

    /// `GetBringIndex`.
    pub fn get_bring_index(&self) -> i32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).css_bring_index
    }

    fn scroll_observer(&self) -> Arc<dyn ScrollObserver> {
        self.scroll_observer
            .get_or_init(|| {
                Arc::new(HoverScrollObserver { view: self.base().self_weak() }) as Arc<dyn ScrollObserver>
            })
            .clone()
    }

    fn content_observer(&self) -> Arc<dyn ContentScrollObserver> {
        self.content_observer
            .get_or_init(|| {
                Arc::new(HoverContentObserver { view: self.base().self_weak() }) as Arc<dyn ContentScrollObserver>
            })
            .clone()
    }

    /// The scroller around the content view this hover view sits in
    /// (`contentView->GetParentView()` when it is a scroller).
    fn parent_scroller(&self) -> Option<Arc<dyn View>> {
        self.base().parent_view()?.parent_view()
    }

    /// `GetContentOffset`: the scroller's content offset (0, 0) without one).
    fn get_content_offset(&self) -> Point {
        self.parent_scroller().and_then(|s| s.content_offset()).unwrap_or_default()
    }

    /// `UpdateFrameToHoverIfNeed`: stick to the top edge once the content
    /// offset passes `frame.y - hoverMarginTop` (vertical only).
    fn update_frame_to_hover_if_need(&self) {
        let offset = self.get_content_offset();
        let (css_frame, margin) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.css_frame, state.css_hover_margin_top)
        };
        let mut frame = css_frame;
        // 仅支持垂直方向置顶
        if offset.y > frame.y - margin {
            frame.y = offset.y + margin;
        }
        let apply = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if css_frame.y != frame.y || css_frame.x != frame.x {
                state.frame_changed = true;
                true
            } else if state.frame_changed {
                state.frame_changed = false;
                true
            } else {
                false
            }
        };
        if apply {
            node::set_frame(self.base().node(), &frame);
        }
        self.adjust_hover_view_layer_if_need();
    }

    /// `AdjustHoverViewLayerIfNeed`: re-append every hover view under the
    /// content view in `max(bringIndex, zIndex)` order so the largest ends
    /// up on top.
    fn adjust_hover_view_layer_if_need(&self) {
        let Some(content) = self.base().parent_view() else { return };
        let content_node = content.node() as node::Node;
        if content_node.is_null() {
            return;
        }
        let Some(root) = self.base().root() else { return };
        // 收集所有 KRHoverView 子视图
        let mut hover_views: Vec<Arc<dyn View>> = Vec::new();
        for i in 0..node::total_child_count(content_node) {
            let child = node::child_at(content_node, i as i32);
            let Some(view) = root.get_view_by_node(child as usize) else { continue };
            if KRHoverView::of(view.as_ref()).is_some() {
                hover_views.push(view);
            }
        }
        // 根据 css_bring_index 和 z_index 进行排序
        let layer_key = |view: &Arc<dyn View>| {
            let bring = KRHoverView::of(view.as_ref()).map_or(0, |h| h.get_bring_index());
            let z = ViewBase::of(view.as_ref()).and_then(|b| b.props()).map_or(0, |p| p.z_index());
            bring.max(z)
        };
        hover_views.sort_by_key(layer_key);
        // 将排序后的 hoverViews 置于前景
        for view in &hover_views {
            node::remove_child(content_node, view.node() as node::Node);
            node::add_child(content_node, view.node() as node::Node);
        }
    }
}

impl Default for KRHoverView {
    fn default() -> Self {
        Self::new()
    }
}

/// `IKRScrollObserver` registration (`KRScrollerView::AddScrollObserver`).
struct HoverScrollObserver {
    view: Option<Weak<dyn View>>,
}

impl ScrollObserver for HoverScrollObserver {
    fn on_did_scroll(&self, _offset_x: f32, _offset_y: f32) {
        if let Some(view) = self.view.as_ref().and_then(Weak::upgrade) {
            if let Some(hover) = KRHoverView::of(view.as_ref()) {
                hover.update_frame_to_hover_if_need();
            }
        }
    }
}

/// `IKRContentScrollObserver` registration (`KRScrollerContentView::AddContentScrollObserver`).
struct HoverContentObserver {
    view: Option<Weak<dyn View>>,
}

impl ContentScrollObserver for HoverContentObserver {
    fn content_view_did_insert_subview(&self) {
        self.with_hover(KRHoverView::update_frame_to_hover_if_need);
    }

    fn content_view_did_move_to_parent_view(&self) {
        if let Some(view) = self.view.as_ref().and_then(Weak::upgrade) {
            if let Some(hover) = KRHoverView::of(view.as_ref()) {
                if let Some(scroller) = hover.base().parent_view().and_then(|c| c.parent_view()) {
                    scroller.add_scroll_observer(hover.scroll_observer());
                }
                hover.update_frame_to_hover_if_need();
            }
        }
    }

    fn content_view_will_remove_from_parent_view(&self) {
        if let Some(view) = self.view.as_ref().and_then(Weak::upgrade) {
            if let Some(hover) = KRHoverView::of(view.as_ref()) {
                if let Some(scroller) = hover.base().parent_view().and_then(|c| c.parent_view()) {
                    scroller.remove_scroll_observer(&hover.scroll_observer());
                }
            }
        }
    }
}

impl HoverContentObserver {
    fn with_hover(&self, f: fn(&KRHoverView)) {
        if let Some(view) = self.view.as_ref().and_then(Weak::upgrade) {
            if let Some(hover) = KRHoverView::of(view.as_ref()) {
                f(hover);
            }
        }
    }
}

impl ViewHooks for KRHoverView {
    delegate_kr_view_hooks!(kr_view);

    fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    fn reuse_enable(&self) -> bool {
        false
    }

    /// `SetProp`: `hoverMarginTop`, `bringIndex`, then `KRView::SetProp`.
    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match key {
            HOVER_MARGIN_TOP => {
                state.css_hover_margin_top = to_double(value) as f32;
                true
            }
            BRING_INDEX => {
                state.css_bring_index = to_int(value);
                true
            }
            _ => {
                drop(state);
                ViewHooks::set_prop(&self.kr_view, key, value, event)
            }
        }
    }

    /// `DidMoveToParentView`: observe the content view (insert / move
    /// notifications) and the scroller (scroll offsets).
    fn did_move_to_parent_view(&self) {
        ViewHooks::did_move_to_parent_view(&self.kr_view);
        let Some(content) = self.base().parent_view() else { return };
        content.add_content_scroll_observer(self.content_observer());
        if let Some(scroller) = content.parent_view() {
            scroller.add_scroll_observer(self.scroll_observer());
        }
        self.update_frame_to_hover_if_need();
    }

    /// `SetRenderViewFrame`: remember the css frame and re-evaluate.
    fn set_render_view_frame(&self, frame: &Rect) {
        ViewHooks::set_render_view_frame(&self.kr_view, frame);
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.css_frame = *frame;
            state.frame_changed = true;
        }
        self.update_frame_to_hover_if_need();
    }

    /// `WillRemoveFromParentView`: drop both observations.
    fn will_remove_from_parent_view(&self) {
        ViewHooks::will_remove_from_parent_view(&self.kr_view);
        let Some(content) = self.base().parent_view() else { return };
        content.remove_content_scroll_observer(&self.content_observer());
        if let Some(scroller) = content.parent_view() {
            scroller.remove_scroll_observer(&self.scroll_observer());
        }
    }

    fn on_destroy(&self) {
        ViewHooks::on_destroy(&self.kr_view);
    }
}

impl View for KRHoverView {
    delegate_kr_view_view!(kr_view);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pure form of `UpdateFrameToHoverIfNeed`'s frame decision.
    fn hovered_frame(css: Rect, margin: f32, offset_y: f32) -> Rect {
        let mut frame = css;
        // 仅支持垂直方向置顶
        if offset_y > frame.y - margin {
            frame.y = offset_y + margin;
        }
        frame
    }

    #[test]
    fn sticks_to_the_top_once_scrolled_past() {
        let css = Rect::new(10.0, 100.0, 50.0, 20.0);
        assert_eq!(hovered_frame(css, 0.0, 40.0), css, "not yet reached");
        assert_eq!(hovered_frame(css, 0.0, 100.0), css, "exactly at the edge");
        assert_eq!(hovered_frame(css, 0.0, 130.0), Rect::new(10.0, 130.0, 50.0, 20.0));
        assert_eq!(hovered_frame(css, 8.0, 120.0), Rect::new(10.0, 128.0, 50.0, 20.0));
    }
}
