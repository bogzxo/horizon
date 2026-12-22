//! Generates a deterministic `manifest.txt` for Horizon's Android APK asset reader
//! (`horizon::mobile::assets::AndroidAssetSource`).
//!
//! Reads packaged assets from `HORIZON_ANDROID_ASSETS_DIR` when set, otherwise from
//! `<crate>/assets` when present. Never modifies source or reference assets: writes
//! `manifest.txt` under Cargo's `OUT_DIR`, and also copies it to `HORIZON_ANDROID_MANIFEST_OUT`
//! when a packager (`aapt2` / `cargo-apk` / `xbuild`) requests it in an APK staging directory.
//!
//! Rules match `Horizon.Testing.Android/Horizon.Testing.Android.csproj`:
//! - Preserves relative folder names and casing with forward slashes (`Assets/...`, `shaders/...`).
//! - Excludes `*.manifest`, `*.dll`, `*.so`, `*.dylib`, `*.exe`, `*.pdb`, `~syncthing~*`, `*.tmp`,
//!   and `manifest.txt` itself.
//! - Rejects dotfiles and `_`-prefixed segments (which `aapt2` silently drops from APKs).
//! - Rejects paths containing `..`, root/drive prefixes, or NUL bytes.
//! - Enforces the `10_000` entry limit matching `horizon::mobile::assets::MAX_MANIFEST_ENTRIES`.
//! - Sorts and deduplicates ordinally for deterministic builds across hosts.

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

const MANIFEST_NAME: &str = "manifest.txt";
const MAX_MANIFEST_ENTRIES: usize = 10_000;
const ASSET_ROOTS: &[&str] = &["Assets", "shaders"];

fn main() {
    println!("cargo::rerun-if-env-changed=HORIZON_ANDROID_ASSETS_DIR");
    println!("cargo::rerun-if-env-changed=HORIZON_ANDROID_MANIFEST_OUT");

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    let assets_dir = match env::var_os("HORIZON_ANDROID_ASSETS_DIR") {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if !path.is_dir() {
                panic!(
                    "HORIZON_ANDROID_ASSETS_DIR does not point to a directory: {}",
                    path.display()
                );
            }
            Some(path)
        }
        _ => {
            let default = manifest_dir.join("assets");
            default.is_dir().then_some(default)
        }
    };

    let mut entries = BTreeSet::new();
    if let Some(root) = &assets_dir {
        println!("cargo::rerun-if-changed={}", root.display());
        let mut errors = Vec::new();
        collect_assets(root, root, &mut entries, &mut errors);
        if !errors.is_empty() {
            panic!(
                "Android asset packaging validation failed:\n{}",
                errors.join("\n")
            );
        }
    }

    if entries.len() > MAX_MANIFEST_ENTRIES {
        panic!(
            "Android asset manifest lists {} entries, exceeding the limit of {MAX_MANIFEST_ENTRIES}.",
            entries.len()
        );
    }

    let mut text = String::new();
    for entry in &entries {
        text.push_str(entry);
        text.push('\n');
    }

    let generated = out_dir.join(MANIFEST_NAME);
    write_if_changed(&generated, &text).expect("write OUT_DIR/manifest.txt");
    println!(
        "cargo::rustc-env=HORIZON_ANDROID_ASSET_MANIFEST={}",
        generated.display()
    );

    if let Some(target_dir) = env::var_os("HORIZON_ANDROID_MANIFEST_OUT")
        && !target_dir.is_empty()
    {
        let target_dir = PathBuf::from(target_dir);
        fs::create_dir_all(&target_dir).expect("create HORIZON_ANDROID_MANIFEST_OUT");
        let target = target_dir.join(MANIFEST_NAME);
        write_if_changed(&target, &text).expect("write HORIZON_ANDROID_MANIFEST_OUT/manifest.txt");
    }
}

fn collect_assets(
    base: &Path,
    current: &Path,
    entries: &mut BTreeSet<String>,
    errors: &mut Vec<String>,
) {
    let read_dir = match fs::read_dir(current) {
        Ok(dir) => dir,
        Err(err) => {
            errors.push(format!("cannot read directory {}: {err}", current.display()));
            return;
        }
    };

    let mut children: Vec<(PathBuf, fs::FileType)> = Vec::new();
    for item in read_dir {
        let entry = match item {
            Ok(entry) => entry,
            Err(err) => {
                errors.push(format!(
                    "cannot read entry in {}: {err}",
                    current.display()
                ));
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                errors.push(format!(
                    "cannot inspect {}: {err}",
                    entry.path().display()
                ));
                continue;
            }
        };
        children.push((entry.path(), file_type));
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (path, file_type) in children {
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            println!("cargo::rerun-if-changed={}", path.display());
            // Only recurse under roots when scanning top-level staging dir, preserving exact folders.
            if current == base {
                let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
                if !ASSET_ROOTS.contains(&name) {
                    continue;
                }
            }
            collect_assets(base, &path, entries, errors);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }

        let rel = match path.strip_prefix(base) {
            Ok(rel) => rel,
            Err(_) => {
                errors.push(format!("asset escaped root: {}", path.display()));
                continue;
            }
        };
        let normalized = match normalize_relative(rel) {
            Ok(normalized) => normalized,
            Err(reason) => {
                errors.push(format!("{}: {reason}", path.display()));
                continue;
            }
        };
        if normalized == MANIFEST_NAME || is_excluded(&normalized) {
            continue;
        }
        if let Some(root) = normalized.split('/').next()
            && !ASSET_ROOTS.contains(&root)
        {
            continue;
        }
        if has_aapt2_ignored_segment(&normalized) {
            errors.push(format!(
                "aapt2 would ignore '{normalized}': segments starting with '.' or '_' are dropped from APKs"
            ));
            continue;
        }
        entries.insert(normalized);
    }
}

fn normalize_relative(rel: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                let text = part
                    .to_str()
                    .ok_or_else(|| "path segment is not valid UTF-8".to_owned())?;
                if text.contains('\0') {
                    return Err("path contains NUL byte".to_owned());
                }
                if !text.is_empty() {
                    parts.push(text.replace('\\', "/"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir => return Err("path cannot contain '..'".to_owned()),
            Component::RootDir | Component::Prefix(_) => {
                return Err("path must be relative".to_owned());
            }
        }
    }
    Ok(parts.join("/"))
}

fn is_excluded(normalized: &str) -> bool {
    let file_name = normalized.rsplit('/').next().unwrap_or(normalized);
    if file_name.starts_with("~syncthing~") || file_name.eq_ignore_ascii_case(MANIFEST_NAME) {
        return true;
    }
    let lower = file_name.to_ascii_lowercase();
    for ext in [
        ".manifest",
        ".dll",
        ".so",
        ".dylib",
        ".exe",
        ".pdb",
        ".tmp",
    ] {
        if lower.ends_with(ext) {
            return true;
        }
    }
    false
}

fn has_aapt2_ignored_segment(normalized: &str) -> bool {
    normalized
        .split('/')
        .any(|segment| segment.starts_with('.') || segment.starts_with('_'))
}

fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if let Ok(existing) = fs::read_to_string(path)
        && existing == content
    {
        return Ok(());
    }
    let tmp = path.with_extension("manifest.tmp");
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)
}
