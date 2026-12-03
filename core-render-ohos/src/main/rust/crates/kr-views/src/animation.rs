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

//! Port of `expand/components/base/animation/*` and `utils/animate/*`: the
//! animation config string (`KRNodeAnimation`), the property handlers
//! (`KRNodePlainAnimationHandler`, `KRNodeSpringAnimationHandler`) and the
//! `OH_ArkUI_AnimateTo` wrapper (`KRAnimation` / `KRAnimateOption`).

use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use kr_core::value::{to_double, to_int, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;
use kr_json::Json;
use kr_util::{convert_split, convert_to_float};

use crate::props::BasePropsHandler;
use crate::view::ViewBase;

/// Supported animation types.
pub const ANIMATION_TYPE_PLAIN: i32 = 0;
pub const ANIMATION_TYPE_SPRING: i32 = 1;

/// Animatable props.
pub const PROP_KEY_FRAME: &str = "frame";
pub const PROP_KEY_OPACITY: &str = "opacity";
pub const PROP_KEY_TRANSFORM: &str = "transform";
pub const PROP_KEY_BACKGROUND_COLOR: &str = "backgroundColor";

const UNIT_S_TO_MS: f32 = 1000.0;
const DEFAULT_ANIMATION_TEMPO: f32 = 1.0;

/// Timing function types (`KRNodePlainAnimation.h`).
pub const TIMING_FUNC_TYPE_LINEAR: i32 = 0;
pub const TIMING_FUNC_TYPE_ACCELERATE: i32 = 1;
pub const TIMING_FUNC_TYPE_DECELERATE: i32 = 2;
pub const TIMING_FUNC_TYPE_ACCELERATE_DECELERATE: i32 = 3;

fn timing_curve(timing_func_type: i32) -> ArkUI_AnimationCurve {
    match timing_func_type {
        TIMING_FUNC_TYPE_LINEAR => ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR,
        TIMING_FUNC_TYPE_ACCELERATE => ArkUI_AnimationCurve_ARKUI_CURVE_FAST_OUT_LINEAR_IN,
        TIMING_FUNC_TYPE_DECELERATE => ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR_OUT_SLOW_IN,
        _ => ArkUI_AnimationCurve_ARKUI_CURVE_EASE,
    }
}

/// `KRNodeNativeAnimationV2`: a `v2,<kind>,<values...>` token of the config.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NativeAnimationV2 {
    pub kind: String,
    pub values: Vec<f32>,
}

impl NativeAnimationV2 {
    pub fn parse(tokens: &[String]) -> NativeAnimationV2 {
        let mut descriptor = NativeAnimationV2::default();
        for token in tokens {
            if !token.starts_with("v2,") {
                continue;
            }
            let payload = convert_split(token, ",");
            if payload.len() < 2 {
                continue;
            }
            descriptor.kind = payload[1].clone();
            descriptor.values = payload[2..].iter().map(|v| convert_to_float(v)).collect();
            break;
        }
        descriptor
    }
}

/// The space separated animation config: `type timing duration damping
/// velocity [delay [repeat [key]]]`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationConfig {
    pub animation_type: i32,
    pub timing_func_type: i32,
    pub duration: f32,
    pub damping: f32,
    pub velocity: f32,
    pub delay: f32,
    pub repeat_forever: bool,
    pub animation_key: String,
    pub native_v2: NativeAnimationV2,
}

impl AnimationConfig {
    /// `KRNodeAnimation::parseAnimation` (`std::stoi` / `std::stof`
    /// prefixes; a short string is tolerated with zeros).
    pub fn parse(animation: &str) -> AnimationConfig {
        let tokens = convert_split(animation, " ");
        let int_at = |i: usize| {
            tokens.get(i).map(|t| { let j = Json::string(t); to_int(Some(j.as_ref())) }).unwrap_or(0)
        };
        let float_at = |i: usize| {
            tokens.get(i).map(|t| { let j = Json::string(t); to_double(Some(j.as_ref())) as f32 }).unwrap_or(0.0)
        };
        AnimationConfig {
            animation_type: int_at(0),
            timing_func_type: int_at(1),
            duration: float_at(2),
            damping: float_at(3),
            velocity: float_at(4),
            delay: float_at(5),
            repeat_forever: int_at(6) == 1,
            animation_key: tokens.get(7).cloned().unwrap_or_default(),
            native_v2: NativeAnimationV2::parse(&tokens),
        }
    }

    /// Whether `prop_key` animates with this config.
    pub fn supports(&self, prop_key: &str) -> bool {
        matches!(self.animation_type, ANIMATION_TYPE_PLAIN | ANIMATION_TYPE_SPRING)
            && matches!(
                prop_key,
                PROP_KEY_FRAME | PROP_KEY_OPACITY | PROP_KEY_TRANSFORM | PROP_KEY_BACKGROUND_COLOR
            )
    }
}

/// End of one animation batch (or of each property, legacy).
pub type AnimationEndCallback =
    Arc<dyn Fn(Arc<NodeAnimation>, bool, &str, &str) + Send + Sync>;

/// One animatable property and its final value.
struct Operation {
    prop_key: String,
    final_value: Json,
    spring: bool,
    /// Native V2 `snap`: apply after the delay instead of interpolating.
    snap: AtomicBool,
    curve: Mutex<Option<ArkUI_CurveHandle>>,
    playing: AtomicBool,
    force_not_cancel: AtomicBool,
}

// Curve handles are main-thread ArkUI objects.
unsafe impl Send for Operation {}
unsafe impl Sync for Operation {}

impl Operation {
    fn build_option(&self, cfg: &AnimationConfig) -> (*mut ArkUI_AnimateOption, ArkUI_CurveHandle) {
        // SAFETY: option / curve NDK calls.
        unsafe {
            let option = OH_ArkUI_AnimateOption_Create();
            OH_ArkUI_AnimateOption_SetDuration(option, (cfg.duration * UNIT_S_TO_MS) as i32);
            OH_ArkUI_AnimateOption_SetDelay(option, (cfg.delay * UNIT_S_TO_MS) as i32);
            OH_ArkUI_AnimateOption_SetPlayMode(option, ArkUI_AnimationPlayMode_ARKUI_ANIMATION_PLAY_MODE_NORMAL);
            OH_ArkUI_AnimateOption_SetTempo(option, DEFAULT_ANIMATION_TEMPO);
            OH_ArkUI_AnimateOption_SetIterations(option, if cfg.repeat_forever { -1 } else { 1 });
            let mut curve: ArkUI_CurveHandle = ptr::null_mut();
            if self.spring {
                // mass 0.2 / stiffness 1.2 are tuned to match iOS / Android.
                curve = OH_ArkUI_Curve_CreateSpringCurve(cfg.velocity, 0.2, 1.2, cfg.damping);
                OH_ArkUI_AnimateOption_SetICurve(option, curve);
            } else if cfg.native_v2.kind == "cubic" && cfg.native_v2.values.len() == 4 {
                let v = &cfg.native_v2.values;
                curve = OH_ArkUI_Curve_CreateCubicBezierCurve(v[0], v[1], v[2], v[3]);
                OH_ArkUI_AnimateOption_SetICurve(option, curve);
            } else {
                OH_ArkUI_AnimateOption_SetCurve(option, timing_curve(cfg.timing_func_type));
            }
            (option, curve)
        }
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        if let Some(curve) = *self.curve.lock().unwrap_or_else(|p| p.into_inner()) {
            // SAFETY: the curve was created by this operation.
            unsafe { OH_ArkUI_Curve_DisposeCurve(curve) };
        }
    }
}

/// `KRNodeAnimation`.
pub struct NodeAnimation {
    cfg: AnimationConfig,
    view: Weak<dyn View>,
    operations: Mutex<Vec<Arc<Operation>>>,
    committed: AtomicBool,
    running: AtomicI32,
    all_operations_finished: AtomicBool,
    end_callback: Mutex<Option<AnimationEndCallback>>,
}

impl NodeAnimation {
    pub fn new(animation: &str, view: Weak<dyn View>) -> Arc<NodeAnimation> {
        Arc::new(NodeAnimation {
            cfg: AnimationConfig::parse(animation),
            view,
            operations: Mutex::new(Vec::new()),
            committed: AtomicBool::new(false),
            running: AtomicI32::new(0),
            all_operations_finished: AtomicBool::new(true),
            end_callback: Mutex::new(None),
        })
    }

    pub fn config(&self) -> &AnimationConfig {
        &self.cfg
    }

    pub fn set_end_callback(&self, callback: AnimationEndCallback) {
        *self.end_callback.lock().unwrap_or_else(|p| p.into_inner()) = Some(callback);
    }

    /// `isPropSupportAnimation`.
    pub fn is_prop_supported(&self, prop_key: &str) -> bool {
        self.cfg.supports(prop_key)
    }

    /// `addAnimationOperation`: one operation per property (replaced).
    pub fn add_operation(&self, prop_key: &str, final_value: Arg<'_>) {
        if !self.cfg.supports(prop_key) {
            return;
        }
        let value = final_value.map(|v| v.retain()).unwrap_or_else(Json::null);
        let operation = Arc::new(Operation {
            prop_key: prop_key.to_owned(),
            final_value: value,
            spring: self.cfg.animation_type == ANIMATION_TYPE_SPRING,
            snap: AtomicBool::new(self.cfg.native_v2.kind == "snap"),
            curve: Mutex::new(None),
            playing: AtomicBool::new(false),
            force_not_cancel: AtomicBool::new(false),
        });
        let mut operations = self.operations.lock().unwrap_or_else(|p| p.into_inner());
        operations.retain(|op| op.prop_key != prop_key);
        operations.push(operation);
    }

    /// `isPlaying`.
    pub fn is_playing(&self) -> bool {
        self.running.load(Ordering::SeqCst) > 0
    }

    /// `supportPropKeys`.
    pub fn supported_prop_keys(&self) -> Vec<String> {
        self.operations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|op| op.prop_key.clone())
            .collect()
    }

    /// `commitAnimationOperations`.
    pub fn commit_operations(self: &Arc<Self>) {
        if self.committed.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(view) = self.view.upgrade() else { return };
        let Some(props) = ViewBase::of(view.as_ref()).and_then(|b| b.props()) else { return };
        self.all_operations_finished.store(true, Ordering::SeqCst);
        let operations: Vec<Arc<Operation>> = self.operations.lock().unwrap_or_else(|p| p.into_inner()).clone();
        for operation in operations {
            start_operation(self, operation, &props);
            self.running.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// `cancelAnimationOperations`: every operation, or the listed keys
    /// that are still playing.
    pub fn cancel_operations(&self, keys: &[&str]) {
        let operations: Vec<Arc<Operation>> = self.operations.lock().unwrap_or_else(|p| p.into_inner()).clone();
        for operation in operations {
            if keys.is_empty() {
                cancel_operation(&operation);
            } else if keys.contains(&operation.prop_key.as_str()) && operation.playing.load(Ordering::SeqCst) {
                operation.force_not_cancel.store(true, Ordering::SeqCst);
                cancel_operation(&operation);
            }
        }
    }

    /// `removeFromAnimationQueue`.
    pub fn remove_from_animation_queue(&self) {
        let Some(view) = self.view.upgrade() else { return };
        if let Some(props) = ViewBase::of(view.as_ref()).and_then(|b| b.props()) {
            props.remove_all_animations();
        }
    }

    /// One operation finished: legacy reports each, native V2 one batch.
    fn operation_ended(self: &Arc<Self>, finished: bool, prop_key: &str) {
        let native_v2 = !self.cfg.native_v2.kind.is_empty();
        if native_v2 {
            let all = self.all_operations_finished.load(Ordering::SeqCst);
            self.all_operations_finished.store(all && finished, Ordering::SeqCst);
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        let callback = self.end_callback.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(callback) = callback else { return };
        if !native_v2 {
            // Legacy OHOS contract: one callback per animated property.
            callback(self.clone(), finished, prop_key, &self.cfg.animation_key);
        } else if self.running.load(Ordering::SeqCst) == 0 {
            callback(self.clone(), self.all_operations_finished.load(Ordering::SeqCst), prop_key, &self.cfg.animation_key);
        }
    }
}

fn cancel_operation(operation: &Operation) {
    if operation.snap.load(Ordering::SeqCst) {
        // A delayed snap has no ArkUI animator yet; its timer is invalidated
        // by clearing the playing flag.
        operation.playing.store(false, Ordering::SeqCst);
    }
}

/// `KRNodeAnimationHandler::start`.
fn start_operation(animation: &Arc<NodeAnimation>, operation: Arc<Operation>, props: &Arc<BasePropsHandler>) {
    let Some(view) = animation.view.upgrade() else { return };
    let context = props.ui_context();
    let prop_key = operation.prop_key.clone();
    let final_value = operation.final_value.clone();
    props.prepare_first_animation_property(&prop_key);
    if operation.snap.load(Ordering::SeqCst) {
        start_snap_animation(animation, operation);
        return;
    }
    let (option, curve) = operation.build_option(&animation.cfg);
    *operation.curve.lock().unwrap_or_else(|p| p.into_inner()) = Some(curve);
    let weak_view = Arc::downgrade(&view);
    let apply = Box::new(move || {
        if let Some(view) = weak_view.upgrade() {
            if let Some(props) = ViewBase::of(view.as_ref()).and_then(|b| b.props()) {
                props.set_prop_without_animation(&prop_key, Some(final_value.as_ref()), None);
            }
        }
    });
    let weak_animation = Arc::downgrade(animation);
    let weak_operation = Arc::downgrade(&operation);
    let complete = Box::new(move || {
        let (Some(animation), Some(operation)) = (weak_animation.upgrade(), weak_operation.upgrade()) else {
            return;
        };
        operation.playing.store(false, Ordering::SeqCst);
        animation.operation_ended(operation.force_not_cancel.load(Ordering::SeqCst), &operation.prop_key);
    });
    run_animate_to(context, option, apply, Some((ArkUI_FinishCallbackType_ARKUI_FINISH_CALLBACK_LOGICALLY, complete)));
    operation.playing.store(true, Ordering::SeqCst);
}

/// `startSnapAnimation`: apply the value after the delay (next loop when
/// the delay is zero), completion stays asynchronous.
fn start_snap_animation(animation: &Arc<NodeAnimation>, operation: Arc<Operation>) {
    operation.playing.store(true, Ordering::SeqCst);
    let weak_view = animation.view.clone();
    let weak_operation = Arc::downgrade(&operation);
    let weak_animation = Arc::downgrade(animation);
    let delay_ms = (animation.cfg.delay * UNIT_S_TO_MS) as i32;
    let apply = move || {
        let Some(operation) = weak_operation.upgrade() else { return };
        if operation.playing.load(Ordering::SeqCst) {
            if let Some(view) = weak_view.upgrade() {
                if let Some(props) = ViewBase::of(view.as_ref()).and_then(|b| b.props()) {
                    props.set_prop_without_animation(&operation.prop_key, Some(operation.final_value.as_ref()), None);
                }
            }
            operation.playing.store(false, Ordering::SeqCst);
            if let Some(animation) = weak_animation.upgrade() {
                animation.operation_ended(operation.force_not_cancel.load(Ordering::SeqCst), &operation.prop_key);
            }
        } else {
            // A newer animation replaced this delayed snap before its deadline.
            if let Some(animation) = weak_animation.upgrade() {
                animation.operation_ended(false, &operation.prop_key);
            }
        }
    };
    if delay_ms > 0 {
        kr_thread::main_thread::run_on_main_thread(Box::new(apply), delay_ms);
    } else {
        kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(apply));
    }
}

/// `KRAnimation::Start`: `animateTo(context, option, update, complete)`.
/// The update closure runs synchronously inside; the complete closure is
/// invoked once by ArkUI (LOGICALLY).
fn run_animate_to(
    context: *mut c_void,
    option: *mut ArkUI_AnimateOption,
    update: Box<dyn FnOnce() + Send>,
    complete: Option<(ArkUI_FinishCallbackType, Box<dyn FnOnce() + Send>)>,
) {
    struct UpdateBox(Box<dyn FnOnce() + Send>);
    struct CompleteBox(Box<dyn FnOnce() + Send>);
    unsafe extern "C" fn call_update(user_data: *mut c_void) {
        // SAFETY: the box was created for this call and consumed here.
        let update = unsafe { Box::from_raw(user_data as *mut UpdateBox) };
        (update.0)();
    }
    unsafe extern "C" fn call_complete(user_data: *mut c_void) {
        // SAFETY: the box was created for this call and consumed here.
        let complete = unsafe { Box::from_raw(user_data as *mut CompleteBox) };
        (complete.0)();
    }
    let update = Box::into_raw(Box::new(UpdateBox(update))) as *mut c_void;
    let mut update_callback = ArkUI_ContextCallback {
        userData: update,
        callback: Some(call_update),
    };
    let mut complete_callback = ArkUI_AnimateCompleteCallback {
        type_: ArkUI_FinishCallbackType_ARKUI_FINISH_CALLBACK_LOGICALLY,
        callback: None,
        userData: ptr::null_mut(),
    };
    if let Some((ty, complete)) = complete {
        complete_callback.type_ = ty;
        complete_callback.userData = Box::into_raw(Box::new(CompleteBox(complete))) as *mut c_void;
        complete_callback.callback = Some(call_complete);
    }
    let Some(animate_to) = crate::node::animate_api().animateTo else {
        // SAFETY: nothing was handed to ArkUI.
        unsafe { drop(Box::from_raw(update as *mut UpdateBox)) };
        if !complete_callback.userData.is_null() {
            // SAFETY: as above.
            unsafe { drop(Box::from_raw(complete_callback.userData as *mut CompleteBox)) };
        }
        return;
    };
    // SAFETY: all pointers are live for the call; ArkUI consumes the
    // update box synchronously and the complete box when it fires.
    unsafe {
            animate_to(
                context as ArkUI_ContextHandle,
                option,
                &mut update_callback,
                if complete_callback.callback.is_some() {
                    &mut complete_callback
                } else {
                    ptr::null_mut()
                },
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_config_parses_legacy_and_v2_tokens() {
        let cfg = AnimationConfig::parse("0 3 0.25 0 0 0 1 v2,cubic,0.2,0,0,1 key1");
        assert_eq!(cfg.animation_type, ANIMATION_TYPE_PLAIN);
        assert_eq!(cfg.timing_func_type, TIMING_FUNC_TYPE_ACCELERATE_DECELERATE);
        assert_eq!(cfg.duration, 0.25);
        assert!(cfg.repeat_forever);
        // The key is the 8th token, exactly as the C++ index parse.
        assert_eq!(cfg.animation_key, "v2,cubic,0.2,0,0,1");
        assert_eq!(AnimationConfig::parse("0 0 1 0 0 0 0 key1").animation_key, "key1");
        assert_eq!(cfg.native_v2.kind, "cubic");
        assert_eq!(cfg.native_v2.values, vec![0.2, 0.0, 0.0, 1.0]);
        assert!(cfg.supports(PROP_KEY_OPACITY));
        assert!(!cfg.supports("zIndex"));
        let short = AnimationConfig::parse("1 0 0.3 0.8 1.5");
        assert_eq!(short.animation_type, ANIMATION_TYPE_SPRING);
        assert_eq!((short.delay, short.repeat_forever), (0.0, false));
        assert!(NativeAnimationV2::parse(&["v2".to_string()]).values.is_empty());
    }

    #[test]
    fn timing_curves_follow_the_arkui_table() {
        assert_eq!(timing_curve(TIMING_FUNC_TYPE_LINEAR), ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR);
        assert_eq!(timing_curve(TIMING_FUNC_TYPE_ACCELERATE), ArkUI_AnimationCurve_ARKUI_CURVE_FAST_OUT_LINEAR_IN);
        assert_eq!(timing_curve(TIMING_FUNC_TYPE_DECELERATE), ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR_OUT_SLOW_IN);
        assert_eq!(timing_curve(TIMING_FUNC_TYPE_ACCELERATE_DECELERATE), ArkUI_AnimationCurve_ARKUI_CURVE_EASE);
    }
}
