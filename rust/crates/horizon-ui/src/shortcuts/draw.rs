//! Where the parts of the page are, and how they are painted.
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::{KeysFrom, Part, Shortcut, ShortcutsPage, Wanted, format_chord, format_key_stroke};
use crate::look::{Face, Icon, State, Variant, control, corner, height, icon, line, parts, space, text, width};
use crate::theme::Tone;
use crate::{Paint, Theme, Widget};

/// Where the columns begin, as shares of the width.
const COLUMNS: [f32; 4] = [0.0, 0.54, 0.72, 0.89];
const NAMES: [&str; 4] = ["Command", "Keys", "Where", "From"];
/// How far the contents are from the sides.
const EDGE: f32 = space::EDGE + space::NEAR;
const PLATE: f32 = height::FOOT;

pub(super) struct Places {
    pub close: Option<Rect>,
    pub title: Rect,
    /// The words beside the title: which keys these are, how many were changed and how many clash.
    pub set: Rect,
    pub changed: Option<Rect>,
    pub clashes: Option<Rect>,
    pub field: Rect,
    pub columns: [Rect; 4],
    pub list: Rect,
    pub plate: Option<Rect>,
    /// The buttons on the plate from the left to the right.
    pub buttons: Vec<Rect>,
    /// The line below everything.
    pub hint: Rect,
    pub put_back: Option<Rect>,
}

impl Places {
    /// The place of the pencil in a row, before the third column.
    pub fn pencil(&self, row: Rect) -> Rect {
        let side = height::CHIP;
        Rect::new(
            self.columns[2].x - side - space::INNER,
            row.center().y - side * 0.5,
            side,
            side,
        )
    }
}

/// Keys as this system writes them.
pub(super) fn shown(keys: &str) -> String {
    crate::display::shortcut_shown(keys, cfg!(target_os = "macos"))
}

fn commands(count: usize) -> String {
    if count == 1 {
        "1 command".to_owned()
    } else {
        format!("{count} commands")
    }
}

impl ShortcutsPage {
    fn changed_words(&self) -> String {
        format!("{} changed", self.count(|row| row.from == KeysFrom::Own))
    }

    fn clash_words(&self) -> String {
        match self.count(|row| row.clashes) {
            0 => "no clash".to_owned(),
            clashes => format!("{clashes} clash"),
        }
    }

    /// What the plate says below the rows, and its buttons.
    pub(super) fn plate_says(&self) -> Option<(String, Tone, Vec<String>)> {
        if let Some(question) = &self.question {
            let others = question.others.join(", ");
            let them = if question.others.len() == 1 { others.as_str() } else { "Them" };
            let buttons = vec![format!("Take It From {them}"), "Keep Both".to_owned(), "Cancel".to_owned()];
            let says = format!("{} is on {others} already.", shown(&question.keys));
            return Some((says, Tone::Warning, buttons));
        }
        let keys = format_chord(self.pressed?);
        let on_them = |row: &&Shortcut| {
            row.keys
                .iter()
                .any(|on| crate::commands::tidy_shortcut(on).as_ref() == Some(&keys))
        };
        let found: Vec<_> = self.shown().filter(on_them).collect();
        if found.len() < 2 {
            return None;
        }
        let many = commands(found.len());
        let keys = shown(&keys);
        let (says, tone) = if found.iter().any(|row| row.clashes) {
            (
                format!("{many} have {keys}, and some of them can be meant at the same time."),
                Tone::Warning,
            )
        } else {
            (
                format!("{many} have {keys}. They never meet, each holds in a place of its own."),
                Tone::Info,
            )
        };
        Some((says, tone, vec!["Change the Keys".to_owned()]))
    }

    pub(super) fn hint(&self) -> (&str, Tone) {
        if self.taking.is_some() {
            return match self.first {
                Some(_) => ("Another key within a second makes it a sequence of two", Tone::Neutral),
                None => ("Press the new keys. Esc leaves them as they are", Tone::Neutral),
            };
        }
        if !self.says.0.is_empty() {
            return (&self.says.0, self.says.1);
        }
        if self.shown.is_empty() {
            return ("Press other keys, or type a name to look for commands", Tone::Neutral);
        }
        (
            "Enter gives the chosen command new keys, Delete takes them away. Press keys to see what is on them",
            Tone::Neutral,
        )
    }

    pub(super) fn places(&self, page: Rect) -> Places {
        let font = Font::ui();
        let wide = |said: &str, px: f32| font.measure(said, px).x.ceil() + line::THIN;
        let head = Rect::new(page.x, page.y, page.width, height::DIALOG);
        let in_head = |x: f32, wide: f32| Rect::new(x, head.center().y - height::BUTTON * 0.5, wide.max(0.0), height::BUTTON);
        let close = self
            .show_close
            .then(|| in_head(page.right() - space::EDGE - height::BUTTON, height::BUTTON));
        let end = close.map_or(page.right() - EDGE, |close| close.x - space::GAP);
        let room = width::SEARCH[1].min(page.width * 0.4).max(width::FIELD[0]);
        let field = in_head(end - room, room);
        let title = in_head(
            page.x + EDGE,
            parts::bold().measure(&self.title, text::HEAD).x.ceil() + line::THIN,
        );
        let mut x = title.right() + space::EDGE;
        let mut next = |said: &str| {
            let area = in_head(x, wide(said, text::SIDE));
            x = area.right() + wide(", ", text::SIDE) + space::HAIR;
            (area.right() <= field.x - space::GAP).then_some(area)
        };
        let set = next(&self.set).unwrap_or(Rect::ZERO);
        let changed = next(&self.changed_words());
        let clashes = next(&self.clash_words());

        let inside = (page.width - EDGE * 2.0).max(0.0);
        let columns = std::array::from_fn(|at| {
            let end = COLUMNS.get(at + 1).copied().unwrap_or(1.0);
            let x = page.x + EDGE + inside * COLUMNS[at];
            Rect::new(x, head.bottom(), inside * (end - COLUMNS[at]), height::BUTTON)
        });
        let hint = Rect::new(page.x, page.bottom() - height::BAR, page.width, height::BAR);
        let top = head.bottom() + height::BUTTON;
        let says = self.plate_says();
        let of_plate = if says.is_some() { PLATE + space::EDGE } else { 0.0 };
        let high = (hint.y - of_plate - top).clamp(0.0, (self.shown.len() as f32 * self.row).max(self.row));
        let list = Rect::new(page.x, top, page.width, high);
        let plate = says
            .as_ref()
            .map(|_| Rect::new(page.x + EDGE, list.bottom() + space::EDGE, inside, PLATE));
        let mut buttons = Vec::new();
        if let Some((plate, (_, _, names))) = plate.zip(says) {
            let mut end = plate.right() - space::EDGE;
            for name in names.iter().rev() {
                let wide = parts::button_width(&font, Face::text(name), Variant::Secondary);
                buttons.push(Rect::new(
                    end - wide,
                    plate.center().y - height::BUTTON * 0.5,
                    wide,
                    height::BUTTON,
                ));
                end -= wide + space::INNER;
            }
            buttons.reverse();
        }
        let has_own = self.count(|row| row.from == KeysFrom::Own) > 0;
        let put_back = has_own.then(|| {
            let wide = parts::button_width(&font, Face::text(PUT_BACK), Variant::Ghost);
            Rect::new(
                page.right() - space::EDGE - wide,
                hint.center().y - height::BUTTON * 0.5,
                wide,
                height::BUTTON,
            )
        });
        Places {
            close,
            title,
            set,
            changed,
            clashes,
            field,
            columns,
            list,
            plate,
            buttons,
            hint,
            put_back,
        }
    }

    /// The place of the shown row, wherever it is scrolled to.
    pub(super) fn row_place(&self, places: &Places, at: usize) -> Rect {
        let y = places.list.y + at as f32 * self.row - self.scroll;
        Rect::new(places.list.x, y, places.list.width, self.row)
    }

    /// The thumb of the scroll bar, if there is more than fits.
    pub(super) fn thumb(&self, list: Rect) -> Option<Rect> {
        let most = self.most(list);
        (most > 0.0).then(|| {
            let high = (list.height * list.height / (list.height + most))
                .max(height::BUTTON)
                .min(list.height);
            let y = list.y + (list.height - high) * (self.scroll / most).clamp(0.0, 1.0);
            let wide = control::TRACK + line::MARK;
            Rect::new(list.right() - wide - space::HAIR, y, wide, high)
        })
    }

    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let places = self.places(ctx.bounds);
        let over = self.pointer.filter(|_| ctx.hovered).and_then(|at| self.part_at(at));
        self.draw_head(ctx, &places, over);
        let (font, theme) = (ctx.font, ctx.theme);
        for (at, area) in places.columns.iter().enumerate() {
            let is_over = over == Some(Part::Column(at));
            let order = self.order.filter(|(by, _)| *by == at);
            let ink = if is_over || order.is_some() {
                theme.ink()
            } else {
                theme.quiet()
            };
            let end = parts::word(ctx.canvas, font, *area, NAMES[at], text::SIDE, ink);
            if let Some((_, from_end)) = order {
                let sign = if from_end { Icon::DOWN } else { Icon::UP };
                let place = Rect::new(end + space::TIGHT, area.y, icon::ARROW, area.height);
                parts::sign(ctx.canvas, place, sign, icon::ARROW, ink);
            }
        }
        let list = places.list;
        let first = (self.scroll / self.row) as usize;
        let last = ((self.scroll + list.height) / self.row).ceil() as usize;
        let pointed = self.pointer.filter(|_| ctx.hovered).and_then(|at| self.row_at(&places, at));
        ctx.canvas.clipped(list, |canvas| {
            for (at, &row) in self.shown.iter().enumerate().take(last).skip(first) {
                let area = self.row_place(&places, at);
                self.draw_row(canvas, font, theme, &places, area, row, (pointed == Some(at), over));
            }
            if self.shown.is_empty() {
                let area = Rect::new(places.columns[0].x, list.y, list.width, self.row);
                let says = match self.pressed {
                    Some(keys) => format!("Nothing is on {}", shown(&format_chord(keys))),
                    None => "No command has that name".to_owned(),
                };
                parts::word(canvas, font, area, &says, text::NAME, theme.quiet());
            }
            if let Some(thumb) = self.thumb(list) {
                let state = if self.held.is_some() { State::Pressed } else { State::Rest };
                parts::scroll(canvas, theme, thumb, state);
            }
        });
        if let Some((area, (says, tone, names))) = places.plate.zip(self.plate_says()) {
            let canvas = &mut *ctx.canvas;
            canvas.rounded_rect(area, theme.radius(corner::BUTTON), theme.field());
            let sign = if tone == Tone::Info { Icon::INFO } else { Icon::WARNING };
            let at = Rect::new(area.x + space::EDGE, area.y, icon::USUAL, area.height);
            parts::sign(canvas, at, sign, icon::USUAL, theme.ink_of(tone));
            let x = at.right() + space::GAP;
            let end = places.buttons.first().map_or(area.right(), |button| button.x) - space::GAP;
            let room = Rect::new(x, area.y, (end - x).max(0.0), area.height);
            parts::word(canvas, font, room, &says, text::NAME, theme.ink());
            for (at, (name, place)) in names.iter().zip(&places.buttons).enumerate() {
                let state = self.state(Part::Plate(at), over);
                parts::button(canvas, font, theme, *place, Face::text(name), Variant::Secondary, state);
                if self.question.as_ref().is_some_and(|question| question.answer == at) && ctx.focused {
                    parts::ring(canvas, theme, *place, theme.radius(corner::BUTTON));
                }
            }
        }
        let hint = places.hint;
        if self.shown.len() as f32 * self.row > list.height {
            parts::rule(ctx.canvas, theme, hint.x, hint.y, hint.width);
        }
        let (says, tone) = self.hint();
        let end = places.put_back.map_or(hint.right() - EDGE, |button| button.x - space::GAP);
        let x = hint.x + EDGE;
        let room = Rect::new(x, hint.y, (end - x).max(0.0), hint.height);
        parts::word(ctx.canvas, font, room, says, text::SIDE, theme.ink_of(tone));
        if let Some(area) = places.put_back {
            let state = self.state(Part::PutBackAll, over);
            parts::button(ctx.canvas, font, theme, area, Face::text(PUT_BACK), Variant::Ghost, state);
        }
    }

    fn state(&self, part: Part, over: Option<Part>) -> State {
        if self.armed == Some(part) && over == Some(part) {
            State::Pressed
        } else {
            State::over(over == Some(part))
        }
    }

    fn draw_head(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let (font, theme) = (ctx.font, ctx.theme);
        parts::word(ctx.canvas, parts::bold(), places.title, &self.title, text::HEAD, theme.ink());
        let typed = Wanted::read(self.field.text());
        let words = [
            (Some(places.set), self.set.clone(), None, false),
            (places.changed, self.changed_words(), Some(Part::Changed), typed.is_changed),
            (places.clashes, self.clash_words(), Some(Part::Clashes), typed.is_clash),
        ];
        let mut before: Option<Rect> = None;
        for (area, said, part, is_on) in words {
            let Some(area) = area.filter(|area| !area.is_empty()) else {
                continue;
            };
            if let Some(before) = before {
                let comma = Rect::new(before.right(), before.y, space::EDGE, before.height);
                parts::word(ctx.canvas, font, comma, ",", text::SIDE, theme.quiet());
            }
            let ink = match part {
                Some(_) if is_on => theme.chosen_ink(),
                Some(Part::Clashes) if self.count(|row| row.clashes) > 0 => theme.held(),
                Some(part) if over == Some(part) => theme.ink(),
                _ => theme.quiet(),
            };
            parts::word(ctx.canvas, font, area, &said, text::SIDE, ink);
            before = Some(area);
        }
        self.draw_field(ctx, places.field);
        if let Some(close) = places.close {
            let state = self.state(Part::Close, over);
            parts::button(ctx.canvas, font, theme, close, Face::icon(Icon::CLOSE), Variant::Ghost, state);
        }
        let head = places.columns[0].y;
        parts::rule(ctx.canvas, theme, ctx.bounds.x, head - line::THIN, ctx.bounds.width);
    }

    /// The search, or the keys that were pressed in it.
    fn draw_field(&self, ctx: &mut Paint<'_>, area: Rect) {
        let theme = ctx.theme;
        let is_over = ctx.hovered && self.pointer.is_some_and(|at| area.contains(at));
        let Some(keys) = self.pressed else {
            self.field.paint(&mut Paint {
                canvas: &mut *ctx.canvas,
                bounds: area,
                hovered: is_over,
                focused: ctx.focused && self.taking.is_none(),
                ..*ctx
            });
            return;
        };
        let canvas = &mut *ctx.canvas;
        parts::field(canvas, theme, area, true, State::over(is_over));
        if ctx.focused && self.taking.is_none() {
            canvas.stroke_rect(area, theme.radius(corner::FIELD), line::THIN, theme.accent);
        }
        let sign = Rect::new(area.x + space::NEAR, area.y, icon::USUAL, area.height);
        parts::sign(canvas, sign, Icon::KEYS, icon::USUAL, theme.quiet());
        let x = sign.right() + space::NEAR;
        let room = Rect::new(x, area.y, (area.right() - space::INNER - x).max(0.0), area.height);
        let begin = parts::word_at_end(canvas, ctx.font, room, "pressed", text::SIDE, theme.quiet());
        let words = Rect::new(x, area.y, (begin - space::INNER - x).max(0.0), area.height);
        parts::word(canvas, ctx.font, words, &shown(&format_chord(keys)), text::NAME, theme.ink());
    }

    #[expect(clippy::too_many_arguments, reason = "all of it is one row")]
    fn draw_row(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        places: &Places,
        area: Rect,
        at: usize,
        (is_over, over): (bool, Option<Part>),
    ) {
        let row = &self.rows[at];
        let is_chosen = self.chosen == Some(at);
        let ground = Rect::new(area.x + space::NEAR, area.y, area.width - space::NEAR * 2.0, area.height);
        parts::row(canvas, theme, ground, is_chosen, f32::from(is_over));
        let [name, keys, place, from] = places
            .columns
            .map(|column| Rect::new(column.x, area.y, column.width - space::GAP, area.height));
        let end = parts::word(canvas, font, name, &row.name, text::NAME, theme.ink()) + space::GAP;
        let behind = Rect::new(end, area.y, (name.right() - end).max(0.0), area.height);
        parts::word(canvas, font, behind, &self.says_behind(row), text::SIDE, theme.quiet());
        if self.taking == Some(at) {
            self.draw_taking(canvas, font, theme, keys);
        } else {
            let mut x = keys.x;
            let end = places.pencil(area).x - space::TIGHT;
            for on in &row.keys {
                let on = shown(on);
                let wide = parts::keys_width(font, &on);
                if x + wide > end {
                    break;
                }
                parts::keys(canvas, font, theme, x + wide, area.center().y, &on);
                x += wide + space::TIGHT;
            }
            if row.keys.is_empty() && is_chosen && row.fixed.is_none() {
                parts::word(canvas, font, keys, "none, Enter gives it some", text::SIDE, theme.quiet());
            } else if is_over && row.fixed.is_none() {
                let state = self.state(Part::Edit(at), over);
                parts::button(
                    canvas,
                    font,
                    theme,
                    places.pencil(area),
                    Face::icon(Icon::EDIT),
                    Variant::Ghost,
                    state,
                );
            }
        }
        let everywhere = if row.keys.is_empty() { "" } else { "everywhere" };
        let says = if row.place.is_empty() { everywhere } else { &row.place };
        let ink = if row.clashes { theme.held() } else { theme.quiet() };
        parts::word(canvas, font, place, says, text::SIDE, ink);
        let ink = if row.from == KeysFrom::Own {
            theme.chosen_ink()
        } else {
            theme.quiet()
        };
        parts::word(canvas, font, from, self.from(row), text::SIDE, ink);
    }

    /// The group of a command, and the name in another program it was found by.
    pub(super) fn says_behind(&self, row: &Shortcut) -> String {
        let typed = Wanted::read(self.field.text());
        let has = |text: &str, word: &String| text.to_lowercase().contains(word);
        let own = |word: &String| has(&row.name, word) || has(&row.group, word) || row.keys.iter().any(|keys| has(keys, word));
        let missing = typed.words.iter().find(|word| !own(word));
        match missing.and_then(|word| row.also.iter().find(|name| has(name, word))) {
            Some(name) if self.pressed.is_none() => format!("{}, also called {name}", row.group),
            _ => row.group.clone(),
        }
    }

    /// The field in place of the keys of a row that gets new ones.
    fn draw_taking(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, keys: Rect) {
        let high = height::CHIP.min(keys.height);
        let area = Rect::new(keys.x - space::NEAR, keys.center().y - high * 0.5, keys.width, high);
        parts::field(canvas, theme, area, true, State::Rest);
        canvas.stroke_rect(area, theme.radius(corner::FIELD), line::THIN, theme.accent);
        let room = Rect::new(keys.x, area.y, (area.width - space::NEAR * 2.0).max(0.0), area.height);
        match self.first {
            Some((first, _)) => {
                let said = format!("{} ...", shown(&format_key_stroke(first)));
                parts::word(canvas, font, room, &said, text::SIDE, theme.ink());
            }
            None => {
                parts::word(canvas, font, room, "Press the keys", text::SIDE, theme.quiet());
            }
        }
    }
}

const PUT_BACK: &str = "Put Back All Defaults";
