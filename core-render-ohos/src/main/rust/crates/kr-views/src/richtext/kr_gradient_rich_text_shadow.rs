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

//! Port of `expand/components/richtext/gradient_richtext/KRGradientRichTextShadow.{h,cpp}`:
//! the `KRRichTextShadow` subclass that paints the whole text with the
//! `backgroundImage` gradient. The overrides live in
//! [`super::kr_rich_text_shadow::KRRichTextShadow`] behind
//! `ShadowVariant::Gradient`:
//!
//! - `SetProp("backgroundImage")` parses the gradient instead of storing
//!   the prop (a parse failure clears it);
//! - `CalculateRenderViewSize` measures once, records the size, measures
//!   again so the second pass can size the shader from the recorded box;
//! - `DidBuildTextStyle` installs the shader brush once the box is known.

use std::sync::Arc;

use super::kr_rich_text_shadow::{KRRichTextShadow, ShadowVariant};

/// `KRGradientRichTextShadow`.
pub struct KRGradientRichTextShadow;

impl KRGradientRichTextShadow {
    /// `std::make_shared<KRGradientRichTextShadow>()`.
    pub fn create() -> Arc<KRRichTextShadow> {
        KRRichTextShadow::create_gradient()
    }

    /// Whether `shadow` behaves as the gradient subclass.
    pub fn is(shadow: &KRRichTextShadow) -> bool {
        shadow.variant() == ShadowVariant::Gradient
    }
}
