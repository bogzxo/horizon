//! The files of a project as text: which there are, what stands in them and what they declare.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use globset::{GlobBuilder, GlobMatcher};
use regex::Regex;

use crate::answer::{Lines, short};
use crate::outline::{self, Declared, Reader, Source};
use crate::{Cancel, Project};

/// Larger files aren't searched, they are data.
const MOST_BYTES: u64 = 2 << 20;
/// More files than this aren't looked at in one call.
const MOST_FILES: usize = 50_000;
/// Folders that hold what a tool made or fetched, also where no `.gitignore` says so.
const NOT_LOOKED_AT: [&str; 6] = [".git", ".hex", ".vs", "node_modules", "__pycache__", ".venv"];

/// What a file declared when it was last read, and which state of it that was.
type Known = (SystemTime, u64, Arc<Vec<Declared>>);

/// Reads the files of a project, for as many callers as there are, with what is unsaved in the editor in place of what is on the disk.
#[derive(Default)]
pub struct Files {
    declared: Mutex<HashMap<PathBuf, Known>>,
}

/// A line where a pattern was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    /// From 1.
    pub line: usize,
    pub text: String,
}

/// The files below a folder that belong to the project, in order of their paths.
#[must_use]
pub fn below(folder: &Path) -> Vec<PathBuf> {
    below_to(folder, None)
}

/// As [`below`], and at most so many folders deep.
#[must_use]
pub fn below_to(folder: &Path, depth: Option<usize>) -> Vec<PathBuf> {
    let mut walk = ignore::WalkBuilder::new(folder);
    walk.max_depth(depth).hidden(false).require_git(false).follow_links(false).filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        let made = entry.file_type().is_some_and(|it| it.is_dir()) && entry.depth() > 0 && entry.path().join("CACHEDIR.TAG").exists();
        !made && !NOT_LOOKED_AT.contains(&name.as_ref())
    });
    let mut files: Vec<PathBuf> =
        walk.build().filter_map(Result::ok).filter(|it| it.file_type().is_some_and(|it| it.is_file())).map(ignore::DirEntry::into_path).take(MOST_FILES).collect();
    files.sort();
    files
}

/// A file's text, none for one that is too large or isn't text.
fn read_text(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MOST_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(1_024).any(|byte| *byte == 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `work` for every item, on several threads, in the order of the items.
fn on_threads<I: Sync, O: Send>(items: &[I], cancel: &Cancel, work: impl Fn(&I) -> O + Sync) -> Vec<O> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from).min(8);
    let size = items.len().div_ceil(threads).max(1);
    let work = &work;
    std::thread::scope(|scope| {
        let parts: Vec<_> = items
            .chunks(size)
            .map(|part| scope.spawn(move || part.iter().take_while(|_| !cancel.is_stopped()).map(work).collect::<Vec<O>>()))
            .collect();
        parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
    })
}

/// Which files a glob means. One without a folder in it means files of that name everywhere.
pub fn glob(pattern: &str) -> Result<GlobMatcher, String> {
    let pattern = pattern.trim().trim_start_matches("./").replace('\\', "/");
    let whole = if pattern.contains('/') { pattern.clone() } else { format!("**/{pattern}") };
    let glob = GlobBuilder::new(&whole).literal_separator(true).case_insensitive(cfg!(windows)).build();
    glob.map(|it| it.compile_matcher()).map_err(|why| format!("{pattern} isn't a glob: {}. An example is src/**/*.rs.", why.kind()))
}

impl Files {
    /// What the files declare, from memory where they haven't changed.
    pub fn sources(&self, project: &dyn Project, files: &[PathBuf], cancel: &Cancel) -> Vec<Source> {
        let folders = project.folders();
        let unsaved: HashSet<PathBuf> = project.unsaved().into_iter().collect();
        let read = |path: &PathBuf| {
            let reader = Reader::for_file(path)?;
            let declared = if unsaved.contains(path) {
                Arc::new(reader.read(&project.text(path).ok()?))
            } else {
                let about = std::fs::metadata(path).ok()?;
                let state = (about.modified().unwrap_or(SystemTime::UNIX_EPOCH), about.len());
                let known = self.declared.lock().unwrap_or_else(PoisonError::into_inner).get(path).filter(|it| (it.0, it.1) == state).map(|it| it.2.clone());
                known.or_else(|| {
                    let found = Arc::new(reader.read(&read_text(path)?));
                    self.declared.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), (state.0, state.1, found.clone()));
                    Some(found)
                })?
            };
            Some(Source { path: path.clone(), shown: folders.show(path), declared: declared.to_vec() })
        };
        on_threads(files, cancel, read).into_iter().flatten().collect()
    }

    /// A map of the files below a folder with the names used most.
    pub fn map(&self, project: &dyn Project, folder: &Path, max_tokens: usize, cancel: &Cancel) -> String {
        let sources = self.sources(project, &below(folder), cancel);
        let names: HashSet<&str> = sources.iter().flat_map(|it| &it.declared).filter(|it| it.kind != "heading").map(|it| it.name.as_str()).collect();
        let paths: Vec<&Path> = sources.iter().map(|it| it.path.as_path()).collect();
        let counted = on_threads(&paths, cancel, |path| {
            let mut counted = HashMap::new();
            if let Some(text) = read_text(path) {
                outline::count_names(&text, &names, &mut counted);
            }
            counted
        });
        let mut used: HashMap<String, u32> = HashMap::new();
        for (name, count) in counted.into_iter().flatten() {
            *used.entry(name).or_insert(0) += count;
        }
        outline::map(&sources, &used, max_tokens)
    }

    /// Lines with a pattern in them, up to `limit` of them, and how many there are.
    pub fn search(&self, project: &dyn Project, folders: &[PathBuf], pattern: &Regex, files: Option<&GlobMatcher>, limit: usize, cancel: &Cancel) -> (Vec<Hit>, usize) {
        let shown = project.folders();
        let unsaved: HashSet<PathBuf> = project.unsaved().into_iter().collect();
        let mut looked: Vec<PathBuf> = folders.iter().flat_map(|folder| below(folder)).collect();
        looked.retain(|path| files.is_none_or(|files| files.is_match(shown.show(path))));
        let found = on_threads(&looked, cancel, |path| {
            let text = if unsaved.contains(path) { project.text(path).ok() } else { read_text(path) };
            let mut hits = Vec::new();
            let mut count = 0;
            for (at, line) in text.as_deref().unwrap_or("").lines().enumerate() {
                let Some(found) = pattern.find(line) else {
                    continue;
                };
                count += 1;
                if hits.len() < limit {
                    hits.push(Hit { path: path.clone(), line: at + 1, text: around(line, found.start()) });
                }
            }
            (hits, count)
        });
        let count = found.iter().map(|it| it.1).sum();
        (found.into_iter().flat_map(|it| it.0).take(limit).collect(), count)
    }
}

/// A line, or of a very long one what stands around a byte.
fn around(line: &str, at: usize) -> String {
    const MOST: usize = 200;
    if line.len() <= MOST || at < MOST / 2 {
        return short(line, MOST);
    }
    let mut start = at - MOST / 4;
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    format!("…{}", short(&line[start..], MOST))
}

/// Hits under the names of their files.
pub fn write_hits<'a>(hits: impl IntoIterator<Item = &'a Hit>, show: impl Fn(&Path) -> String, lines: &mut Lines) {
    let mut last: Option<&Path> = None;
    for hit in hits {
        if last != Some(&hit.path) && !lines.is_full() {
            lines.note(&show(&hit.path));
            last = Some(&hit.path);
        }
        lines.push(&format!("{:>5}  {}", hit.line, hit.text));
    }
}

/// Lines of a text with their numbers, about `room` characters of them, and what more there is.
pub fn numbered(text: &str, from: usize, lines: usize, room: usize) -> String {
    let count = text.lines().count();
    let from = from.max(1);
    if count == 0 {
        return "The file is empty.".to_owned();
    }
    if from > count {
        return format!("The file has only {count} lines.");
    }
    let mut out = String::new();
    let mut shown = 0;
    for (at, line) in text.lines().enumerate().skip(from - 1).take(lines) {
        // Spaces at the start and end matter for an edit, so only a line nobody wrote by hand is cut.
        let cut = line.char_indices().nth(2_000).map(|(end, _)| &line[..end]);
        out.push_str(&format!("{:>5}  {}{}\n", at + 1, cut.unwrap_or(line), if cut.is_some() { "… (cut)" } else { "" }));
        shown += 1;
        if out.len() > room {
            break;
        }
    }
    let next = from + shown;
    if next <= count {
        out.push_str(&format!("... {} more lines, go on with from {next}.", count + 1 - next));
    }
    out.trim_end_matches('\n').to_owned()
}

/// How many lines a text file has, none for one that is too large or isn't text.
fn lines_of(path: &Path) -> Option<usize> {
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MOST_BYTES {
        return None;
    }
    let mut bytes = vec![0; 1_024];
    let begin = file.read(&mut bytes).ok()?;
    bytes.truncate(begin);
    if bytes.contains(&0) {
        return None;
    }
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()).count())
}

/// What somebody should know of a project before they ask for anything: its files with how many lines they have, or only how
/// many of a kind lie in each folder where there are more than `most` characters have room for.
#[must_use]
pub fn overview(root: &Path, most: usize) -> String {
    let files = below(root);
    // A name is put into a sentence of ours, so it is no more than a name.
    let plain = |path: &Path| -> String {
        path.components().map(|part| part.as_os_str().to_string_lossy().chars().filter(|it| !it.is_control()).take(80).collect::<String>()).collect::<Vec<_>>().join("/")
    };
    let kind_of = |path: &Path| path.extension().map_or_else(|| "without an ending".to_owned(), |it| plain(Path::new(it)).to_ascii_lowercase());
    // By folder: the files by name, and how many of each kind.
    type Folder = (Vec<String>, BTreeMap<String, usize>);
    let write = |by_name: bool, depth: usize| -> String {
        let mut folders: BTreeMap<String, Folder> = BTreeMap::new();
        for path in &files {
            let own = path.strip_prefix(root).unwrap_or(path);
            let parent: PathBuf = own.parent().unwrap_or(Path::new("")).components().take(depth).collect();
            let (names, kinds) = folders.entry(plain(&parent)).or_default();
            match own.file_name().zip(by_name.then(|| lines_of(path)).flatten()) {
                Some((name, lines)) => names.push(format!("{} {lines}", plain(Path::new(name)))),
                None => *kinds.entry(kind_of(own)).or_default() += 1,
            }
        }
        let line = |(folder, (mut names, kinds)): (String, Folder)| {
            names.extend(kinds.into_iter().map(|(kind, count)| if kind.contains(' ') { format!("{count} {kind}") } else { format!("{count} .{kind}") }));
            format!("{}: {}", if folder.is_empty() { "." } else { &folder }, names.join(", "))
        };
        folders.into_iter().map(line).collect::<Vec<_>>().join("\n")
    };
    if files.is_empty() {
        return "The project has no files yet.".to_owned();
    }
    if files.len() <= 300 {
        let whole = write(true, usize::MAX);
        if whole.len() <= most {
            return format!("The files of this project, by folder, those with text with their number of lines:\n{whole}");
        }
    }
    let shorter = [usize::MAX, 3, 2, 1, 0].into_iter().map(|depth| write(false, depth)).find(|it| it.len() <= most);
    let shorter = shorter.unwrap_or_else(|| format!("{} files", files.len()));
    format!("How many files of which kind this project has, by folder. outline shows what is in them:\n{shorter}")
}

/// What is in a folder, folders first.
pub fn listed(folder: &Path, shown: &str) -> String {
    let mut found: Vec<(bool, String)> = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != ".git" && name != ".hex" {
            found.push((!entry.file_type().is_ok_and(|it| it.is_dir()), name));
        }
    }
    found.sort();
    let mut lines = Lines::new(200);
    lines.note(&format!("{} is a folder with", if shown.is_empty() { "." } else { shown }));
    for (is_file, name) in &found {
        lines.push(&if *is_file { name.clone() } else { format!("{name}/") });
    }
    if found.is_empty() {
        lines.note("nothing in it");
    }
    lines.finish("search with files finds the rest.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overview_has_the_files_with_their_lines_or_how_many_there_are() {
        let here = tempfile::tempdir().expect("a folder");
        let write = |name: &str, bytes: &[u8]| {
            let path = here.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            std::fs::write(path, bytes).expect("written");
        };
        assert_eq!(overview(here.path(), 1_000), "The project has no files yet.");
        write("project.hor", b"project {\n    name: \"A\",\n}\n");
        write("scripts/Gate.hor", b"namespace A;\r\n\r\nbehaviour Gate {}\r\n");
        write("scripts/deep/Door.hor", b"one line");
        write("images/a.png", b"\x89PNG\0\0");
        write("images/b.png", b"\x89PNG\0\0");
        let whole = overview(here.path(), 1_000);
        let (_, lines) = whole.split_once('\n').expect("what it is, then the files");
        assert_eq!(lines, ".: project.hor 3\nimages: 2 .png\nscripts: Gate.hor 3\nscripts/deep: Door.hor 1");
        let (_, short) = {
            let short = overview(here.path(), 60);
            short.split_once('\n').map(|(a, b)| (a.to_owned(), b.to_owned())).expect("what it is, then the folders")
        };
        assert_eq!(short, ".: 1 .hor\nimages: 2 .png\nscripts: 2 .hor");
        assert!(overview(here.path(), 3).ends_with("5 files"));
    }

    #[test]
    fn made_and_ignored_files_are_no_part_of_the_project() {
        let here = tempfile::tempdir().expect("a folder");
        let write = |name: &str, text: &str| {
            let path = here.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            std::fs::write(path, text).expect("written");
        };
        for name in ["src/a.rs", ".github/run.yml", "node_modules/x/i.js", "target/CACHEDIR.TAG", "target/out.rs", "logs/a.log", ".git/config", ".hex/a"] {
            write(name, "");
        }
        write(".gitignore", "*.log\n");
        let names: Vec<String> =
            below(here.path()).iter().map(|it| it.strip_prefix(here.path()).expect("inside").to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(names, [".github/run.yml", ".gitignore", "src/a.rs"]);
    }

    #[test]
    fn a_glob_without_a_folder_means_every_folder() {
        assert!(glob("*.rs").expect("a glob").is_match("src/deep/a.rs"));
        assert!(!glob("src/*.rs").expect("a glob").is_match("src/deep/a.rs"));
        assert!(glob("src/**/*.{rs,hor}").expect("a glob").is_match("src/deep/a.hor"));
        assert!(glob("a[").is_err());
    }

    #[test]
    fn a_part_of_a_file_says_how_to_go_on() {
        let text = "a\n  b\nc\nd\n";
        assert_eq!(numbered(text, 2, 2, 100), "    2    b\n    3  c\n... 1 more lines, go on with from 4.");
        assert_eq!(numbered(text, 9, 2, 100), "The file has only 4 lines.");
        assert_eq!(numbered(text, 0, 9, 100).lines().count(), 4);
    }

    #[test]
    fn a_long_line_is_shown_where_it_was_found() {
        let line = format!("{}needle{}", "é".repeat(300), "x".repeat(300));
        let shown = around(&line, line.find("needle").expect("there"));
        assert!(shown.contains("needle") && shown.chars().count() < 210);
    }
}
