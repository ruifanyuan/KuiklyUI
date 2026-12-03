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

#include "libohos_render/bridge/kr_cpp_richtext.h"

#include <memory>
#include <string>

extern "C" {
// Rust (crates/kuikly_rust/src/bridge/richtext.rs).
__attribute__((visibility("hidden"))) void KRBridge_Richtext_RegisterFontAdapter(KRFontAdapter adapter,
                                                                                  const char *fontFamily);
}

namespace kr_bridge {

void RegisterFontAdapter(KRFontAdapter adapter, const char *fontFamily) {
    KRBridge_Richtext_RegisterFontAdapter(adapter, fontFamily);
}

}  // namespace kr_bridge
