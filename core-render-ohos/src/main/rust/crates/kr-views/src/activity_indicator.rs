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

//! Port of `expand/components/ActivityIndicator/KRActivityIndicatorAnimationView.{h,cpp}`
//! (the registered `KRActivityIndicatorView`: a rotating image driven by
//! `OH_ArkUI_AnimateTo`) and of the plain `KRActivityIndicatorView.{h,cpp}`
//! (a `LOADING_PROGRESS` node; unregistered, like the C++).

use std::any::Any;
use std::ffi::CString;
use std::os::raw::c_void;
use std::ptr;
use std::sync::{Arc, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::{to_string, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;

use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const STYLE: &str = "style";
const WHITE_STYLE: &str = "white";
const ROTATE_TIMES_PER_CYCLE: u32 = 3;
const TOTAL_DURATION: f32 = 1200.0;
/// `{0.3, 0.3, 0.4} * 1200` truncated to the `int32_t` the NDK takes.
const DURATIONS: [i32; 3] = [
    (0.3 * TOTAL_DURATION) as i32,
    (0.3 * TOTAL_DURATION) as i32,
    (0.4 * TOTAL_DURATION) as i32,
];
const MIN_FRAME_RATE: u32 = 10;
const MAX_FRAME_RATE: u32 = 120;
const EXPECTED_FRAME_RATE: u32 = 60;
const ANIMATION_ITERATIONS: i32 = 1;

const GRAY_IMAGE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAJYAAACWCAMAAAAL34HQAAAAS1BMVEUAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADmYDp0AAAAGXRSTlMAJk0zQGZzBCITGh8OCggXSTotRDEqXVVqQNv4pgAABP9JREFUeNrs2ctyozAQheHTGKEbEtgk2O//pJOaSSjUQUiAqGHhb+vNX6ZpjIy3t6vTlshqXItT9JdyuBBHkyt1KZooXIammevMl6UZi6ugAK7iP2ZJ83iYI1m+bT1Ku72aL6/b3iyt6IvSKGpovlX7sgx961BQ30zqPVkdTQyKsc2M2p7laMahlKqZEXJzlqIZg1JEM3fbmqVpTqGUJvBy27IkhVDKqwn027I6CqiCsxXqtmR5ChmUQizruSXLUqhFMSPr+szPailkUY5hWUJmZykKOTAlp+uem6WLThbXNkyblyWJkSjqzrKqvCxDIY2ypGBdJifLUUihtE+WNUazzl0O3JN1PWJZ5y4HrmNZL5/KkopCHifoWVedytIU6nAG92JdOpJ18nLgbnxJxF5f08vh7CURf9n3RZeDGUYx9gpLFMvq145GTNbDsDWKlHFIqMU/T5OxJMTaQZLKeBg6yz6NVk0GB3C6Ca0du6WXgzSZd+lDzN0kuCFcXWuHlCq1HHTuDSFHERgVGB8siSdi+GwpCaZV2XdEJ7hKI/TBfqTGtWvfhbfEecSQ+K120akfscpG51129FubyGLGDxle6OkSeqySU5eNDFVmVicWPS1mXPW9tKba1HgZyc7KF3lEjWJZrzHT3obhQyOD1F2ngyhvaJnKWhDc3aMA2VGMxopBxIwPHKYVxRisuouoXuIYQ1EdEuxTxDw9DpCWYpRDkvwYRcRwznelkcXVIqLFbpIiOolcuhKLHthN0yLrsYUaF9cEdutogWqxkbydn6WxgxvOvYhGYh/zPG/krcN+FIxYjQMMG6pD5F1MKlnqz1AtcVTb/1R5HCItG6qDupq9Om7DXwo93t7e3gqQVPfVor4miZK0pQirEdJDtWLQKMYpWqFcUFUl6GJVlDDrkkOVMEiUoShBYUJVEqEITUkaP+oqqUYRlpIsfvRVUo8iKMPVs/60c7Y7DoJAFKVAguInFN7/VTfpbqnedTRt6jA/PE9wVLzKMCD0IQod8kIDQmicSv34SP1UX1xcXHxGm+7zHLys0shg9C/BySkkuawLQUzZrZv1giSjSNlavWb4Ykl3/HxQIU31Ari7zfofsfZygb/rDWLdxZU+6E2amktRY9IEQ8WFu2bWBKbeMud01xS23qJw1iSh3hK60RRzU6/hoNEU0VVsz6AGe+ixIcUPHzazdO83s7TE7HVa/1PYB5mt9afbHlRuZWXsH8kxNEpRWgmuItqCYWora8lBVfB2wcTThIdD/u4V4IJdEDlaFjEg5o2SyM0uCQtfn1PK3n2nwROJumCGre6bNa9rj+ZB7L/TDosk/YvdtE92+271ptATdb/uveZhpDX0pLC1a/LzsqMpRHdCq/U+AbT6p4FZ4MnG9JPoig+8iNksyMxt/CPerHLrk1mQmDc93MDq9VTMCt4tIj1YBUdo8W6oSaDlFaHFuv1oAiujKC3OzVqOCAdCiyskGiJJCS2mkBgtMO5rMYVEJsKB0GLYZEqEA63FtyXXgNakDrRYQqIFq6SOtFhCImI47GqxbY6HzLqpXS22owTo8U5r0SFx0t3q1L4W2zEVGX7g97V4DvXAN7F9X2s4Kbgy5PuuFseBMfhnmtWh1pnH6yA+PMZVp461zj2MCOm9hxglteijmzhBLSnAhEwKMH2VAkz2pQClETGsCkmCKGU3UValSCnoCV5cbPIDQR5TIrqY83gAAAAASUVORK5CYII=";
const WHITE_IMAGE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAJYAAACWCAMAAAAL34HQAAAAb1BMVEUAAAD///////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////8v0wLRAAAAJHRSTlMATWZZv5mM2UUHIDM+FBo4JgwrEVJ9qDCHbbd0XejRx5D2sZ/haBjGAAAFg0lEQVR42uzZW5eaMBSG4W9TMEfOHaxOFUfz/39ju9oZS5AQDnGVC59Lr94VN1tAvLxsXaGJdIFtSTn9wVNsSEp3W+ridMexGQV1bGe+NHVobAVZsBX/MUvkUaTXZKVS1gjtcDK/nd6XZklOv3GJoBLzqVmWpejTHgE15m63JKuiO4VguOmg+VkZdaQBD6uDidlZnOgZx3UyXe9zsyR1cYTyYWV9ZPOyBNkCnpblNi9rT086rauxqTlZNdlyhPLd2No5WZpsGYI5G9u36VkZ2TTC0cZ2EpOzONnSsGve9jY1qyCbQkjyw1g+5LQsQT0CQb0ZWzMtS5GtQFjiZGx6SlZKNo7Qvhnb2ZPlWA7BtcYW+bMk2TTCU/0lUfqyBCdbjSe4GdvOl1WRbY9nyPpLohjPKqlH4Cneje06/viak03iOQQztnzsYb8OuhzyS3xuE44h1N+pY69G1KTlkOWcuErhsWN/XRUGHHsX49iLJD7hNivV034qf7C7S4YHVW/ox167ka3EA6EmXqU/Wcf5INCX9E/L/ZKSU1eFB8XUC0K0zBITeuqT6ThiRE4dXKAn45OvCMX6mgq2Q+8m1S0bO4taU18Nl+/s0Y/UOfUtRmnnvIs9PZKerJ5zJNBRnu9VKUYJ7fiJlkSzshQbFHN0pI354ybg83koSjiGypLCqWXDbgU65CFJDhITlLKqZGl9ktMwDreIubzVCEBU5CIx4sJc2p9YTXJyURj1xpySEuvk5FTBg8fM5VpjBaHJhWfwEtGZOVywgvKMlVf6gzlkWKwkh73AVFXDBq0Ye0mDdI05KB5cE1isWjZUfeJwfnpWgQWyy3O/RCWwjLoymww38jrFct9a1rHDCnvq4BKrlO//RqwRof4MrQTWkslXVQ0EWfN5iRDULj63N8JC/YfCGi8vLy8BiCg5xoOOSSQQUqHJQRewqSYe0SgEk3IawVOrKvZQwarIo9MlmtijEQiDkwfHXRR7RQiiIK8CX5LYK0EQmrw0vhxjryOCoAm2nvWrXbtZchSEogB85RYUoPEnwVJLF/3+TzlVdoeBO9iMUUoWfttkccqQo8LN9EfMdMlnWhCZ1mmuN59cb9W32+32Gc1GLqYmr62ReuLf+i6fjSRluDVns+1WCe5geWxS6p77Hhls6b4Yp+TlG+Cq4P/Cq48LmpEH4LWHK3rmQfLKo6hu4RseFx7cyS++gV13zDmMfEvfXXYojHzTpC47Qmd8y5e8buBA8i3YXTieIXjYXPujc8b8372ja8uyPTzMonnQOPj1IVao4osJV83B0Z8mvKgUONQsfkyR31VJ/CHVzkGpeCxGapgJa4r0H1rVobEyzamZfrkSjhJ+odHRHhnCo0t+bIDoRuFgsYtlmQMji7QgCgWUEa7enSE1jBn3Ecqgq9w14EktZFERtfCMfz9AtsIa3tD3+mgcltZ83wY/FeGrVTPL5irQIyPDwxHt+lIY/tpT+BC+KWQWKltavsio9QE9ifVeDyVzlO8rgb4CEpEkFbOrmzmM7RL0PSGJbiQL3l565rHfR0JBCih8BfweCwb0NZBATVL1KhZLGfQ94HwTidVALBZopCVxupKkmiEeCyT6NJxMBcohHouWhAErTTksEIkV7tQBTvWi5fCKxNoqiQ7OtAifhHis1TNlSeiNcojHgiJhScwk1gDxWOlLYiCpJojG2i6JGs7CSKx6T6wX+io4C+kshD2xoEnVXaNfDt2+WAp9ia6WhF2xaEkUaVqrh72xoEjTXK1wPPfHqtP8EwHJw9/OWFAmqnmba4FPYkGV6Am16td1VcFnseBp1nJo4Wy6aTTAjljEQ+sHpBOPlYtMY5HX11yQl/1ckK2RbHgbSRmx225ZpbKblBn9grdb0B9tgZ0KTsLMSAAAAABJRU5ErkJggg==";

/// `KRActivityIndicatorAnimationView`: a `NODE_IMAGE` rotated by three
/// chained `animateTo` runs per 360 degrees, restarted on every
/// `NODE_IMAGE_ON_COMPLETE` with a successful loading status.
pub struct KRActivityIndicatorAnimationView {
    base: ViewBase,
}

impl KRActivityIndicatorAnimationView {
    /// A fresh view; use [`KRActivityIndicatorAnimationView::create`] to
    /// wire the hooks.
    pub fn new() -> KRActivityIndicatorAnimationView {
        KRActivityIndicatorAnimationView { base: ViewBase::new() }
    }

    /// Builds a view wired to its `Arc`.
    pub fn create() -> Arc<KRActivityIndicatorAnimationView> {
        let view = Arc::new(KRActivityIndicatorAnimationView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRActivityIndicatorAnimationView>`.
    pub fn of(view: &dyn View) -> Option<&KRActivityIndicatorAnimationView> {
        (view as &dyn Any).downcast_ref::<KRActivityIndicatorAnimationView>()
    }

    /// `SetStyle`: the gray spinner image, or the white one.
    fn set_style(&self, style: &str) {
        let src = if style == WHITE_STYLE { WHITE_IMAGE } else { GRAY_IMAGE };
        set_node_image_src(self.base.node(), src);
    }

    /// `FireOnImageCompleteEvent`: the endless 3-step rotation chain.
    fn fire_on_image_complete_event(&self) {
        // 表示加载状态，0表示数据加载成功，1表示解码成功, 先返回0，再返回1
        // 当visibility(false)时，只会返回0，因此需要判断是否为0
        // Loading status: 0 = data loaded, 1 = decoded (0 then 1); with
        // visibility(false) only 0 arrives, so 0 is the trigger.
        let Some(root) = self.base.root() else { return };
        let context = root.ui_context_handle();
        // SAFETY: plain NDK call.
        let option = unsafe { OH_ArkUI_AnimateOption_Create() };
        // SAFETY: `option` was just created.
        unsafe {
            OH_ArkUI_AnimateOption_SetIterations(option, ANIMATION_ITERATIONS);
            OH_ArkUI_AnimateOption_SetCurve(option, ArkUI_AnimationCurve_ARKUI_CURVE_LINEAR);
            OH_ArkUI_AnimateOption_SetPlayMode(option, ArkUI_AnimationPlayMode_ARKUI_ANIMATION_PLAY_MODE_NORMAL);
            OH_ArkUI_AnimateOption_SetExpectedFrameRateRange(
                option,
                &mut ArkUI_ExpectedFrameRateRange {
                    min: MIN_FRAME_RATE,
                    max: MAX_FRAME_RATE,
                    expected: EXPECTED_FRAME_RATE,
                },
            );
        }
        let Some(hooks) = self.base.hooks() else {
            // SAFETY: nothing was handed to ArkUI.
            unsafe { OH_ArkUI_AnimateOption_Dispose(option) };
            return;
        };
        let state = Box::new(SpinState {
            weak: Arc::downgrade(&hooks),
            context,
            option,
            index: 0,
        });
        start_spin(state);
    }
}

impl Default for KRActivityIndicatorAnimationView {
    fn default() -> Self {
        Self::new()
    }
}

/// `MyUserData`: one rotation chain; lives until its view is gone.
struct SpinState {
    weak: Weak<dyn ViewHooks>,
    context: *mut c_void,
    option: *mut ArkUI_AnimateOption,
    index: u32,
}

unsafe impl Send for SpinState {}

fn set_rotation(node: Node, angle: f32) {
    // {x, y, z, angle, view_distance}
    node::set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_ROTATE,
        &node::nums(&[node::num(0.0), node::num(0.0), node::num(1.0), node::num(angle), node::num(0.0)]),
    );
}

/// Releases a finished chain (the C++ `free(userData)`); the option goes
/// with it.
unsafe fn free_spin(state: *mut c_void) {
    // SAFETY: the box was created in `fire_on_image_complete_event` and is
    // consumed here once.
    let state = unsafe { Box::from_raw(state as *mut SpinState) };
    if !state.option.is_null() {
        // SAFETY: the option was created for this chain.
        unsafe { OH_ArkUI_AnimateOption_Dispose(state.option) };
    }
}

unsafe extern "C" fn on_spin_update(user_data: *mut c_void) {
    // SAFETY: the box lives while the animation runs.
    let state = unsafe { &*(user_data as *const SpinState) };
    if let Some(hooks) = state.weak.upgrade() {
        let angle = (state.index + 1) as f32 / ROTATE_TIMES_PER_CYCLE as f32 * 360.0;
        set_rotation(hooks.base().node(), angle);
    }
}

unsafe extern "C" fn on_spin_complete(user_data: *mut c_void) {
    // SAFETY: the box lives while the animation runs.
    let state = unsafe { &mut *(user_data as *mut SpinState) };
    // start next iteration
    state.index = (state.index + 1) % ROTATE_TIMES_PER_CYCLE;
    let Some(hooks) = state.weak.upgrade() else {
        free_spin(user_data);
        return;
    };
    if state.index == 0 {
        // reset angle
        set_rotation(hooks.base().node(), 0.0);
    }
    // SAFETY: the option belongs to this chain.
    unsafe { OH_ArkUI_AnimateOption_SetDuration(state.option, DURATIONS[state.index as usize]) };
    animate_spin(state);
}

/// `animateTo(handle, option, update, complete)` for a running chain.
fn animate_spin(state: &mut SpinState) {
    let user_data = state as *mut SpinState as *mut c_void;
    let mut update = ArkUI_ContextCallback {
        userData: user_data,
        callback: Some(on_spin_update),
    };
    let mut complete = ArkUI_AnimateCompleteCallback {
        type_: ArkUI_FinishCallbackType_ARKUI_FINISH_CALLBACK_REMOVED,
        callback: Some(on_spin_complete),
        userData: user_data,
    };
    let Some(animate_to) = node::animate_api().animateTo else {
        return;
    };
    // SAFETY: `state` outlives the callbacks (freed in `on_spin_complete`).
    unsafe {
        animate_to(
            state.context as ArkUI_ContextHandle,
            state.option,
            &mut update,
            &mut complete,
        );
    }
}

/// `animate_api->animateTo(handle, option, update, complete)` with the
/// duration of step `index`.
fn start_spin(state: Box<SpinState>) {
    // The chain owns the state until `on_spin_complete` frees it.
    let state = Box::into_raw(state);
    // SAFETY: the option was created for this chain.
    unsafe {
        OH_ArkUI_AnimateOption_SetDuration((*state).option, DURATIONS[(*state).index as usize]);
        animate_spin(&mut *state);
    }
}

/// `NODE_IMAGE_SRC` from a data URI.
fn set_node_image_src(node: Node, src: &str) {
    let src = CString::new(src).unwrap_or_default();
    let item = ArkUI_AttributeItem {
        value: ptr::null(),
        size: 0,
        string: src.as_ptr(),
        object: ptr::null_mut(),
    };
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_IMAGE_SRC, &item);
}

/// `kuikly::util::UpdateLoadingProgressNodeColor`.
fn set_loading_progress_color(node: Node, color: u32) {
    node::set_attribute(
        node,
        ArkUI_NodeAttributeType_NODE_LOADING_PROGRESS_COLOR,
        &node::nums(&[node::num_u(color)]),
    );
}

/// Whether the image event reports a successful load (`IsImageLoadSuccessStatus`).
fn is_image_load_success(event: *mut ArkUI_NodeEvent) -> bool {
    if event.is_null() {
        return false;
    }
    // SAFETY: the event is live for the callback.
    let component = unsafe { OH_ArkUI_NodeEvent_GetNodeComponentEvent(event) };
    if component.is_null() {
        return false;
    }
    // SAFETY: the component event is live for the callback.
    unsafe { (*component).data[0].i32_ == 0 }
}

impl ViewHooks for KRActivityIndicatorAnimationView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_IMAGE)
    }

    fn did_init(&self) {
        self.base.register_event(ArkUI_NodeEventType_NODE_IMAGE_ON_COMPLETE);
        self.set_style(WHITE_STYLE);
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, _event: Option<RenderCallback>) -> bool {
        if key == STYLE {
            self.set_style(&to_string(value));
            return true;
        }
        false
    }

    /// The node is inset by 2 so the rotation never clips.
    fn set_render_view_frame(&self, frame: &kr_core::view::Rect) {
        let inset = 2.0;
        node::set_frame(
            self.base.node(),
            &kr_core::view::Rect::new(
                frame.x - inset,
                frame.y - inset,
                frame.width + 2.0 * inset,
                frame.height + 2.0 * inset,
            ),
        );
    }

    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        if event_type == ArkUI_NodeEventType_NODE_IMAGE_ON_COMPLETE && is_image_load_success(event) {
            self.fire_on_image_complete_event();
        }
    }
}

/// `KRActivityIndicatorView`: a system `LOADING_PROGRESS` node (gray or
/// white). Not registered by `ComponentsRegisterEntry.h`.
pub struct KRActivityIndicatorView {
    base: ViewBase,
}

impl KRActivityIndicatorView {
    pub fn new() -> KRActivityIndicatorView {
        KRActivityIndicatorView { base: ViewBase::new() }
    }

    pub fn create() -> Arc<KRActivityIndicatorView> {
        let view = Arc::new(KRActivityIndicatorView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.base.bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    fn set_style(&self, style: &str) {
        set_loading_progress_color(self.base.node(), if style == WHITE_STYLE { 0xFFFFFFFF } else { 0xFF979797 });
    }
}

impl Default for KRActivityIndicatorView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRActivityIndicatorView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_LOADING_PROGRESS)
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, _event: Option<RenderCallback>) -> bool {
        if key == STYLE {
            self.set_style(&to_string(value));
            return true;
        }
        false
    }

    /// The node is inset by 4.
    fn set_render_view_frame(&self, frame: &kr_core::view::Rect) {
        let inset = 4.0;
        node::set_frame(
            self.base.node(),
            &kr_core::view::Rect::new(
                frame.x - inset,
                frame.y - inset,
                frame.width + 2.0 * inset,
                frame.height + 2.0 * inset,
            ),
        );
    }
}

/// The `View` delegation of a `ViewBase`-only view: every entry
/// forwards to `self.base`. Views with extra `View` behaviour write
/// `impl View for T { base_view_body!(); ... }`.
#[macro_export]
macro_rules! base_view_body {
    () => {
            fn set_root_view(&self, root: RootPtr, instance_id: &str) {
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
            fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>) {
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
    };
}

/// `impl View for $ty` with only the [`base_view_body!`] entries.
macro_rules! base_view_impl {
    ($ty:ty) => {
        impl View for $ty {
            crate::base_view_body!();
        }
    };
}

base_view_impl!(KRActivityIndicatorAnimationView);
base_view_impl!(KRActivityIndicatorView);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_truncate_like_the_cpp_floats() {
        assert_eq!(DURATIONS, [360, 360, 480]);
    }

    #[test]
    fn null_event_is_not_a_successful_load() {
        assert!(!is_image_load_success(ptr::null_mut()));
    }
}
