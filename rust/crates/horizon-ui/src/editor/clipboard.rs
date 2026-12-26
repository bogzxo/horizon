//! Copying, cutting and pasting. With nothing selected it is about the whole line.
use std::cell::RefCell;

use horizon_text::TextEdit;

use super::*;
use crate::Theme;

thread_local! {
    /// What an editor copied last as whole lines. The clipboard itself doesn't say that they were.
    static LINES: RefCell<String> = const { RefCell::new(String::new()) };
}

impl CodeEditor {
    fn anything_selected(&self) -> bool {
        self.doc.selections().iter().any(|at| at.caret != at.anchor)
    }

    /// What copying takes: the selected text, or the lines of the carets when nothing is selected.
    pub fn text_to_copy(&self) -> String {
        let selected = self.anything_selected();
        let text = if selected {
            self.doc.selected_text_of_every()
        } else {
            self.doc.text_of_caret_lines()
        };
        LINES.with_borrow_mut(|lines| {
            lines.clear();
            if !selected {
                lines.push_str(&text);
            }
        });
        text
    }

    /// What [`CodeEditor::text_to_copy`] gives, as HTML with the colours the code has here, for a mail or a document.
    pub fn html_to_copy(&self, theme: &Theme) -> String {
        let mut parts: Vec<(TextPosition, TextPosition)> = Vec::new();
        let mut carets = self.doc.selections();
        carets.sort_unstable_by_key(|at| (at.start(), at.end()));
        if self.anything_selected() {
            parts.extend(carets.iter().filter(|at| at.caret != at.anchor).map(|at| (at.start(), at.end())));
        } else {
            let whole = |line: usize| (TextPosition::new(line, 0), TextPosition::new(line, self.doc.line_at(line).len()));
            parts.extend(carets.iter().map(|at| whole(at.caret.line)));
            parts.dedup();
        }
        let field = self.background.unwrap_or(theme.background);
        let ink = theme.syntax_ink(field);
        // Few programs know a colour that is partly transparent, so it is mixed with what is behind it.
        let hex = |color: Color| field.lerp(color.with_alpha(1.0), color.a).with_alpha(1.0).to_hex();
        let mut html = format!(
            "<div style=\"color: {}; background-color: {}; font-family: Consolas, 'Courier New', monospace; white-space: pre;\">",
            hex(theme.text),
            field.with_alpha(1.0).to_hex(),
        );
        let cache = self.cache.borrow();
        let mut spans = Vec::new();
        for (start, end) in parts {
            for line in start.line..=end.line {
                let text = self.doc.line_at(line);
                let from = if line == start.line { start.column } else { 0 };
                let to = if line == end.line { end.column } else { text.len() };
                super::overlays::merged_line_spans(self.line_spans(line), &cache.semantic_index, line, text, &mut spans);
                html.push_str("<div>");
                let mut at = from;
                for span in &spans {
                    let (first, last) = (span.start.clamp(at, to), span.end().clamp(at, to));
                    if first < last {
                        push_escaped(&mut html, &text[at..first]);
                        html.push_str(&format!("<span style=\"color: {};\">", hex(ink.color(span.kind))));
                        push_escaped(&mut html, &text[first..last]);
                        html.push_str("</span>");
                        at = last;
                    }
                }
                push_escaped(&mut html, &text[at..to]);
                html.push_str(if from == to { "<br></div>" } else { "</div>" });
            }
        }
        html.push_str("</div>");
        html
    }

    /// Takes out what [`CodeEditor::text_to_copy`] gives, and gives it.
    pub fn cut_text(&mut self) -> String {
        let text = self.text_to_copy();
        if self.anything_selected() {
            self.edit_linked(|doc| doc.insert(""));
        } else {
            self.doc.delete_lines();
        }
        self.after_edit();
        text
    }

    /// Puts a copied text in. Whole lines go above the line of the caret, which stays where it is.
    pub fn paste_text(&mut self, text: &str) {
        let lines = LINES.with_borrow(|lines| {
            let mut copied = lines.lines();
            !lines.is_empty() && text.lines().all(|line| copied.next() == Some(line)) && {
                copied.next().is_none() && text.ends_with('\n')
            }
        });
        let at = self.doc.caret();
        if lines && !self.anything_selected() && !self.doc.has_extra_carets() {
            let start = TextPosition::new(at.line, 0);
            let edit = TextEdit {
                start,
                end: start,
                text: text.replace("\r\n", "\n"),
            };
            let count = text.lines().count();
            if self.doc.apply_edits(&[edit]) {
                let to = TextPosition::new(at.line + count, at.column);
                self.doc.move_to(to, false);
            }
        } else {
            let other = self.as_link(text).or_else(|| self.doc.as_deep_as_the_caret(text));
            self.edit_linked(|doc| doc.insert(other.as_deref().unwrap_or(text)));
        }
        self.after_edit();
    }

    /// In Markdown an address that is pasted over some words becomes their link.
    fn as_link(&self, text: &str) -> Option<String> {
        let is_address = |text: &str| ["https://", "http://", "mailto:"].iter().any(|begin| text.starts_with(begin));
        let (address, start, end) = (text.trim(), self.doc.selection_start(), self.doc.selection_end());
        if !self.is_markdown() || self.doc.has_extra_carets() || start.line != end.line || start == end {
            return None;
        }
        let before = &self.doc.line_at(start.line)[..start.column];
        let words = self.doc.selected_text();
        // Within the brackets of a link the address is meant to stand alone, and in code too.
        let alone = before.ends_with(['(', '<']) || before.matches('`').count() % 2 == 1;
        if !is_address(address)
            || address.contains(char::is_whitespace)
            || alone
            || is_address(&words)
            || words.trim().is_empty()
            || words.contains(['[', ']'])
            || self.doc.is_in_fence(start.line)
        {
            return None;
        }
        let even = address.matches('(').count() == address.matches(')').count();
        Some(if even { format!("[{words}]({address})") } else { format!("[{words}](<{address}>)") })
    }

    pub(super) fn after_edit(&mut self) {
        self.sync_snippet_after_edit();
        self.reconcile_folds();
    }
}
fn push_escaped(html: &mut String, text: &str) {
    for letter in text.chars() {
        match letter {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            letter => html.push(letter),
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_syntax::SyntaxKind;

    use super::*;

    #[test]
    fn an_address_over_words_of_markdown_becomes_their_link() {
        let paste = |line: &str, words: &str, text: &str| {
            let mut ed = CodeEditor::new(line);
            ed.set_language(Language::Markdown);
            let at = line.find(words).expect("the words");
            ed.document_mut().select(TextPosition::new(0, at), TextPosition::new(0, at + words.len()));
            ed.paste_text(text);
            ed.document().text()
        };
        let page = "https://example.org/a_(b)";
        assert_eq!(paste("see the guide", "the guide", page), "see [the guide](https://example.org/a_(b))");
        assert_eq!(paste("see it", "it", " https://example.org/a)\n"), "see [it](<https://example.org/a)>)");
        for (line, words) in [("[a](b)", "b"), ("`a b`", "a b"), ("http://a.b", "http://a.b"), ("[a]", "[a]")] {
            assert_eq!(paste(line, words, page), line.replacen(words, page, 1), "{line}");
        }
        assert_eq!(paste("see it", "it", "two words"), "see two words");
    }

    #[test]
    fn code_is_copied_with_its_colours() {
        let mut editor = CodeEditor::new("let a = \"<b> & c\";\n\nlet d = 1;\n");
        editor.set_language(Language::Rust);
        editor.document_mut().select(TextPosition::new(0, 4), TextPosition::new(2, 3));
        let theme = Theme::default();
        let html = editor.html_to_copy(&theme);
        // Without the marks it is what is selected.
        let mut plain = String::new();
        let mut inside = false;
        for letter in html.replace("</div>", "\n").chars() {
            match letter {
                '<' => inside = true,
                '>' if inside => inside = false,
                letter if !inside => plain.push(letter),
                _ => {}
            }
        }
        let plain = plain.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        assert_eq!(plain.trim_end(), editor.document().selected_text());
        let ink = theme.syntax_ink(theme.background);
        for (kind, text) in [(SyntaxKind::Text, "\"&lt;b&gt; &amp; c\""), (SyntaxKind::Keyword, "let")] {
            let of = format!("<span style=\"color: {};\">{text}</span>", ink.color(kind).to_hex());
            assert!(html.contains(&of), "{of} isn't in {html}");
        }
        // With nothing selected it is the line, as with the ordinary copy.
        editor.document_mut().move_to(TextPosition::new(2, 1), false);
        let html = editor.html_to_copy(&theme);
        assert_eq!(html.matches("<div>").count(), 1);
        assert!(html.contains("let") && !html.contains("&lt;b"));
    }
}
