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

//! Port of `expand/events/gesture/*`: gesture recognizers attached to a node
//! (`KRGestureGroupHandler`, `KRGestureEventHandler`) and the capture rules
//! (`KRGestureCaptureRule`) that decide which gestures a view intercepts.

use std::os::raw::c_void;
use std::collections::HashMap;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use kr_ffi::bindings::arkui::*;
use kr_json::Json;

use crate::node::gesture_api;
use kr_core::view::Point;

pub const ACTION_ACCEPT: i32 = ArkUI_GestureEventActionType_GESTURE_EVENT_ACTION_ACCEPT as i32;
pub const ACTION_UPDATE: i32 = ArkUI_GestureEventActionType_GESTURE_EVENT_ACTION_UPDATE as i32;
pub const ACTION_END: i32 = ArkUI_GestureEventActionType_GESTURE_EVENT_ACTION_END as i32;
pub const ACTION_CANCEL: i32 = ArkUI_GestureEventActionType_GESTURE_EVENT_ACTION_CANCEL as i32;

/// Touch actions (`UI_TOUCH_EVENT_ACTION_*`, arkui/ui_input_event.h: the
/// anonymous enum starts at CANCEL, not DOWN).
pub const TOUCH_CANCEL: i32 = 0;
pub const TOUCH_DOWN: i32 = 1;
pub const TOUCH_MOVE: i32 = 2;
pub const TOUCH_UP: i32 = 3;

/// `KRGestureEventType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GestureEventType {
    Unknown = 0,
    Click = 1,
    DoubleClick = 2,
    LongPress = 3,
    Pan = 4,
    Pinch = 5,
}

/// `KRGestureEventData`: every field is copied in the callback frame; the
/// ArkUI event pointer is never kept.
#[derive(Clone, Copy, Debug)]
pub struct GestureEventData {
    pub point: Point,
    pub window_point: Point,
    pub action_type: i32,
    pub scale: f32,
}

impl GestureEventData {
    /// Copies the fields out of an `ArkUI_GestureEvent`.
    ///
    /// # Safety
    /// `event` is live for the call (or NULL).
    pub unsafe fn from_event(event: *mut ArkUI_GestureEvent) -> GestureEventData {
        let mut data = GestureEventData {
            point: Point::default(),
            window_point: Point::default(),
            action_type: ACTION_CANCEL,
            scale: 1.0,
        };
        if event.is_null() {
            return data;
        }
        // SAFETY: all calls take the live event; the input event is borrowed.
        unsafe {
            let input = OH_ArkUI_GestureEvent_GetRawInputEvent(event);
            if !input.is_null() {
                data.point = Point::new(OH_ArkUI_PointerEvent_GetX(input), OH_ArkUI_PointerEvent_GetY(input));
                data.window_point = Point::new(
                    OH_ArkUI_PointerEvent_GetWindowX(input),
                    OH_ArkUI_PointerEvent_GetWindowY(input),
                );
            }
            data.action_type = OH_ArkUI_GestureEvent_GetActionType(event) as i32;
            data.scale = OH_ArkUI_PinchGesture_GetScale(event);
        }
        data
    }

    /// `GetActionState`.
    pub fn action_state(&self) -> &'static str {
        match self.action_type {
            ACTION_ACCEPT => "start",
            ACTION_UPDATE => "move",
            _ => "end",
        }
    }
}

/// Delivers a recognised gesture to the view (`KRGestureEventCallback`).
pub type GestureSink = Arc<dyn Fn(GestureEventData, GestureEventType) + Send + Sync>;

/// `ArkUINativeGestureAPI::gestureToParentGesture` / `gestureToNode`:
/// the interrupter fallback (API < 18) walks a recognizer to its root.
static RECOGNIZER_PARENTS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);
static GROUP_NODES: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);
const GESTURE_MAX_LEVELS: usize = 32;

fn note_child_gesture(group: *mut ArkUI_GestureRecognizer, child: *mut ArkUI_GestureRecognizer) {
    RECOGNIZER_PARENTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(child as usize, group as usize);
}

fn note_gesture_on_node(node: ArkUI_NodeHandle, recognizer: *mut ArkUI_GestureRecognizer) {
    GROUP_NODES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(recognizer as usize, node as usize);
}

/// `ArkUINativeGestureAPI::GetAttachedNodeForRecognizer`.
pub fn attached_node(recognizer: *mut ArkUI_GestureRecognizer) -> ArkUI_NodeHandle {
    let parents = recognizer_parents();
    let mut root = recognizer as usize;
    for _ in 0..GESTURE_MAX_LEVELS {
        let Some(parent) = parents.get(&root).copied() else { break };
        root = parent;
    }
    GROUP_NODES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .and_then(|map| map.get(&root).copied())
        .map_or(ptr::null_mut(), |node| node as ArkUI_NodeHandle)
}

fn recognizer_parents() -> HashMap<usize, usize> {
    RECOGNIZER_PARENTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_default()
}

/// `extraParams` of `setGestureEventTarget`: where a recognizer delivers.
struct GestureTarget {
    sink: GestureSink,
    event_type: GestureEventType,
    /// Tap handlers route by tap count instead of `event_type`.
    tap: Option<Arc<Mutex<TapState>>>,
}

fn target_event_type(target: *mut GestureTarget) -> Option<GestureEventType> {
    // SAFETY: the box is owned by a live `Recognizer`.
    let target = unsafe { &*target };
    target.tap.is_none().then_some(target.event_type)
}

unsafe extern "C" fn on_gesture_event(event: *mut ArkUI_GestureEvent, extra: *mut c_void) {
    if extra.is_null() {
        return;
    }
    // SAFETY: `extra` is a live Box<GestureTarget> owned by its recognizer.
    let target = unsafe { &*(extra as *const GestureTarget) };
    // SAFETY: the event is live for the callback.
    let data = unsafe { GestureEventData::from_event(event) };
    if let Some(state) = &target.tap {
        handle_tap(data, state.clone(), target.sink.clone());
        return;
    }
    (target.sink)(data, target.event_type);
}

#[derive(Default)]
struct TapState {
    register_double_tap: bool,
    current_tap_count: i32,
    last_tap_down_time_stamp: u128,
    tap_event_data: Option<GestureEventData>,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// `KRTapGestureEventHandler::OnGestureEvent`: with a double-click listener
/// a single tap is delayed by 250 ms so a second tap can win.
fn handle_tap(data: GestureEventData, state: Arc<Mutex<TapState>>, sink: GestureSink) {
    enum Outcome {
        Click,
        DoubleClick,
        Wait,
        None,
    }
    let outcome = {
        let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
        if !s.register_double_tap {
            if data.action_type == ACTION_ACCEPT {
                Outcome::Click
            } else {
                Outcome::None
            }
        } else if data.action_type != ACTION_ACCEPT {
            Outcome::None
        } else {
            s.tap_event_data = Some(data);
            s.current_tap_count += 1;
            if s.current_tap_count == 1 {
                s.last_tap_down_time_stamp = now_ms();
                Outcome::Wait
            } else if s.current_tap_count == 2 && now_ms() - s.last_tap_down_time_stamp <= 250 {
                *s = TapState::default();
                Outcome::DoubleClick
            } else {
                Outcome::None
            }
        }
    };
    match outcome {
        Outcome::Click => sink(data, GestureEventType::Click),
        Outcome::DoubleClick => sink(data, GestureEventType::DoubleClick),
        Outcome::Wait => {
            let weak = Arc::downgrade(&state);
            kr_thread::main_thread::run_on_main_thread(
                Box::new(move || {
                    let Some(state) = weak.upgrade() else { return };
                    let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
                    if s.current_tap_count != 1 {
                        return;
                    }
                    let data = s.tap_event_data;
                    *s = TapState::default();
                    drop(s);
                    if let Some(data) = data {
                        sink(data, GestureEventType::Click);
                    }
                }),
                250,
            );
        }
        Outcome::None => {}
    }
}

/// One recognizer (or recognizer tree) plus the event target boxes it
/// registered (`extraParams`), released with it.
struct Recognizer {
    /// Child of the view's group; disposing it disposes nested groups.
    root: *mut ArkUI_GestureRecognizer,
    group: *mut ArkUI_GestureRecognizer,
    targets: Vec<*mut GestureTarget>,
    tap: Option<Arc<Mutex<TapState>>>,
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        let api = gesture_api();
        if let Some(remove) = api.removeChildGesture {
            // SAFETY: `root` is a child of `group` created by this handler.
            unsafe { remove(self.group, self.root) };
        }
        if let Some(dispose) = api.dispose {
            // SAFETY: created by `create_*` in this module.
            unsafe { dispose(self.root) };
        }
        for target in self.targets.drain(..) {
            // SAFETY: the box was created for this recognizer.
            drop(unsafe { Box::from_raw(target) });
        }
    }
}

/// Binds `target` to `recognizer` and leaks the box for `Recognizer::drop`.
fn bind_target(recognizer: *mut ArkUI_GestureRecognizer, mask: i32, target: GestureTarget) -> *mut GestureTarget {
    let tap = target.tap.clone();
    let target = Box::into_raw(Box::new(target));
    if let Some(set) = gesture_api().setGestureEventTarget {
        // SAFETY: recognizer and target are live.
        unsafe { set(recognizer, mask as u32, target as *mut c_void, Some(on_gesture_event)) };
    }
    let _ = tap;
    target
}

fn pan_distance_px() -> f64 {
    crate::node::dpi() as f64 * 5.0
}

/// `KRGestureGroupHandler`: one EXCLUSIVE group per node holding the
/// recognizers of every gesture the view listens to.
// Node and recognizer handles are only touched on the main thread.
unsafe impl Send for GestureGroup {}
unsafe impl Sync for GestureGroup {}

pub struct GestureGroup {
    node: ArkUI_NodeHandle,
    group: *mut ArkUI_GestureRecognizer,
    handlers: Mutex<Vec<Recognizer>>,
    capture_rules: Mutex<Vec<CaptureRule>>,
}

impl Drop for GestureGroup {
    fn drop(&mut self) {
        self.handlers.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let api = gesture_api();
        if let Some(remove) = api.removeGestureFromNode {
            // SAFETY: the group was attached by this handler.
            unsafe { remove(self.node, self.group) };
        }
        if let Some(dispose) = api.dispose {
            // SAFETY: created by `createGroupGesture`.
            unsafe { dispose(self.group) };
        }
    }
}

impl GestureGroup {
    /// Creates the EXCLUSIVE group (attached on the first registration).
    pub fn new(node: ArkUI_NodeHandle) -> GestureGroup {
        let group = gesture_api().createGroupGesture.map_or(ptr::null_mut(), |f| {
            // SAFETY: NDK call.
            unsafe { f(ArkUI_GroupGestureMode_EXCLUSIVE_GROUP) }
        });
        GestureGroup {
            node,
            group,
            handlers: Mutex::new(Vec::new()),
            capture_rules: Mutex::new(Vec::new()),
        }
    }

    fn add_to_group(&self, root: *mut ArkUI_GestureRecognizer) {
        if let Some(add) = gesture_api().addChildGesture {
            // SAFETY: group and root are live.
            unsafe { add(self.group, root) };
            note_child_gesture(self.group, root);
        }
    }

    /// `RegisterGestureEvent`.
    pub fn register(&self, ty: GestureEventType, sink: GestureSink) {
        if self.node.is_null() || ty == GestureEventType::Unknown {
            return;
        }
        let api = gesture_api();
        let mut handlers = self.handlers.lock().unwrap_or_else(|p| p.into_inner());
        let has = |ty| handlers.iter().any(|h| h.targets.first().and_then(|t| target_event_type(*t)) == Some(ty));
        let mut changed = false;
        match ty {
            GestureEventType::Pan if !has(ty) => {
                let r = api.createPanGesture.map_or(ptr::null_mut(), |f| {
                    // SAFETY: NDK call.
                    unsafe { f(1, ArkUI_GestureDirection_GESTURE_DIRECTION_ALL, pan_distance_px()) }
                });
                let target = bind_target(
                    r,
                    ACTION_ACCEPT | ACTION_UPDATE | ACTION_END,
                    GestureTarget { sink, event_type: ty, tap: None },
                );
                handlers.push(Recognizer { root: r, group: self.group, targets: vec![target], tap: None });
                self.add_to_group(r);
                changed = true;
            }
            GestureEventType::Pinch if !has(ty) => {
                let r = api.createPinchGesture.map_or(ptr::null_mut(), |f| {
                    // SAFETY: NDK call.
                    unsafe { f(2, 3.0) }
                });
                let target = bind_target(
                    r,
                    ACTION_ACCEPT | ACTION_UPDATE | ACTION_END,
                    GestureTarget { sink, event_type: ty, tap: None },
                );
                handlers.push(Recognizer { root: r, group: self.group, targets: vec![target], tap: None });
                self.add_to_group(r);
                changed = true;
            }
            GestureEventType::LongPress if !has(ty) => {
                // PARALLEL[SEQUENTIAL[long press, pan], long press]: long
                // press alone and long press + drag both report.
                let group_gesture = |mode| {
                    api.createGroupGesture.map_or(ptr::null_mut(), |f| {
                        // SAFETY: NDK call.
                        unsafe { f(mode) }
                    })
                };
                let root = group_gesture(ArkUI_GroupGestureMode_PARALLEL_GROUP);
                let sequential = group_gesture(ArkUI_GroupGestureMode_SEQUENTIAL_GROUP);
                let long_press = api.createLongPressGesture.map_or(ptr::null_mut(), |f| {
                    // SAFETY: NDK call.
                    unsafe { f(1, false, 250) }
                });
                let pan = api.createPanGesture.map_or(ptr::null_mut(), |f| {
                    // SAFETY: NDK call.
                    unsafe { f(1, ArkUI_GestureDirection_GESTURE_DIRECTION_ALL, pan_distance_px()) }
                });
                let mask = ACTION_ACCEPT | ACTION_UPDATE | ACTION_END | ACTION_CANCEL;
                let mut targets = Vec::new();
                for recognizer in [long_press, pan] {
                    targets.push(bind_target(
                        recognizer,
                        mask,
                        GestureTarget { sink: sink.clone(), event_type: ty, tap: None },
                    ));
                    if let Some(add) = api.addChildGesture {
                        // SAFETY: all recognizers are live.
                        unsafe { add(sequential, recognizer) };
                        note_child_gesture(sequential, recognizer);
                    }
                }
                if let Some(add) = api.addChildGesture {
                    // SAFETY: all recognizers are live.
                    unsafe {
                        add(root, sequential);
                        add(root, long_press);
                    }
                    note_child_gesture(root, sequential);
                    note_child_gesture(root, long_press);
                }
                handlers.push(Recognizer { root, group: self.group, targets, tap: None });
                self.add_to_group(root);
                changed = true;
            }
            GestureEventType::Click | GestureEventType::DoubleClick => {
                if let Some(state) = handlers.iter().find_map(|h| h.tap.clone()) {
                    if ty == GestureEventType::DoubleClick {
                        state.lock().unwrap_or_else(|p| p.into_inner()).register_double_tap = true;
                    }
                } else {
                    let r = api.createTapGesture.map_or(ptr::null_mut(), |f| {
                        // SAFETY: NDK call.
                        unsafe { f(1, 1) }
                    });
                    let state = Arc::new(Mutex::new(TapState {
                        register_double_tap: ty == GestureEventType::DoubleClick,
                        ..TapState::default()
                    }));
                    let target = bind_target(
                        r,
                        ACTION_ACCEPT,
                        GestureTarget {
                            sink,
                            event_type: GestureEventType::Click,
                            tap: Some(state.clone()),
                        },
                    );
                    handlers.push(Recognizer { root: r, group: self.group, targets: vec![target], tap: Some(state) });
                    self.add_to_group(r);
                    changed = true;
                }
            }
            _ => {}
        }
        drop(handlers);
        self.refresh(changed);
    }

    /// `RefreshGestureRegistration`: PRIORITY while capture rules exist.
    fn refresh(&self, changed: bool) {
        if !changed {
            return;
        }
        let api = gesture_api();
        if let Some(remove) = api.removeGestureFromNode {
            // SAFETY: the group is ours.
            unsafe { remove(self.node, self.group) };
        }
        let priority = if self.has_capture_rule() {
            ArkUI_GesturePriority_PRIORITY
        } else {
            ArkUI_GesturePriority_NORMAL
        };
        if let Some(add) = api.addGestureToNode {
            // SAFETY: node and group are live.
            unsafe {
                add(
                    self.node,
                    self.group,
                    priority,
                    ArkUI_GestureMask_NORMAL_GESTURE_MASK,
                )
            };
            note_gesture_on_node(self.node, self.group);
        }
    }

    /// `SetCaptureRule`.
    pub fn set_capture_rules(&self, rules: Vec<CaptureRule>) {
        let was_empty = {
            let mut current = self.capture_rules.lock().unwrap_or_else(|p| p.into_inner());
            let was_empty = current.is_empty();
            *current = rules;
            was_empty
        };
        if was_empty != self.has_capture_rule() {
            self.refresh(true);
        }
    }

    pub fn has_capture_rule(&self) -> bool {
        !self.capture_rules.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// `TestCaptureRule` for the gesture interrupter.
    ///
    /// # Safety
    /// `event` must be live for the call.
    pub unsafe fn test_capture_rule(&self, gesture_type: u32, event: *const ArkUI_GestureEvent, x: f32, y: f32) -> bool {
        self.capture_rules
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|rule| unsafe { rule.test(gesture_type, event, x, y) })
    }
}

// ---- capture rules (`KRGestureCaptureRule`) ----

pub const TYPE_UNKNOWN: i32 = 0;
pub const TYPE_CLICK: i32 = 1;
pub const TYPE_DOUBLE_CLICK: i32 = 2;
pub const TYPE_LONG_PRESS: i32 = 3;
pub const TYPE_PAN: i32 = 4;

pub const TO_LEFT: i32 = 1;
pub const TO_TOP: i32 = 1 << 1;
pub const TO_RIGHT: i32 = 1 << 2;
pub const TO_BOTTOM: i32 = 1 << 3;
pub const DIRECTION_ALL: i32 = TO_LEFT | TO_TOP | TO_RIGHT | TO_BOTTOM;

/// One `{type, area:{x,y,width,height}, direction}` rule.
#[derive(Clone, Copy, Debug)]
pub struct CaptureRule {
    pub ty: i32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub direction: i32,
}

impl CaptureRule {
    /// `KRGestureCaptureRule::Parse` (a JSON array of rules).
    pub fn parse(rule_data: &str) -> Vec<CaptureRule> {
        if rule_data.is_empty() {
            return Vec::new();
        }
        let Ok(array) = Json::parse(rule_data) else { return Vec::new() };
        let mut rules = Vec::new();
        for i in 0..array.as_ref().size() {
            let Some(obj) = array.as_ref().at(i) else { continue };
            let number = |v: Option<kr_json::JsonRef<'_>>| v.map(|v| v.to_double(0.0) as f32).unwrap_or(f32::NAN);
            let mut rule = CaptureRule {
                ty: obj.get("type").map(|v| v.to_int(0) as i32).unwrap_or(TYPE_UNKNOWN),
                x: f32::NAN,
                y: f32::NAN,
                width: f32::NAN,
                height: f32::NAN,
                direction: obj
                    .get("direction")
                    .map(|v| v.to_int(DIRECTION_ALL as i64) as i32)
                    .unwrap_or(DIRECTION_ALL),
            };
            if let Some(area) = obj.get("area") {
                rule.x = number(area.get("x"));
                rule.y = number(area.get("y"));
                rule.width = number(area.get("width"));
                rule.height = number(area.get("height"));
            }
            if (TYPE_CLICK..=TYPE_PAN).contains(&rule.ty) {
                rules.push(rule);
            }
        }
        rules
    }

    /// `Test`; `event` is the gesture being interrupted.
    ///
    /// # Safety
    /// `event` must be live for the call when the rule is a pan rule.
    pub unsafe fn test(&self, gesture_type: u32, event: *const ArkUI_GestureEvent, x: f32, y: f32) -> bool {
        self.test_type(gesture_type)
            && self.test_area(x, y)
            && (self.ty != TYPE_PAN || self.test_pan_direction(event))
    }

    fn test_type(&self, gesture_type: u32) -> bool {
        match self.ty {
            TYPE_CLICK | TYPE_DOUBLE_CLICK => gesture_type == ArkUI_GestureRecognizerType_TAP_GESTURE,
            TYPE_LONG_PRESS => gesture_type == ArkUI_GestureRecognizerType_LONG_PRESS_GESTURE,
            TYPE_PAN => gesture_type == ArkUI_GestureRecognizerType_PAN_GESTURE,
            _ => false,
        }
    }

    fn test_area(&self, x: f32, y: f32) -> bool {
        if !self.x.is_nan() && !self.width.is_nan() && (x < self.x || x > self.x + self.width) {
            return false;
        }
        if !self.y.is_nan() && !self.height.is_nan() && (y < self.y || y > self.y + self.height) {
            return false;
        }
        true
    }

    /// # Safety
    /// `event` must be live for the call.
    unsafe fn test_pan_direction(&self, event: *const ArkUI_GestureEvent) -> bool {
        if (self.direction & DIRECTION_ALL) == DIRECTION_ALL {
            return true;
        }
        // SAFETY: documented by the caller.
        let (ox, oy) = unsafe {
            (
                OH_ArkUI_PanGesture_GetOffsetX(event),
                OH_ArkUI_PanGesture_GetOffsetY(event),
            )
        };
        if ox.abs() > oy.abs() {
            (ox < 0.0 && (self.direction & TO_LEFT) != 0) || (ox > 0.0 && (self.direction & TO_RIGHT) != 0)
        } else {
            (oy < 0.0 && (self.direction & TO_TOP) != 0) || (oy > 0.0 && (self.direction & TO_BOTTOM) != 0)
        }
    }
}

/// `ARKUI_OK` for gesture users.
pub const GESTURE_OK: i32 = crate::node::ARKUI_OK;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_rules_parse_and_validate() {
        let rules = CaptureRule::parse(
            r#"[{"type":1,"area":{"x":0,"y":0,"width":10,"height":10}},{"type":9},{"type":4,"direction":2}]"#,
        );
        assert_eq!(rules.len(), 2, "invalid types are dropped");
        assert_eq!(rules[0].ty, TYPE_CLICK);
        assert_eq!(rules[1].direction, TO_TOP);
        assert!(rules[0].test_area(5.0, 5.0));
        assert!(!rules[0].test_area(15.0, 5.0));
        assert!(rules[1].test_area(f32::NAN, 1.0), "no area -> everything");
        assert!(CaptureRule::parse("not json").is_empty());
    }

    #[test]
    fn gesture_action_state_mapping() {
        let mut data = unsafe { GestureEventData::from_event(ptr::null_mut()) };
        assert_eq!(data.action_state(), "end");
        data.action_type = ACTION_ACCEPT;
        assert_eq!(data.action_state(), "start");
        data.action_type = ACTION_UPDATE;
        assert_eq!(data.action_state(), "move");
    }
}
