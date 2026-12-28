//! What stands below the chosen line of a list: what is said of it in full, places it leads to, and buttons.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::LineList;
use crate::accessibility::{AccessNode, Role};
use crate::controls::{Tool, Toolbar};
use crate::look::{corner, line, parts, space, text};
use crate::theme::Tone;
use crate::{Action, EventCtx, Paint, Widget};

/// So many rows of a text are shown. Of the rest it says how much there is.
const MOST_ROWS: usize = 60;
/// The texts get at least this much room, however far in the line is.
const LEAST: f32 = 40.0;
/// How the actions begin that are about what stands below a line.
const LINK: &str = "link.";
const BUTTON: &str = "below.";

/// A text of a [`LineBelow`], in as many rows as it needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BelowText {
    pub says: String,
    /// `None` is the ink of the names.
    pub tone: Option<Tone>,
    /// It leads somewhere, such as to a place in a file. What a press on it says, [`LineList::link`] knows.
    pub is_link: bool,
}

impl BelowText {
    pub fn new(says: impl Into<String>, tone: Option<Tone>) -> Self {
        Self {
            says: says.into(),
            tone,
            is_link: false,
        }
    }

    /// Quiet words that lead somewhere.
    pub fn link(says: impl Into<String>) -> Self {
        Self {
            is_link: true,
            ..Self::new(says, Some(Tone::Neutral))
        }
    }
}

/// What stands below the chosen line of a [`LineList`], such as why a test failed, with the places it leads to and what can be
/// done about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineBelow {
    pub texts: Vec<BelowText>,
    /// Where all of a text is of which only the beginning is shown, such as "in the output".
    pub rest: String,
    /// Below the texts. What a press on one says, [`LineList::button`] knows.
    pub tools: Vec<Tool>,
}

/// What of it the keyboard can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Link(usize),
    Tool(usize),
}

struct Row {
    /// Which text it belongs to.
    text: usize,
    /// The part of it, or how many lines were left out.
    says: Result<Range<usize>, usize>,
    y: f32,
}

/// Where everything is, from the corner of the block.
#[derive(Default)]
struct Laid {
    /// How wide the list is that it was laid out for.
    list: f32,
    /// How far in it begins.
    from: f32,
    wide: f32,
    high: f32,
    rows: Vec<Row>,
    bar: Rect,
}

pub(super) struct Below {
    /// The line it stands below.
    pub(super) at: usize,
    of: LineBelow,
    bar: Toolbar,
    laid: RefCell<Rc<Laid>>,
    reached: Option<Stop>,
}

fn row_high() -> f32 {
    Font::ui().line_height(text::SIDE).ceil() + space::HAIR
}

/// The rows of a text, and how many lines of it are left out.
fn rows_of(said: &str, wide: f32) -> (Vec<Range<usize>>, usize) {
    let font = Font::ui();
    let mut rows = Vec::new();
    let mut lines = said.trim_end().split('\n');
    let begins = |part: &str| part.as_ptr() as usize - said.as_ptr() as usize;
    while let Some(part) = lines.next() {
        let (part, from) = (part.trim_end(), begins(part));
        if part.is_empty() {
            rows.push(from..from);
        }
        let wrapped = font.wrap(part, text::SIDE, wide);
        rows.extend(
            wrapped
                .into_iter()
                .map(|row| from + row.start..from + row.end),
        );
        if rows.len() > MOST_ROWS {
            rows.truncate(MOST_ROWS);
            return (rows, 1 + lines.count());
        }
        if rows.len() == MOST_ROWS {
            break;
        }
    }
    (rows, lines.count())
}

impl Laid {
    fn of(below: &LineBelow, bar: &Toolbar, from: f32, list: f32) -> Self {
        let wide = (list - space::NEAR - space::INNER - from).max(LEAST);
        let mut y = space::TIGHT;
        let mut rows = Vec::new();
        for (text, said) in below.texts.iter().enumerate() {
            let (parts, left_out) = rows_of(&said.says, wide);
            let left_out = (left_out > 0).then_some(Err(left_out));
            for says in parts.into_iter().map(Ok).chain(left_out) {
                rows.push(Row { text, says, y });
                y += row_high();
            }
        }
        let mut place = Rect::new(0.0, y, wide, 0.0);
        if !below.tools.is_empty() {
            place.y += space::NEAR;
            place.height = bar.measure(&Font::ui(), Vec2::new(wide, f32::INFINITY)).y;
        }
        Self {
            list,
            from,
            wide,
            high: place.bottom() + space::GAP,
            rows,
            bar: place,
        }
    }

    /// Where the rows of a text are.
    fn text(&self, which: usize) -> Rect {
        let mut own = self.rows.iter().filter(|row| row.text == which);
        let first = own.next().map_or(0.0, |row| row.y);
        let last = own.next_back().map_or(first, |row| row.y);
        Rect::new(0.0, first, self.wide, last - first + row_high())
    }
}

impl Below {
    fn new(at: usize, of: LineBelow) -> Self {
        Self {
            at,
            bar: Toolbar::new(of.tools.clone()),
            of,
            laid: RefCell::default(),
            reached: None,
        }
    }

    /// The same below a line at another place, which has to be laid out again.
    pub(super) fn moved(mut self, at: usize) -> Self {
        self.at = at;
        self.laid.take();
        self
    }

    fn stops(&self) -> Vec<Stop> {
        let texts = self.of.texts.iter().enumerate();
        let links = texts.filter(|(_, text)| text.is_link);
        let tools = self.of.tools.iter().enumerate();
        let live = tools.filter(|(_, tool)| !tool.is_dead());
        links
            .map(|(which, _)| Stop::Link(which))
            .chain(live.map(|(which, _)| Stop::Tool(which)))
            .collect()
    }

    fn reach(&mut self, stop: Option<Stop>) {
        self.reached = stop;
        if let Some(Stop::Tool(which)) = stop {
            self.bar.go_to(which);
        }
    }
}

impl LineList {
    /// Says something below the chosen line, which then belongs to that line. The keyboard goes into it with Right and out of it
    /// with Escape.
    pub fn set_below(&mut self, below: Option<LineBelow>) {
        let Some((at, of)) = self.chosen.zip(below) else {
            self.below = None;
            return;
        };
        if self
            .below
            .as_ref()
            .is_some_and(|old| old.at == at && old.of == of)
        {
            return self.lay_below();
        }
        let old = self.below.take().filter(|old| old.at == at);
        let mut below = Below::new(at, of);
        if let Some(mut old) = old {
            // The pointer may be on one of its buttons.
            old.bar.set_tools(below.of.tools.clone());
            below.bar = old.bar;
            let stays = old.reached.filter(|stop| below.stops().contains(stop));
            below.reach(stays);
        }
        self.below = Some(below);
        self.lay_below();
    }

    /// What stands below the chosen line.
    pub fn below(&self) -> Option<&LineBelow> {
        self.below.as_ref().map(|below| &below.of)
    }

    /// Whether the keyboard is on something below the chosen line.
    pub fn is_below(&self) -> bool {
        self.stop().is_some()
    }

    /// The text of what stands below a line that an action of this list is about, for one that leads somewhere.
    #[must_use]
    pub fn link(action: &Action) -> Option<usize> {
        let Action::Custom(said) = action else {
            return None;
        };
        said.strip_prefix(LINK)?.parse().ok()
    }

    /// The id of the button below a line that an action of this list is about.
    #[must_use]
    pub fn button(action: &Action) -> Option<&str> {
        let Action::Custom(said) = action else {
            return None;
        };
        said.strip_prefix(BUTTON)
    }

    pub(super) fn stop(&self) -> Option<Stop> {
        let below = self.below.as_ref()?;
        below.reached.filter(|_| self.chosen == Some(below.at))
    }

    pub(super) fn leave_below(&mut self) {
        if let Some(below) = &mut self.below {
            below.reached = None;
        }
    }

    /// Works out where everything below the line is, for a list as wide as it was last.
    pub(super) fn lay_below(&self) {
        let Some(below) = &self.below else { return };
        let list = self.view.get().x;
        if below.laid.borrow().list == list {
            return;
        }
        let line = Rect::new(
            space::NEAR,
            0.0,
            (list - space::NEAR * 2.0).max(0.0),
            self.high_of(below.at),
        );
        let from = self.words(line, below.at, false).x;
        *below.laid.borrow_mut() = Rc::new(Laid::of(&below.of, &below.bar, from, list));
    }

    /// How much room it takes between the lines.
    pub(super) fn below_high(&self) -> f32 {
        let below = self.below.as_ref();
        below.map_or(0.0, |below| below.laid.borrow().high)
    }

    fn below_place(&self, bounds: Rect) -> Option<(Rect, Rc<Laid>)> {
        let below = self.below.as_ref()?;
        let top = self.place(bounds, below.at).bottom();
        let laid = Rc::clone(&below.laid.borrow());
        let place = Rect::new(bounds.x + laid.from, top, laid.wide, laid.high);
        Some((place, laid))
    }

    /// Where a text below the chosen line is, for what a program shows beside it.
    pub fn text_place(&self, bounds: Rect, which: usize) -> Option<Rect> {
        self.fit(bounds);
        let (place, laid) = self.below_place(bounds)?;
        let has_it = which < self.below.as_ref()?.of.texts.len();
        has_it.then(|| laid.text(which).translate(place.min()))
    }

    /// Where a button below the chosen line is.
    pub fn button_place(&self, bounds: Rect, id: &str) -> Option<Rect> {
        self.fit(bounds);
        let (place, laid) = self.below_place(bounds)?;
        let below = self.below.as_ref()?;
        let which = below.of.tools.iter().position(|tool| tool.id == id)?;
        let bar = laid.bar.translate(place.min());
        below.bar.place_of(bar, &Font::ui(), which)
    }

    /// What stands below the line, for somebody who doesn't see it. Where the keyboard is in it is the chosen part.
    pub(super) fn below_aloud(&self, bounds: Rect) -> Vec<AccessNode> {
        let Some((below, (place, laid))) = self.below.as_ref().zip(self.below_place(bounds)) else {
            return Vec::new();
        };
        let stop = self.stop();
        let texts = below.of.texts.iter().enumerate().map(|(which, text)| {
            let role = if text.is_link {
                Role::Link
            } else {
                Role::Label
            };
            let place = laid.text(which).translate(place.min());
            let node = AccessNode::new(role, text.says.trim_end(), place);
            node.selected(stop == Some(Stop::Link(which)))
        });
        let bar = laid.bar.translate(place.min());
        let buttons = below.bar.buttons_aloud(bar, &Font::ui(), false);
        let buttons = buttons.into_iter().enumerate();
        let buttons = buttons.map(|(which, button)| {
            let is_reached = stop == Some(Stop::Tool(which));
            let is_chosen = button.is_selected || is_reached;
            button.selected(is_chosen)
        });
        texts.chain(buttons).collect()
    }

    pub(super) fn is_in_below(&self, bounds: Rect, point: Vec2) -> bool {
        let place = self.below_place(bounds);
        place.is_some_and(|(place, _)| place.y <= point.y && point.y < place.bottom())
    }

    /// What of it is at a point.
    pub(super) fn below_at(&self, bounds: Rect, point: Vec2) -> Option<Stop> {
        let below = self.below.as_ref()?;
        let (place, laid) = self.below_place(bounds)?;
        if !bounds.contains(point) || !place.contains(point) {
            return None;
        }
        let bar = laid.bar.translate(place.min());
        let tool = below.bar.tool_at(bar, &Font::ui(), point);
        let link = |stop: &Stop| match stop {
            Stop::Link(which) => laid.text(*which).translate(place.min()).contains(point),
            Stop::Tool(which) => tool == Some(*which),
        };
        below.stops().into_iter().find(link)
    }

    /// What the button at a point does.
    pub(super) fn below_tip(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let below = self.below.as_ref()?;
        let (place, laid) = self.below_place(bounds)?;
        let bar = laid.bar.translate(place.min());
        let which = below.bar.tool_at(bar, &Font::ui(), point)?;
        let tip = &below.of.tools.get(which)?.tip;
        (bounds.contains(point) && !tip.is_empty()).then(|| tip.clone())
    }

    pub(super) fn paint_below(&self, ctx: &mut Paint<'_>) {
        if self.below.is_none() {
            return;
        }
        let Paint {
            canvas,
            font,
            theme,
            bounds,
            viewport,
            scale,
            focused,
            hovered,
            pressed,
            enabled,
        } = ctx;
        let bounds = *bounds;
        canvas.clipped(bounds, |canvas| {
            self.paint_below_in(&mut Paint {
                canvas,
                font,
                theme,
                bounds,
                viewport: *viewport,
                scale: *scale,
                focused: *focused,
                hovered: *hovered,
                pressed: *pressed,
                enabled: *enabled,
            });
        });
    }

    fn paint_below_in(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        let (Some(below), Some((place, laid))) = (&self.below, self.below_place(bounds)) else {
            return;
        };
        if place.y >= bounds.bottom() || place.bottom() <= bounds.y {
            return;
        }
        let (t, font) = (ctx.theme, Font::ui());
        let stop = self.stop();
        let pointer = self.pointer.filter(|_| ctx.hovered);
        let over = pointer.and_then(|point| self.below_at(bounds, point));
        for row in &laid.rows {
            let Some(text) = below.of.texts.get(row.text) else {
                continue;
            };
            let area = Rect::new(place.x, place.y + row.y, place.width, row_high());
            if area.y >= bounds.bottom() || area.bottom() <= bounds.y {
                continue;
            }
            let is_over = over == Some(Stop::Link(row.text));
            let ink = match text.tone {
                Some(tone) if !is_over => t.ink_of(tone),
                _ => t.ink(),
            };
            match &row.says {
                Ok(said) => {
                    let said = &text.says[said.clone()];
                    let end = parts::word(ctx.canvas, &font, area, said, text::SIDE, ink);
                    if is_over {
                        underline(ctx.canvas, area, end, t.quiet());
                    }
                }
                Err(many) => {
                    let word = if *many == 1 { "line" } else { "lines" };
                    let said = format!("{many} more {word} {}", below.of.rest);
                    let said = said.trim_end();
                    parts::word(ctx.canvas, &font, area, said, text::SIDE, t.quiet());
                }
            }
        }
        if let Some(Stop::Link(which)) = stop.filter(|_| ctx.focus_visible()) {
            let area = laid.text(which).translate(place.min());
            let area = Rect::new(
                area.x - space::TIGHT,
                area.y,
                area.width + space::TIGHT,
                area.height,
            );
            parts::ring(ctx.canvas, t, area, corner::FIELD);
        }
        let bar = laid.bar.translate(place.min());
        below.bar.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            font: &font,
            bounds: bar,
            hovered: pointer.is_some_and(|point| bar.contains(point)),
            focused: ctx.focused && matches!(stop, Some(Stop::Tool(_))),
            ..*ctx
        });
    }

    /// Gives the buttons an event and says what came of it. True when they took it.
    fn bar_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some((place, laid)) = self.below_place(ctx.bounds) else {
            return false;
        };
        let Some(below) = &mut self.below else {
            return false;
        };
        let mut child = ctx.nested(laid.bar.translate(place.min()));
        child.font = Font::ui();
        below.bar.event(&mut child, event);
        let actions = child.take_actions();
        let is_taken = ctx.absorb(child);
        for action in actions {
            if let Action::Custom(id) = action {
                ctx.emit(Action::Custom(format!("{BUTTON}{id}")));
            }
        }
        is_taken
    }

    /// Gives what stands below a line an event of the pointer. True when it took it.
    pub(super) fn below_takes(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let InputEvent::Pointer(pointer) = &event.event else {
            return false;
        };
        let point = pointer.position;
        let is_in = ctx.bounds.contains(point);
        if pointer.phase == Phase::Down && !is_in {
            return false;
        }
        let Some((place, _)) = self.below_place(ctx.bounds) else {
            return false;
        };
        let stop = self.below_at(ctx.bounds, point);
        if pointer.phase == Phase::Down {
            self.leave_below();
        }
        let is_taken = self.bar_event(ctx, event);
        let is_pressed = pointer.phase == Phase::Down && pointer.button == MouseButton::Left;
        if is_pressed && place.y <= point.y && point.y < place.bottom() {
            if let Some(Stop::Link(which)) = stop {
                ctx.emit(Action::Custom(format!("{LINK}{which}")));
            }
            ctx.consume();
            ctx.redraw();
            return true;
        }
        is_taken
    }

    /// A key while what stands below the chosen line may have the keyboard. True when that took it.
    pub(super) fn below_key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) -> bool {
        let stop = self.stop();
        let opens = self.chosen.and_then(|at| self.line(at).opens);
        let Some(below) = &mut self.below else {
            return false;
        };
        let stops = below.stops();
        let at = stop.and_then(|stop| stops.iter().position(|other| *other == stop));
        match (at, key) {
            (None, Key::Right) if self.chosen == Some(below.at) && opens != Some(false) => {
                let Some(first) = stops.first() else {
                    return false;
                };
                below.reach(Some(*first));
            }
            (None, _) => return false,
            // Down leads on to the next line.
            (Some(at), Key::Down) if at + 1 == stops.len() => {
                below.reach(None);
                return false;
            }
            (Some(at), Key::Down | Key::Right) => {
                below.reach(Some(stops[(at + 1).min(stops.len() - 1)]));
            }
            (Some(at), Key::Up | Key::Left) => {
                below.reach(at.checked_sub(1).map(|at| stops[at]));
            }
            (Some(_), Key::Escape) => below.reach(None),
            (Some(at), Key::Enter | Key::KeypadEnter | Key::Space) => match stops[at] {
                Stop::Link(which) => ctx.emit(Action::Custom(format!("{LINK}{which}"))),
                Stop::Tool(_) => {
                    self.bar_event(ctx, event);
                }
            },
            (Some(_), _) => return false,
        }
        ctx.consume();
        ctx.redraw();
        true
    }
}

fn underline(canvas: &mut Canvas, area: Rect, end: f32, ink: horizon_core::Color) {
    let y = area.bottom() - line::MARK - space::HAIR;
    canvas.fill_rect(Rect::new(area.x, y, end - area.x, line::THIN), ink);
}
