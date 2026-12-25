//! Tells the tests whether the files of the Fighter2D game are there. Some tests play its real sounds and read its
//! real texts, and the game is a repository of its own. A test can only be ignored when it is built, so this
//! is asked here: with `HORIZON_FIGHTER2D` set to the folder of the game they run, without it they are ignored.
//!
//! It also gives the main thread of the programs 8 MB of stack, as macOS and Linux do, and that of a page 4 MB.
//! Windows and a page have 1 MB by themselves.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HORIZON_FIGHTER2D");
    println!("cargo:rustc-check-cfg=cfg(fighter2d)");
    if std::env::var_os("HORIZON_FIGHTER2D").is_some_and(|folder| !folder.is_empty()) {
        println!("cargo:rustc-cfg=fighter2d");
    }
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        // Only addresses, memory is taken where the stack is used.
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        println!("cargo:rustc-link-arg-examples=/STACK:8388608");
    } else if target("CARGO_CFG_TARGET_ARCH") == "wasm32" {
        // A page has it as memory from the beginning, so it gets less.
        println!("cargo:rustc-link-arg-bins=-zstack-size=4194304");
        println!("cargo:rustc-link-arg-examples=-zstack-size=4194304");
    }
}
