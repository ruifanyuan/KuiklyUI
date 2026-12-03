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

#ifndef CORE_RENDER_OHOS_BRIDGE_KR_CPP_IMAGE_H
#define CORE_RENDER_OHOS_BRIDGE_KR_CPP_IMAGE_H

// C++ services the Rust image / APNG views (crates/kr-views/src/image.rs,
// apng.rs) need from islands that stay in C++: the business image adapters
// registered through the public KRRegisterImageAdapter* API
// (KRImageAdapterManager + KRRenderAdapterManager). Hidden visibility like
// the other kr_cpp_* bridges.

#include <stdbool.h>
#include <stdint.h>

#include "libohos_render/api/include/Kuikly/Kuikly.h"
#include "kr_bridge.h"

#if defined(__GNUC__)
#define KRCPP_IMAGE_INTERNAL __attribute__((visibility("hidden")))
#else
#define KRCPP_IMAGE_INTERNAL
#endif

#ifdef __cplusplus
extern "C" {
#endif

// `KRImageAdapterManager::GetAdapterV3()`: 1 when a V3 adapter handled `src`
// (it may report the result later through `callback`), otherwise 0 (and when
// no V3 adapter is registered). `params_json` is a BORROWED word
// (INVALID -> no image params); the adapter's own KRAnyData is released here.
KRCPP_IMAGE_INTERNAL int32_t KRCppImage_AdapterV3(const void *context, const char *src, uint64_t params_json,
                                                  KRSetImageCallback callback);

// `KRImageAdapterManager::GetAdapterV2()`, same contract without params.
KRCPP_IMAGE_INTERNAL int32_t KRCppImage_AdapterV2(const void *context, const char *src,
                                                  KRSetImageCallback callback);

// Applies the result of the V1 adapter (`GetAdapter()`) synchronously:
// `apply(ctx, descriptor, nullptr)` when the adapter returned a descriptor,
// `apply(ctx, nullptr, src)` when it returned a new src. The adapter's
// deallocator runs right after `apply`, as the C++ view did. Returns 0 when
// no V1 adapter is registered, 1 otherwise.
typedef void (*KRCppImageApplyV1)(void *ctx, ArkUI_DrawableDescriptor *descriptor, const char *src);
KRCPP_IMAGE_INTERNAL int32_t KRCppImage_AdapterV1(const char *src, KRCppImageApplyV1 apply, void *ctx);

// A `KRImageLoadOption` crossing the boundary field by field.
// In: `src_type` (`KRImageSrcType`), `src`, `params_json` (BORROWED word or
// INVALID); `resources` is the page's `NativeResourceManager *` (or NULL).
// `KRRenderAdapterManager::GetInstance().GetImageAdapter()` (the
// C++ `IKRImageAdapter`) may rewrite the option; the rewritten values are
// handed back as: `src_type` (in place), `src_out` (a copy the caller frees
// with KRBridge_StringFree; NULL when unchanged), `tint_color_out` (copy,
// NULL when empty) and `resource_drawable` (borrowed from the resource
// manager / adapter).
typedef struct KRCppImageLoadOption {
    int32_t src_type;
    const char *src;
    char *src_out;
    char *tint_color_out;
    ArkUI_DrawableDescriptor *resource_drawable;
} KRCppImageLoadOption;
KRCPP_IMAGE_INTERNAL void KRCppImage_ConvertLoadOption(void *resources, KRCppImageLoadOption *option,
                                                       uint64_t params_json);

#ifdef __cplusplus
}
#endif

#endif  // CORE_RENDER_OHOS_BRIDGE_KR_CPP_IMAGE_H
