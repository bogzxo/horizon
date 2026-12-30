//! What the code of a project means and what is wrong in it, and changes that are checked at once. The answers come from
//! the language servers. Where a language has none, the look of the text has to do, and the answer says so.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use horizon_tooling::lsp::{LspPosition, LspRange};
use horizon_tooling::lsp_client::Answer as Reply;
use horizon_tooling::lsp_encoding::byte_to_column;
use horizon_tooling::{CodeAction, HierarchyItem, PendingRequest, Place, Symbol};
use regex::Regex;
use serde::{Deserialize, Deserializer};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::answer::{Lines, MOST_TEXT, short};
use crate::edit::{Replacement, replace};
use crate::files::{Files, Hit, glob, listed, numbered, write_hits};
use crate::outline::{Reader, Source};
use crate::{Answer, Cancel, Change, Changed, Level, NewText, NoServer, Part, Problem, Project, Served};

/// How long a language server may take for one answer.
const FOR_AN_ANSWER: Duration = Duration::from_secs(15);
/// How long to wait for one that starts or reads the project. After that the answer says it may be incomplete.
const FOR_A_START: Duration = Duration::from_secs(20);
/// How long to wait for the problems of a changed file.
const FOR_A_CHECK: Duration = Duration::from_secs(10);
/// The most files that are opened in language servers to know the problems of a project, and the most kinds of files.
const MOST_LOOKED_AT: usize = 30;
const MOST_KINDS: usize = 5;
/// The most characters of an answer with several files. It is larger than others, because it takes the place of many of them.
const MOST_READ: usize = 48_000;
/// The most files that are named because they had no room in it.
const MOST_LEFT: usize = 30;
/// How long a server may take to say that a check begins.
const FOR_MORE_WORK: Duration = Duration::from_millis(250);
/// How far a name may stand from the line that was given, because lines move with edits.
const NEAR: usize = 3;

/// The tools for code, for one project.
pub struct Code {
    project: Arc<dyn Project>,
    files: Arc<Files>,
    offered: Mutex<Offered>,
    /// Why files weren't checked, each reason as it was said once.
    reasons: Mutex<HashSet<String>>,
}

/// Repairs as they were listed, so that one can be chosen by its number.
#[derive(Default)]
struct Offered {
    path: PathBuf,
    line: usize,
    text: String,
    actions: Vec<CodeAction>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Problems {
    path: Option<String>,
    severity: Option<Severity>,
    limit: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Severity {
    Error,
    Warning,
    All,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meaning {
    path: String,
    line: usize,
    name: String,
    want: Option<Vec<Want>>,
    limit: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Want {
    Type,
    Definition,
    Implementations,
    References,
    Callers,
    Callees,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    query: String,
    kind: Option<Kind>,
    limit: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Function,
    Type,
    Behaviour,
    Entity,
    Any,
}

impl Kind {
    /// Whether a kind as the outline or a language server names it is meant.
    fn takes(self, kind: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Function => matches!(kind, "function" | "method" | "constructor" | "operator" | "macro"),
            Self::Type => matches!(kind, "type" | "class" | "struct" | "enum" | "interface" | "type-parameter" | "behaviour"),
            Self::Behaviour => kind == "behaviour",
            Self::Entity => kind == "entity",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Outline {
    path: Option<String>,
    max_tokens: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: Option<String>,
    #[serde(default, deserialize_with = "one_or_more")]
    paths: Vec<String>,
    from: Option<usize>,
    lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    pattern: String,
    files: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: String,
    #[serde(default)]
    edits: Vec<Replacement>,
    content: Option<String>,
    #[serde(default)]
    delete: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    path: String,
    line: Option<usize>,
    name: Option<String>,
    new_name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuickFix {
    path: String,
    line: usize,
    apply: Option<usize>,
}

/// The arguments of a tool. The error names what is wrong with them.
pub fn arguments<T: DeserializeOwned>(given: Value) -> Result<T, String> {
    let given = if given.is_null() { Value::Object(serde_json::Map::new()) } else { given };
    serde_json::from_value(given).map_err(|why| format!("The arguments don't fit: {why}."))
}

/// Reads a list of texts whose only one may stand there without the brackets, because models leave them out.
pub fn one_or_more<'de, D: Deserializer<'de>>(given: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged, expecting = "a text or a list of texts")]
    enum Given {
        One(String),
        More(Vec<String>),
    }
    Ok(match Given::deserialize(given)? {
        Given::One(one) => vec![one],
        Given::More(all) => all,
    })
}

/// Waits until something is so, `false` when it isn't in time.
fn until(most: Duration, cancel: &Cancel, is_so: impl Fn() -> bool) -> bool {
    let end = Instant::now() + most;
    loop {
        if is_so() {
            return true;
        }
        if cancel.is_stopped() || Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// The answer to what a language server was asked, none when it doesn't do that.
pub fn answer_of(asked: Option<PendingRequest>, cancel: &Cancel) -> Result<Option<Reply>, String> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    let end = Instant::now() + FOR_AN_ANSWER;
    loop {
        if let Some(reply) = asked.wait(Duration::from_millis(100)) {
            return match reply.failure() {
                Some(why) => Err(why.to_owned()),
                None => Ok(Some(reply)),
            };
        }
        if cancel.is_stopped() || Instant::now() >= end {
            asked.discard();
            return Err(if cancel.is_stopped() { "It was stopped." } else { "The language server didn't answer in time." }.to_owned());
        }
    }
}

const fn is_word(character: char) -> bool {
    character == '_' || character.is_ascii_alphanumeric() || !character.is_ascii()
}

/// Where a name stands in a line as a word of its own, in bytes.
fn word_in(line: &str, name: &str) -> Option<usize> {
    line.match_indices(name).map(|(at, _)| at).find(|at| {
        // A name such as `operator+` doesn't begin or end like a word.
        let before = line[..*at].chars().next_back().is_some_and(is_word) && name.chars().next().is_some_and(is_word);
        let after = line[at + name.len()..].chars().next().is_some_and(is_word) && name.chars().next_back().is_some_and(is_word);
        !before && !after
    })
}

/// The line, from 0, and the byte in it where a name stands, in the given line (from 1) or one near it.
fn locate(text: &str, line: usize, name: &str) -> Result<(usize, usize), String> {
    // Someone may give the whole path of a name, the last part of it is what stands for it.
    let last = name.trim().rsplit([':', '.']).next().unwrap_or("").trim_end_matches("()");
    if last.is_empty() {
        return Err("Which name? name is empty.".to_owned());
    }
    let lines: Vec<&str> = text.lines().collect();
    let wanted = line.saturating_sub(1);
    let near = (0..=NEAR).flat_map(|away| [wanted.checked_sub(away), Some(wanted + away)]).flatten();
    for at in near {
        if let Some(found) = lines.get(at).and_then(|line| word_in(line, last)) {
            return Ok((at, found));
        }
    }
    let others: Vec<String> = lines.iter().enumerate().filter(|(_, line)| word_in(line, last).is_some()).take(8).map(|(at, _)| (at + 1).to_string()).collect();
    Err(match lines.get(wanted) {
        _ if !others.is_empty() => format!("{last} isn't in line {line}. It is in lines {}.", others.join(", ")),
        Some(there) if !there.trim().is_empty() => format!("{last} isn't in this file. Line {line} is: {}", short(there, 160)),
        _ => format!("{last} isn't in this file."),
    })
}

/// How well a name fits what is looked for, the lower the better.
fn fit(name: &str, query: &str) -> Option<usize> {
    let (low, wanted) = (name.to_lowercase(), query.to_lowercase());
    if name == query {
        return Some(0);
    }
    if low == wanted {
        return Some(1);
    }
    if low.starts_with(&wanted) {
        return Some(2);
    }
    if low.contains(&wanted) {
        return Some(3);
    }
    // Several parts in any order, such as "gate open" or "GateOpen" for `open_the_gate`.
    let mut parts: Vec<String> = vec![String::new()];
    let mut was_small = false;
    for character in query.chars() {
        if !character.is_alphanumeric() || (character.is_uppercase() && was_small) {
            parts.push(String::new());
        }
        if character.is_alphanumeric() {
            parts.last_mut().expect("there is one").extend(character.to_lowercase());
        }
        was_small = character.is_lowercase();
    }
    parts.retain(|part| !part.is_empty());
    (parts.len() > 1 && parts.iter().all(|part| low.contains(part.as_str()))).then_some(4)
}

/// Problems that are in one list and not in the other. Lines move with an edit, so they don't count.
fn only_in<'a>(these: &'a [Problem], those: &[Problem]) -> Vec<&'a Problem> {
    let about = |it: &Problem| (it.path.clone(), it.level, it.message.clone(), it.source.clone());
    let mut counted: HashMap<_, usize> = HashMap::new();
    for it in those {
        *counted.entry(about(it)).or_insert(0) += 1;
    }
    let is_new = |it: &&Problem| match counted.get_mut(&about(it)) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    };
    these.iter().filter(is_new).collect()
}

fn count_of(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

impl Code {
    #[must_use]
    pub fn new(project: Arc<dyn Project>, files: Arc<Files>) -> Self {
        Self { project, files, offered: Mutex::default(), reasons: Mutex::default() }
    }

    /// Runs one of the tools for code. None for a tool that isn't one.
    #[must_use]
    pub fn call(&self, tool: &str, given: Value, cancel: &Cancel) -> Option<Answer> {
        Some(match tool {
            "problems" => arguments(given).and_then(|it| self.tell_problems(&it, cancel)).into(),
            "symbol" => arguments(given).and_then(|it| self.symbol(&it, cancel)).into(),
            "find_symbols" => arguments(given).and_then(|it| self.find(&it, cancel)).into(),
            "outline" => arguments(given).and_then(|it| self.outline(&it, cancel)).into(),
            "read_file" => arguments(given).and_then(|it| self.read(&it)).unwrap_or_else(Answer::error),
            "search" => arguments(given).and_then(|it| self.search(&it, cancel)).into(),
            "edit_file" => arguments(given).and_then(|it| self.edit(&it, cancel)).into(),
            "rename" => arguments(given).and_then(|it| self.rename(&it, cancel)).into(),
            "quick_fix" => arguments(given).and_then(|it| self.quick_fix(&it, cancel)).into(),
            _ => return None,
        })
    }

    fn show(&self, path: &Path) -> String {
        self.project.folders().show(path)
    }

    /// Lets a language server get ready. Says what it is still at work on when that takes too long.
    fn settle(&self, served: &Served, path: &Path, cancel: &Cancel) -> Result<Option<String>, String> {
        let server = &served.server;
        let started = until(FOR_A_START, cancel, || server.is_ready() || server.failure().is_some());
        if let Some(why) = server.failure() {
            return Err(format!("{} stopped: {why}", server.name()));
        }
        if !started {
            return Err(format!("{} is still starting, ask again in a moment.", server.name()));
        }
        until(FOR_A_START, cancel, || self.project.busy(path).is_none());
        Ok(self.project.busy(path).map(|work| format!("{} is still at work ({work}), so something may be missing here.", server.name())))
    }

    // -- problems ------------------------------------------------------------------------

    fn tell_problems(&self, asked: &Problems, cancel: &Cancel) -> Result<String, String> {
        let path = asked.path.as_deref().map(|given| self.project.folders().resolve(given)).transpose()?;
        let file = path.as_deref().filter(|path| path.is_file());
        let mut notes = Vec::new();
        if let Some(file) = file {
            match self.project.server(file) {
                Ok(served) => {
                    match self.settle(&served, file, cancel) {
                        Ok(note) => notes.extend(note),
                        Err(why) => notes.push(why),
                    }
                    if !until(FOR_A_CHECK, cancel, || self.project.is_checked(file)) {
                        notes.push("The file isn't checked yet, so ask again in a moment.".to_owned());
                    }
                }
                Err(why) => notes.push(why.to_string()),
            }
        } else {
            notes = self.look_at_all(path.as_deref(), cancel);
        }
        let least = match asked.severity.unwrap_or(Severity::Warning) {
            Severity::Error => Level::Error,
            Severity::Warning => Level::Warning,
            Severity::All => Level::Hint,
        };
        let mut found = self.project.problems(file);
        if let Some(folder) = path.as_deref().filter(|_| file.is_none()) {
            found.retain(|it| it.path.starts_with(folder));
        }
        found.retain(|it| it.level <= least);
        let mut lines = Lines::new(asked.limit.unwrap_or(30).clamp(1, 300));
        let count = |level| found.iter().filter(|it| it.level == level).count();
        lines.note(&match (count(Level::Error), count(Level::Warning), count(Level::Hint)) {
            (0, 0, 0) => "No problems are known.".to_owned(),
            (errors, warnings, 0) => format!("{}, {}", count_of(errors, "error"), count_of(warnings, "warning")),
            (errors, warnings, hints) => format!("{}, {}, {}", count_of(errors, "error"), count_of(warnings, "warning"), count_of(hints, "hint")),
        });
        self.write_problems(found.iter().collect(), &mut lines);
        notes.iter().for_each(|note| lines.note(note));
        Ok(lines.finish("Ask with a path or a larger limit."))
    }

    /// Lets the language servers look at the files below a folder or of the whole project, since most of them only know those that
    /// are open. Gives what has to be said about it: a list without problems isn't worth much while half of the files are missing.
    fn look_at_all(&self, folder: Option<&Path>, cancel: &Cancel) -> Vec<String> {
        let folders = self.project.folders();
        let roots = folder.map_or_else(|| folders.all().to_vec(), |folder| vec![folder.to_path_buf()]);
        let mut kinds: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for path in roots.iter().flat_map(|root| crate::files::below(root)).filter(|path| Reader::for_file(path).is_some()) {
            let kind = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            kinds.entry(kind).or_default().push(path);
        }
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by_key(|(_, files)| std::cmp::Reverse(files.len()));
        kinds.truncate(MOST_KINDS);
        let mut notes: Vec<String> = Vec::new();
        let mut looked = Vec::new();
        let mut room = MOST_LOOKED_AT;
        let count = kinds.len();
        for (at, (kind, files)) in kinds.into_iter().enumerate() {
            // Each kind that is still to come gets a few as well.
            let part = room.saturating_sub((count - at - 1) * 3).min(files.len());
            let mut had = 0;
            for path in files.iter().take(part) {
                if cancel.is_stopped() {
                    return notes;
                }
                let why = match self.project.server(path) {
                    Ok(served) if had == 0 => match self.settle(&served, path, cancel) {
                        Ok(note) => {
                            notes.extend(note);
                            None
                        }
                        Err(why) => Some(why),
                    },
                    Ok(_) => None,
                    Err(NoServer::NotKnown) => break,
                    Err(why) => Some(why.to_string()),
                };
                if let Some(why) = why {
                    if !notes.contains(&why) {
                        notes.push(why);
                    }
                    break;
                }
                had += 1;
                looked.push(path.clone());
            }
            room -= had;
            if had > 0 && had < files.len() {
                notes.push(format!("Of {} files with .{kind} {had} were looked at. build checks all of the project.", files.len()));
            }
        }
        if looked.is_empty() && notes.is_empty() {
            notes.push("There is no language server for the files here. build may check them.".to_owned());
        }
        if !until(FOR_A_CHECK, cancel, || looked.iter().all(|path| self.project.is_checked(path))) {
            notes.push("Some files aren't checked yet, so ask again in a moment.".to_owned());
        }
        notes
    }

    /// The problems, errors first. Of several in one line only the first is shown, the others mostly follow from it.
    fn write_problems(&self, mut problems: Vec<&Problem>, lines: &mut Lines) {
        problems.sort_by(|a, b| (a.level, &a.path, a.line, a.column).cmp(&(b.level, &b.path, b.line, b.column)));
        let mut in_line: HashMap<(&Path, u32), usize> = HashMap::new();
        for it in &problems {
            *in_line.entry((&it.path, it.line)).or_insert(0) += 1;
        }
        for it in &problems {
            let Some(count) = in_line.remove(&(it.path.as_path(), it.line)) else {
                continue;
            };
            let place = if it.line == 0 { String::new() } else { format!(":{}:{}", it.line, it.column) };
            let message = it.message.split_whitespace().collect::<Vec<_>>().join(" ");
            let others = if count > 1 { format!(" (and {} more in this line)", count - 1) } else { String::new() };
            lines.push(&format!("{}{place} {}: {}{others} [{}]", self.show(&it.path), it.level.word(), short(&message, 400), it.source));
        }
    }

    /// What a change did to the problems of the project.
    fn after(&self, before: &[Problem], changed: &[PathBuf], cancel: &Cancel) -> String {
        let mut waits = Vec::new();
        let mut unknown: Option<String> = None;
        for path in changed.iter().filter(|path| path.is_file()).take(20) {
            match self.project.server(path) {
                Ok(_) => waits.push(path.clone()),
                Err(NoServer::NotKnown) => {}
                Err(why) => unknown = Some(why.to_string()),
            }
        }
        let mut checked = until(FOR_A_CHECK, cancel, || waits.iter().all(|path| self.project.is_checked(path)));
        if checked && !waits.is_empty() {
            // What a server only does with a saved file, such as `cargo check`, begins a moment later.
            until(FOR_MORE_WORK, cancel, || waits.iter().any(|path| self.project.busy(path).is_some()));
            checked = until(FOR_A_CHECK, cancel, || waits.iter().all(|path| self.project.busy(path).is_none()));
        }
        let now = self.project.problems(None);
        let (new, gone) = (only_in(&now, before), only_in(before, &now));
        let new: Vec<_> = new.into_iter().filter(|it| it.level != Level::Hint).collect();
        let gone = gone.into_iter().filter(|it| it.level != Level::Hint).count();
        let mut lines = Lines::new(20);
        if !new.is_empty() {
            lines.note(&format!("{}:", count_of(new.len(), "new problem")));
            self.write_problems(new, &mut lines);
        } else if checked && !waits.is_empty() {
            lines.note("No new problems.");
        }
        if gone > 0 {
            lines.note(&format!("{} {} gone.", count_of(gone, "problem"), if gone == 1 { "is" } else { "are" }));
        }
        let left = now.iter().filter(|it| it.level == Level::Error && changed.contains(&it.path)).count();
        if left > 0 {
            lines.note(&format!("{} left in what was changed.", count_of(left, "error")));
        }
        if !checked {
            lines.note("The language server isn't done with it, so ask for problems in a moment.");
        }
        if let Some(why) = unknown {
            // It is the same for every file of that kind, so one time is enough.
            let is_new = self.reasons.lock().unwrap_or_else(PoisonError::into_inner).insert(why.clone());
            lines.note(&if is_new { format!("Not checked. {why} If the project is built, build finds its errors all the same.") } else { "Not checked.".to_owned() });
        }
        lines.finish("Ask for problems.")
    }

    fn write_not_saved(&self, changed: &Changed, said: &mut String) {
        if !changed.not_saved.is_empty() {
            let names: Vec<String> = changed.not_saved.iter().map(|path| self.show(path)).collect();
            said.push_str(&format!("\nThe person has unsaved text in {}, so the change is in the editor and not on the disk yet.", names.join(", ")));
        }
        if !changed.formatted.is_empty() {
            let names: Vec<String> = changed.formatted.iter().map(|path| self.show(path)).collect();
            said.push_str(&format!("\n{} was formatted as on every save, so read it again before you change it further.", names.join(", ")));
        }
    }

    // -- meaning -------------------------------------------------------------------------

    fn symbol(&self, asked: &Meaning, cancel: &Cancel) -> Result<String, String> {
        let path = self.project.folders().resolve(&asked.path)?;
        let text = self.project.text(&path)?;
        let (line, byte) = locate(&text, asked.line, &asked.name)?;
        let want = asked.want.clone().filter(|it| !it.is_empty()).unwrap_or_else(|| vec![Want::Type, Want::Definition]);
        let limit = asked.limit.unwrap_or(40).clamp(1, 500);
        let served = match self.project.server(&path) {
            Ok(served) => served,
            Err(why) => return self.symbol_by_text(asked, &why, limit, cancel),
        };
        let note = match self.settle(&served, &path, cancel) {
            Ok(note) => note,
            Err(why) => return self.symbol_by_text(asked, &NoServer::Off(why), limit, cancel),
        };
        let server = &served.server;
        let row = u32::try_from(line).unwrap_or(u32::MAX);
        let column = byte_to_column(text.lines().nth(line).unwrap_or(""), byte, server.position_encoding());
        let wants = |it| want.contains(&it);
        // All at once, a server answers most of them together as fast as one.
        let hover = wants(Want::Type).then(|| server.hover(&served.path, row, column)).flatten();
        let definition = wants(Want::Definition).then(|| server.definition(&served.path, row, column)).flatten();
        let implementations = wants(Want::Implementations).then(|| server.implementation(&served.path, row, column)).flatten();
        let references = wants(Want::References).then(|| server.references(&served.path, row, column, false)).flatten();
        let calls = (wants(Want::Callers) || wants(Want::Callees)).then(|| server.prepare_call_hierarchy(&served.path, row, column)).flatten();
        let mut said: Vec<String> = Vec::new();
        let not_offered = |what: &str| format!("{what}: {} doesn't tell.", server.name());
        if wants(Want::Type) {
            match answer_of(hover, cancel) {
                Ok(reply) => said.extend(reply.and_then(Reply::hover).map(|text| short_text(&text, 40))),
                Err(why) => said.push(format!("Type: {why}")),
            }
        }
        for (wanted, title, asked) in [
            (Want::Definition, "Definition", definition),
            (Want::Implementations, "Implementations", implementations),
            (Want::References, "References", references),
        ] {
            if !wants(wanted) {
                continue;
            }
            said.push(match answer_of(asked, cancel) {
                Ok(None) => not_offered(title),
                Ok(Some(reply)) => self.write_places(title, &reply.places(), limit, wanted == Want::Definition),
                Err(why) => format!("{title}: {why}"),
            });
        }
        if wants(Want::Callers) || wants(Want::Callees) {
            match answer_of(calls, cancel) {
                Ok(None) => said.push(not_offered("Calls")),
                Ok(Some(reply)) => match reply.hierarchy().first() {
                    Some(item) => {
                        for (wanted, title) in [(Want::Callers, "Callers"), (Want::Callees, "Callees")] {
                            if wants(wanted) {
                                said.push(self.write_calls(title, item, server, wanted == Want::Callers, limit, cancel));
                            }
                        }
                    }
                    None => said.push(format!("Calls: {} isn't a function.", asked.name)),
                },
                Err(why) => said.push(format!("Calls: {why}")),
            }
        }
        said.retain(|part| !part.is_empty());
        if said.is_empty() {
            said.push(format!("{} says nothing about {}.", server.name(), asked.name));
        }
        said.extend(note);
        Ok(said.join("\n"))
    }

    /// A line of any file a server pointed at, also one of a library outside of the project.
    fn text_of(&self, path: &Path) -> Option<String> {
        self.project.text(path).ok().or_else(|| std::fs::read_to_string(path).ok())
    }

    fn write_places(&self, title: &str, places: &[Place], limit: usize, with_text: bool) -> String {
        if places.is_empty() {
            return format!("{title}: none");
        }
        let mut by_file: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for place in places {
            by_file.entry(&place.path).or_default().push(place.range.start.line as usize);
        }
        if with_text && places.len() == 1 {
            let place = &places[0];
            let line = place.range.start.line as usize;
            let Some(text) = place.on_disk().then(|| self.text_of(Path::new(&place.path))).flatten() else {
                return format!("{title}: {}", place.path);
            };
            return format!("{title}: {}:{}\n{}", self.show(Path::new(&place.path)), line + 1, beginning_of(&text, line));
        }
        let mut lines = Lines::new(limit);
        lines.note(&format!("{title}: {} in {}", places.len(), count_of(by_file.len(), "file")));
        let mut hits = Vec::new();
        for (path, mut rows) in by_file {
            rows.sort_unstable();
            rows.dedup();
            let path = Path::new(path);
            let text = self.text_of(path).unwrap_or_default();
            let all: Vec<&str> = text.lines().collect();
            hits.extend(rows.into_iter().map(|row| Hit { path: path.to_path_buf(), line: row + 1, text: short(all.get(row).unwrap_or(&""), 200) }));
        }
        write_hits(&hits, |path| self.show(path), &mut lines);
        lines.finish("Ask with a larger limit.")
    }

    fn write_calls(&self, title: &str, item: &HierarchyItem, server: &horizon_tooling::LanguageServer, incoming: bool, limit: usize, cancel: &Cancel) -> String {
        let asked = if incoming { server.incoming_calls(item) } else { server.outgoing_calls(item) };
        let calls = match answer_of(asked, cancel) {
            Ok(reply) => reply.map(Reply::calls).unwrap_or_default(),
            Err(why) => return format!("{title}: {why}"),
        };
        if calls.is_empty() {
            return format!("{title}: none");
        }
        let mut lines = Lines::new(limit);
        lines.note(&format!("{title}: {}", calls.len()));
        for call in &calls {
            let declared = &call.other.declared;
            let sites: Vec<String> = call.sites.iter().take(6).map(|site| (site.range.start.line + 1).to_string()).collect();
            let at = if sites.is_empty() { String::new() } else { format!(", called in line {}", sites.join(", ")) };
            lines.push(&format!("{}:{} {}{at}", self.show(Path::new(&declared.path)), declared.range.start.line + 1, call.other.name));
        }
        lines.finish("Ask with a larger limit.")
    }

    /// What the text alone says about a name, where no language server does.
    fn symbol_by_text(&self, asked: &Meaning, why: &NoServer, limit: usize, cancel: &Cancel) -> Result<String, String> {
        let name = asked.name.trim().rsplit([':', '.']).next().unwrap_or("").trim_end_matches("()");
        let word = Regex::new(&format!(r"(?:^|\W){}(?:\W|$)", regex::escape(name))).map_err(|why| why.to_string())?;
        let sources = self.sources(cancel);
        let mut lines = Lines::new(limit);
        lines.note(&format!("{why} So this is only what the text says."));
        for source in &sources {
            for it in source.declared.iter().filter(|it| it.name == name) {
                lines.push(&format!("Declared: {}:{} {}", source.shown, it.line, it.signature));
            }
        }
        let (hits, count) = self.files.search(&*self.project, self.project.folders().all(), &word, None, limit, cancel);
        lines.note(&format!("The word stands in {}", count_of(count, "line")));
        write_hits(&hits, |path| self.show(path), &mut lines);
        Ok(lines.finish("Ask with a larger limit."))
    }

    // -- finding -------------------------------------------------------------------------

    /// What all files of the project declare.
    fn sources(&self, cancel: &Cancel) -> Vec<Source> {
        let files: Vec<PathBuf> = self.project.folders().all().iter().flat_map(|root| crate::files::below(root)).collect();
        self.files.sources(&*self.project, &files, cancel)
    }

    fn find(&self, asked: &Find, cancel: &Cancel) -> Result<String, String> {
        let query = asked.query.trim();
        if query.is_empty() {
            return Err("Which name? query is empty. outline shows a map of the project.".to_owned());
        }
        let kind = asked.kind.unwrap_or(Kind::Any);
        // The servers look while the files are read.
        let limit = asked.limit.unwrap_or(30).clamp(1, 300);
        let servers: Vec<_> = self.project.servers().into_iter().filter(|server| server.is_ready()).collect();
        let asked: Vec<_> = servers.iter().map(|server| server.workspace_symbols(query, 200)).collect();
        let mut found: Vec<(usize, usize, String, usize, String)> = Vec::new();
        let mut seen: HashSet<(String, usize)> = HashSet::new();
        for source in self.sources(cancel) {
            for it in source.declared.iter().filter(|it| kind.takes(it.kind) && (it.kind != "heading" || kind == Kind::Any)) {
                if let Some(fit) = fit(&it.name, query) {
                    seen.insert((source.shown.clone(), it.line));
                    // Headings are texts, a name in code is meant more often.
                    let fit = if it.kind == "heading" { fit + 5 } else { fit };
                    found.push((fit, it.name.len(), source.shown.clone(), it.line, it.signature.clone()));
                }
            }
        }
        let folders = self.project.folders();
        for asked in asked {
            let Ok(Some(reply)) = answer_of(asked, cancel) else {
                continue;
            };
            for it in reply.workspace_symbols().into_iter().filter(|it| kind.takes(it.kind)) {
                let (Some(place), Some(fit)) = (&it.place, fit(&it.name, query)) else {
                    continue;
                };
                let path = Path::new(&place.path);
                if !place.on_disk() || !folders.contain(path) {
                    continue;
                }
                let (shown, line) = (folders.show(path), place.range.start.line as usize + 1);
                // The server may count the line of its attributes as the first.
                if (line..=line + 3).all(|line| !seen.contains(&(shown.clone(), line))) && seen.insert((shown.clone(), line)) {
                    let inside = if it.container.is_empty() { String::new() } else { format!(" in {}", it.container) };
                    found.push((fit, it.name.len(), shown, line, format!("{} {}{inside}", it.kind, it.name)));
                }
            }
        }
        if found.is_empty() {
            return Ok(format!("Nothing is declared with {query} in its name. search looks through all text."));
        }
        found.sort();
        let mut lines = Lines::new(limit);
        for (_, _, file, line, signature) in found {
            lines.push(&format!("{file}:{line}  {signature}"));
        }
        Ok(lines.finish("Ask with more of the name or a larger limit."))
    }

    fn outline(&self, asked: &Outline, cancel: &Cancel) -> Result<String, String> {
        let folders = self.project.folders();
        let path = folders.resolve(asked.path.as_deref().unwrap_or(""))?;
        let most = asked.max_tokens.unwrap_or(1_500).clamp(100, 6_000);
        if path.is_dir() {
            let map = self.files.map(&*self.project, &path, most, cancel);
            return Ok(if map.is_empty() { listed(&path, &folders.show(&path)) } else { map });
        }
        let text = self.project.text(&path)?;
        let declared = Reader::for_file(&path).map(|reader| reader.read(&text)).unwrap_or_default();
        // A line has about fifteen tokens.
        let mut lines = Lines::new(most / 15);
        lines.note(&format!("{} has {}", folders.show(&path), count_of(text.lines().count(), "line")));
        let more = "Ask with larger max_tokens.";
        if !declared.is_empty() {
            let all: Vec<&str> = text.lines().collect();
            for it in declared {
                let line = all.get(it.line - 1).unwrap_or(&"");
                let indent = line.len() - line.trim_start().len();
                lines.push(&format!("{:>5}  {}{}", it.line, " ".repeat(indent.min(16)), it.signature));
            }
            return Ok(lines.finish(more));
        }
        match self.project.server(&path) {
            Ok(served) => {
                self.settle(&served, &path, cancel)?;
                let symbols = answer_of(served.server.document_symbols(&served.path), cancel)?.map(Reply::symbols).unwrap_or_default();
                write_symbols(&symbols, 0, &mut lines);
                if symbols.is_empty() {
                    lines.note("Nothing is declared in it.");
                }
            }
            Err(why) => lines.note(&why.to_string()),
        }
        Ok(lines.finish(more))
    }

    fn read(&self, asked: &Read) -> Result<Answer, String> {
        let folders = self.project.folders();
        let given: Vec<&String> = asked.path.iter().chain(&asked.paths).collect();
        let (from, lines) = (asked.from.unwrap_or(1), asked.lines.unwrap_or(usize::MAX).max(1));
        match given.as_slice() {
            [] => return Err("Which file? Give path, or paths for several.".to_owned()),
            [path] if !path.contains(['*', '?', '{', '[']) || folders.resolve(path).is_ok() => return self.read_one(&folders.resolve(path)?, from, lines),
            _ => {}
        }
        let mut wanted: Vec<PathBuf> = Vec::new();
        let mut said = String::new();
        let mut aside = Vec::new();
        for path in given {
            let found = match folders.resolve(path) {
                Ok(found) => vec![found],
                Err(_) if path.contains(['*', '?', '{', '[']) => {
                    let files = glob(path)?;
                    folders.all().iter().flat_map(|root| crate::files::below(root)).filter(|file| files.is_match(folders.show(file))).collect()
                }
                Err(why) => {
                    aside.push(why);
                    continue;
                }
            };
            if found.is_empty() {
                aside.push(format!("No file is named {path}."));
            }
            for file in found {
                if !wanted.contains(&file) {
                    wanted.push(file);
                }
            }
        }
        let (mut full, mut no_text) = (Vec::new(), Vec::new());
        for path in &wanted {
            let shown = folders.show(path);
            if path.is_dir() {
                said.push_str(&format!("== {}\n\n", listed(path, &shown)));
                continue;
            }
            if full.len() >= MOST_LEFT {
                full.push(shown);
                continue;
            }
            let Ok(text) = self.project.text(path) else {
                no_text.push(shown);
                continue;
            };
            let count = text.lines().count();
            let room = MOST_READ.saturating_sub(said.len());
            // One that has no room is left out whole, because half a file only leads to another question.
            let text = numbered(&text, from, lines, MOST_READ);
            if text.len() > room && !said.is_empty() {
                full.push(format!("{shown} ({count} lines)"));
                continue;
            }
            self.project.has_seen(path);
            said.push_str(&format!("== {shown}, {count} {}\n{text}\n\n", if count == 1 { "line" } else { "lines" }));
        }
        let some = |names: &[String]| {
            let more = names.len().saturating_sub(MOST_LEFT);
            names[..names.len() - more].join(", ") + &if more > 0 { format!(" and {more} more") } else { String::new() }
        };
        if !no_text.is_empty() {
            aside.push(format!("Not text, so ask for an image by itself: {}.", some(&no_text)));
        }
        if !full.is_empty() {
            aside.push(format!("No room for {}. Ask for them in another call.", some(&full)));
        }
        if said.is_empty() {
            return Err(aside.join("\n"));
        }
        said.push_str(&aside.join("\n"));
        Ok(Answer { parts: vec![Part::Text(said.trim_end().to_owned())], failed: false })
    }

    fn read_one(&self, path: &Path, from: usize, lines: usize) -> Result<Answer, String> {
        let folders = self.project.folders();
        let shown = folders.show(path);
        if path.is_dir() {
            return Ok(Answer::text(listed(path, &shown)));
        }
        let extension = path.extension().map(|it| it.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let image = match extension.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            "gif" => Some("image/gif"),
            _ => None,
        };
        if let Some(mime) = image {
            let bytes = std::fs::read(path).map_err(|why| format!("{shown} can't be read: {why}"))?;
            if bytes.len() > 4 << 20 {
                return Err(format!("{shown} has {} MB, that is too much for a model to look at.", bytes.len() >> 20));
            }
            return Ok(Answer::text(shown).with_image(mime, &bytes));
        }
        self.project.has_seen(path);
        let text = self.project.text(path)?;
        Ok(Answer::text(numbered(&text, from, lines, MOST_TEXT - 200)))
    }

    fn search(&self, asked: &Search, cancel: &Cancel) -> Result<String, String> {
        if asked.pattern.is_empty() {
            return Err("Which text? pattern is empty.".to_owned());
        }
        let pattern = Regex::new(&asked.pattern).map_err(|why| {
            let why = why.to_string();
            let last = why.lines().last().unwrap_or("").trim_start_matches("error: ").to_owned();
            format!("The pattern isn't a regular expression: {last}. Put a backslash before a bracket or dot that is meant as it stands.")
        })?;
        let files = asked.files.as_deref().filter(|it| !it.trim().is_empty()).map(glob).transpose()?;
        let limit = asked.limit.unwrap_or(50).clamp(1, 500);
        let folders = self.project.folders();
        let (hits, count) = self.files.search(&*self.project, folders.all(), &pattern, files.as_ref(), limit, cancel);
        if hits.is_empty() {
            let place = asked.files.as_deref().map(|files| format!(" in {files}")).unwrap_or_default();
            return Ok(format!("Nothing found{place}. Upper and lower case count, (?i) at the start ignores them."));
        }
        let mut lines = Lines::new(limit);
        write_hits(&hits, |path| folders.show(path), &mut lines);
        let mut said = lines.finish("");
        if count > hits.len() {
            said.push_str(&format!("\n... {} more. Narrow the pattern or files, or ask with a larger limit.", count - hits.len()));
        }
        Ok(said)
    }

    // -- changing ------------------------------------------------------------------------

    fn edit(&self, asked: &Edit, cancel: &Cancel) -> Result<String, String> {
        let path = self.project.folders().resolve_to_write(&asked.path)?;
        if path.is_dir() {
            return Err(format!("{} is a folder.", asked.path));
        }
        let is_there = path.exists();
        let shown = self.show(&path);
        if let Some(changed) = is_there.then(|| self.project.meanwhile(&path)).flatten() {
            return Err(format!("{changed}\nNothing was changed. Send it again if it still fits, and leave the work of the others as it is."));
        }
        let old = if is_there { Some(self.project.text(&path)?) } else { None };
        if asked.delete {
            let Some(before) = old else { return Err(format!("{shown} isn't there.")) };
            if asked.content.is_some() || !asked.edits.is_empty() {
                return Err("Give delete alone, without edits or content. Nothing was changed.".to_owned());
            }
            self.project.change(Change::Delete { path, before })?;
            return Ok(format!("Deleted {shown}. If something used it, ask for problems in a moment."));
        }
        let (text, said) = match (&asked.content, &old) {
            (Some(_), _) if !asked.edits.is_empty() => return Err("Give edits or content, not both. Nothing was changed.".to_owned()),
            (Some(content), Some(old)) => {
                (content.replace("\r\n", "\n"), format!("Replaced all of {shown}, which had {}.", count_of(old.lines().count(), "line")))
            }
            (Some(content), None) => (content.replace("\r\n", "\n"), format!("Created {shown}.")),
            (None, None) => return Err(format!("{shown} isn't there. To create it, give its text as content.")),
            (None, Some(old)) => {
                let (text, lines) = replace(old, &asked.edits)?;
                let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
                (text, format!("Changed {shown} in line {}.", lines.join(", ")))
            }
        };
        self.write(NewText { path, before: old, text }, said, cancel)
    }

    /// Gives a file another text. Answers with what was `said` about it and with what that does to the problems of the project.
    pub fn write(&self, new: NewText, mut said: String, cancel: &Cancel) -> Result<String, String> {
        let before = self.project.problems(None);
        let changed = self.project.change(Change::Texts(vec![new]))?;
        self.write_not_saved(&changed, &mut said);
        let after = self.after(&before, &changed.files, cancel);
        Ok([said, after].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
    }

    fn rename(&self, asked: &Rename, cancel: &Cancel) -> Result<String, String> {
        let folders = self.project.folders();
        let path = folders.resolve(&asked.path)?;
        // A server's edit can reach everything, so where it begins has to be a place that may be written.
        folders.resolve_to_write(&asked.path)?;
        let new_name = asked.new_name.trim();
        if new_name.is_empty() {
            return Err("What is the new name? new_name is empty.".to_owned());
        }
        let before = self.project.problems(None);
        let (what, changed) = match (asked.line, asked.name.as_deref()) {
            (Some(line), Some(name)) => (name.to_owned(), self.rename_symbol(&path, line, name, new_name, cancel)?),
            (None, None) => {
                let to = if new_name.contains(['/', '\\']) {
                    folders.resolve_to_write(new_name)?
                } else {
                    let beside = path.parent().unwrap_or(folders.main()).join(new_name);
                    folders.resolve_to_write(&beside.to_string_lossy())?
                };
                if to.exists() && !to.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()) {
                    return Err(format!("{} is there already. Nothing was changed.", folders.show(&to)));
                }
                (folders.show(&path), self.project.change(Change::Move { from: path, to })?)
            }
            _ => return Err("Give line and name for a symbol, or neither for the file itself.".to_owned()),
        };
        let mut lines = Lines::new(40);
        lines.note(&format!("{what} is {new_name} now, in {}:", count_of(changed.files.len(), "file")));
        for path in &changed.files {
            lines.push(&folders.show(path));
        }
        let mut said = lines.finish("");
        self.write_not_saved(&changed, &mut said);
        let after = self.after(&before, &changed.files, cancel);
        Ok([said, after].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
    }

    fn rename_symbol(&self, path: &Path, line: usize, name: &str, new_name: &str, cancel: &Cancel) -> Result<Changed, String> {
        let text = self.project.text(path)?;
        let (line, byte) = locate(&text, line, name)?;
        let served = self.project.server(path).map_err(|why| format!("{why} Nothing was changed. search finds the places, edit_file changes them."))?;
        if let Some(work) = self.settle(&served, path, cancel)? {
            // Half of the places renamed is worse than none.
            return Err(format!("{work} Nothing was changed, ask again when it is done."));
        }
        let encoding = served.server.position_encoding();
        let column = byte_to_column(text.lines().nth(line).unwrap_or(""), byte, encoding);
        let asked = served.server.rename(&served.path, u32::try_from(line).unwrap_or(u32::MAX), column, new_name);
        let reply = answer_of(asked, cancel).map_err(|why| format!("{name} can't be renamed: {why}"))?;
        let Some(edit) = reply.ok_or_else(|| format!("{} doesn't rename.", served.server.name()))?.workspace_edit() else {
            return Err(format!("{name} can't be renamed. It may belong to a library."));
        };
        self.project.change(Change::Server { edit: Box::new(edit), encoding })
    }

    fn quick_fix(&self, asked: &QuickFix, cancel: &Cancel) -> Result<String, String> {
        let path = self.project.folders().resolve(&asked.path)?;
        let text = self.project.text(&path)?;
        let line = asked.line.max(1);
        let served = self.project.server(&path).map_err(|why| why.to_string())?;
        self.settle(&served, &path, cancel)?;
        until(FOR_A_CHECK, cancel, || self.project.is_checked(&path));
        if let Some(number) = asked.apply {
            let action = {
                let offered = self.offered.lock().unwrap_or_else(PoisonError::into_inner);
                (offered.path == path && offered.line == line && offered.text == text).then(|| offered.actions.get(number.wrapping_sub(1)).cloned())
            };
            return match action {
                Some(Some(action)) => self.apply(&path, &served, action, cancel),
                Some(None) => Err(format!("There is no number {number} in the list.")),
                None => Err(format!("The file changed or nothing was listed for this line yet, so nothing was applied. These are offered now:\n{}", self.offer(&path, line, &text, &served, cancel)?)),
            };
        }
        self.offer(&path, line, &text, &served, cancel)
    }

    /// Lists what the server offers for a line, and remembers it.
    fn offer(&self, path: &Path, line: usize, text: &str, served: &Served, cancel: &Cancel) -> Result<String, String> {
        let row = u32::try_from(line - 1).unwrap_or(u32::MAX);
        let there = text.lines().nth(line - 1).ok_or_else(|| format!("The file has no line {line}."))?;
        let encoding = served.server.position_encoding();
        let column = |byte| byte_to_column(there, byte, encoding);
        let whole = LspRange::new(LspPosition::new(row, column(there.len() - there.trim_start().len())), LspPosition::new(row, column(there.trim_end().len())));
        // Some servers offer a repair only for the place of its problem, others only for a selection.
        let mut ranges = vec![whole];
        for problem in self.project.problems(Some(path)).iter().filter(|it| it.line as usize == line && it.column > 0).take(6) {
            let byte = there.char_indices().nth(problem.column as usize - 1).map_or(there.len(), |(at, _)| at);
            ranges.push(LspRange::point(row, column(byte)));
        }
        let requests: Vec<_> = ranges.into_iter().map(|range| served.server.code_actions(&served.path, range, None)).collect();
        let mut actions: Vec<CodeAction> = Vec::new();
        let mut failed = None;
        for request in requests {
            match answer_of(request, cancel) {
                Ok(reply) => {
                    for action in reply.map(Reply::actions).unwrap_or_default() {
                        if !actions.iter().any(|it| it.title == action.title) {
                            actions.push(action);
                        }
                    }
                }
                Err(why) => failed = Some(why),
            }
        }
        if let (true, Some(why)) = (actions.is_empty(), failed) {
            return Err(why);
        }
        actions.sort_by_key(|it| (!it.fixes(), !it.preferred));
        let mut lines = Lines::new(40);
        if actions.is_empty() {
            lines.note(&format!("{} offers nothing for line {line}: {}", served.server.name(), short(there, 160)));
        }
        for (at, action) in actions.iter().enumerate() {
            let kind = if action.kind.is_empty() { String::new() } else { format!(" ({})", action.kind) };
            // One that reaches further than this file says where it writes.
            let files: Vec<String> = action.edit.edits.keys().map(|path| self.show(Path::new(path))).collect();
            let reach = if files.len() > 1 { format!(", changes {}: {}", count_of(files.len(), "file"), files.join(", ")) } else { String::new() };
            lines.push(&format!("{}. {}{kind}{reach}", at + 1, short(&action.title, 200)));
        }
        let said = lines.finish("");
        *self.offered.lock().unwrap_or_else(PoisonError::into_inner) = Offered { path: path.to_path_buf(), line, text: text.to_owned(), actions };
        Ok(said)
    }

    fn apply(&self, path: &Path, served: &Served, action: CodeAction, cancel: &Cancel) -> Result<String, String> {
        let title = action.title.clone();
        let before = self.project.problems(None);
        let action = match action.resolve_item.clone() {
            Some(item) => {
                let whole = answer_of(Some(served.server.resolve_code_action(item)), cancel)?.map(Reply::actions).unwrap_or_default();
                whole.into_iter().next().unwrap_or(action)
            }
            None => action,
        };
        let is_empty = action.edit.edits.is_empty() && action.edit.operations.is_empty();
        if is_empty && action.command.is_none() {
            return Err(format!("\"{title}\" changes nothing."));
        }
        let mut changed = Changed::default();
        if !is_empty {
            changed = self.project.change(Change::Server { edit: Box::new(action.edit), encoding: served.server.position_encoding() })?;
        }
        if let Some(command) = &action.command {
            let more = self.project.run_command(served, command, cancel)?;
            changed.files.extend(more.files);
            changed.not_saved.extend(more.not_saved);
            changed.files.sort();
            changed.files.dedup();
        }
        if changed.files.is_empty() {
            // Some commands do something else, but the problems of the file they were offered for are of interest.
            changed.files.push(path.to_path_buf());
        }
        let names: Vec<String> = changed.files.iter().map(|path| self.show(path)).collect();
        let mut said = format!("Applied \"{title}\" in {}.", names.join(", "));
        self.write_not_saved(&changed, &mut said);
        let after = self.after(&before, &changed.files, cancel);
        Ok([said, after].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
    }
}

/// A text with at most so many lines.
fn short_text(text: &str, most: usize) -> String {
    let mut lines = Lines::new(most);
    for line in text.trim().lines() {
        lines.push(line);
    }
    lines.finish("read_file shows the rest where it is defined.")
}

/// A declaration from its line on, to the end of a short one.
fn beginning_of(text: &str, line: usize) -> String {
    const MOST: usize = 12;
    let indent = |line: &str| line.len() - line.trim_start().len();
    let all: Vec<&str> = text.lines().skip(line).take(MOST + 1).collect();
    let Some(first) = all.first() else {
        return String::new();
    };
    // It ends before the next line that isn't deeper, a closing bracket still belongs to it.
    let ends = all.iter().enumerate().skip(1).find(|(_, line)| !line.trim().is_empty() && indent(line) <= indent(first));
    let count = match ends {
        Some((at, line)) if line.trim_start().starts_with(['}', ')', ']']) => at + 1,
        Some((at, _)) => at,
        None => all.len(),
    };
    let count = count.clamp(1, MOST);
    let shown: Vec<String> = all[..count].iter().enumerate().map(|(at, text)| format!("{:>5}  {}", line + at + 1, text.trim_end())).collect();
    shown.join("\n").trim_end().to_owned()
}

fn write_symbols(symbols: &[Symbol], depth: usize, lines: &mut Lines) {
    for it in symbols {
        let detail = if it.detail.is_empty() { String::new() } else { format!(" {}", short(&it.detail, 100)) };
        lines.push(&format!("{:>5}  {}{} {}{detail}", it.line + 1, "  ".repeat(depth.min(8)), it.kind, it.name));
        write_symbols(&it.children, depth + 1, lines);
    }
}

#[cfg(test)]
mod tests;
