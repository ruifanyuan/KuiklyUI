# the minimum version of CMake.
cmake_minimum_required(VERSION 3.18)
project(myNpmLib)

set(NATIVERENDER_ROOT_PATH .)
set(CMAKE_CXX_STANDARD 17)
if(DEFINED PACKAGE_FIND_FILE)
    include(${PACKAGE_FIND_FILE})
endif()

set(SOURCE_SET
        libohos_render/api/src/Kuikly.cpp
        libohos_render/bridge/kr_cpp_image.cpp
        libohos_render/bridge/kr_cpp_richtext.cpp
        libohos_render/bridge/kr_cpp_text.cpp
        libohos_render/adapter/KRRenderAdapterManager.cpp
        libohos_render/expand/components/image/KRImageAdapterManager.cpp
        libohos_render/utils/json/Allocator.cpp
        libohos_render/utils/json/Box.cpp
        libohos_render/utils/json/Reader.cpp
        libohos_render/utils/json/DomBuilder.cpp
        libohos_render/api/src/KRJSON.cpp
        libohos_render/foundation/type/KRRenderValue.cpp
        libohos_render/utils/KRUtfUtil.cpp
)

include("${CMAKE_CURRENT_SOURCE_DIR}/extra.cmake" OPTIONAL)

# Rust side (staticlib linked into libkuikly.so; see ../rust and
# docs/design/cpp-to-rust-migration.md). S1/S2/S3 symbols stay exported from
# this .so because a shared library does not re-export its dependencies.
find_program(CARGO_EXECUTABLE cargo REQUIRED)
set(KUIKLY_RUST_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../rust")
if(OHOS_ARCH STREQUAL "arm64-v8a")
    set(KUIKLY_RUST_TARGET "aarch64-unknown-linux-ohos")
elseif(OHOS_ARCH STREQUAL "x86_64")
    set(KUIKLY_RUST_TARGET "x86_64-unknown-linux-ohos")
elseif(OHOS_ARCH STREQUAL "armeabi-v7a")
    set(KUIKLY_RUST_TARGET "armv7-unknown-linux-ohos")
else()
    message(FATAL_ERROR "Unsupported OHOS_ARCH for Rust: ${OHOS_ARCH}")
endif()
string(REPLACE "-" "_" _kuikly_rust_target_env "${KUIKLY_RUST_TARGET}")
string(TOUPPER "${_kuikly_rust_target_env}" KUIKLY_RUST_TARGET_ENV)
set(KUIKLY_RUST_TARGET_DIR "${CMAKE_CURRENT_BINARY_DIR}/rust-target")
set(KUIKLY_RUST_A "${KUIKLY_RUST_TARGET_DIR}/${KUIKLY_RUST_TARGET}/release/libkuikly_rust.a")
set(KUIKLY_RUST_CLANG "${OHOS_SDK_NATIVE}/llvm/bin/${KUIKLY_RUST_TARGET}-clang")
if(NOT EXISTS "${KUIKLY_RUST_CLANG}")
    message(FATAL_ERROR "OHOS Rust linker not found: ${KUIKLY_RUST_CLANG}")
endif()
file(GLOB_RECURSE KUIKLY_RUST_SOURCES CONFIGURE_DEPENDS
        "${KUIKLY_RUST_ROOT}/crates/*.rs"
        "${KUIKLY_RUST_ROOT}/crates/*/Cargo.toml"
        "${KUIKLY_RUST_ROOT}/crates/*/build.rs"
        "${KUIKLY_RUST_ROOT}/crates/*/host/*"
        "${KUIKLY_RUST_ROOT}/Cargo.toml"
        "${KUIKLY_RUST_ROOT}/Cargo.lock"
        "${KUIKLY_RUST_ROOT}/vendor/*/Cargo.toml"
        "${KUIKLY_RUST_ROOT}/rust-toolchain.toml"
        "${KUIKLY_RUST_ROOT}/.cargo/config.toml")
add_custom_command(
        OUTPUT "${KUIKLY_RUST_A}"
        COMMAND ${CMAKE_COMMAND} -E env
                CARGO_TARGET_DIR=${KUIKLY_RUST_TARGET_DIR}
                "CARGO_TARGET_${KUIKLY_RUST_TARGET_ENV}_LINKER=${KUIKLY_RUST_CLANG}"
                ${CARGO_EXECUTABLE} build --manifest-path "${KUIKLY_RUST_ROOT}/Cargo.toml"
                --target ${KUIKLY_RUST_TARGET} --release --offline
        DEPENDS ${KUIKLY_RUST_SOURCES} "${CMAKE_CURRENT_SOURCE_DIR}/CMakeLists.txt"
        WORKING_DIRECTORY "${KUIKLY_RUST_ROOT}"
        VERBATIM
)
add_custom_target(kuikly_rust_build DEPENDS "${KUIKLY_RUST_A}")
add_library(kuikly_rust STATIC IMPORTED)
set_target_properties(kuikly_rust PROPERTIES IMPORTED_LOCATION "${KUIKLY_RUST_A}")
add_dependencies(kuikly_rust kuikly_rust_build)

add_library(kuikly SHARED ${SOURCE_SET})
target_link_libraries(kuikly PRIVATE kuikly_rust)
target_compile_options(kuikly PRIVATE
        $<$<COMPILE_LANGUAGE:CXX>:-Wconstexpr-not-const>
        $<$<COMPILE_LANGUAGE:CXX>:-Werror=constexpr>
)

# Default follows build type: OFF for Debug, ON for Release/RelWithDebInfo/MinSizeRel
# (i.e. the NDEBUG configurations). Override with -DKUIKLY_OHOS_SIZE_OPTS=ON|OFF.
if(CMAKE_BUILD_TYPE STREQUAL "Debug")
    set(_KUIKLY_OHOS_SIZE_OPTS_DEFAULT OFF)
else()
    set(_KUIKLY_OHOS_SIZE_OPTS_DEFAULT ON)
endif()
option(KUIKLY_OHOS_SIZE_OPTS
        "Enable OHOS size opts without perf impact (auto: ON unless Debug)"
        ${_KUIKLY_OHOS_SIZE_OPTS_DEFAULT})
if(KUIKLY_OHOS_SIZE_OPTS)
    target_compile_options(kuikly PRIVATE
            -ffunction-sections
            -fdata-sections
            # 跨 .so 被引用的符号必须标 KUIKLY_EXPORT，否则加载期解析失败直接 SIGSEGV。
            # 消费方：libshared.so(K/N) 用 com_tencent_kuikly_*，libkuikly_entry.so 用 KRAnyData*/KRRegister*Adapter 等。
            -fvisibility=hidden
            -fvisibility-inlines-hidden
    )
    target_link_options(kuikly PRIVATE
            -Wl,--gc-sections
            -Wl,--pack-dyn-relocs=relr
            -Wl,--hash-style=gnu
    )
endif()
target_include_directories(kuikly PUBLIC ${HMOS_SDK_NATIVE}/sysroot/usr/include)
target_link_directories(kuikly PUBLIC ${HMOS_SDK_NATIVE}/sysroot/usr/lib/aarch64-linux-ohos)
target_include_directories(kuikly PRIVATE ${NATIVERENDER_ROOT_PATH}
                    ${NATIVERENDER_ROOT_PATH}/include)

# RapidJSON (header-only) — SAX JSON parser
include(FetchContent)
set(RAPIDJSON_BUILD_DOC OFF CACHE BOOL "" FORCE)
set(RAPIDJSON_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(RAPIDJSON_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(RAPIDJSON_BUILD_THIRDPARTY_GTEST OFF CACHE BOOL "" FORCE)
FetchContent_Declare(
        rapidjson
        GIT_REPOSITORY https://github.com/Tencent/rapidjson.git
        GIT_TAG 24b5e7a8b27f42fa16b96fc70aade9106cf7102f
)
FetchContent_MakeAvailable(rapidjson)
# RapidJSON's CMake may reset CMAKE_CXX_STANDARD; keep kuikly on C++17.
set(CMAKE_CXX_STANDARD 17)
target_include_directories(kuikly PRIVATE ${rapidjson_SOURCE_DIR}/include)
include("${CMAKE_CURRENT_SOURCE_DIR}/thirdparty/simdutf/simdutf.cmake")
target_link_libraries(kuikly PRIVATE simdutf::simdutf)
target_link_libraries(kuikly PUBLIC hilog_ndk.z.so
                                    libability_runtime.so
                                    libace_napi.z.so
                                    libace_ndk.z.so
                                    libdeviceinfo_ndk.z.so
                                    libicu.so
                                    libimage_packer_ndk.z.so
                                    libimage_source.so
                                    libjsvm.so
                                    libnative_drawing.so
                                    libohcrypto.so
                                    libohcommonevent.so
                                    libohfileuri.so
                                    libohresmgr.so
                                    libpixelmap.so
                                    libpixelmap_ndk.z.so
                                    librawfile.z.so
                                    librcp_c.so
                                    libuv.so
                                    libz.so
                                    libohhidebug.so
                                    libnative_vsync.so
                                    libohpreferences.so
                                    libhilog_ndk.z.so
                                    libqos.so
                                    )
