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

//! Host-test link stubs for the ArkUI symbols the page root references
//! (the kr-views stubs live in an archive member the host test binary does
//! not pull in). The device build links the real NDK.

#![allow(non_snake_case)]

use kr_ffi::bindings::arkui::{
    ArkUI_IntOffset, ArkUI_NodeContentEvent, ArkUI_NodeContentHandle, ArkUI_NodeHandle,
};
use std::os::raw::{c_char, c_int, c_void};

#[no_mangle]
pub extern "C" fn OH_ArkUI_QueryModuleInterfaceByName(_: c_int, _: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeUtils_GetLayoutPositionInWindow(
    _: ArkUI_NodeHandle,
    _: *mut ArkUI_IntOffset,
) -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_AddNode(_: ArkUI_NodeContentHandle, _: ArkUI_NodeHandle) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_RemoveNode(_: ArkUI_NodeContentHandle, _: ArkUI_NodeHandle) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_SetUserData(_: ArkUI_NodeContentHandle, _: *mut c_void) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_GetUserData(_: ArkUI_NodeContentHandle) -> *mut c_void {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContent_RegisterCallback(
    _: ArkUI_NodeContentHandle,
    _: Option<unsafe extern "C" fn(*mut ArkUI_NodeContentEvent)>,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContentEvent_GetEventType(_: *mut ArkUI_NodeContentEvent) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn OH_ArkUI_NodeContentEvent_GetNodeContentHandle(
    _: *mut ArkUI_NodeContentEvent,
) -> ArkUI_NodeContentHandle {
    std::ptr::null_mut()
}
