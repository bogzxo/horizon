//! The controls on a page. Each is kept for as long as the page has one for the same thing.
use horizon_core::Rect;
use horizon_graphics::Font;
use glam::Vec2;

use super::fold::Fold;
use super::{Block, DetailsEvent, Holds, Page, PageRow, PictureChoice};
use crate::dialogs::color_to_hex;
use crate::controls::{Button, NumericBox, TextBox, Tool, ToolShape, Toolbar};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use horizon_input::Event;

const LONGEST: usize = 1 << 16;
/// So many names stand beside each other, with at most this many letters together. Others are in a list.
const MOST_BESIDE: usize = 3;
const MOST_LETTERS: usize = 28;

pub(super) enum Held {
    Bar(Toolbar),
    Fold(Fold),
    Field(Box<TextBox>),
    Number(Box<NumericBox>),
    Picture(Box<PictureButton>),
}

pub(super) struct PictureButton(Button);

impl Widget for PictureButton {
    fn access_node(&self, bounds: Rect) -> Option<crate::accessibility::AccessNode> {
        self.0.access_node(bounds)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.0.event(ctx, event);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        Some(Cursor::Pointer)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.hovered || ctx.focused {
            crate::look::parts::ring(ctx.canvas, ctx.theme, ctx.bounds, crate::look::corner::FIELD);
        }
    }
}

/// What a control is for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum What {
    /// Buttons that say their own ids.
    Tools,
    /// The names of a row, of which one is chosen.
    Choice { row: String, names: Vec<String>, chosen: usize },
    /// The color of a row.
    Color { row: String, holds: Holds },
    Row(String),
}

pub(super) struct Slot {
    pub key: String,
    what: What,
    held: Held,
    /// It is typed in the font of code.
    pub is_code: bool,
}

pub(super) enum Said {
    Event(DetailsEvent),
    Opens { row: String, names: Vec<String>, chosen: usize },
    Picks { row: String, holds: Holds },
}

impl Slot {
    pub fn widget(&self) -> &dyn Widget {
        match &self.held {
            Held::Bar(bar) => bar,
            Held::Fold(fold) => fold,
            Held::Field(field) => &**field,
            Held::Number(number) => &**number,
            Held::Picture(button) => &**button,
        }
    }

    pub fn widget_mut(&mut self) -> &mut dyn Widget {
        match &mut self.held {
            Held::Bar(bar) => bar,
            Held::Fold(fold) => fold,
            Held::Field(field) => &mut **field,
            Held::Number(number) => &mut **number,
            Held::Picture(button) => &mut **button,
        }
    }

    /// How large it is where it has `wide`.
    pub fn size(&self, wide: f32) -> Vec2 {
        self.widget().measure(&Font::ui(), Vec2::new(wide, crate::look::height::BUTTON))
    }

    /// Whether it is a field that gets wider with its room, and not as wide as what it says.
    pub fn fills(&self) -> bool {
        match &self.held {
            Held::Bar(bar) => bar.tools().first().is_some_and(|tool| tool.shape == ToolShape::Opens),
            Held::Fold(_) | Held::Field(_) | Held::Number(_) | Held::Picture(_) => true,
        }
    }

    pub const fn bar(&self) -> Option<&Toolbar> {
        match &self.held {
            Held::Bar(bar) => Some(bar),
            _ => None,
        }
    }

    /// Whether a row or a button with this id has it.
    pub fn is_for(&self, id: &str) -> bool {
        match &self.what {
            What::Tools => self.bar().is_some_and(|bar| bar.tools().iter().any(|tool| tool.id == id)),
            What::Row(row) | What::Choice { row, .. } | What::Color { row, .. } => row == id,
        }
    }

    pub fn place_of(&self, area: Rect, id: &str) -> Option<Rect> {
        match (&self.what, &self.held) {
            (What::Tools, Held::Bar(bar)) => {
                let at = bar.tools().iter().position(|tool| tool.id == id)?;
                bar.place_of(area, &Font::ui(), at)
            }
            (What::Row(row) | What::Choice { row, .. } | What::Color { row, .. }, _) => (row == id).then_some(area),
            _ => None,
        }
    }

    pub fn cursor(&self, area: Rect, point: Vec2) -> Option<Cursor> {
        match &self.held {
            Held::Bar(bar) => bar.is_live_at(area, &Font::ui(), point).then_some(Cursor::Pointer),
            _ => self.widget().cursor(area, point),
        }
    }

    pub fn tooltip_at(&self, area: Rect, point: Vec2) -> Option<String> {
        // A row says its own name beside its control.
        matches!(self.what, What::Tools).then(|| self.widget().tooltip_at(area, point))?
    }

    /// What an action of the control says of the page.
    pub fn said(&self, action: &Action) -> Option<Said> {
        Some(Said::Event(match (&self.what, &self.held, action) {
            (What::Tools, Held::Bar(bar), Action::Custom(id)) => {
                let tool = bar.tools().iter().find(|tool| tool.id == *id)?;
                match tool.shape {
                    ToolShape::Switch => DetailsEvent::Switched(id.clone(), !tool.is_chosen),
                    _ => DetailsEvent::Pressed(id.clone()),
                }
            }
            (What::Choice { row, names, chosen }, _, Action::Custom(id)) => match id.parse() {
                Ok(at) if at == *chosen => return None,
                Ok(at) => DetailsEvent::Chose(row.clone(), at),
                Err(_) => return Some(Said::Opens { row: row.clone(), names: names.clone(), chosen: *chosen }),
            },
            (What::Choice { row, names, chosen }, Held::Picture(_), Action::Pressed) => {
                return Some(Said::Opens { row: row.clone(), names: names.clone(), chosen: *chosen });
            }
            (What::Color { row, holds }, _, Action::Custom(_)) => {
                return Some(Said::Picks { row: row.clone(), holds: holds.clone() });
            }
            (What::Row(row), Held::Bar(bar), Action::Custom(_)) => {
                DetailsEvent::Switched(row.clone(), !bar.tools().first()?.is_chosen)
            }
            (What::Row(row), Held::Fold(_), Action::Pressed) => DetailsEvent::Pressed(row.clone()),
            (What::Row(row), Held::Field(field), Action::Changed) => DetailsEvent::Typed(row.clone(), field.text().to_owned()),
            (What::Row(row), Held::Field(_), Action::Submitted(_)) => DetailsEvent::Entered(row.clone()),
            (What::Row(row), Held::Number(number), Action::Changed) => DetailsEvent::Number(row.clone(), number.value),
            _ => return None,
        }))
    }
}

/// What the slot with these buttons is called.
pub(super) fn of_tools(tools: &[Tool]) -> String {
    let first = tools.iter().find(|tool| !tool.id.is_empty()).map_or("", |tool| &tool.id);
    format!("tools {first}")
}

/// What the slot with the control of a row is called.
pub(super) fn of_row(row: &PageRow) -> String {
    format!("row {}", row.id)
}

/// What the slot with the head of a part that folds is called.
pub(super) fn of_fold(id: &str) -> String {
    format!("fold {id}")
}

pub(super) fn of_picture(id: &str) -> String {
    format!("picture {id}")
}

struct Gathered<'a> {
    old: Vec<Slot>,
    new: Vec<Slot>,
    theme: Option<&'a Theme>,
}

/// The controls of a page in the order in which Tab goes through them.
pub(super) fn slots(page: &Page, old: Vec<Slot>, theme: Option<&Theme>) -> Vec<Slot> {
    let mut all = Gathered { old, new: Vec::new(), theme };
    all.tools(&page.tools);
    all.blocks(&page.blocks);
    all.new
}

impl Gathered<'_> {
    fn put(&mut self, key: String, what: What, is_code: bool, make: impl FnOnce() -> Held) -> &mut Held {
        debug_assert!(self.new.iter().all(|slot| slot.key != key), "two controls are called {key}");
        let made = make();
        let is_same = |slot: &Slot| slot.key == key && std::mem::discriminant(&slot.held) == std::mem::discriminant(&made);
        let held = match self.old.iter().position(is_same) {
            Some(at) => self.old.swap_remove(at).held,
            None => {
                let mut held = made;
                if let Some(theme) = self.theme {
                    match &mut held {
                        Held::Bar(bar) => bar.theme_changed(theme),
                        Held::Fold(_) => {}
                        Held::Field(field) => field.theme_changed(theme),
                        Held::Number(number) => number.theme_changed(theme),
                        Held::Picture(_) => {}
                    }
                }
                held
            }
        };
        self.new.push(Slot { key, what, held, is_code });
        let last = self.new.len() - 1;
        &mut self.new[last].held
    }

    fn bar(&mut self, key: String, what: What, tools: Vec<Tool>) {
        if let Held::Bar(bar) = self.put(key, what, false, || Held::Bar(Toolbar::default())) {
            bar.set_tools(tools);
        }
    }

    fn tools(&mut self, tools: &[Tool]) {
        if !tools.is_empty() {
            self.bar(of_tools(tools), What::Tools, tools.to_vec());
        }
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::Row(row) => {
                    self.row(row);
                    self.tools(&row.tools);
                    self.blocks(&row.below);
                }
                Block::Fold { id, title, note, is_open } => {
                    let new = || Held::Fold(Fold::default());
                    if let Held::Fold(fold) = self.put(of_fold(id), What::Row(id.clone()), false, new) {
                        fold.show(title, note, *is_open);
                    }
                }
                Block::Fields { rows, .. } => {
                    for (tool, fields) in rows {
                        self.tools(std::slice::from_ref(tool));
                        for field in fields {
                            self.row(field);
                        }
                    }
                }
                Block::Card { tools, .. } | Block::Command { tools, .. } | Block::Tools(tools) => self.tools(tools),
                Block::PictureChoices(pictures) => {
                    for PictureChoice { id, names, chosen, .. } in pictures {
                        let what = What::Choice { row: id.clone(), names: names.clone(), chosen: *chosen };
                        self.put(of_picture(id), what, false, || Held::Picture(Box::new(PictureButton(Button::new("")))));
                    }
                }
                Block::Words { .. }
                | Block::Section { .. }
                | Block::Code { .. }
                | Block::Output(_)
                | Block::Picture(_)
                | Block::Progress { .. } => {}
            }
        }
    }

    fn row(&mut self, row: &PageRow) {
        let (key, what) = (of_row(row), What::Row(row.id.clone()));
        match &row.holds {
            Holds::Nothing | Holds::Value { .. } | Holds::Keys(_) => {}
            Holds::Switch(is_on) => self.bar(key, what, vec![Tool::switch("switch", "", *is_on).with_tip(row.name.clone())]),
            Holds::Choice { names, chosen } => {
                let what = What::Choice { row: row.id.clone(), names: names.clone(), chosen: *chosen };
                let letters: usize = names.iter().map(|name| name.chars().count()).sum();
                let tools = if names.len() <= MOST_BESIDE && letters <= MOST_LETTERS {
                    let named = names.iter().enumerate();
                    named.map(|(at, name)| Tool::choice(at.to_string(), name.clone(), at == *chosen)).collect()
                } else {
                    let now = names.get(*chosen).cloned().unwrap_or_default();
                    vec![Tool::opens("opens", now).with_tip(row.name.clone())]
                };
                self.bar(key, what, tools);
            }
            Holds::Color { color, usual, has_opacity, .. } => {
                let tool = if usual.is_empty() {
                    let said = color_to_hex(if *has_opacity { *color } else { color.with_alpha(1.0) });
                    Tool::opens("opens", said).with_swatch(*color)
                } else {
                    Tool::opens("opens", usual.clone())
                };
                let what = What::Color { row: row.id.clone(), holds: row.holds.clone() };
                self.bar(key, what, vec![tool.with_tip(row.name.clone())]);
            }
            Holds::Button(tool) => self.bar(key, What::Tools, vec![tool.clone()]),
            Holds::Text { text, hint, is_code, is_wrong } => {
                let made = || {
                    let mut field = TextBox::new("");
                    field.set_max_length(LONGEST);
                    Held::Field(Box::new(field))
                };
                if let Held::Field(field) = self.put(key, what, *is_code, made) {
                    if field.text() != text {
                        field.set_text(text.as_str());
                    }
                    if field.placeholder != *hint {
                        field.set_placeholder(hint.as_str());
                    }
                    field.set_wrong(*is_wrong);
                }
            }
            Holds::Number { value, range, step, unit, has_slider, is_whole } => {
                if let Held::Number(number) = self.put(key, what, false, || Held::Number(Box::new(NumericBox::new(*value)))) {
                    let [from, to] = *range;
                    (number.min, number.max, number.step) = (from, to, *step);
                    if number.allow_decimals == *is_whole {
                        number.set_allow_decimals(!is_whole);
                    }
                    if number.unit() != *unit {
                        number.set_unit(*unit);
                    }
                    number.set_slider((*has_slider && from.is_finite() && to.is_finite()).then_some(*range));
                    if number.value != *value {
                        number.set_value(*value);
                    }
                }
            }
        }
    }
}
