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

#include "libohos_render/bridge/kr_cpp_image.h"

#include <string>

#include "libohos_render/adapter/KRRenderAdapterManager.h"
#include "libohos_render/expand/components/image/KRImageAdapterManager.h"
#include "libohos_render/expand/components/image/KRImageLoadOption.h"

namespace {

char *CopyString(const std::string &s) {
    char *copy = static_cast<char *>(malloc(s.size() + 1));
    if (copy == nullptr) {
        return nullptr;
    }
    memcpy(copy, s.c_str(), s.size() + 1);
    return copy;
}

}  // namespace

int32_t KRCppImage_AdapterV3(const void *context, const char *src, uint64_t params_json,
                             KRSetImageCallback callback) {
    auto adapter = KRImageAdapterManager::GetInstance()->GetAdapterV3();
    if (adapter == nullptr) {
        return 0;
    }
    KRAnyData params = params_json == KRJSON_INVALID ? nullptr : KRBridge_AnyDataFromJson(params_json);
    const int32_t handled = adapter(context, src, params, callback);
    KRAnyDataDestroy(params);
    return handled;
}

int32_t KRCppImage_AdapterV2(const void *context, const char *src, KRSetImageCallback callback) {
    auto adapter = KRImageAdapterManager::GetInstance()->GetAdapterV2();
    if (adapter == nullptr) {
        return 0;
    }
    return adapter(context, src, callback);
}

int32_t KRCppImage_AdapterV1(const char *src, KRCppImageApplyV1 apply, void *ctx) {
    auto adapter = KRImageAdapterManager::GetInstance()->GetAdapter();
    if (adapter == nullptr) {
        return 0;
    }
    ArkUI_DrawableDescriptor *imageDescriptor = nullptr;
    KRImageDataDeallocator deallocator = nullptr;
    char *imageSrc = adapter(src, &imageDescriptor, &deallocator);
    if (imageDescriptor) {
        apply(ctx, imageDescriptor, nullptr);
        if (deallocator) {
            deallocator(imageDescriptor);
        }
    } else if (imageSrc) {
        apply(ctx, nullptr, imageSrc);
        if (deallocator) {
            deallocator(imageSrc);
        }
    }
    return 1;
}

void KRCppImage_ConvertLoadOption(void *resources, KRCppImageLoadOption *option, uint64_t params_json) {
    if (option == nullptr) {
        return;
    }
    option->src_out = nullptr;
    option->tint_color_out = nullptr;
    option->resource_drawable = nullptr;

    auto load_option = std::make_shared<KRImageLoadOption>();
    load_option->src_type_ = static_cast<KRImageSrcType>(option->src_type);
    load_option->src_ = option->src ? option->src : "";
    load_option->native_resource_manager_ = static_cast<NativeResourceManager *>(resources);
    if (params_json != KRJSON_INVALID) {
        load_option->image_params_ = KRRenderValue::Accessor::Adopt(KRJSONRetain(params_json));
    }
    if (auto *image_adapter = KRRenderAdapterManager::GetInstance().GetImageAdapter()) {
        image_adapter->ConvertImageLoadOption(load_option);
    }
    option->src_type = static_cast<int32_t>(load_option->src_type_);
    if (load_option->src_ != (option->src ? option->src : "")) {
        option->src_out = CopyString(load_option->src_);
    }
    if (!load_option->tint_color_.empty()) {
        option->tint_color_out = CopyString(load_option->tint_color_);
    }
    option->resource_drawable = load_option->resource_drawable_;
}
