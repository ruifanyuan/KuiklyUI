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

//! Port of `expand/components/richtext/gradient_richtext/KRGradientRichTextView.{h,cpp}`:
//! the `KRRichTextView` subclass whose `ToSetProp` drops `backgroundImage`
//! (the gradient is the text fill, handled by the shadow). The override is
//! the `gradient` flag of [`super::kr_rich_text_view::KRRichTextView`].

use std::sync::Arc;

use super::kr_rich_text_view::KRRichTextView;

/// `KRGradientRichTextView`.
pub struct KRGradientRichTextView;

impl KRGradientRichTextView {
    /// `std::make_shared<KRGradientRichTextView>()`.
    pub fn create() -> Arc<KRRichTextView> {
        KRRichTextView::create_gradient()
    }
}
