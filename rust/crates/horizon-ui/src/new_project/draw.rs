//! Where the parts of the form are and how they look.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::{OptionValue, Part, ProjectForm, ProjectLanguage, ProjectType, SaysOf, Thumbnail};
use crate::dialogs::{wrap_code, wrap_lines};
use crate::fuzzy::fuzzy_runs;
use crate::lists::cover;
use crate::look::parts::{self, Face};
use crate::look::{Icon, State, Variant, corner, height, icon, line, space, text};
use crate::theme::Tone;
use crate::{Paint, Theme, Widget};

/// The room at the sides, and how high a line with the name of a group is.
const EDGE: f32 = space::STEP;
pub(super) const HEADING: f32 = height::BUTTON;
/// The least width of a column, on the first page, for types and for types with a thumbnail.
const COLUMNS: [f32; 3] = [270.0, 180.0, 226.0];
const MOST_COLUMNS: usize = 3;
/// How high a row with two lines is, how large the sign before it, and the thumbnail of a type.
const ROW: f32 = 54.0;
const TYPE: f32 = 46.0;
const SIGN: f32 = 36.0;
const THUMB: Vec2 = Vec2::new(80.0, 48.0);
/// The share of the width for what the chosen type is, and its bounds.
const ASIDE: f32 = 0.344;
const ASIDE_WIDTH: [f32; 2] = [260.0, 392.0];
/// How wide the names before the fields and before the facts are.
const LABEL: f32 = 92.0;
const FACT: f32 = 66.0;
const FIELD: [f32; 2] = [180.0, 380.0];
/// The line below the name, for the word that files and code have for it. It keeps its room, so that nothing jumps while a name
/// is typed.
const WORD: f32 = height::BADGE + space::TIGHT;
const WORD_SAYS: &str = "Identifier";
/// A line of text in the panel at the right.
const LINE: f32 = 20.0;
const CODE_LINE: f32 = 19.0;
/// The share of its width that the large thumbnail is high.
const LARGE: f32 = 0.46;

#[derive(Default)]
pub(super) struct Places {
    pub parts: Vec<(Part, Rect)>,
    /// What scrolls, and how high all of it is.
    pub list: Rect,
    pub content: f32,
    groups: Vec<(String, Rect)>,
    title: Rect,
    aside: Rect,
    fields: Rect,
    /// Before the word for files and code.
    word_says: Option<Rect>,
    /// Below the folder, or beside it, how it is with it.
    says: Rect,
    /// A tool that isn't there, or why it didn't work.
    pub(super) plate: Option<Rect>,
    more: Option<Rect>,
    foot: Rect,
}

impl Places {
    pub fn area_of(&self, part: Part) -> Option<Rect> {
        self.parts.iter().find(|(there, _)| *there == part).map(|(_, area)| *area)
    }

    pub fn part_at(&self, at: Vec2) -> Option<Part> {
        let is_there = |(part, area): &&(Part, Rect)| {
            let scrolls = matches!(part, Part::Row(_) | Part::Type(_));
            area.contains(at) && (!scrolls || self.list.contains(at))
        };
        self.parts.iter().find(is_there).map(|(part, _)| *part)
    }
}

/// The words of the panel at the right, in lines.
struct Told {
    says: Vec<String>,
    facts: Vec<(usize, Vec<String>)>,
    download: Option<(Vec<String>, Vec<String>, Vec<String>)>,
    later: Vec<String>,
}

impl ProjectForm {
    fn button_wide(font: &Font, face: Face<'_>, variant: Variant) -> f32 {
        parts::button_width(font, face, variant).max(72.0)
    }

    pub(super) fn create_says(&self) -> &'static str {
        let loads = self.chosen_type().is_some_and(|one| one.download.is_some());
        if loads { "Download and Create" } else { "Create" }
    }

    fn create_face(&self) -> Face<'static> {
        Face::text(self.create_says()).with_keys("Enter")
    }

    pub(super) fn cancel_says(&self) -> &'static str {
        if self.progress.is_some() { "Stop" } else { "Cancel" }
    }

    pub(super) fn places(&self, page: Rect) -> Places {
        let font = &Font::ui();
        let mut places = Places::default();
        let head = Rect::new(page.x, page.y, page.width, height::DIALOG);
        let middle = |x: f32, wide: f32, row: Rect| Rect::new(x, row.center().y - height::BUTTON * 0.5, wide, height::BUTTON);
        places.parts.push((Part::Close, middle(page.right() - space::GAP - height::BUTTON, height::BUTTON, head)));
        let foot = Rect::new(page.x, page.bottom() - height::FOOT, page.width, height::FOOT);
        places.foot = foot;
        let mut x = page.x + EDGE;
        if self.language.is_some() {
            places.parts.push((Part::Back, middle(page.x + space::GAP, height::BUTTON, head)));
            x = page.x + space::GAP + height::BUTTON + space::GAP;
        }
        places.title = Rect::new(x, head.y, (page.right() - height::DIALOG - x).max(0.0), head.height);
        let mut end = foot.right() - EDGE;
        if self.language.is_some() && self.progress.is_none() {
            let wide = Self::button_wide(font, self.create_face(), Variant::Primary);
            places.parts.push((Part::Create, middle(end - wide, wide, foot)));
            end -= wide + space::INNER;
        }
        let wide = Self::button_wide(font, Face::text(self.cancel_says()), Variant::Secondary);
        places.parts.push((Part::Cancel, middle(end - wide, wide, foot)));
        end -= wide + space::INNER;
        if self.has_output && (self.progress.is_some() || self.failed.is_some()) {
            let wide = Self::button_wide(font, Face::text("Show Output"), Variant::Ghost);
            places.parts.push((Part::Output, middle(end - wide, wide, foot)));
        }
        let body = Rect::new(page.x, head.bottom(), page.width, (foot.y - head.bottom()).max(0.0));
        if self.language.is_some() {
            self.place_types(&mut places, body, font);
        } else {
            self.place_languages(&mut places, body);
        }
        places
    }

    fn place_languages(&self, places: &mut Places, body: Rect) {
        let search = Rect::new(body.x + EDGE, body.y + space::EDGE, (body.width - EDGE * 2.0).max(0.0), height::STRIP);
        places.parts.push((Part::Search, search));
        let top = search.bottom() + space::INNER;
        places.list = Rect::new(body.x, top, body.width, (body.bottom() - top).max(0.0));
        let groups: Vec<(&str, usize)> = if self.is_searching() {
            vec![("", self.found.len())]
        } else if self.used == 0 {
            vec![("All", self.found.len())]
        } else {
            vec![("Recent", self.used), ("All", self.found.len().saturating_sub(self.used))]
        };
        let columns = if self.is_searching() { 1 } else { MOST_COLUMNS };
        self.place_grid(places, groups.into_iter().map(|(name, count)| (name.to_owned(), count)).collect(), (COLUMNS[0], columns, ROW), Part::Row);
    }

    /// Puts so many cells below the name of each group, from left to right.
    fn place_grid(&self, places: &mut Places, groups: Vec<(String, usize)>, (least, most, high): (f32, usize, f32), part: fn(usize) -> Part) {
        let list = places.list;
        let room = (list.width - space::GAP * 2.0).max(1.0);
        let columns = ((room / least) as usize).clamp(1, most);
        let wide = room / columns as f32;
        let (mut y, mut at) = (list.y - self.scroll, 0);
        let begin = y;
        for (name, count) in groups {
            if count == 0 {
                continue;
            }
            if !name.is_empty() {
                places.groups.push((name, Rect::new(list.x + EDGE, y, room, HEADING)));
                y += HEADING;
            }
            for cell in 0..count {
                let (column, row) = (cell % columns, cell / columns);
                let area = Rect::new(list.x + space::GAP + column as f32 * wide, y + row as f32 * high, wide - space::TIGHT, high - space::HAIR);
                places.parts.push((part(at), area));
                at += 1;
            }
            y += count.div_ceil(columns) as f32 * high + space::INNER;
        }
        places.content = y - begin;
    }

    fn place_types(&self, places: &mut Places, body: Rect, font: &Font) {
        let Some(language) = self.chosen_language() else { return };
        let wide = (body.width * ASIDE).clamp(ASIDE_WIDTH[0], ASIDE_WIDTH[1]).min(body.width * 0.5).round();
        places.aside = Rect::new(body.right() - wide, body.y, wide, body.height);
        let main = Rect::new(body.x, body.y, body.width - wide, body.height);
        let mut bottom = main.bottom();
        let options = self.options_now();
        if !options.is_empty() {
            let high = height::HEAD + if self.more { options.len() as f32 * (height::BUTTON + space::INNER) + space::INNER } else { 0.0 };
            let more = Rect::new(main.x, bottom - high, main.width, high);
            places.more = Some(more);
            places.parts.push((Part::More, Rect::new(more.x, more.y, more.width, height::HEAD)));
            if self.more {
                self.place_options(places, more);
            }
            bottom = more.y;
        }
        let refuses = !self.place.says.is_empty() && self.place.refuses;
        let rows = if refuses { 3.0 } else { 2.0 };
        let high = rows * (height::BUTTON + space::NEAR) + space::EDGE * 2.0 - space::NEAR * 2.0 + WORD;
        let fields = Rect::new(main.x, bottom - high, main.width, high);
        places.fields = fields;
        let browse = Self::button_wide(font, Face::text("Browse..."), Variant::Secondary);
        let x = fields.x + EDGE + LABEL;
        let room = (fields.right() - EDGE - x - browse - space::GAP).clamp(0.0, FIELD[1]).max(FIELD[0].min(fields.width * 0.4));
        // Between the name and the rest is the line with the word.
        let row = |at: f32| {
            let down = if at > 0.0 { WORD - space::NEAR + at * (height::BUTTON + space::NEAR) } else { 0.0 };
            Rect::new(x, fields.y + space::EDGE + down, room, height::BUTTON)
        };
        places.parts.push((Part::Name, row(0.0)));
        if self.shows_word() {
            let says = font.measure(WORD_SAYS, text::SMALL).x.ceil();
            let line = Rect::new(x + space::INNER, row(0.0).bottom() + space::HAIR, says, height::BADGE);
            let from = line.right() + space::TIGHT;
            places.word_says = Some(line);
            places.parts.push((Part::Word, Rect::new(from, line.y, (row(0.0).right() - from).max(0.0), line.height)));
        }
        places.parts.push((Part::Folder, row(1.0)));
        let button = Rect::new(row(1.0).right() + space::GAP, row(1.0).y, browse, height::BUTTON);
        places.parts.push((Part::Browse, button));
        let after = button.right() + space::GAP;
        places.says = if refuses {
            Rect::new(x, row(2.0).y, (fields.right() - EDGE - x).max(0.0), height::BUTTON)
        } else {
            Rect::new(after, button.y, (fields.right() - EDGE - after).max(0.0), height::BUTTON)
        };
        if let Some(instead) = self.instead_says().filter(|_| refuses) {
            let wide = Self::button_wide(font, Face::text(&instead), Variant::Secondary).min(places.says.width);
            let area = Rect::new(places.says.right() - wide, places.says.y, wide, height::BUTTON);
            places.says.width = (area.x - space::GAP - places.says.x).max(0.0);
            places.parts.push((Part::Instead, area));
        }
        bottom = fields.y;
        if self.failed.is_some() || self.progress.is_some() || language.missing.is_some() {
            let high = LINE * 2.0 + space::GAP * 2.0;
            let plate = Rect::new(main.x + EDGE, bottom - high - space::GAP, (main.width - EDGE * 2.0).max(0.0), high);
            places.plate = Some(plate);
            if self.failed.is_none()
                && self.progress.is_none()
                && let Some(missing) = &language.missing
            {
                let wide = Self::button_wide(font, Face::text(&missing.button), Variant::Secondary);
                let area = Rect::new(plate.right() - space::GAP - wide, plate.center().y - height::BUTTON * 0.5, wide, height::BUTTON);
                places.parts.push((Part::GetTool, area));
            }
            bottom = plate.y - space::GAP;
        }
        let top = main.y + space::INNER;
        places.list = Rect::new(main.x, top, main.width, (bottom - top).max(0.0));
        let mut groups: Vec<(String, usize)> = Vec::new();
        for one in &language.types {
            match groups.last_mut().filter(|(name, _)| *name == one.group) {
                Some((_, count)) => *count += 1,
                None => groups.push((one.group.clone(), 1)),
            }
        }
        let has_thumbs = language.types.iter().any(|one| one.thumbnail.is_some());
        let cell = if has_thumbs { (COLUMNS[2], MOST_COLUMNS, THUMB.y + space::GAP) } else { (COLUMNS[1], MOST_COLUMNS, TYPE) };
        self.place_grid(places, groups, cell, Part::Type);
        if let Some(download) = self.chosen_type().and_then(|one| one.download.as_ref())
            && !download.commands.is_empty()
        {
            let code = self.code_area(places.aside, font);
            places.parts.push((Part::Copy, Rect::new(code.right() - height::BUTTON, code.y, height::BUTTON, height::BUTTON)));
        }
    }

    fn place_options(&self, places: &mut Places, more: Rect) {
        let mut y = more.y + height::HEAD;
        let x = more.x + EDGE + LABEL;
        let room = (more.right() - EDGE - x).clamp(0.0, FIELD[1]);
        for (at, option) in self.options_now().into_iter().enumerate() {
            let area = Rect::new(x, y, room, height::BUTTON);
            if let OptionValue::Choice(names, _) = &option.value {
                let wide = room / names.len().max(1) as f32;
                let one = |name: usize| Rect::new(area.x + name as f32 * wide, y, wide, height::BUTTON);
                places.parts.extend((0..names.len()).map(|name| (Part::OptionName(at, name), one(name))));
            }
            places.parts.push((Part::Option(at), area));
            y += height::BUTTON + space::INNER;
        }
    }

    pub(super) fn instead_says(&self) -> Option<String> {
        let folder = self.place.instead.as_ref()?;
        let name = std::path::Path::new(folder).file_name()?.to_string_lossy();
        Some(format!("Use {name}"))
    }

    fn told(&self, one: &ProjectType, wide: f32, font: &Font) -> Told {
        let room = wide - EDGE * 2.0;
        let facts = one.facts.iter().enumerate().map(|(at, fact)| {
            let keys = if fact.keys.is_empty() { 0.0 } else { parts::keys_width(font, &fact.keys) + space::INNER };
            (at, wrap_lines(font, &fact.says, text::SIDE, room - FACT - keys))
        });
        let download = one.download.as_ref().map(|download| {
            let code = wrap_code(&Font::mono(), &download.commands, text::SMALL, room - space::GAP * 2.0 - height::BUTTON);
            (wrap_lines(font, &download.says, text::SIDE, room), code, wrap_lines(font, &download.warns, text::SIDE, room))
        });
        Told { says: wrap_lines(font, &one.says, text::NAME, room), facts: facts.collect(), download, later: wrap_lines(font, &one.later, text::SIDE, room) }
    }

    /// How high the words about a download, or about what comes later, are at the foot of the panel.
    fn below_files(told: &Told) -> f32 {
        let mut high = 0.0;
        if let Some((says, code, warns)) = &told.download {
            high += LINE + (says.len() + warns.len()) as f32 * LINE + space::NEAR * 2.0;
            if !code.is_empty() {
                high += code.len() as f32 * CODE_LINE + space::GAP * 2.0;
            }
        }
        if !told.later.is_empty() {
            high += told.later.len() as f32 * LINE + space::GAP;
        }
        high
    }

    /// The ground of the commands in the panel at the right.
    fn code_area(&self, aside: Rect, font: &Font) -> Rect {
        let Some(one) = self.chosen_type() else { return Rect::ZERO };
        let told = self.told(one, aside.width, font);
        let Some((says, code, _)) = &told.download else { return Rect::ZERO };
        let top = aside.bottom() - space::EDGE - Self::below_files(&told) + LINE + says.len() as f32 * LINE + space::NEAR;
        Rect::new(aside.x + EDGE, top, aside.width - EDGE * 2.0, code.len() as f32 * CODE_LINE + space::GAP * 2.0)
    }

    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let page = ctx.bounds;
        let places = self.places(page);
        let (font, theme) = (ctx.font, ctx.theme);
        let over = self.pointer.filter(|_| ctx.hovered).and_then(|at| self.part_at(at));
        let state = |part: Part| if self.armed == Some(part) && over == Some(part) { State::Pressed } else { State::over(over == Some(part)) };
        self.draw_head(ctx, &places);
        for (part, sign) in [(Part::Close, Icon::CLOSE), (Part::Back, Icon::ARROW_LEFT)] {
            if let Some(area) = places.area_of(part) {
                parts::button(ctx.canvas, font, theme, area, Face::icon(sign), Variant::Ghost, state(part));
            }
        }
        parts::rule(ctx.canvas, theme, page.x, page.y + height::DIALOG - line::THIN, page.width);
        if self.language.is_some() {
            self.draw_types(ctx, &places, over);
        } else {
            self.draw_languages(ctx, &places, over);
        }
        parts::rule(ctx.canvas, theme, places.foot.x, places.foot.y, places.foot.width);
        self.draw_foot(ctx, &places);
        let instead = self.instead_says();
        let missing = self.chosen_language().and_then(|one| one.missing.as_ref()).map(|missing| missing.button.as_str());
        let create = if self.can_create() { state(Part::Create) } else { State::Off };
        for (part, face, variant, state) in [
            (Part::Cancel, Face::text(self.cancel_says()), Variant::Secondary, state(Part::Cancel)),
            (Part::Output, Face::text("Show Output"), Variant::Ghost, state(Part::Output)),
            (Part::Browse, Face::text("Browse..."), Variant::Secondary, state(Part::Browse)),
            (Part::Instead, Face::text(instead.as_deref().unwrap_or_default()), Variant::Secondary, state(Part::Instead)),
            (Part::GetTool, Face::text(missing.unwrap_or_default()), Variant::Secondary, state(Part::GetTool)),
            (Part::Copy, Face::icon(Icon::named("copy").unwrap_or(Icon::FILES)), Variant::Ghost, state(Part::Copy)),
            (Part::Create, self.create_face(), Variant::Primary, create),
        ] {
            if let Some(area) = places.area_of(part) {
                parts::button(ctx.canvas, font, theme, area, face, variant, state);
            }
        }
        if ctx.focus_visible()
            && !self.is_field(self.has_keyboard)
            && let Some(area) = places.area_of(self.has_keyboard)
        {
            let area = if self.has_keyboard == Part::More { area.expand(-space::TIGHT) } else { area };
            parts::ring(ctx.canvas, theme, area, theme.radius(corner::BUTTON));
        }
    }

    fn draw_head(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (font, theme) = (ctx.font, ctx.theme);
        let end = parts::word(ctx.canvas, parts::bold(), places.title, "New Project", text::HEAD, theme.ink());
        if let Some(language) = self.chosen_language() {
            let mut x = end + space::EDGE;
            if !language.letters.is_empty() {
                let sign = Rect::new(x, places.title.center().y - height::CHIP * 0.5, height::CHIP + space::TIGHT, height::CHIP);
                Self::draw_sign(ctx.canvas, theme, sign, language, text::SMALL - 1.0);
                x = sign.right() + space::INNER;
            }
            let room = Rect::new(x, places.title.y, (places.title.right() - x).max(0.0), places.title.height);
            parts::word(ctx.canvas, font, room, &language.name, text::NAME, theme.ink());
        }
    }

    fn draw_sign(canvas: &mut Canvas, theme: &Theme, area: Rect, language: &ProjectLanguage, px: f32) {
        canvas.rounded_rect(area, theme.radius(corner::BUTTON), theme.field());
        if language.letters.is_empty() {
            parts::sign(canvas, area, Icon::FOLDER, icon::USUAL, theme.quiet());
        } else {
            parts::word_in_middle(canvas, &Font::mono(), area, &language.letters, px, language.ink.unwrap_or_else(|| theme.ink()));
        }
    }

    /// A name with the letters that were typed in the accent. Answers with nothing, the name ends where it must.
    fn draw_found(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, area: Rect, name: &str) {
        let shown = parts::fit(font, name, text::NAME, area.width);
        parts::word(canvas, font, area, &shown, text::NAME, theme.ink());
        let typed = self.search.text().trim();
        if typed.is_empty() || shown != name {
            return;
        }
        for (from, to) in fuzzy_runs(name, typed) {
            let x = area.x + font.measure(&name[..from], text::NAME).x;
            parts::word(canvas, font, Rect::new(x, area.y, area.right() - x, area.height), &name[from..to], text::NAME, theme.chosen_ink());
        }
    }

    fn draw_languages(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let (font, theme) = (ctx.font, ctx.theme);
        self.draw_field(ctx, places, Part::Search, over);
        ctx.canvas.clipped(places.list, |canvas| {
            for (name, area) in &places.groups {
                parts::word(canvas, font, *area, name, text::SIDE, theme.quiet());
            }
            for (part, area) in &places.parts {
                let Part::Row(at) = *part else { continue };
                let Some(found) = self.found.get(at) else { continue };
                if area.bottom() < places.list.y || area.y > places.list.bottom() {
                    continue;
                }
                let language = &self.languages[found.language];
                parts::row(canvas, theme, *area, self.at == Some(at), if over == Some(*part) { 1.0 } else { 0.0 });
                let sign = Rect::new(area.x + space::INNER, area.center().y - SIGN * 0.5, SIGN, SIGN);
                Self::draw_sign(canvas, theme, sign, language, text::SMALL);
                let x = sign.right() + space::EDGE;
                let mut room = Rect::new(x, area.y + space::NEAR, (area.right() - space::GAP - x).max(0.0), (area.height - space::NEAR * 2.0) * 0.5);
                let of_type = found.of_type.map(|at| &language.types[at]);
                if of_type.is_none() && !language.state.is_empty() {
                    let begin = parts::word_at_end(canvas, font, Rect { y: area.y, height: area.height, ..room }, &language.state, text::SIDE, theme.ink_of(language.tone));
                    room.width = (begin - space::INNER - x).max(0.0);
                }
                let below = Rect { y: room.bottom(), ..room };
                let says = of_type.map_or_else(|| language.about.clone(), |one| format!("{}, {}", language.name, one.about.to_lowercase()));
                self.draw_found(canvas, font, theme, room, of_type.map_or(&language.name, |one| &one.name));
                parts::word(canvas, font, below, &says, text::SIDE, theme.quiet());
            }
            if self.found.is_empty() {
                let area = Rect::new(places.list.x + EDGE, places.list.y, places.list.width - EDGE * 2.0, ROW);
                let says = format!("No results for {}. Press Esc to clear.", self.search.text().trim());
                parts::word(canvas, font, area, &says, text::NAME, theme.quiet());
            }
        });
        self.draw_scroll(ctx, places);
    }

    fn draw_scroll(&self, ctx: &mut Paint<'_>, places: &Places) {
        let list = places.list;
        if places.content <= list.height || list.height <= 0.0 {
            return;
        }
        let high = (list.height * list.height / places.content).max(height::BADGE);
        let way = self.scroll / (places.content - list.height) * (list.height - high);
        let thumb = Rect::new(list.right() - space::NEAR, list.y + way, space::TIGHT, high);
        parts::scroll(ctx.canvas, ctx.theme, thumb, State::Rest);
    }

    /// A line to write in, with the keyboard or without.
    fn draw_field(&self, ctx: &mut Paint<'_>, places: &Places, part: Part, over: Option<Part>) {
        let Some(area) = places.area_of(part) else { return };
        let field = match part {
            Part::Search => &self.search,
            Part::Name => &self.name,
            Part::Word => &self.word,
            Part::Folder => &self.folder,
            _ => match self.line_of(part).and_then(|id| self.lines.get(id)) {
                Some(line) => line,
                None => return,
            },
        };
        let is_meant = match self.place.of {
            SaysOf::Folder => part == Part::Folder,
            SaysOf::Name => part == Part::Name,
            SaysOf::Word => part == Part::Word,
        };
        let refuses = is_meant && self.place.refuses;
        if part == Part::Word {
            let has_keyboard = ctx.focused && self.has_keyboard == part && self.progress.is_none();
            let state = if has_keyboard { State::Pressed } else { State::over(over == Some(part)) };
            parts::field(ctx.canvas, ctx.theme, area, false, state);
        }
        field.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            bounds: area,
            hovered: over == Some(part),
            focused: ctx.focused && self.has_keyboard == part && self.progress.is_none(),
            enabled: ctx.enabled && self.progress.is_none(),
            ..*ctx
        });
        if refuses {
            ctx.canvas.stroke_rect(area, ctx.theme.radius(corner::FIELD), line::THIN, ctx.theme.wrong());
        }
    }

    fn draw_types(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let (font, theme) = (ctx.font, ctx.theme);
        let Some(language) = self.chosen_language() else { return };
        ctx.canvas.clipped(places.list, |canvas| {
            for (name, area) in &places.groups {
                parts::word(canvas, font, *area, name, text::SIDE, theme.quiet());
            }
            for (part, area) in &places.parts {
                let Part::Type(at) = *part else { continue };
                let one = &language.types[at];
                parts::row(canvas, theme, *area, self.chosen == at, if over == Some(*part) { 1.0 } else { 0.0 });
                let mut x = area.x + space::INNER;
                if let Some(thumbnail) = &one.thumbnail {
                    let thumb = Rect::new(area.x + space::TIGHT, area.center().y - THUMB.y * 0.5, THUMB.x, THUMB.y);
                    Self::draw_thumbnail(canvas, theme, thumb, thumbnail, text::SMALL);
                    x = thumb.right() + space::GAP;
                }
                let high = LINE - line::THIN;
                let room = Rect::new(x, area.center().y - high, (area.right() - space::NEAR - x).max(0.0), high);
                parts::word(canvas, font, room, &one.name, text::NAME, theme.ink());
                parts::word(canvas, font, Rect { y: room.bottom(), ..room }, &one.about, text::SIDE, theme.quiet());
            }
        });
        self.draw_scroll(ctx, places);
        self.draw_plate(ctx, places, language);
        self.draw_fields(ctx, places, over);
        self.draw_options(ctx, places, over);
        self.draw_aside(ctx, places.aside);
    }

    fn draw_thumbnail(canvas: &mut Canvas, theme: &Theme, area: Rect, thumbnail: &Thumbnail, px: f32) {
        canvas.rounded_rect(area, theme.radius(corner::FIELD), theme.field());
        match thumbnail {
            Thumbnail::Image(image) => canvas.clipped(area, |canvas| cover(canvas, area, image)),
            Thumbnail::Letters(letters) => parts::word_in_middle(canvas, &Font::mono(), area, letters, px, theme.quiet()),
        }
    }

    /// What is in the way: why it didn't work, how far it is, or a tool that isn't there.
    fn draw_plate(&self, ctx: &mut Paint<'_>, places: &Places, language: &ProjectLanguage) {
        let Some(area) = places.plate else { return };
        let (font, theme) = (ctx.font, ctx.theme);
        ctx.canvas.rounded_rect(area, theme.radius(corner::BUTTON), theme.field());
        let end = places.area_of(Part::GetTool).map_or(area.right(), |button| button.x) - space::GAP;
        let mut x = area.x + space::EDGE;
        let line_at = |x: f32, row: f32| Rect::new(x, area.y + space::GAP + row * LINE, (end - x).max(0.0), LINE);
        if let Some(progress) = &self.progress {
            parts::word(ctx.canvas, font, line_at(x, 0.0), &progress.title, text::NAME, theme.ink());
            if let Some(share) = progress.share {
                parts::word_at_end(ctx.canvas, font, line_at(x, 0.0), &format!("{:.0} %", share * 100.0), text::SIDE, theme.quiet());
            }
            parts::word(ctx.canvas, &Font::mono(), line_at(x, 1.0), &progress.says, text::SMALL, theme.quiet());
            let track = Rect::new(area.x + space::INNER, area.bottom() - space::TIGHT, area.width - space::INNER * 2.0, line::MARK);
            parts::progress(ctx.canvas, theme, track, progress.share, self.beat);
            return;
        }
        let (sign, tone, title, says) = match (&self.failed, &language.missing) {
            (Some((title, says)), _) => (Icon::ERROR, Tone::Danger, title, says),
            (None, Some(missing)) => (Icon::WARNING, Tone::Warning, &missing.title, &missing.says),
            (None, None) => return,
        };
        parts::sign(ctx.canvas, Rect::new(x, line_at(x, 0.0).y, icon::USUAL, LINE), sign, icon::USUAL, theme.ink_of(tone));
        x += icon::USUAL + space::GAP;
        parts::word(ctx.canvas, font, line_at(x, 0.0), title, text::NAME, theme.ink());
        parts::word(ctx.canvas, font, line_at(x, 1.0), says, text::SIDE, theme.quiet());
    }

    fn draw_fields(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let (font, theme) = (ctx.font, ctx.theme);
        parts::rule(ctx.canvas, theme, places.fields.x, places.fields.y, places.fields.width);
        for (part, name) in [(Part::Name, "Name"), (Part::Folder, "Folder")] {
            if let Some(area) = places.area_of(part) {
                let label = Rect::new(places.fields.x + EDGE, area.y, LABEL, area.height);
                parts::word(ctx.canvas, font, label, name, text::NAME, theme.quiet());
                self.draw_field(ctx, places, part, over);
            }
        }
        if let Some(area) = places.word_says {
            parts::word(ctx.canvas, font, area, WORD_SAYS, text::SMALL, theme.quiet());
            self.draw_field(ctx, places, Part::Word, over);
        }
        parts::word(ctx.canvas, font, places.says, &self.place.says, text::SIDE, theme.ink_of(self.place.tone));
    }

    fn draw_options(&self, ctx: &mut Paint<'_>, places: &Places, over: Option<Part>) {
        let Some(area) = places.more else { return };
        let (font, theme) = (ctx.font, ctx.theme);
        parts::rule(ctx.canvas, theme, area.x, area.y, area.width);
        let head = Rect::new(area.x + EDGE, area.y, (area.width - EDGE * 2.0).max(0.0), height::HEAD);
        let ink = if over == Some(Part::More) { theme.ink() } else { theme.quiet() };
        let sign = if self.more { Icon::DOWN } else { Icon::RIGHT };
        parts::sign(ctx.canvas, Rect::new(head.x, head.y, icon::ARROW, head.height), sign, icon::ARROW, ink);
        let room = Rect::new(head.x + icon::ARROW + space::INNER, head.y, (head.width - icon::ARROW - space::INNER).max(0.0), head.height);
        let end = parts::word(ctx.canvas, font, room, "More", text::NAME, theme.ink());
        let options = self.options_now();
        if !self.more {
            let short: Vec<_> = options.iter().map(|option| option.short.as_str()).filter(|short| !short.is_empty()).collect();
            let rest = Rect::new(end + space::GAP, room.y, (room.right() - end - space::GAP).max(0.0), room.height);
            parts::word_at_end(ctx.canvas, font, rest, &short.join(", "), text::SIDE, theme.quiet());
            return;
        }
        let pointer = self.pointer.filter(|_| ctx.hovered);
        for (at, option) in options.into_iter().enumerate() {
            let Some(area) = places.area_of(Part::Option(at)) else { continue };
            let label = Rect::new(head.x, area.y, LABEL, area.height);
            parts::word(ctx.canvas, font, label, &option.name, text::NAME, theme.quiet());
            match &option.value {
                OptionValue::Switch(on) => {
                    let place = Rect::new(area.x, area.y, crate::look::control::SWITCH[0], area.height);
                    parts::switch(ctx.canvas, theme, place, Some(*on), State::over(over == Some(Part::Option(at))));
                }
                OptionValue::Choice(names, chosen) => {
                    let names: Vec<_> = names.iter().map(String::as_str).collect();
                    parts::segments(ctx.canvas, font, theme, area, &names, Some(*chosen), pointer);
                }
                OptionValue::Text(_) => self.draw_field(ctx, places, Part::Option(at), over),
                OptionValue::Says(says) => {
                    parts::word(ctx.canvas, font, area, says, text::NAME, theme.ink());
                }
            }
        }
    }

    fn draw_aside(&self, ctx: &mut Paint<'_>, aside: Rect) {
        let Some(one) = self.chosen_type() else { return };
        let (font, theme, mono) = (ctx.font, ctx.theme, &Font::mono());
        let told = self.told(one, aside.width, font);
        let code_area = self.code_area(aside, font);
        ctx.canvas.fill_rect(Rect::new(aside.x, aside.y, line::THIN, aside.height), theme.line());
        let inside = Rect::new(aside.x + line::THIN, aside.y, aside.width - line::THIN, aside.height);
        ctx.canvas.clipped(inside, |canvas| {
            let x = aside.x + EDGE;
            let wide = aside.width - EDGE * 2.0;
            let mut y = aside.y;
            let words = told.says.len() as f32 * LINE + told.facts.iter().map(|(_, lines)| lines.len().max(1) as f32 * (LINE + space::NEAR)).sum::<f32>();
            let below = Self::below_files(&told);
            let large = (aside.width * LARGE).round();
            // It is the first to go if there isn't enough room.
            if let Some(Thumbnail::Image(image)) = &one.thumbnail
                && words + below + large + height::DIALOG * 1.5 < aside.height
            {
                let area = Rect::new(inside.x, y, inside.width, large);
                canvas.clipped(area, |canvas| cover(canvas, area, image));
                y += large;
            }
            y += space::EDGE;
            parts::word(canvas, parts::bold(), Rect::new(x, y, wide, LINE + space::TIGHT), &one.name, text::HEAD, theme.ink());
            y += LINE + space::INNER;
            for said in &told.says {
                parts::word(canvas, font, Rect::new(x, y, wide, LINE), said, text::NAME, theme.ink());
                y += LINE;
            }
            y += space::GAP;
            for (at, lines) in &told.facts {
                let fact = &one.facts[*at];
                parts::word(canvas, font, Rect::new(x, y, FACT, LINE), &fact.name, text::SIDE, theme.quiet());
                let mut from = x + FACT;
                if !fact.keys.is_empty() {
                    let wide = parts::keys_width(font, &fact.keys);
                    parts::keys(canvas, font, theme, from + wide, y + LINE * 0.5, &fact.keys);
                    from += wide + space::INNER;
                }
                for said in lines {
                    parts::word(canvas, font, Rect::new(from, y, (x + wide - from).max(0.0), LINE), said, text::SIDE, theme.ink());
                    y += LINE;
                }
                y += space::NEAR;
            }
            let end = aside.bottom() - space::EDGE - below;
            let room = ((end - y - space::GAP - LINE) / CODE_LINE).floor().max(0.0) as usize;
            if room > 0 && !self.files.is_empty() {
                y += space::INNER;
                parts::word(canvas, font, Rect::new(x, y, wide, LINE), "Files", text::SIDE, theme.quiet());
                y += LINE;
                let shown = if self.files.len() > room { room - 1 } else { self.files.len() };
                for file in &self.files[..shown] {
                    parts::word(canvas, mono, Rect::new(x, y, wide, CODE_LINE), file, text::SMALL, theme.ink());
                    y += CODE_LINE;
                }
                if shown < self.files.len() {
                    let more = format!("and {} more", self.files.len() - shown);
                    parts::word(canvas, font, Rect::new(x, y, wide, CODE_LINE), &more, text::SIDE, theme.quiet());
                }
            }
            let mut y = end;
            if let (Some((says, code, warns)), Some(download)) = (&told.download, &one.download) {
                parts::sign(canvas, Rect::new(x, y, icon::USUAL, LINE), Icon::CLOUD, icon::USUAL, theme.quiet());
                let from = x + icon::USUAL + space::INNER;
                let title = format!("Downloads from {}", download.from);
                parts::word(canvas, font, Rect::new(from, y, (x + wide - from).max(0.0), LINE), &title, text::NAME, theme.ink());
                y += LINE;
                for said in says {
                    parts::word(canvas, font, Rect::new(x, y, wide, LINE), said, text::SIDE, theme.quiet());
                    y += LINE;
                }
                y += space::NEAR;
                if !code.is_empty() {
                    canvas.rounded_rect(code_area, theme.radius(corner::BUTTON), theme.field());
                    for (at, said) in code.iter().enumerate() {
                        let row = Rect::new(code_area.x + space::GAP, code_area.y + space::GAP + at as f32 * CODE_LINE, code_area.width, CODE_LINE);
                        parts::word(canvas, mono, row, said, text::SMALL, theme.ink());
                    }
                    y = code_area.bottom() + space::NEAR;
                }
                for said in warns {
                    parts::word(canvas, font, Rect::new(x, y, wide, LINE), said, text::SIDE, theme.quiet());
                    y += LINE;
                }
            }
            if !told.later.is_empty() {
                y += space::GAP;
                for said in &told.later {
                    parts::word(canvas, font, Rect::new(x, y, wide, LINE), said, text::SIDE, theme.quiet());
                    y += LINE;
                }
            }
        });
    }

    fn draw_foot(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (font, theme) = (ctx.font, ctx.theme);
        let foot = places.foot;
        let first = places.parts.iter().filter(|(part, _)| matches!(part, Part::Cancel | Part::Create | Part::Output)).map(|(_, area)| area.x);
        let end = first.fold(foot.right(), f32::min) - space::EDGE;
        let mut x = foot.x + EDGE;
        if let Some(one) = self.chosen_type() {
            let says = match &one.download {
                _ if self.progress.is_some() || self.failed.is_some() => "",
                Some(_) => "The download starts with Create",
                None if one.later.is_empty() => "No downloads",
                None => "No downloads during creation",
            };
            parts::word(ctx.canvas, font, Rect::new(x, foot.y, (end - x).max(0.0), foot.height), says, text::SIDE, theme.quiet());
            return;
        }
        for (keys, says) in [("\u{2191}", ""), ("\u{2193}", "navigate"), ("Enter", "select")] {
            let wide = parts::keys_width(font, keys);
            parts::keys(ctx.canvas, font, theme, x + wide, foot.center().y, keys);
            x += wide + space::NEAR;
            if !says.is_empty() {
                x = parts::word(ctx.canvas, font, Rect::new(x, foot.y, (end - x).max(0.0), foot.height), says, text::SIDE, theme.quiet()) + space::EDGE;
            }
        }
    }
}
