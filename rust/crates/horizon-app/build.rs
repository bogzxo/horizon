//! Gives the main thread as much stack as macOS and Linux do, since a script and the window are on it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let bytes = 8 << 20;
    match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => println!("cargo:rustc-link-arg-bins=/STACK:{bytes}"),
        _ => println!("cargo:rustc-link-arg-bins=-Wl,--stack,{bytes}"),
    }
}
