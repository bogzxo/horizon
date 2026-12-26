//! Where the carets were: taking a move back without taking an edit back, and selections that grow around what
//! they stand in and shrink back the same way.
use super::overlays::is_non_code_span_at;
use super::CodeEditor;
use horizon_syntax::{SyntaxKind, SyntaxSpan};
use horizon_text::{TextDocument, TextEdit, TextPosition, TextSelection};

/// How many moves of the carets are kept.
const MOST_MOVES: usize = 200;
/// How many lines up and down brackets are looked for in. A line in the middle of a long log has none around it.
const BRACKET_LINES: usize = 5_000;

type Span = (TextPosition, TextPosition);
type Carets = Vec<TextSelection>;

#[derive(Default)]
pub(super) struct Trail {
    /// The carets as they were last seen, the first one last, and the version of the text.
    seen: (u64, Carets),
    before: Vec<Carets>,
    after: Vec<Carets>,
    /// Every step a selection grew by, from what to what.
    grown: Vec<(Carets, Carets)>,
}

fn is_at(doc: &TextDocument, carets: &[TextSelection]) -> bool {
    carets.split_last().is_some_and(|(first, extra)| {
        *first == TextSelection::new(doc.caret(), doc.anchor()) && extra == doc.extra_carets()
    })
}

fn put(doc: &mut TextDocument, carets: &[TextSelection]) {
    if let Some((first, extra)) = carets.split_last() {
        doc.set_selections(*first, extra.iter().copied());
    }
}

impl CodeEditor {
    /// Looks whether the carets moved, by whatever way. A drag is one move, however long it goes on.
    pub(super) fn note_carets(&mut self) {
        let version = self.doc.version();
        let same_text = self.trail.seen.0 == version;
        if self.dragging && same_text || same_text && is_at(&self.doc, &self.trail.seen.1) {
            return;
        }
        let last = std::mem::replace(&mut self.trail.seen, (version, self.doc.selections()));
        self.trail.after.clear();
        if !same_text {
            self.trail.before.clear();
            self.trail.grown.clear();
        } else if !last.1.is_empty() {
            if self.trail.before.len() == MOST_MOVES {
                self.trail.before.remove(0);
            }
            self.trail.before.push(last.1);
        }
    }

    /// Puts the carets back to where they were before they last moved, or `forward` again. The text stays as it is,
    /// and an edit ends what can be taken back.
    pub fn undo_caret_move(&mut self, forward: bool) -> bool {
        self.note_carets();
        let trail = &mut self.trail;
        let (from, to) = if forward {
            (&mut trail.after, &mut trail.before)
        } else {
            (&mut trail.before, &mut trail.after)
        };
        let Some(carets) = from.pop() else {
            return false;
        };
        to.push(self.doc.selections());
        put(&mut self.doc, &carets);
        self.trail.seen.1 = self.doc.selections();
        self.reveal_caret();
        true
    }

    /// Selects the next larger piece of code around every caret.
    pub fn grow_selection(&mut self) -> bool {
        self.note_carets();
        let from = self.doc.selections();
        let larger: Carets = from
            .iter()
            .map(|at| {
                let (start, end) = self.larger((at.start(), at.end())).unwrap_or((at.start(), at.end()));
                TextSelection::new(end, start)
            })
            .collect();
        put(&mut self.doc, &larger);
        let to = self.doc.selections();
        if to == from {
            return false;
        }
        if self.trail.grown.last().is_some_and(|(_, last)| *last != from) {
            self.trail.grown.clear();
        }
        self.trail.grown.push((from, to));
        true
    }

    /// Goes back to what was selected before it last grew.
    pub fn shrink_selection(&mut self) -> bool {
        self.note_carets();
        match self.trail.grown.pop() {
            Some((from, to)) if is_at(&self.doc, &to) => {
                put(&mut self.doc, &from);
                true
            }
            _ => {
                self.trail.grown.clear();
                false
            }
        }
    }

    /// Selects from the bracket around the caret to its partner, both of them too.
    pub fn select_to_bracket(&mut self) -> bool {
        self.note_carets();
        let caret = self.doc.caret();
        let touched = super::compute_bracket_pair(&self.doc, |line| self.line_spans(line), usize::MAX)
            .map(|(a, b)| (a.min(b), a.max(b)));
        let Some((open, close)) = touched.or_else(|| self.brackets_around((caret, caret))) else {
            return false;
        };
        self.doc.select(open, TextPosition::new(close.line, close.column + 1));
        true
    }

    /// Takes the brackets around every caret away and leaves what is between them, as one step to undo. A caret that
    /// touches a bracket means that one.
    pub fn remove_brackets(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let carets = self.doc.selections();
        let mut places = Vec::new();
        for at in &carets {
            // What a bracket's partner is can only be asked for the caret of the document.
            put(&mut self.doc, &[TextSelection::new(at.caret, at.caret)]);
            let pair = super::compute_bracket_pair(&self.doc, |line| self.line_spans(line), usize::MAX);
            places.extend(pair.or_else(|| self.brackets_around((at.caret, at.caret))).into_iter().flat_map(|(a, b)| [a, b]));
        }
        put(&mut self.doc, &carets);
        places.sort_unstable();
        places.dedup();
        let edits: Vec<_> = places
            .into_iter()
            .map(|at| TextEdit { start: at, end: TextPosition::new(at.line, at.column + 1), text: String::new() })
            .collect();
        let removed = !edits.is_empty() && self.doc.apply_edits(&edits);
        if removed {
            self.after_edit();
        }
        removed
    }

    /// The smallest piece of the text that has more in it than `at`.
    fn larger(&self, at: Span) -> Option<Span> {
        let doc = &self.doc;
        let whole = (
            TextPosition::default(),
            TextPosition::new(doc.line_count() - 1, doc.line_at(doc.line_count() - 1).len()),
        );
        let mut found = Vec::new();
        if at.0.line == at.1.line {
            let line = at.0.line;
            let (start, end) = doc.word_at(at.0);
            found.push((TextPosition::new(line, start), TextPosition::new(line, end)));
            let read = pieces_of_quote(doc.line_at(line), self.line_spans(line), (at.0.column, at.1.column));
            found.extend(read.into_iter().map(|(from, to)| (TextPosition::new(line, from), TextPosition::new(line, to))));
        }
        let past = |p: TextPosition| TextPosition::new(p.line, p.column + 1);
        // Brackets with what is called, or indexed
        let with_head = |open: TextPosition, end: TextPosition| {
            let before = &doc.line_at(open.line)[..open.column];
            let head = before.trim_end_matches(|ch: char| ch.is_alphanumeric() || "_.:!".contains(ch));
            (TextPosition::new(open.line, head.len()), end)
        };
        if matches!(doc.line_at(at.0.line).as_bytes().get(at.0.column), Some(b'(' | b'[')) {
            let inside = past(at.0);
            found.extend(self.brackets_around((inside, inside)).filter(|(_, close)| past(*close) == at.1).map(|_| with_head(at.0, at.1)));
        }
        if let Some((open, close)) = self.brackets_around(at) {
            let inside = (past(open), close);
            found.push(self.trimmed(inside));
            found.push((open, past(close)));
            found.extend(self.item_between(inside, at).map(|item| self.trimmed(item)));
            found.push(with_head(open, past(close)));
            let line = doc.line_at(open.line);
            if open.line < close.line {
                // The line that begins the block, to the end of the one that closes it
                let start = line.len() - line.trim_start().len();
                let end = doc.line_at(close.line).trim_end().len();
                found.push((TextPosition::new(open.line, start), TextPosition::new(close.line, end)));
            }
        }
        found.push(self.trimmed((
            TextPosition::new(at.0.line, 0),
            TextPosition::new(at.1.line, doc.line_at(at.1.line).len()),
        )));
        found.extend(self.indented_around(at));
        let size = |(from, to): &Span| {
            (from.line..to.line).map(|line| doc.line_at(line).len() + 1).sum::<usize>() + to.column - from.column
        };
        found.retain(|piece| piece.0 <= at.0 && piece.1 >= at.1 && *piece != at);
        found.into_iter().min_by_key(size).or_else(|| (whole != at).then_some(whole))
    }

    fn trimmed(&self, (mut from, mut to): Span) -> Span {
        let line = |at: usize| self.doc.line_at(at);
        while from < to {
            let blank = &line(from.line)[from.column..];
            from.column += blank.len() - blank.trim_start().len();
            if from.column < line(from.line).len() || from.line == to.line {
                break;
            }
            from = TextPosition::new(from.line + 1, 0);
        }
        while from < to {
            to.column = line(to.line)[..to.column].trim_end().len();
            if to.column > 0 || from.line == to.line {
                break;
            }
            to = TextPosition::new(to.line - 1, line(to.line - 1).len());
        }
        if from < to { (from, to) } else { (from, from) }
    }

    /// The innermost brackets that hold all of `at`.
    fn brackets_around(&self, at: Span) -> Option<Span> {
        let mut open = Vec::new();
        let mut from = None;
        'up: for line in (at.0.line.saturating_sub(BRACKET_LINES)..=at.0.line).rev() {
            let (text, spans) = (self.doc.line_at(line).as_bytes(), self.line_spans(line));
            let end = if line == at.0.line { at.0.column } else { text.len() };
            for column in (0..end).rev() {
                match text[column] {
                    b')' | b']' | b'}' if !is_non_code_span_at(spans, column) => open.push(opener(text[column])),
                    b'(' | b'[' | b'{' if !is_non_code_span_at(spans, column) => {
                        if open.last() == Some(&text[column]) {
                            open.pop();
                        } else if open.is_empty() {
                            from = Some((TextPosition::new(line, column), text[column]));
                            break 'up;
                        }
                    }
                    _ => {}
                }
            }
        }
        let (from, bracket) = from?;
        let mut depth = 0;
        for line in at.0.line..self.doc.line_count().min(at.1.line + BRACKET_LINES) {
            let (text, spans) = (self.doc.line_at(line).as_bytes(), self.line_spans(line));
            let start = if line == at.0.line { at.0.column } else { 0 };
            for column in start..text.len() {
                let here = text[column];
                if (here != bracket && opener(here) != bracket) || is_non_code_span_at(spans, column) {
                    continue;
                }
                if here == bracket {
                    depth += 1;
                } else if depth > 0 {
                    depth -= 1;
                } else {
                    let to = TextPosition::new(line, column);
                    // The selection reaches out of the brackets that its start is in
                    return if to >= at.1 { Some((from, to)) } else { self.brackets_around((from, at.1)) };
                }
            }
        }
        None
    }

    /// The entry of a list, or the statement, that `at` is in, between the brackets that hold it.
    fn item_between(&self, inside: Span, at: Span) -> Option<Span> {
        let (mut from, mut depth) = (inside.0, 0);
        for line in inside.0.line..=inside.1.line {
            let (text, spans) = (self.doc.line_at(line).as_bytes(), self.line_spans(line));
            let start = if line == inside.0.line { inside.0.column } else { 0 };
            let end = if line == inside.1.line { inside.1.column } else { text.len() };
            for column in start..end {
                if !matches!(text[column], b'(' | b'[' | b'{' | b')' | b']' | b'}' | b',' | b';')
                    || is_non_code_span_at(spans, column)
                {
                    continue;
                }
                match text[column] {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth -= 1,
                    _ if depth == 0 => {
                        let to = TextPosition::new(line, column);
                        if to >= at.1 {
                            return (from <= at.0).then_some((from, to));
                        }
                        from = TextPosition::new(line, column + 1);
                    }
                    _ => {}
                }
            }
        }
        (from <= at.0).then_some((from, inside.1))
    }

    /// The lines around `at` that are indented as far as it is, and with the line above them that they belong to.
    fn indented_around(&self, at: Span) -> Vec<Span> {
        let doc = &self.doc;
        let depth = |line: usize| {
            let text = doc.line_at(line);
            let code = text.trim_start();
            (!code.is_empty()).then(|| text.len() - code.len())
        };
        let Some(least) = (at.0.line..=at.1.line).filter_map(depth).min().filter(|depth| *depth > 0) else {
            return Vec::new();
        };
        let inside = |line: usize| depth(line).is_none_or(|depth| depth >= least);
        let first = (at.0.line.saturating_sub(BRACKET_LINES)..at.0.line).rev().find(|&line| !inside(line));
        let past = (at.1.line + 1..doc.line_count().min(at.1.line + BRACKET_LINES)).find(|&line| !inside(line));
        let to = past.unwrap_or(doc.line_count().min(at.1.line + BRACKET_LINES)) - 1;
        let end = TextPosition::new(to, doc.line_at(to).len());
        let mut found = vec![self.trimmed((TextPosition::new(first.map_or(0, |line| line + 1), 0), end))];
        if let Some(head) = first
            && !doc.line_at(head).trim_end().ends_with(['{', '(', '['])
        {
            found.push(self.trimmed((TextPosition::new(head, 0), end)));
        }
        found
    }
}

fn opener(close: u8) -> u8 {
    match close {
        b')' => b'(',
        b']' => b'[',
        b'}' => b'{',
        _ => 0,
    }
}

/// The text or the comment that a place in a line is in, with and without the quotes around it.
fn pieces_of_quote(line: &str, spans: &[SyntaxSpan], at: (usize, usize)) -> Vec<(usize, usize)> {
    let of = |kind: SyntaxKind| match kind {
        SyntaxKind::Text | SyntaxKind::Escape => 1,
        SyntaxKind::Comment => 2,
        _ => 0,
    };
    let holds = |span: &SyntaxSpan| of(span.kind) > 0 && span.start <= at.0 && span.end() >= at.0;
    let Some(here) = spans.iter().position(holds) else {
        return Vec::new();
    };
    let kind = of(spans[here].kind);
    let (mut first, mut last) = (here, here);
    while first > 0 && of(spans[first - 1].kind) == kind && spans[first - 1].end() == spans[first].start {
        first -= 1;
    }
    while last + 1 < spans.len() && of(spans[last + 1].kind) == kind && spans[last].end() == spans[last + 1].start {
        last += 1;
    }
    let (start, end) = (spans[first].start, spans[last].end().min(line.len()));
    let mut found = vec![(start, end)];
    if kind == 1
        && let Some(text) = line.get(start..end)
        && let Some(quote) = text.chars().find(|ch| matches!(ch, '"' | '\'' | '`'))
    {
        let open = text.find(quote).unwrap_or(0) + 1;
        let close = text.rfind(quote).unwrap_or(0);
        if open <= 4 && close >= open {
            found.push((start + open, start + close));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_syntax::Language;

    fn editor(text: &str, language: Language, caret: (usize, usize)) -> CodeEditor {
        let mut editor = CodeEditor::new(text);
        editor.set_language(language);
        editor.document_mut().move_to(TextPosition::new(caret.0, caret.1), false);
        editor
    }

    fn grown(editor: &mut CodeEditor) -> Vec<String> {
        let mut steps = Vec::new();
        while editor.grow_selection() {
            steps.push(editor.document().selected_text());
        }
        steps
    }

    #[test]
    fn a_selection_grows_from_the_word_to_the_file_and_back() {
        let text = "use a;\n\nfn go(x: u32) {\n    let y = max(x + 1, \"a b\");\n    y\n}\n";
        let mut editor = editor(text, Language::Rust, (3, 16));
        let steps = grown(&mut editor);
        assert_eq!(
            steps,
            [
                "x",
                "x + 1",
                "x + 1, \"a b\"",
                "(x + 1, \"a b\")",
                "max(x + 1, \"a b\")",
                "let y = max(x + 1, \"a b\")",
                "let y = max(x + 1, \"a b\");",
                "let y = max(x + 1, \"a b\");\n    y",
                "{\n    let y = max(x + 1, \"a b\");\n    y\n}",
                "fn go(x: u32) {\n    let y = max(x + 1, \"a b\");\n    y\n}",
                text,
            ]
        );
        for step in steps.iter().rev().skip(1) {
            assert!(editor.shrink_selection());
            assert_eq!(editor.document().selected_text(), *step);
        }
        assert!(editor.shrink_selection());
        assert!(!editor.document().has_selection());
        assert_eq!(editor.document().caret(), TextPosition::new(3, 16));
        assert!(!editor.shrink_selection());
    }

    #[test]
    fn brackets_in_texts_do_not_count_and_texts_grow_out_of_their_quotes() {
        let mut editor = editor("call(\"a ) b\", 2)", Language::Rust, (0, 6));
        let steps = grown(&mut editor);
        assert_eq!(steps, ["a", "a ) b", "\"a ) b\"", "\"a ) b\", 2", "(\"a ) b\", 2)", "call(\"a ) b\", 2)"]);
    }

    #[test]
    fn code_without_brackets_grows_by_its_indentation() {
        let text = "def go():\n    if a:\n        b\n\n        c\n    d\ne";
        let mut editor = editor(text, Language::Python, (2, 8));
        let steps = grown(&mut editor);
        assert_eq!(
            steps,
            [
                "b",
                "b\n\n        c",
                "if a:\n        b\n\n        c",
                "if a:\n        b\n\n        c\n    d",
                "def go():\n    if a:\n        b\n\n        c\n    d",
                text,
            ]
        );
    }

    #[test]
    fn carets_go_back_without_the_text() {
        let mut editor = editor("one one one", Language::Rust, (0, 0));
        editor.note_carets();
        editor.document_mut().add_next_occurrence();
        editor.note_carets();
        editor.document_mut().add_next_occurrence();
        editor.note_carets();
        editor.document_mut().add_next_occurrence();
        assert_eq!(editor.document().caret_count(), 3);
        assert!(editor.undo_caret_move(false));
        assert_eq!(editor.document().caret_count(), 2);
        assert!(editor.undo_caret_move(false));
        assert!(editor.undo_caret_move(true));
        assert_eq!(editor.document().caret_count(), 2);
        editor.document_mut().insert("x");
        assert_eq!(editor.document().text(), "x x one");
        assert!(!editor.undo_caret_move(false), "an edit is taken back as an edit");
    }

    #[test]
    fn the_brackets_around_the_caret_are_selected() {
        let mut editor = editor("a(b, [c])", Language::Rust, (0, 3));
        assert!(editor.select_to_bracket());
        assert_eq!(editor.document().selected_text(), "(b, [c])");
    }

    #[test]
    fn the_brackets_around_every_caret_are_removed() {
        let text = "a(b, [c])\nf(\"(\" + g)\nnone";
        let mut editor = editor(text, Language::Rust, (0, 3));
        assert!(editor.remove_brackets());
        assert_eq!(editor.document().line_at(0), "ab, [c]");
        assert_eq!(editor.document().caret(), TextPosition::new(0, 2));
        editor.document_mut().undo();
        assert_eq!(editor.document().text(), text);

        // Two carets in one pair, and one that touches another line's. The bracket in the text between quotes is none.
        let at = |line, column| TextSelection::new(TextPosition::new(line, column), TextPosition::new(line, column));
        editor.document_mut().set_selections(at(1, 1), [at(0, 6), at(0, 7)]);
        assert!(editor.remove_brackets());
        assert_eq!(editor.document().text(), "a(b, c)\nf\"(\" + g\nnone");
        assert_eq!(editor.document().caret_count(), 3);
        editor.document_mut().undo();
        assert_eq!(editor.document().text(), text, "one step");

        editor.document_mut().move_to(TextPosition::new(2, 2), false);
        assert!(!editor.remove_brackets());
        editor.document_mut().move_to(TextPosition::new(0, 3), false);
        editor.read_only = true;
        assert!(!editor.remove_brackets());
        assert_eq!(editor.document().text(), text);
    }
}
