//! The icons at the edge of a window that switch between its views, with those that belong to the window itself at the foot.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, height, icon, line, parts, space, text, width};
use crate::{Action, Cursor, EventCtx, Paint, Ui, Widget, WidgetId};

/// One icon of a [`Rail`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailEntry {
    pub icon: Icon,
    pub name: String,
    /// The keys that do the same, for its tooltip.
    pub keys: String,
    /// What waits there, small on the icon, such as "3".
    pub note: String,
    /// It stands at the foot of the bar.
    pub is_at_foot: bool,
}

impl RailEntry {
    #[must_use]
    pub fn new(icon: Icon, name: impl Into<String>) -> Self {
        Self { icon, name: name.into(), keys: String::new(), note: String::new(), is_at_foot: false }
    }

    #[must_use]
    pub fn with_keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }

    #[must_use]
    pub const fn at_foot(mut self) -> Self {
        self.is_at_foot = true;
        self
    }
}

/// A column of icons at the left edge of a window. The one whose view is open has a line at that edge.
///
/// A press is [`Action::Selected`] with the number of the entry, also on the one that is chosen, since that closes its view.
#[derive(Clone, Debug, Default)]
pub struct Rail {
    entries: Vec<RailEntry>,
    chosen: Option<usize>,
    /// The entry that the keys are at.
    at: usize,
    over: Option<usize>,
    pressed: Option<usize>,
}

impl Rail {
    #[must_use]
    pub fn new(entries: Vec<RailEntry>) -> Self {
        Self { entries, ..Self::default() }
    }

    pub fn entries(&self) -> &[RailEntry] {
        &self.entries
    }

    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    /// Marks the one whose view is open. Nothing is drawn again while it stays the same.
    pub fn choose(ui: &mut Ui, rail: WidgetId, chosen: Option<usize>) {
        if ui.get::<Self>(rail).is_some_and(|rail| rail.chosen != chosen)
            && let Some(rail) = ui.get_mut::<Self>(rail)
        {
            rail.chosen = chosen;
        }
    }

    /// Puts what waits there on the icon of an entry.
    pub fn say(ui: &mut Ui, rail: WidgetId, entry: usize, note: &str) {
        if ui.get::<Self>(rail).is_some_and(|rail| rail.entries.get(entry).is_some_and(|entry| entry.note != note))
            && let Some(rail) = ui.get_mut::<Self>(rail)
        {
            note.clone_into(&mut rail.entries[entry].note);
        }
    }

    /// Where an entry stands. In a window that is too low those at the foot stay where they are, over the others.
    #[must_use]
    pub fn place_of(&self, bounds: Rect, entry: usize) -> Rect {
        let is_at_foot = self.entries[entry].is_at_foot;
        let step = height::RAIL + space::TIGHT;
        let y = if is_at_foot {
            let below = self.entries[entry..].iter().filter(|entry| entry.is_at_foot).count();
            bounds.bottom() - below as f32 * step
        } else {
            let above = self.entries[..entry].iter().filter(|entry| !entry.is_at_foot).count();
            bounds.y + space::TIGHT + above as f32 * step
        };
        Rect::new(bounds.x, y.round(), bounds.width, height::RAIL)
    }

    fn entry_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        // From the end, since those at the foot are on top.
        (0..self.entries.len()).rev().find(|&entry| self.place_of(bounds, entry).contains(point))
    }

    fn paint_entry(&self, ctx: &mut Paint<'_>, number: usize) {
        let (t, entry, area) = (ctx.theme, &self.entries[number], self.place_of(ctx.bounds, number));
        let is_chosen = self.chosen == Some(number);
        let is_lit = is_chosen || self.over == Some(number);
        parts::sign(ctx.canvas, area, entry.icon, icon::RAIL, if is_lit { t.ink() } else { t.quiet() });
        if is_chosen {
            let line = Rect::new(area.x, area.y + space::INNER, line::MARK, area.height - space::INNER * 2.0);
            ctx.canvas.rounded_rect(line, line.width * 0.5, t.accent.with_alpha(1.0));
        }
        if !entry.note.is_empty() {
            let high = height::BADGE - space::HAIR;
            let wide = (ctx.font.measure(&entry.note, text::SMALL).x + space::INNER).max(high);
            let badge = Rect::new(area.right() - wide - space::TIGHT, area.y + space::TIGHT, wide, high);
            ctx.canvas.rounded_rect(badge, high * 0.5, t.filled());
            parts::word_in_middle(ctx.canvas, ctx.font, badge.expand(space::TIGHT), &entry.note, text::SMALL, t.ink());
        }
        if ctx.focus_visible() && self.at == number {
            parts::ring(ctx.canvas, t, area.expand(-space::TIGHT), t.radius(crate::look::corner::FIELD));
        }
    }
}

impl Widget for Rail {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let node = |(at, entry): (usize, &RailEntry)| {
            AccessNode::new(Role::Tab, entry.name.as_str(), self.place_of(bounds, at))
                .with_value(entry.note.as_str())
                .with_keys(entry.keys.as_str())
                .selected(self.chosen == Some(at))
                .placed(at, self.entries.len())
        };
        Some(AccessNode::new(Role::TabList, "Views", bounds).with_children(self.entries.iter().enumerate().map(node)))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        let least = self.entries.len() as f32 * (height::RAIL + space::TIGHT) + space::TIGHT;
        Vec2::new(width::RAIL, if available.y.is_finite() { available.y.max(least) } else { least })
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.entry_at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let entry = &self.entries[self.entry_at(bounds, point)?];
        Some(if entry.keys.is_empty() { entry.name.clone() } else { format!("{} ({})", entry.name, entry.keys) })
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let area = ctx.bounds;
        ctx.canvas.fill_rect(area, ctx.theme.bar());
        ctx.canvas.fill_rect(Rect::new(area.right() - line::THIN, area.y, line::THIN, area.height), ctx.theme.line());
        for entry in 0..self.entries.len() {
            self.paint_entry(ctx, entry);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) if matches!(pointer.phase, Phase::Move | Phase::Up | Phase::Down) => {
                let over = self.entry_at(ctx.bounds, pointer.position);
                if over != self.over {
                    self.over = over;
                    ctx.redraw();
                }
                if pointer.button != MouseButton::Left {
                    return;
                }
                if pointer.phase == Phase::Down && over.is_some() {
                    self.pressed = over;
                    ctx.capture();
                    ctx.consume();
                } else if pointer.phase == Phase::Up
                    && let Some(pressed) = self.pressed.take()
                {
                    ctx.release();
                    ctx.consume();
                    if over == Some(pressed) {
                        self.at = pressed;
                        ctx.emit(Action::Selected(pressed));
                    }
                }
            }
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Cancel => {
                (self.pressed, self.over) = (None, None);
                ctx.release();
                ctx.redraw();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && !self.entries.is_empty() => {
                let last = self.entries.len() - 1;
                match key {
                    Key::Down => self.at = if self.at >= last { 0 } else { self.at + 1 },
                    Key::Up => self.at = self.at.checked_sub(1).unwrap_or(last),
                    Key::Home => self.at = 0,
                    Key::End => self.at = last,
                    Key::Enter | Key::KeypadEnter | Key::Space => ctx.emit(Action::Selected(self.at)),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    /// A press shows a view, and that is what takes the keyboard.
    fn leaves_focus(&self) -> bool {
        true
    }
}
