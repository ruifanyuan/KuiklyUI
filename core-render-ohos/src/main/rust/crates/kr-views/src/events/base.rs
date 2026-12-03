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

//! Port of `expand/events/KRBaseEventHandler`: the common gesture events
//! (`click` / `doubleClick` / `longPress` / `pan` / `pinch`) and the
//! `capture` rule. Callbacks are `kr_core::callback::RenderCallback`s the
//! core registered through `SetEvent`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kr_core::callback::RenderCallback;
use kr_core::host::Root;
use kr_core::value::{to_string, Arg};
use kr_json::Json;

use crate::events::gesture::{GestureEventData, GestureEventType};
use crate::view::ViewBase;

pub const CLICK: &str = "click";
pub const DOUBLE_CLICK: &str = "doubleClick";
pub const LONG_PRESS: &str = "longPress";
pub const PAN: &str = "pan";
pub const PINCH: &str = "pinch";
pub const CAPTURE: &str = "capture";

/// `KRBaseEventHandler`.
pub struct BaseEventHandler {
    px2vp: Box<dyn Fn(f32) -> f32 + Send + Sync>,
    click: Mutex<Option<RenderCallback>>,
    double_click: Mutex<Option<RenderCallback>>,
    long_press: Mutex<Option<RenderCallback>>,
    pan: Mutex<Option<RenderCallback>>,
    pinch: Mutex<Option<RenderCallback>>,
    has_capture_rule: AtomicBool,
    long_press_happening: AtomicBool,
}

impl BaseEventHandler {
    pub fn new(root: Arc<dyn Root>) -> BaseEventHandler {
        BaseEventHandler {
            px2vp: Box::new(move |px| root.px2vp(px as f64) as f32),
            click: Mutex::new(None),
            double_click: Mutex::new(None),
            long_press: Mutex::new(None),
            pan: Mutex::new(None),
            pinch: Mutex::new(None),
            has_capture_rule: AtomicBool::new(false),
            long_press_happening: AtomicBool::new(false),
        }
    }

    /// `SetProp`: binds an event callback or a `capture` rule.
    pub fn set_prop(
        &self,
        base: &ViewBase,
        key: &str,
        value: Arg<'_>,
        event: Option<RenderCallback>,
    ) -> bool {
        if let Some(callback) = event {
            let ty = match key {
                CLICK => Some(GestureEventType::Click),
                DOUBLE_CLICK => Some(GestureEventType::DoubleClick),
                LONG_PRESS => Some(GestureEventType::LongPress),
                PAN => Some(GestureEventType::Pan),
                PINCH => Some(GestureEventType::Pinch),
                _ => None,
            };
            let Some(ty) = ty else { return false };
            let slot = match key {
                CLICK => &self.click,
                DOUBLE_CLICK => &self.double_click,
                LONG_PRESS => &self.long_press,
                PAN => &self.pan,
                _ => &self.pinch,
            };
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(callback);
            base.register_gesture_event(ty);
            return true;
        }
        if key == CAPTURE {
            return self.set_capture_rule(base, &to_string(value));
        }
        false
    }

    /// `SetCaptureRule`: parse the rule list and install the interrupter.
    fn set_capture_rule(&self, base: &ViewBase, rule_data: &str) -> bool {
        let rules = crate::events::gesture::CaptureRule::parse(rule_data);
        self.has_capture_rule.store(!rules.is_empty(), Ordering::SeqCst);
        if !rules.is_empty() {
            base.setup_touch_interrupter();
        }
        base.register_gesture_interrupter();
        base.set_capture_rules(rules);
        true
    }

    /// `OnEvent`: no node events are consumed by the base handler.
    pub fn on_event(&self, _event: *mut kr_ffi::bindings::arkui::ArkUI_NodeEvent, _event_type: u32) -> bool {
        false
    }

    /// `OnCustomEvent`.
    pub fn on_custom_event(&self, _event: *mut kr_ffi::bindings::arkui::ArkUI_NodeCustomEvent, _event_type: u32) -> bool {
        false
    }

    /// `OnGestureEvent`: fires the callback bound to the gesture type.
    pub fn on_gesture_event(&self, data: &GestureEventData, ty: GestureEventType) -> bool {
        let px = &self.px2vp;
        let point = |data: &GestureEventData| {
            let mut params = Json::object();
            params.object_put("x", &Json::float(px(data.point.x)));
            params.object_put("y", &Json::float(px(data.point.y)));
            params.object_put("pageX", &Json::float(px(data.window_point.x)));
            params.object_put("pageY", &Json::float(px(data.window_point.y)));
            params
        };
        match ty {
            GestureEventType::Click => self.fire(&self.click, point(data)),
            GestureEventType::DoubleClick => self.fire(&self.double_click, point(data)),
            GestureEventType::LongPress => {
                let state = data.action_state();
                let happening = self.long_press_happening.load(Ordering::SeqCst);
                if (happening && state == "start") || (!happening && state == "end") {
                    return false;
                }
                self.long_press_happening.store(state != "end", Ordering::SeqCst);
                let mut params = point(data);
                params.object_put("state", &Json::string_utf16(&kr_util::ascii_to_utf16(state)));
                params.object_put(
                    "isCancel",
                    &Json::bool_(data.action_type == crate::events::gesture::ACTION_CANCEL),
                );
                self.fire(&self.long_press, params)
            }
            GestureEventType::Pan => {
                let mut params = point(data);
                params.object_put("state", &Json::string_utf16(&kr_util::ascii_to_utf16(data.action_state())));
                self.fire(&self.pan, params)
            }
            GestureEventType::Pinch => {
                let mut params = point(data);
                params.object_put("scale", &Json::float(data.scale));
                params.object_put("state", &Json::string_utf16(&kr_util::ascii_to_utf16(data.action_state())));
                self.fire(&self.pinch, params)
            }
            GestureEventType::Unknown => false,
        }
    }

    fn fire(&self, slot: &Mutex<Option<RenderCallback>>, params: Json) -> bool {
        let callback = slot.lock().unwrap_or_else(|p| p.into_inner()).clone();
        match callback {
            Some(callback) => {
                callback(params);
                true
            }
            None => false,
        }
    }

    /// `ResetProp`.
    pub fn reset_prop(&self, key: &str) -> bool {
        match key {
            CLICK => {
                *self.click.lock().unwrap_or_else(|p| p.into_inner()) = None;
                true
            }
            DOUBLE_CLICK => {
                *self.double_click.lock().unwrap_or_else(|p| p.into_inner()) = None;
                true
            }
            LONG_PRESS => {
                *self.long_press.lock().unwrap_or_else(|p| p.into_inner()) = None;
                true
            }
            PAN => {
                *self.pan.lock().unwrap_or_else(|p| p.into_inner()) = None;
                true
            }
            PINCH => {
                *self.pinch.lock().unwrap_or_else(|p| p.into_inner()) = None;
                true
            }
            // The view already unregistered every gesture.
            CAPTURE => {
                self.has_capture_rule.store(false, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    /// `OnDestroy`.
    pub fn on_destroy(&self) {
        for slot in [&self.click, &self.double_click, &self.long_press, &self.pan, &self.pinch] {
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    /// `HasTouchEvent`: a gesture listener exists.
    pub fn has_touch_event(&self) -> bool {
        [&self.click, &self.double_click, &self.pan, &self.long_press]
            .iter()
            .any(|slot| slot.lock().unwrap_or_else(|p| p.into_inner()).is_some())
    }

    /// `HasCaptureRule`.
    pub fn has_capture_rule(&self) -> bool {
        self.has_capture_rule.load(Ordering::SeqCst)
    }

    /// Whether a gesture callback is bound (tests).
    pub fn has_listener(&self, key: &str) -> bool {
        let slot = match key {
            CLICK => &self.click,
            DOUBLE_CLICK => &self.double_click,
            LONG_PRESS => &self.long_press,
            PAN => &self.pan,
            PINCH => &self.pinch,
            _ => return false,
        };
        slot.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_press_start_end_dedup() {
        let handler = BaseEventHandler::new(Arc::new(crate::test_support::FakeRoot));
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        *handler.long_press.lock().unwrap() = Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        let mut data = GestureEventData {
            point: Default::default(),
            window_point: Default::default(),
            action_type: crate::events::gesture::ACTION_ACCEPT,
            scale: 1.0,
        };
        assert!(handler.on_gesture_event(&data, GestureEventType::LongPress));
        assert!(!handler.on_gesture_event(&data, GestureEventType::LongPress), "repeat start");
        data.action_type = crate::events::gesture::ACTION_END;
        assert!(handler.on_gesture_event(&data, GestureEventType::LongPress));
        assert!(!handler.on_gesture_event(&data, GestureEventType::LongPress), "repeat end");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(handler.reset_prop(LONG_PRESS));
        assert!(!handler.has_touch_event());
    }
}
