//! Painting the settings page and finding where each of its controls is (`SettingRow`'s controls and `SettingsPage`'s
//! search and sections down the left). Only the rows in sight are painted.
use super::model::*;
use super::page::*;
use super::said::{localized, resolved};
use super::search;
use crate::Paint;
use crate::commands::format_key_stroke;
use crate::look::parts::{self, Face};
use crate::look::{Icon, OFF, State, Variant, control, corner, height, icon, line, space};
use crate::theme::Theme;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_hidl::Value;

/// Where a link or heading down the left is and what it says.
pub(super) struct NavItem {
    pub chrome: Chrome,
    pub label: String,
    pub indent: bool,
    pub count: usize,
    pub lit: bool,
    /// Whether a part's sections are folded, `None` for a link.
    pub folded: Option<bool>,
}

fn faded(color: Color, dim: f32) -> Color {
    color.with_alpha(color.a * dim)
}

fn text_y(font: &Font, px: f32, rect: Rect) -> f32 {
    rect.y + ((rect.height - font.line_height(px)) * 0.5).max(0.0)
}

/// Text at a place, cut at the clip's edge.
fn put(c: &mut Canvas, font: &Font, text: &str, at: Vec2, px: f32, color: Color, clip: Rect) {
    if text.is_empty() || clip.width <= 0.0 {
        return;
    }
    c.clipped(clip, |c| {
        c.text(font, text, at, px, color);
    });
}

/// Text inside a rectangle, left aligned, centred in its height, cut at its edge.
fn put_left(c: &mut Canvas, font: &Font, text: &str, rect: Rect, px: f32, color: Color) {
    put(
        c,
        font,
        text,
        Vec2::new(rect.x, text_y(font, px, rect)),
        px,
        color,
        rect,
    );
}

fn put_right(c: &mut Canvas, font: &Font, text: &str, rect: Rect, px: f32, color: Color) {
    let w = font.measure(text, px).x;
    put(
        c,
        font,
        text,
        Vec2::new((rect.right() - w).max(rect.x), text_y(font, px, rect)),
        px,
        color,
        rect,
    );
}

fn put_center(c: &mut Canvas, font: &Font, text: &str, rect: Rect, px: f32, color: Color) {
    let w = font.measure(text, px).x;
    put(
        c,
        font,
        text,
        Vec2::new(
            (rect.x + (rect.width - w) * 0.5).max(rect.x),
            text_y(font, px, rect),
        ),
        px,
        color,
        rect,
    );
}

fn inset(rect: Rect, by: f32) -> Rect {
    Rect::new(
        rect.x + by,
        rect.y + by,
        (rect.width - 2.0 * by).max(0.0),
        (rect.height - 2.0 * by).max(0.0),
    )
}

fn field(c: &mut Canvas, theme: &Theme, rect: Rect, focused: bool, dim: f32) {
    let state = if focused {
        State::Pressed
    } else {
        State::Rest
    };
    c.with_opacity(dim, |c| parts::field(c, theme, rect, true, state));
}

fn button(
    c: &mut Canvas,
    font: &Font,
    theme: &Theme,
    rect: Rect,
    label: &str,
    px: f32,
    hot: bool,
    dim: f32,
) {
    let face = Face::text(label).at(px);
    c.with_opacity(dim, |c| {
        parts::button(c, font, theme, rect, face, Variant::Secondary, State::over(hot));
    });
}

/// The ground of an icon that is under the pointer.
fn icon_ground(c: &mut Canvas, theme: &Theme, rect: Rect, zoom: f32) {
    let ground = inset(rect, line::THIN * 3.0 * zoom);
    c.rounded_rect(ground, theme.radius(corner::FIELD), theme.filled());
}

/// An icon in the middle of its place.
fn sign(c: &mut Canvas, rect: Rect, icon: Icon, zoom: f32, color: Color) {
    parts::sign(c, rect, icon, icon::USUAL * zoom, color);
}

fn parse_swatch_color(value: &str) -> Option<Color> {
    let hex = value.trim().strip_prefix('#')?;
    let bytes = hex.as_bytes();
    let hex_byte = |hi: u8, lo: u8| -> Option<u8> {
        let digit = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        };
        Some((digit(hi)? << 4) | digit(lo)?)
    };
    match bytes.len() {
        3 => Some(Color::rgb8(
            hex_byte(bytes[0], bytes[0])?,
            hex_byte(bytes[1], bytes[1])?,
            hex_byte(bytes[2], bytes[2])?,
        )),
        6 => Some(Color::rgb8(
            hex_byte(bytes[0], bytes[1])?,
            hex_byte(bytes[2], bytes[3])?,
            hex_byte(bytes[4], bytes[5])?,
        )),
        8 => Some(Color::rgba8(
            hex_byte(bytes[0], bytes[1])?,
            hex_byte(bytes[2], bytes[3])?,
            hex_byte(bytes[4], bytes[5])?,
            hex_byte(bytes[6], bytes[7])?,
        )),
        _ => None,
    }
}

fn chevron(c: &mut Canvas, rect: Rect, open: bool, zoom: f32, color: Color) {
    let icon = if open { Icon::DOWN } else { Icon::RIGHT };
    parts::sign(c, rect, icon, icon::ARROW * zoom, color);
}

/// Something of several, such as a filter: filled while it isn't chosen.
fn chip(c: &mut Canvas, theme: &Theme, rect: Rect, on: bool, hot: bool, dim: f32) -> Color {
    let variant = if on {
        Variant::Chosen
    } else {
        Variant::Secondary
    };
    let (fill, ink) = variant.colors(theme, State::over(hot));
    if let Some(fill) = fill {
        c.rounded_rect(rect, theme.radius(corner::BUTTON), faded(fill, dim));
    }
    faded(ink, dim)
}

impl SettingsPage {
    /// The funnel at the end of the search and the cross before it, while something is typed.
    pub(super) fn search_buttons(&self, search: Rect) -> (Rect, Option<Rect>) {
        let side = search.height;
        let filter = Rect::new(search.right() - side, search.y, side, side);
        let clear =
            (!self.search.is_empty()).then(|| Rect::new(filter.x - side, search.y, side, side));
        (filter, clear)
    }

    /// The links and part headings down the left, in the order they are listed.
    pub(super) fn nav_items(&self) -> Vec<NavItem> {
        let mut items = Vec::new();
        if self.common.iter().any(|key| self.index_of(key).is_some()) {
            items.push(NavItem {
                chrome: Chrome::NavLink(COMMON_LINK.to_owned()),
                label: resolved(&self.texts.commonly_used).into_owned(),
                indent: false,
                count: 0,
                lit: self.query.only_common,
                folded: None,
            });
        }
        let shown = self.sections_shown();
        let counts = self.counts();
        for (part, run, groups) in self.nav_runs() {
            let folded = self.collapsed_parts.contains(&part);
            items.push(NavItem {
                chrome: Chrome::NavPart(part.clone(), run),
                label: part.clone(),
                indent: false,
                count: self.groups_count(&counts, &groups),
                lit: false,
                folded: Some(folded),
            });
            if folded {
                continue;
            }
            for group in &groups {
                let title = self.group_title(group);
                if !shown.contains(group) {
                    continue;
                }
                let label = title
                    .strip_prefix(&format!("{part} · "))
                    .map_or_else(|| title.clone(), str::to_owned);
                let label = resolved(&label).into_owned();
                items.push(NavItem {
                    chrome: Chrome::NavLink(group.clone()),
                    label,
                    indent: true,
                    count: counts.get(group.as_str()).copied().unwrap_or(0),
                    lit: self.current_group.as_deref() == Some(group.as_str())
                        && !self.query.only_common,
                    folded: None,
                });
            }
        }
        items
    }

    pub(super) fn nav_item_height(&self) -> f32 {
        30.0 * self.zoom
    }

    /// The places of the nav items in screen space, scrolled. A part stands a little away from what is above it.
    pub(super) fn nav_rects(&self, nav: Rect, items: &[NavItem]) -> Vec<Rect> {
        let h = self.nav_item_height();
        let mut y = nav.y - self.nav_scroll;
        let place = |item: &NavItem| {
            if item.folded.is_some() {
                y += space::INNER * self.zoom;
            }
            let place = Rect::new(nav.x, y, nav.width, h);
            y += h;
            place
        };
        items.iter().map(place).collect()
    }

    /// How high the list down the left is, where [`Self::nav_rects`] ends. Every tick and event asks for it, so it only counts the items.
    pub(super) fn nav_total(&self) -> f32 {
        let general = self.texts.general.as_str();
        let common = usize::from(self.common.iter().any(|key| self.index_of(key).is_some()));
        let (mut parts, mut before) = (0, None);
        for group in &self.sections {
            let part = part_name(group, general);
            parts += usize::from(before != Some(part));
            before = Some(part);
        }
        let is_link = |entry: &&Entry| matches!(entry, Entry::Heading(group) if !self.collapsed_parts.contains(part_name(group, general)));
        let links = self.entries.iter().filter(is_link).count();
        (common + parts + links) as f32 * self.nav_item_height() + parts as f32 * space::INNER * self.zoom
    }

    fn button_width(&self, label: &str, font: &Font) -> f32 {
        (font.measure(&resolved(label), self.body_px()).x + 24.0 * self.zoom).max(84.0 * self.zoom)
    }

    /// How wide the buttons of a row are together.
    pub(super) fn buttons_width(&self, setting: &UiSetting, font: &Font) -> f32 {
        let gaps = setting.buttons.len().saturating_sub(1) as f32 * space::NEAR * self.zoom;
        setting.buttons.iter().map(|label| self.button_width(label, font)).sum::<f32>() + gaps
    }

    /// The buttons at the end of a row's controls, how wide each is.
    fn button_rects(&self, setting: &UiSetting, ctl: Rect, font: &Font) -> Vec<Rect> {
        let z = self.zoom;
        let h = self.control_height();
        let y = ctl.bottom() - h;
        let mut x = ctl.x;
        let mut out = Vec::new();
        for label in &setting.buttons {
            let w = self.button_width(label, font);
            out.push(Rect::new(x, y, w, h));
            x += w + space::NEAR * z;
        }
        out
    }

    /// Where a row's name ends, so the reset goes after it.
    fn title_width(&self, index: usize, font: &Font) -> f32 {
        font.measure(&resolved(&self.settings[index].title), self.body_px())
            .x
    }

    /// The controls of a row and where they are.
    pub(super) fn row_parts(
        &self,
        index: usize,
        rect: Rect,
        geo: &RowGeo,
        font: &Font,
    ) -> Vec<(Target, Rect)> {
        let setting = &self.settings[index];
        let z = self.zoom;
        let h = self.control_height();
        let ctl = geo.control;
        let mut parts: Vec<(Target, Rect)> = Vec::new();
        let title = Rect::new(
            rect.x + geo.pad_x,
            geo.top,
            geo.text_w,
            geo.block.title_h,
        );
        if setting.kind == SettingKind::Flag {
            parts.push((Target::Title, title));
        }
        if self.modified.contains(&setting.key) {
            let size = (20.0 * z).min(geo.block.title_h);
            let x = title.x
                + self
                    .title_width(index, font)
                    .min((geo.text_w - size - 8.0 * z).max(0.0))
                + 8.0 * z;
            parts.push((
                Target::Reset,
                Rect::new(x, title.y + (geo.block.title_h - size) * 0.5, size, size),
            ));
        }
        if setting.buttons_only {
            for (which, r) in self
                .button_rects(setting, ctl, font)
                .into_iter()
                .enumerate()
            {
                parts.push((Target::Button(which), r));
            }
            return parts;
        }
        let main_h = if setting.buttons.is_empty() {
            ctl.height
        } else {
            (ctl.height - h - self.row_gap()).max(h)
        };
        let main = Rect::new(ctl.x, ctl.y, ctl.width, main_h.min(ctl.height));
        let own = self.own_width(setting, font).filter(|_| !self.compact_rows);
        let wide = own.unwrap_or(main.width).min(main.width);
        let editing = self.editor.as_ref().filter(|e| e.setting == index);
        match setting.kind {
            SettingKind::Flag => {
                let [tw, th] = control::SWITCH.map(|side| side * z);
                parts.push((
                    Target::Toggle,
                    Rect::new(main.x, main.y + (h - th) * 0.5, tw, th),
                ));
            }
            SettingKind::Choice => {
                if self.segments(setting).is_some() {
                    let one = wide / setting.choices.len() as f32;
                    let place = |at: usize| Rect::new(main.x + at as f32 * one, main.y, one, h);
                    parts.extend((0..setting.choices.len()).map(|at| (Target::Segment(at), place(at))));
                } else {
                    parts.push((Target::Dropdown, Rect::new(main.x, main.y, wide, h)));
                }
            }
            SettingKind::Number | SettingKind::Whole => {
                if setting.slider && setting.most > setting.least {
                    let said = 70.0 * z;
                    parts.push((
                        Target::Slider,
                        Rect::new(
                            main.x + said + 8.0 * z,
                            main.y,
                            (wide - said - 8.0 * z).max(1.0),
                            h,
                        ),
                    ));
                } else {
                    parts.push((Target::Number, Rect::new(main.x, main.y, wide, h)));
                }
            }
            SettingKind::Text | SettingKind::Secret => {
                parts.push((Target::Text, Rect::new(main.x, main.y, wide, h)));
            }
            SettingKind::Shortcut => {
                let has = matches!(self.values.get(&setting.key), Some(Value::String(s)) if !s.is_empty());
                let clear = if has { h } else { 0.0 };
                parts.push((
                    Target::Shortcut,
                    Rect::new(main.x, main.y, (wide - clear - 4.0 * z).max(1.0), h),
                ));
                if has {
                    parts.push((
                        Target::ShortcutClear,
                        Rect::new(main.x + wide - h, main.y, h, h),
                    ));
                }
            }
            SettingKind::Vec => {
                let n = setting.component_count();
                let gap = 6.0 * z;
                let w = ((main.width - gap * (n.saturating_sub(1)) as f32) / n as f32).max(1.0);
                for i in 0..n {
                    parts.push((
                        Target::Component(i),
                        Rect::new(main.x + i as f32 * (w + gap), main.y, w, h),
                    ));
                }
            }
            SettingKind::Flags => {
                let chip = h.max(24.0);
                for (line, row) in self
                    .chip_rows(setting, main.width, font)
                    .into_iter()
                    .enumerate()
                {
                    let mut x = main.x;
                    for (at, w) in row {
                        parts.push((
                            Target::Chip(at),
                            Rect::new(x, main.y + line as f32 * (chip + self.row_gap()), w, chip),
                        ));
                        x += w + self.row_gap();
                    }
                }
            }
            SettingKind::Cards => {
                let (cols, w) = self.card_grid(setting, main.width);
                let gap = self.card_gap(setting);
                for at in 0..setting.choices.len() {
                    let (col, line) = (at % cols, at / cols);
                    parts.push((
                        Target::Card(at),
                        Rect::new(
                            main.x + col as f32 * (w + gap),
                            main.y + line as f32 * (self.card_height(setting) + gap),
                            w,
                            self.card_height(setting),
                        ),
                    ));
                }
            }
            SettingKind::List => {
                let items = list_items(self.values.get(&setting.key)).len();
                let step = h + 4.0 * z;
                for i in 0..items {
                    let y = main.y + i as f32 * step;
                    let editing_here = editing.is_some_and(|e| e.target == Target::ListItem(i));
                    if editing_here {
                        self.editor_line(&mut parts, Rect::new(main.x, y, main.width, h), h);
                    } else {
                        parts.push((
                            Target::ListItem(i),
                            Rect::new(main.x, y, (main.width - 2.0 * (h + 4.0 * z)).max(1.0), h),
                        ));
                        parts.push((
                            Target::ListItem(i),
                            Rect::new(main.right() - 2.0 * h - 4.0 * z, y, h, h),
                        ));
                        parts.push((Target::ListRemove(i), Rect::new(main.right() - h, y, h, h)));
                    }
                }
                let y = main.y + items as f32 * step;
                if editing.is_some_and(|e| e.target == Target::ListAdd) {
                    self.editor_line(&mut parts, Rect::new(main.x, y, main.width, h), h);
                } else {
                    let w = (font
                        .measure(&resolved(&self.texts.add_item), self.body_px())
                        .x
                        + 24.0 * z)
                        .max(110.0 * z);
                    parts.push((Target::ListAdd, Rect::new(main.x, y, w, h)));
                }
            }
            SettingKind::Pairs => {
                let items = pairs_of(self.values.get(&setting.key)).len();
                let step = h + 4.0 * z;
                let top = main.y + 20.0 * z;
                for i in 0..items {
                    let y = top + i as f32 * step;
                    if editing.is_some_and(|e| e.target == Target::PairItem(i)) {
                        self.editor_line(&mut parts, Rect::new(main.x, y, main.width, h), h);
                    } else {
                        parts.push((
                            Target::PairItem(i),
                            Rect::new(main.x, y, (main.width - 2.0 * (h + 4.0 * z)).max(1.0), h),
                        ));
                        parts.push((
                            Target::PairItem(i),
                            Rect::new(main.right() - 2.0 * h - 4.0 * z, y, h, h),
                        ));
                        parts.push((Target::PairRemove(i), Rect::new(main.right() - h, y, h, h)));
                    }
                }
                let y = top + items as f32 * step;
                if editing.is_some_and(|e| e.target == Target::PairAdd) {
                    self.editor_line(&mut parts, Rect::new(main.x, y, main.width, h), h);
                } else {
                    let w = (font
                        .measure(&resolved(&self.texts.add_item), self.body_px())
                        .x
                        + 24.0 * z)
                        .max(110.0 * z);
                    parts.push((Target::PairAdd, Rect::new(main.x, y, w, h)));
                }
            }
        }
        for (which, r) in self
            .button_rects(setting, ctl, font)
            .into_iter()
            .enumerate()
        {
            parts.push((Target::Button(which), r));
        }
        if let Some(label) = &geo.block.action {
            // On a line of its own under the status
            let help_px = self.help_px();
            let line_h = self.help_line(font);
            let lines =
                geo.block.help.len() + geo.block.choice_lines.len() + geo.block.status_lines.len();
            let w = (font.measure(label, help_px).x + 20.0 * z).min(geo.text_w.max(40.0));
            parts.push((
                Target::StatusAction,
                Rect::new(
                    title.x,
                    title.bottom() + lines as f32 * line_h,
                    w,
                    line_h + 2.0 * z,
                ),
            ));
        }
        parts
    }

    /// The line a list or pairs row is typed into: the field and the OK and Cancel buttons after it. Its first part
    /// is the field (the same target the line had).
    fn editor_line(&self, parts: &mut Vec<(Target, Rect)>, line: Rect, h: f32) {
        let z = self.zoom;
        let target = self.editor.as_ref().map_or(Target::Text, |e| e.target);
        let buttons = 2.0 * (h + 4.0 * z);
        parts.push((
            target,
            Rect::new(line.x, line.y, (line.width - buttons).max(1.0), h),
        ));
        parts.push((
            Target::EditorOk,
            Rect::new(line.right() - 2.0 * h - 4.0 * z, line.y, h, h),
        ));
        parts.push((
            Target::EditorCancel,
            Rect::new(line.right() - h, line.y, h, h),
        ));
    }

    /// The part of a row under a point, with where it is.
    pub(super) fn part_at(
        &self,
        index: usize,
        rect: Rect,
        font: &Font,
        point: Vec2,
    ) -> Option<(Target, Rect)> {
        let geo = self.row_geo(index, rect, font);
        self.row_parts(index, rect, &geo, font)
            .into_iter()
            .rev()
            .find(|(_, r)| r.contains(point))
    }

    // ----- painting ------------------------------------------------------------------------------------------

    pub(super) fn paint_page(&self, ctx: &mut Paint<'_>) {
        let b = ctx.bounds;
        let font = ctx.font;
        let theme = ctx.theme;
        let z = self.zoom;
        let frame = self.frame(b);
        let focused = ctx.focused;
        let px = self.body_px();
        let help_px = self.help_px();

        self.paint_around(ctx);

        // The search
        let search = frame.search;
        let searching_focus = focused && self.focus == Focus::Search;
        field(
            ctx.canvas,
            theme,
            search,
            searching_focus,
            1.0,
        );
        let lens = Rect::new(search.x + space::INNER * z, search.y, icon::USUAL * z, search.height);
        parts::sign(ctx.canvas, lens, Icon::SEARCH, icon::USUAL * z, theme.quiet());
        let (filter, clear) = self.search_buttons(search);
        let inner = self.search_words(search);
        if self.search.is_empty() {
            let hint = resolved(&self.texts.search_placeholder);
            parts::word(ctx.canvas, font, inner, &hint, px, theme.quiet());
        } else {
            self.paint_line(
                ctx.canvas,
                font,
                theme,
                &self.search,
                inner,
                px,
                searching_focus,
                1.0,
            );
        }
        if let Some((found, wide)) = self.found_beside(search) {
            let place = Rect::new(inner.right(), search.y, wide - space::NEAR * z, search.height);
            put_right(ctx.canvas, font, &found, place, help_px, theme.quiet());
        }
        if let Some(r) = clear {
            if self.hover_chrome == Some(Chrome::SearchClear) {
                icon_ground(ctx.canvas, theme, r, z);
            }
            sign(ctx.canvas, r, Icon::CLOSE, z, theme.quiet());
        }
        let filtering = self.hover_chrome == Some(Chrome::Filter)
            || self.query.only_modified
            || self.query.only_common;
        if self.hover_chrome == Some(Chrome::Filter) {
            icon_ground(ctx.canvas, theme, filter, z);
        }
        let ink = if filtering {
            theme.chosen_ink()
        } else {
            theme.quiet()
        };
        sign(ctx.canvas, filter, Icon::FILTER, z, ink);

        if let Some(nav) = frame.nav {
            self.paint_nav(ctx, nav);
        }
        self.paint_rows(ctx, &frame);
    }

    /// A line of text being typed into: its text, its selection and its caret.
    fn paint_line(
        &self,
        c: &mut Canvas,
        font: &Font,
        theme: &Theme,
        typed: &super::edit::LineEdit,
        rect: Rect,
        px: f32,
        caret: bool,
        dim: f32,
    ) {
        let ty = text_y(font, px, rect);
        let x = rect.x - typed.scroll;
        if let Some((from, to)) = typed.selection_span(font, px) {
            c.clipped(rect, |c| {
                c.fill_rect(
                    Rect::new(
                        x + from,
                        rect.y + 3.0,
                        (to - from).max(1.0),
                        (rect.height - 6.0).max(1.0),
                    ),
                    theme.selection,
                );
            });
        }
        put(
            c,
            font,
            typed.text(),
            Vec2::new(x, ty),
            px,
            faded(theme.ink(), dim),
            rect,
        );
        if caret {
            let cx = x + typed.caret_x(font, px);
            self.caret_at
                .set(Some(Rect::new(cx, rect.y, line::CARET, rect.height)));
            c.clipped(
                Rect::new(rect.x - 2.0, rect.y, rect.width + 4.0, rect.height),
                |c| {
                    c.fill_rect(
                        Rect::new(
                            cx,
                            rect.y + 4.0,
                            line::CARET,
                            (rect.height - 8.0).max(1.0),
                        ),
                        theme.accent,
                    );
                },
            );
        }
    }

    fn paint_nav(&self, ctx: &mut Paint<'_>, nav: Rect) {
        let font = ctx.font;
        let theme = ctx.theme;
        let z = self.zoom;
        let px = self.body_px();
        let items = self.nav_items();
        let rects = self.nav_rects(nav, &items);
        let focused_stop = match &self.focus {
            stop @ (Focus::Nav(_) | Focus::Part(..)) if ctx.focused => Some(stop.clone()),
            _ => None,
        };
        let side = Rect::new(nav.right(), nav.y - space::NEAR * z, line::THIN, nav.height + space::NEAR * z);
        let side = Rect { height: side.height + self.frame(ctx.bounds).links.map_or(0.0, |links| links.height), ..side };
        ctx.canvas.fill_rect(side, theme.line());
        ctx.canvas.clipped(nav, |c| {
            for (item, r) in items.iter().zip(&rects) {
                if r.bottom() < nav.y || r.y > nav.bottom() {
                    continue;
                }
                let hot = self.hover_chrome.as_ref() == Some(&item.chrome);
                let keyed = match (&item.chrome, &focused_stop) {
                    (Chrome::NavLink(g), Some(Focus::Nav(f))) => g == f,
                    (Chrome::NavPart(p, r), Some(Focus::Part(f, fr))) => p == f && r == fr,
                    _ => false,
                };
                parts::row(c, theme, *r, item.lit, f32::from(hot));
                if keyed {
                    let round = theme.radius(corner::FIELD);
                    c.stroke_rect(*r, round, line::THIN, theme.accent);
                }
                let is_part = item.folded.is_some();
                let edge = space::EDGE * z;
                let indent = if item.indent { space::STEP * z } else { 0.0 };
                let mut room = Rect::new(r.x + edge + indent, r.y, (r.width - edge * 2.0 - indent).max(1.0), r.height);
                if item.count > 0 {
                    let from = parts::word_at_end(c, parts::bold(), room, &item.count.to_string(), px, theme.chosen_ink());
                    room.width = (from - room.x - space::NEAR * z).max(1.0);
                }
                let ink = if item.lit || is_part { theme.ink() } else { theme.quiet() };
                let font = if is_part { parts::bold() } else { font };
                let end = parts::word(c, font, room, &item.label, px, ink);
                // Every part can be folded, but only one that is or that somebody looks at says so.
                if let Some(folded) = item.folded.filter(|folded| *folded || hot || keyed) {
                    let place = Rect::new(end + space::TIGHT * z, r.y, icon::USUAL * z, r.height);
                    chevron(c, place, !folded, z, theme.quiet());
                }
            }
        });
    }

    fn paint_rows(&self, ctx: &mut Paint<'_>, frame: &PageFrame) {
        let font = ctx.font;
        let theme = ctx.theme;
        let z = self.zoom;
        let clip = frame.rows;
        let visible = self.visible_entries(ctx.bounds, font);
        let focused = ctx.focused;
        let view = (ctx.viewport, ctx.scale);
        let [left, _] = self.edges(frame.row_w);
        ctx.canvas.clipped(clip, |c| {
            for (at, rect) in &visible {
                match &self.entries[*at] {
                    Entry::Heading(group) => self.paint_heading(c, theme, group, *rect),
                    Entry::Advanced(group) => {
                        let open = self.advanced_open.contains(group);
                        let hot =
                            self.hover_chrome.is_none() && self.hover == Some((*at, Target::Title));
                        parts::row(c, theme, *rect, false, f32::from(hot));
                        chevron(
                            c,
                            Rect::new(rect.x + left - 20.0 * z, rect.y, 18.0 * z, rect.height),
                            open,
                            z,
                            theme.quiet(),
                        );
                        put_left(
                            c,
                            font,
                            &resolved(&self.texts.advanced),
                            Rect::new(
                                rect.x + left,
                                rect.y,
                                rect.width - left,
                                rect.height,
                            ),
                            self.body_px(),
                            theme.quiet(),
                        );
                    }
                    Entry::Nothing => {
                        let (words, clear) = self.nothing_places(*rect, font);
                        put_center(c, parts::bold(), &self.nothing_text(), words, self.body_px(), theme.ink());
                        let label = resolved(&self.texts.clear_search);
                        let state = State::over(self.hover_chrome == Some(Chrome::SearchClear));
                        parts::button(c, font, theme, clear, self.clear_face(&label), Variant::Secondary, state);
                    }
                    Entry::Row(index) => {
                        self.paint_row(c, font, theme, *at, *index, *rect, focused)
                    }
                    Entry::Panel(index) => {
                        self.paint_panel(c, font, theme, view, *index, *rect, focused)
                    }
                }
            }
        });

        // The scroll bar
        if let Some((_, thumb)) = self.scrollbar_parts(clip) {
            let lit = matches!(self.capture, Some(Capture::Scrollbar(_)));
            let state = if lit { State::Pressed } else { State::Rest };
            parts::scroll(ctx.canvas, theme, thumb, state);
        }
    }

    /// The track of the rows' scroll bar and the thumb on it, `None` while everything fits.
    pub(super) fn scrollbar_parts(&self, rows: Rect) -> Option<(Rect, Rect)> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        if layout.total <= rows.height + 0.5 || rows.height <= 0.0 {
            return None;
        }
        let track = Rect::new(
            rows.right() - SCROLLBAR - 2.0,
            rows.y + 2.0,
            SCROLLBAR - 2.0,
            (rows.height - 4.0).max(0.0),
        );
        let thumb_h = (rows.height / layout.total * track.height).clamp(24.0_f32.min(track.height), track.height);
        let travel = (layout.total - rows.height).max(1.0);
        let thumb_y = track.y + (self.scroll / travel).clamp(0.0, 1.0) * (track.height - thumb_h);
        Some((track, Rect::new(track.x, thumb_y, track.width, thumb_h)))
    }

    /// The button that empties a search which found nothing.
    fn clear_face<'a>(&self, label: &'a str) -> Face<'a> {
        Face::text(label).at(self.body_px()).with_keys("Esc")
    }

    /// Where a search that found nothing says so, and the button that empties it.
    pub(super) fn nothing_places(&self, area: Rect, font: &Font) -> (Rect, Rect) {
        let z = self.zoom;
        let words = Rect::new(area.x, area.y + space::APART * z, area.width, height::CHIP * z);
        let wide = parts::button_width(font, self.clear_face(&resolved(&self.texts.clear_search)), Variant::Secondary).min(area.width);
        let clear = Rect::new((area.center().x - wide * 0.5).round(), words.bottom() + space::GAP * z, wide, height::BUTTON * z);
        (words, clear)
    }

    fn paint_heading(&self, c: &mut Canvas, theme: &Theme, group: &str, rect: Rect) {
        let z = self.zoom;
        let [left, right] = self.edges(rect.width);
        let title = self.group_title(group);
        // Among the found ones it matters what of, else the sections down the left say it.
        let shown = if self.query.searching {
            title.replace(" · ", "  ›  ")
        } else {
            title.rsplit(" · ").next().unwrap_or_default().to_owned()
        };
        let (says, line) = (self.section_says(group), self.help_line(&Font::ui()));
        // From below, as there is less above the first one.
        let high = self.heading_line() + if says.is_some() { line } else { 0.0 };
        let name = Rect::new(rect.x + left, rect.bottom() - space::INNER * z - high, (rect.width - left - right).max(1.0), self.heading_line());
        if self.collapsible_sections {
            let place = Rect::new(name.x - 20.0 * z, name.y, 18.0 * z, name.height);
            chevron(c, place, !self.folded.contains(group), z, theme.quiet());
        }
        parts::word(c, parts::bold(), name, &resolved(&shown), self.heading_px(), theme.ink());
        if let Some(says) = says {
            let below = Rect::new(name.x, name.bottom(), name.width, line);
            parts::word(c, &Font::ui(), below, &says, self.help_px(), theme.quiet());
        }
    }

    fn paint_row(
        &self,
        c: &mut Canvas,
        font: &Font,
        theme: &Theme,
        at: usize,
        index: usize,
        rect: Rect,
        focused: bool,
    ) {
        let setting = &self.settings[index];
        let z = self.zoom;
        let geo = self.row_geo(index, rect, font);
        let parts = self.row_parts(index, rect, &geo, font);
        let dim = if self.disabled_reason(&setting.key).is_some() {
            OFF
        } else if self.parent_off(setting) {
            // C# SettingRow.cs:34 DIMMED = 0.65f ("At half it was near enough gone, and it can still be set")
            0.65
        } else {
            1.0
        };
        let px = self.body_px();
        let help_px = self.help_px();
        let row = rect;

        let hovered = self.hover.is_some_and(|(h, _)| h == at);
        parts::row(c, theme, row, false, f32::from(hovered));
        if let Some((flashing, left)) = self.flash
            && flashing == index
        {
            c.rounded_rect(
                row,
                self.radius(),
                theme
                    .accent
                    .with_alpha(theme.accent.a * FLASH_STRENGTH * flash_strength(left)),
            );
        }
        let modified = self.modified.contains(&setting.key);
        if modified {
            // The dot that a changed value has everywhere.
            let dot = Vec2::new(
                rect.x + geo.pad_x - space::GAP * z,
                geo.top + geo.block.title_h * 0.5,
            );
            c.circle(dot, control::DOT * z, theme.accent);
        }
        let row_focused = focused && self.focus == Focus::Row(index);
        if row_focused {
            c.stroke_rect(row, self.radius(), line::THIN, theme.accent);
        }

        // The name, lit where the search found it, then what it was found by and a note
        let title = Rect::new(
            rect.x + geo.pad_x,
            geo.top,
            geo.text_w,
            geo.block.title_h,
        );
        let name = resolved(&setting.title);
        self.paint_title(c, font, theme, &name, title, px, dim);
        let after_title = {
            let w = font.measure(&name, px).x.min(title.width);
            title.x + w
        };
        let mut pill_x = after_title + 10.0 * z + if modified { 26.0 * z } else { 0.0 };
        let pills: Vec<String> = self
            .note_for(&setting.key)
            .map(|note| resolved(&note).into_owned())
            .into_iter()
            .chain(self.found_by.get(&index).cloned())
            .collect();
        for pill in pills {
            let w = font.measure(&pill, help_px * 0.9).x + 14.0 * z;
            if pill_x + w > title.right() {
                break;
            }
            let r = Rect::new(
                pill_x,
                title.y + 2.0 * z,
                w,
                (title.height - 4.0 * z).max(1.0),
            );
            c.rounded_rect(r, theme.radius(corner::FIELD), theme.filled());
            put_center(c, font, &pill, r, help_px * 0.9, faded(theme.quiet(), dim));
            pill_x += w + 6.0 * z;
        }

        // Its sentence and the lines under it
        let line_h = self.help_line(font);
        // A line is higher than its letters, which stand in its middle.
        let mut y = title.bottom() + ((line_h - font.line_height(help_px)) * 0.5).floor();
        let block = &geo.block;
        for range in &block.help {
            let text = &block.help_text[range.clone()];
            put(
                c,
                font,
                text,
                Vec2::new(title.x, y),
                help_px,
                faded(theme.quiet(), dim),
                Rect::new(title.x, y, geo.text_w + 2.0, line_h),
            );
            y += line_h;
        }
        for range in &block.choice_lines {
            put(
                c,
                font,
                &block.choice_help[range.clone()],
                Vec2::new(title.x, y),
                help_px,
                faded(theme.ink(), dim),
                Rect::new(title.x, y, geo.text_w + 2.0, line_h),
            );
            y += line_h;
        }
        for range in &block.status_lines {
            put(
                c,
                font,
                &block.status[range.clone()],
                Vec2::new(title.x, y),
                help_px,
                faded(theme.held(), dim),
                Rect::new(title.x, y, geo.text_w + 2.0, line_h),
            );
            y += line_h;
        }

        for (target, r) in &parts {
            // A changed value has its dot, and how to take it back is there once somebody is at the row.
            if *target == Target::Reset && !hovered && !row_focused {
                continue;
            }
            let hot = self.hover == Some((at, *target));
            self.paint_part(
                c,
                font,
                theme,
                index,
                *target,
                *r,
                hot,
                dim,
                row_focused,
                geo.control,
            );
        }
        // The headings of the two columns of a row of pairs
        if setting.kind == SettingKind::Pairs {
            let head = Rect::new(geo.control.x, geo.control.y, geo.control.width, 20.0 * z);
            let half = (head.width - 2.0 * (self.control_height() + 4.0 * z)) * 0.42;
            put_left(
                c,
                font,
                &resolved(&self.texts.pair_key),
                Rect::new(head.x + 8.0 * z, head.y, half, head.height),
                help_px,
                theme.quiet(),
            );
            put_left(
                c,
                font,
                &resolved(&self.texts.pair_value),
                Rect::new(head.x + half + 24.0 * z, head.y, half, head.height),
                help_px,
                theme.quiet(),
            );
        }
        c.fill_rect(Rect::new(rect.x, rect.bottom() - line::THIN, rect.width, line::THIN), theme.faint_line());
    }

    fn paint_title(
        &self,
        c: &mut Canvas,
        font: &Font,
        theme: &Theme,
        title: &str,
        rect: Rect,
        px: f32,
        dim: f32,
    ) {
        let ranges = search::highlight_ranges(title, &self.query.words);
        let ty = rect.y + 1.0;
        if ranges.is_empty() {
            put(
                c,
                font,
                title,
                Vec2::new(rect.x, ty),
                px,
                faded(theme.ink(), dim),
                rect,
            );
            return;
        }
        let mut from = 0;
        let mut paint = |until: usize, ink: Color| {
            let x = rect.x + font.offset_of(title, from, px);
            put(c, font, &title[from..until], Vec2::new(x, ty), px, faded(ink, dim), rect);
            from = until;
        };
        for range in &ranges {
            paint(range.start, theme.ink());
            paint(range.end, theme.chosen_ink());
        }
        paint(title.len(), theme.ink());
    }

    /// What the page shows for a value in a setting's text field.
    fn text_shown(&self, setting: &UiSetting) -> String {
        match self.values.get(&setting.key) {
            Some(Value::String(text)) => {
                if setting.kind == SettingKind::Secret {
                    "•".repeat(text.chars().count())
                } else {
                    text.clone()
                }
            }
            Some(Value::Number(n)) => setting.number_text(*n as f32),
            Some(Value::Null) | None => String::new(),
            Some(other) => horizon_hidl::write_value(other),
        }
    }

    /// Where the text of a field stands: at its left, and that of a number at its right, before its unit.
    pub(super) fn typed_area(&self, index: usize, target: Target, field: Rect, typed: &str, font: &Font) -> Rect {
        let pad = space::INNER * self.zoom;
        let mut area = Rect::new(field.x + pad, field.y, (field.width - pad * 2.0).max(1.0), field.height);
        if target == Target::Number {
            area.width = (area.width - self.unit_width(&self.settings[index], font)).max(1.0);
            let wide = font.offset_of(typed, typed.len(), self.body_px()) + line::MARK;
            let free = (area.width - wide).max(0.0);
            area.x += free;
            area.width -= free;
        }
        area
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_part(
        &self,
        c: &mut Canvas,
        font: &Font,
        theme: &Theme,
        index: usize,
        target: Target,
        r: Rect,
        hot: bool,
        dim: f32,
        row_focused: bool,
        control: Rect,
    ) {
        let setting = &self.settings[index];
        let z = self.zoom;
        let px = self.body_px();
        let help_px = self.help_px();
        let value = self.values.get(&setting.key);
        let editing = self.editor.as_ref().filter(|e| e.setting == index);
        let typing_here = |t: Target| editing.is_some_and(|e| e.target == t);
        match target {
            Target::Title => {}
            Target::Reset => {
                let ink = if hot { theme.ink() } else { theme.quiet() };
                let size = icon::ARROW * z * self.icon_scale();
                parts::sign(c, r, Icon::RESET, size, ink);
            }
            Target::Toggle => {
                let on = f32::from(matches!(value, Some(Value::Bool(true))));
                c.with_opacity(dim, |c| {
                    parts::switch_at(c, theme, r, [on, on], State::over(hot));
                });
            }
            Target::Segment(at) => {
                // The first one paints them all.
                let Some(names) = self.segments(setting).filter(|_| at == 0) else { return };
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let area = Rect::new(r.x, r.y, r.width * names.len() as f32, r.height);
                let chosen = value.and_then(Value::as_str).and_then(|now| setting.choices.iter().position(|choice| choice.eq_ignore_ascii_case(now)));
                let pointed = self.hover.and_then(|(entry, target)| match target {
                    Target::Segment(at) if self.entries.get(entry) == Some(&Entry::Row(index)) => Some(at),
                    _ => None,
                });
                c.with_opacity(dim, |c| parts::segments_at(c, font, theme, area, &names, [chosen, pointed], px));
            }
            Target::Dropdown => {
                let open = self.dropdown.as_ref().is_some_and(|d| d.setting == index);
                field(
                    c,
                    theme,
                    r,
                    open || (row_focused && editing.is_none()),
                    dim,
                );
                let chosen = match value {
                    Some(Value::String(chosen)) => resolved(&setting.label_of(chosen)).into_owned(),
                    _ => String::new(),
                };
                put_left(
                    c,
                    font,
                    &chosen,
                    Rect::new(r.x + 10.0 * z, r.y, r.width - 34.0 * z, r.height),
                    px,
                    faded(theme.ink(), dim),
                );
                chevron(
                    c,
                    Rect::new(r.right() - 26.0 * z, r.y, 20.0 * z, r.height),
                    true,
                    z,
                    faded(theme.quiet(), dim),
                );
            }
            Target::Number | Target::Text | Target::Component(_) => {
                let editing_this = editing
                    .is_some_and(|e| matches!(target, Target::Component(_)) || e.target == target);
                let caret = editing_this
                    && match (target, editing) {
                        (Target::Component(i), Some(e)) => e.active == i,
                        _ => true,
                    };
                let read_only = setting.read_only;
                if read_only {
                    c.rounded_rect(
                        r,
                        self.radius(),
                        theme.field().with_alpha(0.5),
                    );
                } else {
                    field(
                        c,
                        theme,
                        r,
                        caret || (row_focused && editing.is_none()),
                        dim,
                    );
                }
                if target == Target::Number && !setting.unit.is_empty() {
                    let place = Rect::new(r.x, r.y, (r.width - space::INNER * z).max(1.0), r.height);
                    put_right(c, font, &setting.unit, place, px, faded(theme.quiet(), dim));
                }
                if editing_this && let Some(e) = editing {
                    let line = match target {
                        Target::Component(i) => e.fields.get(i),
                        _ => e.fields.first(),
                    };
                    if let Some(line) = line {
                        let inner = self.typed_area(index, target, r, line.text(), font);
                        self.paint_line(c, font, theme, line, inner, px, caret, dim);
                    }
                    return;
                }
                let shown = match (target, value) {
                    (Target::Component(i), Some(Value::Vector(v))) => {
                        trim_number(v.get(i).copied().unwrap_or(0.0), 3)
                    }
                    (Target::Number, Some(Value::Number(n))) => setting.number_text(*n as f32),
                    (Target::Component(_), _) | (Target::Number, _) => String::new(),
                    _ => self.text_shown(setting),
                };
                let inner = self.typed_area(index, target, r, &shown, font);
                if shown.is_empty() && target == Target::Text && !setting.placeholder.is_empty() {
                    put_left(
                        c,
                        font,
                        &resolved(&setting.placeholder),
                        inner,
                        px,
                        faded(theme.quiet(), dim),
                    );
                } else {
                    put_left(c, font, &shown, inner, px, faded(theme.ink(), dim));
                }
            }
            Target::Slider => {
                let (least, most) = (setting.least, setting.most);
                let now = match value {
                    Some(Value::Number(n)) => *n as f32,
                    _ => least,
                };
                let share = ((now - least) / (most - least).max(f32::EPSILON)).clamp(0.0, 1.0);
                let label = Rect::new(control.x, r.y, 70.0 * z, r.height);
                put_right(
                    c,
                    font,
                    &said(setting, now),
                    label,
                    px,
                    faded(theme.ink(), dim),
                );
                let state = if self.capture == Some(Capture::Slider(index)) {
                    State::Pressed
                } else {
                    State::over(hot)
                };
                c.with_opacity(dim, |c| {
                    parts::slider(c, theme, r, Some(share), state);
                });
                if row_focused {
                    c.stroke_rect(
                        r,
                        theme.radius(corner::FIELD),
                        line::THIN,
                        theme.accent,
                    );
                }
            }
            Target::Shortcut => {
                let waiting = self.capture == Some(Capture::Shortcut(index));
                field(
                    c,
                    theme,
                    r,
                    waiting || (row_focused && editing.is_none()),
                    dim,
                );
                let inner = Rect::new(r.x + 10.0 * z, r.y, (r.width - 20.0 * z).max(1.0), r.height);
                if waiting {
                    let said = match self.chord_first {
                        Some((first, _)) => format!("{} …", format_key_stroke(first)),
                        None => resolved(&self.texts.press_a_key).into_owned(),
                    };
                    put_left(c, font, &said, inner, px, faded(theme.chosen_ink(), dim));
                } else {
                    let text = self.text_shown(setting);
                    if text.is_empty() && !setting.placeholder.is_empty() {
                        put_left(
                            c,
                            font,
                            &resolved(&setting.placeholder),
                            inner,
                            px,
                            faded(theme.quiet(), dim),
                        );
                    } else {
                        // Each key of the chord on a key cap
                        let mut x = inner.x;
                        for key in text.split_whitespace() {
                            let w = font.measure(key, help_px).x + 14.0 * z;
                            let cap = Rect::new(x, r.y + 4.0 * z, w, (r.height - 8.0 * z).max(1.0));
                            let round = theme.radius(corner::FIELD);
                            c.rounded_rect(cap, round, faded(theme.filled(), dim));
                            put_center(c, font, key, cap, help_px, faded(theme.ink(), dim));
                            x += w + 4.0 * z;
                        }
                    }
                }
            }
            Target::ShortcutClear => {
                if hot {
                    icon_ground(c, theme, r, z);
                }
                sign(c, r, Icon::CLOSE, z, faded(theme.quiet(), dim));
            }
            Target::Chip(at) => {
                let on = match value {
                    Some(Value::Array(items)) => items.iter().any(|v| {
                        v.as_str().is_some_and(|s| {
                            setting
                                .choices
                                .get(at)
                                .is_some_and(|c| c.eq_ignore_ascii_case(s))
                        })
                    }),
                    _ => false,
                };
                let ink = chip(c, theme, r, on, hot, dim);
                let label = setting.choices.get(at).map_or("", String::as_str);
                if on {
                    let w = font.measure(label, px).x;
                    let total = 14.0 * z + 5.0 * z + w;
                    let x = r.x + ((r.width - total) * 0.5).max(6.0 * z);
                    let place = Rect::new(x, r.y, 14.0 * z, r.height);
                    parts::sign(c, place, Icon::CHECK, icon::ARROW * z, ink);
                    put_left(
                        c,
                        font,
                        label,
                        Rect::new(x + 19.0 * z, r.y, r.width - (x - r.x) - 19.0 * z, r.height),
                        px,
                        ink,
                    );
                } else {
                    put_center(c, font, label, r, px, ink);
                }
            }
            Target::Card(at) => {
                let choice = setting.choices.get(at).cloned().unwrap_or_default();
                let on = matches!(value, Some(Value::String(s)) if *s == choice);
                let reason = self
                    .choice_disabled_reason_of
                    .as_ref()
                    .and_then(|of| of(&setting.key, &choice));
                let cdim = if reason.is_some() { dim * 0.5 } else { dim };
                let radius = self.card_radius();
                let ground = if on {
                    theme.chosen()
                } else if hot {
                    theme.filled_over()
                } else {
                    theme.filled()
                };
                c.rounded_rect(r, radius, faded(ground, cdim));
                if on {
                    c.stroke_rect(r, radius, line::MARK, faded(theme.accent, cdim));
                }
                if let Some(color) = setting.choice_colors.get(at) {
                    let side = control::SWATCH * z;
                    let inner = Rect::new(r.x + space::INNER * z, r.y, (r.width - space::INNER * 2.0 * z).max(1.0), r.height);
                    let swatch = Rect::new(inner.x, r.y + (r.height - side) * 0.5, side, side);
                    c.rounded_rect(swatch, theme.radius(corner::FIELD), faded(*color, cdim));
                    c.stroke_rect(swatch, theme.radius(corner::FIELD), line::THIN, faded(theme.line(), cdim));
                    let words = Rect { x: inner.x + side + space::INNER * z, width: (inner.width - side - space::INNER * z).max(1.0), ..inner };
                    let name = setting.label_at(Some(at), &choice);
                    parts::word(c, font, words, &resolved(&name), px, faded(theme.ink(), cdim));
                    return;
                }
                let mut text = inset(r, self.card_inset());
                let parsed_swatch = parse_swatch_color(&choice);
                if let Some(preview) = &self.card_preview_of {
                    let swatch = Rect::new(text.x, text.y, text.height, text.height);
                    let before = c.len();
                    preview(&setting.key, &choice, c, swatch);
                    if c.len() == before
                        && let Some(col) = parsed_swatch
                    {
                        c.rounded_rect(swatch, 4.0, faded(col, cdim));
                    }
                    c.stroke_rect(swatch, 4.0, 1.0, faded(theme.line(), cdim));
                    text.x += swatch.width + self.card_inset();
                    text.width = (text.width - swatch.width - self.card_inset()).max(1.0);
                } else if let Some(col) = parsed_swatch {
                    let swatch = Rect::new(text.x, text.y, text.height, text.height);
                    c.rounded_rect(swatch, 4.0, faded(col, cdim));
                    c.stroke_rect(swatch, 4.0, 1.0, faded(theme.line(), cdim));
                    text.x += swatch.width + self.card_inset();
                    text.width = (text.width - swatch.width - self.card_inset()).max(1.0);
                }
                let title = Rect::new(text.x, text.y, text.width, font.line_height(px) + 2.0);
                put_left(
                    c,
                    font,
                    &resolved(&setting.label_at(Some(at), &choice)),
                    title,
                    px,
                    faded(theme.ink(), cdim),
                );
                let help = reason.unwrap_or_else(|| setting.help_at(Some(at)).to_owned());
                let help = resolved(&help).into_owned();
                if !help.is_empty() {
                    let area = Rect::new(
                        text.x,
                        title.bottom() + 2.0,
                        text.width,
                        (text.bottom() - title.bottom() - 2.0).max(1.0),
                    );
                    let lines = font.wrap(&help, help_px * 0.92, area.width);
                    let lh = font.line_height(help_px * 0.92);
                    for (i, range) in lines
                        .iter()
                        .enumerate()
                        .take(((area.height / lh).floor() as usize).max(1))
                    {
                        put(
                            c,
                            font,
                            &help[range.clone()],
                            Vec2::new(area.x, area.y + i as f32 * lh),
                            help_px * 0.92,
                            faded(theme.quiet(), cdim),
                            area,
                        );
                    }
                }
                if on {
                    let place = Rect::new(r.right() - 22.0 * z, r.y + 4.0 * z, 16.0 * z, 16.0 * z);
                    sign(c, place, Icon::CHECK, z, faded(theme.chosen_ink(), cdim));
                }
            }
            Target::Button(which) => {
                let label = resolved(setting.buttons.get(which).map_or("", String::as_str));
                button(c, font, theme, r, &label, px, hot, dim);
            }
            Target::StatusAction => {
                let label = self.status_action_label(&setting.key).unwrap_or_default();
                button(
                    c,
                    font,
                    theme,
                    r,
                    &resolved(&label),
                    help_px,
                    hot,
                    dim,
                );
            }
            Target::ListItem(i) | Target::PairItem(i) => {
                let is_pair = matches!(target, Target::PairItem(_));
                let editing_line = editing.is_some_and(|e| e.target == target);
                // The second rectangle of a line is its edit button
                let is_button = r.width <= self.control_height() + 1.0;
                if is_button {
                    if hot {
                        icon_ground(c, theme, r, z);
                    }
                    sign(c, r, Icon::EDIT, z, faded(theme.quiet(), dim));
                    return;
                }
                if editing_line {
                    self.paint_editor_fields(c, font, theme, r, px, is_pair, dim);
                    return;
                }
                c.with_opacity(dim, |c| {
                    parts::field(c, theme, r, true, State::over(hot));
                });
                if is_pair {
                    let (key, text) = pairs_of(value).get(i).cloned().unwrap_or_default();
                    let half = r.width * 0.42;
                    put_left(
                        c,
                        font,
                        &key,
                        Rect::new(r.x + 8.0 * z, r.y, half - 12.0 * z, r.height),
                        px,
                        faded(theme.ink(), dim),
                    );
                    put_left(
                        c,
                        font,
                        "=",
                        Rect::new(r.x + half - 6.0 * z, r.y, 12.0 * z, r.height),
                        px,
                        faded(theme.quiet(), dim),
                    );
                    put_left(
                        c,
                        font,
                        &text,
                        Rect::new(
                            r.x + half + 14.0 * z,
                            r.y,
                            r.width - half - 20.0 * z,
                            r.height,
                        ),
                        px,
                        faded(theme.ink(), dim),
                    );
                } else {
                    let items = list_items(value);
                    put_left(
                        c,
                        font,
                        items.get(i).map_or("", String::as_str),
                        Rect::new(r.x + 8.0 * z, r.y, r.width - 16.0 * z, r.height),
                        px,
                        faded(theme.ink(), dim),
                    );
                }
            }
            Target::ListRemove(_) | Target::PairRemove(_) => {
                if hot {
                    icon_ground(c, theme, r, z);
                }
                let ink = if hot { theme.wrong() } else { theme.quiet() };
                sign(c, r, Icon::CLOSE, z, faded(ink, dim));
            }
            Target::ListAdd | Target::PairAdd => {
                if typing_here(target) {
                    self.paint_editor_fields(
                        c,
                        font,
                        theme,
                        r,
                        px,
                        matches!(target, Target::PairAdd),
                        dim,
                    );
                } else {
                    button(
                        c,
                        font,
                        theme,
                        r,
                        &resolved(&self.texts.add_item),
                        px,
                        hot,
                        dim,
                    );
                }
            }
            Target::EditorOk => {
                if hot {
                    icon_ground(c, theme, r, z);
                }
                sign(c, r, Icon::CHECK, z, faded(theme.go(), dim));
            }
            Target::EditorCancel => {
                if hot {
                    icon_ground(c, theme, r, z);
                }
                sign(c, r, Icon::CLOSE, z, faded(theme.quiet(), dim));
            }
        }
    }

    /// The field or the two fields of a list or pairs line being typed into.
    fn paint_editor_fields(
        &self,
        c: &mut Canvas,
        font: &Font,
        theme: &Theme,
        r: Rect,
        px: f32,
        pair: bool,
        dim: f32,
    ) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let z = self.zoom;
        let setting = &self.settings[editor.setting];
        let boxes: Vec<Rect> = if pair {
            let half = (r.width - 6.0 * z) * 0.42;
            vec![
                Rect::new(r.x, r.y, half, r.height),
                Rect::new(
                    r.x + half + 6.0 * z,
                    r.y,
                    (r.width - half - 6.0 * z).max(1.0),
                    r.height,
                ),
            ]
        } else {
            vec![r]
        };
        for (i, (rect, line)) in boxes.iter().zip(&editor.fields).enumerate() {
            let active = i == editor.active;
            field(c, theme, *rect, active, dim);
            let inner = Rect::new(
                rect.x + 8.0 * z,
                rect.y,
                (rect.width - 16.0 * z).max(1.0),
                rect.height,
            );
            if line.is_empty() {
                let hint = match (pair, i) {
                    (true, 0) => &setting.key_placeholder,
                    (true, _) => &setting.value_placeholder,
                    _ => &setting.placeholder,
                };
                put_left(c, font, &resolved(hint), inner, px, faded(theme.quiet(), dim));
            }
            self.paint_line(c, font, theme, line, inner, px, active, dim);
        }
    }

    // ----- the dropdown over the rows ---------------------------------------------------------------------------

    fn dropdown_geometry(&self, bounds: Rect) -> Option<(Rect, Vec<String>, usize)> {
        // The list's rectangle, the label of every choice and the one lit
        let open = self.dropdown.as_ref()?;
        let font = self.last_font.as_ref()?;
        let setting = &self.settings[open.setting];
        let at = self
            .entries
            .iter()
            .position(|e| *e == Entry::Row(open.setting))?;
        let rect = self
            .visible_entries(bounds, font)
            .into_iter()
            .find(|(i, _)| *i == at)?
            .1;
        let geo = self.row_geo(open.setting, rect, font);
        let (_, anchor) = self
            .row_parts(open.setting, rect, &geo, font)
            .into_iter()
            .find(|(t, _)| *t == Target::Dropdown)?;
        let z = self.zoom;
        let row_h = 28.0 * z;
        let shown = setting.choices.len().min(DROPDOWN_ROWS);
        let h = shown as f32 * row_h + 8.0 * z;
        let below = anchor.bottom() + 2.0;
        let y = if below + h > bounds.bottom() && anchor.y - h - 2.0 >= bounds.y {
            anchor.y - h - 2.0
        } else {
            below
        };
        let labels = setting
            .choices
            .iter()
            .enumerate()
            .map(|(i, choice)| resolved(&setting.label_at(Some(i), choice)).into_owned())
            .collect();
        Some((
            Rect::new(anchor.x, y, anchor.width, h),
            labels,
            open.highlight,
        ))
    }

    pub(super) fn dropdown_bounds(&self, bounds: Rect) -> Option<Rect> {
        self.dropdown_geometry(bounds).map(|(r, _, _)| r)
    }

    /// The options of the open dropdown in its viewport: each one's place in the choices and its rectangle.
    pub(super) fn dropdown_options(&self, bounds: Rect) -> Vec<(usize, Rect)> {
        let Some((list, labels, _)) = self.dropdown_geometry(bounds) else {
            return Vec::new();
        };
        let first = self.dropdown.as_ref().map_or(0, |d| d.first);
        let row_h = 28.0 * self.zoom;
        let shown = labels.len().min(DROPDOWN_ROWS);
        let first = first.min(labels.len() - shown);
        (0..shown)
            .map(|i| {
                (
                    first + i,
                    Rect::new(
                        list.x + 4.0,
                        list.y + 4.0 * self.zoom + i as f32 * row_h,
                        list.width - 8.0 - if labels.len() > shown { 6.0 } else { 0.0 },
                        row_h,
                    ),
                )
            })
            .collect()
    }

    pub(super) fn paint_dropdown(&self, ctx: &mut Paint<'_>) {
        let Some((list, labels, highlight)) = self.dropdown_geometry(ctx.bounds) else {
            return;
        };
        let font = ctx.font;
        let theme = ctx.theme;
        let z = self.zoom;
        let setting = self.dropdown.as_ref().map(|d| &self.settings[d.setting]);
        parts::popup(ctx.canvas, theme, list);
        let options = self.dropdown_options(ctx.bounds);
        let chosen = setting.and_then(|s| match self.values.get(&s.key) {
            Some(Value::String(v)) => s.choices.iter().position(|c| c == v),
            _ => None,
        });
        for (i, rect) in &options {
            let (i, label) = (*i, &labels[*i]);
            let reason = setting.and_then(|s| {
                self.choice_disabled_reason_of
                    .as_ref()
                    .and_then(|of| of(&s.key, &s.choices[i]))
            });
            if i == highlight {
                let round = theme.radius(corner::FIELD);
                ctx.canvas.rounded_rect(*rect, round, theme.filled());
            }
            let color = if reason.is_some() {
                faded(theme.ink(), OFF)
            } else {
                theme.ink()
            };
            put_left(
                ctx.canvas,
                font,
                label,
                Rect::new(rect.x + 8.0 * z, rect.y, rect.width - 32.0 * z, rect.height),
                self.body_px(),
                color,
            );
            if chosen == Some(i) {
                let place = Rect::new(rect.right() - 24.0 * z, rect.y, 18.0 * z, rect.height);
                sign(ctx.canvas, place, Icon::CHECK, z, theme.chosen_ink());
            }
        }
        // A list longer than its viewport shows where it is
        if labels.len() > options.len() {
            let track = Rect::new(
                list.right() - 8.0,
                list.y + 4.0 * z,
                4.0,
                (list.height - 8.0 * z).max(1.0),
            );
            let first = options.first().map_or(0, |(i, _)| *i);
            let thumb_h = (track.height * options.len() as f32 / labels.len() as f32).max(12.0);
            let travel = (labels.len() - options.len()).max(1) as f32;
            let thumb_y = track.y + first as f32 / travel * (track.height - thumb_h);
            let thumb = Rect::new(track.x, thumb_y, track.width, thumb_h);
            parts::scroll(ctx.canvas, theme, thumb, State::Rest);
        }
    }
}

impl SettingsPage {
    /// Where the keyboard help sits and how many lines it has: the page's bottom right corner, a line to a key, sized
    /// from the page's own text size (no font is needed, so the overlay's bounds can be asked for without one).
    pub(super) fn help_card(&self, bounds: Rect) -> Option<(Rect, usize)> {
        if !self.help_shown {
            return None;
        }
        let lines = self.keyboard_help().len();
        let z = self.zoom;
        let line = self.help_px() * 1.5;
        let width = (460.0 * z).min((bounds.width - 24.0 * z).max(120.0));
        let height = ((lines as f32 + 1.0) * line + 2.0 * self.card_inset())
            .min((bounds.height - 24.0 * z).max(line + 2.0 * self.card_inset()));
        Some((
            Rect::new(
                bounds.right() - width - 16.0 * z,
                bounds.bottom() - height - 16.0 * z,
                width,
                height,
            ),
            lines,
        ))
    }

    /// The keyboard help for where the keyboard is, a card over the page's corner, the keys down the left.
    pub(super) fn paint_help(&self, ctx: &mut Paint<'_>) {
        let Some((card, _)) = self.help_card(ctx.bounds) else {
            return;
        };
        let (font, theme) = (ctx.font, ctx.theme);
        let px = self.help_px();
        let line = px * 1.5;
        let inset = self.card_inset();
        parts::popup(ctx.canvas, theme, card);
        let keys_w = card.width * 0.4;
        let mut y = card.y + inset;
        put_left(
            ctx.canvas,
            font,
            &localized("@settings.help.title", "Keyboard"),
            Rect::new(card.x + inset, y, card.width - 2.0 * inset, line),
            px,
            theme.quiet(),
        );
        y += line;
        for help in self.keyboard_help() {
            put_left(
                ctx.canvas,
                font,
                &resolved(&help.keys),
                Rect::new(card.x + inset, y, keys_w - inset, line),
                px,
                theme.ink(),
            );
            put_left(
                ctx.canvas,
                font,
                &resolved(&help.does),
                Rect::new(card.x + keys_w, y, card.width - keys_w - inset, line),
                px,
                theme.quiet(),
            );
            y += line;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MemorySource;

    #[test]
    fn the_height_of_the_list_is_where_its_last_item_ends() {
        let groups = ["", "Look · Text", "Look · Color", "Files", "Look · Motion", "Tests"];
        let setting = |at: usize| UiSetting::new(format!("setting{at}"), format!("Shown {at}"), SettingKind::Flag, "What it changes.").group(groups[at % groups.len()]);
        let mut page = SettingsPage::new().with_source(MemorySource::new("test", (0..24).map(setting).collect(), Vec::new()));
        let mut heights = Vec::new();
        let mut look = |page: &mut SettingsPage| {
            page.rebuild();
            let ends = page.nav_rects(Rect::new(0.0, page.nav_scroll, 0.0, 0.0), &page.nav_items()).last().map_or(0.0, |last| last.bottom());
            assert!((page.nav_total() - ends).abs() < 0.01, "{} and {ends}", page.nav_total());
            heights.push(ends);
        };
        look(&mut page);
        page.toggle_part("Look");
        look(&mut page);
        page.common = vec!["setting3".to_owned()];
        look(&mut page);
        page.set_search("Shown 9");
        look(&mut page);
        page.set_search("nothing has this name");
        look(&mut page);
        assert!(heights.windows(2).all(|two| two[0] != two[1]), "{heights:?}");
    }
}
