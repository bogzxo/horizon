//! Optional NVIDIA integration. A normal build never downloads an SDK, runs
//! an installer, or requires a graphics development environment.
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(horizon_streamline)");
    println!("cargo:rerun-if-env-changed=HORIZON_STREAMLINE_SDK");
    println!("cargo:rerun-if-changed=src/native/streamline.cpp");
    if env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc")
        && let Some(sdk) = env::var_os("HORIZON_STREAMLINE_SDK").filter(|s| !s.is_empty())
    {
        let root = PathBuf::from(sdk);
        let include = if root.join("sl.h").is_file() { root } else { root.join("include") };
        assert!(include.join("sl.h").is_file(), "HORIZON_STREAMLINE_SDK must point at the Streamline SDK");
        println!("cargo:rerun-if-changed={}", include.display());
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .flag("/EHsc")
            .include(include)
            .file("src/native/streamline.cpp")
            .compile("horizon_streamline");
        println!("cargo:rustc-cfg=horizon_streamline");
    }
    println!("cargo:rustc-check-cfg=cfg(horizon_sharc)");
    println!("cargo:rerun-if-env-changed=HORIZON_SHARC_SDK");
    println!("cargo:rerun-if-env-changed=HORIZON_DXC_EXE");
    println!("cargo:rerun-if-changed=src/native/rtxgi.hlsl");
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32")
        || env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple")
    {
        return;
    }
    if let Some(sdk) = env::var_os("HORIZON_SHARC_SDK").filter(|s| !s.is_empty()) {
        sharc(Path::new(&sdk));
    }
}

fn sharc(sdk: &Path) {
    let include = if sdk.join("SharcCommon.h").is_file() { sdk.to_owned() } else { sdk.join("include") };
    assert!(
        include.join("SharcCommon.h").is_file(),
        "HORIZON_SHARC_SDK must point at the SHaRC SDK or its include directory"
    );
    println!("cargo:rerun-if-changed={}", include.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let dxc = env::var_os("HORIZON_DXC_EXE").unwrap_or_else(|| "dxc".into());
    for pass in ["UPDATE", "RESOLVE", "QUERY"] {
        for platform in ["dxil", "spv"] {
            if platform == "dxil" && env::var_os("CARGO_CFG_WINDOWS").is_none() {
                continue;
            }
            let mut compiler = Command::new(&dxc);
            compiler
                .args(["-T", "cs_6_6", "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-WX"])
                .arg("-I")
                .arg(&include)
                .arg(format!("-DSHARC_{pass}=1"));
            if platform == "spv" {
                compiler.args(["-spirv", "-fspv-target-env=vulkan1.2", "-fvk-use-dx-layout"]);
            }
            let status = compiler
                .arg("-Fo")
                .arg(out.join(format!("sharc_{pass}.{platform}")))
                .arg("src/native/rtxgi.hlsl")
                .status()
                .expect("run DXC for RTXGI (HORIZON_DXC_EXE)");
            assert!(status.success(), "DXC could not compile RTXGI {pass} for {platform}");
        }
    }
    println!("cargo:rustc-cfg=horizon_sharc");
}
