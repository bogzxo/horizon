//! What files declare, found by the look of a line. It is quick and needs no language server, so a whole project can be
//! shown at once, also one in a language nobody has a server for.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::answer::short;

/// Something a file declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// From 1.
    pub line: usize,
    pub kind: &'static str,
    pub name: String,
    /// The line without what follows its signature.
    pub signature: String,
}

type Rules = &'static [(&'static str, &'static str)];

const RUST: Rules = &[
    ("function", r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+|const\s+|async\s+|unsafe\s+|extern\s+(?:"[^"]*"\s+)?)*fn\s+(\w+)"#),
    ("type", r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?(?:struct|enum|trait|union|type)\s+(\w+)"),
    ("macro", r"^\s*macro_rules!\s*(\w+)"),
];
const CSHARP: Rules = &[
    ("type", r"^\s*(?:\[[^\]]*\]\s*)*(?:(?:public|private|protected|internal|static|sealed|abstract|partial|readonly|ref|file|unsafe|new)\s+)*(?:class|struct|interface|enum|record(?:\s+(?:class|struct))?)\s+(\w+)"),
    ("function", r"^\s*(?:(?:public|private|protected|internal|static|virtual|override|abstract|sealed|async|partial|extern|unsafe|new|readonly)\s+)+[\w<>\[\],.?\s()]*?\b(\w+)\s*(?:<[^>]*>)?\s*\("),
];
const PYTHON: Rules = &[("type", r"^\s*class\s+(\w+)"), ("function", r"^\s*(?:async\s+)?def\s+(\w+)")];
const SCRIPT: Rules = &[
    ("type", r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:class|interface|enum|type|namespace)\s+(\w+)"),
    ("function", r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:async\s+)?function\s*\*?\s*(\w+)"),
    ("function", r"^\s*(?:export\s+)?(?:const|let|var)\s+(\w+)\s*(?::[^=]+)?=\s*(?:async\s*)?(?:\([^)]*\)|\w+)\s*(?::[^=]+)?=>"),
    ("function", r"^\s+(?:(?:public|private|protected|static|async|override|readonly|get|set)\s+)*(\w+)\s*(?:<[^>]*>)?\([^)]*\)\s*(?::[^{]+)?\{\s*$"),
];
const GO: Rules = &[("function", r"^func\s+(?:\([^)]*\)\s*)?(\w+)"), ("type", r"^type\s+(\w+)")];
const JAVA: Rules = &[
    ("type", r"^\s*(?:(?:public|private|protected|static|final|abstract|sealed|data|open|internal|inner|value|non-sealed)\s+)*(?:class|interface|enum|record|object|@interface)\s+(\w+)"),
    ("function", r"^\s*(?:(?:public|private|protected|internal|open|override|suspend|inline|operator)\s+)*fun\s+(?:<[^>]*>\s*)?(?:[\w.<>?]+\.)?(\w+)"),
    ("function", r"^\s*(?:(?:public|private|protected|static|final|abstract|synchronized|native|default)\s+)+[\w<>\[\],.?\s]*?\b(\w+)\s*\("),
];
const C: Rules = &[
    ("type", r"^\s*(?:typedef\s+)?(?:template\s*<[^>]*>\s*)?(?:class|struct|enum(?:\s+class)?|union|namespace|concept)\s+(\w+)[^;]*$"),
    ("function", r"^(?:[\w:<>*&~,\[\]]+\s+)+[*&]*(?:\w+::)*(~?\w+)\s*\([^;]*$"),
    ("macro", r"^\s*#\s*define\s+(\w+)\("),
];
const D: Rules = &[
    ("type", r"^\s*(?:(?:public|private|protected|package|static|final|abstract|export)\s+)*(?:class|struct|interface|enum|union|template)\s+(\w+)"),
    ("function", r"^\s*(?:(?:public|private|protected|static|final|override|pure|nothrow|@\w+|const|auto|ref)\s+)*[\w!\[\]()*]+\s+(\w+)\s*\([^;]*$"),
];
const HIDL: Rules = &[
    ("behaviour", r"^\s*(?:(?:public|private|internal|partial)\s+)*behaviour\s+(\w+)"),
    ("type", r"^\s*(?:(?:public|private|internal)\s+)*(?:component|struct|class|enum|interface|resource|event)\s+(\w+)"),
    ("function", r"^\s*(?:(?:public|private|internal|static|async|override|const)\s+)*func\s+(\w+)"),
    ("function", r"^\s*(?:@test[^\n]*\s)?test\s+(\w+)"),
    ("entity", r"^\s*(?:entity|prefab)\s+(\w+)\s*(?:\{|:|from|\()"),
];
const SHADER: Rules = &[
    ("type", r"^\s*(?:struct|cbuffer|class|interface|extension)\s+(\w+)"),
    ("function", r"^\s*(?:@\w+(?:\([^)]*\))?\s*)*fn\s+(\w+)"),
    ("function", r"^(?:\[[^\]]*\]\s*)?(?:[\w<>,]+\s+)+(\w+)\s*\([^;]*$"),
];
const SHELL: Rules = &[("function", r"^\s*(?:function\s+)?(\w[\w-]*)\s*\(\)\s*\{?"), ("function", r"^\s*function\s+([\w-]+)")];
const LUA: Rules = &[("function", r"^\s*(?:local\s+)?function\s+([\w.:]+)")];
const SWIFT: Rules = &[
    ("type", r"^\s*(?:(?:public|private|internal|open|final|fileprivate|indirect)\s+)*(?:class|struct|enum|protocol|extension|actor)\s+(\w+)"),
    ("function", r"^\s*(?:(?:public|private|internal|open|final|static|override|mutating|fileprivate|class)\s+)*func\s+(\w+)"),
];
const MARKDOWN: Rules = &[("heading", r"^#{1,4}\s+(.+?)\s*$")];

fn rules_of(extension: &str) -> Option<Rules> {
    Some(match extension {
        "rs" => RUST,
        "cs" => CSHARP,
        "py" | "pyi" => PYTHON,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "svelte" | "vue" => SCRIPT,
        "go" => GO,
        "java" | "kt" | "kts" => JAVA,
        "c" | "h" | "cpp" | "hpp" | "cc" | "cxx" | "hh" | "hxx" | "ixx" => C,
        "d" => D,
        "hor" => HIDL,
        "slang" | "hlsl" | "glsl" | "wgsl" | "vert" | "frag" => SHADER,
        "sh" | "bash" | "zsh" => SHELL,
        "lua" => LUA,
        "swift" => SWIFT,
        "md" => MARKDOWN,
        _ => return None,
    })
}

type Compiled = Vec<(&'static str, Regex)>;

fn compiled(rules: Rules) -> Compiled {
    // The tables above are constant, and a test finds a pattern that isn't one.
    rules.iter().filter_map(|(kind, rule)| Some((*kind, Regex::new(rule).ok()?))).collect()
}

/// Words that stand before a bracket and declare nothing.
const NOT_NAMES: [&str; 18] = [
    "if", "for", "while", "switch", "return", "else", "catch", "using", "lock", "do", "match", "foreach", "throw", "new", "sizeof", "await", "yield",
    "constructor",
];

fn signature_of(line: &str) -> String {
    let line = line.trim();
    let end = line.rfind('{').filter(|at| line[*at..].trim_end() == "{" || !line[*at..].contains('}')).unwrap_or(line.len());
    short(line[..end].trim_end_matches([' ', ':', '\t']), 160)
}

/// Finds what files of one language declare.
#[derive(Debug)]
pub struct Reader(Compiled);

impl Reader {
    #[must_use]
    pub fn for_file(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        rules_of(&extension).map(|rules| Self(compiled(rules)))
    }

    #[must_use]
    pub fn read(&self, text: &str) -> Vec<Declared> {
        let mut found = Vec::new();
        for (at, line) in text.lines().enumerate() {
            let start = line.trim_start();
            if line.len() > 1_000 || start.starts_with("//") || start.starts_with('*') || start.starts_with("/*") {
                continue;
            }
            for (kind, rule) in &self.0 {
                let Some(name) = rule.captures(line).and_then(|parts| parts.get(1)) else {
                    continue;
                };
                if NOT_NAMES.contains(&name.as_str()) {
                    continue;
                }
                found.push(Declared { line: at + 1, kind, name: name.as_str().to_owned(), signature: signature_of(line) });
                break;
            }
        }
        found
    }
}

/// A file and what it declares.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    /// As an answer shows it.
    pub shown: String,
    pub declared: Vec<Declared>,
}

/// Adds how often each of the names stands in a text.
pub fn count_names(text: &str, names: &HashSet<&str>, counted: &mut HashMap<String, u32>) {
    for word in text.split(|it: char| !it.is_alphanumeric() && it != '_').filter(|word| names.contains(word)) {
        match counted.get_mut(word) {
            Some(count) => *count += 1,
            None => drop(counted.insert(word.to_owned(), 1)),
        }
    }
}

/// A map of the project in about so many tokens: the names used most, each under its file, and the files with the most
/// used names first.
#[must_use]
pub fn map(sources: &[Source], used: &HashMap<String, u32>, max_tokens: usize) -> String {
    // The declaration itself is one use.
    let weight = |it: &Declared| used.get(it.name.as_str()).copied().unwrap_or(1).saturating_sub(1);
    let mut names: Vec<(u32, usize, usize)> = Vec::new();
    for (file, source) in sources.iter().enumerate() {
        names.extend(source.declared.iter().enumerate().map(|(at, it)| (weight(it), file, at)));
    }
    names.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    // A token is about three and a half characters of code.
    let mut room = max_tokens.saturating_mul(7) / 2;
    let mut chosen: HashMap<usize, (u32, Vec<usize>)> = HashMap::new();
    for (weight, file, at) in names {
        let headline = if chosen.contains_key(&file) { 0 } else { sources[file].shown.len() + 1 };
        let size = sources[file].declared[at].signature.len() + 8 + headline;
        if size > room {
            break;
        }
        room -= size;
        let entry = chosen.entry(file).or_default();
        entry.0 += weight;
        entry.1.push(at);
    }
    let mut files: Vec<_> = chosen.into_iter().collect();
    files.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    let mut out = String::new();
    let shown = files.len();
    for (file, (_, mut declared)) in files {
        declared.sort_unstable();
        let _ = writeln!(out, "{}", sources[file].shown);
        for at in declared {
            let it = &sources[file].declared[at];
            let _ = writeln!(out, "{:>5}  {}", it.line, it.signature);
        }
    }
    let left = sources.len().saturating_sub(shown);
    if left > 0 {
        let _ = write!(out, "... {left} more files. Ask for a folder or a file, or with more max_tokens.");
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(file: &str, text: &str) -> Vec<(&'static str, String)> {
        Reader::for_file(Path::new(file)).expect("it is known").read(text).into_iter().map(|it| (it.kind, it.name)).collect()
    }

    #[test]
    fn every_pattern_is_one() {
        for rules in [RUST, CSHARP, PYTHON, SCRIPT, GO, JAVA, C, D, HIDL, SHADER, SHELL, LUA, SWIFT, MARKDOWN] {
            assert_eq!(compiled(rules).len(), rules.len());
        }
    }

    #[test]
    fn each_language_says_what_it_declares() {
        let one = |file: &str, line: &str, kind: &'static str, name: &str| assert_eq!(names(file, line), [(kind, name.to_owned())], "{file}: {line}");
        one("a.rs", "    pub(crate) async fn read<T>(&self) -> T {", "function", "read");
        one("a.rs", "pub struct Gate {", "type", "Gate");
        one("a.cs", "    public static async Task<int> Load(string path)", "function", "Load");
        one("a.cs", "public sealed record Point(int X, int Y);", "type", "Point");
        one("a.py", "    async def load(self):", "function", "load");
        one("a.ts", "export const load = async (path: string): Promise<void> => {", "function", "load");
        one("a.ts", "export interface Shape {", "type", "Shape");
        one("a.go", "func (s *Server) Run(ctx context.Context) error {", "function", "Run");
        one("A.java", "    public List<String> names(int most) {", "function", "names");
        one("a.kt", "fun load(path: String): Int {", "function", "load");
        one("a.cpp", "int Gate::open(int coins) {", "function", "open");
        one("a.d", "int open(int coins)", "function", "open");
        one("Gate.hor", "behaviour Gate(coins: int = 3) {", "behaviour", "Gate");
        one("Gate.hor", "    async func open(by: entity) {", "function", "open");
        one("Main.scene.hor", "entity Player {", "entity", "Player");
        one("a.wgsl", "@fragment fn shade(at: vec2f) -> vec4f {", "function", "shade");
        one("a.sh", "build() {", "function", "build");
        one("a.md", "## How it works", "heading", "How it works");
        for line in ["    if (ready) {", "    return open(3);", "// fn no() {", "    while (true) {"] {
            for file in ["a.cs", "a.cpp", "A.java", "a.ts", "a.rs"] {
                assert!(names(file, line).is_empty(), "{file}: {line}");
            }
        }
    }

    #[test]
    fn the_map_shows_what_is_used_most_and_keeps_its_size() {
        let texts = ["pub fn small() {}\npub fn heart() {}\n", "fn a() { heart(); heart(); }\nfn b() { heart(); }\n"];
        let sources: Vec<Source> = texts
            .iter()
            .enumerate()
            .map(|(at, text)| {
                let path = PathBuf::from(format!("src/{at}.rs"));
                Source { shown: format!("src/{at}.rs"), declared: Reader::for_file(&path).expect("it is known").read(text), path }
            })
            .collect();
        let names = sources.iter().flat_map(|source| &source.declared).map(|it| it.name.as_str()).collect();
        let mut used = HashMap::new();
        texts.iter().for_each(|text| count_names(text, &names, &mut used));
        let small = map(&sources, &used, 10);
        assert_eq!(small, "src/0.rs\n    2  pub fn heart() {}\n... 1 more files. Ask for a folder or a file, or with more max_tokens.");
        assert_eq!(map(&sources, &used, 1_000).lines().count(), 6);
    }
}
