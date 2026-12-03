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

#include "libohos_render/bridge/kr_cpp_text.h"

#include "libohos_render/api/src/KRTextPostProcessor.h"

uint64_t KRCppText_RunPostProcessor(const char *name, const char *text_utf8) {
    std::vector<kuikly::text::KRTextPostProcessSpan> spans;
    if (!kuikly::text::RunTextPostProcessor(name ? name : "", text_utf8 ? text_utf8 : "", spans)) {
        return KRJSON_INVALID;
    }
    KRJSON array = KRJSONNewArray();
    if (array == KRJSON_INVALID) {
        return KRJSON_INVALID;
    }
    for (const auto &span : spans) {
        KRJSON item = KRJSONNewObject();
        KRJSONObjectPut(item, "type", 4, KRJSONNewInt32(static_cast<int32_t>(span.type)));
        KRJSONObjectPut(item, "text", 4, KRJSONNewString(span.text_or_src.data(), span.text_or_src.size()));
        KRJSONObjectPut(item, "raw", 3, KRJSONNewString(span.raw_literal.data(), span.raw_literal.size()));
        KRJSONObjectPut(item, "width", 5, KRJSONNewFloat(span.width));
        KRJSONObjectPut(item, "height", 6, KRJSONNewFloat(span.height));
        KRJSONArrayAppend(array, item);
        KRJSONRelease(item);
    }
    return array;
}
