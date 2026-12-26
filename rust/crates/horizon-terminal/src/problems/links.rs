//! The links in a line of a terminal's text, the ones a program didn't mark with OSC 8: `TerminalLinks` of the C#
//! terminal.
//!
//! A URL, and a file with a line after it the ways compilers and runtimes write one: `Program.cs:42`,
//! `Program.cs:42:7`, `Program.cs(42,7)`, `File "x.py", line 42` and `in C:\...\x.cs:line 42`, and a path that is
//! plainly a path (it has a slash and a dot) on its own. A file is only taken for a link when it is there, from the
//! folder the shell is in, so a word that looks like one isn't underlined for nothing. A link covers the characters
//! `from` up to (not including) `to` of the line, the cells of a row that has no wide letters in it.

use std::sync::OnceLock;

use crate::output_rules::pattern::Pattern;

/// A link found in a terminal's text, a URL or a file with the line and column after it, and the cells it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLink {
    /// The URL, or the file as the whole path of it.
    pub target: String,
    pub from: usize,
    pub to: usize,
    /// The whole path of the file, None for a URL.
    pub file: Option<String>,
    /// 0 when the text said none.
    pub line: usize,
    /// 0 when the text said none.
    pub column: usize,
}

impl TerminalLink {
    #[must_use]
    pub fn is_url(&self) -> bool {
        self.file.is_none()
    }
}

struct Patterns {
    url: Pattern,
    places: Vec<Pattern>,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let make = |source: &str, ignore_case| match Pattern::new(source, ignore_case) {
            Ok(pattern) => pattern,
            Err(error) => panic!("the link pattern {source} is not a pattern: {error}"),
        };
        Patterns {
            // Brackets belong to it when both are there, as in `https://example.org/a_(b)`.
            url: make(
                r#"\b(?:https?|file)://(?:[^\s"'<>()\[\]{}]|\([^\s"'<>()]*\))*(?:[^\s"'<>()\[\]{}.,;:!?]|\([^\s"'<>()]*\))"#,
                true,
            ),
            // The ways a place in a file is written, the file, then the line, then maybe the column
            places: [
                r#"File "(?<file>[^"]+)", line (?<line>\d+)"#,
                r"in (?<file>(?:[A-Za-z]:)?[\\/][^:\r\n]+?):line (?<line>\d+)",
                r"(?<file>(?:[A-Za-z]:)?[\w.\-\\/~]+\.[A-Za-z0-9]+)\((?<line>\d+)(?:,(?<column>\d+))?\)",
                r"(?<file>(?:[A-Za-z]:)?[\w.\-\\/~]+\.[A-Za-z0-9]+):(?<line>\d+)(?::(?<column>\d+))?",
                r"(?<file>(?:[A-Za-z]:|\.{1,2}|~)?[\\/][\w.\-\\/]+\.[A-Za-z0-9]+)",
            ]
            .iter()
            .map(|source| make(source, false))
            .collect(),
        }
    })
}

fn default_exists(path: &str) -> bool {
    std::path::Path::new(path).is_file()
}

/// Every link on a line, left to right, files only when they are there from the folder given. `exists` says whether a
/// whole path is a file, None for the file system.
#[must_use]
pub fn find(line: &str, folder: Option<&str>, exists: Option<&dyn Fn(&str) -> bool>) -> Vec<TerminalLink> {
    let exists = exists.unwrap_or(&default_exists);
    let chars: Vec<char> = line.chars().collect();
    let patterns = patterns();
    let mut found: Vec<TerminalLink> = Vec::new();

    for m in patterns.url.find_all(&chars) {
        found.push(TerminalLink {
            target: chars[m.start..m.end].iter().collect(),
            from: m.start,
            to: m.end,
            file: None,
            line: 0,
            column: 0,
        });
    }

    for place in &patterns.places {
        for m in place.find_all(&chars) {
            if found.iter().any(|link| m.start < link.to && m.end > link.from) {
                continue;
            }
            let group = |name: &str| place.named(&m, name).map(|(from, to)| chars[from..to].iter().collect::<String>());
            let Some(file) = group("file") else {
                continue;
            };
            let Some(full) = resolve(&file, folder, Some(exists)) else {
                continue;
            };
            let number = |name: &str| group(name).and_then(|digits| digits.parse::<i32>().ok()).map_or(0, |n| n.max(0) as usize);
            found.push(TerminalLink {
                target: full.clone(),
                from: m.start,
                to: m.end,
                file: Some(full),
                line: number("line"),
                column: number("column"),
            });
        }
    }

    found.sort_by_key(|link| link.from);
    found
}

/// The link on a line that covers a column, None for none.
#[must_use]
pub fn at(line: &str, column: usize, folder: Option<&str>, exists: Option<&dyn Fn(&str) -> bool>) -> Option<TerminalLink> {
    find(line, folder, exists).into_iter().find(|link| column >= link.from && column < link.to)
}

fn separator() -> char {
    if cfg!(windows) {
        '\\'
    } else {
        '/'
    }
}

fn is_rooted(path: &str) -> bool {
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some('/' | '\\'), _) => true,
        (Some(letter), Some(':')) => letter.is_ascii_alphabetic(),
        _ => false,
    }
}

/// A path with its `.` and `..` worked out, the separators of this platform and nothing looked up.
fn normalised(path: &str) -> String {
    let (prefix, rest) = match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => {
            let rest = &path[2..];
            let rooted = rest.starts_with(['/', '\\']);
            (format!("{}:{}", &path[..1], if rooted { separator().to_string() } else { String::new() }), rest)
        }
        [b'/' | b'\\', ..] => (separator().to_string(), path),
        _ => (String::new(), path),
    };
    let rooted = !prefix.is_empty() && prefix.ends_with(separator());
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    format!("{prefix}{}", parts.join(&separator().to_string()))
}

/// A file written in a terminal as the file it is, from the folder the shell is in, None when it isn't there.
#[must_use]
pub fn resolve(file: &str, folder: Option<&str>, exists: Option<&dyn Fn(&str) -> bool>) -> Option<String> {
    let exists = exists.unwrap_or(&default_exists);
    let expanded;
    let file = if let Some(rest) = file.strip_prefix('~') {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        expanded = format!("{}{}{}", home.to_string_lossy(), separator(), rest.trim_start_matches(['/', '\\']));
        expanded.as_str()
    } else {
        file
    };

    let joined = match folder {
        Some(folder) if !is_rooted(file) => format!("{folder}{}{file}", separator()),
        _ => file.to_string(),
    };
    let full = if is_rooted(&joined) {
        normalised(&joined)
    } else {
        // relative to where this process is, when it has a place to be
        match std::env::current_dir() {
            Ok(here) => normalised(&format!("{}{}{joined}", here.to_string_lossy(), separator())),
            Err(_) => normalised(&joined),
        }
    };
    exists(&full).then_some(full)
}
