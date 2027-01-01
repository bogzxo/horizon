//! Audit the private FFI boundary independently of the platform being built.
use std::{fs, path::Path};

fn check(root: &Path, dir: &Path) {
    const ALLOWED: &[&str] = &[
        "native/adapter.rs",
        "native/bindings.rs",
        "native/buffer.rs",
        "native/commands.rs",
        "native/commands/initialize.rs",
        "native/commands/pass.rs",
        "native/commands/query.rs",
        "native/commands/render.rs",
        "native/commands/transfer.rs",
        "native/device.rs",
        "native/mod.rs",
        "native/pipeline.rs",
        "native/queue.rs",
        "native/rays.rs",
        "native/rtxgi.rs",
        "native/shader.rs",
        "native/surface.rs",
        "native/texture.rs",
        "native/video/metal.rs",
        "native/video/streamline.rs",
    ];
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check(root, &path);
            continue;
        }
        if !path.extension().is_some_and(|e| e == "rs") {
            continue;
        }
        let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let source = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = source.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let code = line.split("//").next().unwrap();
            if code.contains("unsafe ") {
                assert!(ALLOWED.contains(&name.as_str()), "new unsafe code in {name}");
                let marker = if code.contains("unsafe fn") { "# Safety" } else { "SAFETY:" };
                assert!(
                    lines[i.saturating_sub(6)..i].iter().any(|s| s.contains(marker)),
                    "missing safety explanation in {name} at line {}",
                    i + 1
                );
            }
            if name.starts_with("native/") {
                for dependency in ["wgpu::", "wgpu_core::", "wgpu_hal::"] {
                    assert!(!code.contains(dependency), "{name} imports {dependency}");
                }
            }
        }
    }
}

#[test]
fn only_the_native_boundary_calls_unsafe_driver_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(fs::read_to_string(root.join("Cargo.toml")).unwrap().contains("unsafe_code = \"deny\""));
    check(&root.join("src"), &root.join("src"));
}
