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

//! Port of `expand/components/base/KRBasePropsHandler`: every common prop
//! (`frame`, background, border, opacity, clip, visibility, enabled,
//! accessibility, z-index, shadow, transform, animation, ...) applied to the
//! ArkUI node with the same attribute calls, plus the animation queue.

use std::collections::HashSet;
use std::os::raw::c_void;
use std::ptr;
use std::sync::{Arc, Mutex, Weak};

use kr_core::callback::RenderCallback;
use kr_core::value::{to_ascii_string, to_double, to_int, Arg};
use kr_core::view::{Rect, View};
use kr_json::Json;
use kr_util::convert_to_hex_color;

use crate::animation::NodeAnimation;
use crate::node::{self, BorderRadiuses, Node};
use crate::view::ViewBase;

pub const BACKGROUND_COLOR: &str = "backgroundColor";
pub const FRAME: &str = "frame";
pub const BORDER_RADIUS: &str = "borderRadius";
pub const BORDER: &str = "border";
pub const BACKGROUND_IMAGE: &str = "backgroundImage";
pub const TRANSFORM: &str = "transform";
pub const OPACITY: &str = "opacity";
pub const VISIBILITY: &str = "visibility";
pub const OVERFLOW: &str = "overflow";
pub const Z_INDEX: &str = "zIndex";
pub const TOUCH_ENABLE: &str = "touchEnable";
pub const ACCESSIBILITY: &str = "accessibility";
pub const ACCESSIBILITY_ROLE: &str = "accessibilityRole";
pub const ACCESSIBILITY_INFO: &str = "accessibilityInfo";
pub const BOX_SHADOW: &str = "boxShadow";
pub const ANIMATION: &str = "animation";
pub const ANIMATION_COMPLETION: &str = "animationCompletion";
pub const CLIP_PATH: &str = "clipPath";

#[derive(Default)]
struct PropsState {
    node: Node,
    context: *mut c_void,
    frame: Rect,
    css_transform: String,
    css_overflow: i32,
    z_index: i32,
    force_overflow: bool,
    did_set_animation: bool,
    has_clip_path: bool,
    content_clip_suspended: bool,
    initialized_animation_properties: HashSet<String>,
}

#[derive(Default)]
struct AnimationQueue {
    current: Option<Arc<NodeAnimation>>,
    queue: Vec<Arc<NodeAnimation>>,
}

/// `KRBasePropsHandler`.
pub struct BasePropsHandler {
    view: Option<Weak<dyn View>>,
    res_mgr: *mut c_void,
    state: Mutex<PropsState>,
    animations: Mutex<AnimationQueue>,
    completion: Mutex<Option<RenderCallback>>,
}

// Node / context / resource manager are main-thread C++ handles.
unsafe impl Send for BasePropsHandler {}
unsafe impl Sync for BasePropsHandler {}

/// Owned frame prop word: the Kotlin side sends the four floats as a
/// string's bytes (`memcpy(&frame, s.data(), s.size())` in C++).
pub fn frame_from_string(s: &str) -> Rect {
    frame_from_bytes(s.as_bytes())
}

/// Same from the raw `KRJSON_STRING` bytes (`JsonRef::as_bytes`).
pub fn frame_from_bytes(bytes: &[u8]) -> Rect {
    let f = |i: usize| -> f32 {
        if i + 4 <= bytes.len() {
            f32::from_le_bytes(bytes[i..i + 4].try_into().expect("4 bytes"))
        } else {
            0.0
        }
    };
    Rect::new(f(0), f(4), f(8), f(12))
}

impl BasePropsHandler {
    pub fn new(view: Option<Weak<dyn View>>, node: Node, context: *mut c_void, res_mgr: *mut c_void) -> BasePropsHandler {
        BasePropsHandler {
            view,
            res_mgr,
            state: Mutex::new(PropsState {
                node,
                context,
                ..PropsState::default()
            }),
            animations: Mutex::new(AnimationQueue::default()),
            completion: Mutex::new(None),
        }
    }

    /// `GetNode`.
    pub fn node(&self) -> Node {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).node
    }

    /// `GetFrame`.
    pub fn frame(&self) -> Rect {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).frame
    }

    /// `GetUIContext`.
    pub fn ui_context(&self) -> *mut c_void {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).context
    }

    /// `GetZIndex`.
    pub fn z_index(&self) -> i32 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).z_index
    }

    /// `isAnimationNode`: the view has run (or runs) an animation.
    pub fn is_animation_node(&self) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).did_set_animation
    }

    /// `SetProp`: animated while an animation is being configured.
    pub fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        if self.try_add_current_animation_operation(key, value) {
            return true;
        }
        self.set_prop_without_animation(key, value, event)
    }

    /// `SetPropWithoutAnimation`.
    pub fn set_prop_without_animation(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.node.is_null() {
            return false;
        }
        let node = state.node;
        state.initialized_animation_properties.insert(key.to_owned());
        match key {
            // Background colour.
            BACKGROUND_COLOR => {
                node::set_background_color(node, convert_to_hex_color(&to_ascii_string(value)));
                true
            }
            // Corner radius; a non-zero radius forces clipping of children.
            BORDER_RADIUS => {
                let radii = BorderRadiuses::parse(&to_ascii_string(value));
                node::set_border_radius(node, radii);
                state.force_overflow = !radii.is_all_zero();
                drop(state);
                self.apply_content_clip();
                true
            }
            // Border: "width style color".
            BORDER => {
                node::set_border(node, &to_ascii_string(value));
                true
            }
            FRAME => {
                if let Some(frame) = value.and_then(|v| v.string_bytes()).map(frame_from_bytes) {
                    drop(state);
                    self.reset_transform_if_need();
                    node::set_frame(node, &frame);
                    self.state.lock().unwrap_or_else(|p| p.into_inner()).frame = frame;
                    let transform = self.css_transform();
                    if !transform.is_empty() {
                        self.update_transform(&transform);
                    }
                    return true;
                }
                false
            }
            // Background gradient.
            BACKGROUND_IMAGE => {
                node::set_background_image(node, &to_ascii_string(value));
                true
            }
            // transform (rotate, translate, scale, skew) with anchor.
            TRANSFORM => {
                state.css_transform = to_ascii_string(value);
                let transform = state.css_transform.clone();
                drop(state);
                self.update_transform(&transform);
                true
            }
            // Opacity.
            OPACITY => {
                node::set_opacity(node, to_double(value));
                true
            }
            // Visibility.
            VISIBILITY => {
                node::set_visibility(node, to_int(value));
                true
            }
            // Clip children.
            OVERFLOW => {
                state.css_overflow = to_int(value);
                drop(state);
                self.apply_content_clip();
                true
            }
            // z-index.
            Z_INDEX => {
                state.z_index = to_int(value);
                node::set_z_index(node, state.z_index);
                true
            }
            // Disable gestures.
            TOUCH_ENABLE => {
                node::set_enabled(node, value.is_some_and(|v| v.to_bool(true)));
                true
            }
            // Accessibility text.
            ACCESSIBILITY => {
                node::set_accessibility_text(node, &to_ascii_string(value));
                true
            }
            // Accessibility role.
            ACCESSIBILITY_ROLE => {
                node::set_accessibility_role(node, &to_ascii_string(value));
                true
            }
            // Accessibility actions ("<clickable> <longClickable>").
            ACCESSIBILITY_INFO => {
                node::set_accessibility_actions(node, &to_ascii_string(value), self.res_mgr);
                true
            }
            // Box shadow.
            BOX_SHADOW => {
                node::set_box_shadow(node, &to_ascii_string(value));
                true
            }
            // Animation config string: add (non-empty) or commit (empty).
            ANIMATION => {
                drop(state);
                self.set_node_animation(&to_ascii_string(value));
                true
            }
            // Animation completion callback.
            ANIMATION_COMPLETION => {
                *self.completion.lock().unwrap_or_else(|p| p.into_inner()) = event;
                true
            }
            // Clip path.
            CLIP_PATH => {
                let command = node::convert_to_path_command(&to_ascii_string(value));
                state.has_clip_path = !command.is_empty();
                let frame = state.frame;
                node::set_clip_path(node, frame.width, frame.height, &command);
                let has_clip_path = state.has_clip_path;
                drop(state);
                if !has_clip_path {
                    self.apply_content_clip();
                }
                true
            }
            _ => false,
        }
    }

    /// `PrepareFirstAnimationProperty`: materialise the platform default
    /// once so ArkUI has an interpolation start value.
    pub fn prepare_first_animation_property(&self, key: &str) {
        let initialized = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.node.is_null() {
                return;
            }
            !state.initialized_animation_properties.insert(key.to_owned())
        };
        if initialized {
            return;
        }
        if key == OPACITY {
            let v = Json::double(1.0);
            self.set_prop_without_animation(key, Some(v.as_ref()), None);
        } else if key == TRANSFORM {
            let v = Json::string("0.0|1.0 1.0|0.0 0.0|0.5 0.5|0.0 0.0|0.0 0.0");
            self.set_prop_without_animation(key, Some(v.as_ref()), None);
        }
    }

    fn css_transform(&self) -> String {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).css_transform.clone()
    }

    /// `ApplyContentClip`.
    fn apply_content_clip(&self) {
        let (node, suspended, overflow, has_clip_path) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (
                state.node,
                state.content_clip_suspended,
                state.css_overflow,
                state.has_clip_path,
            )
        };
        if node.is_null() || has_clip_path {
            return;
        }
        let clip = if suspended { 0 } else { overflow };
        node::set_overflow(node, clip);
    }

    /// `SetContentClipSuspended`: selection handles reach outside the
    /// frame; suspend clipping only while they do.
    pub fn set_content_clip_suspended(&self, suspended: bool) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.node.is_null() || state.content_clip_suspended == suspended {
                return;
            }
            state.content_clip_suspended = suspended;
        }
        self.apply_content_clip();
    }

    /// `ResetProp`: restore the platform default of a common prop.
    pub fn reset_prop(&self, key: &str) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.node.is_null() {
            return false;
        }
        let node = state.node;
        match key {
            BACKGROUND_COLOR => {
                node::set_background_color(node, 0x00000000);  // transparent
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_BACKGROUND_COLOR);
                true
            }
            BORDER_RADIUS => {
                state.force_overflow = false;
                node::set_border_radius(node, BorderRadiuses::default());
                if !state.content_clip_suspended && !state.has_clip_path {
                    node::set_overflow(node, 0);
                    node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_CLIP);
                }
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_BORDER_RADIUS);
                true
            }
            BORDER => {
                node::set_border(node, "0 solid 0");
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_BORDER_WIDTH);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_BORDER_COLOR);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_BORDER_STYLE);
                true
            }
            FRAME => {
                state.frame = Rect::default();
                node::set_frame(node, &Rect::default());
                true
            }
            BACKGROUND_IMAGE => {
                // Reset to "no gradient, transparent".
                node::set_background_image(node, "8,0 0,0 1");
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_LINEAR_GRADIENT);
                true
            }
            TRANSFORM => {
                state.css_transform.clear();
                drop(state);
                self.reset_transform_if_need();
                let node = self.node();
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_TRANSFORM_CENTER);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_TRANSFORM);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ROTATE);
                true
            }
            OPACITY => {
                node::set_opacity(node, 1.0);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_OPACITY);
                true
            }
            VISIBILITY => {
                node::set_visibility(node, 1);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_VISIBILITY);
                true
            }
            OVERFLOW => {
                state.css_overflow = 0;
                if !state.content_clip_suspended && !state.has_clip_path {
                    node::set_overflow(node, 0);
                    node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_CLIP);
                }
                true
            }
            Z_INDEX => {
                state.z_index = 0;
                node::set_z_index(node, 0);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_Z_INDEX);
                true
            }
            TOUCH_ENABLE => {
                node::set_enabled(node, true);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ENABLED);
                true
            }
            ACCESSIBILITY => {
                node::set_accessibility_text(node, "");
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_TEXT);
                true
            }
            ACCESSIBILITY_ROLE => {
                // ROLE, MODE and GROUP together: MODE=DISABLED (none) and
                // GROUP=1 (a concrete role) must both go back to default.
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ROLE);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_MODE);
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_GROUP);
                true
            }
            ACCESSIBILITY_INFO => {
                // ACTIONS and DESCRIPTION: the hint text must not linger.
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_ACTIONS);
                node::reset_attribute(
                    node,
                    kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_ACCESSIBILITY_DESCRIPTION,
                );
                true
            }
            BOX_SHADOW => {
                node::set_box_shadow(node, "0 0 0 0 1");
                node::reset_attribute(node, kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_CUSTOM_SHADOW);
                false
            }
            ANIMATION => {
                drop(state);
                self.set_node_animation("");
                true
            }
            CLIP_PATH => {
                state.has_clip_path = false;
                node::set_clip_path(node, 0.0, 0.0, "");
                drop(state);
                self.apply_content_clip();
                true
            }
            _ => false,
        }
    }

    /// `ResetTransformIfNeed`: a frame change resets the transform to the
    /// default matrix so the next update recomputes against the new size.
    fn reset_transform_if_need(&self) {
        let transform = self.css_transform();
        if !transform.is_empty() {
            self.update_transform("0|1 1|0 0|0.5 0.5|0 0");
        }
    }

    /// `UpdateTransform`: the matrix is sized in px of the current frame.
    fn update_transform(&self, css_transform: &str) {
        if css_transform.is_empty() {
            return;
        }
        let node = self.node();
        let frame = self.frame();
        let dpi = node::dpi();
        node::set_transform(node, css_transform, (frame.width * dpi, frame.height * dpi));
    }

    /// `SetNodeAnimation(view, animationStr)`.
    fn set_node_animation(&self, animation: &str) {
        if animation.is_empty() {
            self.commit_animations();
            return;
        }
        let view = self.view.as_ref().and_then(Weak::upgrade);
        let Some(view) = view else { return };
        let anim = NodeAnimation::new(animation, Arc::downgrade(&view));
        let weak_view = self.view.clone();
        anim.set_end_callback(Arc::new(move |animation: Arc<NodeAnimation>, finished: bool, key: &str, animation_key: &str| {
            let Some(view) = weak_view.as_ref().and_then(Weak::upgrade) else { return };
            let Some(base) = ViewBase::of(view.as_ref()) else { return };
            let Some(props) = base.props() else { return };
            props.on_animation_completion(animation.clone(), finished, key, animation_key);
            props.remove_animation(&animation);
        }));
        self.add_animation(anim);
    }

    /// `AddAnimation`.
    pub fn add_animation(&self, animation: Arc<NodeAnimation>) {
        let mut queue = self.animations.lock().unwrap_or_else(|p| p.into_inner());
        if queue.queue.iter().any(|a| Arc::ptr_eq(a, &animation)) {
            return;
        }
        queue.current = Some(animation.clone());
        queue.queue.push(animation);
        drop(queue);
        self.state.lock().unwrap_or_else(|p| p.into_inner()).did_set_animation = true;
    }

    /// `CommitAnimations`: commit every queued animation.
    pub fn commit_animations(&self) {
        let animations: Vec<Arc<NodeAnimation>> = {
            let mut queue = self.animations.lock().unwrap_or_else(|p| p.into_inner());
            queue.current = None;
            queue.queue.clone()
        };
        for animation in animations {
            animation.commit_operations();
        }
    }

    /// `RemoveAnimation`.
    pub fn remove_animation(&self, animation: &Arc<NodeAnimation>) -> bool {
        let mut queue = self.animations.lock().unwrap_or_else(|p| p.into_inner());
        let Some(index) = queue.queue.iter().position(|a| Arc::ptr_eq(a, animation)) else {
            return false;
        };
        queue.queue.remove(index);
        if queue.current.as_ref().is_some_and(|c| Arc::ptr_eq(c, animation)) {
            queue.current = None;
        }
        true
    }

    /// `RemoveAllAnimations`: cancel, then drop the queue (view reuse).
    pub fn remove_all_animations(&self) {
        let mut queue = self.animations.lock().unwrap_or_else(|p| p.into_inner());
        for animation in &queue.queue {
            animation.cancel_operations(&[]);
        }
        queue.queue.clear();
        queue.current = None;
    }

    /// `OnAnimationCompletion`: `animationCompletion` callback params.
    pub fn on_animation_completion(&self, _animation: Arc<NodeAnimation>, finished: bool, prop_key: &str, animation_key: &str) {
        let callback = self.completion.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(callback) = callback else { return };
        let mut params = Json::object();
        if finished {
            params.object_put("finish", &Json::int(1));
        }
        params.object_put("attr", &Json::string_utf16(&kr_util::ascii_to_utf16(prop_key)));
        params.object_put(
            "animationKey",
            &Json::string_utf16(&kr_util::ascii_to_utf16(animation_key)),
        );
        callback(params);
    }

    /// `tryAddCurrentAnimationOperation`: while an animation is being
    /// configured, supported props become its operations.
    fn try_add_current_animation_operation(&self, key: &str, value: Arg<'_>) -> bool {
        let queue = self.animations.lock().unwrap_or_else(|p| p.into_inner());
        let Some(current) = queue.current.clone() else { return false };
        if !current.is_prop_supported(key) {
            return false;
        }
        // ArkUI replaces an in-flight interpolation per property; delayed
        // snaps have not reached ArkUI yet, so older handlers must drop
        // their timers.
        for animation in &queue.queue {
            if !Arc::ptr_eq(animation, &current) {
                animation.cancel_operations(&[key]);
            }
        }
        current.add_operation(key, value);
        true
    }

    /// `OnDestroy`.
    pub fn on_destroy(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.node = ptr::null_mut();
        state.context = ptr::null_mut();
        *self.completion.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_word_lays_out_four_le_floats() {
        let frame = Rect::new(1.0, 2.0, 30.5, 40.25);
        let bytes = [
            frame.x.to_le_bytes(),
            frame.y.to_le_bytes(),
            frame.width.to_le_bytes(),
            frame.height.to_le_bytes(),
        ]
        .concat();
        // SAFETY: the bytes are the C++ memcpy layout, not UTF-8.
        let s = unsafe { String::from_utf8_unchecked(bytes) };
        assert_eq!(frame_from_string(&s), frame);
    }

    #[test]
    fn props_without_node_are_ignored() {
        let props = BasePropsHandler::new(None, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let v = Json::int(1);
        assert!(!props.set_prop(OPACITY, Some(v.as_ref()), None));
        assert!(!props.reset_prop(OPACITY));
        assert!(!props.is_animation_node());
    }
}
