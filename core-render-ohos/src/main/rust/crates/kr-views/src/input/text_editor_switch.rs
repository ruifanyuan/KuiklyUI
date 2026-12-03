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

//! Port of `expand/components/input/KRTextEditorSwitch.{h,cpp}`: the global
//! switch selecting the new `ARKUI_NODE_TEXT_EDITOR` text area and the
//! runtime probe deciding whether the API 24 entry points exist on the
//! running system. The three `KR*` C entry points that used to live in the
//! C++ TU are exported from `kuikly_rust::bridge::knative` and delegate here.

use std::sync::atomic::{AtomicI32, Ordering};

/// `g_kr_use_new_text_input_component` (default 0: the legacy area view).
static USE_NEW_TEXT_INPUT_COMPONENT: AtomicI32 = AtomicI32::new(0);

/// `KRSetUseNewTextInputComponent`.
pub fn set_use_new_text_input_component(value: i32) {
    USE_NEW_TEXT_INPUT_COMPONENT.store(value, Ordering::SeqCst);
}

/// `KRGetUseNewTextInputComponent`.
pub fn get_use_new_text_input_component() -> i32 {
    USE_NEW_TEXT_INPUT_COMPONENT.load(Ordering::SeqCst)
}

/// `KRIsTextEditorRuntimeAvailable`: the API 24 entry points resolved (the
/// C++ compared three weakly linked symbols against NULL) and the device
/// reports API >= 24. The probe reads addresses only; nothing is called.
pub fn is_text_editor_runtime_available() -> bool {
    super::text_editor_api().is_some() && super::sdk_api_version() >= 24
}

/// The `KRTextAreaView` creator closure: the new text area view only when
/// both the runtime probe and the global switch say so.
pub fn use_text_editor_area_view() -> bool {
    is_text_editor_runtime_available() && get_use_new_text_input_component() == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_defaults_off_and_round_trips() {
        let before = get_use_new_text_input_component();
        set_use_new_text_input_component(0);
        assert_eq!(get_use_new_text_input_component(), 0);
        // Without the API 24 symbols (host) the probe never enables the view.
        assert!(!use_text_editor_area_view());
        set_use_new_text_input_component(1);
        assert_eq!(get_use_new_text_input_component(), 1);
        set_use_new_text_input_component(before);
    }
}
