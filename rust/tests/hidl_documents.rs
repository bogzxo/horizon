//! Scenes and prefabs are read by two parsers: Horizon's, which runs them, and HIDL's, which checks them and
//! helps in the editor. Both have to accept the same documents.
#![cfg(feature = "scripting")]
use horizon::assets2d::{DocumentV2, PrefabSpec};
use std::{fs, path::Path};

/// What HIDL's parser has against it. That it knows none of the names is of no interest here.
fn hidl_errors(source: &str) -> Vec<String> {
    let module = hidl_compiler::Module { path: "a.scene.hor", source };
    let resolution = hidl_compiler::resolve(&[module]);
    let errors = resolution.errors.iter().filter(|e| e.code.starts_with(['L', 'P']));
    errors.map(|e| format!("{} {}", e.code, e.message)).collect()
}

fn compare(name: &str, source: &str, accepted: Option<bool>) {
    let horizon = DocumentV2::parse(source);
    let hidl = hidl_errors(source);
    assert_eq!(horizon.is_ok(), hidl.is_empty(), "{name}: Horizon says {:?}, HIDL {hidl:?}", horizon.err());
    if let Some(accepted) = accepted {
        assert_eq!(hidl.is_empty(), accepted, "{name}: {hidl:?}");
    }
}

/// Every document below a folder that is written in the present format.
fn documents(folder: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = path.to_string_lossy().into_owned();
        if path.is_dir() {
            documents(&path, found);
        } else if (name.ends_with(".scene.hor") || name.ends_with(".prefab.hor"))
            && let Ok(source) = fs::read_to_string(&path)
        {
            found.push((name, source));
        }
    }
}

#[test]
fn both_parsers_accept_the_documents_of_the_samples_and_of_the_plan() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = vec![];
    // The plan's own examples, which HIDL's checker is tested with.
    documents(&root.join("../../hidl/rust/crates/hidl-cli/tests/fixtures/world3d"), &mut found);
    assert_eq!(found.len(), 2);
    documents(&root.join("tests"), &mut found);
    // HIDL's parser doesn't know the `namespace` line yet, which only the converter from the old format writes.
    found.retain(|(_, source)| !source.lines().any(|line| line.starts_with("namespace ")));
    // Not on every machine.
    for samples in [root.join("../../hex/samples"), r"D:\Dev\rust\hex\samples".into()] {
        documents(&samples, &mut found);
    }
    println!("{} documents", found.len());
    for (name, source) in found {
        compare(&name, &source, Some(true));
    }
}

#[test]
fn both_parsers_agree_about_a_header_and_about_broken_documents() {
    let body = "entity A { at: (0, 1, 0) tag: x, B b { shape: box size: (1, 2, 1) } }";
    for header in ["scene 2d", "scene 3d", "scene 3d;", "prefab", "prefab 2d", "prefab 3d", "prefab 3d;"] {
        compare(header, &format!("{header}\n{body}"), Some(true));
        compare(header, &format!("{header} {{ {body} }}"), Some(true));
    }
    assert!(DocumentV2::parse(&format!("prefab 3d\n{body}")).unwrap().is_3d());
    let flat = DocumentV2::parse(&format!("prefab 2d\n{body}")).unwrap();
    assert!(!flat.is_3d());
    // What Horizon writes says nothing, as before.
    let prefab = PrefabSpec::parse(&format!("prefab 2d\n{body}")).unwrap();
    let written = prefab.migrate_v2().unwrap().serialize_v2();
    assert!(written.starts_with("prefab") && !written.contains("2d"), "{written}");
    for whole in [
        "entity A { at: (0, 1, 0), B b { shape: box } }",
        "entity A {\n  at: (0, 1, 0)\n  B b { shape: box } C c {} entity D {} tag: x }",
        "entity A { tag: x // why\n  B b { shape: box size: (1, 2, 1), steps: 3 } }",
    ] {
        compare(whole, &format!("prefab 3d\n{whole}"), Some(true));
    }
    let said = DocumentV2::parse("prefab 3d\nentity A {\n  at: (0, 1, 0) B b {} }").unwrap_err();
    assert_eq!(said, "3:17: Expected ','");
    // What only looks like a document, such as `at (0, 1, 0)` or `length: 2 + 2`, HIDL's parser takes and its
    // checker refuses. `hidl-cli/tests/world3d.rs` has those.
    for broken in [
        "scene\nentity A {}",
        "scene 4d\nentity A {}",
        "prefab 4d\nentity A {}",
        "prefab 3d\nentity A {",
        "prefab 3d\nentity {}",
        "prefab 3d\nentity A { at: }",
        "prefab 3d\nentity A { at: (0, 1, 0) B b { shape: box } }",
        "prefab 3d\nentity A { tag: x B b { shape: box } }",
        "prefab 3d\nentity A { tag: x entity C {} }",
        "prefab 3d\nentity A { B b { shape: box size } }",
        "prefab 3d\nentity A { B b { shape: box 3 } }",
        "prefab 3d\nentity A { B b { size: (1, 2 } }",
        "scene 3d\nentity A {}\nentity A {}",
        "scene 3d\nnonsense",
    ] {
        compare(broken, broken, Some(false));
    }
    // A component or an entity right after a field on one line wants a comma or a new line before it, and both
    // parsers say so in the same words.
    for stricter in ["prefab 3d\nentity A { tag: x B b {} }", "prefab 3d\nentity A { tag: x entity B {} }"] {
        assert!(DocumentV2::parse(stricter).unwrap_err().ends_with(": Expected ','"), "{stricter}");
        assert_eq!(hidl_errors(stricter), ["P002 Expected ','"], "{stricter}");
        compare(stricter, &stricter.replace("tag: x", "tag: x,"), Some(true));
        compare(stricter, &stricter.replace("tag: x", "tag: x\n"), Some(true));
    }
}
