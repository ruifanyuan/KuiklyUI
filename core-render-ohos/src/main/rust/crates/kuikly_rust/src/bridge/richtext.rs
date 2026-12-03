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

//! Rich text island (`bridge/kr_cpp_richtext.{h,cpp}` calls this): the
//! public `KRRegisterFontAdapter` backend. The custom emoji pixmap cache is
//! owned by `kr_views::richtext` and has no C++ facade any more.

use std::os::raw::c_char;

use kr_views::richtext::kr_font_adapter_manager;

/// `KRBridge_Richtext_RegisterFontAdapter`: `KRRegisterFontAdapter` body.
///
/// # Safety
/// `font_family` a UTF-8 C string (or NULL) valid for the call.
#[no_mangle]
pub unsafe extern "C-unwind" fn KRBridge_Richtext_RegisterFontAdapter(
    adapter: Option<kr_font_adapter_manager::KRFontAdapter>,
    font_family: *const c_char,
) {
    // SAFETY: as documented.
    unsafe { kr_font_adapter_manager::bridge_register_font_adapter(adapter, font_family) }
}

