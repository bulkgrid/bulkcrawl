fn main() {
    napi_build::setup();
    // Keep the build machine's absolute target path out of the packaged addon.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/bulkcrawl.node");
    }
}
