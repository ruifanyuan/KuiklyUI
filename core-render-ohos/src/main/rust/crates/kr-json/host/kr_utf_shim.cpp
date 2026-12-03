// Host-test stand-in for libohos_render/utils/KRUtfUtil.cpp (simdutf based).
// Implements the two entry points the KRJSON island uses with plain scalar
// conversion: malformed input becomes U+FFFD in default mode and throws in
// strict mode, matching simdutf's *_with_replacement / *_with_errors split.
#include <cstddef>
#include <cstdint>
#include <stdexcept>
#include <string>

namespace kuikly {
namespace util {
namespace utf {

std::u16string ToUTF16(const char *input, size_t bytes) {
    std::u16string out;
    if (input == nullptr || bytes == 0) {
        return out;
    }
    const auto *s = reinterpret_cast<const uint8_t *>(input);
    for (size_t i = 0; i < bytes;) {
        uint32_t cp = 0;
        uint8_t b = s[i];
        size_t need = 0;
        if (b < 0x80) {
            cp = b;
            need = 0;
        } else if ((b & 0xE0) == 0xC0) {
            cp = b & 0x1F;
            need = 1;
        } else if ((b & 0xF0) == 0xE0) {
            cp = b & 0x0F;
            need = 2;
        } else if ((b & 0xF8) == 0xF0) {
            cp = b & 0x07;
            need = 3;
        } else {
            out.push_back(0xFFFD);
            ++i;
            continue;
        }
        bool ok = i + need < bytes;
        for (size_t k = 1; ok && k <= need; ++k) {
            const uint8_t c = s[i + k];
            if ((c & 0xC0) != 0x80) {
                ok = false;
            } else {
                cp = (cp << 6) | (c & 0x3F);
            }
        }
        const bool overlong = (need == 1 && cp < 0x80) || (need == 2 && cp < 0x800) ||
                              (need == 3 && cp < 0x10000);
        if (!ok || overlong || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {
            out.push_back(0xFFFD);
            ++i;
            continue;
        }
        if (cp < 0x10000) {
            out.push_back(static_cast<char16_t>(cp));
        } else {
            cp -= 0x10000;
            out.push_back(static_cast<char16_t>(0xD800 + (cp >> 10)));
            out.push_back(static_cast<char16_t>(0xDC00 + (cp & 0x3FF)));
        }
        i += need + 1;
    }
    return out;
}

static void AppendUTF8(std::string &out, uint32_t cp) {
    if (cp < 0x80) {
        out.push_back(static_cast<char>(cp));
    } else if (cp < 0x800) {
        out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp < 0x10000) {
        out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else {
        out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
}

std::string ToUTF8(const uint16_t *input, size_t units, bool strict) {
    std::string out;
    if (input == nullptr || units == 0) {
        return out;
    }
    for (size_t i = 0; i < units; ++i) {
        uint32_t cp = input[i];
        if (cp >= 0xD800 && cp <= 0xDBFF) {
            if (i + 1 < units && input[i + 1] >= 0xDC00 && input[i + 1] <= 0xDFFF) {
                cp = 0x10000 + ((cp - 0xD800) << 10) + (input[i + 1] - 0xDC00);
                ++i;
            } else if (strict) {
                throw std::invalid_argument("Malformed UTF-16 sequence");
            } else {
                cp = 0xFFFD;
            }
        } else if (cp >= 0xDC00 && cp <= 0xDFFF) {
            if (strict) {
                throw std::invalid_argument("Malformed UTF-16 sequence");
            }
            cp = 0xFFFD;
        }
        AppendUTF8(out, cp);
    }
    return out;
}

}  // namespace utf
}  // namespace util
}  // namespace kuikly
