//! Where the parts of the form are and how they look.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;

use super::{Package, Part, PublishForm, PublishRun, StepState};
use crate::dialogs::{wrap_code, wrap_lines};
use crate::look::parts::{self, Face};
use crate::look::{Icon, State, Variant, corner, height, icon, line, space, text};
use crate::theme::Tone;
use crate::{Paint, Widget};

/// The room at the sides.
const EDGE: f32 = space::STEP;
/// A line with the name of what is below it.
const HEADING: f32 = height::BUTTON;
/// A place with what comes out of it.
const PLACE: f32 = 48.0;
/// How wide the names before the fields are, and the share of the width for the left side.
const LABEL: f32 = 112.0;
const LEFT: f32 = 0.5;
const BAR: f32 = 14.0;
/// A kind of files below the bar, and the square with its color.
const LEGEND: f32 = 26.0;
const SQUARE: f32 = 8.0;
const LINE: f32 = 20.0;
const CODE_LINE: f32 = 19.0;
/// Room for a step of what runs.
const STEP: f32 = 28.0;
/// Between two parts of the bar. A part is never less than this wide.
const BETWEEN: f32 = 2.0;
const LEAST_PART: f32 = 3.0;

#[derive(Default)]
pub(super) struct Places {
    pub parts: Vec<(Part, Rect)>,
    title: Rect,
    left: Rect,
    pub right: Rect,
    /// Where the bar with the contents, or with how far it is, stands.
    bar: Rect,
    /// The line over the checks, the steps or what came out of it.
    below: Rect,
    /// What scrolls, and how high all of it is.
    pub list: Rect,
    pub content: f32,
    foot: Rect,
}

impl Places {
    pub fn area_of(&self, part: Part) -> Option<Rect> {
        self.parts.iter().find(|(there, _)| *there == part).map(|(_, area)| *area)
    }

    pub fn part_at(&self, at: Vec2) -> Option<Part> {
        let is_there = |(part, area): &&(Part, Rect)| area.contains(at) && (!matches!(part, Part::Check(_)) || self.list.contains(at));
        // The names of a choice lie on it.
        self.parts.iter().rev().find(is_there).map(|(part, _)| *part)
    }

    pub fn most(&self) -> f32 {
        (self.content - self.list.height).max(0.0)
    }
}

fn button_wide(font: &Font, name: &str, variant: Variant) -> f32 {
    parts::button_width(font, Face::text(name), variant).max(72.0)
}

fn middle(x: f32, wide: f32, row: Rect) -> Rect {
    Rect::new(x, row.center().y - height::BUTTON * 0.5, wide, height::BUTTON)
}

fn below(area: Rect, high: f32) -> Rect {
    Rect::new(area.x, area.bottom(), area.width, high)
}

impl PublishForm {
    pub(super) const fn cancel_says(&self) -> &'static str {
        match self.run {
            PublishRun::Runs => "Stop",
            PublishRun::Done { .. } => "Close",
            _ => "Cancel",
        }
    }

    pub(super) fn publish_says(&self) -> &str {
        match (&self.run, self.chosen_place()) {
            (PublishRun::Done { .. } | PublishRun::Failed { .. }, _) => "Publish Again",
            (_, Some(place)) if !place.button.is_empty() => &place.button,
            _ => "Publish",
        }
    }

    pub(super) fn places(&self, page: Rect) -> Places {
        let font = &Font::ui();
        let head = Rect::new(page.x, page.y, page.width, height::DIALOG);
        let foot = Rect::new(page.x, page.bottom() - height::FOOT, page.width, height::FOOT);
        let body = Rect::new(page.x, head.bottom(), page.width, (foot.y - head.bottom()).max(0.0));
        let wide = (body.width * LEFT).round();
        let left = Rect::new(body.x, body.y, wide, body.height);
        let right = Rect::new(left.right(), body.y, body.width - wide, body.height);
        let mut places = Places { left, right, foot, ..Places::default() };
        places.title = Rect::new(page.x + EDGE, head.y, (page.width - EDGE - height::DIALOG).max(0.0), head.height);
        self.place_left(&mut places, font);
        self.place_right(&mut places, font);
        let mut end = foot.right() - EDGE;
        for (part, name, variant) in [(Part::Publish, self.publish_says(), Variant::Primary), (Part::Cancel, self.cancel_says(), Variant::Secondary)] {
            if part == Part::Publish && self.is_running() {
                continue;
            }
            let wide = button_wide(font, name, variant);
            places.parts.push((part, middle(end - wide, wide, foot)));
            end -= wide + space::INNER;
        }
        places.parts.push((Part::Close, middle(page.right() - space::GAP - height::BUTTON, height::BUTTON, head)));
        places
    }

    fn place_left(&self, places: &mut Places, font: &Font) {
        let left = places.left;
        let mut y = left.y + space::INNER + HEADING;
        for at in 0..self.places.len() {
            places.parts.push((Part::Place(at), Rect::new(left.x + EDGE, y, (left.width - EDGE * 2.0).max(0.0), PLACE - space::HAIR)));
            y += PLACE;
        }
        y += space::GAP;
        let x = left.x + EDGE + LABEL;
        let browse = button_wide(font, "Browse...", Variant::Secondary);
        let end = left.right() - EDGE;
        places.parts.push((Part::Folder, Rect::new(x, y, (end - x - browse - space::GAP).max(0.0), height::BUTTON)));
        places.parts.push((Part::Browse, Rect::new(end - browse, y, browse, height::BUTTON)));
        y += height::BUTTON + space::INNER;
        for (at, choice) in self.choices.iter().enumerate() {
            let names = choice.names.len().max(1);
            let wide = choice.names.iter().map(|name| font.measure(name, text::SIDE).x).fold(0.0, f32::max) + space::STEP;
            let area = Rect::new(x, y, (wide * names as f32).min(end - x).max(0.0), height::BUTTON);
            places.parts.push((Part::Choice(at), area));
            let wide = area.width / names as f32;
            places.parts.extend((0..names).map(|name| (Part::ChoiceName(at, name), Rect::new(area.x + name as f32 * wide, y, wide, area.height))));
            y += height::BUTTON + LINE + space::INNER;
        }
    }

    /// The lines of a check and how much room its button takes.
    fn check_lines(&self, at: usize, room: f32, font: &Font) -> (Vec<String>, f32) {
        let check = &self.checks[at];
        let button = if check.button.is_empty() { 0.0 } else { button_wide(font, &check.button, Variant::Secondary) + space::GAP };
        (wrap_lines(font, &check.says, text::NAME, room - icon::USUAL - space::GAP - button), button)
    }

    fn place_right(&self, places: &mut Places, font: &Font) {
        let right = places.right;
        let room = Rect::new(right.x + EDGE, right.y, (right.width - EDGE * 2.0).max(0.0), right.height);
        places.bar = Rect::new(room.x, right.y + space::INNER + HEADING + space::TIGHT, room.width, BAR);
        let mut y = places.bar.bottom() + space::INNER;
        if let (Package::Is { parts, .. }, false) = (&self.package, self.is_running()) {
            y += parts.len().div_ceil(2) as f32 * LEGEND;
        }
        places.below = Rect::new(room.x, y + space::TIGHT, room.width, HEADING);
        let top = places.below.bottom();
        places.list = Rect::new(room.x, top, room.width, (right.bottom() - space::INNER - top).max(0.0));
        let mut y = top - self.scroll;
        let begin = y;
        match &self.run {
            PublishRun::Ready => {
                for at in 0..self.checks.len() {
                    let (lines, button) = self.check_lines(at, room.width, font);
                    let high = (lines.len() as f32 * LINE).max(LINE) + space::EDGE;
                    if button > 0.0 {
                        let wide = button - space::GAP;
                        let row = Rect::new(room.x, y, room.width, LINE + space::EDGE);
                        places.parts.push((Part::Check(at), middle(room.right() - wide, wide, row)));
                    }
                    y += high;
                }
            }
            PublishRun::Done { says, buttons, .. } => {
                y += LINE + wrap_code(&Font::mono(), says, text::SMALL, room.width).len() as f32 * CODE_LINE + space::GAP;
                let mut x = room.x;
                for (at, button) in buttons.iter().enumerate() {
                    let wide = button_wide(font, &button.name, Variant::Secondary);
                    places.parts.push((Part::Result(at), Rect::new(x, y, wide, height::BUTTON)));
                    x += wide + space::INNER;
                }
                y += height::BUTTON;
            }
            PublishRun::Runs | PublishRun::Failed { .. } => {}
        }
        places.content = y - begin;
    }

    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let page = ctx.bounds;
        let places = self.places(page);
        let (font, theme) = (ctx.font, ctx.theme);
        let over = self.pointer.filter(|_| ctx.hovered).and_then(|at| self.part_at(at));
        let state = |part: Part| if self.armed == Some(part) && over == Some(part) { State::Pressed } else { State::over(over == Some(part)) };
        let end = parts::word(ctx.canvas, parts::bold(), places.title, &self.title(), text::HEAD, theme.ink());
        let beside = Rect::new(end + space::GAP, places.title.y, (places.title.right() - end - space::GAP).max(0.0), places.title.height);
        parts::word(ctx.canvas, font, beside, &self.about, text::SIDE, theme.quiet());
        parts::rule(ctx.canvas, theme, page.x, places.left.y - line::THIN, page.width);
        ctx.canvas.fill_rect(Rect::new(places.right.x, places.right.y, line::THIN, places.right.height), theme.line());
        self.draw_left(ctx, &places, over);
        self.draw_right(ctx, &places);
        parts::rule(ctx.canvas, theme, page.x, places.foot.y, page.width);
        let first = places.area_of(Part::Cancel).map_or(places.foot.right(), |area| area.x);
        let hint = Rect::new(page.x + EDGE, places.foot.y, (first - space::EDGE - page.x - EDGE).max(0.0), places.foot.height);
        parts::word(ctx.canvas, font, hint, &self.hint, text::SIDE, theme.quiet());
        for (part, face, variant) in [
            (Part::Close, Face::icon(Icon::CLOSE), Variant::Ghost),
            (Part::Browse, Face::text("Browse..."), Variant::Secondary),
            (Part::Cancel, Face::text(self.cancel_says()), Variant::Secondary),
            (Part::Publish, Face::text(self.publish_says()), Variant::Primary),
        ] {
            let is_off = match part {
                Part::Publish => !self.can_publish(),
                Part::Browse => self.is_running(),
                _ => false,
            };
            if let Some(area) = places.area_of(part) {
                parts::button(ctx.canvas, font, theme, area, face, variant, if is_off { State::Off } else { state(part) });
            }
        }
        for (at, button) in self.results().iter().enumerate() {
            if let Some(area) = places.area_of(Part::Result(at)) {
                parts::button(ctx.canvas, font, theme, area, Face::text(&button.name), Variant::Secondary, state(Part::Result(at)));
            }
        }
        if ctx.focus_visible()
            && self.has_keyboard != Part::Folder
            && let Some(area) = places.area_of(self.has_keyboard)
        {
            parts::ring(ctx.canvas, theme, area, theme.radius(corner::BUTTON));
        }
    }

    fn draw_left(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let (font, theme) = (ctx.font, ctx.theme);
        let left = places.left;
        let label = |y: f32, high: f32| Rect::new(left.x + EDGE, y, LABEL, high);
        parts::word(ctx.canvas, font, label(left.y + space::INNER, HEADING), "Platform", text::SIDE, theme.quiet());
        let is_off = self.is_running();
        for (at, place) in self.places.iter().enumerate() {
            let Some(area) = places.area_of(Part::Place(at)) else { continue };
            let is_chosen = at == self.chosen;
            let is_over = over == Some(Part::Place(at));
            parts::row(ctx.canvas, theme, area, is_chosen, if is_over { 1.0 } else { 0.0 });
            let state = if is_off { State::Off } else { State::over(is_over) };
            let mark = Rect::new(area.x + space::EDGE, area.center().y - icon::USUAL * 0.5, icon::USUAL, icon::USUAL);
            parts::tick(ctx.canvas, theme, mark, true, is_chosen, state);
            let x = mark.right() + space::EDGE;
            let end = area.right() - space::EDGE;
            let ink = if place.refuses { theme.held() } else { theme.quiet() };
            let ends = parts::word_at_end(ctx.canvas, font, Rect::new(x, area.y, (end - x).max(0.0), area.height), &place.end, text::SIDE, ink);
            let room = Rect::new(x, area.center().y - LINE, (ends - space::INNER - x).max(0.0), LINE);
            parts::word(ctx.canvas, font, room, &place.name, text::NAME, theme.ink());
            parts::word(ctx.canvas, font, below(room, LINE), &place.says, text::SIDE, theme.quiet());
        }
        if let Some(area) = places.area_of(Part::Folder) {
            parts::word(ctx.canvas, font, label(area.y, area.height), "Output Folder", text::NAME, theme.quiet());
            self.folder.paint(&mut Paint {
                canvas: &mut *ctx.canvas,
                bounds: area,
                hovered: over == Some(Part::Folder),
                focused: ctx.focused && self.has_keyboard == Part::Folder && !is_off,
                enabled: ctx.enabled && !is_off,
                ..*ctx
            });
        }
        let pointer = self.pointer.filter(|_| ctx.hovered && !is_off);
        for (at, choice) in self.choices.iter().enumerate() {
            let Some(area) = places.area_of(Part::Choice(at)) else { continue };
            parts::word(ctx.canvas, font, label(area.y, area.height), &choice.name, text::NAME, theme.quiet());
            let names: Vec<_> = choice.names.iter().map(String::as_str).collect();
            parts::segments(ctx.canvas, font, theme, area, &names, Some(choice.chosen), pointer);
            let says = Rect::new(area.x, area.bottom(), (left.right() - EDGE - area.x).max(0.0), LINE + space::TIGHT);
            parts::word(ctx.canvas, font, says, &choice.says, text::SIDE, theme.quiet());
        }
    }

    fn draw_right(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (font, theme) = (ctx.font, ctx.theme);
        let bar = places.bar;
        let heading = Rect::new(bar.x, bar.y - HEADING - space::TIGHT, bar.width, HEADING);
        if self.is_running() {
            let count = self.steps.len().max(1);
            let now = self.steps.iter().position(|step| step.state == StepState::Runs);
            let done = self.steps.iter().filter(|step| matches!(step.state, StepState::Done | StepState::Skipped)).count();
            let says = now.map_or_else(|| "Starting".to_owned(), |at| format!("Step {} of {count}, {}", at + 1, self.steps[at].name.to_lowercase()));
            parts::word(ctx.canvas, font, heading, &says, text::NAME, theme.ink());
            let track = Rect::new(bar.x, bar.center().y - space::TIGHT * 0.5, bar.width, space::TIGHT);
            // Within a step nobody knows how far it is, so the first one shows that something is going on.
            let share = (done > 0).then(|| done as f32 / count as f32);
            parts::progress(ctx.canvas, theme, track, share, self.beat);
        } else {
            self.draw_package(ctx, heading, bar);
        }
        match &self.run {
            PublishRun::Ready => {
                parts::word(ctx.canvas, font, places.below, "Checks", text::SIDE, theme.quiet());
                self.draw_checks(ctx, places);
            }
            PublishRun::Runs => self.draw_steps(ctx, places),
            PublishRun::Done { title, says, .. } => {
                Self::draw_outcome(ctx, places.below, Icon::CHECK, Tone::Success, title);
                let mut row = Rect::new(places.list.x, places.list.y, places.list.width, CODE_LINE);
                for said in wrap_code(&Font::mono(), says, text::SMALL, row.width) {
                    parts::word(ctx.canvas, &Font::mono(), row, &said, text::SMALL, theme.quiet());
                    row = below(row, CODE_LINE);
                }
            }
            PublishRun::Failed { title, says } => {
                Self::draw_outcome(ctx, places.below, Icon::ERROR, Tone::Danger, title);
                let mut row = Rect::new(places.list.x, places.list.y, places.list.width, LINE);
                for said in wrap_lines(font, says, text::NAME, row.width) {
                    parts::word(ctx.canvas, font, row, &said, text::NAME, theme.ink());
                    row = below(row, LINE);
                }
                self.draw_lines(ctx, Rect::new(row.x, row.y + space::GAP, row.width, (places.list.bottom() - row.y - space::GAP).max(0.0)));
            }
        }
    }

    fn draw_outcome(ctx: &mut Paint<'_>, area: Rect, sign: Icon, tone: Tone, title: &str) {
        let theme = ctx.theme;
        parts::sign(ctx.canvas, Rect::new(area.x, area.y, icon::USUAL, area.height), sign, icon::USUAL, theme.ink_of(tone));
        let x = area.x + icon::USUAL + space::GAP;
        parts::word(ctx.canvas, parts::bold(), Rect::new(x, area.y, (area.right() - x).max(0.0), area.height), title, text::NAME, theme.ink());
    }

    /// What is in the package, as a bar in which each kind has the room that it takes, with its name below.
    fn draw_package(&self, ctx: &mut Paint<'_>, heading: Rect, bar: Rect) {
        let (font, theme) = (ctx.font, ctx.theme);
        let end = parts::word(ctx.canvas, font, heading, "Package Contents", text::SIDE, theme.quiet());
        let Package::Is { says, parts: files } = &self.package else {
            let track = Rect::new(bar.x, bar.center().y - space::TIGHT * 0.5, bar.width, space::TIGHT);
            parts::progress(ctx.canvas, theme, track, None, self.beat);
            return;
        };
        let room = Rect::new(end + space::GAP, heading.y, (heading.right() - end - space::GAP).max(0.0), heading.height);
        parts::word_at_end(ctx.canvas, font, room, says, text::SIDE, theme.quiet());
        let all: u64 = files.iter().map(|part| part.bytes).sum();
        if all == 0 {
            ctx.canvas.rounded_rect(bar, theme.radius(corner::FIELD), theme.field());
            return;
        }
        let free = (bar.width - (files.len() as f32 - 1.0) * BETWEEN - files.len() as f32 * LEAST_PART).max(0.0);
        let mut x = bar.x;
        let mut ends = Vec::with_capacity(files.len());
        for part in files {
            let wide = LEAST_PART + free * (part.bytes as f64 / all as f64) as f32;
            ends.push(Rect::new(x, bar.y, wide, bar.height));
            x += wide + BETWEEN;
        }
        let round = theme.radius(corner::FIELD);
        for (part, area) in files.iter().zip(&ends) {
            // Only the two ends of the bar are round.
            let is_end = area.x == bar.x || area.right() >= bar.right() - 1.0;
            ctx.canvas.rounded_rect(*area, if is_end { round.min(area.width * 0.5) } else { 0.0 }, theme.kind(part.family));
        }
        let half = ((bar.width - space::APART) * 0.5).max(0.0);
        for (at, part) in files.iter().enumerate() {
            let row = Rect::new(bar.x + (at % 2) as f32 * (half + space::APART), bar.bottom() + space::INNER + (at / 2) as f32 * LEGEND, half, LEGEND);
            let square = Rect::new(row.x, row.center().y - SQUARE * 0.5, SQUARE, SQUARE);
            ctx.canvas.rounded_rect(square, line::MARK, theme.kind(part.family));
            let x = square.right() + space::INNER;
            let end = parts::word_at_end(ctx.canvas, font, Rect::new(x, row.y, (row.right() - x).max(0.0), LEGEND), &part.says, text::SIDE, theme.quiet());
            parts::word(ctx.canvas, font, Rect::new(x, row.y, (end - space::INNER - x).max(0.0), LEGEND), &part.name, text::NAME, theme.ink());
        }
    }

    fn draw_checks(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (font, theme) = (ctx.font, ctx.theme);
        let over = self.pointer.filter(|_| ctx.hovered).and_then(|at| self.part_at(at));
        let list = places.list;
        ctx.canvas.clipped(list, |canvas| {
            let mut y = list.y - self.scroll;
            for (at, check) in self.checks.iter().enumerate() {
                let (lines, _) = self.check_lines(at, list.width, font);
                let mut row = Rect::new(list.x, y + space::EDGE * 0.5, list.width, LINE);
                let sign = match check.tone {
                    Tone::Success => Icon::CHECK,
                    Tone::Warning => Icon::WARNING,
                    Tone::Danger => Icon::ERROR,
                    _ => Icon::INFO,
                };
                parts::sign(canvas, Rect::new(row.x, row.y, icon::USUAL, LINE), sign, icon::USUAL, theme.ink_of(check.tone));
                row.x += icon::USUAL + space::GAP;
                row.width -= icon::USUAL + space::GAP;
                for said in &lines {
                    parts::word(canvas, font, row, said, text::NAME, if check.tone == Tone::Neutral { theme.quiet() } else { theme.ink() });
                    row = below(row, LINE);
                }
                if let Some(area) = places.area_of(Part::Check(at)) {
                    let state = State::over(over == Some(Part::Check(at)));
                    parts::button(canvas, font, theme, area, Face::text(&check.button), Variant::Secondary, state);
                }
                y += (lines.len() as f32 * LINE).max(LINE) + space::EDGE;
            }
        });
        if places.most() > 0.0 {
            let high = (list.height * list.height / places.content).max(height::BADGE);
            let way = self.scroll / places.most() * (list.height - high);
            parts::scroll(ctx.canvas, theme, Rect::new(list.right() + space::NEAR, list.y + way, space::TIGHT, high), State::Rest);
        }
    }

    fn draw_steps(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (font, theme) = (ctx.font, ctx.theme);
        let mut row = Rect::new(places.below.x, places.below.y, places.below.width, STEP);
        for step in &self.steps {
            let (sign, ink) = match step.state {
                StepState::Waits => (None, theme.quiet()),
                StepState::Runs => (Some((Icon::RIGHT, theme.chosen_ink())), theme.ink()),
                StepState::Done => (Some((Icon::CHECK, theme.go())), theme.ink()),
                StepState::Skipped => (Some((Icon::CHECK, theme.quiet())), theme.quiet()),
                StepState::Failed => (Some((Icon::ERROR, theme.wrong())), theme.ink()),
            };
            if let Some((sign, ink)) = sign {
                parts::sign(ctx.canvas, Rect::new(row.x, row.y, icon::USUAL, STEP), sign, icon::USUAL, ink);
            }
            let x = row.x + icon::USUAL + space::GAP;
            let end = parts::word_at_end(ctx.canvas, font, Rect::new(x, row.y, (row.right() - x).max(0.0), STEP), &step.end, text::SIDE, theme.quiet());
            parts::word(ctx.canvas, font, Rect::new(x, row.y, (end - space::INNER - x).max(0.0), STEP), &step.name, text::NAME, ink);
            row = below(row, STEP);
        }
        self.draw_lines(ctx, Rect::new(row.x, row.y + space::GAP, row.width, (places.right.bottom() - space::EDGE - row.y - space::GAP).max(0.0)));
    }

    /// The last lines of what the tools say, as many as there is room for.
    fn draw_lines(&self, ctx: &mut Paint<'_>, area: Rect) {
        let theme = ctx.theme;
        let room = ((area.height - space::GAP * 2.0) / CODE_LINE).floor().max(0.0) as usize;
        if room == 0 || self.lines.is_empty() {
            return;
        }
        ctx.canvas.rounded_rect(area, theme.radius(corner::BUTTON), theme.field());
        let last = &self.lines[self.lines.len().saturating_sub(room)..];
        let mut row = Rect::new(area.x + space::GAP, area.y + space::GAP, (area.width - space::GAP * 2.0).max(0.0), CODE_LINE);
        for said in last {
            parts::word(ctx.canvas, &Font::mono(), row, said, text::SMALL, theme.quiet());
            row = below(row, CODE_LINE);
        }
    }
}
