//! Tells the tests whether the files of the Fighter2D game are there. Some tests play its real sounds and read its
//! real texts, and the game is a repository of its own. A test can only be ignored when it is built, so this
//! is asked here: with `HORIZON_FIGHTER2D` set to the folder of the game they run, without it they are ignored.
//!
//! It also gives the main thread of the programs 8 MB of stack, as macOS and Linux do, and that of a page 4 MB.
//! Windows and a page have 1 MB by themselves.
//!
//! And it gives `horizon-player.exe` its name and its version, as the Explorer and the Task Manager show them. A release of HexRS is built from
//! three repositories, and all its programs carry the name and the version of that release. Its build sets `HEXRS_VERSION` once for all of them.
//! Without it this is Horizon, with the version of this package.

use winresource::{VersionInfo, WindowsResource};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HEXRS_VERSION");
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
        put_version_in(&target("HEXRS_VERSION"));
    } else if target("CARGO_CFG_TARGET_ARCH") == "wasm32" {
        // A page has it as memory from the beginning, so it gets less.
        println!("cargo:rustc-link-arg-bins=-zstack-size=4194304");
        println!("cargo:rustc-link-arg-examples=-zstack-size=4194304");
    }
}

/// `release` is that of HexRS, or empty.
fn put_version_in(release: &str) {
    let mut resource = WindowsResource::new();
    resource
        .set("ProductName", "Horizon")
        .set("FileDescription", "Horizon Player")
        .set("LegalCopyright", "MIT license")
        .set("OriginalFilename", "horizon-player.exe");
    if !release.is_empty() {
        resource
            .set("ProductName", "HexRS")
            .set("ProductVersion", release)
            .set_version_info(VersionInfo::PRODUCTVERSION, number(release));
    }
    if let Err(error) = resource.compile_for("horizon-player") {
        assert!(
            release.is_empty(),
            "horizon-player.exe has no version, the resource compiler of the Windows SDK didn't run: {error}"
        );
        println!(
            "cargo:warning=horizon-player.exe has no version, because the resource compiler of the Windows SDK didn't run: {error}"
        );
    }
}

/// A version such as 5.0.1 as Windows keeps it, with 16 bits for each part.
fn number(version: &str) -> u64 {
    let parts = version.split(['.', '-', '+']).chain(["0"; 3]).take(3);
    parts.fold(0, |number, part| {
        (number << 16) | u64::from(part.parse::<u16>().unwrap_or(0))
    }) << 16
}
