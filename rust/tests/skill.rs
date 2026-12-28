//! The skill `horizon-games` in `.agents/skills`: its component lists are those of the engine, its pages have the size that
//! Hex ships, and its links lead somewhere. Hex checks and plays its examples in `tests/game_skill.rs`.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[path = "skill/lists.rs"]
mod lists;
/// HIDL lies beside this repository, as the engine is built from it.
#[path = "../../../hidl/rust/crates/hidl-cli/tests/documents/pages.rs"]
mod documents;

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../.agents/skills/horizon-games")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

/// The pages by their names in the skill, `SKILL.md` and `references/physics.md`.
fn pages() -> BTreeMap<String, String> {
    let mut pages = BTreeMap::from([("SKILL.md".to_owned(), read(&folder().join("SKILL.md")))]);
    for entry in fs::read_dir(folder().join("references")).unwrap() {
        let entry = entry.unwrap();
        pages.insert(format!("references/{}", entry.file_name().into_string().unwrap()), read(&entry.path()));
    }
    pages
}

/// `HORIZON_WRITE_LISTS=1` writes them anew.
#[test]
fn the_lists_are_those_of_the_engine() {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hidl/docs/guide/reference.md");
    let wanted = lists::pages(&read(&guide));
    let references = folder().join("references");
    if std::env::var_os("HORIZON_WRITE_LISTS").is_some() {
        for (file, text) in &wanted {
            fs::write(references.join(file), text).unwrap();
        }
        return;
    }
    for (file, text) in &wanted {
        assert!(read(&references.join(file)) == *text, "run this test with HORIZON_WRITE_LISTS=1, {file} is old");
    }
    let written = pages();
    let old = written.keys().filter_map(|page| page.strip_prefix("references/")).find(|page| page.starts_with("api-") && !wanted.contains_key(*page));
    assert_eq!(old, None, "a list that the engine no longer has");
}

/// What Hex takes: at most 16,000 characters and fewer than 200 lines for the first page, 20,000 characters for each other one.
#[test]
fn a_page_can_be_read_at_once() {
    for (page, text) in pages() {
        let (most, size) = (if page == "SKILL.md" { 16_000 } else { lists::MOST }, text.chars().count());
        assert!(size <= most, "{page} has {size} characters, and {most} are the most");
    }
    let first = &pages()["SKILL.md"];
    assert!(first.lines().count() < 200, "SKILL.md has {} lines", first.lines().count());
    let description = first.lines().find_map(|line| line.strip_prefix("description: ")).expect("a description on one line");
    assert!(description.starts_with("Load ") && description.chars().count() < 250, "{description}");
}

#[test]
fn every_link_leads_to_a_page() {
    let pages = pages();
    let first = &pages["SKILL.md"];
    for (page, text) in &pages {
        for part in text.split("](").skip(1) {
            let to = part.split(')').next().unwrap().split('#').next().unwrap();
            if to.is_empty() || to.starts_with("https://") {
                continue;
            }
            let to = match (page.as_str(), to.strip_prefix("../")) {
                ("SKILL.md", _) => to.to_owned(),
                (_, Some(up)) => up.to_owned(),
                _ => format!("references/{to}"),
            };
            assert!(pages.contains_key(&to), "{page} has a link to {to}");
        }
        let name = page.trim_start_matches("references/").trim_end_matches(".md");
        assert!(page == "SKILL.md" || first.contains(name), "SKILL.md doesn't say when to read {page}");
    }
}

/// All documents of the repository, not only those of the skill.
#[test]
fn the_documents_have_no_dead_link_and_no_form_that_is_gone() {
    // Records of the port from C#, which quote what was there, and texts that others wrote.
    const RECORDS: [&str; 6] =
        ["rust/docs/coverage/", "rust/docs/wip/", "rust/docs/HORIZON_3D", "rust/PORTING.md", "rust/vendor/", "rust/crates/horizon-syntax/grammars/"];
    let mut all = documents::all(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
    let (count, wrong) = documents::links(&all);
    assert!(count > 50 && wrong.is_empty(), "{count} {wrong:#?}");
    all.retain(|page| !RECORDS.iter().any(|record| page.name.starts_with(record)));
    let found = documents::old_forms(&all);
    assert!(found.is_empty(), "{found:#?}");
    // Only the pages of the skill have their examples checked, by Hex and below.
    for page in all.iter().filter(|page| !documents::is_change_log(&page.name)) {
        for block in documents::blocks(&page.text) {
            let is_checked = page.name.starts_with(".agents/skills/horizon-games/") && ["hor file=", "hor wrong=", "hor run"].iter().any(|how| block.kind.starts_with(how));
            assert!(is_checked || block.kind == "hor fragment", "{}:{}: no test reads this example, `{}`", page.name, block.line, block.kind);
        }
    }
}

/// The project of each page, with the scripts beside this test that play it and the files that its scenes name. The page with
/// a figure needs that of Hex and is left out where Hex isn't beside this repository.
#[cfg(all(feature = "nanite", feature = "tools"))]
#[test]
fn the_games_of_the_skill_can_be_played() {
    let pages = pages();
    let game = files(&pages["SKILL.md"]);
    let root = std::env::temp_dir().join(format!("horizon-skill-{}", std::process::id()));
    let figure = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hex/src/engine/character/figure.glb"));
    let mut played = 0;
    for (page, text) in &pages {
        let own = files(text);
        if own.is_empty() || (figure.is_err() && text.contains("Ragdoll3D {")) {
            continue;
        }
        let name = page.trim_start_matches("references/").trim_end_matches(".md");
        let mut project = if text.contains("The examples belong to the game in") { game.clone() } else { BTreeMap::new() };
        project.extend(own);
        let hidden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/skill");
        if let Ok(script) = fs::read_to_string(hidden.join(format!("{name}.hor"))) {
            project.insert("scripts/PageTests.hor".to_owned(), script.replace("\r\n", "\n"));
        }
        if let Ok(scenes) = fs::read_dir(hidden.join(name).join("scenes")) {
            for scene in scenes.map(Result::unwrap) {
                project.insert(format!("scenes/{}", scene.file_name().into_string().unwrap()), read(&scene.path()));
            }
        }
        let folder = root.join(name);
        let put = |file: &str, content: &[u8]| {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        for (file, content) in &project {
            put(file, content.as_bytes());
            // A page has no models. An empty one stands in for each.
            for asset in content.split('"').filter(|part| part.starts_with("assets/") && !part.contains(['{', '\n'])) {
                put(
                    asset,
                    match &figure {
                        Ok(figure) if asset.ends_with("guard.glb") => figure,
                        _ if asset.ends_with(".glb") => b"glTF\x02\0\0\0\x18\0\0\0\x04\0\0\0JSON{}  ",
                        _ => b"",
                    },
                );
            }
        }
        // One that the game itself plays counts for its own page only.
        for (file, content) in project.iter().filter(|(file, content)| page == "SKILL.md" || game.get(*file) != Some(*content)) {
            for test in content.split("\n@scene(scenes.").skip(1) {
                let scene = test.split([',', ')']).next().unwrap();
                let sentence = test.split('"').nth(1).unwrap();
                let output = std::process::Command::new(env!("CARGO_BIN_EXE_horizon-player"))
                    .args(["--scene", &format!("scenes/{scene}.scene.hor"), "--scene-test", sentence, "--project"])
                    .arg(&folder)
                    .output()
                    .unwrap();
                let (said, errors) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                assert!(output.status.success(), "{page}, {file}, {sentence}\n{said}\n{errors}");
                played += 1;
            }
        }
    }
    let _ = fs::remove_dir_all(root);
    assert!(played > 15, "only {played} tests in scenes");
}

/// The files that a page shows, each in a fence "hor file=PATH".
#[cfg(all(feature = "nanite", feature = "tools"))]
fn files(page: &str) -> BTreeMap<String, String> {
    let fences = page.split("\n```hor file=").skip(1).map(|fence| {
        let (file, rest) = fence.split_once('\n').expect("a file and its text");
        (file.to_owned(), format!("{}\n", rest.split("\n```").next().expect("the end of a fence")))
    });
    fences.collect()
}
