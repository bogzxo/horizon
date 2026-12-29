//! TextMate grammars, as `.tmLanguage.json` files, and the line cached highlighter built on them.
//!
//! The grammar model here is what the files say. Turning it into colours is `tm_engine` (the tokenizer, a port of
//! `vscode-textmate`) over `textmate_regex` (an Oniguruma compatible regex engine). The highlighter keeps what a line was
//! read as and the state it left off in, so an edit reads again only as far as the state differs from what it was.

use std::collections::HashMap;
use std::sync::Arc;

use crate::behind::Behind;
use crate::json::{JsonValue, get_field, get_flag, get_string, parse_json_value};
use crate::scopes::SyntaxScopes;
use crate::tm_engine::{
    Engine, Frame, GrammarSource, SingleSource, describe_frames, frames_equal, frames_same,
};
use crate::{
    Language, LineState, SemanticIndex, SemanticOverlay, SyntaxKind, SyntaxSpan, TextEdit, hidl_lex,
};

/// Maximum single line length tokenized in one pass before chunking (`TextMateHighlighter.LONG_LINE`).
pub const LONG_LINE_BYTES: usize = 8 * 1024;
/// Chunk width for long lines (`TextMateHighlighter.PIECE`).
pub const LONG_LINE_PIECE_BYTES: usize = 2048;

/// Built-in Horizon TextMate grammar asset for D (`Horizon.UI/Scripting/Grammars/d.tmLanguage.json`).
pub const D_TMLANGUAGE_JSON: &str =
    include_str!("../../../../Horizon.UI/Scripting/Grammars/d.tmLanguage.json");

/// Built-in Horizon TextMate grammar asset for TOML (`Horizon.UI/Scripting/Grammars/toml.tmLanguage.json`).
pub const TOML_TMLANGUAGE_JSON: &str =
    include_str!("../../../../Horizon.UI/Scripting/Grammars/toml.tmLanguage.json");

/// Built-in Horizon TextMate grammar asset for HIDL (`Horizon.HIDL/editors/vscode/syntaxes/hidl.tmLanguage.json`).
pub const HIDL_TMLANGUAGE_JSON: &str =
    include_str!("../../../../Horizon.HIDL/editors/vscode/syntaxes/hidl.tmLanguage.json");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarError {
    pub message: String,
}

impl std::fmt::Display for GrammarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GrammarError {}

/// Records a pattern that the regex engine refuses to compile, so the rule it belongs to never matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedPattern {
    pub rule_scope: Option<String>,
    pub pattern: String,
    pub reason: String,
}

/// Capture mapping entry inside `captures`, `beginCaptures`, `endCaptures` or `whileCaptures`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureRule {
    pub index: usize,
    pub scope: Option<String>,
    pub content_scope: Option<String>,
    pub patterns: Vec<GrammarRule>,
}

/// Parsed metadata and repository rules from a VS Code / TextMate `.tmLanguage.json` asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMateGrammar {
    pub name: String,
    pub scope_name: String,
    pub file_types: Vec<String>,
    pub patterns: Vec<GrammarRule>,
    pub repository: HashMap<String, Vec<GrammarRule>>,
    /// The `injections` of the grammar: a scope selector and the rule it puts in where the selector matches.
    pub injections: Vec<(String, GrammarRule)>,
    /// The selector of a grammar that is injected into others (the grammars that name this one in `injectTo`).
    pub injection_selector: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrammarRule {
    pub scope: Option<String>,
    pub content_scope: Option<String>,
    pub match_pattern: Option<String>,
    pub begin_pattern: Option<String>,
    pub end_pattern: Option<String>,
    pub while_pattern: Option<String>,
    pub include: Option<String>,
    pub captures: Vec<(usize, String)>,
    pub capture_rules: Vec<CaptureRule>,
    pub begin_captures: Vec<CaptureRule>,
    pub end_captures: Vec<CaptureRule>,
    pub while_captures: Vec<CaptureRule>,
    pub apply_end_pattern_last: bool,
    pub patterns: Vec<GrammarRule>,
    /// A repository that only this rule and the rules inside it can include from.
    pub repository: HashMap<String, Vec<GrammarRule>>,
    /// The `disabled` flag, which `vscode-textmate` does not read either.
    pub disabled: bool,
}

/// Multiline rule stack carried between lines for incremental TextMate highlighting.
///
/// Two states are equal when the same rules are open with the same `end` or `while` pattern and the innermost one gives
/// tokens the same scopes, which is what `vscode-textmate` calls the same state, and the brackets are as deep.
#[derive(Clone, Debug, Default)]
pub struct RuleStackState {
    /// The scopes tokens get at the end of the line.
    pub scopes: Vec<String>,
    /// The `end` (or `while`) pattern of the innermost open rule, with its back references filled in.
    pub active_end: Option<String>,
    /// The scope the innermost open rule names.
    pub active_end_scope: Option<String>,
    pub bracket_depth: i32,
    open: OpenRules,
}

/// The part of a [`RuleStackState`] that reading goes on from, small enough to keep for every line. The names a
/// state shows are worked out from it when a caller asks for one.
#[derive(Clone, Debug, Default)]
pub(crate) struct OpenRules {
    /// `None` when only the root is open.
    pub(crate) frames: Option<Arc<Box<[Frame]>>>,
    pub(crate) hidl: Option<Box<LineState>>,
    pub(crate) bracket_depth: i32,
    pub(crate) past_doc_start: bool,
}

impl OpenRules {
    pub(crate) fn frames(&self) -> &[Frame] {
        self.frames.as_ref().map_or(&[], |frames| frames)
    }
}

impl PartialEq for OpenRules {
    fn eq(&self, other: &Self) -> bool {
        self.bracket_depth == other.bracket_depth
            && self.past_doc_start == other.past_doc_start
            && self.hidl == other.hidl
            && frames_equal(self.frames(), other.frames())
    }
}

impl RuleStackState {
    #[must_use]
    pub fn root(scope_name: impl Into<String>) -> Self {
        Self {
            scopes: vec![scope_name.into()],
            active_end: None,
            active_end_scope: None,
            bracket_depth: 0,
            open: OpenRules::default(),
        }
    }

    /// What reading goes on from. The depth is a field callers can set.
    fn open_rules(&self) -> OpenRules {
        OpenRules {
            bracket_depth: self.bracket_depth,
            ..self.open.clone()
        }
    }

    /// Whether any rule is open, a block comment or a string that goes on onto the next line.
    #[must_use]
    pub fn is_inside_rule(&self) -> bool {
        !self.open.frames().is_empty()
            || self.open.hidl.as_ref().is_some_and(|state| !state.is_plain())
    }
}

impl PartialEq for RuleStackState {
    fn eq(&self, other: &Self) -> bool {
        self.open_rules() == other.open_rules()
    }
}

impl Eq for RuleStackState {}

impl TextMateGrammar {
    /// Parses a `.tmLanguage.json` asset string without external JSON crate dependencies.
    pub fn from_json(json: &str) -> Result<Self, GrammarError> {
        let root = parse_json_value(json)?;
        let JsonValue::Object(obj) = root else {
            return Err(GrammarError {
                message: "tmLanguage root must be a JSON object".into(),
            });
        };

        let name = get_string(&obj, "name").unwrap_or_default();
        let scope_name = get_string(&obj, "scopeName").ok_or_else(|| GrammarError {
            message: "tmLanguage missing scopeName".into(),
        })?;

        let file_types = get_field(&obj, "fileTypes")
            .map(JsonValue::strings)
            .unwrap_or_default();

        let patterns = get_field(&obj, "patterns")
            .map(parse_rule_list)
            .unwrap_or_default();

        let repository = parse_repository(&obj);

        let mut injections = Vec::new();
        if let Some(JsonValue::Object(map)) = get_field(&obj, "injections") {
            for (selector, v) in map {
                if let JsonValue::Object(rule) = v {
                    injections.push((selector.clone(), parse_single_rule(rule)));
                }
            }
        }

        Ok(Self {
            name,
            scope_name,
            file_types,
            patterns,
            repository,
            injections,
            injection_selector: get_string(&obj, "injectionSelector"),
        })
    }

    /// Collects all unique scope names referenced by this grammar (helpful for theme diagnostics).
    #[must_use]
    pub fn all_scopes(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.push(self.scope_name.clone());
        for r in &self.patterns {
            collect_scopes(r, &mut out);
        }
        for rules in self.repository.values() {
            for r in rules {
                collect_scopes(r, &mut out);
            }
        }
        for (_, r) in &self.injections {
            collect_scopes(r, &mut out);
        }
        out.sort();
        out.dedup();
        out
    }

    /// Resolves a scope name using [`SyntaxScopes`] against this grammar's root scope.
    #[must_use]
    pub fn kind_for_token_scope(&self, scope: &str) -> SyntaxKind {
        SyntaxScopes::kind_of(&[self.scope_name.as_str(), scope])
    }

    /// Resolves a full TextMate scope stack using [`SyntaxScopes`].
    #[must_use]
    pub fn kind_for_scopes(&self, scopes: &[&str]) -> SyntaxKind {
        SyntaxScopes::kind_of(scopes)
    }
}

/// What reading a line gave.
#[derive(Clone, Debug)]
pub struct LineTokens {
    pub spans: Vec<SyntaxSpan>,
    /// The state the next line starts in.
    pub state: RuleStackState,
    /// Whether the line ran out of its step budget, which leaves the rest of it as the scope it had reached.
    pub truncated: bool,
}

/// What reading a line gave, as the highlighter keeps it.
struct LineRead {
    spans: Vec<SyntaxSpan>,
    open: OpenRules,
    truncated: bool,
}

/// How many of the last open rules a line's are compared with, to keep equal ones once.
const RECENT_RULES: usize = 8;

/// Line-cached incremental TextMate highlighter with shared untouched line spans (`Arc<[SyntaxSpan]>`).
#[derive(Clone, Debug)]
pub struct TextMateHighlighter {
    grammar: Arc<TextMateGrammar>,
    engine: Arc<Engine>,
    /// The text the cache was read from, which [`Self::read_incremental`] finds the changed lines with. Empty
    /// after a window was read: the callers of that say what they changed.
    cached_lines: Vec<String>,
    cached_spans: Vec<Arc<[SyntaxSpan]>>,
    cached_states: Vec<OpenRules>,
    recent_rules: Vec<Arc<Box<[Frame]>>>,
    no_spans: Arc<[SyntaxSpan]>,
    cached_cut: Vec<bool>,
    lexed_through: usize,
    truncated_count: usize,
    cached_version: Option<u64>,
    first_dirty_line: usize,
    last_lexed_lines: usize,
    /// Where lines still have the colours of before an edit, see [`Self::read_behind`].
    behind: Behind,
    builtin_hidl: bool,
    /// The code blocks of HIDL in a Markdown text are read by the lexer of HIDL, which the grammar of Markdown doesn't know.
    fenced_hidl: bool,
}

/// Lines of a text on their way to another thread, see [`TextMateHighlighter::next_part`].
#[derive(Debug)]
pub struct UnreadPart {
    start: usize,
    lines: Vec<String>,
    reader: TextMateHighlighter,
}

impl UnreadPart {
    /// Reads the lines, which is the slow part of it.
    #[must_use]
    pub fn read(mut self) -> ReadPart {
        self.reader.ensure_through(&self.lines, self.lines.len());
        ReadPart {
            start: self.start,
            reader: self.reader,
        }
    }
}

/// Lines that were read on another thread, for [`TextMateHighlighter::take_part`].
#[derive(Debug)]
pub struct ReadPart {
    start: usize,
    reader: TextMateHighlighter,
}

impl TextMateHighlighter {
    /// A highlighter for one grammar that stands alone: includes of other grammars resolve to nothing.
    #[must_use]
    pub fn new(grammar: TextMateGrammar) -> Self {
        let grammar = Arc::new(grammar);
        let engine = Engine::build(&grammar, &SingleSource(Arc::clone(&grammar)));
        Self::from_engine(Arc::new(engine))
    }

    /// A highlighter for the root grammar of an engine a registry compiled, includes and injections resolved.
    pub(crate) fn from_engine(engine: Arc<Engine>) -> Self {
        Self {
            grammar: Arc::clone(engine.root_grammar()),
            engine,
            cached_lines: Vec::new(),
            cached_spans: Vec::new(),
            cached_states: Vec::new(),
            recent_rules: Vec::new(),
            no_spans: Arc::from([]),
            cached_cut: Vec::new(),
            lexed_through: 0,
            truncated_count: 0,
            cached_version: None,
            first_dirty_line: 0,
            last_lexed_lines: 0,
            behind: Behind::default(),
            builtin_hidl: false,
            fenced_hidl: false,
        }
    }

    pub(crate) fn with_builtin_hidl(mut self, enabled: bool) -> Self {
        self.builtin_hidl = enabled;
        self
    }

    pub(crate) fn with_fenced_hidl(mut self, enabled: bool) -> Self {
        self.fenced_hidl = enabled;
        self
    }

    /// Builds the engine of `scope` out of a source of grammars.
    pub(crate) fn build_engine(scope: &str, source: &dyn GrammarSource) -> Option<Engine> {
        let grammar = source.grammar(scope)?;
        Some(Engine::build(&grammar, source))
    }

    pub fn from_json(json: &str) -> Result<Self, GrammarError> {
        Ok(Self::new(TextMateGrammar::from_json(json)?))
    }

    #[must_use]
    pub fn grammar(&self) -> &TextMateGrammar {
        &self.grammar
    }

    #[must_use]
    pub fn scope_name(&self) -> &str {
        &self.grammar.scope_name
    }

    #[must_use]
    pub const fn last_lexed_line_count(&self) -> usize {
        self.last_lexed_lines
    }

    /// The patterns of this grammar that the regex engine has refused so far. A pattern is compiled the first time it
    /// is searched for, so this grows as text that reaches it is read; [`Self::check_patterns`] asks for all of them.
    #[must_use]
    pub fn unsupported_patterns(&self) -> Vec<UnsupportedPattern> {
        self.engine.unsupported()
    }

    /// Compiles every pattern of the grammar and returns the ones the regex engine refuses.
    #[must_use]
    pub fn check_patterns(&self) -> Vec<UnsupportedPattern> {
        self.engine.check_all()
    }

    /// How many patterns the grammar has in all.
    #[must_use]
    pub fn pattern_count(&self) -> usize {
        self.engine.pattern_count()
    }

    /// The lines of the last read that ran out of their step budget and were left unfinished.
    #[must_use]
    pub fn truncated_lines(&self) -> Vec<usize> {
        if self.truncated_count == 0 {
            return Vec::new();
        }
        self.cached_cut
            .iter()
            .enumerate()
            .filter(|(_, c)| **c)
            .map(|(i, _)| i)
            .collect()
    }

    #[must_use]
    pub const fn has_truncated_lines(&self) -> bool {
        self.truncated_count > 0
    }

    /// Zero-copy view of cached spans for one line.
    #[must_use]
    pub fn span_at(&self, line: usize) -> &[SyntaxSpan] {
        self.cached_spans.get(line).map_or(&[], Arc::as_ref)
    }

    /// How many leading lines have been tokenized so far.
    #[must_use]
    pub const fn lexed_line_count(&self) -> usize {
        self.lexed_through
    }

    /// Tokenizes only `0..window_end` immediately so large files open in sub-millisecond time.
    /// Remaining lines return empty spans from [`Self::span_at`] until [`Self::ensure_through`]
    /// advances into them (zero 100k-element allocation on open!).
    pub fn read_window<S: AsRef<str>>(
        &mut self,
        lines: &[S],
        version: u64,
        window_end: usize,
    ) -> &[Arc<[SyntaxSpan]>] {
        let count = lines.len().max(1);
        let limit = window_end.min(count);
        let mut spans = Vec::with_capacity(limit);
        let mut cuts = Vec::with_capacity(limit);
        let mut states = Vec::with_capacity(limit + 1);
        let mut state = OpenRules::default();
        states.push(state.clone());
        let mut truncated_count = 0usize;
        for i in 0..limit {
            let line = lines.get(i).map_or("", AsRef::as_ref);
            let read = self.read_line(line, &state);
            spans.push(self.keep_spans(read.spans));
            cuts.push(read.truncated);
            if read.truncated {
                truncated_count += 1;
            }
            state = self.keep_rules(read.open);
            states.push(state.clone());
        }
        if self.builtin_hidl && limit > 0 {
            hidl_lex::overlay(lines, 0, limit, &mut spans);
        } else if self.fenced_hidl {
            name_fenced(lines, &states, 0..limit, &mut spans);
        }
        self.behind.clear();
        self.cached_lines = Vec::new();
        self.cached_spans = spans;
        self.cached_cut = cuts;
        self.cached_states = states;
        self.lexed_through = limit;
        self.truncated_count = truncated_count;
        self.cached_version = Some(version);
        self.first_dirty_line = usize::MAX;
        self.last_lexed_lines = limit;
        &self.cached_spans
    }

    /// A highlighter of the same grammar for the lines from `line` on, which it counts from zero. It goes on
    /// with the rules that are open there when this one has read that far, and begins outside of all rules
    /// when it hasn't.
    #[must_use]
    pub fn from_line(&self, line: usize) -> Self {
        let mut part =
            Self::from_engine(Arc::clone(&self.engine))
                .with_builtin_hidl(self.builtin_hidl)
                .with_fenced_hidl(self.fenced_hidl);
        let open = (line <= self.lexed_through).then(|| self.cached_states.get(line).cloned());
        part.cached_states.push(open.flatten().unwrap_or_default());
        part.cached_version = self.cached_version;
        part.first_dirty_line = usize::MAX;
        part
    }

    /// The next `count` lines nobody has read yet, to be read on another thread. `None` when everything is
    /// read, and for a grammar whose lines aren't read one after the other.
    #[must_use]
    pub fn next_part<S: AsRef<str>>(&self, lines: &[S], count: usize) -> Option<UnreadPart> {
        let start = self.lexed_through;
        if self.builtin_hidl
            || !self.cached_lines.is_empty()
            || self.cached_spans.len() != start
            || self.cached_states.len() != start + 1
            // The names in a block of HIDL are read with the lines above them.
            || self.cached_states[start].hidl.is_some()
        {
            return None;
        }
        let lines = lines.get(start..)?;
        let lines = &lines[..count.min(lines.len())];
        (!lines.is_empty()).then(|| UnreadPart {
            start,
            lines: lines.iter().map(|line| line.as_ref().to_owned()).collect(),
            reader: self.from_line(start),
        })
    }

    /// Adds the lines of a part and returns which they are. `None` when the text was edited or read on since the
    /// part was taken, which then says nothing about it anymore.
    pub fn take_part(&mut self, part: ReadPart) -> Option<std::ops::Range<usize>> {
        let ReadPart { start, mut reader } = part;
        if self.lexed_through != start
            || self.cached_version != reader.cached_version
            || self.cached_states.len() != start + 1
            || self.cached_states[start] != reader.cached_states[0]
        {
            return None;
        }
        self.cached_spans.append(&mut reader.cached_spans);
        self.cached_cut.append(&mut reader.cached_cut);
        self.cached_states.extend(reader.cached_states.drain(1..));
        self.truncated_count += reader.truncated_count;
        self.lexed_through += reader.lexed_through;
        self.last_lexed_lines = reader.lexed_through;
        Some(start..self.lexed_through)
    }

    /// Advances incremental tokenization through `target_end` without re-lexing earlier lines.
    pub fn ensure_through<S: AsRef<str>>(&mut self, lines: &[S], target_end: usize) -> usize {
        let count = lines.len().max(1);
        let target = target_end.min(count);
        if self.cached_spans.len() != self.lexed_through || self.cached_states.is_empty() {
            self.read_window(lines, self.cached_version.unwrap_or(1), target);
            return self.last_lexed_lines;
        }
        if target <= self.lexed_through {
            return 0;
        }
        let start = self.lexed_through;
        let extra = target - start;
        let mut state = self.cached_states[start].clone();
        let keep_lines = !self.cached_lines.is_empty();
        self.cached_spans.reserve(extra);
        self.cached_cut.reserve(extra);
        self.cached_states.reserve(extra);
        let mut lexed = 0usize;
        for i in start..target {
            let line = lines.get(i).map_or("", AsRef::as_ref);
            let read = self.read_line(line, &state);
            if keep_lines {
                self.cached_lines.push(line.to_owned());
            }
            let spans = self.keep_spans(read.spans);
            self.cached_spans.push(spans);
            self.cached_cut.push(read.truncated);
            if read.truncated {
                self.truncated_count += 1;
            }
            state = self.keep_rules(read.open);
            self.cached_states.push(state.clone());
            lexed += 1;
        }
        if lexed > 0 {
            self.name_hidl(lines, start..target, target);
        }
        self.lexed_through = target;
        self.last_lexed_lines = lexed;
        lexed
    }

    /// Updates the cache in place for `edit` in `O(lines re-lexed)` time with zero full-file
    /// cloning. Stops as soon as the end-of-line lexer state matches the cached next line.
    ///
    /// An edit that opens a comment changes every line below it. Those from `enough` on keep the colours they had, and
    /// [`Self::read_behind`] reads them.
    pub fn read_edit_fast<S: AsRef<str>>(
        &mut self,
        lines: &[S],
        version: u64,
        edit: TextEdit,
        enough: usize,
    ) -> usize {
        let new_count = lines.len().max(1);
        if self.cached_states.len() != self.lexed_through + 1
            || !(self.cached_lines.is_empty() || self.cached_lines.len() == self.lexed_through)
            || self.cached_spans.len() != self.lexed_through
            || self.cached_cut.len() != self.lexed_through
        {
            self.read_window(lines, version, self.lexed_through.max(new_count.min(280)));
            return self.last_lexed_lines;
        }

        let keep_lines = !self.cached_lines.is_empty();
        let start = edit.start_line.min(new_count - 1);
        // Fast path: edit strictly beyond the lexed window needs zero work.
        if start >= self.lexed_through {
            self.cached_version = Some(version);
            self.first_dirty_line = usize::MAX;
            self.last_lexed_lines = 0;
            return 0;
        }

        let old_lexed = self.lexed_through;
        let old_end = edit.old_end_line.min(old_lexed.saturating_sub(1));
        let new_end = edit.new_end_line.min(new_count - 1);
        let old_range_end = (old_end + 1).min(old_lexed);
        let new_range_end = (new_end + 1).min(new_count);
        let removed_len = old_range_end.saturating_sub(start);
        let added_len = new_range_end.saturating_sub(start);
        let line_delta = added_len as isize - removed_len as isize;

        if line_delta != 0 {
            if edit.old_end_line < old_lexed {
                for &c in &self.cached_cut[start..old_range_end] {
                    if c {
                        self.truncated_count = self.truncated_count.saturating_sub(1);
                    }
                }
                let empty = Arc::clone(&self.no_spans);
                let root = OpenRules::default();
                self.cached_spans
                    .splice(start..old_range_end, std::iter::repeat_n(empty, added_len));
                self.cached_cut
                    .splice(start..old_range_end, std::iter::repeat_n(false, added_len));
                if keep_lines {
                    self.cached_lines
                        .splice(start..old_range_end, std::iter::repeat_n(String::new(), added_len));
                }
                self.cached_states.splice(
                    (start + 1)..(old_range_end + 1),
                    std::iter::repeat_n(root, added_len),
                );
                self.lexed_through = (old_lexed as isize + line_delta) as usize;
                self.behind.follow(start, old_range_end, new_range_end);
            } else {
                // Edit crosses the lexed frontier: keep only the untouched prefix.
                for &c in &self.cached_cut[start..old_lexed] {
                    if c {
                        self.truncated_count = self.truncated_count.saturating_sub(1);
                    }
                }
                self.cached_spans.truncate(start);
                self.cached_cut.truncate(start);
                self.cached_lines.truncate(start);
                self.cached_states.truncate(start + 1);
                self.lexed_through = start;
                self.behind.follow(start, usize::MAX, start);
            }
        }

        let lex_limit = self.lexed_through.max(new_range_end).min(new_count);
        if lex_limit > self.lexed_through {
            let need = lex_limit - self.lexed_through;
            let empty = Arc::clone(&self.no_spans);
            let root = OpenRules::default();
            self.cached_spans.resize(lex_limit, empty);
            self.cached_cut.resize(lex_limit, false);
            if keep_lines {
                self.cached_lines.resize(lex_limit, String::new());
            }
            self.cached_states
                .resize(self.cached_states.len() + need, root);
            self.lexed_through = lex_limit;
        }

        let lexed = self.read_down(lines, start, new_end, enough);
        self.cached_version = Some(version);
        self.first_dirty_line = usize::MAX;
        self.last_lexed_lines = lexed;
        lexed
    }

    /// The first line that still has the colours of before an edit.
    #[must_use]
    pub fn first_behind(&self) -> Option<usize> {
        self.behind.first()
    }

    /// Reads up to `most` of the lines that [`Self::read_edit_fast`] left as they were and returns which ones. `None` when every
    /// line is up to date.
    pub fn read_behind<S: AsRef<str>>(&mut self, lines: &[S], most: usize) -> Option<std::ops::Range<usize>> {
        let start = self.behind.first()?;
        let read = self.read_down(lines, start, start, start.saturating_add(most));
        self.last_lexed_lines = read;
        Some(start..start + read)
    }

    /// Reads the lines from `start` on until one ends in the state it ended in before, though not before `through` is read.
    /// Where it has to stop at `enough` the reading goes on later.
    fn read_down<S: AsRef<str>>(&mut self, lines: &[S], start: usize, through: usize, enough: usize) -> usize {
        let keep_lines = !self.cached_lines.is_empty();
        let mut state = self.cached_states[start].clone();
        let mut settled = false;
        let mut i = start;
        while i < self.lexed_through && !settled && (i <= through || i < enough) {
            let line = lines.get(i).map_or("", AsRef::as_ref);
            let read = self.read_line(line, &state);
            if keep_lines {
                self.cached_lines[i].clear();
                self.cached_lines[i].push_str(line);
            }
            self.cached_spans[i] = self.keep_spans(read.spans);
            let old_cut = self.cached_cut[i];
            if read.truncated != old_cut {
                self.cached_cut[i] = read.truncated;
                if read.truncated {
                    self.truncated_count += 1;
                } else {
                    self.truncated_count = self.truncated_count.saturating_sub(1);
                }
            }
            let next_state = self.keep_rules(read.open);
            settled = i >= through && self.cached_states.get(i + 1).is_some_and(|s| *s == next_state);
            self.cached_states[i + 1] = next_state.clone();
            state = next_state;
            i += 1;
        }
        self.behind.was_read(start..i, !settled && i < self.lexed_through);
        self.name_hidl(lines, start..i, self.lexed_through.min(lines.len().max(1)));
        i - start
    }

    /// Says what the names in these lines of HIDL are, of the first `upto` lines that have colours.
    fn name_hidl<S: AsRef<str>>(&mut self, lines: &[S], read: std::ops::Range<usize>, upto: usize) {
        let lines = &lines[..upto.min(lines.len())];
        if self.fenced_hidl {
            name_fenced(lines, &self.cached_states, read.clone(), &mut self.cached_spans);
        }
        if !self.builtin_hidl {
            return;
        }
        let plain = LineState::default();
        let states = &self.cached_states;
        let state = |line: usize| states.get(line).map(|open| open.hidl.as_deref().unwrap_or(&plain));
        // The middle of a comment has no names, and to say so nobody has to go back to where it begins.
        let is_named = |line: &usize| {
            state(*line).is_none_or(LineState::is_plain)
                || self.cached_spans[*line].iter().any(|span| span.kind != SyntaxKind::Comment)
        };
        let Some(first) = read.clone().find(is_named) else {
            return;
        };
        let (from, to) = hidl_lex::window(lines, state, first, read.end);
        hidl_lex::overlay(lines, from, to, &mut self.cached_spans);
    }

    pub fn mark_dirty(&mut self, line: usize) {
        self.first_dirty_line = self.first_dirty_line.min(line);
    }

    /// Tokenizes a full source string, replacing the line cache.
    pub fn read(&mut self, source: &str) -> &[Arc<[SyntaxSpan]>] {
        let lines: Vec<&str> = source
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        self.read_lines(&lines)
    }

    /// Tokenizes pre-split lines from scratch, replacing the line cache.
    pub fn read_lines(&mut self, lines: &[&str]) -> &[Arc<[SyntaxSpan]>] {
        self.cached_lines.clear();
        self.cached_spans.clear();
        self.cached_states.clear();
        self.cached_cut.clear();
        self.cached_version = None;
        self.first_dirty_line = 0;
        let next_ver = 1;
        self.read_incremental(lines, next_ver, 0)
    }

    /// Incrementally highlights edited document lines using a line-range [`TextEdit`].
    pub fn read_with_edit(
        &mut self,
        lines: &[&str],
        version: u64,
        edit: TextEdit,
    ) -> &[Arc<[SyntaxSpan]>] {
        self.read_incremental(lines, version, edit.start_line)
    }

    /// Incrementally highlights `lines`, sharing untouched prefix/suffix `Arc<[SyntaxSpan]>`
    /// slices and stopping once rule stack + bracket depth converge.
    pub fn read_incremental(
        &mut self,
        lines: &[&str],
        version: u64,
        dirty_hint: usize,
    ) -> &[Arc<[SyntaxSpan]>] {
        let count = lines.len().max(1);
        let normalized_len = count;
        if self.cached_version == Some(version)
            && self.first_dirty_line == usize::MAX
            && self.cached_spans.len() == normalized_len
        {
            self.last_lexed_lines = 0;
            return &self.cached_spans;
        }

        let prev_len = self.cached_lines.len();
        if prev_len == 0
            || self.cached_spans.len() != prev_len
            || self.behind.first().is_some()
            || self.cached_states.len() != prev_len + 1
            || self.cached_cut.len() != prev_len
        {
            let mut spans = Vec::with_capacity(count);
            let mut cuts = Vec::with_capacity(count);
            let mut states = Vec::with_capacity(count + 1);
            let mut state = OpenRules::default();
            states.push(state.clone());
            let mut stored_lines = Vec::with_capacity(count);
            for i in 0..count {
                let line = lines.get(i).copied().unwrap_or("");
                let read = self.read_line(line, &state);
                stored_lines.push(line.to_owned());
                spans.push(self.keep_spans(read.spans));
                cuts.push(read.truncated);
                state = self.keep_rules(read.open);
                states.push(state.clone());
            }
            if self.builtin_hidl {
                hidl_lex::overlay(lines, 0, count, &mut spans);
            } else if self.fenced_hidl {
                name_fenced(lines, &states, 0..count, &mut spans);
            }
            self.behind.clear();
            self.cached_lines = stored_lines;
            self.cached_spans = spans;
            self.cached_states = states;
            self.cached_cut = cuts;
            self.lexed_through = count;
            self.truncated_count = self.cached_cut.iter().filter(|c| **c).count();
            self.cached_version = Some(version);
            self.first_dirty_line = usize::MAX;
            self.last_lexed_lines = count;
            return &self.cached_spans;
        }

        let limit = count.min(prev_len);
        let mut first = self.first_dirty_line.min(dirty_hint).min(limit);
        for i in 0..first {
            let line = lines.get(i).copied().unwrap_or("");
            if self.cached_lines[i] != line {
                first = i;
                break;
            }
        }
        while first < limit && self.cached_lines[first] == lines.get(first).copied().unwrap_or("") {
            first += 1;
        }

        let mut same_tail = 0usize;
        while same_tail < limit - first
            && self.cached_lines[prev_len - 1 - same_tail]
                == lines.get(count - 1 - same_tail).copied().unwrap_or("")
        {
            same_tail += 1;
        }
        let same_from = count - same_tail;
        let line_delta = count as isize - prev_len as isize;

        let mut new_spans: Vec<Arc<[SyntaxSpan]>> = Vec::with_capacity(count);
        let mut new_cuts: Vec<bool> = Vec::with_capacity(count);
        let mut new_states: Vec<OpenRules> = Vec::with_capacity(count + 1);

        let keep_prefix = first.min(count);
        for i in 0..keep_prefix {
            new_spans.push(Arc::clone(&self.cached_spans[i]));
            new_cuts.push(self.cached_cut[i]);
            new_states.push(self.cached_states[i].clone());
        }
        let mut state = self
            .cached_states
            .get(keep_prefix)
            .cloned()
            .unwrap_or_default();
        new_states.push(state.clone());

        let mut lexed = 0usize;
        let mut i = keep_prefix;
        while i < count {
            if i >= same_from {
                let old_i = (i as isize - line_delta) as usize;
                if old_i < self.cached_states.len() && self.cached_states[old_i] == state {
                    for j in i..count {
                        let old_j = (j as isize - line_delta) as usize;
                        new_spans.push(Arc::clone(&self.cached_spans[old_j]));
                        new_cuts.push(self.cached_cut[old_j]);
                        new_states.push(self.cached_states[old_j + 1].clone());
                    }
                    break;
                }
            }

            let line = lines.get(i).copied().unwrap_or("");
            let read = self.read_line(line, &state);
            lexed += 1;
            new_spans.push(self.keep_spans(read.spans));
            new_cuts.push(read.truncated);
            let next_state = self.keep_rules(read.open);
            new_states.push(next_state.clone());

            if i + 1 >= same_from {
                let old_next = (i as isize + 1 - line_delta) as usize;
                if old_next < self.cached_states.len() && self.cached_states[old_next] == next_state
                {
                    for j in (i + 1)..count {
                        let old_j = (j as isize - line_delta) as usize;
                        new_spans.push(Arc::clone(&self.cached_spans[old_j]));
                        new_cuts.push(self.cached_cut[old_j]);
                        new_states.push(self.cached_states[old_j + 1].clone());
                    }
                    break;
                }
            }
            state = next_state;
            i += 1;
        }

        if self.builtin_hidl && (lexed > 0 || prev_len != count) {
            let plain = LineState::default();
            let state = |line: usize| new_states.get(line).map(|open| open.hidl.as_deref().unwrap_or(&plain));
            let (from, to) = hidl_lex::window(lines, state, keep_prefix, keep_prefix + lexed);
            hidl_lex::overlay(lines, from, to, &mut new_spans);
        } else if self.fenced_hidl {
            name_fenced(lines, &new_states, keep_prefix..keep_prefix + lexed, &mut new_spans);
        }
        self.cached_lines = (0..count)
            .map(|idx| lines.get(idx).copied().unwrap_or("").to_owned())
            .collect();
        self.cached_spans = new_spans;
        self.cached_cut = new_cuts;
        self.cached_states = new_states;
        self.lexed_through = count;
        self.truncated_count = self.cached_cut.iter().filter(|c| **c).count();
        self.cached_version = Some(version);
        self.first_dirty_line = usize::MAX;
        self.last_lexed_lines = lexed;
        &self.cached_spans
    }

    /// Spans as they are cached. The many lines without any share one empty list.
    fn keep_spans(&self, spans: Vec<SyntaxSpan>) -> Arc<[SyntaxSpan]> {
        if spans.is_empty() {
            Arc::clone(&self.no_spans)
        } else {
            Arc::from(spans)
        }
    }

    /// `open` with the rules of a line read just before when they are the same, so a run of lines inside a block
    /// keeps one list and not one each.
    fn keep_rules(&mut self, mut open: OpenRules) -> OpenRules {
        if let Some(frames) = &mut open.frames {
            if let Some(at) = self
                .recent_rules
                .iter()
                .rposition(|kept| frames_same(kept, frames))
            {
                self.recent_rules[at..].rotate_left(1);
                *frames = Arc::clone(&self.recent_rules[self.recent_rules.len() - 1]);
            } else {
                if self.recent_rules.len() == RECENT_RULES {
                    self.recent_rules.remove(0);
                }
                self.recent_rules.push(Arc::clone(frames));
            }
        }
        open
    }

    /// Overlays [`SemanticIndex`] tokens onto TextMate grammar spans for `line` using
    /// [`SemanticOverlay`], preserving strings, comments, numbers, escapes, markup, and links.
    pub fn overlay_semantic(
        &self,
        line: usize,
        text: &str,
        grammar_spans: &[SyntaxSpan],
        semantic: &SemanticIndex,
        into: &mut Vec<SyntaxSpan>,
    ) -> bool {
        let over = semantic.line_spans(line, text);
        if over.is_empty() {
            return false;
        }
        SemanticOverlay::overlay(grammar_spans, over, into);
        true
    }

    /// Progressively tokenizes a potentially huge single line up to `goal_bytes` and `budget_bytes`,
    /// returning `(spans, state_at_read_to, bytes_consumed)`. Mirrors C# `TextMateHighlighter.ReadUpTo`.
    #[must_use]
    pub fn read_up_to(
        &self,
        line: &str,
        start: &RuleStackState,
        goal_bytes: usize,
        budget_bytes: usize,
    ) -> (Vec<SyntaxSpan>, RuleStackState, usize) {
        let target = line.len().min(goal_bytes).min(budget_bytes);
        if self.builtin_hidl {
            let mut end = line.floor_char_boundary(target);
            if end == 0 && target > 0 {
                end = line.chars().next().map_or(0, char::len_utf8);
            }
            let read = self.tokenize_line_checked(&line[..end], start);
            return (read.spans, read.state, end);
        }

        if target == 0 {
            return (Vec::new(), start.clone(), 0);
        }
        let mut state = start.open_rules();
        let mut spans = Vec::new();
        let mut offset = 0usize;

        while offset < target {
            let mut end = pick_chunk_end(line, offset).min(target);
            while end > offset && !line.is_char_boundary(end) {
                end -= 1;
            }
            if end <= offset {
                let Some(ch) = line[offset..].chars().next() else {
                    break;
                };
                end = offset + ch.len_utf8();
            }
            let (next, _) =
                self.engine
                    .tokenize_piece(&line[offset..end], &state, offset, &mut spans);
            state = next;
            offset = end;
        }
        (spans, self.describe(state), offset)
    }

    /// Tokenizes a single line using `start`, splitting lines larger than `LONG_LINE_BYTES`
    /// into boundary-aligned `LONG_LINE_PIECE_BYTES` chunks.
    #[must_use]
    pub fn tokenize_line(
        &self,
        line: &str,
        start: &RuleStackState,
    ) -> (Vec<SyntaxSpan>, RuleStackState) {
        let read = self.tokenize_line_checked(line, start);
        (read.spans, read.state)
    }

    /// [`Self::tokenize_line`] that also says whether the line ran out of its step budget.
    #[must_use]
    pub fn tokenize_line_checked(&self, line: &str, start: &RuleStackState) -> LineTokens {
        let read = self.read_line(line, &start.open_rules());
        let state = if self.builtin_hidl {
            RuleStackState {
                bracket_depth: read.open.bracket_depth,
                open: read.open,
                ..start.clone()
            }
        } else {
            self.describe(read.open)
        };
        LineTokens {
            spans: read.spans,
            state,
            truncated: read.truncated,
        }
    }

    fn describe(&self, open: OpenRules) -> RuleStackState {
        let (scopes, active_end, active_end_scope) =
            describe_frames(open.frames(), self.engine.root_scope());
        RuleStackState {
            scopes,
            active_end,
            active_end_scope,
            bracket_depth: open.bracket_depth,
            open,
        }
    }

    fn read_line(&self, line: &str, start: &OpenRules) -> LineRead {
        if self.builtin_hidl {
            let mut open = start.clone();
            let hidl = open.hidl.get_or_insert_default();
            let spans = hidl_lex::scan_line(line, hidl);
            open.bracket_depth = hidl.bracket_depth;
            return LineRead {
                spans,
                open,
                truncated: false,
            };
        }
        let read = self.read_with_grammar(line, start);
        if self.fenced_hidl { self.read_fenced(line, start, read) } else { read }
    }

    /// Goes on with a line of Markdown that the grammar has read: in a block of HIDL its lexer says what the line is. Where such a
    /// block begins and ends says the grammar.
    fn read_fenced(&self, line: &str, start: &OpenRules, mut read: LineRead) -> LineRead {
        let is_open = |open: &OpenRules| {
            let (scopes, ..) = describe_frames(open.frames(), self.engine.root_scope());
            scopes.iter().any(|scope| scope.starts_with("markup.fenced_code"))
        };
        if let Some(hidl) = &start.hidl {
            if is_open(&read.open) {
                let mut hidl = hidl.clone();
                read.spans = hidl_lex::scan_line(line, &mut hidl);
                read.open.hidl = Some(hidl);
            }
        } else if let Some((_, info)) = line.split_once("```").or_else(|| line.split_once("~~~"))
            && Language::from_fence_info(info.trim_start_matches(['`', '~'])) == Some(Language::Hidl)
            && !is_open(start)
            && is_open(&read.open)
        {
            read.open.hidl = Some(Box::default());
        }
        read
    }

    fn read_with_grammar(&self, line: &str, start: &OpenRules) -> LineRead {
        let mut spans = Vec::new();
        if line.len() <= LONG_LINE_BYTES {
            let (open, truncated) = self.engine.tokenize_piece(line, start, 0, &mut spans);
            return LineRead {
                spans,
                open,
                truncated,
            };
        }
        let mut open = start.clone();
        let mut truncated = false;
        let mut offset = 0usize;
        while offset < line.len() {
            let end = pick_chunk_end(line, offset);
            let (next, cut) =
                self.engine
                    .tokenize_piece(&line[offset..end], &open, offset, &mut spans);
            open = next;
            truncated |= cut;
            offset = end;
        }
        LineRead {
            spans,
            open,
            truncated,
        }
    }
}

/// Says what the names in the HIDL blocks of a Markdown text are, for those with a line in `read`.
fn name_fenced<S: AsRef<str>>(
    lines: &[S],
    states: &[OpenRules],
    read: std::ops::Range<usize>,
    spans: &mut Vec<Arc<[SyntaxSpan]>>,
) {
    // The line that ends a block begins inside of it, and is none of its own.
    let code = |line: usize| {
        let after = states.get(line + 1)?;
        states.get(line)?.hidl.as_deref().filter(|_| after.hidl.is_some())
    };
    hidl_lex::overlay_blocks(lines, code, read.start, read.end, spans);
}

/// The built-in HIDL lexer's state at the start of each line.
fn pick_chunk_end(line: &str, start: usize) -> usize {
    let target = (start + LONG_LINE_PIECE_BYTES).min(line.len());
    if target >= line.len() {
        return line.len();
    }
    let mut end = target;
    while end > start && !line.is_char_boundary(end) {
        end -= 1;
    }
    if end <= start {
        // A piece must move forward, even over one character wider than the piece.
        let width = line[start..].chars().next().map_or(1, char::len_utf8);
        return start + width;
    }
    let search_from = start + (LONG_LINE_PIECE_BYTES / 2).min(end - start);
    let mut best = None;
    for (idx, ch) in line[search_from..end].char_indices() {
        if matches!(ch, ',' | ';' | ')' | ']' | '}' | ' ' | '\t') {
            best = Some(search_from + idx + ch.len_utf8());
        }
    }
    best.unwrap_or(end)
}

fn collect_scopes(rule: &GrammarRule, out: &mut Vec<String>) {
    if let Some(s) = &rule.scope {
        out.push(s.clone());
    }
    if let Some(s) = &rule.content_scope {
        out.push(s.clone());
    }
    for (_, s) in &rule.captures {
        out.push(s.clone());
    }
    for c in rule
        .capture_rules
        .iter()
        .chain(rule.begin_captures.iter())
        .chain(rule.end_captures.iter())
        .chain(rule.while_captures.iter())
    {
        if let Some(s) = &c.scope {
            out.push(s.clone());
        }
        for child in &c.patterns {
            collect_scopes(child, out);
        }
    }
    for child in &rule.patterns {
        collect_scopes(child, out);
    }
    for rules in rule.repository.values() {
        for child in rules {
            collect_scopes(child, out);
        }
    }
}

/* Reading the rules out of the JSON */

fn parse_repository(obj: &[(String, JsonValue)]) -> HashMap<String, Vec<GrammarRule>> {
    let mut repository = HashMap::new();
    if let Some(JsonValue::Object(repo)) = get_field(obj, "repository") {
        for (k, v) in repo {
            repository.insert(k.clone(), parse_rule_or_list(v));
        }
    }
    repository
}

fn parse_rule_or_list(v: &JsonValue) -> Vec<GrammarRule> {
    match v {
        JsonValue::Object(obj) => vec![parse_single_rule(obj)],
        JsonValue::Array(_) => parse_rule_list(v),
        _ => Vec::new(),
    }
}

fn parse_rule_list(v: &JsonValue) -> Vec<GrammarRule> {
    let JsonValue::Array(items) = v else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if let JsonValue::Object(obj) = item {
            out.push(parse_single_rule(obj));
        }
    }
    out
}

fn parse_capture_map(obj: &[(String, JsonValue)], field: &str) -> Vec<CaptureRule> {
    let Some(JsonValue::Object(map)) = get_field(obj, field) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(map.len());
    for (k, v) in map {
        if let (Ok(index), JsonValue::Object(cap_obj)) = (k.parse::<usize>(), v) {
            out.push(CaptureRule {
                index,
                scope: get_string(cap_obj, "name"),
                content_scope: get_string(cap_obj, "contentName"),
                patterns: get_field(cap_obj, "patterns")
                    .map(parse_rule_list)
                    .unwrap_or_default(),
            });
        }
    }
    out
}

fn parse_single_rule(obj: &[(String, JsonValue)]) -> GrammarRule {
    let capture_rules = parse_capture_map(obj, "captures");
    let begin_captures = parse_capture_map(obj, "beginCaptures");
    let end_captures = parse_capture_map(obj, "endCaptures");
    let while_captures = parse_capture_map(obj, "whileCaptures");

    let mut legacy_captures = Vec::new();
    for entry in capture_rules
        .iter()
        .chain(begin_captures.iter())
        .chain(end_captures.iter())
        .chain(while_captures.iter())
    {
        if let Some(name) = &entry.scope {
            legacy_captures.push((entry.index, name.clone()));
        }
    }

    GrammarRule {
        scope: get_string(obj, "name"),
        content_scope: get_string(obj, "contentName"),
        match_pattern: get_string(obj, "match"),
        begin_pattern: get_string(obj, "begin"),
        end_pattern: get_string(obj, "end"),
        while_pattern: get_string(obj, "while"),
        include: get_string(obj, "include"),
        captures: legacy_captures,
        capture_rules,
        begin_captures,
        end_captures,
        while_captures,
        apply_end_pattern_last: get_flag(obj, "applyEndPatternLast").unwrap_or(false),
        patterns: get_field(obj, "patterns")
            .map(parse_rule_list)
            .unwrap_or_default(),
        repository: parse_repository(obj),
        disabled: get_flag(obj, "disabled").unwrap_or(false),
    }
}
