/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2025 Tencent. All rights reserved.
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

// S2 public C API backends that stay C++: the adapter registrations (image,
// log, color, font) and the text post processor. The module registration
// (`KRRenderModuleRegister*`, `KRRenderModuleDoCallback`, ...) and the view
// prop handlers (`KRRenderViewSetExternalPropHandler*`,
// `KRRenderViewGetNodeHandle`) are exported by Rust
// (kuikly_rust/src/bridge/{capi_modules,external}.rs) with the same names
// and signatures.

#include "libohos_render/api/include/Kuikly/Kuikly.h"

#include <cstdint>
#include <mutex>
#include <string>
#include <vector>

#include "KRTextPostProcessor.h"
#include "libohos_render/adapter/KRRenderAdapterManager.h"
#include "libohos_render/bridge/kr_bridge.h"
#include "libohos_render/bridge/kr_cpp_richtext.h"
#include "libohos_render/expand/components/image/KRImageAdapterManager.h"

#ifdef __cplusplus
extern "C" {
#endif

// 不透明 builder 结构体定义。内存所有权细节见 Kuikly.h 头注释。
// 仅在 KRTextPostProcessorAdapter 回调期间作为栈对象存在，回调返回后立即析构，
// 自动回收所有 std::string 内存——业务侧无需也无法主动 free。
struct KRTextProcessedResultBuilder_ {
    std::vector<kuikly::text::KRTextPostProcessSpan> spans;
};

#ifdef __cplusplus
}
#endif

namespace {

class BridgeLogAdapter : public IKRLogAdapter {
 public:
    explicit BridgeLogAdapter(KRLogAdapter adapter) : adapter_(adapter) {
        // blank
    }
    void LogInfo(const std::string &tag, const std::string &msg) override {
        if (adapter_) {
            adapter_(KRLogLevelInfo, tag.c_str(), msg.c_str());
        }
    }
    void LogDebug(const std::string &tag, const std::string &msg) override {
        if (adapter_) {
            adapter_(KRLogLevelDebug, tag.c_str(), msg.c_str());
        }
    }
    void LogError(const std::string &tag, const std::string &msg) override {
        if (adapter_) {
            adapter_(KRLogLevelError, tag.c_str(), msg.c_str());
        }
    }

 private:
    KRLogAdapter adapter_;
};

}  // namespace

#ifdef __cplusplus
extern "C" {
#endif

void KRRegisterFontAdapter(KRFontAdapter adapter, const char *fontFamily) {
    kr_bridge::RegisterFontAdapter(adapter, fontFamily);
}

void KRRegisterImageAdapter(KRImageAdapter adapter) {
    KRImageAdapterManager::GetInstance()->RegisterImageAdapter(adapter);
}

void KRRegisterImageAdapterV2(KRImageAdapterV2 adapter) {
    KRImageAdapterManager::GetInstance()->RegisterImageAdapterV2(adapter);
}

// 新增适配器 ImageAdapterV3
void KRRegisterImageAdapterV3(KRImageAdapterV3 adapter) {
    KRImageAdapterManager::GetInstance()->RegisterImageAdapterV3(adapter);
}

// KRLogLevelInfo / KRLogLevelDebug / KRLogLevelError are exported by Rust
// (crates/kuikly_rust/src/bridge/knative.rs) as read-only data symbols.
void KRRegisterLogAdapter(KRLogAdapter adapter) {
    auto bridge = std::make_shared<BridgeLogAdapter>(adapter);
    KRRenderAdapterManager::GetInstance().RegisterLogAdapter(std::dynamic_pointer_cast<IKRLogAdapter>(bridge));
}

void KRRegisterColorAdapter(KRColorAdapterParseColor adapter) {
    class BridgedColorParseAdapter : public IKRColorParseAdapter {
     public:
        explicit BridgedColorParseAdapter(KRColorAdapterParseColor parser) : parser_(parser) {
            // blank
        }
        std::int64_t GetHexColor(const std::string &colorStr) override {
            return parser_ ? parser_(colorStr.c_str()) : 0;
        }

     private:
        KRColorAdapterParseColor parser_;
    };
    if (adapter) {
        KRRenderAdapterManager::GetInstance().RegisterColorAdapter(
            std::make_shared<BridgedColorParseAdapter>(adapter));
    } else {
        KRRenderAdapterManager::GetInstance().RegisterColorAdapter(nullptr);
    }
}

// KRDisableViewReuse() and the flag it sets are owned by Rust.
// =====================================================================
// Text Post Processor Adapter implementation
// =====================================================================
namespace {
// 注册表：进程级单 adapter 存储位。
// 初始化阶段偶发写入 + 运行期高频读取，使用普通 mutex 即可。
std::mutex &TextPostProcessorMutex() {
    static std::mutex m;
    return m;
}

KRTextPostProcessorAdapter &TextPostProcessorAdapterSlot() {
    static KRTextPostProcessorAdapter adapter = nullptr;
    return adapter;
}
}  // namespace

void KRRegisterTextPostProcessorAdapter(KRTextPostProcessorAdapter adapter) {
    std::lock_guard<std::mutex> guard(TextPostProcessorMutex());
    TextPostProcessorAdapterSlot() = adapter;
}

void KRTextProcessedResultAppendTextSpan(KRTextProcessedResultBuilder builder, const char *text) {
    if (!builder || !text) {
        return;
    }
    kuikly::text::KRTextPostProcessSpan span;
    span.type = kuikly::text::KRTextPostProcessSpan::Type::kText;
    span.text_or_src = text;  // std::string 拷贝构造，立即落库
    builder->spans.push_back(std::move(span));
}

void KRTextProcessedResultAppendImageSpan(KRTextProcessedResultBuilder builder, const char *src, float width,
                                          float height) {
    if (!builder || !src || src[0] == '\0') {
        return;
    }
    kuikly::text::KRTextPostProcessSpan span;
    span.type = kuikly::text::KRTextPostProcessSpan::Type::kImage;
    span.text_or_src = src;
    // raw_literal 留空：调用方未声明 raw 字面量，编辑后差分回写阶段无法精准还原。
    span.width = width;
    span.height = height;
    builder->spans.push_back(std::move(span));
}

void KRTextProcessedResultAppendImageSpanWithRaw(KRTextProcessedResultBuilder builder, const char *src,
                                                 const char *raw_literal, float width, float height) {
    if (!builder || !src || src[0] == '\0') {
        return;
    }
    kuikly::text::KRTextPostProcessSpan span;
    span.type = kuikly::text::KRTextPostProcessSpan::Type::kImage;
    span.text_or_src = src;
    if (raw_literal && raw_literal[0] != '\0') {
        // std::string 拷贝，回调返回后业务可任意释放/复用入参缓冲区。
        span.raw_literal = raw_literal;
    }
    span.width = width;
    span.height = height;
    builder->spans.push_back(std::move(span));
}

#ifdef __cplusplus
}
#endif

// SDK 内部派发桥（仅供 core-render-ohos 内部调用，定义在 namespace 内、不在 extern "C" 块）。
namespace kuikly {
namespace text {

bool RunTextPostProcessor(const std::string &name, const std::string &text,
                          std::vector<KRTextPostProcessSpan> &out_spans) {
    KRTextPostProcessorAdapter adapter = nullptr;
    {
        std::lock_guard<std::mutex> guard(TextPostProcessorMutex());
        adapter = TextPostProcessorAdapterSlot();
    }
    if (!adapter) {
        return false;
    }
    // builder 是栈对象，回调返回即析构；其内部 std::string 自动释放。
    KRTextProcessedResultBuilder_ builder;
    const char *processor_name = name.empty() ? nullptr : name.c_str();
    adapter(processor_name, text.c_str(), /*reserved=*/nullptr, &builder);
    if (builder.spans.empty()) {
        return false;
    }
    out_spans = std::move(builder.spans);
    return true;
}

}  // namespace text
}  // namespace kuikly
