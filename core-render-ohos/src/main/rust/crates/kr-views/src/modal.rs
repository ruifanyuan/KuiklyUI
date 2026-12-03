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

//! Port of `expand/components/modal/KRModalView.{h,cpp}`: a `KRView` that
//! detaches itself from its parent and shows its node as a native dialog.

use std::any::Any;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kr_core::callback::RenderCallback;
use kr_core::value::Arg;
use kr_core::view::View;
use kr_json::Json;
use kr_ffi::bindings::arkui::*;

use crate::kr_view::{delegate_kr_view_hooks, delegate_kr_view_view, KRView};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const ON_WILL_DISMISS: &str = "onWillDismiss";

/// `gModalMap`: dialog user data (the view tag) -> the live modal view.
static MODAL_MAP: OnceLock<Mutex<HashMap<i32, Weak<dyn View>>>> = OnceLock::new();

fn modal_map() -> &'static Mutex<HashMap<i32, Weak<dyn View>>> {
    MODAL_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ModalState {
    on_will_dismiss: Option<RenderCallback>,
}

/// `KRModalView`.
pub struct KRModalView {
    kr_view: KRView,
    state: Mutex<ModalState>,
    /// `dialogNode_`.
    dialog: AtomicPtr<c_void>,
}

impl KRModalView {
    /// A fresh modal view; use [`KRModalView::create`] to wire the hooks.
    pub fn new() -> KRModalView {
        KRModalView {
            kr_view: KRView::new(),
            state: Mutex::new(ModalState { on_will_dismiss: None }),
            dialog: AtomicPtr::new(ptr::null_mut()),
        }
    }

    /// Builds a `KRModalView` whose `KRView` base is bound to this `Arc`.
    pub fn create() -> Arc<KRModalView> {
        let view = Arc::new(KRModalView::new());
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.kr_view.base().bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    /// `dynamic_pointer_cast<KRModalView>`.
    pub fn of(view: &dyn View) -> Option<&KRModalView> {
        (view as &dyn Any).downcast_ref::<KRModalView>()
    }

    /// `FireDismissEvent`: `onWillDismiss({reason})`.
    fn fire_dismiss_event(&self, reason: i32) {
        let callback = self.state.lock().unwrap_or_else(|p| p.into_inner()).on_will_dismiss.clone();
        if let Some(callback) = callback {
            let mut map = Json::object();
            map.object_put("reason", &Json::int(reason as i64));
            callback(map);
        }
    }
}

impl Default for KRModalView {
    fn default() -> Self {
        Self::new()
    }
}

/// `GetDialogNodeApi()`.
fn dialog_api() -> &'static ArkUI_NativeDialogAPI_1 {
    static API: OnceLock<usize> = OnceLock::new();
    let address = *API.get_or_init(|| {
        let name = CString::new("ArkUI_NativeDialogAPI_1").expect("static name");
        // SAFETY: queries the dialog module interface by its documented name.
        unsafe {
            OH_ArkUI_QueryModuleInterfaceByName(ArkUI_NativeAPIVariantKind_ARKUI_NATIVE_DIALOG, name.as_ptr())
                as usize
        }
    });
    // SAFETY: the module interface lives for the process (main thread use).
    unsafe { &*(address as *const ArkUI_NativeDialogAPI_1) }
}

/// The `registerOnWillDismissWithUserData` callback: always block the
/// system dismiss and hand the reason to `onWillDismiss`.
unsafe extern "C" fn on_dialog_will_dismiss(event: *mut ArkUI_DialogDismissEvent) {
    if event.is_null() {
        return;
    }
    // SAFETY: the event is live for the callback.
    unsafe {
        let ctx = OH_ArkUI_DialogDismissEvent_GetUserData(event) as isize as i32;
        let reason = OH_ArkUI_DialogDismissEvent_GetDismissReason(event);
        OH_ArkUI_DialogDismissEvent_SetShouldBlockDismiss(event, true);
        let view = modal_map().lock().unwrap_or_else(|p| p.into_inner()).get(&ctx).and_then(Weak::upgrade);
        if let Some(view) = view {
            if let Some(modal) = KRModalView::of(view.as_ref()) {
                modal.fire_dismiss_event(reason);
            }
        }
    }
}

/// `DidMoveToParentView` continuation (16 ms later): create and show the
/// dialog around the view's node.
fn show_dialog(view: &KRModalView) {
    let api = dialog_api();
    // SAFETY: dialog calls run on the main thread with a fresh handle.
    unsafe {
        let Some(create) = api.create else { return };
        let dialog = create();
        view.dialog.store(dialog as *mut c_void, Ordering::SeqCst);
        if let Some(enable) = api.enableCustomStyle {
            enable(dialog, true);
        }
        if let Some(enable) = api.enableCustomAnimation {
            enable(dialog, true);
        }
        if let Some(set) = api.setModalMode {
            set(dialog, false);
        }
        if let Some(set) = api.setAutoCancel {
            set(dialog, false);
        }
        if let Some(set) = api.setContentAlignment {
            set(dialog, ArkUI_Alignment_ARKUI_ALIGNMENT_TOP_START as i32, 0.0, 0.0);
        }
        if let Some(set) = api.setContent {
            set(dialog, view.base().node());
        }
        if let Some(register) = api.registerOnWillDismissWithUserData {
            register(
                dialog,
                view.base().view_tag() as isize as usize as *mut c_void,
                Some(on_dialog_will_dismiss),
            );
        }
        if let Some(show) = api.show {
            show(dialog, false);
        }
    }
}

impl ViewHooks for KRModalView {
    delegate_kr_view_hooks!(kr_view);

    fn base(&self) -> &ViewBase {
        self.kr_view.base()
    }

    fn reuse_enable(&self) -> bool {
        false
    }

    /// `SetProp`: `onWillDismiss`, then `KRView::SetProp`.
    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        if key == ON_WILL_DISMISS {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).on_will_dismiss = event.clone();
        }
        ViewHooks::set_prop(&self.kr_view, key, value, event)
    }

    /// `DidMoveToParentView`: leave the parent, then show as a dialog on
    /// the next main loop iteration.
    fn did_move_to_parent_view(&self) {
        ViewHooks::did_move_to_parent_view(&self.kr_view);
        self.kr_view.to_remove_from_super_view();

        let tag = self.base().view_tag();
        let weak = self.base().self_weak();
        if let Some(weak) = &weak {
            modal_map().lock().unwrap_or_else(|p| p.into_inner()).insert(tag, weak.clone());
        }
        kr_thread::main_thread::run_on_main_thread(
            Box::new(move || {
                let Some(view) = weak.as_ref().and_then(Weak::upgrade) else { return };
                if let Some(modal) = KRModalView::of(view.as_ref()) {
                    show_dialog(modal);
                }
            }),
            16,
        );
    }

    /// `OnDestroy`: tear the dialog down before the node goes away.
    fn on_destroy(&self) {
        ViewHooks::on_destroy(&self.kr_view);
        let dialog = self.dialog.load(Ordering::SeqCst) as ArkUI_NativeDialogHandle;
        if !dialog.is_null() {
            let api = dialog_api();
            // SAFETY: the handle was created by `show_dialog` and is used once.
            unsafe {
                if let Some(register) = api.registerOnWillDismiss {
                    register(dialog, None);
                }
                if let Some(remove) = api.removeContent {
                    remove(dialog);
                }
                if let Some(close) = api.close {
                    close(dialog);
                }
                if let Some(dispose) = api.dispose {
                    dispose(dialog);
                }
            }
        }
        modal_map().lock().unwrap_or_else(|p| p.into_inner()).remove(&self.base().view_tag());
        self.dialog.store(ptr::null_mut(), Ordering::SeqCst);
    }
}

impl View for KRModalView {
    delegate_kr_view_view!(kr_view);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismiss_carries_the_reason() {
        let view = KRModalView::new();
        let got = Arc::new(Mutex::new(None));
        let sink = got.clone();
        view.state.lock().unwrap_or_else(|p| p.into_inner()).on_will_dismiss =
            Some(Arc::new(move |data: Json| {
                *sink.lock().unwrap_or_else(|p| p.into_inner()) =
                    data.as_ref().get("reason").map(|v| v.to_int(-1));
            }));
        view.fire_dismiss_event(2);
        assert_eq!(*got.lock().unwrap_or_else(|p| p.into_inner()), Some(2));
    }
}
