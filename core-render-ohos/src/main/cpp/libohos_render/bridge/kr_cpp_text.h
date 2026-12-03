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

#ifndef CORE_RENDER_OHOS_BRIDGE_KR_CPP_TEXT_H
#define CORE_RENDER_OHOS_BRIDGE_KR_CPP_TEXT_H

// C++ service the Rust input views (crates/kr-views/src/input/*) need from
// the island that stays in C++: the business text post processor registered
// through the public KRRegisterTextPostProcessorAdapter API. Hidden
// visibility like the other kr_cpp_* bridges.

#include <stdbool.h>
#include <stdint.h>

#include "libohos_render/api/include/Kuikly/Kuikly.h"
#include "libohos_render/api/include/Kuikly/KRJSON.h"
#include "kr_bridge.h"

#if defined(__GNUC__)
#define KRCPP_TEXT_INTERNAL __attribute__((visibility("hidden")))
#else
#define KRCPP_TEXT_INTERNAL
#endif

#ifdef __cplusplus
extern "C" {
#endif

// `kuikly::text::RunTextPostProcessor(name, text, spans)`: runs the adapter
// registered through `KRRegisterTextPostProcessorAdapter` and returns an OWNED
// KRJSON array (KRJSON_INVALID when no adapter is registered or it produced no
// span). Each element is an object:
//   { "type": 0 (text) | 1 (image), "text": UTF-8 text or image src,
//     "raw": raw literal of an image span ("" when the adapter used the
//            legacy append without a raw literal),
//     "width": float, "height": float }
// MainThread. `name` / `text` are UTF-8 and valid for the call.
KRCPP_TEXT_INTERNAL uint64_t KRCppText_RunPostProcessor(const char *name, const char *text_utf8);

#ifdef __cplusplus
}
#endif

#endif  // CORE_RENDER_OHOS_BRIDGE_KR_CPP_TEXT_H
