//! What a tooltip says and how it is laid out: the name with its keys, a quiet line where the name alone doesn't say it, and in amber why
//! it can't be used now.
//!
//! A widget gives all of it as one text. Its first line is the name, with the keys at its end in parentheses, and what follows is quiet.
//! [`with_why`] adds the reason. So a widget that knows nothing of this has a tooltip that looks like the others.
use crate::commands::parse_chord;
use crate::look::{corner, height, space, text};
use crate::theme::Theme;
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font, TextLayout};

/// How long the pointer rests on something before its tooltip comes up, in seconds.
pub(crate) const DELAY: f32 = 0.5;
/// How long after a tooltip the next one comes at once, for somebody who goes along a row of icons.
pub(crate) const WARM: f32 = 0.4;
/// How long the box takes to come in.
pub(crate) const ENTRANCE: f32 = 0.12;

/// Begins the line that says why something can't be used now. It is never shown.
const WHY: char = '\u{1f}';
const MAX_WIDTH: f32 = 320.0;
pub(crate) const PADDING: Vec2 = Vec2::new(11.0, 8.0);
/// How far the box stays in from the edges of the window.
pub(crate) const MARGIN: f32 = 8.0;
/// Between the name and its keys.
const APART: f32 = 22.0;

/// `tip` with why it can't be used now.
#[must_use]
pub fn with_why(tip: &str, why: &str) -> String {
    if why.is_empty() { tip.to_owned() } else { format!("{tip}\n{WHY}{why}") }
}

/// The parts of the text of a tooltip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Said<'a> {
    pub name: &'a str,
    pub keys: &'a str,
    /// The lines below the name.
    pub more: &'a str,
    /// Why it can't be used now.
    pub why: &'a str,
}

impl<'a> Said<'a> {
    #[must_use]
    pub fn of(text: &'a str) -> Self {
        let (text, why) = text.split_once(WHY).unwrap_or((text, ""));
        let text = text.trim_end();
        let (first, more) = text.split_once('\n').unwrap_or((text, ""));
        let (name, keys) = apart(first).unwrap_or((first, ""));
        Self { name, keys, more: more.trim(), why: why.trim() }
    }

    /// Everything but the name and the keys, for somebody who hears it.
    #[must_use]
    pub fn rest(&self) -> String {
        [self.more, self.why].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

/// The name and the keys of "Search in Files (Ctrl+Shift+F)". What else stands in parentheses belongs to the name.
fn apart(first: &str) -> Option<(&str, &str)> {
    let (name, keys) = first.strip_suffix(')')?.rsplit_once(" (")?;
    let is_of_a_mac = keys.starts_with(['\u{2303}', '\u{2325}', '\u{21e7}', '\u{2318}']);
    // A single letter is the name of something, such as an axis.
    let is_keys = is_of_a_mac || (keys.chars().nth(1).is_some() && keys.starts_with(|one: char| !one.is_lowercase()) && parse_chord(keys).is_some());
    (is_keys && !name.trim().is_empty()).then(|| (name.trim_end(), keys))
}

/// A tooltip with all of its lines, ready to be put somewhere.
pub(crate) struct Sheet {
    name: TextLayout,
    /// Each stroke has a ground of its own, with how wide that is.
    strokes: Vec<(String, f32)>,
    more: Option<TextLayout>,
    why: Option<TextLayout>,
    /// How high the line with the name is.
    first: f32,
    scale: f32,
    pub size: Vec2,
}

impl Sheet {
    /// For a window that is this wide.
    pub fn new(font: &Font, text: &str, wide: f32, scale: f32) -> Self {
        let said = Said::of(text);
        let px = text::SIDE * scale;
        let room = (wide - (MARGIN + PADDING.x) * 2.0 * scale).max(px);
        let most = (MAX_WIDTH * scale).min(room);
        let ground = |keys: &str| (font.measure(keys, text::SMALL * scale).x + space::NEAR * 2.0 * scale).max(height::BADGE * scale);
        let strokes: Vec<_> = said.keys.split_whitespace().map(|keys| (keys.to_owned(), ground(keys))).collect();
        let keys: f32 = strokes.iter().map(|(_, wide)| wide + space::TIGHT * scale).sum();
        let keys = if strokes.is_empty() { 0.0 } else { keys - space::TIGHT * scale + APART * scale };
        let name = even_lines(font, said.name, px, (most - keys).max(px), (room - keys).max(px));
        let below = |text: &str| (!text.is_empty()).then(|| even_lines(font, text, px, most, room));
        let (more, why) = (below(said.more), below(said.why));
        let first = if strokes.is_empty() { name.size.y } else { name.size.y.max(height::BADGE * scale) };
        let mut size = Vec2::new(name.size.x + keys, first);
        for part in [&more, &why].into_iter().flatten() {
            size = Vec2::new(size.x.max(part.size.x), size.y + space::HAIR * scale + part.size.y);
        }
        Self { name, strokes, more, why, first, scale, size: size + PADDING * 2.0 * scale }
    }

    #[cfg(test)]
    pub fn lines(&self) -> usize {
        [Some(&self.name), self.more.as_ref(), self.why.as_ref()].into_iter().flatten().map(|part| part.lines.len()).sum()
    }

    /// Everything but the ground, in a box of its [`size`](Self::size) at `area`.
    pub fn draw(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, area: Rect, density: f32) {
        let (scale, px) = (self.scale, text::SIDE * self.scale);
        let at = area.min() + PADDING * scale;
        let middle = Vec2::new(0.0, (self.first - self.name.size.y) * 0.5);
        canvas.draw_text(font, &self.name, at + middle, px, density, theme.ink());
        let mut right = area.right() - PADDING.x * scale;
        for (keys, wide) in self.strokes.iter().rev() {
            let place = Rect::new(right - wide, at.y + (self.first - height::BADGE * scale) * 0.5, *wide, height::BADGE * scale);
            canvas.rounded_rect(place, theme.radius(corner::FIELD) * scale, theme.field());
            crate::look::parts::word_in_middle(canvas, font, place, keys, text::SMALL * scale, theme.quiet());
            right = place.x - space::TIGHT * scale;
        }
        let mut y = at.y + self.first;
        for (part, ink) in [(&self.more, theme.quiet()), (&self.why, theme.held())] {
            if let Some(part) = part {
                y += space::HAIR * scale;
                canvas.draw_text(font, part, Vec2::new(at.x, y), px, density, ink);
                y += part.size.y;
            }
        }
    }
}

/// A text in lines of at most `width`, or in wider ones up to `room` for a long word.
fn even_lines(font: &Font, text: &str, px: f32, width: f32, room: f32) -> TextLayout {
    // As wide as its longest word when that is wider than a tooltip usually is, so a word is never broken in two,
    // never wider than the screen leaves
    let longest = text.split_whitespace().map(|word| font.measure(word, px).x).fold(0.0_f32, f32::max);
    let most = width.max(longest).min(room);
    let layout_at = |wide: f32| font.shape(text, px).max_width(wide).build();
    let mut layout = layout_at(most);
    // The narrowest width that is as few lines as the widest, so the lines come out about even
    let lines = layout.lines.len();
    if lines > 1 {
        let (mut low, mut high) = (longest.min(most), most);
        for _ in 0..8 {
            if high - low <= 2.0 {
                break;
            }
            let middle = (low + high) * 0.5;
            if layout_at(middle).lines.len() > lines {
                low = middle;
            } else {
                high = middle;
            }
        }
        layout = layout_at(high);
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_of_a_name_stand_apart_from_it() {
        for (text, name, keys) in [
            ("Search in Files (Ctrl+Shift+F)", "Search in Files", "Ctrl+Shift+F"),
            ("Show Tooltip (Ctrl+K Ctrl+I)", "Show Tooltip", "Ctrl+K Ctrl+I"),
            ("Run (F5)", "Run", "F5"),
            ("Search in Files (\u{21e7}\u{2318}F)", "Search in Files", "\u{21e7}\u{2318}F"),
            // These are no keys.
            ("Position (x)", "Position (x)", ""),
            ("Position (X)", "Position (X)", ""),
            ("Files (3)", "Files (3)", ""),
            ("Panel (left)", "Panel (left)", ""),
            ("main (in Yard.hor)", "main (in Yard.hor)", ""),
            ("(F5)", "(F5)", ""),
            ("animations/player/strafe_left.glb", "animations/player/strafe_left.glb", ""),
        ] {
            assert_eq!(Said::of(text), Said { name, keys, ..Said::default() }, "{text}");
        }
    }

    #[test]
    fn what_stands_below_and_why_not_are_parts_of_their_own() {
        let text = with_why("Step Back (Alt+F11)\nTo the tick before", "The game runs at full speed and keeps no past");
        let said = Said::of(&text);
        assert_eq!((said.name, said.keys, said.more), ("Step Back", "Alt+F11", "To the tick before"));
        assert_eq!(said.why, "The game runs at full speed and keeps no past");
        assert_eq!(said.rest(), "To the tick before\nThe game runs at full speed and keeps no past");
        assert_eq!(with_why("Step Back", ""), "Step Back");
        let only_why = with_why("Step Back", "It keeps no past");
        assert_eq!(Said::of(&only_why), Said { name: "Step Back", why: "It keeps no past", ..Said::default() });
    }

    #[test]
    fn a_tooltip_is_as_large_as_what_is_in_it() {
        let font = Font::ui();
        for scale in [1.0, 1.5, 2.0] {
            let sheet = |text: &str| Sheet::new(&font, text, 1000.0 * scale, scale);
            let name = sheet("Search in Files");
            let keys = sheet("Search in Files (Ctrl+Shift+F)");
            assert!(keys.size.x > name.size.x + APART * scale && keys.strokes.len() == 1);
            assert_eq!(sheet("Show Tooltip (Ctrl+K Ctrl+I)").strokes.len(), 2);
            let line = sheet("Search in Files\nIn every file of the folder");
            assert!(line.size.y > name.size.y + 10.0 * scale);
            let long = sheet("How fast the figure turns to where it goes, in degrees a second, as long as nothing else in the scene holds it back");
            assert!(long.name.lines.len() > 1 && long.size.x <= (MAX_WIDTH + PADDING.x * 2.0) * scale + 0.5);
        }
        // Nothing has room in a window like this, and it still is a box.
        let tiny = Sheet::new(&font, "Search in Files (Ctrl+Shift+F)", 10.0, 1.0);
        assert!(tiny.size.is_finite());
    }
}
