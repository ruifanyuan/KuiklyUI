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

#ifndef CORE_RENDER_OHOS_KRRENDERVALUE_H
#define CORE_RENDER_OHOS_KRRENDERVALUE_H

// The remaining C++ island (S2 adapter backends) only needs a RAII handle on
// one KRJSON word for `KRImageLoadOption::image_params_`. Everything else
// that used to live here is Rust (`kr-core::value`, `kr-core::context`).

#include <cstdint>
#include <memory>
#include <utility>

#include "libohos_render/foundation/type/KRRenderCValue.h"

class KRRenderValue;
using KRAnyValue = std::shared_ptr<KRRenderValue>;

/// Owning reference to one KRJSON word (INVALID when empty): copy retains,
/// destruction releases.
class KRRenderValue {
 public:
    KRRenderValue() = default;
    KRRenderValue(std::nullptr_t) {}
    /// Wraps an owned word (INVALID -> empty).
    KRRenderValue(KRJSON value) : value_(value) {}
    KRRenderValue(const KRRenderValue &other);
    KRRenderValue &operator=(const KRRenderValue &other);
    KRRenderValue(KRRenderValue &&other) noexcept;
    KRRenderValue &operator=(KRRenderValue &&other) noexcept;
    KRRenderValue &operator=(std::nullptr_t);
    ~KRRenderValue();

    explicit operator bool() const { return value_ != KRJSON_INVALID; }
    bool operator==(std::nullptr_t) const { return !static_cast<bool>(*this); }
    bool operator!=(std::nullptr_t) const { return static_cast<bool>(*this); }
    KRRenderValue *operator->() { return this; }
    const KRRenderValue *operator->() const { return this; }

    /// A present JSON null.
    static KRRenderValue Make();
    /// Retains `value` (INVALID -> empty).
    static KRRenderValue MakeBorrowed(KRJSON value);
    /// The word (BORROWED while this value lives).
    KRJSON jsonValue() const { return value_; }

    /// Takes ownership of `owned` (INVALID -> empty) as the shared
    /// `KRAnyValue` the image load option carries.
    static KRAnyValue Adopt(KRJSON owned) {
        return std::make_shared<KRRenderValue>(owned);
    }
    struct Accessor {
        static KRAnyValue Adopt(KRJSON owned) { return KRRenderValue::Adopt(owned); }
    };

 private:
    KRJSON value_ = KRJSON_INVALID;
};

/// `NewKRRenderValue`: the `KRAnyValue` the image load option carries.
inline KRAnyValue NewKRRenderValue(const KRRenderValue &value) {
    return std::make_shared<KRRenderValue>(value);
}

#endif  // CORE_RENDER_OHOS_KRRENDERVALUE_H
