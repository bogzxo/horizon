//! The tools by name: what each says about itself, what it takes and how far it goes. They are in `tools.json`, one on
//! each line, because their words are what a model pays for in every conversation.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::answer::short;
use crate::reads::only_reads;

/// How far a call goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    /// It reads, measures or shows.
    Look,
    /// It changes files or scenes, and that can be undone.
    Change,
    /// It starts a test, a build, the debugger or the game.
    Run,
    /// It runs what the caller wrote, or leaves the project. That is asked each time.
    Ask,
}

/// One tool.
#[derive(Debug, Clone, Deserialize)]
pub struct Tool {
    pub name: String,
    does: Does,
    /// It is about scenes and the running game. A project without one isn't offered it.
    #[serde(default)]
    pub game: bool,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input: Map<String, Value>,
}

#[derive(Deserialize)]
struct File {
    instructions: String,
    tools: Vec<Tool>,
}

static FILE: LazyLock<File> = LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("tools.json is part of the program"));

/// What a program reads once about all of the tools.
#[must_use]
pub fn instructions() -> &'static str {
    &FILE.instructions
}

/// The tools for a project, with a game or without.
pub fn offered(game: bool) -> impl Iterator<Item = &'static Tool> {
    FILE.tools.iter().filter(move |tool| game || !tool.game)
}

/// The tools with what they take and one sentence each, for a program that shows its model only their names at first.
#[must_use]
pub fn in_short(game: bool) -> String {
    let line = |tool: &Tool| {
        let first = tool.description.split_inclusive(". ").next().unwrap_or_default().trim_end();
        format!("- {}({}): {first}", tool.name, takes(&tool.input))
    };
    offered(game).map(line).collect::<Vec<_>>().join("\n")
}

/// What an object may have, such as `path, kind?: model|sound, edits?: [{old, new}]`.
fn takes(object: &Map<String, Value>) -> String {
    /// Keys of an object in a list that are named. Whoever needs more reads the tool's own description.
    const MOST_KEYS: usize = 8;
    let needed: Vec<&str> = object.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let one = |key: &str, about: &Value| {
        let sign = if needed.contains(&key) { "" } else { "?" };
        let words = |list: &Value| list.as_array().map(|list| list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("|"));
        let kind = if let Some(words) = about.get("enum").and_then(words) {
            format!(": {words}")
        } else if let Some(words) = about.pointer("/items/enum").and_then(words) {
            format!(": [{words}]")
        } else if let Some(inner) = about.get("items").and_then(Value::as_object).filter(|inner| inner.contains_key("properties")) {
            let all = takes(inner);
            let some = all.split(", ").take(MOST_KEYS).collect::<Vec<_>>().join(", ");
            format!(": [{{{some}{}}}]", if some.len() < all.len() { ", …" } else { "" })
        } else if about.get("type").and_then(Value::as_str) == Some("array") {
            ": [...]".to_owned()
        } else {
            String::new()
        };
        format!("{key}{sign}{kind}")
    };
    let Some(all) = object.get("properties").and_then(Value::as_object) else { return String::new() };
    // What is needed comes first, in its own order.
    let rest = all.keys().map(String::as_str).filter(|key| !needed.contains(key));
    needed.iter().copied().chain(rest).filter_map(|key| Some(one(key, all.get(key)?))).collect::<Vec<_>>().join(", ")
}

#[must_use]
pub fn find(name: &str) -> Option<&'static Tool> {
    FILE.tools.iter().find(|tool| tool.name == name)
}

impl Tool {
    /// How far the call with these arguments goes. Some tools do more than one thing.
    #[must_use]
    pub fn does(&self, arguments: &Map<String, Value>) -> Does {
        let word = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("");
        let yes = |key: &str| arguments.get(key).and_then(Value::as_bool).unwrap_or(false);
        match self.name.as_str() {
            "quick_fix" if !arguments.contains_key("apply") => Does::Look,
            "run_tests" if yes("list") => Does::Look,
            "build" if word("what") == "export" => Does::Ask,
            "assets" if word("do") == "import" => Does::Ask,
            // It goes as far as `play` with `read`.
            "evaluate" if only_reads(word("code")) => Does::Run,
            "crash" if word("do") == "try_again" => Does::Run,
            "crash" if word("do") == "make_test" => Does::Change,
            "time_travel" if ["status", "who_changed", "trail", "states"].contains(&word("do")) => Does::Look,
            _ => self.does,
        }
    }

    /// What it runs, in words for the question whether it may.
    #[must_use]
    pub fn runs(&self) -> &'static str {
        match self.name.as_str() {
            "run_tests" => "the tests",
            "build" => "builds",
            "debug" => "the debugger",
            _ => "the game",
        }
    }

    /// What a call wants to do, in words for the person who is asked, such as `change src/gate.rs`.
    #[must_use]
    pub fn wants(&self, arguments: &Map<String, Value>) -> String {
        let word = |key: &str| arguments.get(key).and_then(Value::as_str).filter(|word| !word.is_empty()).map(|word| short(word, 120));
        let or = |key: &str, other: &str| word(key).unwrap_or_else(|| other.to_owned());
        let of = |key: &str, front: &str| word(key).map(|word| format!("{front}{word}")).unwrap_or_default();
        match self.name.as_str() {
            "edit_file" if arguments.get("delete") == Some(&Value::Bool(true)) => format!("delete {}", or("path", "a file")),
            "edit_file" => format!("change {}", or("path", "a file")),
            "rename" => format!("rename {} to {}", word("name").unwrap_or_else(|| or("path", "a file")), or("new_name", "?")),
            "quick_fix" => format!("make a repair in {}", or("path", "a file")),
            "run_tests" => format!("run the tests{}{}", of("path", " of "), of("name", " named ")),
            "build" if word("what").as_deref() == Some("export") => "export the game".to_owned(),
            "build" => format!("{} {}", if word("what").as_deref() == Some("build") { "build" } else { "check" }, or("path", "the project")),
            "debug" => format!("use the debugger{}{}", of("do", " to "), of("target", " on ")),
            "scene_edit" => format!("change the scene {}", or("scene", "in front")),
            "terrain" => format!("shape the terrain of {}", or("scene", "the scene in front")),
            "assets" => format!("import {}", or("path", "a file")),
            "evaluate" => format!("run this line of HIDL: {}", or("code", "nothing")),
            "send_input" => "press keys and buttons in the game".to_owned(),
            "film" => "film the game".to_owned(),
            "measure" => format!("measure where the time goes in {}", or("scene", "what runs")),
            "crash" if word("do").as_deref() == Some("make_test") => "write a test from a crash".to_owned(),
            "crash" => "run the game again up to a crash".to_owned(),
            "time_travel" => format!("take the game through time{}", of("do", ", ")),
            _ => format!("run {}", or("scene", "the game")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_short_list_has_every_tool_with_what_it_takes() {
        let short = in_short(true);
        assert_eq!(short.lines().count(), offered(true).count());
        assert!(short.len() < 6_500, "{} characters are too many for every conversation", short.len());
        let line = |name: &str| short.lines().find(|line| line.starts_with(&format!("- {name}("))).unwrap_or_else(|| panic!("{name} is missing"));
        assert!(line("edit_file").contains("(path, ") && line("edit_file").contains("edits?: [{old, new}]"), "{}", line("edit_file"));
        assert!(line("time_travel").contains("(do: status|to|back"), "{}", line("time_travel"));
        assert!(line("symbol").ends_with("what it calls."), "{}", line("symbol"));
        assert!(!in_short(false).contains("scene_edit"));
    }

    #[test]
    fn the_file_is_whole_and_each_input_is_an_object() {
        assert!(!instructions().is_empty());
        let names: Vec<_> = offered(true).map(|tool| tool.name.as_str()).collect();
        assert_eq!((names.len(), offered(false).count()), (31, 16));
        for tool in offered(true) {
            assert_eq!(names.iter().filter(|name| **name == tool.name).count(), 1, "{}", tool.name);
            assert_eq!(tool.input.get("type").and_then(Value::as_str), Some("object"), "{}", tool.name);
            // Claude Code cuts a description at 2 KB when it loads it later.
            assert!(tool.description.len() < 2_000 && tool.description.ends_with('.'), "{}", tool.name);
        }
    }

    /// Whoever may play the game may read its values, and is asked each time about a line that does more.
    #[test]
    fn a_line_that_only_reads_goes_no_further_than_playing() {
        use crate::gate::{Gate, Mode, Verdict};
        let tool = find("evaluate").expect("it is there");
        let judges = |gate: &Gate, code: &str| gate.judge(tool, tool.does(json!({ "code": code }).as_object().expect("an object")));
        let values = "[scene.Office.office.gold, scene.Ada.crew.paid]";
        let judged = Gate::new(Mode::Judged, true);
        assert_eq!([judges(&judged, values), judges(&judged, "scene.Ada.crew.pay(3)")], [Verdict::Go, Verdict::Ask { once: false }]);
        let mut asks = Gate::new(Mode::Ask, true);
        assert_eq!(judges(&asks, values), Verdict::Ask { once: true });
        asks.allow(find("play").expect("it is there"), Does::Run);
        assert_eq!([judges(&asks, values), judges(&asks, "gold = 3")], [Verdict::Go, Verdict::Ask { once: false }]);
        assert!(matches!(judges(&Gate::new(Mode::Plan, true), values), Verdict::No(_)));
    }

    #[test]
    fn a_person_is_asked_in_words() {
        let wants = |name: &str, arguments: Value| find(name).expect("it is there").wants(arguments.as_object().expect("an object"));
        assert_eq!(wants("edit_file", json!({ "path": "src/gate.rs" })), "change src/gate.rs");
        assert_eq!(wants("edit_file", json!({ "path": "src/gate.rs", "delete": true })), "delete src/gate.rs");
        assert_eq!(wants("rename", json!({ "path": "a.rs", "name": "open", "new_name": "shut" })), "rename open to shut");
        assert_eq!(wants("run_tests", json!({ "path": "tests/gate.hor" })), "run the tests of tests/gate.hor");
        assert_eq!(wants("evaluate", json!({ "code": "coins" })), "run this line of HIDL: coins");
        for tool in offered(true).filter(|tool| tool.does(&Map::new()) != Does::Look) {
            assert!(!tool.wants(&Map::new()).contains('_'), "{}", tool.name);
        }
    }

    #[test]
    fn a_tool_that_does_more_than_one_thing_is_judged_by_the_call() {
        let does = |name: &str, arguments: Value| find(name).expect("it is there").does(arguments.as_object().expect("an object"));
        assert_eq!(does("quick_fix", json!({ "line": 3 })), Does::Look);
        assert_eq!(does("quick_fix", json!({ "line": 3, "apply": 1 })), Does::Change);
        assert_eq!(does("build", json!({})), Does::Run);
        assert_eq!(does("build", json!({ "what": "export" })), Does::Ask);
        assert_eq!(does("crash", json!({ "do": "try_again" })), Does::Run);
        assert_eq!(does("time_travel", json!({ "do": "who_changed" })), Does::Look);
        assert_eq!(does("time_travel", json!({ "do": "replay" })), Does::Run);
        assert_eq!(does("evaluate", json!({ "code": "coins + 1" })), Does::Run);
        assert_eq!(does("evaluate", json!({ "code": "heal(3)" })), Does::Ask);
    }
}
