// Canonical path to the web UI build for `rust-embed` (in debug mode it compares paths).
fn main() {
    let manifest =
        std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let web = manifest.join("../../web/build");
    let web = web.canonicalize().unwrap_or(web);
    println!("cargo:rustc-env=KINOVNA_WEB_DIR={}", web.display());
    // Windows gives the main thread only 1 MB of stack; building the router and OpenAPI (utoipa)
    // overflows it in a debug build. Linux has 8 MB, so nothing changes there.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
