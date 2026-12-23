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
/// [`SemanticIndex::follow`] takes the spans along with an edit.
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

    /// How many lines the text had that the spans are of.
    #[must_use]
    pub const fn line_count(&self) -> usize {
        self.line_count
    }

    /// Takes the spans along when the lines from `start` to `old_end` became those from `start` to
    /// `new_end`, so the colours of the words stay until there are new ones. A word that was itself
    /// changed loses its span. Returns the pieces of the changed lines that are still there.
    pub fn follow<'a>(
        &mut self,
        start: usize,
        old_end: usize,
        new_end: usize,
        line_at: impl Fn(usize) -> &'a str,
    ) -> Vec<KeptPiece> {
        if old_end >= self.line_count || start > old_end || start > new_end {
            self.clear();
            return Vec::new();
        }
        let old = &self.line_texts[start..=old_end];
        let old: Vec<Option<&str>> = old.iter().map(Option::as_deref).collect();
        let new: Vec<&str> = (start..=new_end).map(line_at).collect();
        let mut kept = kept_pieces(&old, &new);

        let mut spans = Vec::new();
        let mut offsets = Vec::with_capacity(new.len());
        let mut texts = Vec::with_capacity(new.len());
        let before = self.offsets[start];
        for (line, text) in new.iter().enumerate() {
            offsets.push(before + spans.len());
            let first = spans.len();
            for piece in kept.iter().filter(|piece| piece.line == line) {
                let at = start + piece.old_line;
                let of_line = &self.spans[self.offsets[at]..self.offsets[at + 1]];
                spans.extend(of_line.iter().filter_map(|&span| {
                    let start = piece.new_start(span.start, span.length, text)?;
                    Some(SyntaxSpan { start, ..span })
                }));
            }
            texts.push((spans.len() > first).then(|| (*text).to_owned()));
        }
        let after = self.offsets[old_end + 1];
        let shift = |offset: usize| offset - after + before + spans.len();
        for offset in &mut self.offsets[old_end + 1..] {
            *offset = shift(*offset);
        }
        self.offsets.splice(start..=old_end, offsets);
        self.line_texts.splice(start..=old_end, texts);
        self.spans.splice(before..after, spans);
        self.line_count = self.line_count + new_end - old_end;
        self.version = self.version.wrapping_add(1);
        for piece in &mut kept {
            piece.old_line += start;
            piece.line += start;
        }
        kept
    }
}

/// A piece of a line that an edit left as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptPiece {
    pub old_line: usize,
    pub line: usize,
    /// Where it was in the old line.
    old_start: usize,
    old_end: usize,
    /// Where it begins now.
    start: usize,
}

impl KeptPiece {
    /// Where a span of the old line begins now, when all of it is in the piece and it is still a
    /// word of its own in `text`, the line as it is now.
    #[must_use]
    pub fn new_start(&self, start: usize, length: usize, text: &str) -> Option<usize> {
        let end = start + length;
        if start < self.old_start || end > self.old_end {
            return None;
        }
        let start = self.start + start - self.old_start;
        let grown = |at: usize| {
            let word = |c: char| c == '_' || c.is_alphanumeric();
            let (left, right) = text.split_at(at);
            left.chars().next_back().is_some_and(word) && right.chars().next().is_some_and(word)
        };
        (!grown(start) && !grown(start + length)).then_some(start)
    }
}

/// `None` is a line without a span.
fn kept_pieces(old: &[Option<&str>], new: &[&str]) -> Vec<KeptPiece> {
    let mut kept = Vec::new();
    // What stands in front of a change and behind it.
    let mut ends = |old_line: usize, line: usize, front: bool, back: bool| {
        let Some(was) = old[old_line] else {
            return;
        };
        let is = new[line];
        let letters = was.char_indices().zip(is.chars());
        let same = letters.take_while(|((_, a), b)| a == b).last();
        let head = same.map_or(0, |((at, a), _)| at + a.len_utf8());
        if front {
            kept.push(KeptPiece {
                old_line,
                line,
                old_start: 0,
                old_end: head,
                start: 0,
            });
        }
        if back && !(front && head == was.len()) {
            let used = if front { head } else { 0 };
            let letters = was[used..].chars().rev().zip(is[used..].chars().rev());
            let same = letters.take_while(|(a, b)| a == b);
            let tail: usize = same.map(|(a, _)| a.len_utf8()).sum();
            kept.push(KeptPiece {
                old_line,
                line,
                old_start: was.len() - tail,
                old_end: was.len(),
                start: is.len() - tail,
            });
        }
    };
    if old.len() == new.len() {
        for line in 0..old.len() {
            ends(line, line, true, true);
        }
        return kept;
    }
    let least = old.len().min(new.len());
    let same = |(a, b): (&Option<&str>, &&str)| *a == Some(*b);
    let above = old.iter().zip(new).take_while(|&pair| same(pair)).count();
    let below = old.iter().rev().zip(new.iter().rev());
    let below = below.take_while(|&pair| same(pair)).count();
    let below = below.min(least - above.min(least));
    for line in 0..above {
        ends(line, line, true, false);
    }
    let (old_last, last) = (old.len() - below, new.len() - below);
    if above < old_last && above < last {
        ends(above, above, true, false);
        ends(old_last - 1, last - 1, false, true);
    }
    for back in 0..below {
        ends(old_last + back, last + back, true, false);
    }
    kept
}
