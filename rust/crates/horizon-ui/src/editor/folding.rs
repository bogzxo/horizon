//! Which lines fold where no language server says it: by brackets, by how far in the lines begin, or by headings.

use horizon_syntax::{FoldKind, FoldRange, Language, SyntaxKind, SyntaxSpan};

use super::hosting::FoldingRange;
use super::overlays::is_non_code_span_at;

/// What the folds of a language follow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FoldsBy {
    /// `{` and `[` with their closing ones.
    #[default]
    Brackets,
    /// The same, and a line that starts with `[` outside of them begins a table, as in TOML and INI.
    Tables,
    /// How far in a line begins.
    Indent,
    /// The headings, lists and code blocks of Markdown.
    Headings,
    /// The files and the places in them of a patch.
    Patch,
}

impl FoldsBy {
    /// For a language, or for a grammar whose language the editor knows nothing else of.
    pub(super) fn of(language: Option<Language>, scope: Option<&str>) -> Self {
        match (language, scope.unwrap_or_default()) {
            (Some(Language::Python | Language::Shell | Language::Html | Language::Xml), _) => Self::Indent,
            (Some(Language::Toml | Language::Ini), _) => Self::Tables,
            (Some(Language::Markdown), _) => Self::Headings,
            (Some(Language::Diff), _) => Self::Patch,
            (Some(_), _) | (None, "text.html.php") => Self::Brackets,
            // Their blocks end with a word or with nothing at all.
            (
                None,
                "" | "source.asp.vb.net" | "source.batchfile" | "source.clojure" | "source.coffee"
                | "source.dockerfile" | "source.fsharp" | "source.julia" | "source.lua" | "source.makefile"
                | "source.pascal" | "source.ruby" | "source.sql" | "source.typst" | "source.x86asm" | "source.yaml",
            ) => Self::Indent,
            (None, scope) if scope.starts_with("text.") => Self::Indent,
            (None, _) => Self::Brackets,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Blank,
    Code,
    /// A comment and nothing else.
    Comment,
    /// A line in the middle of a string.
    Text,
    BeginsRegion,
    EndsRegion,
    /// The first line of what belongs to it, 1 for the outermost.
    Heading(u8),
    /// An item of a list in Markdown.
    Item,
    /// The first or last line of a code block in Markdown. Only one with nothing behind the signs can be the last.
    Fence { sign: u8, count: u8, bare: bool },
}

/// What a line does to the folds. It says so without the other lines, so an edit costs only the lines it touches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FoldLine {
    /// The closing brackets that no opening one of the line answers, then the opening ones left open at its end.
    /// Those in strings and comments don't count.
    closes: u16,
    opens: u16,
    /// How far in the line begins, twice the columns. An item of a list is one further in, so that `- a` belongs to the
    /// `key:` above it that begins in the same column.
    indent: u16,
    /// Whether something comes after the closing brackets that has to stay visible, such as the `else {` in `} else {`.
    goes_on: bool,
    kind: Kind,
}

impl FoldLine {
    pub(super) fn read(line: &str, spans: &[SyntaxSpan], by: FoldsBy) -> Self {
        let text = line.trim();
        if text.is_empty() {
            return Self::default();
        }
        let start = line.len() - line.trim_start().len();
        let mut read = Self {
            indent: indent(&line[..start], text),
            kind: Kind::Code,
            ..Self::default()
        };
        if by == FoldsBy::Patch {
            read.kind = match text {
                _ if start > 0 => Kind::Code,
                _ if text.starts_with("diff ") => Kind::Heading(1),
                _ if text.starts_with("@@") => Kind::Heading(2),
                _ => Kind::Code,
            };
            return read;
        }
        if let Some(kind) = region(text, by) {
            let around = spans.iter().find(|span| span.end() > start);
            if !around.is_some_and(|span| span.start <= start && span.kind == SyntaxKind::Text) {
                read.kind = kind;
                return read;
            }
        }
        if by == FoldsBy::Headings
            && let Some(kind) = markdown(text, start)
        {
            read.kind = kind;
            return read;
        }
        if let Some(first) = spans.first().filter(|span| span.end() >= start + text.len()) {
            if first.kind == SyntaxKind::Comment && first.start <= start {
                read.kind = Kind::Comment;
            } else if first.kind == SyntaxKind::Text && first.start == 0 {
                read.kind = Kind::Text;
            }
        }
        if by == FoldsBy::Tables && read.kind == Kind::Code && text.starts_with('[') {
            read.kind = Kind::Heading(1);
        }
        if matches!(by, FoldsBy::Brackets | FoldsBy::Tables) {
            read.count_brackets(line, spans);
        }
        read
    }

    fn count_brackets(&mut self, line: &str, spans: &[SyntaxSpan]) {
        // Most lines have none, and counting them all is quicker than looking at one after the other.
        let is_bracket = |byte: u8| matches!(byte, b'{' | b'}' | b'[' | b']');
        if line.bytes().map(|byte| usize::from(is_bracket(byte))).sum::<usize>() == 0 {
            return;
        }
        let bytes = line.as_bytes();
        let mut last = None;
        for (column, &byte) in bytes.iter().enumerate() {
            if !is_bracket(byte) || is_non_code_span_at(spans, column) {
                continue;
            }
            if matches!(byte, b'{' | b'[') {
                self.opens = self.opens.saturating_add(1);
            } else if self.opens > 0 {
                self.opens -= 1;
            } else {
                self.closes = self.closes.saturating_add(1);
                last = Some(column + 1);
            }
        }
        if let Some(from) = last {
            let comment = spans.iter().find(|span| span.kind == SyntaxKind::Comment && span.start >= from);
            let to = comment.map_or(bytes.len(), |span| span.start.min(bytes.len()));
            self.goes_on = bytes[from..to]
                .iter()
                .any(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'{' | b'[' | b'(' | 0x80..));
        }
    }
}

/// Twice the columns in front of the text, with a tab going to the next fourth one, and one more for an item of a list.
fn indent(front: &str, text: &str) -> u16 {
    let columns = front
        .bytes()
        .fold(0_usize, |at, byte| if byte == b'\t' { (at / 4 + 1) * 4 } else { at + 1 });
    let item = text == "-" || text.starts_with("- ");
    u16::try_from(columns * 2 + usize::from(item)).unwrap_or(u16::MAX)
}

/// The line that begins or ends a region, as `#region`, `// region`, `#pragma region` or `<!-- #region -->`.
fn region(text: &str, by: FoldsBy) -> Option<Kind> {
    let signs: &[&str] = if by == FoldsBy::Headings { &["<!--"] } else { &["//", "#", "/*", "--", "<!--"] };
    let text = signs.iter().find_map(|sign| text.strip_prefix(sign))?.trim_start();
    let text = text.strip_prefix('#').unwrap_or(text);
    let text = text.strip_prefix("pragma ").map_or(text, str::trim_start);
    let word = text.split(|c: char| !c.is_alphanumeric() && c != '_').next();
    match word {
        Some("region") => Some(Kind::BeginsRegion),
        Some("endregion") => Some(Kind::EndsRegion),
        _ => None,
    }
}

/// What a line of Markdown that begins `start` bytes in is, when it can fold.
fn markdown(text: &str, start: usize) -> Option<Kind> {
    let sign = text.as_bytes()[0];
    let count = text.bytes().take_while(|&byte| byte == sign).count();
    let rest = &text.as_bytes()[count..];
    let apart = |rest: &[u8]| matches!(rest.first(), None | Some(b' ' | b'\t'));
    match sign {
        b'#' if start < 4 && count <= 6 && apart(rest) => Some(Kind::Heading(count as u8)),
        // A sign of its own behind them makes it code in a line, such as ```a```.
        b'`' | b'~' if count >= 3 && !(sign == b'`' && rest.contains(&b'`')) => Some(Kind::Fence {
            sign,
            count: count.min(255) as u8,
            bare: rest.is_empty(),
        }),
        b'-' | b'*' | b'+' if count == 1 && apart(rest) => Some(Kind::Item),
        b'0'..=b'9' => {
            let digits = text.bytes().take_while(u8::is_ascii_digit).count();
            let rest = &text.as_bytes()[digits..];
            (digits < 10 && matches!(rest.first(), Some(b'.' | b')')) && apart(&rest[1..])).then_some(Kind::Item)
        }
        _ => None,
    }
}

/// The folds of a text whose lines were read with [`FoldLine::read`], without any limit on its length.
pub(super) fn ranges(lines: &[FoldLine], by: FoldsBy) -> Vec<FoldRange> {
    let mut found = Found::default();
    found.comments_and_regions(lines);
    match by {
        FoldsBy::Brackets | FoldsBy::Tables => found.brackets(lines),
        FoldsBy::Indent => found.indentation(lines.iter().copied(), |_| true),
        FoldsBy::Headings | FoldsBy::Patch => found.headings(lines),
    }
    let mut ranges = found.0;
    ranges.sort_by_key(|fold| (fold.start, fold.end));
    ranges.dedup_by_key(|fold| (fold.start, fold.end));
    ranges
}

/// What a text folds with besides its own lines: the ranges of a language server, by themselves or beside those of the editor.
#[derive(Debug)]
pub(super) struct NativeFolds {
    pub(super) ranges: Vec<FoldingRange>,
    pub(super) complete: bool,
}

impl NativeFolds {
    /// The folds the editor found in a text of `lines` lines, with the server's put in for them or beside them.
    fn merge(&self, found: Vec<FoldRange>, lines: usize) -> Vec<FoldRange> {
        let kind_of = |kind: &Option<String>| match kind.as_deref() {
            Some("comment") => FoldKind::Comment,
            Some("region") => FoldKind::Region,
            Some("imports") => FoldKind::Imports,
            _ => FoldKind::Braces,
        };
        let theirs = self.ranges.iter().filter(|range| range.end < lines);
        let theirs = theirs.map(|range| FoldRange { start: range.start, end: range.end, kind: kind_of(&range.kind) });
        let mut ranges = if self.complete { Vec::new() } else { found };
        ranges.extend(theirs);
        ranges.sort_by_key(|fold| (fold.start, fold.end));
        ranges.dedup_by_key(|fold| (fold.start, fold.end));
        ranges
    }
}

/// The folds of a text in its order.
#[derive(Debug, Default)]
pub(super) struct Folds {
    pub(super) ranges: Vec<FoldRange>,
    /// The ranges are a tree with the middle one as its root, and the same again to each side of it. For each this is the last
    /// line that it or one below it reaches, so that a search leaves out all that end too early.
    pub(super) ends: Vec<usize>,
}

impl Folds {
    /// The folds of a text of `count` lines, of which `lines` were read.
    pub(super) fn of(lines: &[FoldLine], count: usize, by: FoldsBy, native: Option<&NativeFolds>) -> Self {
        let found = ranges(lines, by);
        let ranges = match native {
            Some(native) => native.merge(found, count),
            None => found,
        };
        let mut ends = vec![0; ranges.len()];
        index(&ranges, &mut ends);
        Self { ranges, ends }
    }

    /// Moves the folds along with an edit whose last line was `old_end` and is `new_end` now, until those of the new text are worked out.
    pub(super) fn follow(&mut self, old_end: usize, new_end: usize) {
        let moved = |line: usize| if line > old_end { line - old_end + new_end } else { line.min(new_end) };
        for fold in &mut self.ranges {
            (fold.start, fold.end) = (moved(fold.start), moved(fold.end));
        }
        for end in &mut self.ends {
            *end = moved(*end);
        }
    }
}

fn index(folds: &[FoldRange], ends: &mut [usize]) -> usize {
    if folds.is_empty() {
        return 0;
    }
    let mid = folds.len() / 2;
    let left = index(&folds[..mid], &mut ends[..mid]);
    let right = index(&folds[mid + 1..], &mut ends[mid + 1..]);
    ends[mid] = folds[mid].end.max(left).max(right);
    ends[mid]
}

/// Works out the folds of a long text on a thread.
#[derive(Default)]
pub(super) struct Folder {
    /// Which change of the lines they are for, and the thread.
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<(u64, std::thread::JoinHandle<Folds>)>,
    /// Whether a thread couldn't do it, so that the frames do.
    #[cfg(not(target_arch = "wasm32"))]
    failed: bool,
}

impl Folder {
    /// Begins, and leaves what it did before. `false` where there are no threads.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn begin(&mut self, change: u64, work: impl FnOnce() -> Folds + Send + 'static) -> bool {
        if self.failed {
            return false;
        }
        let thread = std::thread::Builder::new().name("folds".to_owned()).spawn(work);
        self.failed = thread.is_err();
        self.running = thread.ok().map(|thread| (change, thread));
        !self.failed
    }

    /// Whether the folds for this change of the lines are on their way, or older ones that have to be done first.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_busy(&self, change: u64) -> bool {
        self.running.as_ref().is_some_and(|(of, thread)| *of == change || !thread.is_finished())
    }

    /// The folds for this change of the lines, once they are there.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take(&mut self, change: u64) -> Option<Folds> {
        let (_, thread) = self.running.take_if(|(of, thread)| *of == change && thread.is_finished())?;
        let folds = thread.join().ok();
        self.failed = folds.is_none();
        folds
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn begin(&mut self, _: u64, _: impl FnOnce() -> Folds + Send + 'static) -> bool {
        false
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn is_busy(&self, _: u64) -> bool {
        false
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn take(&mut self, _: u64) -> Option<Folds> {
        None
    }

    /// Waits until the thread is done.
    #[cfg(test)]
    pub(super) fn wait(&self) {
        while self.running.as_ref().is_some_and(|(_, thread)| !thread.is_finished()) {
            std::thread::yield_now();
        }
    }
}

#[derive(Default)]
struct Found(Vec<FoldRange>);

impl Found {
    fn add(&mut self, start: usize, end: usize, kind: FoldKind) {
        if end > start {
            self.0.push(FoldRange { start, end, kind });
        }
    }

    fn comments_and_regions(&mut self, lines: &[FoldLine]) {
        let mut comment = None;
        let mut regions = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            match line.kind {
                Kind::Comment => {
                    comment.get_or_insert(at);
                    continue;
                }
                Kind::BeginsRegion => regions.push(at),
                Kind::EndsRegion => {
                    if let Some(start) = regions.pop() {
                        self.add(start, at, FoldKind::Region);
                    }
                }
                _ => {}
            }
            if let Some(start) = comment.take() {
                self.add(start, at - 1, FoldKind::Comment);
            }
        }
        if let Some(start) = comment {
            self.add(start, lines.len() - 1, FoldKind::Comment);
        }
    }

    /// The brackets, and the tables between them. A comment right above a table belongs to it.
    fn brackets(&mut self, lines: &[FoldLine]) {
        let mut open = Vec::new();
        let mut table = None;
        let (mut end, mut seen) = (0, 0);
        for (at, line) in lines.iter().enumerate() {
            match line.kind {
                Kind::Blank => end = seen,
                Kind::Comment => seen = at,
                Kind::Heading(_) if open.is_empty() => {
                    if let Some(start) = table.replace(at) {
                        self.add(start, end, FoldKind::Indent);
                    }
                    (end, seen) = (at, at);
                }
                _ => (end, seen) = (at, at),
            }
            for _ in 0..line.closes {
                if let Some(start) = open.pop() {
                    self.add(start, at - usize::from(line.goes_on), FoldKind::Braces);
                }
            }
            open.extend(std::iter::repeat_n(at, usize::from(line.opens)));
        }
        if let Some(start) = table {
            self.add(start, seen, FoldKind::Indent);
        }
    }

    /// Lines with the ones further in below them. Comments and strings end none, wherever they begin, and belong to
    /// what they are further in than.
    fn indentation(&mut self, lines: impl Iterator<Item = FoldLine>, folds: impl Fn(Kind) -> bool) {
        let mut open: Vec<(u16, usize, bool)> = Vec::new();
        // Those since the last line of code, without the ones that a later one is further in than.
        let mut between: Vec<(u16, usize)> = Vec::new();
        let mut last = 0;
        let end = FoldLine { kind: Kind::Code, ..FoldLine::default() };
        for (at, line) in lines.chain([end]).enumerate() {
            match line.kind {
                Kind::Blank => continue,
                Kind::Comment | Kind::Text | Kind::BeginsRegion | Kind::EndsRegion => {
                    let kept = between.partition_point(|&(indent, _)| indent > line.indent);
                    between.truncate(kept);
                    between.push((line.indent, at));
                    continue;
                }
                _ => {}
            }
            while let Some((indent, start, counts)) = open.pop_if(|(indent, ..)| *indent >= line.indent) {
                let inside = between.partition_point(|&(other, _)| other > indent);
                let end = if inside > 0 { between[inside - 1].1 } else { last };
                if counts {
                    self.add(start, end, FoldKind::Indent);
                }
            }
            open.push((line.indent, at, folds(line.kind)));
            between.clear();
            last = at;
        }
    }

    fn headings(&mut self, lines: &[FoldLine]) {
        let mut open: Vec<(u8, usize)> = Vec::new();
        let mut block = None;
        let mut last = 0;
        let mut outside = Vec::with_capacity(lines.len());
        for (at, &line) in lines.iter().enumerate() {
            let mut line = line;
            match (line.kind, block) {
                (Kind::Blank, _) => {}
                (Kind::Fence { sign, count, bare: true }, Some((start, with, most))) if sign == with && count >= most => {
                    self.add(start, at, FoldKind::Indent);
                    block = None;
                    line.kind = Kind::Text;
                }
                (_, Some(_)) => line.kind = Kind::Text,
                (Kind::Fence { sign, count, .. }, None) => block = Some((at, sign, count)),
                (Kind::Heading(level), None) => {
                    while let Some((_, start)) = open.pop_if(|(other, _)| *other >= level) {
                        self.add(start, last, FoldKind::Indent);
                    }
                    open.push((level, at));
                }
                _ => {}
            }
            if line.kind != Kind::Blank {
                last = at;
            }
            outside.push(line);
        }
        for (_, start) in open {
            self.add(start, last, FoldKind::Indent);
        }
        self.indentation(outside.into_iter(), |kind| kind == Kind::Item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::CodeEditor;

    /// The folds of a text as the editor finds them, first and last line of each.
    fn folds(id: &str, text: &str) -> Vec<(usize, usize)> {
        let mut editor = CodeEditor::new(text);
        assert!(editor.set_language_id(id), "{id}");
        editor.ensure_syntax_folds();
        let cache = editor.cache.borrow();
        cache.folds.ranges.iter().map(|fold| (fold.start, fold.end)).collect()
    }

    #[test]
    fn python_folds_by_how_far_in_a_line_begins() {
        let text = "\
def a(x):
    \"\"\"What it does.

at the edge
    \"\"\"
    if x:
        b = {1: 2}
# left over
    else:
        c = [
            1,
        ]

    # still in it

# above the next one
def d():
    pass
";
        assert_eq!(folds("python", text), [(0, 13), (5, 6), (8, 11), (9, 10), (16, 17)]);
        // The string at the end of a function is part of it.
        assert_eq!(folds("python", "def a():\n    \"\"\"One\n    two\n    \"\"\"\n\nb = 1\n"), [(0, 3)]);
        assert!(folds("python", "a = 1\nb = 2\n").is_empty());
    }

    #[test]
    fn yaml_folds_a_key_with_the_list_in_its_own_column() {
        let text = "\
on: push
jobs:
  test:
    steps:
    - name: One
      run: |
        # not a comment
        cargo test
    - uses: two
  other: 1
";
        assert_eq!(folds("yaml", text), [(1, 9), (2, 8), (3, 8), (4, 7), (5, 7)]);
    }

    #[test]
    fn languages_whose_blocks_end_with_a_word_keep_it_visible() {
        assert_eq!(folds("lua", "function a()\n  if b then\n    c()\n  end\nend\n"), [(0, 3), (1, 2)]);
        assert_eq!(folds("ruby", "class A\n  def b\n    1\n  end\nend\n"), [(0, 3), (1, 2)]);
        assert_eq!(folds("shellscript", "a() {\n  b\n}\n"), [(0, 1)]);
        assert_eq!(folds("html", "<ul>\n  <li>\n    a\n  </li>\n</ul>\n"), [(0, 3), (1, 2)]);
    }

    #[test]
    fn brackets_fold_and_what_goes_on_behind_them_stays() {
        assert_eq!(folds("json", "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": \"[\"\n}\n"), [(0, 6), (1, 4)]);
        let text = "\
fn a() {
    if b {
        c();
    } else {
        d();
    }
    let e = [
        1,
    ]; // {
    f(|| {
        g();
    });
}
";
        assert_eq!(folds("rust", text), [(0, 12), (1, 2), (3, 5), (6, 8), (9, 11)]);
        // Nothing is left of the first one but its line.
        assert_eq!(folds("rust", "if a {\n} else {\n}\n"), [(1, 2)]);
    }

    #[test]
    fn markdown_folds_by_headings_lists_and_code_blocks() {
        let text = "\
# One

text

## Two
- a
  more
  - b
    c
- d

```sh
# no heading
- no item
```

# Three
1. e
   f
";
        assert_eq!(folds("markdown", text), [(0, 14), (4, 14), (5, 8), (7, 8), (11, 14), (16, 18), (17, 18)]);
        // A longer row of signs ends with one as long, and what never ends holds the rest.
        assert_eq!(folds("markdown", "````\n```\na\n```\n````\n~~~\n# b\n"), [(0, 4)]);
    }

    #[test]
    fn tables_end_at_the_next_one() {
        let text = "\
# about it
a = 1

[one]
b = [
    [1, 2],
]
# c = 3

# about two
[one.two]
d = 1

[[three]]
";
        assert_eq!(folds("toml", text), [(3, 7), (4, 6), (10, 11)]);
        assert_eq!(folds("ini", "[a]\nb=1\n[c]\nd=1\n"), [(0, 1), (2, 3)]);
    }

    #[test]
    fn a_patch_folds_by_file_and_by_place() {
        let text = "\
diff --git a/x b/x
--- a/x
+++ b/x
@@ -1 +1 @@
-a {
+b
@@ -9 +9 @@
-c
diff --git a/y b/y
new file mode 100644
";
        assert_eq!(folds("diff", text), [(0, 7), (3, 5), (6, 7), (8, 9)]);
    }

    #[test]
    fn regions_fold_in_the_signs_of_every_language() {
        for (id, begin, end) in [
            ("rust", "// region: One", "// endregion"),
            ("csharp", "#region One", "#endregion"),
            ("cpp", "#pragma region One", "#pragma endregion"),
            ("typescript", "//#region One", "//#endregion"),
            ("css", "/* #region One */", "/* #endregion */"),
            ("python", "# region One", "# endregion"),
            ("lua", "--#region One", "--#endregion"),
            ("html", "<!-- #region One -->", "<!-- #endregion -->"),
            ("markdown", "<!-- #region One -->", "<!-- #endregion -->"),
        ] {
            assert_eq!(folds(id, &format!("{begin}\n{begin}\n\n{end}\n{end}\n")), [(0, 4), (1, 3)], "{id}");
            // One without the other is nothing.
            assert!(folds(id, &format!("{begin}\n\n")).is_empty(), "{id}");
            assert!(folds(id, &format!("{end}\n\n")).is_empty(), "{id}");
        }
        assert!(folds("rust", "// regional\n\n// endregion\n").is_empty());
        assert!(folds("rust", "a(\"\n// region\n\n// endregion\n\");\n").is_empty());
    }

    #[test]
    fn regions_and_comments_fold_on_their_own() {
        let mut editor = CodeEditor::new("// a\n// b\nfn c() {\n    // region\n    d();\n    // endregion\n}\n");
        editor.fold_kind(FoldKind::Region);
        assert_eq!(editor.folded_lines(), [3]);
        editor.fold_kind(FoldKind::Comment);
        assert_eq!(editor.folded_lines(), [0, 3]);
        editor.unfold_kind(FoldKind::Region);
        assert_eq!(editor.folded_lines(), [0]);
    }

    #[test]
    fn plain_text_folds_by_how_far_in_a_line_begins() {
        assert_eq!(folds("plaintext", "one\n\ttwo\n\n\tthree\nfour\n"), [(0, 3)]);
    }
}
