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

//! Port of `expand/components/input/KRTextAreaView.{h,cpp}`: the legacy
//! multi-line input on `ARKUI_NODE_TEXT_AREA`. Everything but the
//! `lineHeight` prop comes from [`KRTextFieldView`] in `InputKind::Area`
//! mode.

use std::any::Any;
use std::sync::{Arc, Weak};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::{to_double, Arg};
use kr_core::view::View;
use kr_ffi::bindings::arkui::*;

use super::text_field_view::{InputKind, KRTextFieldView};
use super::LINE_HEIGHT;
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;
use crate::view_util;

/// `KRTextAreaView`.
pub struct KRTextAreaView {
    field: Arc<KRTextFieldView>,
}

impl KRTextAreaView {
    /// A fresh view; use [`KRTextAreaView::create`] to wire it.
    pub fn new() -> KRTextAreaView {
        KRTextAreaView { field: Arc::new(KRTextFieldView::with_kind(InputKind::Area)) }
    }

    /// Builds a view wired to its `Arc` (the field's base carries the hooks).
    pub fn create() -> Arc<KRTextAreaView> {
        let view = Arc::new(KRTextAreaView::new());
        KRTextFieldView::wire_self(&view.field);
        let weak: Weak<dyn View> = Arc::downgrade(&view) as Weak<dyn View>;
        let hooks: Weak<dyn ViewHooks> = Arc::downgrade(&view) as Weak<dyn ViewHooks>;
        view.field.base().bind(weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        self.field.base()
    }

    /// `dynamic_pointer_cast<KRTextAreaView>`.
    pub fn of(view: &dyn View) -> Option<&KRTextAreaView> {
        (view as &dyn Any).downcast_ref::<KRTextAreaView>()
    }
}

impl Default for KRTextAreaView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRTextAreaView {
    fn base(&self) -> &ViewBase {
        self.field.base()
    }

    fn create_node(&self) -> Node {
        node::create_node(ArkUI_NodeType_ARKUI_NODE_TEXT_AREA)
    }

    fn did_init(&self) {
        self.field.init();
    }

    fn on_destroy(&self) {
        self.field.destroy();
    }

    fn set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) -> bool {
        if key == LINE_HEIGHT {
            view_util::text_area_line_height(self.base().node(), to_double(value) as f32);
            return true;
        }
        self.field.handle_set_prop(key, value, event)
    }

    fn on_event(&self, event: *mut ArkUI_NodeEvent, event_type: u32) {
        self.field.handle_event(event, event_type);
    }

    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) -> bool {
        self.field.handle_call_method(method, params, callback)
    }
}

impl View for KRTextAreaView {
    fn set_root_view(&self, root: RootPtr, instance_id: &str) {
        self.base().set_root(root, instance_id);
    }
    fn set_view_name(&self, name: &str) {
        self.base().set_view_name(name);
    }
    fn view_name(&self) -> String {
        self.base().view_name()
    }
    fn set_view_tag(&self, tag: i32) {
        self.base().set_view_tag(tag);
    }
    fn view_tag(&self) -> i32 {
        self.base().view_tag()
    }
    fn instance_id(&self) -> String {
        self.base().instance_id()
    }
    fn to_init(&self) {
        self.base().to_init();
    }
    fn to_destroy(&self) {
        self.base().to_destroy();
    }
    fn to_insert_sub_render_view(&self, child: &dyn View, index: i32) {
        self.base().to_insert_sub_render_view(child, index);
    }
    fn to_remove_from_super_view(&self) {
        self.base().to_remove_from_super_view();
    }
    fn to_reuse(&self) {
        self.base().to_reuse();
    }
    fn can_reuse(&self) -> bool {
        self.base().can_reuse()
    }
    fn to_set_prop(&self, key: &str, value: Arg<'_>, event: Option<RenderCallback>) {
        self.base().to_set_prop(key, value, event);
    }
    fn set_event_sync(&self, event: &str, sync: bool) {
        if let Some(hooks) = self.base().hooks() {
            hooks.set_event_sync(event, sync);
        }
    }
    fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>) {
        self.base().set_shadow(shadow);
    }
    fn call_method(&self, method: &str, params: Arg<'_>, callback: Option<RenderCallback>) {
        self.base().call_method(method, params, callback);
    }
    fn on_status_bar_clicked(&self) {
        if let Some(hooks) = self.base().hooks() {
            hooks.on_status_bar_clicked();
        }
    }
    fn node(&self) -> usize {
        self.base().node() as usize
    }
    fn base(&self) -> Option<&dyn Any> {
        Some(self.base())
    }
    fn parent_view(&self) -> Option<Arc<dyn View>> {
        self.base().parent_view()
    }
}
