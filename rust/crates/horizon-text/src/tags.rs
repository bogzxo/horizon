//! The names of an opening and a closing tag that belong together: whoever types in one of them changes both.

use super::{TextDocument, TextPosition};
use std::ops::Range;

/// How many lines are looked at for the other tag. It is done for each letter typed into a name.
const LINES: usize = 10_000;

/// The name of a tag that the caret is in and the same name in the tag that belongs to it, before an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedTag {
    line: usize,
    name: Range<usize>,
    /// The line of the name as it was, and how many lines there were.
    before: String,
    lines: usize,
    /// Where the other name begins.
    other: TextPosition,
}

struct Tag {
    /// Where its name begins.
    name: TextPosition,
    closes: bool,
    /// `<br/>`, which nothing closes.
    alone: bool,
}

fn is_name_char(ch: char) -> bool {
    ch.is_alphanumeric() || "-_.:".contains(ch)
}

fn is_name(name: &str) -> bool {
    name.chars().all(is_name_char) && name.chars().next().is_none_or(char::is_alphabetic)
}

impl TextDocument {
    /// The tag that belongs to the one with the caret in its name. In `script`, which is only asked when
    /// the caret is in a name, `<` also compares and names a type, and right behind a word it begins no tag.
    pub fn linked_tag(&self, script: impl FnOnce() -> bool) -> Option<LinkedTag> {
        let (start, end) = (self.selection_start(), self.selection_end());
        if self.has_extra_carets() || start.line != end.line {
            return None;
        }
        let line = &self.lines[start.line];
        let from = line[..start.column].trim_end_matches(is_name_char).len();
        let to = line.len() - line[end.column..].trim_start_matches(is_name_char).len();
        let name = &line[from..to];
        let closes = line[..from].ends_with("</");
        let ahead = line[..from].strip_suffix(if closes { "</" } else { "<" })?;
        if !is_name(name) {
            return None;
        }
        let script = script();
        if !closes && script && follows_a_word(ahead) {
            return None;
        }
        let own = TextPosition::new(start.line, from);
        let other = if closes { self.tag_opened_before(name, own, script)? } else { self.tag_closed_after(name, own, script)? };
        Some(LinkedTag { line: start.line, name: from..to, before: line.to_string(), lines: self.lines.len(), other })
    }

    /// Gives the other tag the name that this one has after an edit. It belongs to the edit and is undone with it. When
    /// anything else than the name was changed nothing happens.
    pub fn rename_linked_tag(&mut self, link: &LinkedTag) {
        let Range { start, end } = link.name.clone();
        let (old, behind) = (&link.before[start..end], &link.before[end..]);
        if self.lines.len() != link.lines || self.has_extra_carets() {
            return;
        }
        let line = &self.lines[link.line];
        let Some(name) = line.strip_prefix(&link.before[..start]).and_then(|rest| rest.strip_suffix(behind)) else {
            return;
        };
        if name == old || !is_name(name) {
            return;
        }
        let name = name.to_owned();
        let mut other = link.other;
        if other.line == link.line && other.column > start {
            other.column = other.column + name.len() - old.len();
        }
        let last = TextPosition::new(other.line, other.column + old.len());
        if self.lines[other.line].get(other.column..last.column) != Some(old) {
            return;
        }
        let moved = |at: TextPosition| {
            let behind = at.line == other.line && at.column >= last.column;
            TextPosition::new(at.line, if behind { at.column + name.len() - old.len() } else { at.column })
        };
        let (caret, anchor, kind) = (moved(self.caret), moved(self.anchor), self.last_kind);
        self.delete_raw(other, last);
        let _ = self.insert_raw(other, &name);
        (self.caret, self.anchor) = (caret, anchor);
        self.touch();
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = kind;
    }

    fn tag_closed_after(&self, name: &str, own: TextPosition, script: bool) -> Option<TextPosition> {
        let (mut at, alone) = self.end_of_tag(TextPosition::new(own.line, own.column + name.len()), script);
        if alone {
            return None;
        }
        let mut inside = 0;
        while let Some(tag) = self.next_tag(&mut at, name, own.line + LINES, script) {
            match (tag.closes, inside) {
                (true, 0) => return Some(tag.name),
                (true, _) => inside -= 1,
                (false, _) => inside += usize::from(!tag.alone),
            }
        }
        None
    }

    fn tag_opened_before(&self, name: &str, own: TextPosition, script: bool) -> Option<TextPosition> {
        let mut at = TextPosition::new(own.line.saturating_sub(LINES), 0);
        let mut open = Vec::new();
        while let Some(tag) = self.next_tag(&mut at, name, own.line, script) {
            if tag.closes {
                let begins = open.pop();
                if tag.name == own {
                    return begins;
                }
            } else if !tag.alone {
                open.push(tag.name);
            }
        }
        None
    }

    /// The next tag with this name from `at` on, which goes on to its end.
    fn next_tag(&self, at: &mut TextPosition, name: &str, last_line: usize, script: bool) -> Option<Tag> {
        while at.line < self.lines.len() && at.line <= last_line {
            let line = &self.lines[at.line];
            let Some(found) = line[at.column..].find('<') else {
                *at = TextPosition::new(at.line + 1, 0);
                continue;
            };
            let (ahead, tag) = line.split_at(at.column + found);
            let here = TextPosition::new(at.line, ahead.len());
            if tag.starts_with("<!--") {
                *at = self.behind("-->", here)?;
                continue;
            }
            let closes = tag.starts_with("</");
            let begins = 1 + usize::from(closes);
            let rest = &tag[begins..];
            let whole = rest.trim_start_matches(is_name_char);
            let found = &rest[..rest.len() - whole.len()];
            *at = TextPosition::new(here.line, here.column + begins + found.len());
            if !closes && script && follows_a_word(ahead) || name.is_empty() && !whole.starts_with('>') {
                continue;
            }
            // What a page has in its scripts and styles isn't part of the page.
            let raw = ["script", "style"].into_iter().find(|raw| !script && !closes && *raw == found && *raw != name);
            if let Some(raw) = raw {
                *at = self.behind(&format!("</{raw}"), *at)?;
            } else if found == name {
                let name = TextPosition::new(here.line, here.column + begins);
                let (end, alone) = self.end_of_tag(*at, script);
                *at = end;
                return Some(Tag { name, closes, alone });
            }
        }
        None
    }

    fn behind(&self, what: &str, from: TextPosition) -> Option<TextPosition> {
        let mut column = from.column;
        for line in from.line..self.lines.len() {
            if let Some(found) = self.lines[line][column..].find(what) {
                return Some(TextPosition::new(line, column + found + what.len()));
            }
            column = 0;
        }
        None
    }

    /// Where a tag ends that `at` is in, behind its `>`, and whether it closes itself. The next `<` ends one that somebody
    /// is still writing.
    fn end_of_tag(&self, at: TextPosition, script: bool) -> (TextPosition, bool) {
        let (mut quote, mut braces, mut before) = (None, 0usize, ' ');
        for line in at.line..self.lines.len().min(at.line + LINES) {
            let from = if line == at.line { at.column } else { 0 };
            for (column, ch) in self.lines[line][from..].char_indices() {
                let here = TextPosition::new(line, from + column);
                match ch {
                    _ if quote.is_some() => quote = quote.filter(|&open| open != ch),
                    '"' | '\'' => quote = Some(ch),
                    '`' if script => quote = Some(ch),
                    '{' if script => braces += 1,
                    '}' if script => braces = braces.saturating_sub(1),
                    _ if braces > 0 => {}
                    '>' => return (TextPosition::new(line, here.column + 1), before == '/'),
                    '<' => return (here, false),
                    _ => {}
                }
                before = ch;
            }
        }
        (self.end_position(), false)
    }
}

fn follows_a_word(ahead: &str) -> bool {
    ahead.chars().next_back().is_some_and(|ch| super::is_word_char(ch) || ch == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edits a text at `|`, and says what there is then, with the caret in it.
    fn edited(text: &str, script: bool, edit: impl Fn(&mut TextDocument)) -> String {
        let mut doc = at_the_mark(text);
        let link = doc.linked_tag(|| script);
        edit(&mut doc);
        if let Some(link) = link {
            doc.rename_linked_tag(&link);
        }
        marked(&doc)
    }

    fn at_the_mark(text: &str) -> TextDocument {
        let at = text.find('|').expect("a caret");
        let line = text[..at].matches('\n').count();
        let column = at - text[..at].rfind('\n').map_or(0, |end| end + 1);
        let mut doc = TextDocument::from_text(&text.replace('|', ""));
        doc.move_to(TextPosition::new(line, column), false);
        doc
    }

    fn marked(doc: &TextDocument) -> String {
        let caret = doc.caret();
        let mut lines: Vec<String> = doc.text().split('\n').map(str::to_owned).collect();
        lines[caret.line].insert(caret.column, '|');
        lines.join("\n")
    }

    fn type_x(doc: &mut TextDocument) {
        doc.type_char('x');
    }

    #[test]
    fn both_tags_get_the_name_that_is_typed_into_one() {
        for (text, wanted) in [
            ("<b|>one</b>", "<bx|>one</bx>"),
            ("<b>one</b|>", "<bx>one</bx|>"),
            ("<|b>one</b>", "<x|b>one</xb>"),
            ("<div|>\n  <div>a</div>\n</div>", "<divx|>\n  <div>a</div>\n</divx>"),
            ("<div>\n  <div>a</div>\n</div|>", "<divx>\n  <div>a</div>\n</divx|>"),
            ("<div>\n  <div>a</div|>\n</div>", "<div>\n  <divx>a</divx|>\n</div>"),
            ("<p|><!-- </p> --><p/>a</p>", "<px|><!-- </p> --><p/>a</px>"),
            ("<p| title=\"a > b\">a</p>", "<px| title=\"a > b\">a</px>"),
            ("<p|><script>if (a </p>/) {}</script></p>", "<px|><script>if (a </p>/) {}</script></px>"),
            ("<|>a</>", "<x|>a</x>"),
        ] {
            assert_eq!(edited(text, false, type_x), wanted, "{text}");
        }
    }

    #[test]
    fn a_tag_without_another_and_anything_but_a_name_stay_alone() {
        for (text, wanted) in [
            ("<b|>one</i>", "<bx|>one</i>"),
            ("<b|/>one</b>", "<bx|/>one</b>"),
            ("<b i|>one</b>", "<b ix|>one</b>"),
            ("<b>on|e</b>", "<b>onx|e</b>"),
            ("<b>one</b> b|", "<b>one</b> bx|"),
        ] {
            assert_eq!(edited(text, false, type_x), wanted, "{text}");
        }
        assert_eq!(edited("<b|>one</b>", false, |doc| doc.type_char(' ')), "<b |>one</b>");
        assert_eq!(edited("<b|>one</b>", false, |doc| doc.type_char('\n')), "<b\n|>one</b>");
    }

    #[test]
    fn a_name_can_be_deleted_and_written_anew() {
        assert_eq!(edited("<b|>one</b>", false, TextDocument::backspace), "<|>one</>");
        assert_eq!(edited("<|b>one</b>", false, TextDocument::delete), "<|>one</>");
        let select = |doc: &mut TextDocument| {
            doc.select(TextPosition::new(0, 1), TextPosition::new(0, 4));
            let link = doc.linked_tag(|| false).expect("the whole name is selected");
            doc.type_char('p');
            doc.rename_linked_tag(&link);
        };
        assert_eq!(edited("<div|>one</div>", false, |_| {}), "<div|>one</div>");
        let mut doc = at_the_mark("<div|>one</div>");
        select(&mut doc);
        assert_eq!(marked(&doc), "<p|>one</p>");
    }

    #[test]
    fn one_step_back_undoes_both() {
        let mut doc = at_the_mark("<b>one</b|>");
        for ch in "old".chars() {
            let link = doc.linked_tag(|| false).expect("a name");
            doc.type_char(ch);
            doc.rename_linked_tag(&link);
        }
        assert_eq!(marked(&doc), "<bold>one</bold|>");
        doc.undo();
        assert_eq!(marked(&doc), "<b>one</b|>");
        assert_eq!(doc.caret_count(), 1);
        doc.redo();
        assert_eq!(marked(&doc), "<bold>one</bold|>");
    }

    #[test]
    fn code_between_and_inside_tags_is_no_tag() {
        for (text, wanted) in [
            ("a = <A| on={() => b > 1}>{x as Array<A>}</A>", "a = <Ax| on={() => b > 1}>{x as Array<A>}</Ax>"),
            ("f<A|>(b); </A>", "f<Ax|>(b); </A>"),
        ] {
            assert_eq!(edited(text, true, type_x), wanted, "{text}");
        }
    }
}
