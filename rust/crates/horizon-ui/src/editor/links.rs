//! A click with Ctrl, on a Mac with Command, opens the address in the text or goes to where a name comes from. With Alt
//! as well that comes up beside this text. What it would lead to is underlined as long as the key is held.

use horizon_core::{Rect, Vec2};
use horizon_graphics::Canvas;
use horizon_input::Modifiers;
use horizon_syntax::{Language, SyntaxKind};
use horizon_terminal::problems::links;
use horizon_text::TextPosition;

use super::CodeEditor;
use super::shaped::Row;
use crate::Theme;
use crate::editor_services::TextRange;

/// The action of such a click on a name. The caret is in the name then.
pub const GO_TO_DEFINITION: &str = "code.definition";
/// The same with Alt, for a definition beside this text.
pub const DEFINITION_BESIDE: &str = "code.definition_beside";
/// How the action of such a click on an address begins. The address follows, in Markdown also the one of a file beside
/// this one.
pub const OPEN_ADDRESS: &str = "code.open:";

/// A line longer than this is no text that somebody wrote an address in.
const LONG: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CodeLink {
    range: TextRange,
    /// `None` for a name.
    address: Option<String>,
    beside: bool,
}

impl CodeLink {
    pub(super) fn action(self) -> String {
        let definition = if self.beside { DEFINITION_BESIDE } else { GO_TO_DEFINITION };
        self.address.map_or_else(|| definition.to_owned(), |address| format!("{OPEN_ADDRESS}{address}"))
    }
}

/// The address in a line that `column` touches, with where it begins and ends.
fn address_at(line: &str, column: usize, markdown: bool) -> Option<(usize, usize, String)> {
    if line.len() > LONG {
        return None;
    }
    let letter = line[..column].chars().count();
    let place = |letter: usize| line.char_indices().nth(letter).map_or(line.len(), |(at, _)| at);
    let nobody = |_: &str| false;
    let found = links::find(line, None, Some(&nobody)).into_iter().find(|link| (link.from..=link.to).contains(&letter));
    if let Some(link) = found {
        return Some((place(link.from), place(link.to), link.target));
    }
    // `[words](address "title")`
    line.match_indices("](").filter(|_| markdown).find_map(|(at, _)| {
        let from = at + 2;
        let to = from + line[from..].find([')', ' '])?;
        let address = line[from..to].trim_matches(['<', '>']);
        (from < to && (from..=to).contains(&column)).then(|| (from, to, address.to_owned()))
    })
}

impl CodeEditor {
    fn link_at(&self, point: Vec2, beside: bool) -> Option<CodeLink> {
        let at = self.text_position_over(point)?;
        let line = self.doc.line_at(at.line);
        let markdown = self.is_markdown();
        if let Some((from, to, address)) = address_at(line, at.column, markdown) {
            let range = TextRange::new(TextPosition::new(at.line, from), TextPosition::new(at.line, to));
            return Some(CodeLink { range, address: Some(address), beside });
        }
        let data = matches!(
            self.language,
            Language::Json | Language::Toml | Language::Ini | Language::Diff | Language::Html | Language::Xml
        );
        if markdown || data || self.plain_text {
            return None;
        }
        let range = self.word_range_at(at)?;
        let start = range.start.column;
        let kind = self.line_spans(at.line).iter().find(|span| span.start <= start && start < span.end()).map(|span| span.kind);
        // In these a text names a file to import.
        let imports = matches!(self.language, Language::JavaScript | Language::TypeScript);
        let leads_nowhere = match kind {
            Some(SyntaxKind::Comment | SyntaxKind::Number | SyntaxKind::Keyword | SyntaxKind::Control | SyntaxKind::Escape) => true,
            Some(SyntaxKind::Text) => !imports,
            _ => line[start..].starts_with(|ch: char| ch.is_ascii_digit()),
        };
        (!leads_nowhere).then_some(CodeLink { range, address: None, beside })
    }

    /// Whether another part of the text is underlined now that the pointer is at `point` with these keys held.
    pub(super) fn follow_link(&mut self, point: Vec2, held: Modifiers) -> bool {
        let link = if held.primary() && !held.shift { self.link_at(point, held.alt) } else { None };
        let changed = link != self.link;
        self.link = link;
        changed
    }

    /// Whether something there leads somewhere with these keys held.
    pub(super) fn press_link(&mut self, point: Vec2, held: Modifiers) -> bool {
        self.follow_link(point, held);
        self.pressed_link.clone_from(&self.link);
        self.pressed_link.is_some()
    }

    /// The button is up again. What the click leads to, if it was one and not the beginning of a selection.
    pub(super) fn release_link(&mut self, point: Vec2) -> Option<String> {
        let pressed = self.pressed_link.take()?;
        let same = !self.doc.has_selection() && self.link_at(point, pressed.beside).as_ref() == Some(&pressed);
        self.link = None;
        same.then(|| pressed.action())
    }

    pub(super) fn paint_link(&self, canvas: &mut Canvas, line: usize, seen: (usize, usize), row: &Row, foot: f32, theme: &Theme) {
        let Some(link) = self.link.as_ref().filter(|link| link.range.start.line == line) else {
            return;
        };
        let (from, to) = (link.range.start.column.max(seen.0), link.range.end.column.min(seen.1));
        if from < to {
            for (x, width) in row.boxes(from, to) {
                canvas.fill_rect(Rect::new(x, foot - 2.0, width, 1.0), theme.link());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Font;
    use horizon_input::{Event, InputEvent, MouseButton, Phase, Pointer};

    use super::*;
    use crate::{Action, EventCtx, Widget};

    fn held() -> Modifiers {
        Modifiers { control: !cfg!(target_os = "macos"), super_key: cfg!(target_os = "macos"), ..Modifiers::default() }
    }

    fn painted(text: &str, language: Language) -> CodeEditor {
        let mut editor = CodeEditor::new(text);
        editor.set_language(language);
        let bounds = Rect::new(0.0, 0.0, 900.0, 300.0);
        editor.paint(&mut crate::Paint {
            canvas: &mut Canvas::new(),
            font: &Font::mono(),
            theme: &Theme::dark(),
            bounds,
            viewport: bounds,
            scale: 1.0,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        editor
    }

    /// The middle of a letter of the first line.
    fn over(editor: &CodeEditor, column: usize) -> Vec2 {
        let place = |column| editor.place_of(TextPosition::new(0, column)).expect("it is in view").center();
        (place(column) + place(column + 1)) * 0.5
    }

    /// What a click on the first `on` leads to.
    fn click(text: &str, language: Language, on: &str, held: Modifiers) -> Option<String> {
        let mut editor = painted(text, language);
        let at = over(&editor, text.find(on).expect("it is in the text"));
        editor.press_link(at, held);
        editor.release_link(at)
    }

    #[test]
    fn a_click_with_the_key_leads_to_an_address_or_to_a_name() {
        let rust = "let one = two(3); // see https://example.org/a_(b)/c, too";
        let address = Some("code.open:https://example.org/a_(b)/c".to_owned());
        for on in ["https", "example", "(b)", "c, too"] {
            assert_eq!(click(rust, Language::Rust, on, held()), address, "{on}");
        }
        for on in ["one", "two"] {
            assert_eq!(click(rust, Language::Rust, on, held()).as_deref(), Some(GO_TO_DEFINITION), "{on}");
        }
        for on in ["let", "3", "see", "= ", ", too"] {
            assert_eq!(click(rust, Language::Rust, on, held()), None, "{on}");
        }
        assert_eq!(click(rust, Language::Rust, "one", Modifiers::default()), None, "without the key");
        let with_shift = Modifiers { shift: true, ..held() };
        assert_eq!(click(rust, Language::Rust, "one", with_shift), None);
        let with_alt = Modifiers { alt: true, ..held() };
        assert_eq!(click(rust, Language::Rust, "one", with_alt).as_deref(), Some(DEFINITION_BESIDE));
        assert_eq!(click(rust, Language::Rust, "https", with_alt), address, "an address is the same with Alt");

        let page = "See [the guide](docs/guide.md) and more.";
        assert_eq!(click(page, Language::Markdown, "docs", held()).as_deref(), Some("code.open:docs/guide.md"));
        assert_eq!(click(page, Language::Markdown, "more", held()), None);
        assert_eq!(click("import a from './two';", Language::TypeScript, "two", held()).as_deref(), Some(GO_TO_DEFINITION));
    }

    #[test]
    fn a_click_with_the_key_right_after_another_one_leads_there_too() {
        let mut editor = painted("one two", Language::Rust);
        let (bounds, at) = (Rect::new(0.0, 0.0, 900.0, 300.0), over(&editor, 1));
        let mut said = Vec::new();
        for (time, phase, modifiers) in [
            (1.0, Phase::Down, Modifiers::default()),
            (1.1, Phase::Up, Modifiers::default()),
            (1.2, Phase::Down, held()),
            (1.3, Phase::Up, held()),
        ] {
            let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::mono());
            let event = InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left));
            editor.event(&mut ctx, &Event { time, event, modifiers, mouse: at });
            said.extend(ctx.take_actions());
        }
        assert!(said.iter().any(|action| matches!(action, Action::Custom(raw) if raw == GO_TO_DEFINITION)), "{said:?}");
        assert!(!editor.document().has_selection(), "no word is chosen");
    }

    #[test]
    fn only_a_click_on_one_place_leads_somewhere() {
        let mut editor = painted("one two", Language::Rust);
        let (one, two) = (over(&editor, 1), over(&editor, 5));
        assert!(editor.follow_link(one, held()), "it is underlined");
        assert!(!editor.follow_link(one, held()), "and stays so");
        assert!(editor.follow_link(one, Modifiers::default()), "until the key is up");
        editor.press_link(one, held());
        assert_eq!(editor.release_link(two), None);
        editor.press_link(one, held());
        editor.document_mut().select(TextPosition::new(0, 0), TextPosition::new(0, 2));
        assert_eq!(editor.release_link(one), None, "somebody selects");
        assert!(!editor.follow_link(Vec2::new(850.0, one.y), held()), "nothing stands there");
    }
}
