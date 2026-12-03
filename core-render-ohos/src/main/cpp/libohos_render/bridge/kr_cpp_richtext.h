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

// Rich text C++ <-> Rust bridge (hidden visibility, internal to libkuikly.so).
// The rich text views / shadows / font adapter registry live in Rust
// (crates/kr-views/src/richtext); these entry points serve the C++ callers
// that remain: `KRRegisterFontAdapter` (api/src/Kuikly.cpp) and the text
// editor's emoji pixmap cache facade.

#ifndef CORE_RENDER_OHOS_BRIDGE_KR_CPP_RICHTEXT_H
#define CORE_RENDER_OHOS_BRIDGE_KR_CPP_RICHTEXT_H

#include <cstdint>

#include "libohos_render/api/include/Kuikly/Kuikly.h"

namespace kr_bridge {

// `KRFontAdapterManager::RegisterFontAdapter` (Rust backend).
__attribute__((visibility("hidden"))) void RegisterFontAdapter(KRFontAdapter adapter, const char *fontFamily);

}  // namespace kr_bridge

#endif  // CORE_RENDER_OHOS_BRIDGE_KR_CPP_RICHTEXT_H
