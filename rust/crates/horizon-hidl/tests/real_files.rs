//! Every real `.hor` file of the repository (layouts, themes, scenes, rigs, the examples of the C# test assets) reads
//! as the language: the C# runtime runs them, so a file that does not parse here is a gap in the port. The folders of
//! the script host, the game of the page, the storm, the markers and the skill for games are in the language of today, and their own tests compile
//! them. So are the layouts, which `horizon-ui` reads and tests.

use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "target" | "obj" | "bin" | "node_modules" | ".git"
            ) || name.starts_with("gameplay")
                || name == "key-game"
                || name == "storm"
                || name == "markers3d_fixture"
                || name == "skill"
            {
                continue;
            }
            collect(&path, out);
        } else if name.ends_with(".hor") && !name.ends_with(".layout.hor") {
            out.push(path);
        }
    }
}

#[test]
fn every_hor_file_of_the_repository_parses() {
    // crates/horizon-hidl -> rust -> the repository's root
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    collect(&root, &mut files);
    assert!(
        !files.is_empty(),
        "no .hor files found under {}",
        root.display()
    );

    let mut failures = Vec::new();
    for file in &files {
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        let source = String::from_utf8_lossy(&bytes);
        let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
        let (_, errors) = horizon_hidl::parse_all(source);
        for error in errors {
            failures.push(format!(
                "{}:{}:{}: {}",
                file.display(),
                error.line,
                error.column,
                error.message
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} errors:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
