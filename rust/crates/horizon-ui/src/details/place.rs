//! Where everything on a page is. The places count from the corner of the page, wherever it is scrolled to.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Font, Image};

use super::held::{self, Slot};
use super::{Block, CodeLine, Holds, Page, PageImage, PagePicture, PageRow, PictureChoice};
use crate::accessibility::Role;
use crate::controls::Tool;
use crate::dialogs::{wrap_code, wrap_lines};
use crate::look::{Icon, control, height, icon, line, parts, space, text, width};
use crate::theme::Tone;

/// The column of the names beside values, and the most it has of the width.
const NAMES: f32 = 164.0;
const NAMES_SHARE: f32 = 0.34;
/// Where the title begins.
const TOP: f32 = space::GAP * 2.0;
/// The column of the names in a small card.
const SMALL_NAMES: f32 = 104.0;
/// The share of the width that a field at the end of a row has.
const FIELD_SHARE: f32 = 0.34;
/// From one line of code to the next.
const CODE_LINE: f32 = 22.0;
const OUTPUT_LINE: f32 = 19.0;

/// The font of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Letters {
    Usual,
    Bold,
    Code,
}

/// Something that is drawn.
#[derive(Clone, Debug)]
pub(super) enum Item {
    /// A single line. Without a tone it has the ink of the names.
    Words { said: String, at: Vec2, px: f32, letters: Letters, tone: Option<Tone> },
    Code { line: CodeLine, area: Rect },
    /// Over the whole width of the page.
    Rule(f32),
    Ground(Rect),
    /// The same for a thumbnail, in the color of a card.
    Card(Rect),
    /// Before the name of what was changed.
    Dot(Vec2),
    Keys { right: f32, middle: f32, keys: String },
    Sign(Rect, Icon, Tone),
    Progress(Rect, Option<f32>),
    Image(Image, Rect),
}

/// What a page says of itself, in the order in which it is read.
#[derive(Clone, Debug)]
pub(super) enum Aloud {
    Says { role: Role, name: String, value: String, more: String, keys: String, area: Rect },
    /// A control. In a row it is called like that.
    Slot { at: usize, name: String, help: String },
}

#[derive(Default)]
pub(super) struct Laid {
    pub high: f32,
    pub items: Vec<Item>,
    /// The place of each control.
    pub slots: Vec<Rect>,
    pub aloud: Vec<Aloud>,
    /// What is said of words when the pointer rests on them: what a name means, or all of a value that is cut.
    pub tips: Vec<(Rect, String)>,
    /// Something on it moves by itself.
    pub is_busy: bool,
}

struct Layer<'a> {
    laid: Laid,
    slots: &'a [Slot],
    code: &'a Font,
    x: f32,
    y: f32,
    /// Where the lines end.
    right: f32,
    /// See [`Page::is_small`].
    is_small: bool,
}

pub(super) fn lay(page: &Page, slots: &[Slot], code: &Font, width: f32) -> Laid {
    let side = if page.is_small { space::EDGE } else { space::APART };
    let mut layer = Layer {
        laid: Laid { slots: vec![Rect::ZERO; slots.len()], ..Laid::default() },
        slots,
        code,
        x: side,
        y: if page.is_small { space::NEAR } else { TOP },
        right: (width - side).max(side + 1.0),
        is_small: page.is_small,
    };
    layer.head(page);
    layer.blocks(&page.blocks, page.title.is_empty());
    layer.laid.high = layer.y + if page.is_small { space::INNER } else { space::APART };
    layer.laid
}

/// The room above a block that has `above` over it.
fn gap(above: Option<&Block>, block: &Block) -> f32 {
    use Block::{Fold, Row, Section, Words};
    match (above, block) {
        (Some(Section { .. } | Fold { .. } | Row(_)) | None, Row(_)) => 0.0,
        (Some(Fold { .. }), Fold { .. }) => 0.0,
        (_, Fold { .. }) => space::NEAR,
        (_, Section { .. } | Block::Fields { .. }) => space::STEP,
        (Some(Words { .. }), Words { .. }) => space::NEAR,
        (Some(Row(_)), _) => space::EDGE,
        _ => space::GAP + space::HAIR,
    }
}

impl Layer<'_> {
    fn wide(&self) -> f32 {
        (self.right - self.x).max(1.0)
    }

    fn of(&self, letters: Letters) -> Font {
        match letters {
            Letters::Usual => Font::ui(),
            Letters::Bold => parts::bold().clone(),
            Letters::Code => self.code.clone(),
        }
    }

    /// Lines below each other from `at` on. Answers with how high they are.
    fn lines(&mut self, lines: Vec<String>, at: Vec2, high: f32, (px, letters, tone): (f32, Letters, Option<Tone>)) -> f32 {
        let many = lines.len() as f32;
        for (row, said) in lines.into_iter().enumerate() {
            let at = at + Vec2::new(0.0, row as f32 * high);
            self.laid.items.push(Item::Words { said, at, px, letters, tone });
        }
        many * high
    }

    /// Words over `wide` from `at` on.
    fn words(&mut self, says: &str, at: Vec2, wide: f32, (px, letters, tone): (f32, Letters, Option<Tone>)) -> f32 {
        let font = self.of(letters);
        let lines = if letters == Letters::Code { wrap_code(&font, says, px, wide) } else { wrap_lines(&font, says, px, wide) };
        let high = font.line_height(px).ceil() + if letters == Letters::Code { space::HAIR } else { 0.0 };
        self.lines(lines, at, high, (px, letters, tone))
    }

    /// One line in the middle of an area, cut where it doesn't fit. Answers with where it ends.
    fn word(&mut self, said: &str, area: Rect, (px, letters, tone): (f32, Letters, Option<Tone>)) -> f32 {
        let font = self.of(letters);
        let said = parts::fit(&font, said, px, area.width).into_owned();
        let end = area.x + font.measure(&said, px).x;
        let at = Vec2::new(area.x, area.center().y - font.line_height(px) * 0.5);
        self.laid.items.push(Item::Words { said, at, px, letters, tone });
        end
    }

    /// Has the tooltip say all of what is cut in this room.
    fn tell_all(&mut self, said: &str, area: Rect, px: f32, letters: Letters) {
        if self.of(letters).measure(said, px).x > area.width {
            self.laid.tips.push((area, said.to_owned()));
        }
    }

    fn says(&mut self, role: Role, name: &str, area: Rect) {
        if !name.is_empty() {
            let [value, more, keys] = [(); 3].map(|()| String::new());
            self.laid.aloud.push(Aloud::Says { role, name: name.to_owned(), value, more, keys, area });
        }
    }

    fn slot(&self, key: &str) -> Option<usize> {
        self.slots.iter().position(|slot| slot.key == key)
    }

    fn put(&mut self, at: usize, area: Rect, name: &str, help: &str) {
        self.laid.slots[at] = area;
        self.laid.aloud.push(Aloud::Slot { at, name: name.to_owned(), help: help.to_owned() });
    }

    /// Buttons that end at `right`, in the middle of a line. Answers with where they begin.
    fn tools_at_end(&mut self, tools: &[Tool], right: f32, middle: f32) -> f32 {
        let Some(at) = self.slot(&held::of_tools(tools)).filter(|_| !tools.is_empty()) else { return right };
        let size = self.slots[at].size(f32::INFINITY);
        let area = Rect::new(right - size.x, (middle - size.y * 0.5).round(), size.x, size.y);
        self.put(at, area, "", "");
        area.x
    }

    /// Buttons from the left on, in as many rows as they need.
    fn tools(&mut self, tools: &[Tool]) {
        let Some(at) = self.slot(&held::of_tools(tools)).filter(|_| !tools.is_empty()) else { return };
        let size = self.slots[at].size(self.wide());
        self.put(at, Rect::new(self.x, self.y, self.wide(), size.y), "", "");
        self.y += size.y;
    }

    fn head(&mut self, page: &Page) {
        if page.title.is_empty() {
            return;
        }
        let letters = if page.is_code { Letters::Code } else { Letters::Bold };
        let high = self.of(letters).line_height(text::HEAD).ceil();
        let (left, top) = (self.x, self.y);
        if let Some(PageImage { image, side }) = &page.image {
            let words = high + if page.says.is_empty() { 0.0 } else { height::BADGE };
            self.laid.items.push(Item::Image(image.clone(), Rect::new(left, top, *side, *side)));
            self.x += side + space::APART;
            self.y += ((side - words) * 0.5).max(0.0).round();
        }
        let begins = self.tools_at_end(&page.tools, self.right, self.y + high * 0.5);
        // Where the buttons have the row to themselves the title stands above them.
        let is_beside = begins - self.x >= self.wide() * 0.4;
        let end = if is_beside { begins - space::EDGE } else { self.right };
        if !is_beside {
            let down = high + space::INNER + if page.says.is_empty() { 0.0 } else { height::BADGE };
            if let Some(at) = self.slot(&held::of_tools(&page.tools)) {
                let area = &mut self.laid.slots[at];
                (area.x, area.y) = (self.x, self.y + down);
            }
        }
        let title = Rect::new(self.x, self.y, (end - self.x).max(1.0), high);
        self.word(&page.title, title, (text::HEAD, letters, None));
        self.y += high;
        if !page.says.is_empty() {
            let (at, wide) = (Vec2::new(self.x, self.y), (end - self.x).max(1.0));
            self.y += self.words(&page.says, at, wide, (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
        }
        // The title is said first, also with its buttons placed before it.
        let mut heading = Vec::new();
        std::mem::swap(&mut heading, &mut self.laid.aloud);
        self.says(Role::Heading, &page.title, title);
        self.says(Role::Label, &page.says, Rect::new(self.x, title.bottom(), title.width, self.y - title.bottom()));
        self.laid.aloud.append(&mut heading);
        if !is_beside {
            self.y += space::INNER + height::BUTTON;
        }
        if let Some(image) = &page.image {
            (self.x, self.y) = (left, self.y.max(top + image.side));
        }
        self.y += space::GAP + space::HAIR;
    }

    fn blocks(&mut self, blocks: &[Block], is_first: bool) {
        for (at, block) in blocks.iter().enumerate() {
            let above = at.checked_sub(1).map(|above| &blocks[above]);
            // A section begins a little lower, but not at the top.
            if above.is_some() || !is_first {
                self.y += if above.is_none() && !matches!(block, Block::Section { .. }) { 0.0 } else { gap(above, block) };
            }
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        let from = Vec2::new(self.x, self.y);
        match block {
            Block::Words { says, tone } => {
                let px = if *tone == Some(Tone::Neutral) { text::SIDE } else { text::NAME };
                self.y += self.words(says, from, self.wide(), (px, Letters::Usual, *tone));
                self.says(Role::Label, says, Rect::new(from.x, from.y, self.wide(), self.y - from.y));
            }
            Block::Section { title, note } => self.section(title, note),
            Block::Fold { id, title, note, .. } => {
                let Some(at) = self.slot(&held::of_fold(id)) else { return };
                self.rule();
                let area = Rect::new(self.x, self.y, self.wide(), height::STRIP);
                self.put(at, area, title, note);
                self.y = area.bottom();
            }
            Block::Row(row) => self.row(row),
            Block::Card { title, tone, says, path, tools } => self.card(title, *tone, (says, path), tools),
            Block::Code { lines, is_framed } => {
                let pad = if *is_framed { space::GAP } else { 0.0 };
                let area = Rect::new(self.x, self.y, self.wide(), lines.len() as f32 * CODE_LINE + pad * 2.0);
                if *is_framed {
                    self.laid.items.push(Item::Ground(area));
                }
                for (row, line) in lines.iter().enumerate() {
                    let side = if *is_framed { space::EDGE } else { 0.0 };
                    let y = area.y + pad + row as f32 * CODE_LINE;
                    let area = Rect::new(area.x + side, y, area.width - side * 2.0, CODE_LINE);
                    self.laid.items.push(Item::Code { line: line.clone(), area });
                }
                let all: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
                self.says(Role::Document, &all.join("\n"), area);
                self.y = area.bottom();
            }
            Block::Command { text, tools } => self.command(text, tools),
            Block::Output(says) => {
                let font = self.code.clone();
                let lines = wrap_code(&font, says, text::SMALL, self.wide());
                self.y += self.lines(lines, from, OUTPUT_LINE, (text::SMALL, Letters::Code, Some(Tone::Neutral)));
                self.says(Role::Log, says, Rect::new(from.x, from.y, self.wide(), self.y - from.y));
            }
            Block::Progress { says, share } => {
                let track = Rect::new(self.x, self.y + space::TIGHT, self.wide(), control::TRACK);
                self.laid.items.push(Item::Progress(track, *share));
                self.laid.is_busy |= share.is_none();
                self.y = track.bottom() + space::TIGHT;
                if !says.is_empty() {
                    let at = Vec2::new(self.x, self.y);
                    self.y += self.words(says, at, self.wide(), (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
                }
                self.laid.aloud.push(Aloud::Says {
                    role: Role::ProgressIndicator,
                    name: if says.is_empty() { "Progress".to_owned() } else { says.clone() },
                    value: share.map_or_else(String::new, |share| format!("{:.0} %", share * 100.0)),
                    more: String::new(),
                    keys: String::new(),
                    area: track,
                });
            }
            Block::Picture(picture) => self.picture(picture),
            Block::PictureChoices(pictures) => self.picture_choices(pictures),
            Block::Fields { title, columns, rows } => self.fields(title, *columns, rows),
            Block::Tools(tools) => self.tools(tools),
        }
    }

    /// A thumbnail on a ground of its own. The words stand below the image, which is in the middle of what is left.
    fn picture(&mut self, picture: &PagePicture) {
        let area = Rect::new(self.x, self.y, self.wide(), picture.high);
        self.laid.items.push(Item::Card(area));
        let lines = [(&picture.name, text::NAME, None), (&picture.says, text::SMALL, Some(Tone::Neutral))];
        let mut y = area.bottom() - space::INNER;
        for (said, px, tone) in lines.into_iter().rev().filter(|(said, ..)| !said.is_empty()) {
            let high = Font::ui().line_height(px).ceil();
            y -= high;
            let place = Rect::new(area.x + space::GAP, y, area.width - space::GAP * 2.0, high);
            self.word(said, place, (px, Letters::Usual, tone));
            self.tell_all(said, place, px, Letters::Usual);
        }
        if let Some(image) = &picture.image {
            let room = Rect::new(area.x, area.y, area.width, y - area.y).expand(-space::NEAR);
            let size = image.size();
            let fits = (room.width / size.x).min(room.height / size.y).max(0.0);
            self.laid.items.push(Item::Image(image.clone(), Rect::from_center_size(room.center(), size * fits)));
        }
        self.says(Role::Image, &picture.name, area);
        self.y = area.bottom();
    }

    fn picture_choices(&mut self, pictures: &[PictureChoice]) {
        let gap = space::NEAR;
        let [least, most] = crate::look::card::PICTURE_CHOICE;
        let columns = (((self.wide() + gap) / (least + gap)).floor() as usize).max(1);
        let side = ((self.wide() + gap) / columns as f32 - gap).min(most);
        let caption = Font::ui().line_height(text::SMALL).ceil();
        for row in pictures.chunks(columns) {
            for (column, choice) in row.iter().enumerate() {
                let x = self.x + column as f32 * (side + gap);
                let picture = Rect::new(x, self.y, side, side);
                let tile = Rect::new(x, self.y, side, side + caption + gap);
                self.laid.items.push(Item::Card(picture));
                if let Some(image) = &choice.picture.image {
                    self.laid.items.push(Item::Image(image.clone(), picture.expand(-line::THIN)));
                }
                let caption = Rect::new(x, picture.bottom(), side, caption + gap);
                let text = parts::fit(&Font::ui(), &choice.caption, text::SMALL, side);
                let wide = Font::ui().measure(&text, text::SMALL).x;
                let name = Rect::new(caption.center().x - wide * 0.5, caption.y, wide, caption.height);
                self.word(&text, name, (text::SMALL, Letters::Usual, Some(Tone::Neutral)));
                if let Some(at) = self.slot(&held::of_picture(&choice.id)) {
                    self.put(at, tile, &choice.picture.name, &choice.picture.says);
                }
                self.laid.tips.push((tile, choice.picture.says.clone()));
            }
            self.y += side + caption + 2.0 * gap;
        }
    }

    fn section(&mut self, title: &str, note: &str) {
        let area = Rect::new(self.x, self.y, self.wide(), height::BUTTON);
        let font = Font::ui();
        let noted = font.measure(note, text::SIDE).x.min(area.width * 0.6);
        let end = area.right() - if note.is_empty() { 0.0 } else { noted + space::EDGE };
        self.word(title, Rect::new(area.x, area.y, (end - area.x).max(1.0), area.height), (text::NAME, Letters::Bold, None));
        if !note.is_empty() {
            let place = Rect::new(area.right() - noted, area.y, noted, area.height);
            self.word(note, place, (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
        }
        self.laid.aloud.push(Aloud::Says {
            role: Role::Heading,
            name: title.to_owned(),
            value: String::new(),
            more: note.to_owned(),
            keys: String::new(),
            area,
        });
        self.y = area.bottom();
        self.rule();
    }

    fn fields(&mut self, title: &str, columns: [&str; 2], rows: &[(Tool, [PageRow; 2])]) {
        let cell = (self.wide() * 0.25).min(width::NUMBER);
        let left = self.right - (cell + space::GAP) * 2.0;
        let column = |at: usize, y: f32| {
            Rect::new(left + space::GAP + at as f32 * (cell + space::GAP), y, cell, height::BUTTON)
        };
        let heading = Rect::new(self.x, self.y, (left - self.x).max(1.0), height::BUTTON);
        self.word(title, heading, (text::NAME, Letters::Bold, None));
        self.says(Role::Heading, title, heading);
        for (at, label) in columns.into_iter().enumerate() {
            let mut area = column(at, self.y);
            area.x += space::INNER;
            area.width = (area.width - space::INNER).max(1.0);
            self.word(label, area, (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
            self.says(Role::Label, label, area);
        }
        self.y = heading.bottom();
        self.rule();
        self.y += space::TIGHT;
        for (tool, fields) in rows {
            let tools = std::slice::from_ref(tool);
            if tool.is_chosen {
                let area = Rect::new(self.x - space::TIGHT, self.y, self.wide() + space::TIGHT * 2.0, height::BUTTON);
                self.laid.items.push(Item::Card(area));
            }
            if let Some(at) = self.slot(&held::of_tools(tools)) {
                let area = Rect::new(self.x, self.y, (left - self.x).max(1.0), height::BUTTON);
                self.put(at, area, "", "");
            }
            for (at, field) in fields.iter().enumerate() {
                let area = column(at, self.y);
                if let Some(slot) = self.slot(&held::of_row(field)) {
                    self.put(slot, area, &field.name, &field.help);
                } else if let Holds::Value { says, .. } = &field.holds {
                    self.word(says, area, (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
                }
            }
            self.y += height::BUTTON + space::TIGHT;
        }
    }

    fn rule(&mut self) {
        self.laid.items.push(Item::Rule(self.y));
        self.y += line::THIN;
    }

    fn row(&mut self, row: &PageRow) {
        let top = self.y;
        let has_column = self.is_small || matches!(row.holds, Holds::Value { .. });
        let names = if self.is_small { SMALL_NAMES } else { NAMES.min(self.wide() * NAMES_SHARE) };
        // The control and the buttons say how much is left for the words, so they come first. They move to the middle later.
        let first = self.laid.aloud.len();
        let mut end = self.tools_at_end(&row.tools, self.right, top);
        if end < self.right {
            end -= space::EDGE;
        }
        let control = self.slot(&held::of_row(row));
        let mut placed = Rect::ZERO;
        if let Some(at) = control {
            let wide = (self.wide() * FIELD_SHARE).clamp(width::FIELD[0], width::FIELD[1]);
            let size = match &row.holds {
                Holds::Text { .. } => Vec2::new(wide, height::BUTTON),
                Holds::Number { has_slider: true, .. } => Vec2::new(wide.max(width::NUMBER * 2.0), height::BUTTON),
                Holds::Number { .. } => Vec2::new(width::NUMBER, height::BUTTON),
                _ => self.slots[at].size(f32::INFINITY),
            };
            if self.is_small {
                let from = self.x + names;
                let room = (end - from).max(1.0);
                placed = Rect::new(from, top, if self.slots[at].fills() { room } else { size.x.min(room) }, size.y);
            } else {
                placed = Rect::new(end - size.x, top, size.x, size.y);
                end = placed.x - space::APART;
            }
        } else if let Holds::Keys(keys) = &row.holds
            && !keys.is_empty()
        {
            end -= parts::keys_width(&Font::ui(), keys);
            placed = Rect::new(end, top, parts::keys_width(&Font::ui(), keys), height::BADGE);
            end -= space::EDGE;
        }
        let pad = if row.help.is_empty() { space::INNER } else { space::EDGE };
        let words_end = if has_column { self.x + names - space::GAP } else { end };
        let words_wide = (words_end - self.x).max(1.0);
        let line = Font::ui().line_height(text::NAME).ceil();
        // In a small card there is only room for it below what the row holds.
        let help_wide = if self.is_small { (end - self.x - names).max(1.0) } else { words_wide };
        let help = if row.help.is_empty() { Vec::new() } else { wrap_lines(&Font::ui(), &row.help, text::SIDE, help_wide) };
        let help_line = Font::ui().line_height(text::SIDE).ceil();
        let help_high = help.len() as f32 * help_line + if help.is_empty() { 0.0 } else { space::HAIR };
        let words_high = line + if self.is_small { 0.0 } else { help_high };
        let pad = if self.is_small { space::TIGHT } else { pad };
        let high = (words_high + pad * 2.0).max(height::STRIP).max(placed.height + space::NEAR);
        let middle = top + high * 0.5;
        let y = (middle - words_high * 0.5).round();
        let name = Rect::new(self.x, y, words_wide, line);
        self.word(&row.name, name, (text::NAME, Letters::Usual, None));
        if !row.tip.is_empty() {
            self.laid.tips.push((Rect::new(self.x, top, words_wide, high), row.tip.clone()));
        }
        // Whoever only hears the page gets the words of the tooltip as well.
        let meaning = if row.help.is_empty() { &row.tip } else { &row.help };
        if !help.is_empty() {
            let at = if self.is_small { Vec2::new(self.x + names, top + high - space::HAIR) } else { Vec2::new(self.x, name.bottom() + space::HAIR) };
            self.lines(help, at, help_line, (text::SIDE, Letters::Usual, Some(Tone::Neutral)));
        }
        if row.is_changed {
            self.laid.items.push(Item::Dot(Vec2::new(self.x - space::INNER, name.center().y)));
        }
        let area = Rect::new(self.x, top, self.wide(), high);
        let tools: Vec<Aloud> = self.laid.aloud.drain(first..).collect();
        if let Some(at) = self.slot(&held::of_tools(&row.tools)).filter(|_| !row.tools.is_empty()) {
            let area = &mut self.laid.slots[at];
            area.y = (middle - area.height * 0.5).round();
        }
        placed.y = (middle - placed.height * 0.5).round();
        if let Some(at) = control {
            self.put(at, placed, &row.name, meaning);
        } else {
            let [mut value, mut more, mut keys] = [String::new(), meaning.clone(), String::new()];
            match &row.holds {
                Holds::Value { says, tone, place } => {
                    let from = self.x + names;
                    let room = Rect::new(from, top, (end - from).max(1.0), high);
                    let ends = self.word(says, room, (text::NAME, Letters::Usual, *tone));
                    self.tell_all(says, room, text::NAME, Letters::Usual);
                    let from = if says.is_empty() { from } else { ends + space::EDGE };
                    if !place.is_empty() && end - from > space::APART {
                        let room = Rect::new(from, top, end - from, high);
                        self.word(place, room, (text::SIDE, Letters::Code, Some(Tone::Neutral)));
                        self.tell_all(place, room, text::SIDE, Letters::Code);
                    }
                    value.clone_from(says);
                    if !place.is_empty() {
                        more = if more.is_empty() { place.clone() } else { format!("{more}, {place}") };
                    }
                }
                Holds::Keys(said) if !said.is_empty() => {
                    self.laid.items.push(Item::Keys { right: placed.right(), middle, keys: said.clone() });
                    keys.clone_from(said);
                }
                _ => {}
            }
            self.laid.aloud.push(Aloud::Says { role: Role::Row, name: row.name.clone(), value, more, keys, area });
        }
        self.laid.aloud.extend(tools);
        self.y = area.bottom();
        if self.is_small {
            self.y += if help_high > 0.0 { help_high + space::TIGHT } else { 0.0 };
            if !row.below.is_empty() {
                self.opened(&row.below);
            }
            return;
        }
        self.rule();
        if !row.below.is_empty() {
            let was = self.x;
            self.x += if has_column { names } else { 0.0 };
            self.y += space::GAP;
            self.blocks(&row.below, true);
            self.y += space::EDGE;
            self.x = was;
            self.rule();
        }
    }

    /// What belongs to a row in a small card, on a ground of its own with the columns where they are.
    fn opened(&mut self, blocks: &[Block]) {
        let (top, ground) = (self.y, self.laid.items.len());
        self.laid.items.push(Item::Ground(Rect::ZERO));
        self.y += space::TIGHT;
        self.blocks(blocks, true);
        self.y += space::TIGHT;
        let area = Rect::new(self.x - space::INNER, top, self.wide() + space::INNER * 2.0, self.y - top);
        self.laid.items[ground] = Item::Ground(area);
        self.y += space::TIGHT;
    }

    fn card(&mut self, title: &str, tone: Tone, (says, path): (&str, &str), tools: &[Tool]) {
        let (top, x, right) = (self.y, self.x, self.right);
        let ground = self.laid.items.len();
        self.laid.items.push(Item::Ground(Rect::ZERO));
        self.x += space::EDGE;
        self.right -= space::EDGE;
        self.y += space::EDGE;
        let sign = match tone {
            Tone::Warning => Some(Icon::WARNING),
            Tone::Danger => Some(Icon::ERROR),
            _ => None,
        };
        if let Some(sign) = sign {
            let high = parts::bold().line_height(text::NAME).ceil();
            self.laid.items.push(Item::Sign(Rect::new(self.x, self.y, icon::USUAL, high), sign, tone));
            self.x += icon::USUAL + space::GAP;
        }
        let mut is_first = true;
        for (said, letters, tone, px) in [
            (title, Letters::Bold, Some(tone), text::NAME),
            (says, Letters::Usual, None, text::NAME),
            (path, Letters::Code, Some(Tone::Neutral), text::SIDE),
        ] {
            if said.is_empty() {
                continue;
            }
            self.y += if is_first { 0.0 } else { space::INNER };
            is_first = false;
            let from = Vec2::new(self.x, self.y);
            self.y += self.words(said, from, self.wide(), (px, letters, tone));
            let role = if letters == Letters::Bold { Role::Heading } else { Role::Label };
            self.says(role, said, Rect::new(from.x, from.y, self.wide(), self.y - from.y));
        }
        if !tools.is_empty() {
            self.y += space::EDGE;
            self.tools(tools);
        }
        self.y += space::EDGE;
        (self.x, self.right) = (x, right);
        self.laid.items[ground] = Item::Ground(Rect::new(x, top, right - x, self.y - top));
    }

    fn command(&mut self, said: &str, tools: &[Tool]) {
        let begins = self.tools_at_end(tools, self.right, self.y + height::BUTTON * 0.5);
        let right = if begins < self.right { begins - space::GAP } else { begins };
        let inner = (right - self.x - space::GAP * 2.0).max(1.0);
        let lines = wrap_code(&self.code.clone(), said, text::SIDE, inner);
        let high = height::BUTTON + lines.len().saturating_sub(1) as f32 * OUTPUT_LINE;
        let area = Rect::new(self.x, self.y, right - self.x, high);
        self.laid.items.push(Item::Ground(area));
        for (row, said) in lines.iter().enumerate() {
            let y = area.y + row as f32 * OUTPUT_LINE;
            self.word(said, Rect::new(area.x + space::GAP, y, inner, height::BUTTON), (text::SIDE, Letters::Code, None));
        }
        self.says(Role::Document, said, area);
        self.y = area.bottom();
    }
}
