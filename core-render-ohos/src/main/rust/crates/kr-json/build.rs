// Host-only: compile the C++ KRJSON island so `cargo test` runs against the
// real implementation. On OHOS targets the island is already inside
// libkuikly.so and these symbols resolve at the final link.
use std::path::PathBuf;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("ohos") {
        println!("cargo:rerun-if-env-changed=TARGET");
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let cpp = manifest.join("../../../cpp");
    let render = cpp.join("libohos_render");
    let rapidjson = cpp.join("thirdparty/rapidjson/include");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(cpp.clone())
        .include(rapidjson)
        .files([
            render.join("utils/json/Allocator.cpp"),
            render.join("utils/json/Box.cpp"),
            render.join("utils/json/Reader.cpp"),
            render.join("utils/json/DomBuilder.cpp"),
            render.join("api/src/KRJSON.cpp"),
        ])
        // Host stand-in for KRUtfUtil.cpp (which needs simdutf); same contract,
        // scalar conversion speed is fine for tests.
        .file("host/kr_utf_shim.cpp")
        .flag_if_supported("-Wno-unused-parameter");
    build.compile("krjson_island");
    println!("cargo:rerun-if-changed=host/kr_utf_shim.cpp");
    println!(
        "cargo:rerun-if-changed={}",
        cpp.join("thirdparty/rapidjson/include").display()
    );
    for f in [
        "utils/json/Allocator.cpp",
        "utils/json/Box.cpp",
        "utils/json/Reader.cpp",
        "utils/json/DomBuilder.cpp",
        "api/src/KRJSON.cpp",
        "utils/json/Allocator.h",
        "utils/json/Box.h",
        "utils/json/DomBuilder.h",
        "api/include/Kuikly/KRJSON.h",
    ] {
        println!("cargo:rerun-if-changed={}", render.join(f).display());
    }
}
