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

#ifndef CORE_RENDER_OHOS_BRIDGE_KR_BRIDGE_H
#define CORE_RENDER_OHOS_BRIDGE_KR_BRIDGE_H

// C boundary between the remaining C++ islands (S2 adapter backends,
// KRJSON) and the Rust renderer (../rust/crates/kuikly_rust). Only KRJSON
// words, scalars, UTF-8 `const char *` valid during the call, `void *`
// handles and `extern "C"` function pointers cross this line. The
// root view, views, modules, shadows, schedulers and the napi entry are
// Rust; their former `KRBridge_*` glue went with their C++ callers.

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Frees a NUL-terminated `char *` with the Rust allocator (the process
// allocator on OHOS). Rust callers release the `malloc` copies from
// `KRCppImage_ConvertLoadOption` through it.
void KRBridge_StringFree(char *s);

// ---- KRAnyData helpers (crates/kuikly_rust/src/bridge/any_data.rs) ----
// FromJson retains `json` (KRJSON_INVALID -> empty record, like KRAnyDataCreate());
// free the record with KRAnyDataDestroy. ToJson returns the borrowed word
// (KRJSON_INVALID when empty), valid while the record lives.
void *KRBridge_AnyDataFromJson(uint64_t json);
uint64_t KRBridge_AnyDataToJson(void *data);

#ifdef __cplusplus
}
#endif

#endif  // CORE_RENDER_OHOS_BRIDGE_KR_BRIDGE_H
