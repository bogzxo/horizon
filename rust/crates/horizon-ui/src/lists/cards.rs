//! Cards beside and below each other, each with a thumbnail and its name below it.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Font, Image};
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, Pointer, PointerKind, ScrollPhase, ScrollUnit,
};

use super::{Taken, middle_cut};
use crate::accessibility::{AccessNode, Role};
use crate::look::files::Kind;
use crate::look::parts::{Face, Variant};
use crate::look::{Icon, OFF, State, card, corner, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::{Theme, Tone};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Widget};

/// How large cards are at both ends of [`CardLayout::new`]'s `size`, and up to where of it they are the rows of a list.
const SIZES: [f32; 2] = [0.6, 1.4];
const AS_LIST: f32 = 0.06;
/// How much larger than chosen cards get at most where there are only a few.
const FEW: f32 = 1.4;
/// How far a small image is enlarged at most, so that its pixels stay small.
const LARGEST: f32 = 5.0;
/// An image up to this many pixels is drawn pixel by pixel.
const SMALL: f32 = 64.0;
/// How far apart in seconds two presses on a card are at the most to be a double click, and how far a press may move that is
/// still one.
const DOUBLE: f64 = 0.4;
const STILL: f32 = 6.0;

/// How cards stand in a room: beside and below each other, or as the rows of a list.
#[derive(Clone, Copy, Debug)]
pub struct CardLayout {
    columns: usize,
    /// From the corner of one to those of the next beside it and below it.
    step: Vec2,
    size: Vec2,
    is_list: bool,
}

impl CardLayout {
    /// The size at which a card is as large as [`look::card`](crate::look::card) says.
    pub const USUAL: f32 = 0.5;

    /// For `count` cards in a `room`. `size` goes from 0 to 1, as a slider gives it, and at its lower end the cards are the
    /// rows of a list, each `row` high.
    pub fn new(size: f32, count: usize, room: Vec2, row: f32) -> Self {
        let width = room.x;
        if size < AS_LIST {
            let one = Vec2::new(width, row);
            return Self {
                columns: 1,
                step: one,
                size: one,
                is_list: true,
            };
        }
        let chosen = SIZES[0] + (SIZES[1] - SIZES[0]) * size.min(1.0);
        // A few of them take some of the room that would stay empty beside and below them.
        let beside = ((width + space::GAP) / count.max(1) as f32 - space::GAP) / card::WIDTH;
        let below = (room.y - card::WORDS - space::INNER) / card::PICTURE;
        let grown = (chosen * FEW).min(beside).min(below).max(chosen);
        let wide = (card::WIDTH * grown).round().min(width.max(1.0));
        let high = (card::PICTURE * grown).round() + card::WORDS;
        let columns = ((width + space::GAP) / (wide + space::GAP))
            .floor()
            .max(1.0) as usize;
        // What is left over goes between them, so that the last one ends where the room does.
        let beside = if columns > 1 {
            (width - wide) / (columns - 1) as f32
        } else {
            wide
        };
        Self {
            columns,
            step: Vec2::new(beside, high + space::INNER),
            size: Vec2::new(wide, high),
            is_list: false,
        }
    }

    pub const fn columns(&self) -> usize {
        self.columns
    }

    pub const fn is_list(&self) -> bool {
        self.is_list
    }

    /// Where a card is in `body`, scrolled down by `offset`.
    pub fn place(&self, body: Rect, at: usize, offset: f32) -> Rect {
        let corner = Vec2::new((at % self.columns) as f32, (at / self.columns) as f32) * self.step;
        Rect::from_min_size(body.min() + corner - Vec2::new(0.0, offset), self.size)
    }

    /// The card at a point, of `count`.
    pub fn at(&self, body: Rect, point: Vec2, count: usize, offset: f32) -> Option<usize> {
        let from = point - body.min() + Vec2::new(0.0, offset);
        if !body.contains(point) || from.min_element() < 0.0 {
            return None;
        }
        let column = ((from.x / self.step.x) as usize).min(self.columns - 1);
        let at = (from.y / self.step.y) as usize * self.columns + column;
        (at < count && self.place(body, at, offset).contains(point)).then_some(at)
    }

    /// How far `count` cards go on below a body of this height.
    pub fn overflow(&self, count: usize, height: f32) -> f32 {
        (count.div_ceil(self.columns) as f32 * self.step.y - height).max(0.0)
    }

    /// The first of those that can be seen.
    pub fn first(&self, offset: f32) -> usize {
        (offset / self.step.y) as usize * self.columns
    }

    /// The first one after those that can be seen in a room of this height.
    fn end(&self, offset: f32, height: f32) -> usize {
        ((offset + height).max(0.0) / self.step.y) as usize * self.columns + self.columns
    }

    /// How far it has to be scrolled for a card to be in sight, as near to `offset` as that goes.
    fn follow(&self, at: usize, offset: f32, height: f32) -> f32 {
        let top = (at / self.columns) as f32 * self.step.y;
        offset.min(top).max(top + self.size.y - height).max(0.0)
    }
}

/// What a card says and how it stands there, for a widget that draws and presses its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct CardFace<'a> {
    pub name: &'a str,
    /// The quiet line below the name.
    pub says: &'a str,
    pub is_chosen: bool,
    pub is_over: bool,
    /// It belongs to the card before it, as a texture does to its model.
    pub is_part: bool,
}

impl CardFace<'_> {
    /// The ground of the thumbnail and the two lines below it. Answers with where the thumbnail is.
    pub fn paint(&self, canvas: &mut Canvas, font: &Font, t: &Theme, place: Rect) -> Rect {
        let picture = Rect::new(
            place.x,
            place.y,
            place.width,
            (place.height - card::WORDS).max(0.0),
        );
        let ground = if self.is_over {
            t.filled()
        } else if self.is_part {
            t.field()
        } else {
            t.card()
        };
        canvas.rounded_rect(picture, t.radius(corner::BUTTON), ground);
        let words = Rect::new(
            place.x + space::HAIR,
            picture.bottom() + space::TIGHT,
            (place.width - space::HAIR * 2.0).max(0.0),
            card::WORDS - space::TIGHT,
        );
        let first = Rect::new(words.x, words.y, words.width, (words.height * 0.5).round());
        let second = Rect::new(
            words.x,
            first.bottom(),
            words.width,
            words.height - first.height,
        );
        // Its end says as much as its beginning, `rock_diffuse` and `rock_normal`.
        let name = middle_cut(font, self.name, text::NAME, first.width);
        parts::word(canvas, font, first, &name, text::NAME, self.ink(t));
        parts::word(canvas, font, second, self.says, text::SMALL, t.quiet());
        picture
    }

    /// The card with its words on it, below a thumbnail that fills the rest, as a project or a template has one. `art` paints
    /// the thumbnail, and `ground` is what the card lies on.
    pub fn paint_captioned(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        place: Rect,
        ground: Color,
        art: impl FnOnce(&mut Canvas, Rect),
    ) {
        let radius = t.radius(corner::FLOAT);
        let picture = Rect::new(
            place.x,
            place.y,
            place.width,
            (place.height - card::CAPTION).max(0.0),
        );
        canvas.rounded_rect(place, radius, t.card());
        if !picture.is_empty() {
            canvas.clipped(picture, |canvas| art(canvas, picture));
        }
        if self.is_over {
            canvas.rounded_rect(place, radius, t.ink().with_alpha(0.05));
        }
        parts::round_off(canvas, place, radius, ground.with_alpha(1.0));
        let line = font.line_height(text::NAME).ceil();
        let step = line + space::TIGHT;
        let top = picture.bottom() + ((card::CAPTION - line - step) * 0.5).round();
        let row = |at: f32| {
            Rect::new(
                place.x + space::EDGE,
                top + at * step,
                (place.width - space::EDGE * 2.0).max(0.0),
                line,
            )
        };
        let name = middle_cut(parts::bold(), self.name, text::NAME, row(0.0).width);
        parts::word(canvas, parts::bold(), row(0.0), &name, text::NAME, t.ink());
        parts::word(canvas, font, row(1.0), self.says, text::SIDE, t.quiet());
        let (thick, ink) = if self.is_chosen {
            (line::MARK, t.accent)
        } else {
            (line::THIN, t.faint_line())
        };
        canvas.stroke_rect(place, radius, thick, ink);
    }

    /// The line around the thumbnail of a chosen card, over whatever is on it.
    pub fn paint_edge(&self, canvas: &mut Canvas, t: &Theme, picture: Rect) {
        if self.is_chosen {
            canvas.stroke_rect(
                picture.expand(line::THIN),
                t.radius(corner::BUTTON) + line::THIN,
                line::MARK,
                t.accent,
            );
        }
    }

    /// The card as a row of a list: a small thumbnail that `art` paints, the name, `behind` it such as its folder, and at the
    /// right what it says. Answers with where that begins.
    pub fn paint_row(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        place: Rect,
        behind: &str,
        art: impl FnOnce(&mut Canvas, Rect),
    ) -> f32 {
        parts::row(
            canvas,
            t,
            place,
            self.is_chosen,
            if self.is_over { 1.0 } else { 0.0 },
        );
        let side = icon::USUAL + space::TIGHT;
        let spot = Rect::new(
            place.x + space::INNER,
            place.center().y - side * 0.5,
            side,
            side,
        );
        art(canvas, spot);
        let from = spot.right() + space::INNER;
        let words = Rect::new(
            from,
            place.y,
            (place.right() - space::INNER - from).max(0.0),
            place.height,
        );
        let begins = parts::word_at_end(canvas, font, words, self.says, text::SIDE, t.quiet());
        let room = Rect::new(
            words.x,
            words.y,
            (begins - space::GAP - words.x).max(0.0),
            words.height,
        );
        let name = middle_cut(font, self.name, text::NAME, room.width);
        let end = parts::word(canvas, font, room, &name, text::NAME, self.ink(t));
        let rest = Rect::new(
            end + space::GAP,
            room.y,
            (room.right() - end - space::GAP).max(0.0),
            room.height,
        );
        if !behind.is_empty() && rest.width > space::APART {
            parts::word(canvas, font, rest, behind, text::SIDE, t.quiet());
        }
        begins
    }

    fn ink(&self, t: &Theme) -> Color {
        if self.is_chosen {
            t.chosen_ink()
        } else {
            t.ink()
        }
    }
}

/// A large card that is an image, with its name, a line and a button over the lower edge, such as the project or the saved game
/// that goes on.
#[derive(Clone, Copy, Debug)]
pub struct Poster<'a> {
    pub name: &'a str,
    pub says: &'a str,
    pub button: Face<'a>,
    /// It is the one that Enter takes.
    pub is_chosen: bool,
    pub state: State,
}

impl Poster<'_> {
    /// From here on its lower edge is so dark, or so light in a light theme, that words can be read over any image.
    const VEIL: f32 = 0.8;

    /// Where its button is in `place`.
    #[must_use]
    pub fn button(&self, font: &Font, place: Rect) -> Rect {
        let size = Vec2::new(
            parts::button_width(font, self.button, Variant::Primary) + space::NEAR * 2.0,
            height::BUTTON + space::TIGHT,
        );
        Rect::from_min_size(
            place.max() - Vec2::new(space::APART, space::STEP) - size,
            size,
        )
    }

    /// Where the name and the line below it stand in `place`.
    fn words(&self, font: &Font, place: Rect) -> [Rect; 2] {
        let button = self.button(font, place);
        let left = place.x + space::APART;
        let wide = (button.x - space::APART - left).max(0.0);
        let says = font.line_height(text::NAME).ceil();
        let name = parts::bold().line_height(text::PAGE).ceil();
        let says = Rect::new(left, button.bottom() - says, wide, says);
        [
            Rect::new(left, says.y - space::HAIR - name, wide, name),
            says,
        ]
    }

    /// The part of `place` with no words over it. An image can go on beneath them, text would mix with them.
    #[must_use]
    pub fn above_words(&self, font: &Font, place: Rect) -> Rect {
        let [name, _] = self.words(font, place);
        Rect::from_corners(place.min(), Vec2::new(place.right(), name.y.max(place.y)))
    }

    /// `art` paints the image, and `ground` is what the card lies on.
    pub fn paint(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        place: Rect,
        ground: Color,
        art: impl FnOnce(&mut Canvas, Rect),
    ) {
        let radius = t.radius(corner::FLOAT);
        canvas.rounded_rect(place, radius, t.card());
        canvas.clipped(place, |canvas| art(canvas, place));
        let [name, says] = self.words(font, place);
        let veil = |share: f32| t.window().with_alpha(share);
        let from = (name.y - space::APART * 3.0).max(place.y);
        let upper = Rect::from_corners(Vec2::new(place.x, from), Vec2::new(place.right(), name.y));
        let lower = Rect::from_corners(Vec2::new(place.x, name.y), place.max());
        canvas.gradient(upper, 0.0, veil(0.0), veil(Self::VEIL), false);
        canvas.gradient(lower, 0.0, veil(Self::VEIL), veil(0.94), false);
        parts::round_off(canvas, place, radius, ground.with_alpha(1.0));
        parts::word(canvas, parts::bold(), name, self.name, text::PAGE, t.ink());
        parts::word(canvas, font, says, self.says, text::NAME, t.ink());
        parts::button(
            canvas,
            font,
            t,
            self.button(font, place),
            self.button,
            Variant::Primary,
            self.state,
        );
        let (thick, ink) = if self.is_chosen {
            (line::MARK, t.accent)
        } else {
            (line::THIN, t.faint_line())
        };
        canvas.stroke_rect(place, radius, thick, ink);
    }
}

/// An image over all of `area`, with what is too much of it left out on both sides.
pub fn cover(canvas: &mut Canvas, area: Rect, image: &Image) {
    let size = image.size();
    if area.is_empty() || size.min_element() <= 0.0 {
        return;
    }
    let shown = area.size() * (size.x / area.width).min(size.y / area.height);
    canvas.sprite(
        image,
        Rect::from_min_size((size - shown) * 0.5, shown),
        area,
        Color::WHITE,
    );
}

/// An image that fills a thumbnail with round corners. `ground` is what the card stands on.
pub fn paint_cover(canvas: &mut Canvas, t: &Theme, picture: Rect, image: &Image, ground: Color) {
    if picture.is_empty() {
        return;
    }
    cover(canvas, picture, image);
    parts::round_off(
        canvas,
        picture,
        t.radius(corner::BUTTON),
        ground.with_alpha(1.0),
    );
}

/// What stands on a card without an image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CardSign {
    Icon(Icon, Tone),
    /// The icon of a kind of file in its color.
    File(Kind),
}

/// A few words on the corner of a thumbnail, such as how many textures belong to a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardBadge {
    pub says: String,
    /// What a press on it does. Without it a press is one on the card.
    pub tip: String,
    /// What its color says, such as the amber of a file with a problem. `Neutral` is the ink of the names.
    pub tone: Tone,
}

/// Cards that are only made when they are drawn, for as many as there are.
pub trait CardSource {
    fn count(&self) -> usize;

    /// The card at a place. `pixels` is how large its thumbnail is on the screen, for who has the image in several sizes.
    fn card(&self, at: usize, pixels: f32) -> Card;

    /// What its tooltip says.
    fn tip(&self, _at: usize) -> Option<String> {
        None
    }
}

/// One card of a [`CardGrid`].
#[derive(Clone, Debug)]
pub struct Card {
    pub name: String,
    /// The quiet line below the name.
    pub says: String,
    /// Where it is, such as its folder. Only the rows of a list have the room to say it.
    pub place: String,
    pub badge: Option<CardBadge>,
    /// It belongs to the card before it, as a texture does to its model.
    pub is_part: bool,
    /// It can't be shown as it is, which its tooltip says more about.
    pub is_wrong: bool,
    /// Its image is still to come.
    pub is_faint: bool,
    pub image: Option<Image>,
    /// The part of the image that is meant, `None` for all of it.
    pub source: Option<Rect>,
    /// The borders of an image that is drawn in nine slices, so that it fills any place.
    pub border: Insets,
    pub tint: Color,
    /// Whether the image fills the thumbnail, as a screenshot does, or stands on it as it is.
    pub covers: bool,
    /// What stands there without an image.
    pub sign: CardSign,
}

/// A card that goes with the pointer to a place in a scene or a picture, where it can be let go.
#[derive(Clone, Debug, Default)]
pub struct CarriedCard {
    pub name: String,
    pub says: String,
    pub image: Option<Image>,
    /// What comes of it when it is let go there. Each stands in a line of its own.
    pub does: Vec<String>,
}

impl CarriedCard {
    /// The card with the pointer `at` a point of it. While that is over the `view`, the `target` in it has a line of dashes around it
    /// and says below what comes of it.
    pub fn paint(&self, ctx: &mut Paint<'_>, at: Vec2, (view, target): (Rect, Rect)) {
        let (canvas, font, t) = (&mut *ctx.canvas, ctx.font, ctx.theme);
        if view.contains(at) {
            let target = target.expand(space::GAP).intersection(view.expand(-space::INNER)).unwrap_or(view);
            canvas.fill_rect(target, t.accent.with_alpha(0.1));
            parts::dashed_rect(canvas, target, t.accent);
            self.paint_words(canvas, (font, t), Vec2::new(target.center().x, target.bottom() - space::GAP));
        }
        let corner = at - Vec2::new(card::WIDTH * 0.7, card::PICTURE * 0.6);
        let place = Rect::from_min_size(corner.round(), Vec2::new(card::WIDTH, card::PICTURE + card::WORDS));
        parts::plate(canvas, t, place.expand(space::NEAR));
        let picture = CardFace { name: &self.name, says: &self.says, ..CardFace::default() }.paint(canvas, font, t, place);
        if let Some(image) = &self.image {
            parts::image_in(canvas, picture.expand(-space::TIGHT), image);
        }
    }

    /// What comes of it, on a ground of its own that ends at this point. The first line is the main one.
    fn paint_words(&self, canvas: &mut Canvas, (font, t): (&Font, &Theme), below: Vec2) {
        let high = font.line_height(text::SMALL).ceil();
        let wide = self.does.iter().map(|says| font.measure(says, text::SMALL).x).fold(0.0, f32::max).ceil();
        if wide <= 0.0 {
            return;
        }
        let size = Vec2::new(wide, high * self.does.len() as f32) + Vec2::new(space::GAP, space::NEAR) * 2.0;
        let area = Rect::from_min_size((below - Vec2::new(size.x * 0.5, size.y)).round(), size);
        parts::popup(canvas, t, area);
        for (at, says) in self.does.iter().enumerate() {
            let line = Rect::new(area.x, area.y + space::NEAR + high * at as f32, area.width, high);
            parts::word_in_middle(canvas, font, line, says, text::SMALL, if at == 0 { t.ink() } else { t.quiet() });
        }
    }
}

impl Card {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            says: String::new(),
            place: String::new(),
            badge: None,
            is_part: false,
            is_wrong: false,
            is_faint: false,
            image: None,
            source: None,
            border: Insets::ZERO,
            tint: Color::WHITE,
            covers: false,
            sign: CardSign::Icon(Icon::FILE, Tone::Neutral),
        }
    }

    #[must_use]
    pub fn that_says(mut self, says: impl Into<String>) -> Self {
        self.says = says.into();
        self
    }

    #[must_use]
    pub fn with_image(mut self, image: Image) -> Self {
        self.image = Some(image);
        self
    }

    /// An image that fills the thumbnail.
    #[must_use]
    pub fn with_cover(mut self, image: Image) -> Self {
        self.covers = true;
        self.with_image(image)
    }

    #[must_use]
    pub fn with_source(mut self, source: Rect) -> Self {
        self.source = Some(source);
        self
    }

    #[must_use]
    pub fn with_nine_slice(mut self, border: Insets) -> Self {
        self.border = border;
        self
    }

    #[must_use]
    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    #[must_use]
    pub fn with_sign(mut self, sign: Icon, tone: Tone) -> Self {
        self.sign = CardSign::Icon(sign, tone);
        self
    }

    /// The icon of a kind of file.
    #[must_use]
    pub const fn with_kind(mut self, kind: Kind) -> Self {
        self.sign = CardSign::File(kind);
        self
    }

    #[must_use]
    pub fn with_badge(mut self, says: impl Into<String>, tip: impl Into<String>) -> Self {
        self.badge = Some(CardBadge { says: says.into(), tip: tip.into(), tone: Tone::Neutral });
        self
    }

    /// The color of its badge, if it has one.
    #[must_use]
    pub fn with_badge_tone(mut self, tone: Tone) -> Self {
        if let Some(badge) = &mut self.badge {
            badge.tone = tone;
        }
        self
    }

    const fn face(&self, is_chosen: bool, is_over: bool) -> CardFace<'_> {
        CardFace { name: self.name.as_str(), says: self.says.as_str(), is_chosen, is_over, is_part: self.is_part }
    }

    fn paint_sign(&self, canvas: &mut Canvas, t: &Theme, picture: Rect) {
        let px = (picture.height * card::SIGN).round().max(icon::USUAL);
        let ink = |ink: Color| if self.is_faint { ink.with_alpha(OFF) } else { ink };
        match self.sign {
            CardSign::Icon(sign, tone) => parts::sign(canvas, picture, sign, px, ink(t.ink_of(tone))),
            CardSign::File(kind) => kind.paint(canvas, picture, px, ink(kind.color(t))),
        }
    }

    fn paint_art(&self, canvas: &mut Canvas, t: &Theme, picture: Rect, room: Rect) {
        let image = self
            .image
            .as_ref()
            .filter(|image| image.size().min_element() > 0.0);
        let Some(image) = image else {
            return self.paint_sign(canvas, t, picture);
        };
        let source = self
            .source
            .unwrap_or_else(|| Rect::from_min_size(Vec2::ZERO, image.size()));
        if source.is_empty() || room.is_empty() {
            return;
        }
        if self.border != Insets::ZERO {
            canvas.nine_slice(image, source, room, self.border, self.tint);
            return;
        }
        let fit = (room.width / source.width)
            .min(room.height / source.height)
            .min(LARGEST);
        // The pixels of a small one are all as large as each other.
        let fit = if fit > 1.0 && source.width.max(source.height) <= SMALL { fit.floor() } else { fit };
        let size = source.size() * fit;
        canvas.sprite(
            image,
            source,
            Rect::from_min_size(room.center() - size * 0.5, size),
            self.tint,
        );
    }
}

/// How a card is drawn.
#[derive(Clone, Copy)]
struct Spot {
    area: Rect,
    /// What the card stands on.
    ground: Color,
    is_list: bool,
    is_chosen: bool,
    is_over: bool,
    has_keys: bool,
}

/// Where the badge of a card is: in the corner of its thumbnail, or before what the row says, which begins at `end`.
fn badge_place(font: &Font, says: &str, area: Rect, end: f32, is_list: bool) -> Rect {
    let wide = font.measure(says, text::SMALL).x + space::NEAR * 2.0;
    if is_list {
        return Rect::new(end - space::GAP - wide, area.center().y - height::BADGE * 0.5, wide, height::BADGE);
    }
    Rect::new(end - space::NEAR - wide, area.y + space::NEAR, wide, height::BADGE)
}

/// A press that may still become a drag of the whole grid.
#[derive(Clone, Copy, Debug)]
struct Held {
    from: f32,
    scroll: f32,
    is_dragged: bool,
    /// A finger or a pen, which pull the grid along and let it coast.
    is_touch: bool,
    last: f32,
    time: f64,
    /// In pixels a second, down positive.
    speed: f32,
}

/// Cards to choose from, such as projects, models or images. A press or the arrow keys choose one and say
/// [`Action::Selected`] with its number, and a double click or Enter says [`Action::Submitted`] with its name. A press on the badge of
/// one says [`Action::Command`] with its number.
#[derive(Clone, Default)]
pub struct CardGrid {
    cards: Vec<Card>,
    /// Those that aren't here but made when they are drawn. There is no filter for them.
    source: Option<Rc<dyn CardSource>>,
    filter: String,
    /// Those that the filter lets through.
    shown: Vec<usize>,
    chosen: Option<usize>,
    /// How the chosen one was taken last.
    taken: Taken,
    size: Option<f32>,
    /// What it says without a card.
    empty: String,
    row: f32,
    scroll_y: f32,
    ease: ScrollEase,
    pointer: Option<Vec2>,
    held: Option<Held>,
    pressed: Option<(f64, usize)>,
    wheeled: f64,
    /// Another card is chosen and comes into sight with the next tick.
    follows: bool,
}

impl std::fmt::Debug for CardGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut told = f.debug_struct("CardGrid");
        told.field("count", &self.count()).field("chosen", &self.chosen).field("scroll", &self.scroll_y);
        told.finish_non_exhaustive()
    }
}

impl CardGrid {
    /// `empty` is what it says without a card.
    pub fn new(empty: impl Into<String>) -> Self {
        Self {
            empty: empty.into(),
            row: crate::look::Density::default().row(),
            ease: ScrollEase::new(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_cards(mut self, cards: Vec<Card>) -> Self {
        self.set_cards(cards);
        self
    }

    /// Shows the cards of a source, and as many of them as it has at the time. One that is chosen anew comes into sight.
    pub(crate) fn show(&mut self, source: Rc<dyn CardSource>, chosen: Option<usize>, size: f32, empty: String) {
        self.source = Some(source);
        self.empty = empty;
        if self.size != Some(size) {
            self.set_size(size);
        }
        if self.chosen != chosen {
            self.choose(chosen);
        }
    }

    /// How many cards are on show.
    pub fn count(&self) -> usize {
        self.source.as_ref().map_or(self.shown.len(), |source| source.count())
    }

    /// The number of the card at a place on show.
    fn number(&self, place: usize) -> Option<usize> {
        match &self.source {
            Some(source) => (place < source.count()).then_some(place),
            None => self.shown.get(place).copied(),
        }
    }

    /// Where a card is on show.
    fn spot_of(&self, number: usize) -> Option<usize> {
        match &self.source {
            Some(source) => (number < source.count()).then_some(number),
            None => self.shown.iter().position(|&at| at == number),
        }
    }

    /// Its cards as they are drawn, with a thumbnail of so many pixels.
    fn with_card<T>(&self, number: usize, pixels: f32, run: impl FnOnce(&Card) -> T) -> Option<T> {
        match &self.source {
            Some(source) => (number < source.count()).then(|| run(&source.card(number, pixels))),
            None => self.cards.get(number).map(run),
        }
    }

    /// Brings the chosen card into sight.
    pub(crate) const fn reveal(&mut self) {
        self.follows = true;
    }

    pub(crate) fn scroll_to_top(&mut self) {
        self.ease.stop();
        self.scroll_y = 0.0;
        self.follows = false;
    }

    /// How the chosen card was taken: with one press, with two, or with Enter.
    pub const fn taken(&self) -> Taken {
        self.taken
    }

    /// The card at a point.
    pub(crate) fn card_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        self.number(self.at(bounds, point)?)
    }

    /// The card that the pointer is on.
    pub(crate) fn pointed(&self, bounds: Rect) -> Option<usize> {
        self.card_at(bounds, self.pointer?)
    }

    /// Where a card is, as long as it can be seen.
    pub(crate) fn place(&self, bounds: Rect, number: usize) -> Option<Rect> {
        let place = self.spot_of(number)?;
        Some(self.layout(bounds.size()).place(bounds, place, self.scroll_y))
    }

    /// The press isn't one on a card any more, as the card goes with the pointer from here on.
    pub(crate) fn let_be(&mut self) {
        (self.held, self.pressed) = (None, None);
    }

    pub fn set_cards(&mut self, cards: Vec<Card>) {
        self.source = None;
        self.cards = cards;
        self.chosen = self.chosen.filter(|&at| at < self.cards.len());
        self.sift();
    }

    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    /// Leaves only the cards in sight whose name has this in it.
    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.trim().to_lowercase();
        self.ease.stop();
        self.scroll_y = 0.0;
        self.sift();
    }

    fn sift(&mut self) {
        let fits =
            |card: &Card| self.filter.is_empty() || card.name.to_lowercase().contains(&self.filter);
        let cards = self.cards.iter().enumerate();
        self.shown = cards
            .filter(|(_, card)| fits(card))
            .map(|(at, _)| at)
            .collect();
        self.follows = true;
    }

    /// The numbers of the cards that the filter lets through.
    pub fn shown(&self) -> &[usize] {
        &self.shown
    }

    /// How large they are, from 0, where they are the rows of a list, to 1.
    pub fn set_size(&mut self, size: f32) {
        self.size = Some(size.clamp(0.0, 1.0));
        self.follows = true;
    }

    pub fn choose(&mut self, at: Option<usize>) {
        self.chosen = at.filter(|&at| self.spot_of(at).is_some() || at < self.cards.len());
        self.follows |= self.chosen.is_some();
    }

    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    fn layout(&self, room: Vec2) -> CardLayout {
        CardLayout::new(
            self.size.unwrap_or(CardLayout::USUAL),
            self.count(),
            room,
            self.row,
        )
    }

    fn most(&self, bounds: Rect) -> f32 {
        self.layout(bounds.size())
            .overflow(self.count(), bounds.height)
    }

    /// Which of those in sight is at a point.
    fn at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        self.layout(bounds.size())
            .at(bounds, point, self.count(), self.scroll_y)
    }

    fn take(&mut self, ctx: &mut EventCtx, place: usize) {
        let Some(at) = self.number(place) else {
            return;
        };
        self.chosen = Some(at);
        self.taken = Taken::Pressed;
        self.follows = true;
        ctx.emit(Action::Selected(at));
    }

    fn submit(&mut self, ctx: &mut EventCtx, taken: Taken) {
        let chosen = self.chosen.filter(|&at| self.spot_of(at).is_some());
        let name = chosen.and_then(|at| self.with_card(at, 0.0, |card| card.name.clone()));
        if let Some(name) = name {
            self.taken = taken;
            ctx.emit(Action::Submitted(name));
        }
    }

    /// The badge of a card at a place, which can be pressed.
    fn badge_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<(usize, CardBadge)> {
        let place = self.at(bounds, point)?;
        let number = self.number(place)?;
        let layout = self.layout(bounds.size());
        let area = layout.place(bounds, place, self.scroll_y);
        let (says, badge) = self.with_card(number, 0.0, |card| {
            let badge = card.badge.clone().filter(|badge| !badge.tip.is_empty())?;
            Some((card.says.clone(), badge))
        })??;
        let end = if layout.is_list() {
            area.right() - space::INNER - font.measure(&says, text::SIDE).x
        } else {
            area.right()
        };
        let its = badge_place(font, &badge.says, area, end, layout.is_list());
        its.contains(point).then_some((number, badge))
    }

    fn paint_card(&self, canvas: &mut Canvas, font: &Font, t: &Theme, card: &Card, spot: Spot) {
        let Spot { mut area, ground, is_list, is_chosen, is_over, has_keys } = spot;
        let face = card.face(is_chosen, is_over);
        let badge = |canvas: &mut Canvas, area: Rect, end: f32| {
            if let Some(badge) = &card.badge {
                let its = badge_place(font, &badge.says, area, end, is_list);
                let ink = if badge.tone == Tone::Neutral { t.ink() } else { t.ink_of(badge.tone) };
                parts::badge_in(canvas, font, t, its.right(), its.y, (&badge.says, ink));
            }
        };
        if is_list {
            if card.is_part {
                area = Rect::new(area.x + space::STEP, area.y, (area.width - space::STEP).max(0.0), area.height);
            }
            let end = face.paint_row(canvas, font, t, area, &card.place, |canvas, spot| card.paint_art(canvas, t, spot, spot));
            return badge(canvas, area, end);
        }
        let picture = face.paint(canvas, font, t, area);
        match &card.image {
            Some(image) if card.covers => paint_cover(canvas, t, picture, image, ground),
            _ => card.paint_art(canvas, t, picture, picture.expand(-space::INNER)),
        }
        face.paint_edge(canvas, t, picture);
        if card.is_wrong {
            let corner = Rect::new(picture.x + space::NEAR, picture.y + space::NEAR, icon::USUAL, icon::USUAL);
            parts::sign(canvas, corner, Icon::WARNING, icon::USUAL, t.held());
        }
        badge(canvas, area, picture.right());
        if is_chosen && has_keys {
            parts::ring(canvas, t, picture.expand(line::MARK), t.radius(corner::BUTTON) + line::MARK);
        }
    }

    fn drag(&mut self, ctx: &EventCtx, pointer: &Pointer, time: f64) -> bool {
        let most = self.most(ctx.bounds);
        let Some(held) = &mut self.held else {
            return false;
        };
        let y = pointer.position.y;
        held.is_dragged |= held.is_touch && (y - held.from).abs() > STILL;
        if !held.is_dragged {
            return false;
        }
        let (by, dt) = (held.last - y, (time - held.time).max(1.0 / 240.0) as f32);
        self.ease.precise(
            &mut self.scroll_y,
            by,
            most,
            ctx.bounds.height,
            Appearance::motion_speed(),
            true,
            false,
            dt,
            false,
        );
        let now = by / dt;
        held.speed = if held.speed == 0.0 {
            now
        } else {
            held.speed * 0.4 + now * 0.6
        };
        (held.last, held.time) = (y, time);
        true
    }

    fn let_go(&mut self, ctx: &mut EventCtx, at: Vec2, time: f64) {
        let Some(held) = self.held.take() else { return };
        ctx.release();
        ctx.consume();
        if held.is_dragged {
            // A flick lets the grid coast on, easing to where it comes to rest.
            let coast = held.speed.clamp(-6000.0, 6000.0) * 0.35;
            if time - held.time < 0.1 && Appearance::motion_speed() > 0.0 && coast.abs() > 20.0 {
                let most = self.most(ctx.bounds);
                self.ease.to((self.scroll_y + coast).clamp(0.0, most), most);
            }
            return;
        }
        if let Some((number, _)) = self.badge_at(&ctx.font, ctx.bounds, at) {
            ctx.emit(Action::Command(number as u64));
            return ctx.redraw();
        }
        let Some(place) = self.at(ctx.bounds, at) else {
            return;
        };
        self.take(ctx, place);
        if self
            .pressed
            .take()
            .is_some_and(|(before, last)| last == place && time - before < DOUBLE)
        {
            self.submit(ctx, Taken::Twice);
        } else {
            self.pressed = Some((time, place));
        }
        ctx.redraw();
    }

    fn step(&mut self, ctx: &mut EventCtx, key: Key) -> bool {
        let Some(last) = self.count().checked_sub(1) else {
            return false;
        };
        let layout = self.layout(ctx.bounds.size());
        let columns = layout.columns();
        let page = ((ctx.bounds.height / layout.step.y) as usize).max(1) * columns;
        let now = self.chosen.and_then(|chosen| self.spot_of(chosen));
        let place = match (key, now) {
            (Key::Home, _) => 0,
            (Key::End, _) => last,
            (Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown, None) => 0,
            (Key::PageUp, Some(at)) => at.checked_sub(page).unwrap_or(at % columns),
            (Key::PageDown, Some(at)) if at + page <= last => at + page,
            (Key::PageDown, Some(_)) => last,
            (Key::Left, Some(at)) => at.saturating_sub(1),
            (Key::Right, Some(at)) => (at + 1).min(last),
            (Key::Up, Some(at)) => at.checked_sub(columns).unwrap_or(at),
            (Key::Down, Some(at)) => (at + columns).min(last),
            _ => return false,
        };
        if now != Some(place) {
            self.take(ctx, place);
        }
        true
    }

    fn wheel(&mut self, ctx: &mut EventCtx, scroll: &horizon_input::Scroll, time: f64) {
        let most = self.most(ctx.bounds);
        let delta = scroll.pixels(ctx.bounds.size()).y;
        let speed = Appearance::motion_speed();
        let dt = (time - self.wheeled).clamp(1.0 / 240.0, 0.25) as f32;
        self.wheeled = time;
        let moved = if scroll.unit == ScrollUnit::Lines {
            let from = self.ease.goal.unwrap_or(self.scroll_y);
            let moves = (from - delta).clamp(0.0, most) != from;
            if moves && speed <= 0.0 {
                self.ease.stop();
                self.scroll_y = (self.scroll_y - delta).clamp(0.0, most);
            } else if moves {
                self.ease.wheel(self.scroll_y, -delta, most);
            }
            moves
        } else {
            let (held, gliding) = (
                scroll.phase == ScrollPhase::Touching,
                scroll.phase == ScrollPhase::Momentum,
            );
            let is_page = scroll.unit == ScrollUnit::Pages;
            self.ease.precise(
                &mut self.scroll_y,
                -delta,
                most,
                ctx.bounds.height,
                speed,
                held,
                gliding,
                dt,
                is_page,
            )
        };
        if moved {
            ctx.consume();
            ctx.redraw();
        }
    }
}

impl Widget for CardGrid {
    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().list;
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let wide = available.x.max(card::WIDTH);
        Vec2::new(
            wide,
            self.layout(Vec2::new(wide, 0.0))
                .overflow(self.count().max(1), 0.0),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, font, t) = (ctx.bounds, ctx.font, ctx.theme);
        let count = self.count();
        if count == 0 {
            parts::word(
                ctx.canvas,
                font,
                Rect::new(bounds.x, bounds.y, bounds.width, self.row),
                &self.empty,
                text::NAME,
                t.quiet(),
            );
            return;
        }
        let layout = self.layout(bounds.size());
        let offset = self.scroll_y + self.ease.over.stretch;
        let over = self
            .pointer
            .filter(|_| ctx.hovered && self.held.is_none_or(|held| !held.is_dragged));
        let over = over.and_then(|point| layout.at(bounds, point, count, offset));
        let has_keys = ctx.focus_visible();
        let pixels = layout.size.x.max(layout.size.y) * ctx.canvas.pixel_scale();
        let pixels = if layout.is_list() { (icon::USUAL + space::TIGHT) * ctx.canvas.pixel_scale() } else { pixels };
        // The line around a chosen card reaches over it.
        let inside = Rect::new(
            bounds.x - line::MARK,
            bounds.y - line::MARK,
            bounds.width + line::MARK * 2.0,
            bounds.height + line::MARK,
        );
        ctx.canvas.clipped(inside, |canvas| {
            for place in layout.first(offset.max(0.0))..layout.end(offset, bounds.height).min(count) {
                let area = layout.place(bounds, place, offset);
                let Some(number) = self.number(place).filter(|_| area.y <= bounds.bottom()) else {
                    break;
                };
                let spot = Spot {
                    area,
                    ground: t.panel(),
                    is_list: layout.is_list(),
                    is_chosen: self.chosen == Some(number),
                    is_over: over == Some(place),
                    has_keys,
                };
                self.with_card(number, pixels, |card| self.paint_card(canvas, font, t, card, spot));
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Move => {
                    let before = self
                        .pointer
                        .replace(pointer.position)
                        .and_then(|point| self.at(ctx.bounds, point));
                    let moved = self.drag(ctx, pointer, event.time);
                    if moved {
                        ctx.consume();
                    }
                    if moved || before != self.at(ctx.bounds, pointer.position) {
                        ctx.redraw();
                    }
                }
                Phase::Down
                    if pointer.button == MouseButton::Left
                        && ctx.bounds.contains(pointer.position) =>
                {
                    self.ease.stop();
                    self.held = Some(Held {
                        from: pointer.position.y,
                        scroll: self.scroll_y,
                        is_dragged: false,
                        is_touch: pointer.kind != PointerKind::Mouse,
                        last: pointer.position.y,
                        time: event.time,
                        speed: 0.0,
                    });
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                }
                Phase::Up => self.let_go(ctx, pointer.position, event.time),
                Phase::Cancel => {
                    if let Some(held) = self.held.take() {
                        self.scroll_y = held.scroll;
                        ctx.release();
                        ctx.redraw();
                    }
                }
                _ => {}
            },
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                self.wheel(ctx, scroll, event.time)
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter,
                down: true,
                ..
            } if ctx.focused => {
                self.submit(ctx, Taken::Entered);
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                if self.step(ctx, *key) {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let (most, speed) = (self.most(ctx.bounds), Appearance::motion_speed());
        let before = (self.scroll_y, self.ease.over.stretch);
        if std::mem::take(&mut self.follows)
            && let Some(place) = self.chosen.and_then(|chosen| self.spot_of(chosen))
        {
            let to = self
                .layout(ctx.bounds.size())
                .follow(place, self.scroll_y, ctx.bounds.height);
            if to != self.scroll_y {
                self.ease.stop();
                self.scroll_y = to;
            }
        }
        self.ease.clamp(most);
        self.scroll_y = self
            .ease
            .step(self.scroll_y.clamp(0.0, most), dt, speed)
            .clamp(0.0, most);
        if speed <= 0.0 {
            self.ease.stop();
        } else {
            let is_pulled = self.held.is_some_and(|held| held.is_dragged);
            self.ease.over.step(dt.max(0.0), speed, is_pulled, false);
        }
        let _ = self.ease.take_needs_frame();
        if self.ease.needs_frame() {
            ctx.request_smooth();
        }
        if (self.scroll_y, self.ease.over.stretch) != before || self.ease.needs_frame() {
            ctx.redraw();
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if let Some((_, badge)) = self.badge_at(&Font::ui(), bounds, point) {
            return Some(badge.tip);
        }
        self.source.as_ref()?.tip(self.card_at(bounds, point)?)
    }

    /// The cards in sight.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let layout = self.layout(bounds.size());
        let seen = layout.first(self.scroll_y)..layout.end(self.scroll_y, bounds.height).min(self.count());
        let cards = seen.filter_map(|place| {
            let number = self.number(place)?;
            let area = layout.place(bounds, place, self.scroll_y);
            let mut node = self.with_card(number, 0.0, |card| {
                AccessNode::new(Role::ListBoxOption, &card.name, area).describing(card.says.clone())
            })?;
            node.is_selected = self.chosen == Some(number);
            node.is_focused = node.is_selected;
            Some(node)
        });
        Some(AccessNode::new(Role::ListBox, "", bounds).with_children(cards))
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (false, bounds.contains(point) && self.most(bounds) > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        self.ease.stop();
        let before = self.scroll_y;
        self.scroll_y = (before + delta_px.y).clamp(0.0, self.most(bounds));
        self.scroll_y != before
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.held.is_some_and(|held| held.is_dragged) {
            return Some(Cursor::Grabbing);
        }
        self.at(bounds, point).map(|_| Cursor::Pointer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fill_their_line_and_the_smallest_are_a_list() {
        for width in [300.0, 1252.0, 1892.0, 3812.0] {
            for size in [0.1, 0.3, CardLayout::USUAL, 0.8, 1.0] {
                let body = Rect::new(14.0, 40.0, width, 200.0);
                let grid = CardLayout::new(size, 60, body.size(), 27.0);
                let first = grid.place(body, 0, 0.0);
                let last = grid.place(body, grid.columns - 1, 0.0);
                assert_eq!(first.x, body.x);
                assert!(
                    grid.columns == 1 || (last.right() - body.right()).abs() < 0.1,
                    "{last:?} in {body:?}"
                );
                assert!(
                    grid.columns == 1 || grid.step.x - grid.size.x >= space::GAP - 0.1,
                    "{grid:?}"
                );
                assert!(grid.place(body, grid.columns, 0.0).y > first.bottom());
                assert!(
                    grid.overflow(grid.columns * 9, body.height)
                        > grid.overflow(grid.columns * 8, body.height)
                );
                for at in 0..grid.columns {
                    assert_eq!(
                        grid.at(body, grid.place(body, at, 30.0).center(), 60, 30.0),
                        Some(at)
                    );
                }
            }
        }
        let room = Vec2::new(1892.0, 200.0);
        let usual = CardLayout::new(CardLayout::USUAL, 13, room, 27.0);
        assert_eq!(
            (usual.columns, usual.size),
            (13, Vec2::new(card::WIDTH, card::PICTURE + card::WORDS))
        );
        // Six of them had half of the line for themselves and stayed small.
        let few = CardLayout::new(CardLayout::USUAL, 6, room, 27.0);
        assert!(
            few.size.x > usual.size.x * 1.3
                && few.size.y <= room.y
                && few.overflow(6, room.y) == 0.0,
            "{few:?}"
        );
        let list = CardLayout::new(0.0, 10, Vec2::new(500.0, 200.0), 27.0);
        assert!(list.is_list && list.overflow(10, 200.0) == 70.0);
        assert_eq!(list.first(54.0), 2);
    }

    #[test]
    fn the_words_of_a_poster_can_be_read_over_any_image() {
        use crate::theme::{READABLE_CONTRAST, composite, contrast_ratio};
        let font = Font::ui();
        let place = Rect::new(10.0, 20.0, 900.0, 390.0);
        let poster = Poster {
            name: "valley",
            says: "Main.scene.hor is open, 3 changes on main, 2 hours ago",
            button: Face::text("Continue").with_keys("Enter"),
            is_chosen: true,
            state: State::Rest,
        };
        let free = poster.above_words(&font, place);
        assert!(poster.words(&font, place).iter().all(|words| words.y >= free.bottom()), "{free:?}");
        let button = poster.button(&font, place);
        for words in poster.words(&font, place) {
            assert!(words.y > place.y && words.bottom() < place.bottom());
            assert!(words.right() < button.x && words.width > 400.0);
        }
        assert!(button.right() < place.right() && button.bottom() < place.bottom());
        for theme in [Theme::dark(), Theme::light()] {
            for image in [Color::WHITE, Color::BLACK, Color::rgb(0.5, 0.5, 0.5)] {
                let ground = composite(theme.window().with_alpha(Poster::VEIL), image);
                let contrast = contrast_ratio(theme.ink(), ground);
                assert!(contrast >= READABLE_CONTRAST, "{contrast} on {image:?}");
            }
        }
        // A card that is too narrow for its words has none, and its button stays on it.
        let narrow = Rect::new(0.0, 0.0, 200.0, 120.0);
        assert!(poster.words(&font, narrow)[0].width < 40.0);
        assert!(poster.button(&font, narrow).x > 0.0);
    }

    #[test]
    fn a_badge_has_the_tone_that_its_card_gives_it() {
        let tone = |card: Card| card.badge.map(|badge| badge.tone);
        assert_eq!(tone(Card::new("coat").with_badge("Worn", "")), Some(Tone::Neutral));
        assert_eq!(tone(Card::new("coat").with_badge("Can't read", "").with_badge_tone(Tone::Danger)), Some(Tone::Danger));
        assert_eq!(tone(Card::new("coat").with_badge_tone(Tone::Danger)), None);
    }

    #[test]
    fn a_card_is_scrolled_no_further_than_it_has_to_be() {
        let grid = CardLayout::new(CardLayout::USUAL, 100, Vec2::new(600.0, 300.0), 27.0);
        let second = grid.columns;
        assert_eq!(grid.follow(0, 0.0, 300.0), 0.0);
        let to = grid.follow(second * 5, 0.0, 300.0);
        let body = Rect::new(0.0, 0.0, 600.0, 300.0);
        assert_eq!(grid.place(body, second * 5, to).bottom(), body.bottom());
        assert_eq!(grid.follow(second * 5, to, 300.0), to);
        assert_eq!(grid.follow(second, to, 300.0), grid.step.y);
    }
}
