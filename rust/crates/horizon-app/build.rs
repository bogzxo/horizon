//! Gives the main thread as much stack as macOS and Linux do, since a script and the window are on it.
//!
//! And it gives `horizon-app.exe` its name and its version, as the Explorer and the Task Manager show them. A release of HexRS is built from
//! three repositories, and all its programs carry the name and the version of that release. Its build sets `HEXRS_VERSION` once for all of
//! them. Without it this is Horizon, with the version of this package.

use winresource::{VersionInfo, WindowsResource};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HEXRS_VERSION");
    let set = |name: &str| std::env::var(name).unwrap_or_default();
    if set("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    let bytes = 8 << 20;
    if set("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bins=/STACK:{bytes}");
        put_version_in(&set("HEXRS_VERSION"));
    } else {
        println!("cargo:rustc-link-arg-bins=-Wl,--stack,{bytes}");
    }
}

/// `release` is that of HexRS, or empty.
fn put_version_in(release: &str) {
    let mut resource = WindowsResource::new();
    resource
        .set("ProductName", "Horizon")
        .set("FileDescription", "Horizon App")
        .set("LegalCopyright", "MIT license")
        .set("OriginalFilename", "horizon-app.exe");
    if !release.is_empty() {
        resource
            .set("ProductName", "HexRS")
            .set("ProductVersion", release)
            .set_version_info(VersionInfo::PRODUCTVERSION, number(release));
    }
    if let Err(error) = resource.compile_for("horizon-app") {
        assert!(
            release.is_empty(),
            "horizon-app.exe has no version, the resource compiler of the Windows SDK didn't run: {error}"
        );
        println!(
            "cargo:warning=horizon-app.exe has no version, because the resource compiler of the Windows SDK didn't run: {error}"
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
