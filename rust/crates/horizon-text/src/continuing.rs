//! What Enter takes along into the next line: the sign of an item of a list and of a quote in Markdown, and the sign of
//! a comment.

use super::{EditKind, TextDocument, TextPosition, leading_whitespace_len};

/// Where Enter goes on with what the line began with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Continues {
    /// Items of lists and quotes, as Markdown writes them.
    pub lists: bool,
    /// Comments for documentation, and others that Enter cuts in two.
    pub comments: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum GoesOn {
    /// The next line begins with this, its indentation included.
    With(String),
    /// The first line of a comment for documentation. `end` goes behind the new line and closes the comment.
    Closed { inside: String, end: String },
    /// An empty item has no next one. The line loses what it has from this column on, and there is no new line.
    Ends(usize),
}

/// The sign that a line of Markdown begins with.
struct Sign {
    /// Where the part begins that goes away when nothing is written behind it.
    begins: usize,
    /// Where the text behind it begins.
    ends: usize,
    /// What the next line begins with.
    next: String,
    /// It's the one of a list and not only of a quote.
    list: bool,
}

impl Sign {
    fn of(line: &str) -> Option<Self> {
        let indent = leading_whitespace_len(line);
        let mut quote = indent;
        while let Some(rest) = line[quote..].strip_prefix('>') {
            quote = line.len() - rest.trim_start_matches(' ').len();
        }
        let rest = &line[quote..];
        let digits = rest.len() - rest.trim_start_matches(|ch: char| ch.is_ascii_digit()).len();
        let sign = match digits {
            0 if rest.starts_with(['-', '*', '+']) => 1,
            1..=9 if rest[digits..].starts_with(['.', ')']) => digits + 1,
            _ => 0,
        };
        let gap = rest[sign..].len() - rest[sign..].trim_start_matches(' ').len();
        // `* * *` is a line across the page.
        let across = rest.chars().all(|ch| "-*_ ".contains(ch)) && rest.split_whitespace().count() > 2;
        if sign == 0 || gap == 0 || across {
            let next = line[..quote].to_owned();
            return (quote > indent).then_some(Self { begins: indent, ends: quote, next, list: false });
        }
        let mut next = line[..quote].to_owned();
        match rest[..digits].parse::<u32>() {
            Ok(number) => next.push_str(&format!("{}{}", number + 1, &rest[digits..sign + gap])),
            Err(_) => next.push_str(&rest[..sign + gap]),
        }
        let mut ends = quote + sign + gap;
        if ["[ ] ", "[x] ", "[X] "].iter().any(|done| line[ends..].starts_with(done)) {
            next.push_str("[ ] ");
            ends += 4;
        }
        let begins = if quote > indent { quote } else { 0 };
        Some(Self { begins, ends, next, list: true })
    }
}

/// The spaces that `text` begins with, or one if there is nothing else.
fn gap_of(text: &str) -> &str {
    if text.is_empty() { " " } else { &text[..leading_whitespace_len(text)] }
}

impl TextDocument {
    pub fn set_continues(&mut self, continues: Continues) {
        self.continues = continues;
    }

    /// Whether a line of Markdown is code between two lines of ```` ``` ````.
    pub fn is_in_fence(&self, line: usize) -> bool {
        let mut open: Option<(char, usize)> = None;
        for text in &self.lines[..line.min(self.lines.len())] {
            let text = text.trim_start();
            let Some(sign) = text.chars().next().filter(|ch| matches!(ch, '`' | '~')) else {
                continue;
            };
            let behind = text.trim_start_matches(sign);
            let long = text.len() - behind.len();
            match open {
                None if long >= 3 && !(sign == '`' && behind.contains('`')) => open = Some((sign, long)),
                Some((with, at_least)) if sign == with && long >= at_least && behind.trim().is_empty() => open = None,
                _ => {}
            }
        }
        open.is_some()
    }

    /// Whether the caret stands right behind the sign of an item, where Tab moves the whole item in.
    pub(super) fn is_behind_list_sign(&self) -> bool {
        let at = self.caret;
        self.continues.lists
            && !self.has_selection()
            && Sign::of(&self.lines[at.line]).is_some_and(|sign| sign.list && sign.ends == at.column)
            && !self.is_in_fence(at.line)
    }

    pub(super) fn goes_on(&self) -> Option<GoesOn> {
        let list = if self.continues.lists { self.list_goes_on() } else { None };
        list.or_else(|| if self.continues.comments { self.comment_goes_on() } else { None })
    }

    fn list_goes_on(&self) -> Option<GoesOn> {
        let (line, column) = (&self.lines[self.caret.line], self.caret.column);
        let sign = Sign::of(line).filter(|sign| sign.ends <= column && !self.is_in_fence(self.caret.line))?;
        let empty = line[sign.ends..].trim().is_empty();
        Some(if empty { GoesOn::Ends(sign.begins) } else { GoesOn::With(sign.next) })
    }

    fn comment_goes_on(&self) -> Option<GoesOn> {
        let line = &self.lines[self.caret.line];
        let (before, after) = line.split_at(self.caret.column);
        let indent = &line[..leading_whitespace_len(line)];
        let text = before.strip_prefix(indent)?;
        let single = self.line_comment.as_str();
        if single != self.block_comment.0
            && let Some(last) = single.chars().next_back()
            && let Some(rest) = text.strip_prefix(single)
        {
            let more = rest.len() - rest.trim_start_matches(last).len();
            let slashes = single == "//";
            let inner = slashes && more == 0 && rest.starts_with('!');
            let sign = single.len() + more + usize::from(inner);
            // `///` and `//!` are for documentation, and more of them are a line across the file.
            let documents = slashes && sign == 3;
            if slashes && more > 1 || !documents && after.trim().is_empty() {
                return None;
            }
            return Some(GoesOn::With(format!("{indent}{}{}", &text[..sign], gap_of(&text[sign..]))));
        }
        if self.block_comment.0 != "/*" {
            return None;
        }
        if let Some(rest) = text.strip_prefix("/**") {
            if rest.contains("*/") || rest.starts_with(['*', '/']) {
                return None;
            }
            let inside = format!("{indent} * ");
            let next = self.lines.get(self.caret.line + 1).map_or("", |next| next.trim_start());
            let end = match after.trim() {
                "" if next.starts_with('*') => return Some(GoesOn::With(inside)),
                "" => "*/",
                closing if closing.starts_with("*/") => closing,
                _ => return Some(GoesOn::With(inside)),
            };
            return Some(GoesOn::Closed { end: format!("{indent} {end}"), inside });
        }
        let behind = text.strip_prefix('*').filter(|_| self.is_in_starred_comment(self.caret.line))?;
        Some(GoesOn::With(if text.contains("*/") {
            // The code goes on as deep as the `/**`, whose signs stand one further in.
            indent.strip_suffix(' ').unwrap_or(indent).to_owned()
        } else if after.trim_start().starts_with("*/") {
            indent.to_owned()
        } else {
            format!("{indent}*{}", gap_of(behind))
        }))
    }

    /// Whether every line above `line` begins with `*` up to one that opens a comment.
    fn is_in_starred_comment(&self, line: usize) -> bool {
        for above in self.lines[..line].iter().rev() {
            let above = above.trim_start();
            if above.contains("*/") || !above.starts_with(['*', '/']) {
                return false;
            }
            if above.starts_with('/') {
                return above.starts_with("/*");
            }
        }
        false
    }

    /// Does what [`goes_on`](Self::goes_on) said, in the undo step that has begun.
    pub(super) fn go_on(&mut self, how: &GoesOn) {
        let at = self.caret;
        let whole = self.lines[at.line].len();
        self.caret = match how {
            GoesOn::With(begin) => {
                let spaces = leading_whitespace_len(&self.lines[at.line][at.column..]);
                self.cut_from_line(at.line, at.column, at.column + spaces);
                self.insert_raw(at, &format!("\n{begin}"))
            }
            GoesOn::Closed { inside, end } => {
                self.cut_from_line(at.line, at.column, whole);
                let caret = self.insert_raw(at, &format!("\n{inside}"));
                let _ = self.insert_raw(caret, &format!("\n{end}"));
                caret
            }
            GoesOn::Ends(from) => {
                self.cut_from_line(at.line, *from, whole);
                TextPosition::new(at.line, *from)
            }
        };
        self.anchor = self.caret;
        self.preferred_column = self.grapheme_column(self.caret);
        self.last_kind = EditKind::Other;
        self.touch();
    }

    fn cut_from_line(&mut self, line: usize, from: usize, to: usize) {
        if from < to {
            self.note_mutation(line, 1, 1);
            self.record_single_line(line);
            self.lines[line].replace_range(from..to, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text after Enter at the `|`, with a `|` where the caret is then.
    fn enter(text: &str, comments: (&str, &str)) -> String {
        let at = text.find('|').expect("a caret");
        let line = text[..at].matches('\n').count();
        let column = at - text[..at].rfind('\n').map_or(0, |end| end + 1);
        let mut doc = TextDocument::from_text(&text.replacen('|', "", 1));
        doc.set_line_comment(comments.0);
        doc.set_block_comment(comments.1, "*/");
        doc.set_continues(Continues { lists: comments.0 == "<!--", comments: true });
        doc.move_to(TextPosition::new(line, column), false);
        let before = doc.text();
        doc.new_line();
        let mut lines = doc.lines().to_vec();
        lines[doc.caret().line].insert(doc.caret().column, '|');
        doc.undo();
        assert_eq!(doc.text(), before, "one undo takes it back");
        lines.join("\n")
    }

    #[test]
    fn enter_begins_the_next_item_of_a_list() {
        for (before, after) in [
            ("- one|", "- one\n- |"),
            ("  * one|", "  * one\n  * |"),
            ("- one| two", "- one\n- |two"),
            ("- |one", "- \n- |one"),
            ("9. one|", "9. one\n10. |"),
            ("1) one|", "1) one\n2) |"),
            ("- [x] done|", "- [x] done\n- [ ] |"),
            ("> said|", "> said\n> |"),
            (">> - said|", ">> - said\n>> - |"),
            // An empty item ends the list.
            ("- one\n- |", "- one\n|"),
            ("- one\n    - |", "- one\n|"),
            ("- [ ] |", "|"),
            ("> - |", "> |"),
            ("> |", "|"),
            // None of these is an item.
            ("|- one", "\n|- one"),
            ("-one|", "-one\n|"),
            ("* * *|", "* * *\n|"),
            ("---|", "---\n|"),
            ("2026 was|", "2026 was\n|"),
            ("```\n- one|", "```\n- one\n|"),
            ("```\na\n```\n- one|", "```\na\n```\n- one\n- |"),
        ] {
            assert_eq!(enter(before, ("<!--", "<!--")), after, "{before}");
        }
    }

    #[test]
    fn tab_behind_the_sign_moves_the_item_in() {
        let mut doc = TextDocument::from_text("- one\n- ");
        doc.move_to(TextPosition::new(1, 2), false);
        doc.set_continues(Continues { lists: true, comments: false });
        doc.indent_lines();
        assert_eq!((doc.text().as_str(), doc.caret().column), ("- one\n    - ", 6));
        doc.move_to(TextPosition::new(0, 3), false);
        doc.indent_lines();
        assert_eq!(doc.lines()[0], "- o ne", "in the text it's an ordinary tab");
    }

    #[test]
    fn enter_goes_on_with_a_comment() {
        for (before, after) in [
            ("    /// What|", "    /// What\n    /// |"),
            ("///|", "///\n/// |"),
            ("//! What| it is", "//! What\n//! |it is"),
            ("///     code|", "///     code\n///     |"),
            ("// one| two", "// one\n// |two"),
            // The end of an ordinary comment is the end of it.
            ("// one|", "// one\n|"),
            ("//////|", "//////\n|"),
            ("a(); // one| two", "a(); // one\n|two"),
            ("/**|", "/**\n * |\n */"),
            ("  /**|*/", "  /**\n   * |\n   */"),
            ("/** One| */", "/** One\n * |\n */"),
            ("/**|\n * one\n */", "/**\n * |\n * one\n */"),
            ("/**\n * one|\n */", "/**\n * one\n * |\n */"),
            ("/**\n * one\n */|", "/**\n * one\n */\n|"),
            ("/** one */|", "/** one */\n|"),
            ("a\n * b|", "a\n * b\n |"),
        ] {
            assert_eq!(enter(before, ("//", "/*")), after, "{before}");
        }
        assert_eq!(enter("## one| two", ("#", "")), "## one\n## |two");
        assert_eq!(enter("# one|", ("#", "")), "# one\n|");
        assert_eq!(enter("/**|", ("/*", "/*")), "/**\n * |\n */", "in CSS, which has no other comment");
    }

    #[test]
    fn every_caret_goes_on_by_itself() {
        let mut doc = TextDocument::from_text("- one\n1. two");
        doc.set_continues(Continues { lists: true, comments: false });
        doc.move_to(TextPosition::new(0, 5), false);
        doc.add_caret(TextPosition::new(1, 6));
        doc.new_line();
        assert_eq!(doc.text(), "- one\n- \n1. two\n2. ");
    }
}
