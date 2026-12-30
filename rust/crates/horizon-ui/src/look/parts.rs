//! What is drawn in many places, once: a word on its line, an icon, a button, a field, a tab, the head of a part.
//!
//! Each takes the area it has and asks the theme for its colors. None of them knows where it is, or what a click on it does.

use std::borrow::Cow;
use std::sync::{PoisonError, RwLock};

use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Canvas, Font, Image};
use horizon_syntax::SyntaxSpan;

use super::{FAINT, Icon, OFF, State, control, corner, height, icon, ink_on, line, space, text};
use crate::containers::SplitAxis;
use crate::rich_text::{TextTrimming, UITextTrim, syntax_color};
use crate::settings::LineEdit;
use crate::theme::{Elevation, Theme, towards};

/// The font of a title.
pub fn bold() -> &'static Font {
    /// One for each font that the interface had, with that font, so that nobody who draws with it needs a copy. They stay, as
    /// somebody only tries out a few.
    static BOLD: RwLock<Vec<(Font, &'static Font)>> = RwLock::new(Vec::new());
    let usual = Font::ui();
    let known = |all: &[(Font, &'static Font)]| all.iter().find(|(of, _)| of.id() == usual.id()).map(|(_, bold)| *bold);
    if let Some(bold) = known(&BOLD.read().unwrap_or_else(PoisonError::into_inner)) {
        return bold;
    }
    let mut all = BOLD.write().unwrap_or_else(PoisonError::into_inner);
    known(&all).unwrap_or_else(|| {
        let bold: &'static Font = Box::leak(Box::new(usual.semibold()));
        all.push((usual.clone(), bold));
        bold
    })
}

/// `text` cut to `width` with dots behind it, all of it if it fits. Then it isn't copied, because this is asked in every frame.
#[must_use]
pub fn fit<'a>(font: &Font, text: &'a str, px: f32, width: f32) -> Cow<'a, str> {
    if width <= 0.0 {
        Cow::Borrowed("")
    } else {
        UITextTrim::fit(font, text, px, width, TextTrimming::End, false, false)
    }
}

/// `said` in lines of at most `width`, one without words for no text. A break in it stays one, and a word that is wider than a
/// line goes on in the next.
#[must_use]
pub fn wrap(font: &Font, said: &str, px: f32, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in said.lines() {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let longer = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if line.is_empty() || font.measure(&longer, px).x <= width {
                line = longer;
            } else {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            }
            while font.measure(&line, px).x > width {
                let ends = line.char_indices().map(|(at, letter)| at + letter.len_utf8());
                let fits = ends.take_while(|&end| font.measure(&line[..end], px).x <= width);
                let first = line.chars().next().map_or(0, char::len_utf8);
                let cut = fits.last().unwrap_or(first);
                if cut >= line.len() {
                    break;
                }
                let rest = line.split_off(cut);
                lines.push(std::mem::replace(&mut line, rest));
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// The same with at most `most` lines, of which the last ends with dots where there is more.
#[must_use]
pub fn wrap_some(font: &Font, said: &str, px: f32, width: f32, most: usize) -> Vec<String> {
    // Nobody reads the end of a long text in a few lines, so it isn't measured either.
    let letters = (width / px * 5.0) as usize * (most + 1);
    let short: String = said.chars().take(letters.max(1)).collect();
    let mut lines = wrap(font, &short, px, width);
    if lines.len() > most {
        let mut last = lines.split_off(most.saturating_sub(1)).join(" ");
        // It never fits, not even if what is left of it were short enough.
        last.push('\u{2026}');
        if font.measure(&last, px).x > width {
            last = fit(font, &last, px, width).into_owned();
        }
        lines.push(last);
        lines.truncate(most);
    }
    lines
}

/// Where a line of text begins that stands in the middle of an area.
fn top(font: &Font, area: Rect, px: f32) -> f32 {
    area.center().y - font.line_height(px) * 0.5
}

/// `area` moved so that a text in its middle stands on the same line as `beside` in the middle of the area before, each a font
/// and a size. The middle of a small text is higher than that, by up to a pixel.
#[must_use]
pub fn level(area: Rect, (font, px): (&Font, f32), beside: (&Font, f32)) -> Rect {
    let base = |font: &Font, px: f32| font.ascent(px) - font.line_height(px) * 0.5;
    let down = base(beside.0, beside.1) - base(font, px);
    Rect::new(area.x, area.y + down, area.width, area.height)
}

/// A text at the left of `area`, cut where it doesn't fit. Answers with where it ends.
pub fn word(canvas: &mut Canvas, font: &Font, area: Rect, said: &str, px: f32, ink: Color) -> f32 {
    let said = fit(font, said, px, area.width);
    canvas.text(font, &said, Vec2::new(area.x, top(font, area, px)), px, ink);
    area.x + font.measure(&said, px).x
}

/// A line of code in the colors of `spans`, which begin and end at bytes of it. Where it ends.
pub fn code(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    code: &str,
    spans: &[SyntaxSpan],
    px: f32,
) -> f32 {
    let parts = spans
        .iter()
        .map(|span| (span.start, span.start + span.length, syntax_color(t, span.kind)));
    in_colors(canvas, font, area, code, px, t.ink(), parts)
}

/// A word that was looked for: the letters in `marks`, each a start and a length in bytes, have the color of what is chosen.
/// Where it ends.
#[expect(clippy::too_many_arguments, reason = "a word and what was found in it")]
pub fn found(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    said: &str,
    marks: &[(usize, usize)],
    px: f32,
    ink: Color,
) -> f32 {
    let parts = marks.iter().map(|&(start, many)| (start, start + many, t.chosen_ink()));
    in_colors(canvas, font, area, said, px, ink, parts)
}

/// A text that is cut to its room, with some parts of it in colors of their own.
fn in_colors(
    canvas: &mut Canvas,
    font: &Font,
    area: Rect,
    said: &str,
    px: f32,
    ink: Color,
    parts: impl Iterator<Item = (usize, usize, Color)>,
) -> f32 {
    let shown = fit(font, said, px, area.width);
    // What stands behind the letters that were kept are the dots.
    let kept = if shown == said {
        said.len()
    } else {
        shown.trim_end_matches('\u{2026}').len()
    };
    let y = top(font, area, px);
    let mut from = 0;
    let mut write = |until: usize, ink: Color| {
        let until = until.min(shown.len());
        if let Some(part) = shown.get(from..until).filter(|part| !part.is_empty()) {
            let x = area.x + font.offset_of(&shown, from, px);
            canvas.text(font, part, Vec2::new(x, y), px, ink);
            from = until;
        }
    };
    for (start, end, color) in parts {
        write(start.min(kept), ink);
        write(end.min(kept), color);
    }
    write(shown.len(), ink);
    area.x + font.measure(&shown, px).x
}

/// A text at the right of `area`, cut where it doesn't fit. Answers with where it begins.
pub fn word_at_end(
    canvas: &mut Canvas,
    font: &Font,
    area: Rect,
    said: &str,
    px: f32,
    ink: Color,
) -> f32 {
    let said = fit(font, said, px, area.width);
    let x = area.right() - font.measure(&said, px).x;
    canvas.text(font, &said, Vec2::new(x, top(font, area, px)), px, ink);
    x
}

/// The same in the middle.
pub fn word_in_middle(
    canvas: &mut Canvas,
    font: &Font,
    area: Rect,
    said: &str,
    px: f32,
    ink: Color,
) {
    let said = fit(font, said, px, area.width);
    let x = area.center().x - font.measure(&said, px).x * 0.5;
    canvas.text(font, &said, Vec2::new(x, top(font, area, px)), px, ink);
}

/// The message in a viewport while there is nothing it can draw.
pub fn empty_view(ctx: &mut crate::Paint<'_>, view: Rect, message: &str) {
    ctx.canvas.fill_rect(view, ctx.theme.surface);
    let width = (view.width - 2.0 * space::EDGE).max(0.0);
    let room = Rect::from_center_size(view.center(), Vec2::new(width, view.height));
    word_in_middle(ctx.canvas, ctx.font, room, message, text::SIDE, ctx.theme.quiet());
}

/// A number at the right with its unit behind it in quiet ink. Without room for both the number stands alone.
pub fn number(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    value: &str,
    unit: &str,
    ink: Color,
) {
    let value = &shortened(font, value, area.width);
    let mut room = area;
    let apart = if matches!(unit, "" | "\u{b0}") {
        0.0
    } else {
        space::HAIR * 1.5
    };
    let wide = font.measure(unit, text::NAME).x + apart;
    if !unit.is_empty() && font.measure(value, text::NAME).x + wide <= area.width {
        word_at_end(canvas, font, area, unit, text::NAME, t.quiet());
        room.width -= wide;
    }
    word_at_end(canvas, font, room, value, text::NAME, ink);
}

/// A number with as many digits behind its point as there is room for, and with a minus as wide as a plus.
fn shortened(font: &Font, value: &str, room: f32) -> String {
    let said = |value: &str| {
        value
            .strip_prefix('-')
            .map_or_else(|| value.to_owned(), |rest| format!("\u{2212}{rest}"))
    };
    let digits = value.split_once('.').map_or(0, |(_, behind)| behind.len());
    let whole = said(value);
    if digits == 0 || font.measure(&whole, text::NAME).x <= room {
        return whole;
    }
    let Ok(number) = value.parse::<f64>() else {
        return whole;
    };
    let shorter = (0..digits)
        .rev()
        .map(|digits| said(&format!("{number:.digits$}")));
    let mut last = whole;
    for one in shorter {
        last = one;
        if font.measure(&last, text::NAME).x <= room {
            break;
        }
    }
    last
}

/// An icon in the middle of an area, at a size of [`icon`].
pub fn sign(canvas: &mut Canvas, area: Rect, icon: Icon, px: f32, ink: Color) {
    let (font, character) = icon.glyph();
    glyph(canvas, area, font, character, px, ink);
}

/// The same with a Codicon by its name, for what a language server or a theme calls it.
pub fn codicon(canvas: &mut Canvas, area: Rect, name: &str, px: f32, ink: Color) {
    if let Some(character) = crate::display::codicon_char(name) {
        glyph(canvas, area, &Font::icons(), character, px, ink);
    }
}

/// An icon on a disc in a color that somebody gave it, as the marker of a place has it.
pub fn disc(canvas: &mut Canvas, area: Rect, icon: Icon, color: Color) {
    canvas.circle(area.center(), area.width.min(area.height) * 0.5, color);
    let ink = ink_on(color.with_alpha(1.0));
    sign(canvas, area, icon, text::SMALL, ink.with_alpha(ink.a * color.a));
}

/// The same with a character of any font of icons.
pub fn glyph(canvas: &mut Canvas, area: Rect, font: &Font, character: char, px: f32, ink: Color) {
    let mut bytes = [0; 4];
    let glyph: &str = character.encode_utf8(&mut bytes);
    let size = Vec2::new(font.measure(glyph, px).x, font.line_height(px));
    // On whole pixels, or a thin line is spread over two of them.
    let at = canvas.pixel_scale().max(1.0);
    let corner = ((area.center() - size * 0.5) * at).round() / at;
    canvas.text(font, glyph, corner, px, ink);
}

/// What a button is for, which decides how it looks. A place has at most one [`Primary`](Variant::Primary).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    /// The one thing to do in this place.
    Primary,
    /// It makes something run.
    Go,
    /// It destroys something.
    Danger,
    /// Filled, and beside others that are.
    #[default]
    Secondary,
    /// A text until the pointer is there.
    Ghost,
    /// The same, and what it is about holds now.
    Lit,
    /// The same, for what only those need who look for it.
    Faint,
    /// Switched on, or the chosen one of several.
    Chosen,
}

impl Variant {
    /// Whether its fill is what the eye goes to first, with bold text on it.
    #[must_use]
    pub const fn is_strong(self) -> bool {
        matches!(self, Self::Primary | Self::Go | Self::Danger)
    }

    /// The font its text has.
    #[must_use]
    pub fn font(self, usual: &Font) -> Font {
        if self.is_strong() {
            usual.semibold()
        } else {
            usual.clone()
        }
    }

    /// The fill of a button and the ink on it. One that is off has those of rest, and [`OFF`] of their strength. A strong one looks
    /// like the others then, as its bold text on a faint accent can't be read.
    #[must_use]
    pub fn colors(self, t: &Theme, state: State) -> (Option<Color>, Color) {
        let shown = if state == State::Off && self.is_strong() { Self::Secondary } else { self };
        match shown {
            Self::Primary => (strong(t, t.accent, state).0, t.on_accent_for()),
            Self::Go => strong(t, t.success, state),
            Self::Danger => strong(t, t.danger, state),
            Self::Secondary => (Some(moved(t, t.filled(), state)), t.ink()),
            Self::Chosen => (Some(t.chosen()), t.chosen_ink()),
            Self::Ghost | Self::Lit | Self::Faint => match state {
                State::Over => (Some(t.filled()), t.ink()),
                State::Pressed => (Some(t.card()), t.ink()),
                State::Rest | State::Off => match self {
                    Self::Lit => (None, t.ink()),
                    Self::Faint => (None, t.quiet().with_alpha(FAINT)),
                    _ => (None, t.quiet()),
                },
            },
        }
    }
}

/// A fill under the pointer or pressed.
fn moved(t: &Theme, fill: Color, state: State) -> Color {
    match state {
        State::Over => towards(fill, t.ink().with_alpha(1.0), 0.1),
        State::Pressed => towards(fill, Color::BLACK, 0.16),
        State::Rest | State::Off => fill,
    }
}

/// The colors of a button with a fill of its own.
#[must_use]
pub fn strong(t: &Theme, fill: Color, state: State) -> (Option<Color>, Color) {
    let fill = fill.with_alpha(1.0);
    (Some(moved(t, fill, state)), ink_on(fill))
}

/// Whether a button is one piece with the one beside it, as Play is with the arrow for other ways to play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Joins {
    #[default]
    Nothing,
    Left,
    Right,
}

/// What a button shows. Without a text the icon stands in its middle.
#[derive(Clone, Copy, Debug)]
pub struct Face<'a> {
    pub icon: Option<Icon>,
    /// A color in the place of an icon.
    pub swatch: Option<Color>,
    pub text: &'a str,
    /// Quieter words before and after the text, which say more about it.
    pub beside: [&'a str; 2],
    /// The keys that do the same.
    pub keys: &'a str,
    /// It opens a list.
    pub opens: bool,
    pub joins: Joins,
    /// The size of its text, which the rest goes by.
    pub px: f32,
    /// The size and the color of the icon, where they aren't those of the text.
    pub icon_px: Option<f32>,
    pub icon_ink: Option<Color>,
    /// The color of the text where it stands for something, such as a side of a merge.
    pub ink: Option<Color>,
}

impl Default for Face<'_> {
    fn default() -> Self {
        Self::text("")
    }
}

impl<'a> Face<'a> {
    #[must_use]
    pub const fn text(text: &'a str) -> Self {
        Self {
            icon: None,
            swatch: None,
            text,
            beside: [""; 2],
            keys: "",
            opens: false,
            joins: Joins::Nothing,
            px: text::NAME,
            icon_px: None,
            icon_ink: None,
            ink: None,
        }
    }

    #[must_use]
    pub const fn icon(icon: Icon) -> Self {
        Self::text("").with_icon(icon)
    }

    #[must_use]
    pub const fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub const fn with_keys(mut self, keys: &'a str) -> Self {
        self.keys = keys;
        self
    }

    #[must_use]
    pub const fn with_beside(mut self, before: &'a str, after: &'a str) -> Self {
        self.beside = [before, after];
        self
    }

    #[must_use]
    pub const fn that_opens(mut self) -> Self {
        self.opens = true;
        self
    }

    #[must_use]
    pub const fn joined(mut self, joins: Joins) -> Self {
        self.joins = joins;
        self
    }

    #[must_use]
    pub const fn at(mut self, px: f32) -> Self {
        self.px = px;
        self
    }

    #[must_use]
    pub const fn with_ink(mut self, ink: Color) -> Self {
        self.ink = Some(ink);
        self
    }

    /// A size of the table for the size its text has.
    fn sized(self, size: f32) -> f32 {
        if self.px == text::NAME {
            size
        } else {
            (size * self.px / text::NAME).round()
        }
    }

    fn icon_side(self) -> f32 {
        self.icon_px.unwrap_or_else(|| self.sized(icon::USUAL))
    }

    fn keys_width(self, font: &Font) -> f32 {
        if self.keys.is_empty() {
            0.0
        } else {
            font.measure(self.keys, self.sized(text::SMALL)).x + self.sized(space::NEAR) * 2.0
        }
    }

    /// How wide all that is on it is.
    #[must_use]
    pub fn width(self, font: &Font) -> f32 {
        let parts = [
            if self.icon.is_some() {
                self.icon_side()
            } else {
                0.0
            },
            if self.swatch.is_some() { control::SWATCH } else { 0.0 },
            font.measure(self.beside[0], self.px).x,
            font.measure(self.text, self.px).x,
            font.measure(self.beside[1], self.px).x,
            self.keys_width(font),
            if self.opens {
                self.sized(icon::ARROW)
            } else {
                0.0
            },
        ];
        let count = parts.iter().filter(|wide| **wide > 0.0).count().max(1) as f32;
        parts.iter().sum::<f32>() + (count - 1.0) * self.sized(space::NEAR)
    }

    /// The room at its left and right. An arrow alone needs less.
    #[must_use]
    pub fn side(self) -> f32 {
        self.sized(if self.text.is_empty() && self.icon.is_none() {
            space::NEAR
        } else {
            space::GAP
        })
    }

    /// Whether there is nothing on it but an icon.
    #[must_use]
    pub const fn is_icon(self) -> bool {
        self.text.is_empty() && self.keys.is_empty() && !self.opens
    }

    /// Puts it into `room` in `ink`, `at` says where if there is more room than it needs, from 0 to 1 in each direction. A
    /// text without enough room ends with dots.
    pub fn paint(self, canvas: &mut Canvas, font: &Font, room: Rect, ink: Color, at: Vec2) {
        let icon_ink = self
            .icon_ink
            .map_or(ink, |own| own.with_alpha(own.a * ink.a));
        let side = self.icon_side();
        if self.is_icon() {
            if let Some(icon) = self.icon {
                let corner =
                    room.min() + (Vec2::new(room.width, room.height) - Vec2::splat(side)) * at;
                sign(
                    canvas,
                    Rect::new(corner.x, corner.y, side, side),
                    icon,
                    side,
                    icon_ink,
                );
            }
            return;
        }
        let near = self.sized(space::NEAR);
        let high = font.line_height(self.px);
        let row = Rect::new(
            room.x,
            room.y + (room.height - high) * at.y,
            room.width,
            high,
        );
        let mut x = room.x + (room.width - self.width(font)).max(0.0) * at.x;
        if let Some(icon) = self.icon {
            sign(
                canvas,
                Rect::new(x, row.y, side, row.height),
                icon,
                side,
                icon_ink,
            );
            x += side + near;
        }
        if let Some(color) = self.swatch {
            let place = Rect::new(x, (row.center().y - control::SWATCH * 0.5).round(), control::SWATCH, control::SWATCH);
            swatch(canvas, place, color, ink);
            x += control::SWATCH + near;
        }
        let arrow = self.sized(icon::ARROW);
        let behind = self.keys_width(font) + if self.opens { arrow + near } else { 0.0 };
        let words = Rect::new(x, row.y, (room.right() - x - behind).max(0.0), row.height);
        let quiet = ink.with_alpha(ink.a * FAINT);
        for (said, ink) in [(self.beside[0], quiet), (self.text, ink), (self.beside[1], quiet)] {
            if !said.is_empty() {
                let rest = Rect::new(x, words.y, (words.right() - x).max(0.0), words.height);
                x = word(canvas, font, rest, said, self.px, ink) + near;
            }
        }
        if !self.keys.is_empty() {
            let badge = self.sized(height::BADGE);
            let keys = Rect::new(
                x,
                row.center().y - badge * 0.5,
                self.keys_width(font),
                badge,
            );
            canvas.rounded_rect(keys, corner::FIELD, ink.with_alpha(0.14 * ink.a));
            word_in_middle(canvas, font, keys, self.keys, self.sized(text::SMALL), ink);
            x = keys.right() + near;
        }
        if self.opens {
            sign(
                canvas,
                Rect::new(x, row.y, arrow, row.height),
                Icon::DOWN,
                arrow,
                ink,
            );
        }
    }
}

/// Draws a color with an edge that stays readable over the surrounding surface.
pub(crate) fn swatch(canvas: &mut Canvas, place: Rect, color: Color, ink: Color) {
    canvas.rounded_rect(place, corner::FIELD, color.with_alpha(color.a * ink.a));
    canvas.stroke_rect(place, corner::FIELD, line::THIN, ink.with_alpha(ink.a * 0.25));
}

/// The place for a button at the right end of a line, which is that much shorter after it.
pub fn at_end(line: &mut Rect, wide: f32) -> Rect {
    let place = Rect::new(
        line.right() - wide,
        line.center().y - height::BUTTON * 0.5,
        wide,
        height::BUTTON,
    );
    line.width = (place.x - space::GAP - line.x).max(0.0);
    place
}

/// How wide a button is that has `face` on it and is this `variant`.
#[must_use]
pub fn button_width(font: &Font, face: Face<'_>, variant: Variant) -> f32 {
    if face.is_icon() {
        height::BUTTON
    } else {
        (face.width(&variant.font(font)) + face.side() * 2.0).ceil()
    }
}

/// A button for a widget that draws and presses its own. It looks like a [`Button`](crate::controls::Button).
pub fn button(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    face: Face<'_>,
    variant: Variant,
    state: State,
) {
    let (fill, ink) = variant.colors(t, state);
    let strength = if state == State::Off { OFF } else { 1.0 };
    let faded = |color: Color| color.with_alpha(color.a * strength);
    if let Some(fill) = fill {
        button_ground(canvas, t, area, face.joins, faded(fill));
    }
    let room = Rect::new(
        area.x + space::TIGHT,
        area.y,
        (area.width - space::TIGHT * 2.0).max(0.0),
        area.height,
    );
    face.paint(
        canvas,
        &variant.font(font),
        if face.is_icon() { area } else { room },
        faded(face.ink.unwrap_or(ink)),
        Vec2::splat(0.5),
    );
}

/// The ground of a button. It has no round corner where it goes on in the one beside it.
pub fn button_ground(canvas: &mut Canvas, t: &Theme, area: Rect, joins: Joins, fill: Color) {
    let round = t.radius(corner::BUTTON);
    let [left, right] = match joins {
        Joins::Nothing => [round, round],
        Joins::Left => [0.0, round],
        Joins::Right => [round, 0.0],
    };
    canvas.rounded_rect_corners(area, [left, right, right, left], fill);
}

/// The words of what is dragged, beside the pointer and inside of `room`.
pub fn held_words(canvas: &mut Canvas, t: &Theme, room: Rect, at: Vec2, high: f32, says: &str) {
    let font = Font::ui();
    let wide = font.measure(says, text::NAME).x + space::NEAR * 2.0;
    let x = (at.x + space::EDGE).min(room.right() - wide).max(room.x);
    let chip = Rect::new(x, at.y + space::GAP, wide, high);
    plate(canvas, t, chip);
    word_in_middle(canvas, &font, chip, says, text::NAME, t.ink());
}

/// How much of the ink of a text the darker checks have.
const CHECKS: f32 = 0.07;

/// The checks behind an image that can be seen through, four across.
pub fn see_through(canvas: &mut Canvas, t: &Theme, area: Rect) {
    let dark = t.text.with_alpha(CHECKS);
    canvas.fill_rect(area, t.field());
    let side = area.width.max(area.height) / 4.0;
    let (across, down) = ((area.width / side).ceil() as u32, (area.height / side).ceil() as u32);
    for (x, y) in (0..down).flat_map(|y| (0..across).map(move |x| (x, y))) {
        if (x + y) % 2 == 1 {
            let corner = area.min() + Vec2::new(x as f32, y as f32) * side;
            let size = Vec2::splat(side).min(area.max() - corner);
            canvas.fill_rect(Rect::from_min_size(corner, size), dark);
        }
    }
}

/// An image as large as fits into `area`, in its middle. A small one is enlarged by whole numbers, so that its pixels stay even.
pub fn image_in(canvas: &mut Canvas, area: Rect, image: &Image) {
    let size = image.size();
    if size.min_element() <= 0.0 {
        return;
    }
    let fits = (area.width / size.x).min(area.height / size.y);
    let size = size * if fits > 1.0 { fits.floor() } else { fits };
    canvas.image(image, Rect::from_center_size(area.center(), size), Color::WHITE);
}

/// Where something is typed or chosen. One that shows what holds without anybody having set it is only a thin line.
pub fn field(canvas: &mut Canvas, t: &Theme, area: Rect, is_set: bool, state: State) {
    if !is_set && state == State::Rest {
        canvas.stroke_rect(area, t.radius(corner::FIELD), line::THIN, t.faint_line());
        return;
    }
    let fill = match state {
        State::Over => towards(t.field(), t.ink().with_alpha(1.0), 0.04),
        State::Off => t.field().with_alpha(t.field().a * OFF),
        State::Rest | State::Pressed => t.field(),
    };
    canvas.rounded_rect(area, t.radius(corner::FIELD), fill);
    if state == State::Pressed {
        canvas.stroke_rect(area, t.radius(corner::FIELD), line::THIN, t.accent);
    }
}

/// What is being typed, with its caret and what is marked of it, or `hint` while nothing is there. `scroll` is how far the text
/// was moved to the left when it was drawn last. Answers with how far it is now, so that the caret is in sight.
pub fn typed(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    room: Rect,
    line: &LineEdit,
    hint: &str,
    scroll: f32,
) -> f32 {
    typed_at(canvas, font, t, room, (line, hint), scroll, text::NAME)
}

/// The same in another size than the one of a field.
pub fn typed_at(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    room: Rect,
    (line, hint): (&LineEdit, &str),
    scroll: f32,
    px: f32,
) -> f32 {
    let mut typed = line.clone();
    // Nothing is left empty at the right that text could stand in.
    typed.scroll = scroll
        .min(typed.measure(font, px).x + line::MARK - room.width)
        .max(0.0);
    typed.keep_caret_in(font, px, room.width);
    let x = room.x - typed.scroll;
    let high = font.line_height(px);
    let y = top(font, room, px);
    if typed.is_empty() {
        let after = Rect::new(
            room.x + line::MARK,
            room.y,
            (room.width - line::MARK).max(0.0),
            room.height,
        );
        word(canvas, font, after, hint, px, t.quiet());
    }
    canvas.clipped(
        Rect::new(
            room.x - line::THIN,
            room.y,
            room.width + line::MARK,
            room.height,
        ),
        |canvas| {
            if let Some((from, to)) = typed.selection_span(font, px) {
                canvas.rounded_rect(
                    Rect::new(x + from, y, to - from, high),
                    line::MARK,
                    t.selection,
                );
            }
            canvas.text(font, typed.text(), Vec2::new(x, y), px, t.ink());
            canvas.fill_rect(
                Rect::new(x + typed.caret_x(font, px), y, line::CARET, high),
                t.accent,
            );
        },
    );
    typed.scroll
}

/// A field to search in, with what is searched for or `hint`. Answers where it can be pressed to type, and where to end the
/// search once there is one or it `ends` in any case.
pub fn search(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    (said, hint, ends): (&str, &str, bool),
    pointer: Option<Vec2>,
) -> (Rect, Option<Rect>) {
    let over = |place: Rect| pointer.is_some_and(|point| place.contains(point));
    field(canvas, t, area, true, State::over(over(area)));
    let find = Rect::new(area.x + space::NEAR, area.y, icon::USUAL, area.height);
    sign(canvas, find, Icon::SEARCH, icon::USUAL, t.quiet());
    let close = (ends || !said.is_empty())
        .then(|| Rect::new(area.right() - area.height, area.y, area.height, area.height));
    let end = close.map_or(area.right() - space::NEAR, |close| close.x);
    let room = Rect::new(
        find.right() + space::NEAR,
        area.y,
        (end - find.right() - space::NEAR).max(0.0),
        area.height,
    );
    let (words, ink) = if said.is_empty() {
        (hint, t.quiet())
    } else {
        (said, t.ink())
    };
    word(canvas, font, room, words, text::NAME, ink);
    if let Some(close) = close {
        sign(
            canvas,
            close,
            Icon::CLOSE,
            icon::USUAL,
            if over(close) { t.ink() } else { t.quiet() },
        );
    }
    (
        Rect::new(
            area.x,
            area.y,
            close.map_or(area.width, |close| close.x - area.x),
            area.height,
        ),
        close,
    )
}

/// The ring around what has the keyboard.
pub fn ring(canvas: &mut Canvas, t: &Theme, area: Rect, radius: f32) {
    canvas.stroke_rect(
        area.expand(line::MARK),
        radius + line::MARK,
        line::MARK,
        t.ring(),
    );
}

/// A switch at the right of its row. `None` is one of several that differ.
pub fn switch(canvas: &mut Canvas, t: &Theme, area: Rect, on: Option<bool>, state: State) -> Rect {
    let [wide, high] = control::SWITCH;
    let track = Rect::new(
        area.right() - wide,
        area.center().y - high * 0.5,
        wide,
        high,
    );
    let share = on.map_or(0.5, f32::from);
    switch_at(
        canvas,
        t,
        track,
        [f32::from(on == Some(true)), share],
        state,
    );
    track
}

/// The same over all of `track`, on its way from off to on. `[lit, at]` is how much of the accent its track has and where its knob
/// is, both from 0 to 1.
pub fn switch_at(canvas: &mut Canvas, t: &Theme, track: Rect, [lit, at]: [f32; 2], state: State) {
    let room = track.height * 0.5;
    let fill = towards(t.filled(), t.accent.with_alpha(1.0), lit);
    let fill = if state == State::Over {
        towards(fill, t.ink().with_alpha(1.0), 0.1)
    } else {
        fill
    };
    let strength = if state == State::Off { OFF } else { 1.0 };
    canvas.rounded_rect(track, room, fill.with_alpha(strength));
    let knob = towards(t.knob(), Color::WHITE, lit);
    let x = track.x + room + (track.width - room * 2.0) * at;
    canvas.circle(
        Vec2::new(x, track.center().y),
        room - control::SWITCH_ROOM,
        knob,
    );
}

/// A box to tick, or a round one of several of which one holds.
pub fn tick(canvas: &mut Canvas, t: &Theme, area: Rect, is_round: bool, is_on: bool, state: State) {
    let round = if is_round {
        area.height * 0.5
    } else {
        t.radius(corner::FIELD)
    };
    let strength = if state == State::Off { OFF } else { 1.0 };
    let faded = |color: Color| color.with_alpha(color.a * strength);
    if !is_on {
        canvas.rounded_rect(area, round, faded(t.field()));
        canvas.stroke_rect(
            area,
            round,
            line::THIN,
            faded(if state == State::Over {
                t.quiet()
            } else {
                t.edge()
            }),
        );
        return;
    }
    let (fill, ink) = strong(t, t.accent, state);
    canvas.rounded_rect(area, round, faded(fill.unwrap_or(t.accent)));
    if is_round {
        canvas.circle(area.center(), area.height * 0.2, faded(ink));
    } else {
        sign(canvas, area, Icon::CHECK, icon::ARROW, faded(ink));
    }
}

/// A slider over the width of `area`. `share` is where its knob is, `None` for several that differ.
pub fn slider(canvas: &mut Canvas, t: &Theme, area: Rect, share: Option<f32>, state: State) {
    let at = share.map(|share| Vec2::new(slider_x(area, share), area.center().y));
    slider_track(canvas, t, area, at.map(|at| at.x), state);
    if let Some(at) = at {
        knob(canvas, t, at, state);
    }
}

/// A slider with two knobs, for a value that lies between two others. `shares` is where they are, the lower one first.
pub fn range(canvas: &mut Canvas, t: &Theme, area: Rect, shares: [f32; 2], state: State) {
    slider_track(canvas, t, area, None, state);
    let [low, high] = shares.map(|share| slider_x(area, share));
    let run = Rect::new(low, area.center().y - control::TRACK * 0.5, (high - low).max(0.0), control::TRACK);
    let strength = if state == State::Off { OFF } else { 1.0 };
    canvas.rounded_rect(run, control::TRACK * 0.5, t.accent.with_alpha(t.accent.a * strength));
    for x in [low, high] {
        knob(canvas, t, Vec2::new(x, area.center().y), state);
    }
}

fn knob(canvas: &mut Canvas, t: &Theme, at: Vec2, state: State) {
    let grown = if matches!(state, State::Over | State::Pressed) {
        line::THIN
    } else {
        0.0
    };
    canvas.circle(
        at + Vec2::new(0.0, line::THIN),
        control::KNOB + grown,
        t.shade(),
    );
    let knob = t.knob();
    canvas.circle(
        at,
        control::KNOB + grown,
        if state == State::Off {
            towards(t.panel(), knob, OFF)
        } else {
            knob
        },
    );
}

/// The line a slider runs on, up to `x` in the accent.
pub fn slider_track(canvas: &mut Canvas, t: &Theme, area: Rect, x: Option<f32>, state: State) {
    let track = Rect::new(
        area.x,
        area.center().y - control::TRACK * 0.5,
        area.width,
        control::TRACK,
    );
    canvas.rounded_rect(track, control::TRACK * 0.5, t.field());
    if let Some(x) = x {
        let strength = if state == State::Off { OFF } else { 1.0 };
        let run = Rect::new(track.x, track.y, x - track.x, track.height);
        canvas.rounded_rect(
            run,
            control::TRACK * 0.5,
            t.accent.with_alpha(t.accent.a * strength),
        );
    }
}

/// The thumb of a scroll bar. It has no track, so that what scrolls goes on up to its edge.
pub fn scroll<D: Draw2D>(canvas: &mut D, t: &Theme, thumb: Rect, state: State) {
    let strength = match state {
        State::Rest | State::Off => 0.45,
        State::Over => 0.65,
        State::Pressed => 0.85,
    };
    let round = thumb.width.min(thumb.height) * 0.5;
    canvas.rounded_rect(thumb, round, t.quiet().with_alpha(strength));
}

/// How much of something is done, over all of `track`. With `None` nobody knows it, and a piece goes over the track again and
/// again, whose way from 0 to 1 is `beat`.
pub fn progress(canvas: &mut Canvas, t: &Theme, track: Rect, share: Option<f32>, beat: f32) {
    /// How much of the track that piece covers.
    const PIECE: f32 = 0.3;
    let round = track.height * 0.5;
    canvas.rounded_rect(track, round, t.field());
    let [from, to] = share.map_or_else(
        || {
            let at = beat.rem_euclid(1.0) * (1.0 + PIECE);
            [(at - PIECE).max(0.0), at.min(1.0)]
        },
        |share| [0.0, share.clamp(0.0, 1.0)],
    );
    if to > from {
        let done = Rect::new(
            track.x + track.width * from,
            track.y,
            track.width * (to - from),
            track.height,
        );
        canvas.rounded_rect(done, round, t.accent);
    }
}

/// Where the knob of a slider is that has gone `share` of its way.
#[must_use]
pub fn slider_x(area: Rect, share: f32) -> f32 {
    area.x + control::KNOB + (area.width - control::KNOB * 2.0) * share.clamp(0.0, 1.0)
}

/// Which share of the slider a point is at, the way [`slider`] draws it.
#[must_use]
pub fn share_at(area: Rect, x: f32) -> f32 {
    ((x - area.x - control::KNOB) / (area.width - control::KNOB * 2.0).max(1.0)).clamp(0.0, 1.0)
}

/// The head of a panel with its title, cut off before `right`, where its buttons begin. Answers with where the title ends.
pub fn head(canvas: &mut Canvas, t: &Theme, area: Rect, title: &str, right: f32) -> f32 {
    head_in(canvas, area, title, right, t.ink())
}

/// The same with another ink, for a title that says how something is.
pub fn head_in(canvas: &mut Canvas, area: Rect, title: &str, right: f32, ink: Color) -> f32 {
    let room = Rect::new(
        area.x + space::EDGE,
        area.y,
        (right - area.x - space::EDGE).max(0.0),
        area.height,
    );
    word(canvas, bold(), room, title, text::NAME, ink)
}

/// A tab: its name, and a line below the chosen one. In a group that isn't in use that line is gray.
pub fn tab(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    name: &str,
    is_chosen: bool,
    is_in_use: bool,
    state: State,
) {
    let ink = if is_chosen || state == State::Over {
        t.ink()
    } else {
        t.quiet()
    };
    word_in_middle(
        canvas,
        if is_chosen { bold() } else { font },
        area,
        name,
        text::NAME,
        ink,
    );
    if is_chosen {
        let ink = if is_in_use {
            t.accent.with_alpha(1.0)
        } else {
            t.quiet()
        };
        canvas.fill_rect(
            Rect::new(area.x, area.bottom() - line::MARK, area.width, line::MARK),
            ink,
        );
    }
}

/// Names beside each other of which one is chosen.
pub fn segments(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    names: &[&str],
    chosen: Option<usize>,
    pointer: Option<Vec2>,
) {
    let wide = area.width / names.len().max(1) as f32;
    let pointed = pointer
        .filter(|point| area.contains(*point))
        .map(|point| ((point.x - area.x) / wide) as usize);
    // As large as there is room for all of them.
    let has_room = names
        .iter()
        .all(|name| font.measure(name, text::NAME).x + space::NEAR <= wide);
    let px = if has_room { text::NAME } else { text::SIDE };
    segments_at(canvas, font, t, area, names, [chosen, pointed], px);
}

/// Whether a segment `wide` pixels across has to shorten its name. One that fits needs no padding, it stands in the middle.
#[must_use]
pub(crate) fn segment_is_short(font: &Font, name: &str, px: f32, wide: f32) -> bool {
    font.measure(name, px).x + space::NEAR > wide
}

/// The same in a size of the caller's, with the place that is chosen and the one the pointer is over.
pub fn segments_at(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    names: &[&str],
    [chosen, pointed]: [Option<usize>; 2],
    px: f32,
) {
    canvas.rounded_rect(area, t.radius(corner::BUTTON), t.field());
    let wide = area.width / names.len().max(1) as f32;
    // A shortened name keeps away from the edges of the pill.
    let pad = (space::EDGE * (px / text::NAME)).min(wide * 0.2);
    let one = |at: usize| Rect::new(area.x + at as f32 * wide, area.y, wide, area.height);
    if let Some(at) = chosen {
        canvas.rounded_rect(
            one(at).expand(-line::MARK),
            t.radius(corner::FIELD),
            t.filled(),
        );
    }
    for (index, name) in names.iter().enumerate() {
        let place = one(index);
        let pad = if segment_is_short(font, name, px, wide) { pad } else { 0.0 };
        let inner = Rect::new(place.x + pad, place.y, (place.width - pad * 2.0).max(0.0), place.height);
        let ink = if [chosen, pointed].contains(&Some(index)) {
            t.ink()
        } else {
            t.quiet()
        };
        word_in_middle(canvas, font, inner, name, px, ink);
    }
}

/// How wide a tab is. A chosen one is bold and has the same room, so that nothing moves when another is chosen.
#[must_use]
pub fn tab_width(name: &str) -> f32 {
    bold().measure(name, text::NAME).x.ceil()
}

/// How far the stripes of an empty place are apart, and how wide each is.
const STRIPES: [f32; 2] = [14.0, 5.0];

/// A shade for a row that has nothing of its own to show, less than that of a row under the pointer.
#[must_use]
pub fn faint_shade(t: &Theme) -> Color {
    t.ink().with_alpha(if t.is_dark() { 0.027 } else { 0.055 })
}

/// Slanted stripes, which say that nothing is here. They are fast to `place` and not to the window. Only what is in `view` is drawn.
pub fn stripes(canvas: &mut Canvas, t: &Theme, place: Rect, view: Rect) {
    let Some(shown) = place.intersection(view) else {
        return;
    };
    if shown.width <= 0.0 || shown.height <= 0.0 {
        return;
    }
    let [apart, wide] = STRIPES;
    canvas.clipped(shown, |canvas| {
        // Every stripe goes up to the right. Its foot is at the bottom of what is shown.
        let bottom = shown.bottom();
        let offset = (bottom - place.y).rem_euclid(apart);
        let mut x = shown.x - shown.height - offset;
        while x < shown.right() + wide {
            // Longer than the row is high at both ends, or the clipped corners would show.
            let foot = Vec2::new(x - wide, bottom + wide);
            let head = Vec2::new(x + shown.height + wide, shown.y - wide);
            canvas.line(foot, head, wide, faint_shade(t));
            x += apart;
        }
    });
}

/// The ground of what floats over a scene.
pub fn plate(canvas: &mut Canvas, t: &Theme, area: Rect) {
    lifted(
        canvas,
        t,
        area,
        t.popup_radius(corner::FLOAT),
        t.plate(),
        Elevation::E2,
    );
}

/// Where something that is dragged can be let go: a line of dashes around it.
pub fn dashed_rect(canvas: &mut Canvas, area: Rect, ink: Color) {
    const DASH: f32 = 5.0;
    const STEP: f32 = 8.0;
    let along = |length: f32| (0..(length / STEP).ceil() as usize).map(move |at| (at as f32 * STEP, DASH.min(length - at as f32 * STEP)));
    for (from, long) in along(area.width) {
        for y in [area.y, area.bottom() - line::THIN] {
            canvas.fill_rect(Rect::new(area.x + from, y, long, line::THIN), ink);
        }
    }
    for (from, long) in along(area.height) {
        for x in [area.x, area.right() - line::THIN] {
            canvas.fill_rect(Rect::new(x, area.y + from, line::THIN, long), ink);
        }
    }
}

/// The ground of what opens over the rest, such as a menu.
pub fn popup(canvas: &mut Canvas, t: &Theme, area: Rect) {
    lifted(
        canvas,
        t,
        area,
        t.popup_radius(corner::FLOAT),
        t.popup(),
        Elevation::E2,
    );
}

/// A ground that stands `level` high over what is below it.
pub fn lifted(
    canvas: &mut Canvas,
    t: &Theme,
    area: Rect,
    radius: f32,
    fill: Color,
    level: Elevation,
) {
    if area.is_empty() {
        return;
    }
    shadow(canvas, t, area, radius, level);
    canvas.rounded_rect(area, radius, fill);
    if level != Elevation::Flat {
        canvas.stroke_rect(area, radius, line::THIN, t.ink().with_alpha(0.09));
    }
}

/// The shadow of what stands `level` high.
pub fn shadow(canvas: &mut Canvas, t: &Theme, area: Rect, radius: f32, level: Elevation) {
    let strength = if t.is_dark() { 1.0 } else { 0.45 };
    for &[down, blur, alpha] in level.shadows() {
        canvas.shadow(
            area.translate(Vec2::new(0.0, down)),
            radius,
            blur,
            t.shade().with_alpha(alpha * strength),
        );
    }
}

/// The arrow of a part that folds.
pub fn fold(canvas: &mut Canvas, t: &Theme, area: Rect, is_open: bool) {
    sign(
        canvas,
        area,
        if is_open { Icon::DOWN } else { Icon::RIGHT },
        icon::ARROW,
        t.quiet(),
    );
}

/// The line with the name of a part: the arrow, the name in bold, and at the right what holds while it is folded.
pub fn part(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    name: &str,
    says: &str,
    is_open: bool,
) {
    fold(
        canvas,
        t,
        Rect::new(area.x, area.y, icon::ARROW, area.height),
        is_open,
    );
    let x = area.x + icon::ARROW + space::NEAR + line::THIN;
    let end = word(
        canvas,
        bold(),
        Rect::new(x, area.y, area.right() - x, area.height),
        name,
        text::NAME,
        t.ink(),
    );
    let from = end + space::GAP;
    word_at_end(
        canvas,
        font,
        Rect::new(from, area.y, (area.right() - from).max(0.0), area.height),
        says,
        text::SIDE,
        t.quiet(),
    );
}

/// The line between two parts or two panels.
pub fn rule(canvas: &mut Canvas, t: &Theme, x: f32, y: f32, width: f32) {
    canvas.fill_rect(Rect::new(x, y, width, line::THIN), t.line());
}

/// The line in the middle of the gap between two panes. It is in the accent and thicker while it can be dragged or is.
pub fn split_line(canvas: &mut Canvas, t: &Theme, gap: Rect, axis: SplitAxis, is_lit: bool) {
    let (thick, ink) = if is_lit {
        (line::MARK, t.accent)
    } else {
        (line::THIN, t.line())
    };
    let pixel = canvas.pixel_scale().max(1.0);
    let on_a_pixel = |middle: f32| ((middle - thick * 0.5) * pixel).round() / pixel;
    let area = match axis {
        SplitAxis::Horizontal => Rect::new(on_a_pixel(gap.center().x), gap.y, thick, gap.height),
        SplitAxis::Vertical => Rect::new(gap.x, on_a_pixel(gap.center().y), gap.width, thick),
    };
    canvas.fill_rect(area, ink);
}

/// The fill of a row that is chosen or under the pointer. `glow` is how far it has come up, from 0 to 1.
pub fn row(canvas: &mut Canvas, t: &Theme, area: Rect, is_chosen: bool, glow: f32) {
    if is_chosen {
        canvas.rounded_rect(area, t.radius(corner::FIELD), t.chosen());
    } else if glow > 0.0 {
        canvas.rounded_rect(
            area,
            t.radius(corner::FIELD),
            t.ink().with_alpha(0.045 * glow),
        );
    }
}

/// A small text on a ground of its own, such as the number of maps on the thumbnail of a model. Answers with its area.
pub fn badge(canvas: &mut Canvas, font: &Font, t: &Theme, right: f32, y: f32, said: &str) -> Rect {
    badge_in(canvas, font, t, right, y, (said, t.ink()))
}

/// The same in an ink that says how something is, such as amber for what is missing.
pub fn badge_in(canvas: &mut Canvas, font: &Font, t: &Theme, right: f32, y: f32, (said, ink): (&str, Color)) -> Rect {
    let wide = font.measure(said, text::SMALL).x + space::NEAR * 2.0;
    let area = Rect::new(right - wide, y, wide, height::BADGE);
    canvas.rounded_rect(area, t.radius(corner::FIELD), t.window().with_alpha(0.8));
    word_in_middle(canvas, font, area, said, text::SMALL, ink);
    area
}

/// How wide the ground of some keys is.
#[must_use]
pub fn keys_width(font: &Font, keys: &str) -> f32 {
    (font.measure(keys, text::SMALL).x + space::NEAR * 2.0).max(height::BADGE)
}

/// The keys that do the same as a row, on a ground of their own that ends at `right`. Answers with its area.
pub fn keys(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    right: f32,
    middle: f32,
    keys: &str,
) -> Rect {
    let wide = keys_width(font, keys);
    let area = Rect::new(
        right - wide,
        middle - height::BADGE * 0.5,
        wide,
        height::BADGE,
    );
    canvas.rounded_rect(area, t.radius(corner::FIELD), t.field());
    word_in_middle(canvas, font, area, keys, text::SMALL, t.quiet());
    area
}

/// A stretch of time in a lane, in the color of what takes it, with its name as far as there is room.
pub fn stretch(canvas: &mut Canvas, font: &Font, t: &Theme, area: Rect, ink: Color, said: &str) {
    canvas.rounded_rect(area, t.radius(corner::FIELD), ink.with_alpha(0.24));
    canvas.stroke_rect(
        area,
        t.radius(corner::FIELD),
        line::THIN,
        ink.with_alpha(0.6),
    );
    let words = Rect::new(
        area.x + space::NEAR,
        area.y,
        (area.width - space::NEAR * 2.0).max(0.0),
        area.height,
    );
    word(canvas, font, words, said, text::SMALL, t.ink());
}

/// How far somebody is in something that has steps: a bar for each of them, green once it is done.
pub fn steps(canvas: &mut Canvas, t: &Theme, area: Rect, done: usize, of: usize) {
    let count = of.max(1) as f32;
    let wide = (area.width - space::TIGHT * (count - 1.0)) / count;
    for at in 0..of {
        let x = area.x + at as f32 * (wide + space::TIGHT);
        let ink = if at < done { t.go() } else { t.line() };
        canvas.rounded_rect(
            Rect::new(x, area.y, wide, area.height),
            area.height * 0.5,
            ink,
        );
    }
}

/// The light of an evening behind the lower edge of an empty page, such as a start screen. It is there to be felt and not to be
/// seen, and text on it reads as it does without it.
pub fn evening(canvas: &mut Canvas, t: &Theme, area: Rect) {
    let size = Vec2::new(area.width, area.height);
    let core = Rect::from_center_size(
        area.min() + size * Vec2::new(0.26, 1.1),
        size * Vec2::new(0.36, 0.08),
    );
    let strength = if t.is_dark() { 0.2 } else { 0.1 };
    canvas.shadow(
        core,
        core.height * 0.5,
        size.min_element() * 0.26,
        t.danger.with_alpha(strength),
    );
}

/// What stands at the end of an [`entry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behind<'a> {
    Nothing,
    /// The keys that do the same.
    Keys(&'a str),
    /// How it is with it, such as up to date.
    Says(&'a str),
}

/// One thing to do in a short list on open ground, as a start screen or the menu of a game has them: its icon, what it does,
/// and at the end its keys or how it is with it. Under the pointer its ground reaches a little beyond `area`, so that the icons
/// stand in line with what is above them.
#[expect(
    clippy::too_many_arguments,
    reason = "all of it is in every line of such a list"
)]
pub fn entry(
    canvas: &mut Canvas,
    font: &Font,
    t: &Theme,
    area: Rect,
    (icon, ink): (Icon, Color),
    name: &str,
    behind: Behind<'_>,
    state: State,
) {
    let glow = match state {
        State::Over => 1.0,
        State::Pressed => 2.0,
        State::Rest | State::Off => 0.0,
    };
    row(
        canvas,
        t,
        area.inset(Insets::symmetric(-space::INNER, 0.0)),
        false,
        glow,
    );
    let faded = if state == State::Off { OFF } else { 1.0 };
    let side = icon::USUAL;
    sign(
        canvas,
        Rect::new(area.x, area.y, side, area.height),
        icon,
        side,
        ink.with_alpha(ink.a * faded),
    );
    let mut words = Rect::from_corners(Vec2::new(area.x + side + space::EDGE, area.y), area.max());
    let end = match behind {
        Behind::Nothing => words.right(),
        Behind::Keys(said) => {
            keys(canvas, font, t, words.right(), words.center().y, said).x - space::GAP
        }
        Behind::Says(said) => {
            word_at_end(canvas, font, words, said, text::SIDE, t.quiet()) - space::GAP
        }
    };
    words.width = (end - words.x).max(0.0);
    let ink = t.ink();
    word(
        canvas,
        font,
        words,
        name,
        text::NAME,
        ink.with_alpha(ink.a * faded),
    );
}

/// Takes the corners off something that was drawn as a rectangle, with the color of what it lies on.
pub fn round_off(canvas: &mut Canvas, area: Rect, radius: f32, ground: Color) {
    // So wide that it reaches into the corner from the round line on.
    let wide = (radius * 0.5).ceil();
    canvas.stroke_rect(area.expand(wide), radius + wide, wide, ground);
}

/// The round mark of how something stands, filled or only a ring.
pub fn point(canvas: &mut Canvas, at: Vec2, ink: Color, is_filled: bool) {
    if is_filled {
        canvas.circle(at, control::POINT, ink);
    } else {
        let ring = Rect::from_center_size(at, Vec2::splat(control::POINT * 2.0));
        canvas.stroke_rect(ring, control::POINT, line::CARET, ink);
    }
}

/// Dots that say somebody has set this and it isn't what holds by itself.
pub fn dot(canvas: &mut Canvas, t: &Theme, at: Vec2) {
    canvas.circle(at, control::DOT, t.accent);
}
