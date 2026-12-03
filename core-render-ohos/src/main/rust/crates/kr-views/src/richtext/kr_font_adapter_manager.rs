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

//! Port of `expand/components/richtext/KRFontAdapterManager.{h,cpp}`: the
//! process-wide registry behind the public `KRRegisterFontAdapter`. C++
//! reaches it through `bridge/kr_cpp_richtext.cpp`
//! (`KRBridge_Richtext_RegisterFontAdapter`).

use std::collections::HashMap;
use std::os::raw::c_char;
use std::sync::{OnceLock, RwLock};

/// `KRFontDataDeallocator`.
pub type KRFontDataDeallocator = unsafe extern "C" fn(data: *mut c_char);

/// `KRFontAdapter`: returns a font source path / URL, or fills
/// `font_buffer` / `len` / `deallocator` with an in-memory font.
pub type KRFontAdapter = unsafe extern "C" fn(
    font_family: *const c_char,
    font_buffer: *mut *mut c_char,
    len: *mut usize,
    deallocator: *mut Option<KRFontDataDeallocator>,
) -> *mut c_char;

static ADAPTERS: OnceLock<RwLock<HashMap<String, KRFontAdapter>>> = OnceLock::new();

fn adapters() -> &'static RwLock<HashMap<String, KRFontAdapter>> {
    ADAPTERS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// `KRFontAdapterManager` (process singleton; the functions are the
/// instance methods).
pub struct KRFontAdapterManager;

impl KRFontAdapterManager {
    /// `RegisterFontAdapter(adapter, fontFamily)`: null family or adapter
    /// is ignored; a later registration replaces the earlier one.
    pub fn register_font_adapter(adapter: Option<KRFontAdapter>, font_family: Option<&str>) {
        let (Some(adapter), Some(font_family)) = (adapter, font_family) else { return };
        adapters()
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(font_family.to_owned(), adapter);
    }

    /// `AllAdapters()`: a snapshot of the registry.
    pub fn all_adapters() -> HashMap<String, KRFontAdapter> {
        adapters()
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// `KRBridge_Richtext_RegisterFontAdapter` body (exported from
/// `kuikly_rust`): `family` is a UTF-8 C string valid for the call.
///
/// # Safety
/// `family` must be a valid C string or NULL.
pub unsafe fn bridge_register_font_adapter(adapter: Option<KRFontAdapter>, family: *const c_char) {
    let family = if family.is_null() {
        None
    } else {
        // SAFETY: the caller guarantees a valid C string.
        Some(unsafe { std::ffi::CStr::from_ptr(family) }.to_string_lossy().into_owned())
    };
    KRFontAdapterManager::register_font_adapter(adapter, family.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn probe(
        _: *const c_char,
        _: *mut *mut c_char,
        _: *mut usize,
        _: *mut Option<KRFontDataDeallocator>,
    ) -> *mut c_char {
        std::ptr::null_mut()
    }

    #[test]
    fn registry_ignores_nulls_and_replaces_by_family() {
        KRFontAdapterManager::register_font_adapter(Some(probe), Some("ProbeFont"));
        KRFontAdapterManager::register_font_adapter(None, Some("NullAdapter"));
        KRFontAdapterManager::register_font_adapter(Some(probe), None);
        let all = KRFontAdapterManager::all_adapters();
        assert!(all.contains_key("ProbeFont"));
        assert!(!all.contains_key("NullAdapter"));
        KRFontAdapterManager::register_font_adapter(Some(probe), Some("ProbeFont"));
        assert_eq!(KRFontAdapterManager::all_adapters().len(), all.len());
    }
}
