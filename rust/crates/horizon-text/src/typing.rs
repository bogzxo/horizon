//! What is typed or put in around text that is already there: pairs around a selection, quotes that close themselves,
//! selected text moved to another place, and pasted code as deep as the line it lands in.

use super::{EditKind, TextDocument, TextEdit, TextPosition};

/// Which signs of a language come in pairs beside `()`, `[]`, `{}` and `""`, which every one has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PairRules {
    /// More signs that begin and end a text, `'` in Python. In Rust that is a lifetime as well, so it isn't there.
    pub quotes: &'static str,
    /// Whether three quotes begin a text of several lines.
    pub triple: bool,
    /// Whether `<` over a selection puts it in `<>`.
    pub angles: bool,
}

/// The elements of HTML that have nothing in them and are never closed.
const ALONE: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

/// What typing a quote does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quote {
    Alone,
    /// This many go behind the caret.
    Closed(usize),
}

/// `with` in the capitals of `found`: all of them, none, or only the first letter. Words with as many parts between `_`
/// or `-` take them part by part.
pub fn keep_case(found: &str, with: &str) -> String {
    for between in ['_', '-'] {
        let parts = found.matches(between).count();
        if parts > 0 && parts == with.matches(between).count() {
            let kept = found.split(between).zip(with.split(between)).map(|(found, with)| keep_case(found, with));
            return kept.collect::<Vec<_>>().join(&between.to_string());
        }
    }
    let mut letters = found.chars().filter(|ch| ch.is_alphabetic());
    let Some(first) = letters.next() else {
        return with.to_owned();
    };
    let more = letters.next().is_some();
    if more && !found.chars().any(char::is_lowercase) {
        return with.to_uppercase();
    }
    if !found.chars().any(char::is_uppercase) {
        return with.to_lowercase();
    }
    let mut rest = with.chars();
    match rest.next() {
        Some(letter) if first.is_uppercase() => letter.to_uppercase().chain(rest).collect(),
        Some(letter) => letter.to_lowercase().chain(rest).collect(),
        None => String::new(),
    }
}

impl TextDocument {
    pub fn pair_rules(&self) -> PairRules {
        self.pair_rules
    }

    pub fn set_pair_rules(&mut self, rules: PairRules) {
        self.pair_rules = rules;
    }

    pub(super) fn is_quote(&self, ch: char) -> bool {
        ch == '"' || self.pair_rules.quotes.contains(ch)
    }

    /// What closes `ch` when it is typed over a selection. Every quote does that in every language.
    pub(super) fn wraps_with(&self, ch: char) -> Option<char> {
        match ch {
            '\'' | '`' => Some(ch),
            '<' if self.pair_rules.angles => Some('>'),
            _ => super::pair_for(ch),
        }
    }

    /// A quote right behind another one ends a text or begins one of three quotes. Behind a letter it is an apostrophe.
    pub(super) fn quote_typed(&self, quote: char) -> Quote {
        let before = &self.lines[self.caret.line][..self.caret.column];
        let words = before.trim_end_matches(quote);
        match before.len() - words.len() {
            0 if words.chars().next_back().is_some_and(super::is_word_char) => Quote::Alone,
            0 => Quote::Closed(1),
            2 if self.pair_rules.triple => Quote::Closed(3),
            _ => Quote::Alone,
        }
    }

    /// Puts the closing tag behind a `>` that was just typed at the end of an opening one. In `script`, where `<` also
    /// compares and names a type, only when nothing stands right before the tag. With `html` the likes of `br` have
    /// none. In a script those are only the ones in small letters, since `Link` is somebody's own there.
    pub fn close_tag(&mut self, script: bool, html: bool) -> bool {
        let at = self.caret;
        let line = &self.lines[at.line];
        let (before, after) = line.split_at(at.column);
        let Some((ahead, tag)) = before.strip_suffix('>').and_then(|tag| tag.rsplit_once('<')) else {
            return false;
        };
        let end = tag.find(|ch: char| !(ch.is_alphanumeric() || "-_.:".contains(ch))).unwrap_or(tag.len());
        let name = &tag[..end];
        let whole = !tag.contains('>') && !tag.ends_with(['/', '=']) && tag.matches('"').count() % 2 == 0;
        let named = name.starts_with(|ch: char| ch.is_alphabetic());
        let joined = script && ahead.chars().next_back().is_some_and(|ch| super::is_word_char(ch) || ch == '.');
        let closes = format!("</{name}>");
        let alone = html && if script { ALONE.contains(&name) } else { ALONE.contains(&name.to_ascii_lowercase().as_str()) };
        if self.has_extra_carets() || !whole || !named || joined || alone || after.starts_with(&closes) {
            return false;
        }
        self.record(EditKind::Other);
        let _ = self.insert_raw(at, &closes);
        self.last_kind = EditKind::Other;
        self.touch();
        true
    }

    /// Moves the selected text to `to`, or puts a copy there, and leaves it selected. `false` where that changes
    /// nothing, inside of the selection.
    pub fn move_selected_text(&mut self, to: TextPosition, copy: bool) -> bool {
        let (start, end) = (self.selection_start(), self.selection_end());
        let to = self.clamp(to);
        let inside = if copy { to > start && to < end } else { to >= start && to <= end };
        if start == end || inside || self.has_extra_carets() {
            return false;
        }
        let text = self.text_between(start, end);
        let (rows, last) = (text.matches('\n').count(), text.rsplit('\n').next().map_or(0, str::len));
        let mut edits = vec![TextEdit { start: to, end: to, text }];
        if !copy {
            edits.push(TextEdit { start, end, text: String::new() });
        }
        if !self.apply_edits(&edits) {
            return false;
        }
        let mut from = to;
        if !copy && to >= end {
            from.line -= end.line - start.line;
            if to.line == end.line {
                from.column = to.column - end.column + start.column;
            }
        }
        let column = if rows == 0 { from.column + last } else { last };
        self.select(from, TextPosition::new(from.line + rows, column));
        true
    }

    /// Lines of code to put in at the caret, moved in or out so that they are as deep as the line of the caret. `None`
    /// for what stays as it is: one line, several carets, or a caret with something other than spaces before it.
    pub fn as_deep_as_the_caret(&self, text: &str) -> Option<String> {
        let at = self.selection_start();
        let deep = &self.lines[at.line][..at.column];
        if self.has_extra_carets() || deep.is_empty() || !deep.trim().is_empty() {
            return None;
        }
        let text = text.replace("\r\n", "\n");
        let (first, rest) = text.split_once('\n')?;
        let indent = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
        let filled: Vec<&str> = rest.split('\n').filter(|line| !line.trim().is_empty()).collect();
        let base = if first.trim().is_empty() || indent(first) > 0 {
            // It was copied with the spaces in front of it.
            std::iter::once(first).chain(filled.iter().copied()).filter(|line| !line.trim().is_empty()).map(indent).min()?
        } else {
            // It was copied from the first letter on, and the lines below say how deep that one was.
            let least = filled.iter().copied().map(indent).min().unwrap_or(0);
            let next = filled.first().copied().unwrap_or_default();
            let closes = next.trim_start().starts_with(['}', ')', ']']);
            let body = indent(next);
            let first = first.trim_end();
            let base = if first.ends_with([':', '{', '(', '[']) {
                // What comes less deep behind the body of a block is as deep as the line that began it. Without that
                // the body is one step in.
                let behind = filled.iter().copied().map(indent).find(|&deep| closes || deep < body);
                behind.unwrap_or(body.saturating_sub(self.indent.len()))
            } else if closes || !(first.ends_with([';', '}']) || least == 0) {
                // It ends what began further out, or the next line may go on with this one, and then nothing says how
                // deep it was.
                return None;
            } else {
                body
            };
            // Some of it is further out than the first line was, and has no place in here.
            if least < base {
                return None;
            }
            base
        };
        let mut out = first[indent(first).min(base)..].to_owned();
        for line in rest.split('\n') {
            out.push('\n');
            if line.trim().is_empty() {
                continue;
            }
            out.push_str(deep);
            out.push_str(&line[indent(line).min(base)..]);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> TextPosition {
        TextPosition::new(line, column)
    }

    fn typed(text: &str, rules: PairRules, letters: &str) -> String {
        let mut doc = TextDocument::from_text(text);
        doc.set_pair_rules(rules);
        letters.chars().for_each(|ch| doc.type_char(ch));
        let caret = doc.caret();
        doc.insert("|");
        assert_eq!(doc.caret().line, caret.line);
        doc.text()
    }

    #[test]
    fn a_pair_goes_around_several_selected_lines() {
        let mut doc = TextDocument::from_text("one\ntwo\nthree");
        doc.select(at(0, 1), at(2, 2));
        doc.type_char('(');
        assert_eq!(doc.text(), "o(ne\ntwo\nth)ree");
        assert_eq!((doc.selection_start(), doc.selection_end()), (at(0, 2), at(2, 2)));
        doc.type_char('\'');
        assert_eq!(doc.text(), "o('ne\ntwo\nth')ree");
        doc.undo();
        doc.undo();
        assert_eq!(doc.text(), "one\ntwo\nthree");
    }

    #[test]
    fn an_angle_goes_around_a_selection_where_the_language_has_them() {
        let wrap = |angles| {
            let mut doc = TextDocument::from_text("Word");
            doc.set_pair_rules(PairRules { angles, ..Default::default() });
            doc.select(at(0, 0), at(0, 4));
            doc.type_char('<');
            doc.text()
        };
        assert_eq!((wrap(true).as_str(), wrap(false).as_str()), ("<Word>", "<"));
    }

    #[test]
    fn quotes_close_themselves_where_they_are_quotes() {
        let python = PairRules { quotes: "'", triple: true, ..Default::default() };
        assert_eq!(typed("", python, "'a'"), "'a'|");
        assert_eq!(typed("", python, "don't"), "don't|");
        assert_eq!(typed("", python, "\"\"\"a"), "\"\"\"a|\"\"\"");
        assert_eq!(typed("", python, "''"), "''|");
        assert_eq!(typed("", PairRules::default(), "&'a"), "&'a|");
        assert_eq!(typed("", PairRules::default(), "\"\"\""), "\"\"\"|");
        let mut doc = TextDocument::from_text("");
        doc.set_pair_rules(python);
        doc.type_char('\'');
        doc.backspace();
        assert_eq!(doc.text(), "");
    }

    #[test]
    fn a_replacement_has_the_capitals_of_what_it_replaces() {
        let kept = |found, with| keep_case(found, with);
        assert_eq!(kept("word", "Term"), "term");
        assert_eq!(kept("Word", "term"), "Term");
        assert_eq!(kept("WORD", "term"), "TERM");
        assert_eq!(kept("firstWord", "LastTerm"), "lastTerm");
        assert_eq!(kept("MAX_word", "min_term"), "MIN_term");
        assert_eq!(kept("12", "Term"), "Term");
        let mut doc = TextDocument::from_text("word Word WORD");
        let options = crate::FindOptions { keep_case: true, ..Default::default() };
        assert_eq!(doc.replace_all("word", "term", options), 3);
        assert_eq!(doc.text(), "term Term TERM");
    }

    #[test]
    fn a_tag_is_closed_behind_the_caret() {
        let after = |typed: &str, (script, html)| {
            let mut doc = TextDocument::from_text("");
            doc.set_close_pairs(false);
            typed.chars().for_each(|ch| doc.type_char(ch));
            let closed = doc.close_tag(script, html);
            assert_eq!(doc.caret().column, typed.len(), "the caret stays between the two");
            closed.then(|| doc.text())
        };
        let (page, xml, jsx, vue) = ((false, true), (false, false), (true, false), (true, true));
        assert_eq!(after("<div class=\"a\">", page).unwrap(), "<div class=\"a\"></div>");
        assert_eq!(after("<Card.Title>", jsx).unwrap(), "<Card.Title></Card.Title>");
        assert_eq!(after("<link>", xml).unwrap(), "<link></link>");
        assert_eq!(after("<Link>", vue).unwrap(), "<Link></Link>");
        for (typed, kind) in [
            ("<br>", page),
            ("<BR>", page),
            ("<br>", vue),
            ("</div>", page),
            ("<a/>", page),
            ("a > b>", page),
            ("useState<string>", jsx),
            ("const a = ref<string>", vue),
            ("<a b={() =>", jsx),
        ] {
            assert_eq!(after(typed, kind), None, "{typed}");
        }
    }

    #[test]
    fn selected_text_moves_and_stays_selected() {
        let after = |from: (TextPosition, TextPosition), to, copy| {
            let mut doc = TextDocument::from_text("one two\nthree four\nfive");
            doc.select(from.0, from.1);
            let moved = doc.move_selected_text(to, copy);
            let chosen = doc.selected_text();
            let text = doc.text();
            if moved {
                doc.undo();
                assert_eq!(doc.text(), "one two\nthree four\nfive", "one undo takes it back");
            }
            (moved, text, chosen)
        };
        let word = (at(0, 0), at(0, 4));
        let done = |text: &str, chosen: &str| (true, text.to_owned(), chosen.to_owned());
        assert_eq!(after(word, at(0, 7), false), done("twoone \nthree four\nfive", "one "));
        assert_eq!(after(word, at(1, 6), false), done("two\nthree one four\nfive", "one "));
        assert_eq!(after(word, at(1, 6), true), done("one two\nthree one four\nfive", "one "));
        let lines = (at(0, 4), at(1, 6));
        assert_eq!(after(lines, at(1, 10), false), done("one fourtwo\nthree \nfive", "two\nthree "));
        assert_eq!(after(lines, at(2, 0), false), done("one four\ntwo\nthree five", "two\nthree "));
        assert_eq!(after(lines, at(0, 0), false), done("two\nthree one four\nfive", "two\nthree "));
        assert!(!after(lines, at(1, 2), false).0, "it is there already");
    }

    #[test]
    fn pasted_lines_are_as_deep_as_the_caret() {
        let mut doc = TextDocument::from_text("fn a() {\n        \n}\nx");
        doc.move_to(at(1, 8), false);
        let deep = |text: &str| doc.as_deep_as_the_caret(text);
        assert_eq!(deep("    if x {\r\n        y();\r\n    }").unwrap(), "if x {\n            y();\n        }");
        assert_eq!(deep("if x {\n        y();\n    }").unwrap(), "if x {\n            y();\n        }");
        assert_eq!(deep("if x:\n    y()\n").unwrap(), "if x:\n            y()\n");
        assert_eq!(deep("a\n\nb").unwrap(), "a\n\n        b");
        assert_eq!(deep("if x {\n        y();\n    }\n    z();").unwrap(), "if x {\n            y();\n        }\n        z();");
        assert_eq!(deep("if x {\n    }").unwrap(), "if x {\n        }");
        assert_eq!(deep("y();\n    z();").unwrap(), "y();\n        z();");
        assert_eq!(deep("let x = foo\n        .bar();"), None, "it goes on with the line above");
        assert_eq!(deep("- a: 1\n  b: 2"), None);
        for further_out in ["return x;\n}", "a();\n    b();\n}", "if x {\n        y();\n    }\n}"] {
            assert_eq!(deep(further_out), None, "{further_out}");
        }
        assert_eq!(deep("one line"), None);
        doc.move_to(at(3, 1), false);
        assert_eq!(doc.as_deep_as_the_caret("a\n    b"), None);
    }
}
