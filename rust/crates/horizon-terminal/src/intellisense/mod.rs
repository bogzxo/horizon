//! Command-line IntelliSense: command, subcommand and flag specs, flag values, paths, environment
//! variables and history, ranked by a fuzzy score. The C# `TerminalIntelliSense`.
//!
//! Everything it reads from the machine (a folder's entries, the environment) goes through
//! [`IntelliSenseHost`], so the engine is the same on every target; [`SystemHost`] answers from
//! `std` and simply finds nothing where the platform has no file system.

mod catalog;
pub mod help;
pub mod shell;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// What a completion is, for its icon and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SuggestionKind {
    Command,
    Subcommand,
    Flag,
    Path,
    Directory,
    EnvironmentVariable,
    History,
    Value,
}

/// One completion: what it is, a line of help, and what accepting it puts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    pub kind: SuggestionKind,
    pub description: Option<String>,
    pub insert_text: Option<String>,
    pub score: i32,
    /// Character index where the word it replaces starts.
    pub replace_start: Option<usize>,
}

impl Suggestion {
    /// The text accepting it inserts.
    #[must_use]
    pub fn effective_insert_text(&self) -> &str {
        self.insert_text.as_deref().unwrap_or(&self.text)
    }
}

/// What the engine reads besides the line: the folder, the history (oldest first), and the
/// environment when the caller has its own.
#[derive(Clone, Debug)]
pub struct IntelliSenseContext {
    pub working_directory: Option<String>,
    pub history: Vec<String>,
    pub environment: Option<Vec<(String, String)>>,
    pub path_separator: char,
}

impl Default for IntelliSenseContext {
    fn default() -> Self {
        Self {
            working_directory: None,
            history: Vec::new(),
            environment: None,
            path_separator: '/',
        }
    }
}

/// The active command segment at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputParse {
    pub segment_start: usize,
    pub preceding_tokens: Vec<String>,
    pub current_token: String,
    pub current_token_start: usize,
    pub is_quoted: bool,
    pub quote_char: Option<char>,
    pub trailing_space: bool,
}

/// What the engine asks of the machine.
pub trait IntelliSenseHost {
    /// The entries of a folder as (name, is a folder), nothing when it can't be read.
    fn list_dir(&self, dir: &str) -> Vec<(String, bool)>;
    /// The environment variables.
    fn environment(&self) -> Vec<(String, String)>;

    /// Whether a path is a folder that is there.
    fn is_dir(&self, path: &str) -> bool {
        std::path::Path::new(path).is_dir()
    }

    /// Whether a path is a file that is there.
    fn is_file(&self, path: &str) -> bool {
        std::path::Path::new(path).is_file()
    }

    /// One environment variable.
    fn var(&self, name: &str) -> Option<String> {
        std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
    }
}

/// Runs `work` on a worker of its own, false where the target has nothing to run it on (wasm).
pub(crate) fn spawn_worker(work: Box<dyn FnOnce() + Send>) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::Builder::new()
            .name("terminal-completion".to_string())
            .spawn(work)
            .is_ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        drop(work);
        false
    }
}

/// Whether Windows would ask another machine about a path, `\\server\share` in either kind of slash. Nothing asks
/// there by itself while somebody types or a program writes, since the answer can take many seconds.
#[must_use]
pub fn is_on_another_machine(path: &str) -> bool {
    let slash = |at: usize| matches!(path.as_bytes().get(at), Some(b'\\' | b'/'));
    // The long form of a path on a drive, `\\?\C:\work`, begins the same way.
    let long = path.get(2..4).is_some_and(|mark| mark == "?\\") && path.as_bytes().get(5) == Some(&b':');
    cfg!(windows) && slash(0) && slash(1) && !long
}

/// The host that asks the operating system, about this machine only.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemHost;

impl IntelliSenseHost for SystemHost {
    fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
        if is_on_another_machine(dir) {
            return Vec::new();
        }
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        read.filter_map(Result::ok)
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                // The entry knows it already, only where a link leads has to be looked up.
                let folder = match entry.file_type() {
                    Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
                    Ok(kind) => kind.is_dir(),
                    Err(_) => false,
                };
                (name, folder)
            })
            .collect()
    }

    fn is_dir(&self, path: &str) -> bool {
        !is_on_another_machine(path) && std::path::Path::new(path).is_dir()
    }

    fn is_file(&self, path: &str) -> bool {
        !is_on_another_machine(path) && std::path::Path::new(path).is_file()
    }

    fn environment(&self) -> Vec<(String, String)> {
        std::env::vars_os()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect()
    }
}

/* ------------------------------------------------------------------------------------------------
 * Specs
 * ---------------------------------------------------------------------------------------------- */

/// A flag and, when it takes one of a few words, which.
#[derive(Clone, Debug)]
pub struct Flag {
    pub name: String,
    pub description: String,
    pub values: Vec<String>,
}

/// A subcommand, its flags and the subcommands under it.
#[derive(Clone, Debug)]
pub struct Sub {
    pub name: String,
    pub description: String,
    pub children: Vec<Sub>,
    pub flags: Vec<Flag>,
}

/// A command and what it takes.
#[derive(Clone, Debug)]
pub struct Cmd {
    pub name: String,
    pub description: String,
    pub subcommands: Vec<Sub>,
    pub global_flags: Vec<Flag>,
}

pub(crate) fn f(name: &str, description: &str) -> Flag {
    Flag {
        name: name.to_string(),
        description: description.to_string(),
        values: Vec::new(),
    }
}

pub(crate) fn fv(name: &str, description: &str, values: &[&str]) -> Flag {
    Flag {
        values: values.iter().map(|v| (*v).to_string()).collect(),
        ..f(name, description)
    }
}

pub(crate) fn s(name: &str, description: &str) -> Sub {
    Sub {
        name: name.to_string(),
        description: description.to_string(),
        children: Vec::new(),
        flags: Vec::new(),
    }
}

pub(crate) fn c(
    name: &str,
    description: &str,
    subcommands: Vec<Sub>,
    global_flags: Vec<Flag>,
) -> Cmd {
    Cmd {
        name: name.to_string(),
        description: description.to_string(),
        subcommands,
        global_flags,
    }
}

impl Sub {
    pub(crate) fn flags(mut self, flags: Vec<Flag>) -> Self {
        self.flags = flags;
        self
    }

    pub(crate) fn kids(mut self, children: Vec<Sub>) -> Self {
        self.children = children;
        self
    }
}

struct Specs {
    all: Vec<Cmd>,
    by_name: HashMap<String, usize>,
    descriptions: HashMap<String, &'static str>,
}

fn specs() -> &'static Specs {
    static SPECS: OnceLock<Specs> = OnceLock::new();
    SPECS.get_or_init(|| {
        let mut all = catalog::built_in_specs();
        all.extend(catalog::extended_specs());
        let mut by_name = HashMap::with_capacity(all.len());
        for (i, spec) in all.iter().enumerate() {
            by_name.insert(spec.name.to_lowercase(), i);
        }
        let descriptions = catalog::COMMON_DESCRIPTIONS
            .iter()
            .map(|(name, description)| (name.to_lowercase(), *description))
            .collect();
        Specs {
            all,
            by_name,
            descriptions,
        }
    })
}

/// The spec of a command by name, whatever the case.
#[must_use]
pub fn spec_of(name: &str) -> Option<&'static Cmd> {
    let specs = specs();
    specs
        .by_name
        .get(&name.to_lowercase())
        .map(|&i| &specs.all[i])
}

/// Names of every command with a spec, in catalog order.
pub fn spec_names() -> impl Iterator<Item = &'static str> {
    specs().all.iter().map(|cmd| cmd.name.as_str())
}

const SECRET_KEY_MARKERS: [&str; 8] = [
    "TOKEN",
    "SECRET",
    "KEY",
    "PASSWORD",
    "PASS",
    "AUTH",
    "CREDENTIAL",
    "PRIVATE",
];

/* ------------------------------------------------------------------------------------------------
 * Tokenizing and scoring
 * ---------------------------------------------------------------------------------------------- */

/// Splits `line` up to `caret` (a character index) into the active command segment and its words,
/// respecting quotes, escapes, pipes and chains (`&&`, `||`, `;`).
#[must_use]
pub fn tokenize(line: &str, caret: usize) -> InputParse {
    let chars: Vec<char> = line.chars().collect();
    let caret = caret.min(chars.len());

    let mut segment_start = 0;
    let mut quote = '\0';
    let mut i = 0;
    while i < caret {
        let ch = chars[i];
        if quote != '\0' {
            if ch == '\\' && quote == '"' && i + 1 < caret {
                i += 2;
                continue;
            }
            if ch == quote {
                quote = '\0';
            }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = ch;
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < caret {
            i += 2;
            continue;
        }
        if ch == '|' || ch == ';' {
            if ch == '|' && i + 1 < caret && chars[i + 1] == '|' {
                i += 1;
            }
            segment_start = i + 1;
        } else if ch == '&' && i + 1 < caret && chars[i + 1] == '&' {
            i += 1;
            segment_start = i + 1;
        }
        i += 1;
    }

    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut current_start: Option<usize> = None;
    quote = '\0';
    let mut in_token = false;
    let mut i = segment_start;
    while i < caret {
        let ch = chars[i];
        if quote != '\0' {
            if ch == '\\'
                && quote == '"'
                && i + 1 < caret
                && (chars[i + 1] == '"' || chars[i + 1] == '\\')
            {
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == quote {
                quote = '\0';
                i += 1;
                continue;
            }
            current.push(ch);
            i += 1;
            continue;
        }
        if ch.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
                current_start = None;
            }
            i += 1;
            continue;
        }
        if !in_token {
            in_token = true;
            current_start = Some(i);
        }
        if ch == '\'' || ch == '"' {
            quote = ch;
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < caret && chars[i + 1].is_whitespace() {
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        current.push(ch);
        i += 1;
    }

    if !in_token {
        return InputParse {
            segment_start,
            preceding_tokens: tokens,
            current_token: String::new(),
            current_token_start: caret,
            is_quoted: false,
            quote_char: None,
            trailing_space: caret > segment_start && chars[caret - 1].is_whitespace(),
        };
    }
    InputParse {
        segment_start,
        preceding_tokens: tokens,
        current_token: current,
        current_token_start: current_start.unwrap_or(caret),
        is_quoted: quote != '\0',
        quote_char: (quote != '\0').then_some(quote),
        trailing_space: false,
    }
}

fn lower(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn is_word_boundary(text: &[char], index: usize) -> bool {
    index == 0
        || matches!(
            text[index - 1],
            ' ' | '-' | '_' | '/' | '\\' | '.' | ':' | '='
        )
}

fn find_sub(haystack: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&i| haystack[i..i + needle.len()] == *needle)
}

/// How well `query` matches `candidate`: 0 or more, `None` when it doesn't.
#[must_use]
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if candidate.is_empty() {
        return None;
    }
    if query.is_empty() {
        return Some(50);
    }
    let cand: Vec<char> = candidate.chars().collect();
    let qry: Vec<char> = query.chars().collect();
    let cand_lower = lower(candidate);
    let qry_lower = lower(query);

    let clen = cand.len() as i32;
    let qlen = qry.len() as i32;

    if cand_lower == qry_lower {
        return Some(1000 + if candidate == query { 20 } else { 0 });
    }
    if cand_lower.starts_with(&qry_lower) {
        let case_bonus = if candidate.starts_with(query) { 20 } else { 0 };
        return Some(720 + case_bonus + (qlen * 4).min(80) - clen.min(80));
    }
    if let Some(at) = find_sub(&cand_lower, &qry_lower) {
        let boundary = if is_word_boundary(&cand_lower, at) {
            60
        } else {
            0
        };
        return Some(480 + boundary + (qlen * 3).min(60) - (at as i32 * 2).min(80) - clen.min(80));
    }

    // Subsequence
    let mut q = 0;
    let mut score = 180;
    let mut previous: i32 = -2;
    for (ci, &cc) in cand_lower.iter().enumerate() {
        if q >= qry_lower.len() {
            break;
        }
        if qry_lower[q] != cc {
            continue;
        }
        let at = ci as i32;
        if at == previous + 1 {
            score += 28;
        } else if previous >= 0 {
            score -= ((at - previous - 1) * 2).min(24);
        }
        if is_word_boundary(&cand_lower, ci) {
            score += 22;
        } else if cand[ci].is_uppercase() {
            score += 10;
        }
        if qry[q] == cand[ci] {
            score += 3;
        }
        previous = at;
        q += 1;
    }
    if q < qry_lower.len() {
        return None;
    }
    score -= clen.min(60);
    Some(score.max(10))
}

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    lower(text).starts_with(&lower(prefix))
}

fn eq_ci(a: &str, b: &str) -> bool {
    lower(a) == lower(b)
}

/* ------------------------------------------------------------------------------------------------
 * The engine
 * ---------------------------------------------------------------------------------------------- */

/// Ranked completions for a line at a caret.
///
/// Returns the suggestions best first and the character index where the word they replace starts.
#[must_use]
pub fn complete(
    host: &dyn IntelliSenseHost,
    line: &str,
    caret: usize,
    context: &IntelliSenseContext,
    max_results: usize,
) -> (Vec<Suggestion>, usize) {
    let max_results = max_results.max(1);
    let parsed = tokenize(line, caret);
    let mut token_start = parsed.current_token_start;
    let mut out = Collector::default();
    let current = parsed.current_token.as_str();
    let chars: Vec<char> = line.chars().collect();
    let caret = caret.min(chars.len());
    let segment: String = chars[parsed.segment_start.min(caret)..caret]
        .iter()
        .collect();

    // 1. $VAR, ${VAR, $env:VAR
    if let Some((prefix, query, offset)) = env_prefix(current) {
        let start = parsed.current_token_start + offset;
        token_start = start;
        add_environment(host, &prefix, &query, start, context, &mut out);
        return (out.finish(max_results), token_start);
    }

    // 2. The first word of the segment: commands, history, paths that look like paths
    if parsed.preceding_tokens.is_empty() {
        add_commands(current, parsed.current_token_start, &mut out);
        if looks_like_path(current) {
            add_paths(host, current, parsed.current_token_start, context, &mut out);
        }
        add_history(
            segment.trim_start(),
            parsed.segment_start,
            context,
            &mut out,
        );
        return (out.finish(max_results), token_start);
    }

    // 3. Later words: subcommands, flag values, flags, paths and history
    let root = normalize_command_name(&parsed.preceding_tokens[0]);
    let spec = spec_of(&root);

    // --flag=value
    if let (Some(spec), Some(eq)) = (spec, current.find('=')) {
        if eq > 0 && current.starts_with('-') {
            let flag_name = &current[..eq];
            let value_prefix = &current[eq + 1..];
            let value_start = parsed.current_token_start + current[..=eq].chars().count();
            if add_flag_values(
                spec,
                &parsed.preceding_tokens,
                flag_name,
                value_prefix,
                value_start,
                &mut out,
            ) {
                return (out.finish(max_results), value_start);
            }
        }
    }

    // A flag before it that takes one of a few words
    let previous = parsed.preceding_tokens.last().map_or("", String::as_str);
    if let Some(spec) = spec {
        if previous.starts_with('-')
            && !current.starts_with('-')
            && add_flag_values(
                spec,
                &parsed.preceding_tokens,
                previous,
                current,
                parsed.current_token_start,
                &mut out,
            )
        {
            return (out.finish(max_results), token_start);
        }
        add_spec(
            spec,
            &parsed.preceding_tokens,
            current,
            parsed.current_token_start,
            &mut out,
        );
    }

    let has_folder = context
        .working_directory
        .as_deref()
        .is_some_and(|w| !w.is_empty());
    if !current.starts_with('-') && (looks_like_path(current) || has_folder) {
        add_paths(host, current, parsed.current_token_start, context, &mut out);
    }

    let query = segment.trim_start();
    if !query.is_empty() {
        let leading = segment.chars().count() - query.chars().count();
        add_history(query, parsed.segment_start + leading, context, &mut out);
    }
    (out.finish(max_results), token_start)
}

#[derive(Default)]
struct Collector {
    items: Vec<Suggestion>,
    seen: HashSet<(SuggestionKind, String)>,
}

impl Collector {
    fn add(&mut self, suggestion: Suggestion) {
        if self.seen.insert((suggestion.kind, suggestion.text.clone())) {
            self.items.push(suggestion);
        }
    }

    fn finish(mut self, max: usize) -> Vec<Suggestion> {
        self.items.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.text.chars().count().cmp(&b.text.chars().count()))
                .then_with(|| a.text.to_lowercase().cmp(&b.text.to_lowercase()))
        });
        self.items.truncate(max);
        self.items
    }
}

fn suggestion(
    text: &str,
    kind: SuggestionKind,
    description: Option<&str>,
    score: i32,
    start: usize,
) -> Suggestion {
    Suggestion {
        text: text.to_string(),
        kind,
        description: description.map(str::to_string),
        insert_text: None,
        score,
        replace_start: Some(start),
    }
}

fn add_commands(prefix: &str, start: usize, out: &mut Collector) {
    for spec in &specs().all {
        if let Some(score) = fuzzy_score(prefix, &spec.name) {
            out.add(suggestion(
                &spec.name,
                SuggestionKind::Command,
                Some(&spec.description),
                score + 40,
                start,
            ));
        }
    }
}

struct Walk<'a> {
    subs: Option<&'a [Sub]>,
    flags: &'a [Flag],
}

// Down the subcommands the preceding words name, each step's own flags taking over
fn walk<'a>(spec: &'a Cmd, preceding: &[String]) -> Walk<'a> {
    let mut subs: Option<&[Sub]> = Some(&spec.subcommands);
    let mut flags: &[Flag] = &spec.global_flags;
    for token in preceding.iter().skip(1) {
        if token.starts_with('-') {
            continue;
        }
        let Some(list) = subs else { break };
        let Some(found) = list.iter().find(|sub| eq_ci(&sub.name, token)) else {
            break;
        };
        if !found.flags.is_empty() {
            flags = &found.flags;
        }
        subs = Some(&found.children);
    }
    Walk { subs, flags }
}

fn add_spec(spec: &Cmd, preceding: &[String], current: &str, start: usize, out: &mut Collector) {
    let walked = walk(spec, preceding);
    let want_flags = current.starts_with('-');

    if !want_flags {
        if let Some(subs) = walked.subs {
            for sub in subs {
                if let Some(score) = fuzzy_score(current, &sub.name) {
                    out.add(suggestion(
                        &sub.name,
                        SuggestionKind::Subcommand,
                        Some(&sub.description),
                        score + 50,
                        start,
                    ));
                }
            }
        }
    }

    if want_flags || current.is_empty() {
        let bias = if want_flags { 60 } else { -15 };
        if !std::ptr::eq(walked.flags, spec.global_flags.as_slice()) {
            add_flag_list(walked.flags, current, start, bias + 15, out);
        }
        add_flag_list(&spec.global_flags, current, start, bias, out);
    }
}

fn add_flag_list(flags: &[Flag], current: &str, start: usize, bias: i32, out: &mut Collector) {
    for flag in flags {
        let score = if current.is_empty() {
            Some(80)
        } else {
            fuzzy_score(current, &flag.name)
        };
        if let Some(score) = score {
            out.add(suggestion(
                &flag.name,
                SuggestionKind::Flag,
                Some(&flag.description),
                score + bias,
                start,
            ));
        }
    }
}

fn add_flag_values(
    spec: &Cmd,
    preceding: &[String],
    flag_name: &str,
    value_prefix: &str,
    start: usize,
    out: &mut Collector,
) -> bool {
    // The flags of the deepest subcommand that has any, then the global ones
    let mut sub_flags: &[Flag] = &[];
    let mut subs: Option<&[Sub]> = Some(&spec.subcommands);
    for token in preceding.iter().skip(1) {
        if token.starts_with('-') {
            continue;
        }
        let Some(list) = subs else { break };
        if let Some(found) = list.iter().find(|sub| eq_ci(&sub.name, token)) {
            if !found.flags.is_empty() {
                sub_flags = &found.flags;
            }
            subs = Some(&found.children);
        }
    }

    let mut matched = false;
    for flags in [sub_flags, spec.global_flags.as_slice()] {
        for flag in flags {
            if !eq_ci(&flag.name, flag_name) || flag.values.is_empty() {
                continue;
            }
            matched = true;
            for value in &flag.values {
                if let Some(score) = fuzzy_score(value_prefix, value) {
                    out.add(suggestion(
                        value,
                        SuggestionKind::Value,
                        Some(&format!("{} value", flag.name)),
                        score + 70,
                        start,
                    ));
                }
            }
        }
    }
    matched
}

pub(crate) fn is_rooted(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

fn combine_directory(base: &str, relative: &str) -> String {
    let mut trimmed = relative;
    if let Some(rest) = trimmed
        .strip_prefix("./")
        .or_else(|| trimmed.strip_prefix(".\\"))
    {
        trimmed = rest;
    }
    let trimmed = trimmed.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return base.to_string();
    }
    let sep = if base.contains('\\') && !base.contains('/') {
        '\\'
    } else {
        '/'
    };
    let clean = base.trim_end_matches(['/', '\\']);
    let joined: String = trimmed
        .chars()
        .map(|ch| if ch == '/' || ch == '\\' { sep } else { ch })
        .collect();
    format!("{clean}{sep}{joined}")
}

fn looks_like_path(token: &str) -> bool {
    token.contains('/') || token.contains('\\') || token.starts_with('.') || token.starts_with('~')
}

fn add_paths(
    host: &dyn IntelliSenseHost,
    current: &str,
    start: usize,
    context: &IntelliSenseContext,
    out: &mut Collector,
) {
    let working = context
        .working_directory
        .as_deref()
        .filter(|w| !w.trim().is_empty());
    if working.is_none() && !is_rooted(current) {
        return;
    }
    let cut = current.rfind(['/', '\\']);
    let (dir_part, name_query) = match cut {
        Some(i) => (&current[..=i], &current[i + 1..]),
        None => ("", current),
    };

    let target = if dir_part.is_empty() {
        working.unwrap_or_default().to_string()
    } else if is_rooted(dir_part) {
        dir_part.to_string()
    } else {
        combine_directory(working.unwrap_or_default(), dir_part)
    };

    let sep = if matches!(context.path_separator, '/' | '\\') {
        context.path_separator
    } else {
        '/'
    };
    for (name, is_dir) in host.list_dir(&target) {
        if name.is_empty() || (!name_query.starts_with('.') && name.starts_with('.')) {
            continue;
        }
        if name_query.chars().count() == 1 && !starts_with_ci(&name, name_query) {
            continue;
        }
        let score = if name_query.is_empty() {
            Some(60)
        } else {
            fuzzy_score(name_query, &name)
        };
        let Some(score) = score else { continue };
        let display = if is_dir {
            format!("{dir_part}{name}{sep}")
        } else {
            format!("{dir_part}{name}")
        };
        out.add(Suggestion {
            insert_text: Some(display.clone()),
            text: display,
            kind: if is_dir {
                SuggestionKind::Directory
            } else {
                SuggestionKind::Path
            },
            description: Some(if is_dir { "Directory" } else { "File" }.to_string()),
            score: score + if is_dir { 12 } else { 4 },
            replace_start: Some(start),
        });
    }
}

fn env_preview(name: &str, value: &str) -> String {
    let upper = name.to_uppercase();
    if SECRET_KEY_MARKERS
        .iter()
        .any(|marker| upper.contains(marker))
    {
        return "Environment variable (<hidden>)".to_string();
    }
    if value.is_empty() {
        return "Environment variable (empty)".to_string();
    }
    if value.chars().count() <= 40 {
        value.to_string()
    } else {
        let head: String = value.chars().take(37).collect();
        format!("{head}...")
    }
}

fn add_environment(
    host: &dyn IntelliSenseHost,
    prefix: &str,
    query: &str,
    start: usize,
    context: &IntelliSenseContext,
    out: &mut Collector,
) {
    let vars = context
        .environment
        .clone()
        .unwrap_or_else(|| host.environment());
    let braced = prefix == "${";
    for (key, value) in vars {
        if key.is_empty() {
            continue;
        }
        let score = if query.is_empty() {
            Some(70)
        } else {
            fuzzy_score(query, &key)
        };
        let Some(score) = score else { continue };
        let text = if braced {
            format!("${{{key}}}")
        } else {
            format!("{prefix}{key}")
        };
        out.add(Suggestion {
            insert_text: Some(text.clone()),
            description: Some(env_preview(&key, &value)),
            text,
            kind: SuggestionKind::EnvironmentVariable,
            score: score + 60,
            replace_start: Some(start),
        });
    }
}

fn add_history(query: &str, start: usize, context: &IntelliSenseContext, out: &mut Collector) {
    if context.history.is_empty() {
        return;
    }
    let mut best: HashMap<&str, i32> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for (i, entry) in context.history.iter().enumerate() {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let score = if query.is_empty() {
            Some(40)
        } else {
            fuzzy_score(query, entry)
        };
        let Some(score) = score else { continue };
        // Later entries are newer
        let total = score + (i as i32 * 2).min(40);
        match best.get_mut(entry) {
            Some(existing) => *existing = (*existing).max(total),
            None => {
                best.insert(entry, total);
                order.push(entry);
            }
        }
    }
    for entry in order {
        out.add(Suggestion {
            text: entry.to_string(),
            kind: SuggestionKind::History,
            description: Some("History".to_string()),
            insert_text: Some(entry.to_string()),
            score: best[entry],
            replace_start: Some(start),
        });
    }
}

// ($, "name", offset of the $ in the token) for a word that ends in a variable being typed
fn env_prefix(token: &str) -> Option<(String, String, usize)> {
    let dollar_byte = token.rfind('$')?;
    let offset = token[..dollar_byte].chars().count();
    let tail = &token[dollar_byte..];
    // Its first five bytes can end in the middle of a character, as in `$café`.
    if let Some((start, name)) = tail.split_at_checked(5)
        && start.eq_ignore_ascii_case("$env:")
    {
        return Some((start.to_string(), name.to_string(), offset));
    }
    if let Some(rest) = tail.strip_prefix("${") {
        if tail.contains('}') {
            return None;
        }
        return Some(("${".to_string(), rest.to_string(), offset));
    }
    let after = &tail[1..];
    if after.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return Some(("$".to_string(), after.to_string(), offset));
    }
    None
}

/// A command as the specs know it: no folder, no `.exe` or `.cmd`, lower case.
#[must_use]
pub fn normalize_command_name(token: &str) -> String {
    let file = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let lowered = file.to_lowercase();
    lowered
        .strip_suffix(".exe")
        .or_else(|| lowered.strip_suffix(".cmd"))
        .unwrap_or(&lowered)
        .to_string()
}

/* ------------------------------------------------------------------------------------------------
 * Tools
 * ---------------------------------------------------------------------------------------------- */

/// The tool's name without a path or an extension, `git` for `C:\Program Files\Git\cmd\git.exe`.
/// Cut at either slash: a Windows path typed into a shell on Linux comes whole otherwise.
#[must_use]
pub fn tool_name(tool: &str) -> String {
    let name = tool.rsplit(['/', '\\']).next().unwrap_or(tool);
    let name = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    name.to_lowercase()
}

/// A short description of a top-level command, `None` when unknown.
#[must_use]
pub fn describe_command(command: &str) -> Option<String> {
    if command.trim().is_empty() {
        return None;
    }
    let normalized = tool_name(command);
    if let Some(spec) = spec_of(&normalized) {
        return Some(spec.description.clone());
    }
    let descriptions = &specs().descriptions;
    descriptions
        .get(&command.to_lowercase())
        .or_else(|| descriptions.get(&normalized))
        .map(|d| (*d).to_string())
}

/// One completion of a tool's word, for the list under a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCompletion {
    pub text: String,
    pub folder: bool,
    pub command: bool,
    pub note: Option<String>,
    pub kind: SuggestionKind,
}

impl ToolCompletion {
    fn new(text: &str, command: bool, note: Option<&str>, kind: SuggestionKind) -> Self {
        Self {
            text: text.to_string(),
            folder: false,
            command,
            note: note.map(str::to_string),
            kind,
        }
    }
}

// Whether `candidate` fits what `query` is: a prefix first, a fuzzy match after, never the same
// word (nothing left to type). The rank is higher for the better.
fn match_token(candidate: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(100);
    }
    if eq_ci(candidate, query) {
        return None;
    }
    if starts_with_ci(candidate, query) {
        return Some(1000 - candidate.chars().count() as i32);
    }
    // The C# call passed the two the other way round, which only matched a query longer than the
    // candidate; the query is what is matched against the candidate.
    fuzzy_score(query, candidate).filter(|score| *score > 0)
}

fn order_results(mut results: Vec<(ToolCompletion, i32)>) -> Vec<ToolCompletion> {
    results.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.text.to_lowercase().cmp(&b.0.text.to_lowercase()))
    });
    results.into_iter().map(|(item, _)| item).collect()
}

fn find_flag<'a>(flags: &[&'a Flag], name: &str) -> Option<&'a Flag> {
    flags
        .iter()
        .copied()
        .find(|flag| flag.name == name)
        .or_else(|| flags.iter().copied().find(|flag| eq_ci(&flag.name, name)))
}

/// What a known tool's line can go on with, from the curated specs and nothing run: `words` is the
/// line so far with the tool first, `current_word` what is being typed.
#[must_use]
pub fn complete_for_tool(words: &[String], current_word: &str) -> Vec<ToolCompletion> {
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let Some(spec) = spec_of(&tool_name(first)) else {
        return Vec::new();
    };

    let mut active_subs: Option<&[Sub]> = Some(&spec.subcommands);
    let mut active_flags: Vec<&Flag> = Vec::new();
    let globals: Vec<&Flag> = spec.global_flags.iter().collect();
    let mut awaiting: Option<&Flag> = None;

    for token in words.iter().skip(1) {
        if awaiting.take().is_some() {
            continue;
        }
        if token.starts_with('-') {
            let matched = find_flag(&active_flags, token).or_else(|| find_flag(&globals, token));
            if let Some(flag) = matched {
                if !flag.values.is_empty() {
                    awaiting = Some(flag);
                }
            }
            continue;
        }
        match active_subs.and_then(|subs| subs.iter().find(|sub| eq_ci(&sub.name, token))) {
            Some(sub) => {
                active_flags.extend(sub.flags.iter());
                active_subs = Some(&sub.children);
            }
            None => active_subs = None,
        }
    }

    let mut results: Vec<(ToolCompletion, i32)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. A flag that takes one of a few words
    if let Some(flag) = awaiting {
        if !current_word.starts_with('-') {
            for value in &flag.values {
                if let Some(score) = match_token(value, current_word) {
                    if seen.insert(value.to_lowercase()) {
                        results.push((
                            ToolCompletion::new(
                                value,
                                false,
                                Some(&format!("{} value", flag.name)),
                                SuggestionKind::Value,
                            ),
                            score + 300,
                        ));
                    }
                }
            }
            return order_results(results);
        }
    }

    // 2. Subcommands, before the global flags unless a dash was typed
    let wants_flag = current_word.starts_with('-');
    let subs = active_subs.unwrap_or_default();
    if !wants_flag {
        for (i, sub) in subs.iter().enumerate() {
            if let Some(score) = match_token(&sub.name, current_word) {
                if seen.insert(sub.name.to_lowercase()) {
                    let boost = (60 - i as i32 * 2).max(0);
                    results.push((
                        ToolCompletion::new(
                            &sub.name,
                            true,
                            Some(&sub.description),
                            SuggestionKind::Subcommand,
                        ),
                        score + 200 + boost,
                    ));
                }
            }
        }
    }

    // 3. The subcommand's flags, with a dash or inside a leaf subcommand
    if wants_flag || subs.is_empty() {
        for (i, flag) in active_flags.iter().enumerate() {
            if let Some(score) = match_token(&flag.name, current_word) {
                if seen.insert(flag.name.to_lowercase()) {
                    let boost = (40 - i as i32).max(0);
                    results.push((
                        ToolCompletion::new(
                            &flag.name,
                            false,
                            Some(&flag.description),
                            SuggestionKind::Flag,
                        ),
                        score + 120 + boost,
                    ));
                }
            }
        }
        if wants_flag || results.is_empty() {
            for flag in &spec.global_flags {
                if let Some(score) = match_token(&flag.name, current_word) {
                    if seen.insert(flag.name.to_lowercase()) {
                        results.push((
                            ToolCompletion::new(
                                &flag.name,
                                false,
                                Some(&flag.description),
                                SuggestionKind::Flag,
                            ),
                            score + 40,
                        ));
                    }
                }
            }
        }
    }
    order_results(results)
}

/// A curated description and kind for a word a dynamic provider (`dotnet complete`, `--help`)
/// produced.
#[must_use]
pub fn describe_tool_token(
    tool: &str,
    path: &[String],
    token: &str,
) -> (Option<String>, SuggestionKind) {
    let fallback = if token.starts_with('-') || token.starts_with('/') {
        SuggestionKind::Flag
    } else if path.is_empty() {
        SuggestionKind::Subcommand
    } else {
        SuggestionKind::Value
    };
    let Some(spec) = spec_of(&tool_name(tool)) else {
        return (None, fallback);
    };

    let mut subs: Option<&[Sub]> = Some(&spec.subcommands);
    let mut flags: Vec<&Flag> = spec.global_flags.iter().collect();
    for step in path {
        match subs.and_then(|list| list.iter().find(|sub| eq_ci(&sub.name, step))) {
            Some(found) => {
                flags.extend(found.flags.iter());
                subs = Some(&found.children);
            }
            None => {
                subs = None;
                break;
            }
        }
    }

    if let Some(found) = subs.and_then(|list| list.iter().find(|sub| eq_ci(&sub.name, token))) {
        return (Some(found.description.clone()), SuggestionKind::Subcommand);
    }
    if let Some(flag) = find_flag(&flags, token) {
        return (Some(flag.description.clone()), SuggestionKind::Flag);
    }
    (None, fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl IntelliSenseHost for Fake {
        fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
            if dir == "/work" {
                vec![
                    ("src".into(), true),
                    ("main.rs".into(), false),
                    (".git".into(), true),
                ]
            } else {
                Vec::new()
            }
        }
        fn environment(&self) -> Vec<(String, String)> {
            vec![
                ("HOME".into(), "/home/me".into()),
                ("API_TOKEN".into(), "x".into()),
            ]
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_on_another_machine_is_not_asked_about() {
        for path in [r"\\server\share\x.rs", "//server/share", r"\/server", r"\\server", r"\\?\UNC\server\share", r"\\.\pipe\x"] {
            assert!(is_on_another_machine(path), "{path}");
        }
        for path in [r"C:\work", "/c/work", r"\work", "work", "", "\\", r"\\?\C:\work", "\u{e9}\u{e9}\u{e9}"] {
            assert!(!is_on_another_machine(path), "{path}");
        }
        let here = std::env::temp_dir().join(format!("horizon-listed-{}", std::process::id()));
        std::fs::create_dir_all(here.join("folder")).unwrap();
        std::fs::write(here.join("file"), "x").unwrap();
        let mut listed = SystemHost.list_dir(&here.to_string_lossy());
        listed.sort();
        assert_eq!(listed, [("file".to_owned(), false), ("folder".to_owned(), true)]);
        let _ = std::fs::remove_dir_all(&here);
    }

    #[test]
    fn tokenize_stops_at_chain() {
        let parsed = tokenize("echo hi && git sta", 18);
        assert_eq!(parsed.preceding_tokens, vec!["git"]);
        assert_eq!(parsed.current_token, "sta");
        assert_eq!(parsed.current_token_start, 15);
    }

    #[test]
    fn tokenize_keeps_quotes_together() {
        let parsed = tokenize("cd \"My Fo", 9);
        assert_eq!(parsed.current_token, "My Fo");
        assert!(parsed.is_quoted);
    }

    #[test]
    fn fuzzy_prefers_prefix() {
        let prefix = fuzzy_score("sta", "status").unwrap();
        let sub = fuzzy_score("tat", "status").unwrap();
        let fuzzy = fuzzy_score("sts", "status").unwrap();
        assert!(prefix > sub && sub > fuzzy);
        assert_eq!(fuzzy_score("zzz", "status"), None);
    }

    #[test]
    fn git_subcommands_come_first() {
        let (found, start) = complete(&Fake, "git sta", 7, &IntelliSenseContext::default(), 8);
        assert_eq!(start, 4);
        // Both are prefix matches and both subcommands, which rank over everything else. As in the C#
        // `FuzzyScore`, the shorter name scores higher, so `stash` goes before `status`.
        assert_eq!(found[0].kind, SuggestionKind::Subcommand);
        assert_eq!(found[0].text, "stash");
        let status = found.iter().position(|s| s.text == "status").unwrap();
        assert_eq!(found[status].kind, SuggestionKind::Subcommand);
        assert!(found[..status].iter().all(|s| s.text.len() <= 6));
    }

    #[test]
    fn flag_value_after_flag() {
        let (found, _) = complete(
            &Fake,
            "dotnet build -c ",
            16,
            &IntelliSenseContext::default(),
            8,
        );
        assert!(
            found
                .iter()
                .any(|s| s.text == "Debug" && s.kind == SuggestionKind::Value)
        );
    }

    #[test]
    fn inline_flag_value_starts_after_equals() {
        let (found, start) = complete(
            &Fake,
            "dotnet build --configuration=De",
            31,
            &IntelliSenseContext::default(),
            8,
        );
        assert_eq!(start, 29);
        assert_eq!(found[0].text, "Debug");
    }

    #[test]
    fn paths_skip_hidden_and_mark_folders() {
        let context = IntelliSenseContext {
            working_directory: Some("/work".into()),
            ..IntelliSenseContext::default()
        };
        let (found, _) = complete(&Fake, "cat ", 4, &context, 8);
        let names: Vec<_> = found.iter().map(|s| s.text.as_str()).collect();
        assert!(names.contains(&"src/") && names.contains(&"main.rs"));
        assert!(!names.contains(&".git/"));
    }

    #[test]
    fn environment_hides_secrets() {
        let (found, start) = complete(&Fake, "echo $A", 7, &IntelliSenseContext::default(), 8);
        assert_eq!(start, 5);
        assert_eq!(found[0].text, "$API_TOKEN");
        assert_eq!(found[0].description.as_deref(), Some("Environment variable (<hidden>)"));
    }

    #[test]
    fn tool_words_walk_the_specs() {
        let words: Vec<String> = ["git", "stash"].iter().map(|w| (*w).to_string()).collect();
        let found = complete_for_tool(&words, "p");
        assert!(found.iter().any(|c| c.text == "pop"));
        assert_eq!(tool_name("C:\\Program Files\\Git\\cmd\\git.exe"), "git");
    }
}
