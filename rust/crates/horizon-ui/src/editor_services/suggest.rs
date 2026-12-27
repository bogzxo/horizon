//! The list of completions, and the card beside it that says what the chosen one is.
use std::cell::Cell;

use horizon_input::ScrollUnit;
use horizon_syntax::SyntaxKind;

use super::*;
use crate::fuzzy::fuzzy_runs;
use crate::rich_text::syntax_color;

pub(super) const ROW: f32 = 28.0;
pub(super) const SHOWN: usize = 10;
/// With room for this many under the line the list stays there and gets shorter, rather than go over the line.
const FEWEST: usize = 6;
const PAD: f32 = 5.0;
const TEXT: f32 = 14.0;
const SMALL: f32 = 13.0;
/// From the edge of the list to the icon, how large that is, and from the edge to the name past it.
const ICON_AT: f32 = 14.0;
const ICON: f32 = 16.0;
const NAME_AT: f32 = ICON_AT + ICON + 8.0;
const MARGIN: f32 = 6.0;
const ROUND: f32 = 8.0;
/// The line at the foot, with the keys and how far down the list the chosen one is.
const FOOT: f32 = 32.0;
const KEYS: f32 = 12.0;
const NARROWEST: f32 = 264.0;
const WIDEST: f32 = 560.0;
/// What is said of the chosen one stands beside the list on the same ground.
const CARD: Vec2 = Vec2::new(380.0, 340.0);
const CARD_PAD: Vec2 = Vec2::new(14.0, 11.0);
const NARROWEST_CARD: f32 = 200.0;
const COMFORTABLE_CARD: f32 = 248.0;
/// The tallest a picture on the card gets, and the room under it.
const PICTURE: f32 = 96.0;
const UNDER_PICTURE: f32 = 8.0;

/// What the popup keeps while it is up.
#[derive(Clone, Debug, Default)]
pub(super) struct Suggest {
    /// What the names are compared with, to mark the letters.
    pub typed: String,
    /// The list only grows while it is up, so that it stays where it is as the word is typed.
    width: Cell<f32>,
    tallest: Cell<f32>,
    /// How many rows there is room for, 0 before it was asked.
    fits: Cell<usize>,
    /// The side the card is on, which it keeps while the list is up.
    card_left: Cell<Option<bool>>,
    /// For which rows the width was found.
    measured: Cell<(u64, usize)>,
    /// The list and the card, as last painted.
    painted: Cell<(Rect, Rect)>,
    card: crate::MarkdownDoc,
    /// What the chosen item looks like, above its text.
    picture: Option<Image>,
    card_height: Cell<(f32, f32)>,
    card_scroll: Cell<f32>,
    /// The reader doesn't want the card.
    pub card_hidden: bool,
    /// The keys that show the card and put it away, said at the foot. Empty for an editor without them.
    pub card_keys: String,
    pointer: Vec2,
    hovered: Option<usize>,
    wheel: f32,
}

impl Suggest {
    pub(super) fn closed(&mut self) {
        *self = Self {
            card_hidden: self.card_hidden,
            card_keys: std::mem::take(&mut self.card_keys),
            pointer: self.pointer,
            ..Self::default()
        };
    }

    pub(super) fn show_card(&mut self, text: Option<&str>) {
        self.card = text.map(crate::MarkdownDoc::parse).unwrap_or_default();
        self.picture = None;
        self.card_height.set((0.0, 0.0));
        self.card_scroll.set(0.0);
    }

    fn has_card(&self) -> bool {
        !self.card_hidden && (!self.card.blocks.is_empty() || self.picture.is_some())
    }

    /// How large the picture is drawn. A small one is enlarged by whole steps, so that its pixels stay even.
    fn picture_size(&self, width: f32) -> Vec2 {
        let Some(size) = self.picture.as_ref().map(Image::size) else {
            return Vec2::ZERO;
        };
        let scale = (width / size.x.max(1.0)).min(PICTURE / size.y.max(1.0));
        size * if scale > 1.0 { scale.floor() } else { scale }
    }
}

/// The icon for a kind of thing, and the ink its name has in the code.
fn look(kind: &str) -> (&'static str, SyntaxKind) {
    match kind {
        "method" | "function" => ("symbol-method", SyntaxKind::Call),
        "constructor" => ("symbol-constructor", SyntaxKind::Type),
        "field" => ("symbol-field", SyntaxKind::Property),
        "property" => ("symbol-property", SyntaxKind::Property),
        "variable" => ("symbol-variable", SyntaxKind::Name),
        "class" => ("symbol-class", SyntaxKind::Class),
        "interface" => ("symbol-interface", SyntaxKind::Interface),
        "module" => ("symbol-namespace", SyntaxKind::Type),
        "unit" => ("symbol-unit", SyntaxKind::Number),
        "value" => ("symbol-value", SyntaxKind::Constant),
        "enum" => ("symbol-enum", SyntaxKind::Enum),
        "keyword" => ("symbol-keyword", SyntaxKind::Keyword),
        "snippet" => ("symbol-snippet", SyntaxKind::Name),
        "colour" => ("symbol-color", SyntaxKind::Constant),
        "file" => ("symbol-file", SyntaxKind::Text),
        "folder" => ("symbol-folder", SyntaxKind::Text),
        "reference" => ("symbol-reference", SyntaxKind::Reference),
        "enum member" => ("symbol-enum-member", SyntaxKind::EnumMember),
        "constant" => ("symbol-constant", SyntaxKind::Constant),
        "struct" => ("symbol-struct", SyntaxKind::Struct),
        "event" => ("symbol-event", SyntaxKind::Call),
        "operator" => ("symbol-operator", SyntaxKind::Operator),
        "type parameter" => ("symbol-type-parameter", SyntaxKind::TypeParameter),
        _ => ("symbol-text", SyntaxKind::Name),
    }
}

/// `text` as far as it fits, with an ellipsis for the rest.
fn fitting<'a>(font: &Font, text: &'a str, px: f32, width: f32) -> std::borrow::Cow<'a, str> {
    if text.is_empty() || font.measure(text, px).x <= width {
        return text.into();
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let fits = ends.partition_point(|&end| {
        font.measure(&text[..end], px).x + font.measure("…", px).x <= width
    });
    format!("{}…", text[..ends[fits.max(1) - 1]].trim_end()).into()
}

impl EditorServices {
    fn shown_rows(&self) -> usize {
        let fits = match self.suggest.fits.get() {
            0 => SHOWN,
            fits => fits,
        };
        self.completions.len().min(fits)
    }

    fn first_row(&self) -> usize {
        self.completion_scroll
            .min(self.completions.len() - self.shown_rows())
    }

    fn list_width(&self, font: &Font) -> f32 {
        let rows = (self.request_id, self.first_row());
        if self.suggest.measured.replace(rows) != rows {
            let small = Font::ui();
            let shown = self.completions.iter().skip(rows.1).take(SHOWN);
            let widest = shown.map(|item| {
                let origin = item
                    .detail
                    .as_deref()
                    .map_or(0.0, |text| small.measure(text, SMALL).x + 28.0);
                let parameters = font.measure(&item.parameters, TEXT).x.min(200.0);
                font.measure(&item.label, TEXT).x + parameters + origin.min(260.0)
            });
            let widest = widest.fold(self.suggest.width.get(), |most, width| {
                most.max(width + NAME_AT + 16.0)
            });
            self.suggest.width.set(widest.clamp(NARROWEST, WIDEST));
        }
        self.suggest.width.get()
    }

    /// Where the list goes, with its foot. Its names stand under what is typed. It goes over the line when there is no room
    /// under it for as many rows as it ever had, so that it doesn't change sides as it gets shorter.
    pub(super) fn list_rect(
        &self,
        font: &Font,
        anchor: Vec2,
        line_h: f32,
        container: Rect,
    ) -> Rect {
        let width = self
            .list_width(font)
            .min((container.width - 2.0 * MARGIN).max(0.0));
        let most = (container.height - 2.0 * MARGIN).max(0.0);
        let under = (container.bottom() - MARGIN - anchor.y - 2.0 * PAD - FOOT) / ROW;
        let under = under.max(0.0) as usize;
        self.suggest.fits.set(if under >= FEWEST {
            under.min(SHOWN)
        } else {
            SHOWN
        });
        let height = (self.shown_rows() as f32 * ROW + 2.0 * PAD + FOOT).min(most);
        let tallest = self.suggest.tallest.get().max(height);
        self.suggest.tallest.set(tallest);
        let (left, top) = (container.x + MARGIN, container.y + MARGIN);
        let bottom = container.bottom() - MARGIN;
        let over = anchor.y - line_h;
        let y = if anchor.y + tallest > bottom && over - top > bottom - anchor.y {
            over - height
        } else {
            anchor.y
        };
        Rect::new(
            (anchor.x - NAME_AT).clamp(left, (container.right() - MARGIN - width).max(left)),
            y.clamp(top, (bottom - height).max(top)),
            width,
            height,
        )
    }

    /// The part beside the list, down to the end of the foot, on the right wherever it can be read there. Nothing when there is no
    /// room.
    fn card_rect(
        &self,
        list: Rect,
        over: bool,
        container: Rect,
        font: &Font,
        theme: &crate::Theme,
    ) -> Rect {
        let right = container.right() - MARGIN - list.right();
        let left = list.x - (container.x + MARGIN);
        let on_left = self.suggest.card_left.get();
        let on_left = on_left.unwrap_or(right < COMFORTABLE_CARD && left > right);
        let room = if on_left { left } else { right };
        if !self.suggest.has_card() || room < NARROWEST_CARD {
            return Rect::ZERO;
        }
        self.suggest.card_left.set(Some(on_left));
        let width = room.min(CARD.x);
        let inner = width - 2.0 * CARD_PAD.x;
        if self.suggest.card_height.get().0 != width {
            let height = self.suggest.card.measure_card(inner, &Font::ui(), font, theme);
            let height = match self.suggest.picture_size(inner).y {
                0.0 => height,
                picture if self.suggest.card.blocks.is_empty() => picture,
                picture => picture + UNDER_PICTURE + height,
            };
            self.suggest.card_height.set((width, height));
        }
        // The rows stay where they are, whatever is said beside them. It goes on away from the line that is written in.
        let most = if over {
            list.bottom() - container.y - MARGIN
        } else {
            container.bottom() - MARGIN - list.y
        };
        let wanted = self.suggest.card_height.get().1 + 2.0 * CARD_PAD.y + FOOT;
        let height = wanted.min(CARD.y).max(list.height).min(most);
        let x = if on_left { list.x - width } else { list.right() };
        let y = if over { list.bottom() - height } else { list.y };
        Rect::new(x, y, width, height)
    }

    /// The list and the card, as last painted. Presses on either stay with the popup.
    pub(crate) fn suggest_bounds(&self) -> Option<Rect> {
        let (list, card) = self.suggest.painted.get();
        let shown =
            self.popup == PopupKind::Completion && !self.completions.is_empty() && !list.is_empty();
        shown.then(|| {
            if card.is_empty() {
                list
            } else {
                list.union(card)
            }
        })
    }

    pub(super) fn paint_suggest(
        &self,
        ctx: &mut Paint<'_>,
        anchor: Vec2,
        line_h: f32,
        container: Rect,
    ) {
        if self.completions.is_empty() {
            return;
        }
        let list = self.list_rect(ctx.font, anchor, line_h, container);
        if list.is_empty() {
            return;
        }
        let card = self.card_rect(
            list,
            list.y < anchor.y - line_h * 0.5,
            container,
            ctx.font,
            ctx.theme,
        );
        self.suggest.painted.set((list, card));
        let plate = if card.is_empty() { list } else { list.union(card) };
        let foot = Rect::new(plate.x, plate.bottom() - FOOT, plate.width, FOOT);
        let c = &mut *ctx.canvas;
        c.shadow(plate, ROUND, 24.0, Color::BLACK.with_alpha(0.32));
        c.rounded_rect(plate, ROUND, ctx.theme.floating());
        c.stroke_rect(plate, ROUND, 1.0, ctx.theme.border);
        self.paint_rows(ctx, list);
        if !card.is_empty() {
            let between = if card.x < list.x { list.x } else { card.x };
            let line = Rect::new(between, plate.y + 1.0, 1.0, foot.y - plate.y - 1.0);
            ctx.canvas.fill_rect(line, ctx.theme.hairline());
            self.paint_card(ctx, Rect::new(card.x, card.y, card.width, card.height - FOOT));
        }
        self.paint_foot(ctx, foot);
    }

    /// The keys that take the chosen one and show more of it, and which of how many it is.
    fn paint_foot(&self, ctx: &mut Paint<'_>, foot: Rect) {
        let (theme, font) = (ctx.theme, Font::ui());
        let c = &mut *ctx.canvas;
        c.fill_rect(Rect::new(foot.x + 1.0, foot.y, foot.width - 2.0, 1.0), theme.hairline());
        let y = |px: f32| foot.y + (foot.height - font.line_height(px)) * 0.5;
        let at = format!("{} of {}", self.completion_index + 1, self.completions.len());
        let end = foot.right() - ICON_AT - font.measure(&at, SMALL).x;
        c.text(&font, &at, Vec2::new(end, y(SMALL)), SMALL, theme.muted);
        let more = match (self.suggest.card_hidden, self.suggest.has_card()) {
            (true, _) => "more",
            (_, true) => "less",
            _ => "",
        };
        let mut x = foot.x + ICON_AT;
        for (keys, does) in [("Tab", "take"), (self.suggest.card_keys.as_str(), more)] {
            let wide = font.measure(keys, KEYS).x + 12.0;
            let words = font.measure(does, SMALL).x;
            if keys.is_empty() || does.is_empty() || x + wide + 6.0 + words + 16.0 > end {
                continue;
            }
            let plate = Rect::new(x, foot.center().y - 9.0, wide, 18.0);
            c.rounded_rect(plate, 4.0, theme.sunken());
            c.text(&font, keys, Vec2::new(x + 6.0, y(KEYS)), KEYS, theme.muted);
            c.text(&font, does, Vec2::new(x + wide + 6.0, y(SMALL)), SMALL, theme.muted);
            x += wide + 6.0 + words + 16.0;
        }
    }

    fn paint_rows(&self, ctx: &mut Paint<'_>, list: Rect) {
        let (theme, font, small) = (ctx.theme, ctx.font, Font::ui());
        let first = self.first_row();
        let rows = self.shown_rows();
        let scrolls = self.completions.len() > rows;
        let middle = |font: &Font, px| (ROW - font.line_height(px)) * 0.5;
        ctx.canvas.clipped(list, |c| {
            for (row, item) in self.completions[first..].iter().take(rows).enumerate() {
                let y = list.y + PAD + row as f32 * ROW;
                let back = Rect::new(list.x + 5.0, y, list.width - 10.0, ROW);
                if first + row == self.completion_index {
                    c.rounded_rect(back, 4.0, theme.accent_tint());
                } else if Some(first + row) == self.suggest.hovered {
                    c.rounded_rect(back, 4.0, theme.hover);
                }
                let (icon, ink) = look(item.kind.as_deref().unwrap_or(""));
                let ink = if ink == SyntaxKind::Name {
                    theme.text
                } else {
                    syntax_color(theme, ink)
                };
                if let Some(icon) = crate::display::codicon_char(icon) {
                    crate::display::draw_codicon(
                        c,
                        icon,
                        Rect::new(list.x + ICON_AT, y + (ROW - ICON) * 0.5, ICON, ICON),
                        ink,
                        1.0,
                    );
                }
                let end = list.right() - ICON_AT;
                let mut x = list.x + NAME_AT;
                // The name keeps its room first, then what it takes, and the type gets the rest.
                let label = fitting(font, &item.label, TEXT, end - x);
                let top = y + middle(font, TEXT);
                let bold = font.bold();
                for (piece, found) in pieces(&label, &fuzzy_runs(&label, &self.suggest.typed)) {
                    let (font, ink) = if found {
                        (&bold, theme.accent_text())
                    } else {
                        (font, theme.text)
                    };
                    c.text(font, piece, Vec2::new(x, top), TEXT, ink);
                    x += font.measure(piece, TEXT).x;
                }
                let origin = item.detail.as_deref().unwrap_or("");
                let wanted = small.measure(origin, SMALL).x;
                if !item.parameters.is_empty() {
                    let room = (end - x - (wanted + 20.0).min((end - x) * 0.5)).max(0.0);
                    let parameters = fitting(font, &item.parameters, TEXT, room);
                    c.text(font, &parameters, Vec2::new(x, top), TEXT, theme.muted);
                    x += font.measure(&parameters, TEXT).x;
                }
                if end - x > 40.0 {
                    let origin = fitting(&small, origin, SMALL, end - x - 20.0);
                    let at = Vec2::new(
                        end - small.measure(&origin, SMALL).x,
                        y + middle(&small, SMALL),
                    );
                    c.text(&small, &origin, at, SMALL, theme.muted);
                }
            }
            if scrolls {
                let track = rows as f32 * ROW;
                let thumb = (track * rows as f32 / self.completions.len() as f32).max(18.0);
                let at = first as f32 / (self.completions.len() - rows) as f32 * (track - thumb);
                let thumb = Rect::new(list.right() - 4.5, list.y + PAD + at, 3.0, thumb);
                c.rounded_rect(thumb, 1.5, theme.muted.with_alpha(0.5));
            }
        });
    }

    fn paint_card(&self, ctx: &mut Paint<'_>, card: Rect) {
        let inner = Rect::new(
            card.x + CARD_PAD.x,
            card.y + CARD_PAD.y,
            card.width - 2.0 * CARD_PAD.x,
            card.height - 2.0 * CARD_PAD.y,
        );
        let height = self.suggest.card_height.get().1;
        let most = (height - inner.height).max(0.0);
        let scroll = self.suggest.card_scroll.get().min(most);
        self.suggest.card_scroll.set(scroll);
        let (font, theme) = (ctx.font, ctx.theme);
        ctx.canvas.clipped(inner, |c| {
            let mut page = Rect::new(inner.x, inner.y - scroll, inner.width, height);
            if let Some(picture) = &self.suggest.picture {
                let size = self.suggest.picture_size(inner.width);
                c.image(picture, Rect::from_min_size(page.min(), size), Color::WHITE);
                page.y += size.y + UNDER_PICTURE;
                page.height = (page.height - size.y - UNDER_PICTURE).max(0.0);
            }
            self.suggest
                .card
                .paint_card(c, page, &Font::ui(), font, theme);
        });
        if most > 0.0 {
            let thumb = (inner.height * inner.height / height).max(18.0);
            let at = scroll / most * (inner.height - thumb);
            let thumb = Rect::new(card.right() - 5.0, inner.y + at, 3.0, thumb);
            ctx.canvas
                .rounded_rect(thumb, 1.5, theme.muted.with_alpha(0.5));
        }
    }

    pub(super) fn place_list(&self, font: &Font, anchor: Vec2, line_h: f32, container: Rect) {
        self.suggest
            .painted
            .set((self.list_rect(font, anchor, line_h, container), Rect::ZERO));
    }

    /// The keys and the pointer while the list is up. True when the popup took it.
    pub(super) fn suggest_event(
        &mut self,
        ctx: &mut EventCtx,
        doc: &mut TextDocument,
        event: &Event,
    ) -> bool {
        let last = self.completions.len() - 1;
        let (list, card) = self.suggest.painted.get();
        let taken = match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } => {
                let at = self.completion_index;
                match *key {
                    // From either end on to the other, as in a menu.
                    Key::Down => self.choose(if at == last { 0 } else { at + 1 }),
                    Key::Up => self.choose(at.checked_sub(1).unwrap_or(last)),
                    Key::PageDown => self.choose((at + self.shown_rows()).min(last)),
                    Key::PageUp => self.choose(at.saturating_sub(self.shown_rows())),
                    Key::Enter | Key::KeypadEnter => _ = self.take(doc, at, false, None),
                    Key::Tab if !event.modifiers.shift => _ = self.take(doc, at, true, None),
                    Key::Escape => self.put_completions_away(),
                    _ => return false,
                }
                true
            }
            InputEvent::Text(text) => {
                // The character is written behind the item by whoever writes what is typed.
                let mut letters = text.chars();
                if let (Some(letter), None) = (letters.next(), letters.next())
                    && !self.suggest.typed.is_empty()
                    && self.completions[self.completion_index]
                        .commit
                        .contains(letter)
                {
                    self.take(doc, self.completion_index, false, Some(letter));
                }
                return false;
            }
            InputEvent::Pointer(p) => {
                self.suggest.pointer = p.position;
                let row = ((p.position.y - list.y - PAD) / ROW).floor();
                let row = (list.contains(p.position)
                    && (0.0..self.shown_rows() as f32).contains(&row))
                .then(|| self.first_row() + row as usize);
                if self.suggest.hovered != row {
                    self.suggest.hovered = row;
                    ctx.redraw();
                }
                let inside = list.contains(p.position) || card.contains(p.position);
                match (p.phase, p.button) {
                    (Phase::Down, MouseButton::Left) if inside => {
                        if let Some(row) = row {
                            self.take(doc, row, false, None);
                        }
                    }
                    (Phase::Down, _) if !inside => {
                        self.put_completions_away();
                        ctx.redraw();
                    }
                    _ => {}
                }
                inside
            }
            InputEvent::Scroll(scroll) => {
                let over_card = card.contains(self.suggest.pointer);
                if !over_card && !list.contains(self.suggest.pointer) {
                    return false;
                }
                let rows = match scroll.unit {
                    ScrollUnit::Lines => scroll.delta.y * 3.0,
                    ScrollUnit::Pixels => scroll.delta.y / ROW,
                    ScrollUnit::Pages => scroll.delta.y * SHOWN as f32,
                };
                if over_card {
                    let to = self.suggest.card_scroll.get() - rows * ROW;
                    self.suggest.card_scroll.set(to.max(0.0));
                } else {
                    self.suggest.wheel -= rows;
                    let whole = self.suggest.wheel.trunc();
                    self.suggest.wheel -= whole;
                    let most = self.completions.len() - self.shown_rows();
                    let to = self.first_row() as f32 + whole;
                    self.completion_scroll = (to.max(0.0) as usize).min(most);
                    self.suggest.hovered = None;
                }
                true
            }
            _ => return false,
        };
        if taken {
            ctx.consume();
            ctx.redraw();
        }
        taken
    }

    /// What was typed of the names in the list, to mark its letters.
    pub(crate) fn mark_typed(&mut self, typed: &str) {
        typed.clone_into(&mut self.suggest.typed);
    }

    /// Shows the card or puts it away, for this list and those after it.
    pub fn toggle_completion_card(&mut self) {
        self.suggest.card_hidden = !self.suggest.card_hidden;
    }

    /// The keys that do that, as they are shown to the reader.
    pub fn set_completion_card_keys(&mut self, keys: impl Into<String>) {
        self.suggest.card_keys = keys.into();
    }

    fn choose(&mut self, index: usize) {
        self.completion_index = index;
        self.completion_chosen = true;
        self.completion_scroll = self
            .first_row()
            .clamp((index + 1).saturating_sub(self.shown_rows()), index);
        self.show_chosen();
    }

    /// Puts what is known about the chosen item on the card.
    pub(super) fn show_chosen(&mut self) {
        let item = self.completions.get(self.completion_index);
        let text = item
            .and_then(|item| item.documentation.as_deref())
            .filter(|text| !text.is_empty());
        self.suggest.show_card(text);
    }

    /// Puts what the chosen item looks like on its card. It goes when another one is chosen.
    pub fn set_completion_picture(&mut self, picture: Option<Image>) {
        let size = |image: &Option<Image>| image.as_ref().map(Image::size);
        if size(&picture) != size(&self.suggest.picture) {
            self.suggest.card_height.set((0.0, 0.0));
        }
        self.suggest.picture = picture;
    }

    /// The item Enter would take.
    pub fn chosen_completion(&self) -> Option<&CompletionItem> {
        self.completions.get(self.completion_index)
    }

    pub(crate) fn document_completion(
        &mut self,
        id: usize,
        documentation: &str,
        edits: Vec<horizon_tooling::lsp_features::TextEdit>,
    ) -> bool {
        let Some(index) = self.completions.iter().position(|item| item.id == id) else {
            return false;
        };
        self.completions[index].documentation = Some(documentation.to_owned());
        if !edits.is_empty() {
            let all = &mut self.completion_lsp_additional_edits;
            all.resize_with(self.completions.len(), Vec::new);
            all[index] = edits;
        }
        if index == self.completion_index {
            self.show_chosen();
        }
        true
    }
}

/// A name cut where the letters that were found begin and end, and for each piece whether it was found. Every letter
/// is in one piece alone, or it would be drawn twice.
fn pieces<'a>(name: &'a str, found: &[(usize, usize)]) -> Vec<(&'a str, bool)> {
    let mut all = Vec::with_capacity(2 * found.len() + 1);
    let mut at = 0;
    for &(from, to) in found {
        all.push((&name[at..from], false));
        all.push((&name[from..to], true));
        at = to;
    }
    all.push((&name[at..], false));
    all.retain(|(piece, _)| !piece.is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_of_a_name_is_drawn_once() {
        let cut = |name: &'static str, typed| pieces(name, &fuzzy_runs(name, typed));
        assert_eq!(cut("guard", "guard"), [("guard", true)]);
        assert_eq!(cut("guard", ""), [("guard", false)]);
        assert_eq!(
            cut("jump_buffer_frames", "jbf"),
            [
                ("j", true),
                ("ump_", false),
                ("b", true),
                ("uffer_", false),
                ("f", true),
                ("rames", false),
            ]
        );
        assert_eq!(cut("größe", "öße"), [("gr", false), ("öße", true)]);
    }

    #[test]
    fn the_rows_stay_where_they_are_whatever_is_said_beside_them() {
        let (font, theme) = (Font::ui(), crate::Theme::default());
        let doc = TextDocument::new();
        let mut services = EditorServices::new();
        services.begin_completion_request(&doc);
        let names = ["floor_normal", "on_floor", "leave_floor", "platform_velocity"];
        services.set_completions(names.map(|name| CompletionItem { label: name.to_owned(), ..Default::default() }).to_vec());
        let container = Rect::new(0.0, 0.0, 1200.0, 800.0);
        for over in [false, true] {
            let anchor = Vec2::new(300.0, if over { 780.0 } else { 100.0 });
            services.suggest.tallest.set(0.0);
            let list = services.list_rect(&font, anchor, 23.0, container);
            assert_eq!(list.y < anchor.y - 23.0, over);
            for text in ["Short.", &"A long text. ".repeat(60)] {
                services.suggest.show_card(Some(text));
                let card = services.card_rect(list, over, container, &font, &theme);
                assert_eq!(card.x, list.right());
                assert_eq!(if over { card.bottom() } else { card.y }, if over { list.bottom() } else { list.y });
                assert!(card.height >= list.height && card.height <= CARD.y);
                assert_eq!(services.list_rect(&font, anchor, 23.0, container), list);
            }
        }
    }

    #[test]
    fn a_card_is_there_for_a_text_or_a_picture_only() {
        let mut suggest = Suggest::default();
        suggest.show_card(None);
        assert!(!suggest.has_card());
        suggest.show_card(Some("What it does."));
        assert!(suggest.has_card());
        suggest.show_card(None);
        let picture = |width, height| {
            let pixels = vec![255; (width * height * 4) as usize];
            Image::from_rgba(width, height, pixels, horizon_graphics::Filter::Nearest).ok()
        };
        suggest.picture = picture(10, 20);
        assert!(suggest.has_card());
        // Enlarged by whole steps, a large one made to fit, and gone with the next item.
        assert_eq!(suggest.picture_size(200.0), Vec2::new(40.0, 80.0));
        suggest.picture = picture(400, 100);
        assert_eq!(suggest.picture_size(200.0), Vec2::new(200.0, 50.0));
        suggest.show_card(None);
        assert!(!suggest.has_card());
    }
}
