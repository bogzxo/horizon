//! The skill `horizon-games` in `.agents/skills`: its component lists are those of the engine, its pages have the size that
//! Hex ships, and its links lead somewhere. Hex checks and plays its examples in `tests/game_skill.rs`.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[path = "skill/lists.rs"]
mod lists;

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
