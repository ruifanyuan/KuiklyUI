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

//! Port of `expand/components/scroller/KRScrollerView.{h,cpp}`:
//! `KRListView` / `KRScrollView` (`KRScrollerView`, an `ARKUI_NODE_SCROLL`)
//! and `KRScrollContentView` (`KRScrollerContentView`, the stack inside it).
//! Scroll / drag / fling events, the content inset (pull-to-refresh) spring
//! animation, scroll-to with the critically damped spring, the bounce
//! switches, the sync scroll session (`KRInputFirstGate`) and the scroll /
//! content observers.

use std::any::Any;
use std::os::raw::c_void;
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

use kr_core::callback::RenderCallback;
use kr_core::scheduler::input_first_gate::{self, SessionType};
use kr_core::value::{to_string, Arg};
use kr_core::view::{ContentScrollObserver, Point, Rect, ScrollObserver, SuperTouch, View};
use kr_json::Json;
use kr_ffi::bindings::arkui::*;
use kr_ffi::bindings::system::OH_GetSdkApiVersion;
use kr_util::convert_split;

use crate::node::{self, nums, Node};
use crate::view::{c_fn, ViewBase};
use crate::view_hooks::ViewHooks;
use crate::view_util::{
    parse_nested_scroll, scroll_by, scroll_content_offset, scroll_state, set_bounces_enabled,
    set_content_offset, set_margin, set_nested_scroll,
    set_scroll_direction, set_scroll_enabled, set_scroll_paging_enabled, set_show_scroller_indicator,
    set_stack_alignment,
};

const FLING_SPEED_LIMIT_API_LEVEL: i32 = 18;
/// `NODE_SCROLL_FLING_SPEED_LIMIT` (not in the API 18 headers as a name).
const SCROLL_FLING_SPEED_LIMIT_ATTR: ArkUI_NodeAttributeType = 1002019;
/// The built-in "tap the status bar to go back to top" (`NODE_SCROLL_BACK_TO_TOP`), API 15.
const SCROLL_BACK_TO_TOP_API_LEVEL: i32 = 15;
/// A critically damped spring settles to ~0.1% of the initial distance at
/// `t = duration`.
const SPRING_SETTLE_FACTOR: f32 = 9.5;

const PROP_DIRECTION_ROW: &str = "directionRow";
const PROP_PAGING_ENABLED: &str = "pagingEnabled";
const PROP_SCROLL_ENABLED: &str = "scrollEnabled";
const PROP_VERTICAL_BOUNCES: &str = "verticalbounces";
const PROP_HORIZONTAL_BOUNCES: &str = "horizontalbounces";
const PROP_BOUNCES_ENABLE: &str = "bouncesEnable";
const PROP_LIMIT_HEADER_BOUNCES: &str = "limitHeaderBounces";
const PROP_SHOW_SCROLLER_INDICATOR: &str = "showScrollerIndicator";
const PROP_NESTED_SCROLL: &str = "nestedScroll";
const PROP_FLING_ENABLE: &str = "flingEnable";
const PROP_FLING_SPEED_LIMIT: &str = "flingSpeedLimit";
const EVENT_SCROLL: &str = "scroll";
const EVENT_DRAG_BEGIN: &str = "dragBegin";
const EVENT_WILL_DRAG_END: &str = "willDragEnd";
const EVENT_DRAG_END: &str = "dragEnd";
const EVENT_SCROLL_END: &str = "scrollEnd";
const EVENT_SCROLL_TO_TOP: &str = "scrollToTop";
const METHOD_CONTENT_OFFSET: &str = "contentOffset";
const METHOD_CONTENT_INSET: &str = "contentInset";
const METHOD_CONTENT_INSET_WHEN_DRAG_END: &str = "contentInsetWhenEndDrag";
const METHOD_ABORT_CONTENT_OFFSET_ANIMATE: &str = "abortContentOffsetAnimate";
const METHOD_PREPARE_FOR_COMPOSE_REUSE: &str = "prepareForComposeReuse";

/// `KRScrollerContentInset`: `"top start bottom end [animate]"`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContentInset {
    pub animate: bool,
    pub start: f32,
    pub top: f32,
    pub end: f32,
    pub bottom: f32,
}

impl Default for ContentInset {
    fn default() -> Self {
        ContentInset { animate: false, start: 0.0, top: 0.0, end: 0.0, bottom: 0.0 }
    }
}

impl ContentInset {
    /// `KRScrollerContentInset(const KRAnyValue &)`.
    pub fn parse(value: &str) -> ContentInset {
        let parts = convert_split(value, " ");
        let f = |i: usize| parts.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        ContentInset {
            top: f(0),
            start: f(1),
            bottom: f(2),
            end: f(3),
            animate: parts.get(4).is_some_and(|v| v == "1" || v == "true"),
        }
    }
}

/// x(t) = target + (x0 + (v0 + w * x0) * t) * e^(-w * t), x0 = start - target
pub fn critically_damped_spring_position(start: f32, target: f32, velocity: f32, omega: f32, t_sec: f32) -> f32 {
    let x0 = start - target;
    target + (x0 + (velocity + omega * x0) * t_sec) * (-omega * t_sec).exp()
}

/// Moving towards the target faster than `w * |x0|` overshoots; moving away
/// bounces past the start.
pub fn clamp_spring_velocity(start: f32, target: f32, velocity: f32, omega: f32) -> f32 {
    let x0 = start - target;
    if x0 == 0.0 || velocity * x0 >= 0.0 {
        return 0.0;
    }
    let max_speed = omega * x0.abs();
    if velocity.abs() > max_speed {
        -omega * x0
    } else {
        velocity
    }
}

/// `isBouncesEnableProp`.
fn is_bounces_enable_prop(key: &str) -> bool {
    matches!(key, PROP_VERTICAL_BOUNCES | PROP_HORIZONTAL_BOUNCES | PROP_BOUNCES_ENABLE)
}

fn fling_speed_limit_api_available() -> bool {
    // SAFETY: plain SDK version query.
    (unsafe { OH_GetSdkApiVersion() }) >= FLING_SPEED_LIMIT_API_LEVEL
}

fn scroll_back_to_top_api_available() -> bool {
    // SAFETY: plain SDK version query.
    (unsafe { OH_GetSdkApiVersion() }) >= SCROLL_BACK_TO_TOP_API_LEVEL
}

fn now_ms() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

fn now_us() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as i64
}

fn to_f32(arg: Arg<'_>, default: f32) -> f32 {
    arg.map(|v| v.to_double(default as f64) as f32).unwrap_or(default)
}

// ---- KRScrollerContentView ----

#[derive(Default)]
struct ContentState {
    observers: Vec<Arc<dyn ContentScrollObserver>>,
    handling_set_view_frame: bool,
}

/// `KRScrollerContentView`: the stack that holds the scroll content. Its
/// frame is set by the business (`CustomSetViewFrame`), translated to the
/// node size.
pub struct KRScrollerContentView {
    base: ViewBase,
    state: Mutex<ContentState>,
}

unsafe impl Send for KRScrollerContentView {}
unsafe impl Sync for KRScrollerContentView {}

impl Default for KRScrollerContentView {
    fn default() -> Self {
        Self::new()
    }
}

impl KRScrollerContentView {
    pub fn new() -> KRScrollerContentView {
        KRScrollerContentView { base: ViewBase::new(), state: Mutex::new(ContentState::default()) }
    }

    /// Builds a `KRScrollerContentView` wired to its `Arc`.
    pub fn create() -> Arc<KRScrollerContentView> {
        let view = Arc::new(KRScrollerContentView::new());
        view.base.bind(Arc::downgrade(&view) as Weak<dyn View>, Arc::downgrade(&view) as Weak<dyn ViewHooks>);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRScrollerContentView>`.
    pub fn of(view: &dyn View) -> Option<&KRScrollerContentView> {
        (view as &dyn Any).downcast_ref::<KRScrollerContentView>()
    }

    pub fn add_content_scroll_observer(&self, observer: Arc<dyn ContentScrollObserver>) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).observers.push(observer);
    }

    pub fn remove_content_scroll_observer(&self, observer: &Arc<dyn ContentScrollObserver>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.observers.retain(|o| !Arc::ptr_eq(o, observer));
    }

    fn with_observers(&self, f: impl Fn(&dyn ContentScrollObserver)) {
        let observers = self.state.lock().unwrap_or_else(|p| p.into_inner()).observers.clone();
        for observer in observers {
            f(observer.as_ref());
        }
    }
}

impl ViewHooks for KRScrollerContentView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `CreateNode`: a stack.
    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_STACK)
    }

    fn did_init(&self) {
        self.base.register_event(ArkUI_NodeEventType_NODE_EVENT_ON_AREA_CHANGE);
    }

    /// `CustomSetViewFrame`.
    fn custom_set_view_frame(&self) -> bool {
        true
    }

    /// `SetRenderViewFrame`: the frame becomes the node size.
    fn set_render_view_frame(&self, frame: &Rect) {
        crate::view_util::update_node_size(self.base.node(), frame.width, frame.height);
        self.state.lock().unwrap_or_else(|p| p.into_inner()).handling_set_view_frame = true;
    }

    fn did_insert_sub_render_view(&self, _child: &dyn View, _index: i32) {
        self.with_observers(|o| o.content_view_did_insert_subview());
    }

    fn did_move_to_parent_view(&self) {
        self.with_observers(|o| o.content_view_did_move_to_parent_view());
    }

    fn will_remove_from_parent_view(&self) {
        self.with_observers(|o| o.content_view_will_remove_from_parent_view());
    }

    /// `OnEvent`: the area change that follows a frame set delivers the
    /// pending scroll event.
    fn on_event(&self, _event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type != ArkUI_NodeEventType_NODE_EVENT_ON_AREA_CHANGE {
            return;
        }
        let pending = std::mem::replace(
            &mut self.state.lock().unwrap_or_else(|p| p.into_inner()).handling_set_view_frame,
            false,
        );
        if !pending {
            return;
        }
        let parent = self.base.parent_view();
        if let Some(parent) = parent.as_deref().and_then(KRScrollerView::of) {
            parent.try_apply_pending_fire_on_scroll();
        }
    }
}

impl View for KRScrollerContentView {
    fn set_root_view(&self, root: kr_core::host::RootPtr, instance_id: &str) {
        self.base.set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base.set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base.view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base.set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base.view_tag()
    }
    fn instance_id(&self) -> String {
        self.base.instance_id()
    }
    fn to_init(&self) {
        self.base.to_init();
    }
    fn to_destroy(&self) {
        self.base.to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base.to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base.to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base.to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base.can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base.hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        self.base.set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base.call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base.hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base.node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(&self.base)
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base.parent_view()
    }
    /// `AddContentScrollObserver`.
    fn add_content_scroll_observer(&self, observer: Arc<dyn ContentScrollObserver>) -> bool {
        KRScrollerContentView::add_content_scroll_observer(self, observer);
        true
    }
    fn remove_content_scroll_observer(&self, observer: &Arc<dyn ContentScrollObserver>) {
        KRScrollerContentView::remove_content_scroll_observer(self, observer);
    }
}

// ---- KRScrollerView ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum ScrollPhase {
    Idle,
    Scroll,
    Fling,
}

impl ScrollPhase {
    fn from_i32(v: i32) -> ScrollPhase {
        if v == ArkUI_ScrollState_ARKUI_SCROLL_STATE_SCROLL as i32 {
            ScrollPhase::Scroll
        } else if v == ArkUI_ScrollState_ARKUI_SCROLL_STATE_FLING as i32 {
            ScrollPhase::Fling
        } else {
            ScrollPhase::Idle
        }
    }
}

#[derive(Clone)]
struct SpringAnim {
    animator: ArkUI_AnimatorHandle,
    option: *mut ArkUI_AnimatorOption,
    user_data: *mut c_void,
    running: bool,
    generation: u32,
    start_us: i64,
    duration_ms: i32,
    omega: f32,
    start_x: f32,
    start_y: f32,
    target_x: f32,
    target_y: f32,
    velocity_x: f32,
    velocity_y: f32,
    /// Set while the spring drives the content inset (pull-to-refresh).
    content_inset: Option<ContentInset>,
    start_inset: ContentInset,
}

impl Default for SpringAnim {
    fn default() -> Self {
        SpringAnim {
            animator: ptr::null_mut(),
            option: ptr::null_mut(),
            user_data: ptr::null_mut(),
            running: false,
            generation: 0,
            start_us: 0,
            duration_ms: 0,
            omega: 0.0,
            start_x: 0.0,
            start_y: 0.0,
            target_x: 0.0,
            target_y: 0.0,
            velocity_x: 0.0,
            velocity_y: 0.0,
            content_inset: None,
            start_inset: ContentInset::default(),
        }
    }
}

struct ScrollerState {
    on_scroll: Option<RenderCallback>,
    on_drag_begin: Option<RenderCallback>,
    on_drag_end: Option<RenderCallback>,
    on_scroll_end: Option<RenderCallback>,
    on_will_drag_end: Option<RenderCallback>,
    on_scroll_to_top: Option<RenderCallback>,
    /// Whether `scroll` is registered as a sync event and whether this
    /// scroll already told `KRInputFirstGate`.
    scroll_sync: bool,
    scroll_session_active: bool,
    content_view: Option<Weak<dyn View>>,
    bounces_enabled: bool,
    limit_header_bounces: bool,
    current_bounces_enabled: bool,
    is_dragging: bool,
    is_set_frame: bool,
    is_need_set_content_offset: bool,
    first_offset_x: f32,
    first_offset_y: f32,
    first_animate: bool,
    first_duration: i32,
    first_curve: i32,
    first_damping: f32,
    current_scroll_state: ScrollPhase,
    content_inset_when_drag_end: Option<ContentInset>,
    current_content_inset: ContentInset,
    scroll_observers: Vec<Arc<dyn ScrollObserver>>,
    last_scroll_time: i64,
    last_scroll_x: f32,
    last_scroll_y: f32,
    velocity_x: f32,
    velocity_y: f32,
    /// Time of the last effective movement, for the stale velocity check.
    last_move_time: i64,
    weak_super_touch_handler: Option<Arc<dyn SuperTouch>>,
    is_fling_enabled: bool,
    last_fired_scroll_x: f32,
    last_fired_scroll_y: f32,
    direction_row: bool,
    spring: SpringAnim,
}

impl Default for ScrollerState {
    fn default() -> Self {
        ScrollerState {
            on_scroll: None,
            on_drag_begin: None,
            on_drag_end: None,
            on_scroll_end: None,
            on_will_drag_end: None,
            on_scroll_to_top: None,
            scroll_sync: false,
            scroll_session_active: false,
            content_view: None,
            bounces_enabled: true,
            limit_header_bounces: false,
            current_bounces_enabled: false,
            is_dragging: false,
            is_set_frame: false,
            is_need_set_content_offset: false,
            first_offset_x: 0.0,
            first_offset_y: 0.0,
            first_animate: false,
            first_duration: 0,
            first_curve: 0,
            first_damping: 0.0,
            current_scroll_state: ScrollPhase::Idle,
            content_inset_when_drag_end: None,
            current_content_inset: ContentInset::default(),
            scroll_observers: Vec::new(),
            last_scroll_time: 0,
            last_scroll_x: 0.0,
            last_scroll_y: 0.0,
            velocity_x: 0.0,
            velocity_y: 0.0,
            last_move_time: 0,
            weak_super_touch_handler: None,
            is_fling_enabled: true,
            last_fired_scroll_x: 0.0,
            last_fired_scroll_y: 0.0,
            direction_row: false,
            spring: SpringAnim::default(),
        }
    }
}

/// `KRScrollerView`: `KRListView` / `KRScrollView`.
pub struct KRScrollerView {
    base: ViewBase,
    state: Mutex<ScrollerState>,
}

unsafe impl Send for KRScrollerView {}
unsafe impl Sync for KRScrollerView {}

impl Default for KRScrollerView {
    fn default() -> Self {
        Self::new()
    }
}

/// User data of the spring animator callbacks: the view and the generation
/// the callbacks belong to.
struct SpringUserData {
    view: Weak<dyn View>,
    generation: u32,
}

unsafe extern "C-unwind" fn on_spring_frame(event: *mut ArkUI_AnimatorOnFrameEvent) {
    // SAFETY: the user data box lives while the option lives.
    let data = unsafe { OH_ArkUI_AnimatorOnFrameEvent_GetUserData(event) } as *const SpringUserData;
    if data.is_null() {
        return;
    }
    // SAFETY: as above.
    let (view, generation) = unsafe { ((*data).view.clone(), (*data).generation) };
    if let Some(view) = view.upgrade() {
        if let Some(scroller) = KRScrollerView::of(view.as_ref()) {
            KRScrollerView::on_spring_scroll_animation_frame(scroller, generation);
        }
    }
}

unsafe extern "C-unwind" fn on_spring_finish(event: *mut ArkUI_AnimatorEvent) {
    // SAFETY: the user data box lives while the option lives.
    let data = unsafe { OH_ArkUI_AnimatorEvent_GetUserData(event) } as *const SpringUserData;
    if data.is_null() {
        return;
    }
    // SAFETY: as above.
    let (view, generation) = unsafe { ((*data).view.clone(), (*data).generation) };
    if let Some(view) = view.upgrade() {
        if let Some(scroller) = KRScrollerView::of(view.as_ref()) {
            KRScrollerView::on_spring_scroll_animation_end(scroller, generation);
        }
    }
}

impl KRScrollerView {
    pub fn new() -> KRScrollerView {
        KRScrollerView { base: ViewBase::new(), state: Mutex::new(ScrollerState::default()) }
    }

    /// Builds a `KRScrollerView` wired to its `Arc`.
    pub fn create() -> Arc<KRScrollerView> {
        let view = Arc::new(KRScrollerView::new());
        view.base.bind(Arc::downgrade(&view) as Weak<dyn View>, Arc::downgrade(&view) as Weak<dyn ViewHooks>);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRScrollerView>`.
    pub fn of(view: &dyn View) -> Option<&KRScrollerView> {
        (view as &dyn Any).downcast_ref::<KRScrollerView>()
    }

    /// `AddScrollObserver`.
    pub fn add_scroll_observer(&self, observer: Arc<dyn ScrollObserver>) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).scroll_observers.push(observer);
    }

    /// `RemoveScrollObserver`.
    pub fn remove_scroll_observer(&self, observer: &Arc<dyn ScrollObserver>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.scroll_observers.retain(|o| !Arc::ptr_eq(o, observer));
    }

    /// `GetContentOffset` (native, px).
    pub fn content_offset(&self) -> Point {
        let (x, y) = scroll_content_offset(self.base.node());
        Point::new(x, y)
    }

    fn content_view_frame(&self, state: &ScrollerState) -> Option<Rect> {
        state
            .content_view
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|view| ViewBase::of(view.as_ref()).map(|b| b.frame()).unwrap_or_default())
    }

    /// `GetScrollEventContentOffset`: native offset minus the current inset.
    fn scroll_event_content_offset(&self, state: &ScrollerState) -> Point {
        let p = self.content_offset();
        Point::new(p.x - state.current_content_inset.start, p.y - state.current_content_inset.top)
    }

    /// `ToNativeContentOffset`.
    fn to_native_content_offset(&self, state: &ScrollerState, point: Point) -> Point {
        Point::new(point.x + state.current_content_inset.start, point.y + state.current_content_inset.top)
    }

    /// `GetCommonScrollParams`.
    fn common_scroll_params(&self, state: &ScrollerState) -> Json {
        let mut map = Json::object();
        let point = self.scroll_event_content_offset(state);
        map.object_put("offsetX", &Json::float(point.x));
        map.object_put("offsetY", &Json::float(point.y));
        let frame = self.base.frame();
        map.object_put("viewWidth", &Json::float(frame.width));
        map.object_put("viewHeight", &Json::float(frame.height));
        if let Some(content) = self.content_view_frame(state) {
            map.object_put("contentWidth", &Json::float(content.width));
            map.object_put("contentHeight", &Json::float(content.height));
        }
        map.object_put("isDragging", &Json::int(state.is_dragging as i64));

        // Effective velocity: stale after 150 ms without movement, and
        // below 100 px/s it is noise.
        const VELOCITY_DECAY_THRESHOLD_MS: i64 = 150;
        const MIN_VELOCITY_THRESHOLD: f32 = 100.0;
        let stale = now_ms() - state.last_move_time > VELOCITY_DECAY_THRESHOLD_MS;
        let mut vx = if stale { 0.0 } else { state.velocity_x };
        let mut vy = if stale { 0.0 } else { state.velocity_y };
        if vx.abs() < MIN_VELOCITY_THRESHOLD {
            vx = 0.0;
        }
        if vy.abs() < MIN_VELOCITY_THRESHOLD {
            vy = 0.0;
        }
        map.object_put("velocityX", &Json::float(vx));
        map.object_put("velocityY", &Json::float(vy));
        map
    }

    fn fire(&self, slot: &Option<RenderCallback>, params: &Json) {
        if let Some(callback) = slot {
            callback(params.clone());
        }
    }

    /// `FireOnScrollEvent`.
    fn fire_on_scroll_event(&self) {
        let (point, observers, wants_callback) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let point = self.scroll_event_content_offset(&state);
            if point.x == state.last_fired_scroll_x && point.y == state.last_fired_scroll_y {
                return;
            }
            state.last_fired_scroll_x = point.x;
            state.last_fired_scroll_y = point.y;
            (point, state.scroll_observers.clone(), state.on_scroll.is_some())
        };
        // Observers may (un)register themselves: no lock while dispatching.
        for observer in observers {
            observer.on_did_scroll(point.x, point.y);
        }
        if wants_callback {
            let params = self.common_scroll_params(&self.state.lock().unwrap_or_else(|p| p.into_inner()));
            let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll.clone();
            if let Some(callback) = callback {
                callback(params);
            }
        }
    }

    /// `TryApplyPendingFireOnScroll`.
    pub fn try_apply_pending_fire_on_scroll(&self) {
        self.fire_on_scroll_event();
    }

    /// `FireBeginDragEvent`: a new drag continues the running spring's
    /// scroll session.
    fn fire_begin_drag_event(&self) {
        self.cancel_spring_scroll_animation(false);
        let params = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.on_drag_begin.is_none() {
                return;
            }
            self.common_scroll_params(&state)
        };
        let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).on_drag_begin.clone();
        self.fire(&callback, &params);
    }

    fn fire_simple(&self, which: usize) {
        let callback = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match which {
                0 => state.on_will_drag_end.clone(),
                1 => state.on_drag_end.clone(),
                _ => state.on_scroll_end.clone(),
            }
        };
        if callback.is_none() {
            return;
        }
        let params = self.common_scroll_params(&self.state.lock().unwrap_or_else(|p| p.into_inner()));
        self.fire(&callback, &params);
    }

    /// `FireWillDragEndEvent`.
    fn fire_will_drag_end_event(&self) {
        self.fire_simple(0);
    }

    /// `FireEndDragEvent`.
    fn fire_end_drag_event(&self) {
        self.fire_simple(1);
    }

    /// `FireEndScrollEvent`.
    fn fire_end_scroll_event(&self) {
        self.fire_simple(2);
    }

    /// `DisableSystemBackToTopIfNeed`: the framework implements the
    /// status-bar tap itself (`OnStatusBarClicked`).
    fn disable_system_back_to_top_if_need(&self) {
        let node = self.base.node();
        if node.is_null() || !scroll_back_to_top_api_available() {
            return;
        }
        node::set_attribute(
            node,
            ArkUI_NodeAttributeType_NODE_SCROLL_BACK_TO_TOP,
            &nums(&[node::num_i(0)]),
        );
    }

    /// `ScrollToTopByFramework`.
    fn scroll_to_top_by_framework(&self) {
        if self.base.node().is_null() {
            return;
        }
        let (x, y) = scroll_content_offset(self.base.node());
        if x.abs() < 0.5 && y.abs() < 0.5 {
            return;
        }
        set_content_offset(self.base.node(), 0.0, 0.0, true, 0, 0, 0.0);
    }

    /// `SetNestedScroll`.
    fn set_nested_scroll(&self, value: Arg<'_>) -> bool {
        let json = to_string(value);
        let Ok(obj) = Json::parse(&json) else { return true };
        let forward = obj.as_ref().get("forward").map(|v| v.to_string_lossy()).unwrap_or_default();
        let backward = obj.as_ref().get("backward").map(|v| v.to_string_lossy()).unwrap_or_default();
        set_nested_scroll(self.base.node(), parse_nested_scroll(&forward), parse_nested_scroll(&backward));
        true
    }

    /// `SetContentOffset` (`"x y animate [duration damping velocity curve]"`).
    fn set_content_offset(&self, value: Arg<'_>) {
        let text = to_string(value);
        let parts = convert_split(&text, " ");
        let f = |i: usize| parts.get(i).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let i = |i: usize| parts.get(i).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let offset_x = f(0);
        let offset_y = f(1);
        let animate = parts.get(2).is_some_and(|v| v == "1" || v == "true");
        let duration = if parts.len() > 3 { i(3) } else { 0 };
        let damping = if parts.len() > 4 { f(4) } else { 0.0 };
        let velocity = if parts.len() > 5 { f(5) } else { 0.0 };
        let curve = if parts.len() > 6 { i(6) } else { 0 };
        let start_spring = animate && duration > 0 && damping >= 1.0 && curve == 0;

        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.is_set_frame {
            // Not laid out yet: this scroll does not continue a spring
            // scroll, so cancelling it is the end of the scroll.
            drop(state);
            self.cancel_spring_scroll_animation(true);
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.first_offset_x = offset_x;
            state.first_offset_y = offset_y;
            state.first_animate = animate;
            state.first_duration = duration;
            state.first_curve = curve;
            state.first_damping = damping;
            state.is_need_set_content_offset = true;
            return;
        }
        // A new spring scroll continues the previous scroll session;
        // otherwise the cancel ends it.
        drop(state);
        self.cancel_spring_scroll_animation(!start_spring);
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Freeze the current inset, then convert the visual target.
        let offset = self.to_native_content_offset(&state, Point::new(offset_x, offset_y));
        if start_spring {
            let (velocity_x, velocity_y) =
                if state.direction_row { (velocity, 0.0) } else { (0.0, velocity) };
            drop(state);
            if self.start_spring_scroll_animation(offset.x, offset.y, duration, velocity_x, velocity_y, None) {
                return;
            }
        } else {
            drop(state);
        }
        set_content_offset(self.base.node(), offset.x, offset.y, animate, duration, curve, damping);
    }

    /// `StartSpringScrollAnimation`.
    fn start_spring_scroll_animation(
        &self,
        target_x: f32,
        target_y: f32,
        duration_ms: i32,
        velocity_x: f32,
        velocity_y: f32,
        content_inset: Option<ContentInset>,
    ) -> bool {
        let Some(root) = self.base.root() else { return false };
        let Some(create_animator) = node::animate_api().createAnimator else { return false };
        self.dispose_spring_scroll_animator();

        let generation = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let (mut x, mut y) = scroll_content_offset(self.base.node());
            if let Some(inset) = content_inset {
                state.spring.content_inset = Some(inset);
                state.spring.start_inset = state.current_content_inset;
                x = state.spring.start_inset.start;
                y = state.spring.start_inset.top;
            }
            let omega = SPRING_SETTLE_FACTOR * 1000.0 / duration_ms as f32;
            state.spring.omega = omega;
            state.spring.duration_ms = duration_ms;
            state.spring.start_x = x;
            state.spring.start_y = y;
            state.spring.target_x = target_x;
            state.spring.target_y = target_y;
            state.spring.velocity_x = clamp_spring_velocity(x, target_x, velocity_x, omega);
            state.spring.velocity_y = clamp_spring_velocity(y, target_y, velocity_y, omega);
            state.spring.generation = state.spring.generation.wrapping_add(1);
            state.spring.generation
        };

        let self_weak: Weak<dyn View> = self.base.self_weak().unwrap_or_else(|| Weak::<KRScrollerView>::new() as Weak<dyn View>);
        let user_data = Box::into_raw(Box::new(SpringUserData { view: self_weak, generation })) as *mut c_void;
        self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.user_data = user_data;

        // SAFETY: the option and its callbacks are created here and disposed
        // with the animator.
        let option = unsafe {
            let option = OH_ArkUI_AnimatorOption_Create(0);
            OH_ArkUI_AnimatorOption_SetDuration(option, duration_ms);
            OH_ArkUI_AnimatorOption_SetIterations(option, 1);
            OH_ArkUI_AnimatorOption_SetBegin(option, 0.0);
            OH_ArkUI_AnimatorOption_SetEnd(option, 1.0);
            OH_ArkUI_AnimatorOption_RegisterOnFrameCallback(option, user_data, Some(c_fn(on_spring_frame)));
            OH_ArkUI_AnimatorOption_RegisterOnFinishCallback(option, user_data, Some(c_fn(on_spring_finish)));
            option
        };
        // SAFETY: the UI context handle is live.
        let animator = unsafe { create_animator(root.ui_context_handle() as *mut ArkUI_Context, option) };
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.spring.option = option;
            state.spring.animator = animator;
        }
        if animator.is_null() {
            self.dispose_spring_scroll_animator();
            return false;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.spring.running = true;
            state.spring.start_us = now_us();
        }
        // SAFETY: the animator was just created.
        unsafe { OH_ArkUI_Animator_Play(animator) };
        // A spring scrollTo makes `OnScrollStop` return early; the sync
        // scroll session lasts until `OnSpringScrollAnimationEnd`.
        self.on_scroll_start();
        true
    }

    /// `OnSpringScrollAnimationFrame`.
    fn on_spring_scroll_animation_frame(&self, generation: u32) {
        let (spring, inset, start_inset, running) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.spring.clone(), state.spring.content_inset, state.spring.start_inset, state.spring.running)
        };
        if !running || generation != spring.generation {
            return;
        }
        let t_sec = (now_us() - spring.start_us).min(spring.duration_ms as i64 * 1000) as f32 / 1e6;
        let x = critically_damped_spring_position(spring.start_x, spring.target_x, spring.velocity_x, spring.omega, t_sec);
        let y = critically_damped_spring_position(spring.start_y, spring.target_y, spring.velocity_y, spring.omega, t_sec);
        if let Some(inset) = inset {
            let end = critically_damped_spring_position(start_inset.end, inset.end, 0.0, spring.omega, t_sec);
            let bottom = critically_damped_spring_position(start_inset.bottom, inset.bottom, 0.0, spring.omega, t_sec);
            self.set_content_inset_margin(x, y, end, bottom);
            self.fire_on_scroll_event();
        } else {
            set_content_offset(self.base.node(), x, y, false, 0, 0, 0.0);
        }
    }

    /// `OnSpringScrollAnimationEnd`.
    fn on_spring_scroll_animation_end(&self, generation: u32) {
        let spring = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.spring.running || generation != state.spring.generation {
                return;
            }
            state.spring.running = false;
            state.spring.clone()
        };
        if let Some(inset) = spring.content_inset {
            self.set_content_inset_margin(inset.start, inset.top, inset.end, inset.bottom);
            self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.content_inset = None;
            self.fire_on_scroll_event();
        } else {
            set_content_offset(self.base.node(), spring.target_x, spring.target_y, false, 0, 0, 0.0);
        }
        self.state.lock().unwrap_or_else(|p| p.into_inner()).current_scroll_state = ScrollPhase::Idle;
        self.end_scroll_session();
        self.fire_end_scroll_event();
        let handler = self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler.clone();
        if let Some(handler) = handler {
            handler.clear_native_touch_consumer(self as *const KRScrollerView as usize);
        }
    }

    /// `CancelSpringScrollAnimation`.
    fn cancel_spring_scroll_animation(&self, end_session: bool) {
        let animator = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.spring.running {
                return;
            }
            state.spring.running = false;
            state.spring.generation = state.spring.generation.wrapping_add(1);
            state.spring.content_inset = None;
            state.spring.animator
        };
        if !animator.is_null() {
            // SAFETY: the animator was created by `start_spring_scroll_animation`.
            unsafe { OH_ArkUI_Animator_Cancel(animator) };
        }
        if end_session {
            self.end_scroll_session();
        }
    }

    /// `DisposeSpringScrollAnimator`: `StartSpringScrollAnimation` calls it
    /// to swap the animator while the scroll continues, so it never ends the
    /// scroll session.
    fn dispose_spring_scroll_animator(&self) {
        let (animator, option, user_data) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.spring.running = false;
            state.spring.generation = state.spring.generation.wrapping_add(1);
            state.spring.content_inset = None;
            let animator = std::mem::replace(&mut state.spring.animator, ptr::null_mut());
            let option = std::mem::replace(&mut state.spring.option, ptr::null_mut());
            let user_data = std::mem::replace(&mut state.spring.user_data, ptr::null_mut());
            (animator, option, user_data)
        };
        if !animator.is_null() {
            // SAFETY: the animator was created by `start_spring_scroll_animation`.
            unsafe { OH_ArkUI_Animator_Cancel(animator) };
            if let Some(dispose) = node::animate_api().disposeAnimator {
                // SAFETY: as above.
                unsafe { dispose(animator) };
            }
        }
        if !option.is_null() {
            // SAFETY: the option was created with the animator.
            unsafe { OH_ArkUI_AnimatorOption_Dispose(option) };
        }
        if !user_data.is_null() {
            // SAFETY: the box was created in `start_spring_scroll_animation`.
            drop(unsafe { Box::from_raw(user_data as *mut SpringUserData) });
        }
    }

    /// `SetContentInset(const KRAnyValue &)`.
    fn set_content_inset_value(&self, value: Arg<'_>) {
        let inset = ContentInset::parse(&to_string(value));
        self.set_content_inset(inset);
    }

    /// `SetContentInsetWhenDragEnd`.
    fn set_content_inset_when_drag_end(&self, value: Arg<'_>) {
        let has_content = self.state.lock().unwrap_or_else(|p| p.into_inner()).content_view.is_some();
        if !has_content {
            return;
        }
        let inset = ContentInset::parse(&to_string(value));
        self.state.lock().unwrap_or_else(|p| p.into_inner()).content_inset_when_drag_end = Some(inset);
    }

    /// `SetContentInsetMargin`: the inset is the content container's margin.
    fn set_content_inset_margin(&self, start: f32, top: f32, end: f32, bottom: f32) {
        let node = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.current_content_inset.start = start;
            state.current_content_inset.top = top;
            state.current_content_inset.end = end;
            state.current_content_inset.bottom = bottom;
            state
                .content_view
                .as_ref()
                .and_then(Weak::upgrade)
                .and_then(|v| ViewBase::of(v.as_ref()).map(|b| b.node()))
        };
        if let Some(node) = node {
            set_margin(node, start, top, end, bottom);
        }
    }

    /// `MaxContentOffsetInContentInset`: the native offset starts at 0 and
    /// the trailing range includes both margins.
    fn max_content_offset_in_content_inset(
        &self,
        state: &ScrollerState,
        inset: &ContentInset,
    ) -> Point {
        let Some(content_frame) = self.content_view_frame(state) else {
            return Point::default();
        };
        let frame = self.base.frame();
        let current = self.content_offset();
        let (content_size, frame_size, leading, trailing) = if state.direction_row {
            (content_frame.width, frame.width, inset.start, inset.end)
        } else {
            (content_frame.height, frame.height, inset.top, inset.bottom)
        };
        let max_offset = (content_size + leading + trailing - frame_size).max(0.0);
        let offset = if state.direction_row { current.x } else { current.y };
        let target = offset.min(max_offset).max(0.0);
        if target != offset {
            return if state.direction_row { Point::new(target, 0.0) } else { Point::new(0.0, target) };
        }
        current
    }

    /// `SetContentInset(const std::shared_ptr<KRScrollerContentInset> &)`.
    fn set_content_inset(&self, inset: ContentInset) {
        if self.state.lock().unwrap_or_else(|p| p.into_inner()).content_view.is_none() {
            return;
        }
        let (start, top, end, bottom) = (inset.start, inset.top, inset.end, inset.bottom);
        let matches_target = |i: &ContentInset| i.top == top && i.start == start && i.bottom == bottom && i.end == end;
        if !inset.animate {
            if self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.content_inset.is_some() {
                self.cancel_spring_scroll_animation(false);
            }
            self.set_content_inset_margin(start, top, end, bottom);
            return;
        }
        {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.spring.running && state.spring.content_inset.is_some_and(|i| matches_target(&i)) {
                return;
            }
        }
        let (current, offset, target_offset) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.current_content_inset, self.content_offset(), self.max_content_offset_in_content_inset(&state, &inset))
        };
        if matches_target(&current) && offset.x == target_offset.x && offset.y == target_offset.y {
            if self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.content_inset.is_some() {
                self.cancel_spring_scroll_animation(false);
            }
            return;
        }
        self.cancel_spring_scroll_animation(false);
        if offset.x > target_offset.x || offset.y > target_offset.y {
            self.set_content_inset_margin(start, top, end, bottom);
            if !self.start_spring_scroll_animation(target_offset.x, target_offset.y, 400, 0.0, 0.0, None) {
                set_content_offset(self.base.node(), target_offset.x, target_offset.y, true, 0, 0, 0.0);
            }
            return;
        }
        let mut current = current;
        if offset.x < 0.0 || offset.y < 0.0 {
            // Turn the real pull position into a container shift; the native
            // offset goes to 0 so nothing depends on staying out of bounds.
            current.start -= offset.x.min(0.0);
            current.top -= offset.y.min(0.0);
            self.set_content_inset_margin(current.start, current.top, current.end, current.bottom);
            set_content_offset(
                self.base.node(),
                offset.x.max(0.0),
                offset.y.max(0.0),
                false,
                0,
                0,
                0.0,
            );
        }
        if !self.start_spring_scroll_animation(start, top, 400, 0.0, 0.0, Some(inset)) {
            self.set_content_inset_margin(start, top, end, bottom);
        }
    }

    /// `OnScrollFrameBegin`: velocity (EMA smoothed) and the last movement
    /// time.
    fn on_scroll_frame_begin(&self) {
        let current_time = now_ms();
        let (x, y) = scroll_content_offset(self.base.node());
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.last_scroll_time > 0 {
            let dt = current_time - state.last_scroll_time;
            if dt > 0 {
                let instant_vx = (x - state.last_scroll_x) * 1000.0 / dt as f32;
                let instant_vy = (y - state.last_scroll_y) * 1000.0 / dt as f32;
                // EMA smoothing (alpha = 0.3, half-life about 2 frames).
                const EMA_ALPHA: f32 = 0.3;
                state.velocity_x = EMA_ALPHA * instant_vx + (1.0 - EMA_ALPHA) * state.velocity_x;
                state.velocity_y = EMA_ALPHA * instant_vy + (1.0 - EMA_ALPHA) * state.velocity_y;
                const MIN_OFFSET_DELTA: f32 = 0.5;
                if (x - state.last_scroll_x).abs() > MIN_OFFSET_DELTA || (y - state.last_scroll_y).abs() > MIN_OFFSET_DELTA
                {
                    state.last_move_time = current_time;
                }
            }
        }
        state.last_scroll_time = current_time;
        state.last_scroll_x = x;
        state.last_scroll_y = y;
    }

    /// `OnScrollStop`.
    fn on_scroll_stop(&self) {
        if self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.running {
            // Every spring frame is a non-animated scrollTo which may
            // report a stop.
            return;
        }
        self.end_scroll_session();
        let dragging = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.current_scroll_state = ScrollPhase::Idle;
            state.is_dragging
        };
        if dragging {
            self.on_will_drag_end();
        }
        self.fire_end_scroll_event();
        let handler = self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler.clone();
        if let Some(handler) = handler {
            handler.clear_native_touch_consumer(self as *const KRScrollerView as usize);
        }
    }

    /// `OnWillScroll`.
    fn on_will_scroll(&self, event: *mut ArkUI_NodeEvent) {
        self.adjust_header_bounces_enable_when_will_scroll();
        let new_state = ScrollPhase::from_i32(scroll_state(event, 2));
        let (current, spring_running) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.current_scroll_state, state.spring.running)
        };
        if new_state == current {
            return;
        }
        if spring_running {
            const SCROLL_SOURCE_DRAG: i32 = 0;
            if scroll_state(event, 3) != SCROLL_SOURCE_DRAG {
                return;
            }
        }
        let is_dragging = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let to_dragging = (current == ScrollPhase::Idle || current == ScrollPhase::Fling)
                && new_state == ScrollPhase::Scroll;
            let from_dragging = state.is_dragging
                && current == ScrollPhase::Scroll
                && (new_state == ScrollPhase::Fling || new_state == ScrollPhase::Idle);
            state.current_scroll_state = new_state;
            if to_dragging {
                state.is_dragging = true;
            }
            (to_dragging, from_dragging)
        };
        if is_dragging.0 {
            self.fire_begin_drag_event();
        } else if is_dragging.1 {
            self.on_will_drag_end();
        }
        let handler = self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler.clone();
        if let Some(handler) = handler {
            handler.set_native_touch_consumer(self as *const KRScrollerView as usize);
        }
    }

    /// `OnWillDragEnd`: stop a disabled fling, notify the release, then
    /// apply the drag-end inset (so a sync scroll is not read as a drag).
    fn on_will_drag_end(&self) {
        let fling_enabled = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.is_dragging = false;
            state.is_fling_enabled
        };
        if !fling_enabled {
            // scrollBy with 0 velocity stops the fling.
            scroll_by(self.base.node(), 0.0, 0.0);
        }
        self.fire_will_drag_end_event();
        self.fire_end_drag_event();
        self.apply_content_inset_when_drag_end();
    }

    /// `OnScrollStart`: with a sync `scroll`, the input gate learns about
    /// the scroll when ArkUI starts it.
    fn on_scroll_start(&self) {
        let start = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.scroll_sync && state.on_scroll.is_some() && !state.scroll_session_active {
                state.scroll_session_active = true;
                true
            } else {
                false
            }
        };
        if start {
            input_first_gate::gate().begin_session(self as *const KRScrollerView as *const c_void, SessionType::Scroll);
        }
    }

    /// `EndScrollSession`.
    fn end_scroll_session(&self) {
        let active = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut state.scroll_session_active, false)
        };
        if active {
            input_first_gate::gate().end_session(self as *const KRScrollerView as *const c_void, SessionType::Scroll);
        }
    }

    /// `OnScrollReachStart`.
    fn on_scroll_reach_start(&self) {
        let limit = self.state.lock().unwrap_or_else(|p| p.into_inner()).limit_header_bounces;
        if !limit {
            return;
        }
        self.inner_set_bounces_enable(false);
    }

    /// `InnerSetBouncesEnable`.
    fn inner_set_bounces_enable(&self, enable: bool) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.current_bounces_enabled == enable {
                false
            } else {
                state.current_bounces_enabled = enable;
                true
            }
        };
        if changed {
            set_bounces_enabled(self.base.node(), enable);
        }
    }

    /// `AdjustHeaderBouncesEnableWhenWillScroll`.
    fn adjust_header_bounces_enable_when_will_scroll(&self) {
        if !self.state.lock().unwrap_or_else(|p| p.into_inner()).limit_header_bounces {
            return;
        }
        let (_, y) = scroll_content_offset(self.base.node());
        self.inner_set_bounces_enable(y > 0.0);
    }

    /// `ApplyContentInsetWhenDragEnd`.
    fn apply_content_inset_when_drag_end(&self) {
        let inset = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.content_view.is_none() {
                return;
            }
            state.content_inset_when_drag_end
        };
        let Some(mut inset) = inset else { return };
        inset.animate = true;
        self.set_content_inset(inset);
    }

    /// `SetFlingEnable`.
    fn set_fling_enable(&self, enable: bool) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).is_fling_enabled = enable;
        true
    }

    /// `SetFlingSpeedLimit`.
    fn set_fling_speed_limit(&self, value: Arg<'_>) -> bool {
        if !fling_speed_limit_api_available() {
            return true;
        }
        let speed = to_f32(value, 0.0);
        let node = self.base.node();
        if speed <= 0.0 {
            node::reset_attribute(node, SCROLL_FLING_SPEED_LIMIT_ATTR);
        } else {
            node::set_attribute(node, SCROLL_FLING_SPEED_LIMIT_ATTR, &nums(&[node::num(speed)]));
        }
        true
    }

    /// `PrepareForComposeReuse`: clear the transient native state for the
    /// Compose DSL reuse (not the native reuse pool).
    fn prepare_for_compose_reuse(&self) {
        self.cancel_spring_scroll_animation(true);
        // A cancelled or finished animation may still hold the placeholder;
        // reuse must clear the actual inset independently.
        let has_content = self.state.lock().unwrap_or_else(|p| p.into_inner()).content_view.is_some();
        if has_content {
            self.set_content_inset_margin(0.0, 0.0, 0.0, 0.0);
        } else {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).current_content_inset = ContentInset::default();
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Reset the dedup cache so a restored offset fires a scroll event.
        state.last_fired_scroll_x = f32::MIN;
        state.last_fired_scroll_y = f32::MIN;
        state.current_scroll_state = ScrollPhase::Idle;
        state.is_dragging = false;
        state.content_inset_when_drag_end = None;
        state.last_scroll_time = 0;
        state.last_scroll_x = 0.0;
        state.last_scroll_y = 0.0;
        state.last_move_time = 0;
        state.velocity_x = 0.0;
        state.velocity_y = 0.0;
    }

    /// `AbortContentOffsetAnimate`.
    fn abort_content_offset_animate(&self) {
        let (dragging, idle) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.is_dragging, state.current_scroll_state == ScrollPhase::Idle)
        };
        // The spring is only cancelled (ending the session) while no finger
        // is down.
        self.cancel_spring_scroll_animation(!dragging);
        // scrollBy(0, 0) cannot stop a gesture; that scroll waits for
        // `OnScrollStop`. Idle without a drag has no `OnScrollStop`.
        if !dragging && idle {
            self.end_scroll_session();
        }
        scroll_by(self.base.node(), 0.0, 0.0);
    }

    /// `SetBouncesEnable`.
    fn set_bounces_enable(&self, value: Arg<'_>) -> bool {
        let enable = value.is_some_and(|v| v.to_bool(false));
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.bounces_enabled = enable;
        drop(state);
        self.inner_set_bounces_enable(enable);
        true
    }
}

impl KRScrollerView {
    /// `OnInterruptGestureEvent` body: collect the recognizer for the super
    /// touch handler and reject the gesture while touch is prevented.
    fn interrupt_gesture(&self, info: *const ArkUI_GestureInterruptInfo) -> i32 {
        let handler = self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler.clone();
        if let Some(handler) = handler {
            // SAFETY: `info` is live for the callback.
            let recognizer = unsafe { recognizer_of(info) };
            handler.collect_gesture_recognizer(recognizer as usize);
            if handler.is_prevent_touch() {
                return ArkUI_GestureInterruptResult_GESTURE_INTERRUPT_RESULT_REJECT as i32;
            }
        }
        crate::view_hooks::GESTURE_INTERRUPT_RESULT_CONTINUE
    }
}

/// `OH_ArkUI_GestureInterruptInfo_GetRecognizer`.
///
/// # Safety
/// `info` is live for the callback.
unsafe fn recognizer_of(info: *const ArkUI_GestureInterruptInfo) -> *mut ArkUI_GestureRecognizer {
    unsafe { OH_ArkUI_GestureInterruptInfo_GetRecognizer(info) }
}

impl ViewHooks for KRScrollerView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `CreateNode`: a scroll node; the content is not centred.
    fn create_node(&self) -> Node {
        let node = node::create_node(ArkUI_NodeType_ARKUI_NODE_SCROLL);
        set_stack_alignment(node, ArkUI_Alignment_ARKUI_ALIGNMENT_TOP_START as i32);
        node
    }

    fn did_init(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.current_scroll_state = ScrollPhase::Idle;
            state.last_scroll_time = 0;
            state.last_scroll_x = 0.0;
            state.last_scroll_y = 0.0;
            state.last_move_time = 0;
            state.velocity_x = 0.0;
            state.velocity_y = 0.0;
        }
        // The built-in back-to-top is off; the framework implements it
        // through the system common event (`OnStatusBarClicked`).
        self.disable_system_back_to_top_if_need();
        let enabled = self.state.lock().unwrap_or_else(|p| p.into_inner()).bounces_enabled;
        self.inner_set_bounces_enable(enabled);
        self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_FRAME_BEGIN);
        self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_START);
        self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_WILL_SCROLL);
        self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_STOP);
    }

    /// `SetRenderViewFrame`: the first frame applies the pending initial
    /// content offset.
    fn set_render_view_frame(&self, _frame: &Rect) {
        let pending = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.is_set_frame {
                false
            } else {
                state.is_set_frame = true;
                std::mem::replace(&mut state.is_need_set_content_offset, false)
            }
        };
        if !pending {
            return;
        }
        let (offset, animate, duration, curve, damping) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let offset =
                self.to_native_content_offset(&state, Point::new(state.first_offset_x, state.first_offset_y));
            (offset, state.first_animate, state.first_duration, state.first_curve, state.first_damping)
        };
        // ArkUI may dispatch the scroll events synchronously: no lock here.
        set_content_offset(
            self.base.node(),
            offset.x,
            offset.y,
            animate,
            duration,
            curve,
            damping,
        );
    }

    /// `SetProp`.
    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let node = self.base.node();
        match key {
            PROP_DIRECTION_ROW => {
                let row = value.is_some_and(|v| v.to_bool(false));
                self.state.lock().unwrap_or_else(|p| p.into_inner()).direction_row = row;
                set_scroll_direction(node, row);
                true
            }
            PROP_PAGING_ENABLED => {
                set_scroll_paging_enabled(node, value.is_some_and(|v| v.to_bool(false)));
                true
            }
            EVENT_SCROLL => {
                self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL);
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll = event;
                true
            }
            PROP_SCROLL_ENABLED => {
                set_scroll_enabled(node, value.is_some_and(|v| v.to_bool(false)));
                true
            }
            k if is_bounces_enable_prop(k) => self.set_bounces_enable(value),
            PROP_SHOW_SCROLLER_INDICATOR => {
                set_show_scroller_indicator(node, value.is_some_and(|v| v.to_bool(false)));
                true
            }
            EVENT_DRAG_BEGIN => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_drag_begin = event;
                true
            }
            EVENT_DRAG_END => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_drag_end = event;
                true
            }
            EVENT_SCROLL_END => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll_end = event;
                true
            }
            EVENT_WILL_DRAG_END => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_will_drag_end = event;
                true
            }
            PROP_LIMIT_HEADER_BOUNCES => {
                let limit = value.is_some_and(|v| v.to_bool(false));
                self.state.lock().unwrap_or_else(|p| p.into_inner()).limit_header_bounces = limit;
                self.base.register_event(ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_EDGE);
                true
            }
            PROP_NESTED_SCROLL => self.set_nested_scroll(value),
            PROP_FLING_ENABLE => self.set_fling_enable(value.is_some_and(|v| v.to_bool(false))),
            PROP_FLING_SPEED_LIMIT => self.set_fling_speed_limit(value),
            EVENT_SCROLL_TO_TOP => {
                // The business took over the status-bar tap; the framework
                // no longer scrolls to top itself.
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll_to_top = event;
                true
            }
            _ => false,
        }
    }

    /// `ResetProp`.
    fn reset_prop(&self, key: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.is_set_frame = false;
        state.is_need_set_content_offset = false;
        state.first_offset_x = 0.0;
        state.first_offset_y = 0.0;
        state.first_animate = false;
        drop(state);
        match key {
            PROP_NESTED_SCROLL => {
                crate::view_util::reset_nested_scroll(self.base.node());
                true
            }
            PROP_FLING_ENABLE => self.set_fling_enable(true),
            PROP_FLING_SPEED_LIMIT => {
                if fling_speed_limit_api_available() {
                    node::reset_attribute(self.base.node(), SCROLL_FLING_SPEED_LIMIT_ATTR);
                }
                true
            }
            EVENT_SCROLL_TO_TOP => {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll_to_top = None;
                true
            }
            _ => false,
        }
    }

    /// `CallMethod`.
    fn call_method(&self, method: &str, params: Arg<'_>, _callback: Option<RenderCallback>) -> bool {
        match method {
            METHOD_CONTENT_OFFSET => self.set_content_offset(params),
            METHOD_CONTENT_INSET => self.set_content_inset_value(params),
            METHOD_CONTENT_INSET_WHEN_DRAG_END => self.set_content_inset_when_drag_end(params),
            METHOD_ABORT_CONTENT_OFFSET_ANIMATE => self.abort_content_offset_animate(),
            METHOD_PREPARE_FOR_COMPOSE_REUSE => self.prepare_for_compose_reuse(),
            _ => return false,
        }
        true
    }

    /// `OnEvent`.
    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL {
            self.fire_on_scroll_event();
        } else if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_FRAME_BEGIN {
            self.on_scroll_frame_begin();
        } else if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_START {
            self.on_scroll_start();
        } else if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_SCROLL_STOP {
            self.on_scroll_stop();
        } else if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_WILL_SCROLL {
            self.on_will_scroll(event);
        } else if event_type == ArkUI_NodeEventType_NODE_SCROLL_EVENT_ON_REACH_START {
            self.on_scroll_reach_start();
        }
    }

    /// `OnDestroy`.
    fn on_destroy(&self) {
        self.end_scroll_session();
        self.dispose_spring_scroll_animator();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.content_view.is_none() {
            return;
        }
        state.content_view = None;
        state.scroll_observers.clear();
    }

    /// `DidInsertSubRenderView`: the first content view is ours.
    fn did_insert_sub_render_view(&self, child: &dyn View, _index: i32) {
        if self.state.lock().unwrap_or_else(|p| p.into_inner()).content_view.is_some() {
            return;
        }
        if KRScrollerContentView::of(child).is_some() {
            if let Some(weak) = ViewBase::of(child).and_then(ViewBase::self_weak) {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).content_view = Some(weak);
            }
        }
    }

    /// `DidMoveToParentView`: retry the back-to-top switch (idempotent) and
    /// bind the nearest super-touch handler.
    fn did_move_to_parent_view(&self) {
        self.disable_system_back_to_top_if_need();
        let mut parent = self.base.parent_view();
        while let Some(view) = parent {
            if let Some(handler) = view.super_touch() {
                self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler = Some(handler);
                if node::interrupter_user_data_fn().is_none() {
                    // Only needed without `OH_ArkUI_GestureInterrupter_GetUserData`.
                    self.base.set_view_tag(self.base.view_tag());
                }
                self.base.register_gesture_interrupter();
                break;
            }
            parent = view.parent_view();
        }
    }

    /// `WillRemoveFromParentView`.
    fn will_remove_from_parent_view(&self) {
        if self.state.lock().unwrap_or_else(|p| p.into_inner()).spring.content_inset.is_some() {
            self.cancel_spring_scroll_animation(false);
        }
        self.end_scroll_session();
        self.state.lock().unwrap_or_else(|p| p.into_inner()).weak_super_touch_handler = None;
    }

    /// `OnInterruptGestureEvent`.
    fn on_interrupt_gesture(&self, info: *const ArkUI_GestureInterruptInfo) -> i32 {
        self.interrupt_gesture(info)
    }
    /// `OnStatusBarClicked`.
    fn on_status_bar_clicked(&self) {
        let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).on_scroll_to_top.clone();
        if let Some(callback) = callback {
            // The business took over: callback only (iOS
            // `scrollViewShouldScrollToTop:` returning NO).
            callback(Json::null());
            return;
        }
        // Restore the system default we switched off.
        self.scroll_to_top_by_framework();
    }

    /// `WillReuse` resets the frame / pending offset bookkeeping the C++
    /// `ResetProp` cleared for every key.
    fn will_reuse(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.is_set_frame = false;
        state.is_need_set_content_offset = false;
        state.first_offset_x = 0.0;
        state.first_offset_y = 0.0;
        state.first_animate = false;
    }

    /// `SetEventSync`.
    fn set_event_sync(&self, event_name: &str, sync: bool) {
        if event_name == EVENT_SCROLL {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).scroll_sync = sync;
        }
    }
}

impl View for KRScrollerView {
    fn set_root_view(&self, root: kr_core::host::RootPtr, instance_id: &str) {
        self.base.set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base.set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base.view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base.set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base.view_tag()
    }
    fn instance_id(&self) -> String {
        self.base.instance_id()
    }
    fn to_init(&self) {
        self.base.to_init();
    }
    fn to_destroy(&self) {
        self.base.to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base.to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base.to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base.to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base.can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base.to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base.hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn kr_core::host::Shadow>>) {
        self.base.set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base.call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base.hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base.node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(&self.base)
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base.parent_view()
    }
    /// `IsScrollView`.
    fn is_scroll_view(&self) -> bool {
        true
    }
    fn add_scroll_observer(&self, observer: Arc<dyn ScrollObserver>) -> bool {
        KRScrollerView::add_scroll_observer(self, observer);
        true
    }
    fn remove_scroll_observer(&self, observer: &Arc<dyn ScrollObserver>) {
        KRScrollerView::remove_scroll_observer(self, observer);
    }
    /// `GetContentOffset` (native, px).
    fn content_offset(&self) -> Option<Point> {
        Some(KRScrollerView::content_offset(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_inset_parses_top_start_bottom_end() {
        let inset = ContentInset::parse("10 20 30 40 1");
        assert_eq!((inset.top, inset.start, inset.bottom, inset.end), (10.0, 20.0, 30.0, 40.0));
        assert!(inset.animate);
        assert!(!ContentInset::parse("1 2 3 4").animate);
        assert_eq!(ContentInset::parse("bad"), ContentInset::default());
    }

    #[test]
    fn spring_settles_at_the_target_without_overshoot() {
        let omega = SPRING_SETTLE_FACTOR * 1000.0 / 400.0;
        let start = 0.0;
        let target = 300.0;
        let mut last = start;
        for step in 1..=40 {
            let t = step as f32 * 0.01;
            let x = critically_damped_spring_position(start, target, 0.0, omega, t);
            assert!(x >= last - 1e-3 && x <= target + 1e-3, "monotonic, no overshoot: {x}");
            last = x;
        }
        assert!((critically_damped_spring_position(start, target, 0.0, omega, 0.4) - target).abs() < 1.0);
    }

    #[test]
    fn spring_velocity_is_clamped_to_avoid_overshoot() {
        // Moving towards the target faster than w * |x0| is clamped.
        assert_eq!(clamp_spring_velocity(0.0, 100.0, 5000.0, 10.0), 1000.0);
        // Slower than the limit keeps the velocity.
        assert_eq!(clamp_spring_velocity(0.0, 100.0, 20.0, 10.0), 20.0);
        // Moving away from the target or already there: no velocity.
        assert_eq!(clamp_spring_velocity(0.0, 100.0, -20.0, 10.0), 0.0);
        assert_eq!(clamp_spring_velocity(100.0, 100.0, 20.0, 10.0), 0.0);
    }

    #[test]
    fn scroll_phases_map_the_arkui_states() {
        assert_eq!(ScrollPhase::from_i32(ArkUI_ScrollState_ARKUI_SCROLL_STATE_SCROLL as i32), ScrollPhase::Scroll);
        assert_eq!(ScrollPhase::from_i32(ArkUI_ScrollState_ARKUI_SCROLL_STATE_FLING as i32), ScrollPhase::Fling);
        assert_eq!(ScrollPhase::from_i32(ArkUI_ScrollState_ARKUI_SCROLL_STATE_IDLE as i32), ScrollPhase::Idle);
        assert_eq!(ScrollPhase::from_i32(42), ScrollPhase::Idle);
    }

    #[test]
    fn bounce_props_cover_both_axes() {
        assert!(is_bounces_enable_prop("verticalbounces"));
        assert!(is_bounces_enable_prop("horizontalbounces"));
        assert!(is_bounces_enable_prop("bouncesEnable"));
        assert!(!is_bounces_enable_prop("bounces"));
    }

    #[test]
    fn inset_offsets_round_trip() {
        let state = ScrollerState::default();
        let with_inset = ScrollerState {
            current_content_inset: ContentInset { start: 5.0, top: 7.0, ..ContentInset::default() },
            ..ScrollerState::default()
        };
        let scroller = KRScrollerView::new();
        let native = scroller.to_native_content_offset(&with_inset, Point::new(10.0, 20.0));
        assert_eq!((native.x, native.y), (15.0, 27.0));
        assert_eq!(scroller.to_native_content_offset(&state, Point::new(1.0, 2.0)), Point::new(1.0, 2.0));
    }
}
