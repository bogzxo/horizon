use crate::{SyntaxKind, SyntaxModifiers, SyntaxSpan};

/// A semantic token span anchored to a specific source line (from LSP or a language lexer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticSpan {
    pub line: usize,
    pub start: usize,
    pub length: usize,
    pub kind: SyntaxKind,
    pub modifiers: SyntaxModifiers,
}

impl SemanticSpan {
    #[must_use]
    pub const fn new(line: usize, start: usize, length: usize, kind: SyntaxKind) -> Self {
        Self {
            line,
            start,
            length,
            kind,
            modifiers: SyntaxModifiers::NONE,
        }
    }

    #[must_use]
    pub const fn with_modifiers(mut self, modifiers: SyntaxModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    #[must_use]
    pub const fn as_syntax_span(self) -> SyntaxSpan {
        SyntaxSpan {
            start: self.start,
            length: self.length,
            kind: self.kind,
            modifiers: self.modifiers,
        }
    }
}

/// Lays semantic spans (`over`) on top of lexical/grammar spans (`under`), preserving
/// strings, comments, numbers, escapes, markup, and references from the base grammar.
///
/// Mirrors C# `Horizon.UI.Scripting.SemanticOverlay`.
pub struct SemanticOverlay;

impl SemanticOverlay {
    /// Returns `true` for lexical token kinds that semantic overlays never overwrite.
    #[must_use]
    pub const fn keeps(kind: SyntaxKind) -> bool {
        matches!(
            kind,
            SyntaxKind::Text
                | SyntaxKind::Comment
                | SyntaxKind::Number
                | SyntaxKind::Escape
                | SyntaxKind::Markup
                | SyntaxKind::Reference
        )
    }

    /// Merges sorted semantic spans `over` onto sorted base spans `under` into `into`.
    pub fn overlay(under: &[SyntaxSpan], over: &[SyntaxSpan], into: &mut Vec<SyntaxSpan>) {
        into.clear();
        let mut g = 0usize;
        let mut at = 0usize;

        for &name in over {
            if name.length == 0 || name.start < at || kept(under, g, name) {
                continue;
            }
            while g < under.len() && under[g].end() <= name.start {
                clip(under[g], at, usize::MAX, into);
                g += 1;
            }
            if g < under.len() && under[g].start < name.start {
                clip(under[g], at, name.start, into);
            }
            into.push(name);
            at = name.end();
            while g < under.len() && under[g].end() <= at {
                g += 1;
            }
        }

        while g < under.len() {
            clip(under[g], at, usize::MAX, into);
            g += 1;
        }
    }
}

fn kept(under: &[SyntaxSpan], mut from: usize, name: SyntaxSpan) -> bool {
    if from >= under.len() {
        return false;
    }
    if under[from].end() <= name.start {
        let mut lo = from + 1;
        let mut hi = under.len();
        while lo < hi {
            let mid = lo + ((hi - lo) >> 1);
            if under[mid].end() <= name.start {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        from = lo;
    }
    let end = name.end();
    for span in under.iter().skip(from) {
        if span.start >= end {
            break;
        }
        if span.end() > name.start && SemanticOverlay::keeps(span.kind) {
            return true;
        }
    }
    false
}

fn clip(span: SyntaxSpan, from: usize, to: usize, into: &mut Vec<SyntaxSpan>) {
    let start = span.start.max(from);
    let end = span.end().min(to);
    if end > start {
        into.push(SyntaxSpan {
            start,
            length: end - start,
            kind: span.kind,
            modifiers: span.modifiers,
        });
    }
}

/// Flat CSR index of per-line semantic overlays mirroring `CodeEditor.Semantic.cs`.
///
/// Captures the line string snapshot at assignment time so lines edited since the last
/// semantic refresh automatically fall back to grammar colors without stale misalignment.
#[derive(Clone, Debug, Default)]
pub struct SemanticIndex {
    spans: Vec<SyntaxSpan>,
    offsets: Vec<usize>,
    line_texts: Vec<Option<String>>,
    line_count: usize,
    version: u64,
}

impl SemanticIndex {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub fn clear(&mut self) {
        self.spans.clear();
        self.offsets.clear();
        self.line_texts.clear();
        self.line_count = 0;
        self.version = self.version.wrapping_add(1);
    }

    /// Rebuilds the CSR table in two passes, reusing backing capacity across updates.
    pub fn set_spans<'a, F>(&mut self, line_count: usize, items: &[SemanticSpan], mut line_at: F)
    where
        F: FnMut(usize) -> &'a str,
    {
        self.version = self.version.wrapping_add(1);
        self.spans.clear();
        self.offsets.clear();
        for text in &mut self.line_texts {
            *text = None;
        }

        if line_count == 0 || items.is_empty() {
            self.line_count = 0;
            return;
        }

        self.offsets.resize(line_count + 1, 0);
        self.line_texts.resize_with(line_count, || None);
        let fits = |item: &SemanticSpan, line: &str| {
            item.length > 0
                && line.is_char_boundary(item.start)
                && item
                    .start
                    .checked_add(item.length)
                    .is_some_and(|end| line.is_char_boundary(end))
        };
        let mut valid = 0;
        for item in items {
            if item.line >= line_count || item.length == 0 {
                continue;
            }
            let line =
                self.line_texts[item.line].get_or_insert_with(|| line_at(item.line).to_owned());
            if fits(item, line) {
                self.offsets[item.line + 1] += 1;
                valid += 1;
            }
        }
        if valid == 0 {
            self.line_count = 0;
            self.offsets.clear();
            return;
        }

        for i in 1..=line_count {
            self.offsets[i] += self.offsets[i - 1];
        }

        self.spans
            .resize(valid, SyntaxSpan::new(0, 0, SyntaxKind::Name));
        let mut cursors = self.offsets[..line_count].to_vec();
        for item in items {
            if !self
                .line_texts
                .get(item.line)
                .and_then(Option::as_deref)
                .is_some_and(|line| fits(item, line))
            {
                continue;
            }
            let dst = cursors[item.line];
            self.spans[dst] = item.as_syntax_span();
            cursors[item.line] += 1;
        }

        for line in 0..line_count {
            let start = self.offsets[line];
            let end = self.offsets[line + 1];
            if end.saturating_sub(start) > 1 {
                let slice = &mut self.spans[start..end];
                if !slice.windows(2).all(|w| w[0].start <= w[1].start) {
                    slice.sort_by_key(|s| s.start);
                }
            }
        }

        self.line_count = line_count;
    }

    /// Returns the semantic spans for `line` only when `current_line_text` still matches
    /// the text snapshot captured when semantic tokens were computed.
    #[must_use]
    pub fn line_spans(&self, line: usize, current_line_text: &str) -> &[SyntaxSpan] {
        if line >= self.line_count || line + 1 >= self.offsets.len() {
            return &[];
        }
        let Some(expected) = self.line_texts.get(line).and_then(Option::as_deref) else {
            return &[];
        };
        if expected != current_line_text {
            return &[];
        }
        let start = self.offsets[line];
        let end = self.offsets[line + 1];
        &self.spans[start..end]
    }

    /// Applies any valid semantic tokens for `line` onto `under`, writing into `into`.
    /// Returns `true` when semantic tokens were overlaid.
    pub fn overlay_line(
        &self,
        line: usize,
        current_line_text: &str,
        under: &[SyntaxSpan],
        into: &mut Vec<SyntaxSpan>,
    ) -> bool {
        let over = self.line_spans(line, current_line_text);
        if over.is_empty() {
            return false;
        }
        SemanticOverlay::overlay(under, over, into);
        true
    }
}
