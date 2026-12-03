// Host tests link the real libuv (Homebrew, 1.51) so the uv glue runs against
// the same library family as the OHOS sysroot (1.44). On OHOS targets the
// symbols come from libuv.z.so at the final link of libkuikly.so.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("ohos") {
        return;
    }
    for dir in ["/opt/homebrew/opt/libuv/lib", "/opt/homebrew/lib", "/usr/local/lib"] {
        let p = std::path::Path::new(dir);
        if p.join("libuv.dylib").exists() || p.join("libuv.so").exists() {
            println!("cargo:rustc-link-search=native={dir}");
        }
    }
    println!("cargo:rustc-link-lib=dylib=uv");
}
