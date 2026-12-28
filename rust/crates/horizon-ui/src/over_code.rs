//! What lies over code while something is known about it: places that can be pressed, such as the values that a program writes
//! beside its lines, signs in the margin, and a card with an answer, such as which statement gave a value what it holds.

use std::ops::{Deref, DerefMut};

use glam::Vec2;
use horizon_core::{Insets, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_syntax::SyntaxSpan;

use crate::accessibility::{AccessNode, Role};
use crate::controls::Tool;
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, State, corner, height, space, text};
use crate::theme::{Elevation, Tone};
use crate::{Cursor, EventCtx, Paint, Widget};

/// How wide the card is, where there is room for it.
const WIDE: f32 = 460.0;
/// At least this much of it stays in a narrow editor.
const LEAST: f32 = 200.0;
const ROW: f32 = height::BADGE + space::NEAR;
/// So many lines of a reason are shown.
const MOST_LINES: usize = 4;
/// The card begins a little before what was pressed.
const BEFORE: f32 = 40.0;
const CLOSE: &str = "Close (Escape)";

/// A place over the code that can be pressed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeSpot {
    pub area: Rect,
    pub tip: String,
}

/// A sign in the margin beside a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodeSign {
    /// Its middle.
    pub at: Vec2,
    pub icon: Icon,
    pub tone: Tone,
}

/// The line of code that a card is about. It can be pressed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Statement {
    pub code: String,
    pub spans: Vec<SyntaxSpan>,
    /// What it gave, at the end of the line.
    pub value: String,
    pub tip: String,
}

/// What a card says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeAnswer {
    pub title: String,
    /// Where that is, at the right of the title.
    pub place: String,
    pub statement: Option<Statement>,
    /// Why there is no statement to show.
    pub reason: String,
    /// The buttons at the foot, each with the key that does the same.
    pub buttons: Vec<(Tool, Option<Key>)>,
    /// Quiet words beside them.
    pub foot: String,
}

/// What somebody pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeAsk {
    /// A place over the code, by its number.
    Spot(usize),
    Statement,
    /// A button of the card, by its id.
    Button(String),
    Close,
}

/// What a [`CodeLayer`] shows and does.
pub trait OverCode: 'static {
    fn spots(&self) -> &[CodeSpot];

    fn signs(&self) -> &[CodeSign];

    fn answer(&self) -> Option<&CodeAnswer>;

    /// Where the card opens, mostly the lower left corner of what was pressed.
    fn anchor(&self) -> Vec2;

    fn asked(&mut self, what: CodeAsk);
}

/// What can be pressed on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Statement,
    Button(usize),
    Close,
}

/// Where everything on the card is.
struct Places {
    card: Rect,
    /// The statement with its value, or the lines of the reason.
    rows: Vec<Rect>,
    /// The room beside the buttons.
    foot: Rect,
    parts: Vec<(Part, Rect)>,
}

/// An [`OverCode`] as a clear widget over an editor. The pointer goes through it everywhere except on its places and its card.
/// Whatever the model can do can be done with the layer.
pub struct CodeLayer<M: OverCode> {
    model: M,
    code: Font,
    over: Option<Part>,
    /// The part of the card that Tab went to.
    at: Option<Part>,
}

impl<M: OverCode> Deref for CodeLayer<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: OverCode> DerefMut for CodeLayer<M> {
    fn deref_mut(&mut self) -> &mut M {
        &mut self.model
    }
}

impl<M: OverCode> CodeLayer<M> {
    pub const fn of(model: M, code: Font) -> Self {
        Self {
            model,
            code,
            over: None,
            at: None,
        }
    }

    pub fn set_code_font(&mut self, code: Font) {
        self.code = code;
    }

    pub fn has_card(&self) -> bool {
        self.answer().is_some()
    }

    /// Whether there is nothing to draw or to press.
    pub fn is_empty(&self) -> bool {
        self.spots().is_empty() && self.signs().is_empty() && !self.has_card()
    }

    fn places(&self, bounds: Rect) -> Option<Places> {
        let answer = self.answer()?;
        let font = Font::ui();
        let edge = space::INNER;
        let width = WIDE.min((bounds.width - edge * 2.0).max(LEAST));
        let inside = width - space::EDGE * 2.0;
        let rows = if answer.statement.is_some() {
            1
        } else {
            let lines = font.wrap(&answer.reason, text::SIDE, inside).len();
            lines.clamp(1, MOST_LINES)
        };
        let high = height::HEAD + rows as f32 * ROW + space::INNER + height::HEAD;
        let anchor = self.anchor();
        let left = bounds.x + edge;
        let x = (anchor.x - BEFORE).clamp(left, (bounds.right() - width - edge).max(left));
        let top = bounds.y + edge;
        let below = anchor.y + space::NEAR;
        let y = if below + high <= bounds.bottom() - edge {
            below.max(top)
        } else {
            (anchor.y - high - space::APART).max(top)
        };
        let card = Rect::new(x.round(), y.round(), width, high);
        let first = card.y + height::HEAD;
        let rows: Vec<Rect> = (0..rows)
            .map(|at| Rect::new(card.x + space::EDGE, first + at as f32 * ROW, inside, ROW))
            .collect();
        let mut parts = Vec::new();
        if answer.statement.is_some() {
            let around = rows[0].expand(space::NEAR);
            let row = around.inset(Insets::symmetric(0.0, space::NEAR));
            parts.push((Part::Statement, row));
        }
        let middle = |high: f32, from: f32| from + (height::HEAD - high) * 0.5;
        let foot_y = card.bottom() - height::HEAD;
        let mut x = card.x + space::GAP;
        for (at, (button, _)) in answer.buttons.iter().enumerate() {
            let wide = parts::button_width(&font, button.face(), button.variant);
            let y = middle(height::BUTTON, foot_y);
            parts.push((Part::Button(at), Rect::new(x, y, wide, height::BUTTON)));
            x += wide + space::NEAR;
        }
        let side = height::CHIP;
        let cross = Vec2::new(card.right() - space::INNER - side, middle(side, card.y));
        parts.push((Part::Close, Rect::new(cross.x, cross.y, side, side)));
        let room = (card.right() - space::EDGE - x).max(0.0);
        Some(Places {
            card,
            rows,
            foot: Rect::new(x, foot_y, room, height::HEAD),
            parts,
        })
    }

    fn can(&self, part: Part) -> bool {
        match part {
            Part::Button(at) => {
                let button = self.answer().and_then(|answer| answer.buttons.get(at));
                button.is_some_and(|(button, _)| !button.is_off)
            }
            Part::Statement | Part::Close => self.has_card(),
        }
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<Part> {
        let parts = self.places(bounds)?.parts;
        let part = parts
            .into_iter()
            .find(|(_, area)| area.contains(point))
            .map(|(part, _)| part);
        part.filter(|part| self.can(*part))
    }

    fn is_on_card(&self, bounds: Rect, point: Vec2) -> bool {
        self.places(bounds)
            .is_some_and(|places| places.card.contains(point))
    }

    fn spot_at(&self, point: Vec2) -> Option<usize> {
        self.spots()
            .iter()
            .position(|spot| spot.area.contains(point))
    }

    fn press(&mut self, part: Part) {
        let asked = match part {
            Part::Statement => CodeAsk::Statement,
            Part::Close => CodeAsk::Close,
            Part::Button(at) => {
                let button = self.answer().and_then(|answer| answer.buttons.get(at));
                let Some((button, _)) = button else { return };
                CodeAsk::Button(button.id.clone())
            }
        };
        self.model.asked(asked);
    }

    /// Tab goes round the card.
    fn step(&mut self, bounds: Rect, is_back: bool) {
        let parts = self
            .places(bounds)
            .map_or_else(Vec::new, |places| places.parts);
        let can: Vec<Part> = parts
            .into_iter()
            .map(|(part, _)| part)
            .filter(|part| self.can(*part))
            .collect();
        let at = self
            .at
            .and_then(|at| can.iter().position(|part| *part == at));
        let next = match (at, is_back) {
            (None, false) => 0,
            (None, true) | (Some(0), true) => can.len().saturating_sub(1),
            (Some(at), true) => at - 1,
            (Some(at), false) => (at + 1) % can.len().max(1),
        };
        self.at = can.get(next).copied();
    }

    /// What a key does on the card.
    fn part_of(&self, key: Key) -> Option<Part> {
        if key == Key::Escape {
            return Some(Part::Close);
        }
        let key = if key == Key::KeypadEnter {
            Key::Enter
        } else {
            key
        };
        if let Some(at) = self.at
            && matches!(key, Key::Enter | Key::Space)
        {
            return Some(at);
        }
        let mut buttons = self.answer()?.buttons.iter();
        buttons
            .position(|(_, own)| *own == Some(key))
            .map(Part::Button)
    }

    fn paint_card(&self, ctx: &mut Paint<'_>, answer: &CodeAnswer, places: &Places) {
        let (t, card, font) = (ctx.theme, places.card, Font::ui());
        let radius = t.radius(corner::FLOAT);
        parts::lifted(ctx.canvas, t, card, radius, t.popup(), Elevation::E2);
        for &(part, area) in &places.parts {
            let is_over = self.over == Some(part) && ctx.hovered;
            let state = State::over(is_over).unless_off(!self.can(part));
            let (face, variant) = match part {
                Part::Statement => {
                    let glow = if state == State::Over { 1.0 } else { 0.0 };
                    parts::row(ctx.canvas, t, area, false, glow);
                    continue;
                }
                Part::Button(at) => {
                    let button = &answer.buttons[at].0;
                    (button.face(), button.variant)
                }
                Part::Close => (Face::icon(Icon::CLOSE), Variant::Ghost),
            };
            parts::button(ctx.canvas, &font, t, area, face, variant, state);
        }
        let ring = places.parts.iter().find(|(part, _)| self.at == Some(*part));
        if let Some((_, area)) = ring.filter(|_| ctx.focused) {
            parts::ring(ctx.canvas, t, *area, t.radius(corner::BUTTON));
        }
        let cross = places.parts.last().map_or(card.right(), |(_, area)| area.x);
        let left = card.x + space::EDGE;
        let room = (cross - space::NEAR - left).max(0.0);
        let mut head = Rect::new(left, card.y, room, height::HEAD);
        let quiet = t.quiet();
        let from = parts::word_at_end(ctx.canvas, &font, head, &answer.place, text::SIDE, quiet);
        head.width = (from - space::GAP - head.x).max(0.0);
        parts::word(
            ctx.canvas,
            parts::bold(),
            head,
            &answer.title,
            text::NAME,
            t.ink(),
        );
        parts::rule(ctx.canvas, t, card.x, places.foot.y, card.width);
        if !answer.foot.is_empty() {
            parts::word_at_end(
                ctx.canvas,
                &font,
                places.foot,
                &answer.foot,
                text::SIDE,
                quiet,
            );
        }
        let Some(statement) = &answer.statement else {
            let lines = font.wrap(&answer.reason, text::SIDE, places.rows[0].width);
            for (area, line) in places.rows.iter().zip(lines) {
                let line = answer.reason[line].trim();
                parts::word(ctx.canvas, &font, *area, line, text::SIDE, quiet);
            }
            return;
        };
        let mut row = places.rows[0];
        let from = parts::word_at_end(
            ctx.canvas,
            &self.code,
            row,
            &statement.value,
            text::SIDE,
            t.held(),
        );
        row.width = (from - space::GAP - row.x).max(0.0);
        parts::code(
            ctx.canvas,
            &self.code,
            t,
            row,
            &statement.code,
            &statement.spans,
            text::SIDE,
        );
    }
}

impl<M: OverCode> CodeLayer<M> {
    /// The card with what can be pressed on it.
    fn card_aloud(&self, bounds: Rect) -> Option<AccessNode> {
        let (answer, places) = (self.answer()?, self.places(bounds)?);
        let parts = places.parts.iter().filter_map(|&(part, area)| {
            let node = match part {
                Part::Statement => {
                    let line = answer.statement.as_ref()?;
                    AccessNode::new(Role::Button, line.code.trim(), area)
                        .with_value(&*line.value)
                        .describing(&*line.tip)
                }
                Part::Button(at) => answer.buttons.get(at)?.0.access_node(area),
                Part::Close => AccessNode::new(Role::Button, CLOSE, area),
            };
            Some(node.selected(self.at == Some(part)))
        });
        let says = [&answer.place, &answer.reason, &answer.foot];
        let says = says.into_iter().filter(|says| !says.is_empty());
        let says: Vec<_> = says.map(String::as_str).collect();
        Some(
            AccessNode::new(Role::Dialog, &*answer.title, places.card)
                .describing(says.join(", "))
                .with_children(parts),
        )
    }
}

impl<M: OverCode> Widget for CodeLayer<M> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        if self.is_empty() {
            return None;
        }
        let spots = self.spots().iter();
        let spots = spots.map(|spot| AccessNode::new(Role::Button, &*spot.tip, spot.area));
        Some(
            AccessNode::new(Role::Group, "Beside the code", bounds)
                .with_children(spots)
                .with_children(self.card_aloud(bounds)),
        )
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn visual_outset(&self) -> f32 {
        Elevation::E2.outset()
    }

    fn focusable(&self) -> bool {
        self.has_card()
    }

    fn wants_tab(&self) -> bool {
        self.has_card()
    }

    fn contains_hit_point(&self, bounds: Rect, _font: &Font, point: Vec2) -> bool {
        self.spot_at(point).is_some() || self.is_on_card(bounds, point)
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let can_press = if self.is_on_card(bounds, point) {
            self.part_at(bounds, point).is_some()
        } else {
            self.spot_at(point).is_some()
        };
        can_press.then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if !self.is_on_card(bounds, point) {
            let spot = self.spot_at(point)?;
            return Some(self.spots()[spot].tip.clone());
        }
        let answer = self.answer()?;
        Some(match self.part_at(bounds, point)? {
            Part::Statement => answer.statement.as_ref()?.tip.clone(),
            Part::Button(at) => answer.buttons.get(at)?.0.tip.clone(),
            Part::Close => CLOSE.to_owned(),
        })
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        for sign in self.signs() {
            let ink = ctx.theme.ink_of(sign.tone);
            let area = Rect::from_center_size(sign.at, Vec2::splat(text::SMALL));
            parts::sign(ctx.canvas, area, sign.icon, text::SMALL, ink);
        }
        if let (Some(answer), Some(places)) = (self.answer(), self.places(ctx.bounds)) {
            self.paint_card(ctx, answer, &places);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::MouseMotion(point) => {
                let over = self.part_at(bounds, *point);
                if over != self.over {
                    self.over = over;
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(press)
                if press.phase == Phase::Down && press.button == MouseButton::Left =>
            {
                if self.is_on_card(bounds, press.position) {
                    if let Some(part) = self.part_at(bounds, press.position) {
                        self.press(part);
                    }
                } else if let Some(spot) = self.spot_at(press.position) {
                    self.model.asked(CodeAsk::Spot(spot));
                } else {
                    return;
                }
                self.at = None;
                ctx.focus();
            }
            InputEvent::Key {
                key, down: true, ..
            } if self.has_card() => {
                let mods = event.modifiers;
                if *key == Key::Tab && !mods.primary() && !mods.alt {
                    self.step(bounds, mods.shift);
                } else {
                    let part = self.part_of(*key).filter(|part| self.can(*part));
                    let Some(part) = part else { return };
                    if part == Part::Close {
                        ctx.blur();
                    }
                    self.press(part);
                }
            }
            _ => return,
        }
        if !matches!(event.event, InputEvent::MouseMotion(_)) {
            ctx.consume();
            ctx.redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Canvas;
    use horizon_input::InputState;
    use horizon_layout::{Fill, Style};

    use super::*;
    use crate::Ui;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

    #[derive(Default)]
    struct Known {
        spots: Vec<CodeSpot>,
        answer: Option<CodeAnswer>,
        asked: Vec<CodeAsk>,
    }

    impl OverCode for Known {
        fn spots(&self) -> &[CodeSpot] {
            &self.spots
        }

        fn signs(&self) -> &[CodeSign] {
            &[]
        }

        fn answer(&self) -> Option<&CodeAnswer> {
            self.answer.as_ref()
        }

        fn anchor(&self) -> Vec2 {
            Vec2::new(300.0, 200.0)
        }

        fn asked(&mut self, what: CodeAsk) {
            self.asked.push(what);
        }
    }

    fn answer(has_statement: bool) -> CodeAnswer {
        let statement = Statement {
            code: "vy = 7.0;".to_owned(),
            value: "7".to_owned(),
            ..Statement::default()
        };
        let button = |id: &str| Tool::new(id, id).with_variant(Variant::Secondary);
        CodeAnswer {
            title: "Why is vy 7?".to_owned(),
            statement: has_statement.then_some(statement),
            buttons: vec![
                (button("go").off(!has_statement), Some(Key::Enter)),
                (button("earlier").off(!has_statement), Some(Key::Left)),
                (button("pin"), None),
            ],
            ..CodeAnswer::default()
        }
    }

    struct Shown {
        ui: Ui,
        id: crate::WidgetId,
        input: InputState,
        time: f64,
    }

    impl Shown {
        fn new(known: Known) -> Self {
            let mut ui = Ui::new();
            let id = ui.add(CodeLayer::of(known, Font::mono()));
            ui.set_style(
                id,
                Style {
                    fill: Fill::Both,
                    ..Style::default()
                },
            );
            let mut shown = Self {
                ui,
                id,
                input: InputState::default(),
                time: 0.0,
            };
            shown.after(InputEvent::moved(Vec2::ZERO));
            shown
        }

        fn layer(&mut self) -> &mut CodeLayer<Known> {
            self.ui.get_mut(self.id).expect("the layer")
        }

        fn after(&mut self, event: InputEvent) -> Vec<CodeAsk> {
            self.time += 1.0;
            self.input.push_at(self.time, event);
            self.ui.update(&self.input, BOUNDS, 0.02);
            self.input.end_frame();
            self.ui.draw(&mut Canvas::new(), 1.0);
            std::mem::take(&mut self.layer().asked)
        }

        fn press(&mut self, at: Vec2) -> Vec<CodeAsk> {
            let mut asked = self.after(InputEvent::moved(at));
            asked.extend(self.after(InputEvent::mouse(MouseButton::Left, true, at)));
            asked.extend(self.after(InputEvent::mouse(MouseButton::Left, false, at)));
            asked
        }

        fn key(&mut self, key: Key) -> Vec<CodeAsk> {
            let mut asked = self.after(InputEvent::key(key, true));
            asked.extend(self.after(InputEvent::key(key, false)));
            asked
        }

        fn place(&mut self, wanted: Part) -> Vec2 {
            let places = self.layer().places(BOUNDS).expect("the card");
            let mut parts = places.parts.iter();
            parts
                .find(|(part, _)| *part == wanted)
                .expect("a part")
                .1
                .center()
        }
    }

    fn button(id: &str) -> CodeAsk {
        CodeAsk::Button(id.to_owned())
    }

    #[test]
    fn every_part_of_the_card_says_what_was_pressed_and_the_code_is_free_beside_it() {
        let mut shown = Shown::new(Known {
            answer: Some(answer(true)),
            ..Known::default()
        });
        for (part, asked) in [
            (Part::Statement, CodeAsk::Statement),
            (Part::Button(0), button("go")),
            (Part::Button(1), button("earlier")),
            (Part::Button(2), button("pin")),
            (Part::Close, CodeAsk::Close),
        ] {
            let at = shown.place(part);
            assert_eq!(shown.press(at), [asked]);
        }
        let beside = shown.ui.hit_test(Vec2::new(20.0, 20.0));
        assert_eq!(beside, None, "the layer takes the pointer of the code");
        shown.layer().answer = Some(answer(false));
        let at = shown.place(Part::Button(1));
        assert_eq!(shown.press(at), [], "it is off");
    }

    #[test]
    fn places_and_the_card_say_what_they_are_to_somebody_who_doesnt_see_them() {
        let mut shown = Shown::new(Known {
            spots: vec![CodeSpot {
                area: Rect::new(20.0, 20.0, 60.0, 18.0),
                tip: "Why?".to_owned(),
            }],
            answer: Some(answer(false)),
            ..Known::default()
        });
        let tree = shown.ui.access_tree();
        assert!(tree[0].nameless().is_empty(), "{:?}", tree[0].nameless());
        assert!(tree[0].find(Role::Button, "Why?").is_some());
        let card = tree[0].find(Role::Dialog, "Why is vy 7?").expect("a card");
        let is_off = |name| card.find(Role::Button, name).map(|node| node.is_disabled);
        assert_eq!([is_off("go"), is_off("pin")], [Some(true), Some(false)]);

        *shown.layer() = CodeLayer::of(Known::default(), Font::mono());
        assert_eq!(shown.ui.access_tree(), [], "there is nothing over the code");
    }

    #[test]
    fn a_place_over_the_code_is_pressed_and_the_card_has_all_of_its_keys() {
        let mut shown = Shown::new(Known {
            spots: vec![CodeSpot {
                area: Rect::new(20.0, 20.0, 60.0, 18.0),
                tip: "Why?".to_owned(),
            }],
            ..Known::default()
        });
        assert_eq!(shown.press(Vec2::new(30.0, 25.0)), [CodeAsk::Spot(0)]);
        shown.layer().answer = Some(answer(true));
        let id = shown.id;
        shown.ui.set_focus(Some(id));
        assert_eq!(shown.key(Key::Enter), [button("go")]);
        assert_eq!(shown.key(Key::Left), [button("earlier")]);
        // The one without a key of its own is reached with Tab.
        for _ in 0..4 {
            shown.key(Key::Tab);
        }
        assert_eq!(shown.key(Key::Enter), [button("pin")]);
        assert_eq!(shown.key(Key::Escape), [CodeAsk::Close]);
    }
}
