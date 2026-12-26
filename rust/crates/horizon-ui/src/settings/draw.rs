//! Painting the settings page and finding where each of its controls is (`SettingRow`'s controls and `SettingsPage`'s
//! search, chips and sections down the left). Only the rows in sight are painted.
use super::model::*;
use super::page::*;
use super::said::{localized, resolved};
use super::search;
use crate::Paint;
use crate::commands::format_key_stroke;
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

fn field(c: &mut Canvas, theme: &Theme, rect: Rect, focused: bool, dim: f32, radius: f32) {
    c.rounded_rect(rect, radius, faded(theme.sunken(), dim));
    c.stroke_rect(
        rect,
        radius,
        if focused { 1.5 } else { 1.0 },
        faded(
            if focused {
                theme.accent
            } else {
                theme.hairline_strong()
            },
            dim,
        ),
    );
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
    radius: f32,
) {
    let fill = if hot {
        mix(theme.control(), theme.hover)
    } else {
        theme.control()
    };
    c.rounded_rect(rect, radius, faded(fill, dim));
    c.stroke_rect(rect, radius, 1.0, faded(theme.border, dim));
    put_center(c, font, label, rect, px, faded(theme.text, dim));
}

fn mix(a: Color, b: Color) -> Color {
    let t = b.a;
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a,
    )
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

fn chevron(c: &mut Canvas, rect: Rect, open: bool, color: Color) {
    let s = (rect.height.min(rect.width) * 0.22).max(2.5);
    let m = rect.center();
    let (a, b, d) = if open {
        (
            Vec2::new(m.x - s, m.y - s * 0.5),
            Vec2::new(m.x + s, m.y - s * 0.5),
            Vec2::new(m.x, m.y + s * 0.7),
        )
    } else {
        (
            Vec2::new(m.x - s * 0.5, m.y - s),
            Vec2::new(m.x - s * 0.5, m.y + s),
            Vec2::new(m.x + s * 0.7, m.y),
        )
    };
    c.fill_triangle(a, b, d, color);
}

fn cross(c: &mut Canvas, rect: Rect, color: Color) {
    let m = rect.center();
    let s = rect.width.min(rect.height) * 0.2;
    c.line(
        Vec2::new(m.x - s, m.y - s),
        Vec2::new(m.x + s, m.y + s),
        1.6,
        color,
    );
    c.line(
        Vec2::new(m.x - s, m.y + s),
        Vec2::new(m.x + s, m.y - s),
        1.6,
        color,
    );
}

/// A funnel, for the filters at the end of the search.
fn funnel(c: &mut Canvas, rect: Rect, color: Color) {
    let m = rect.center();
    let s = rect.width.min(rect.height) * 0.2;
    let top = m.y - s;
    let neck = Vec2::new(m.x, m.y + s * 0.2);
    c.line(Vec2::new(m.x - s, top), Vec2::new(m.x + s, top), 1.6, color);
    c.line(
        Vec2::new(m.x - s, top),
        Vec2::new(m.x - s * 0.25, neck.y),
        1.6,
        color,
    );
    c.line(
        Vec2::new(m.x + s, top),
        Vec2::new(m.x + s * 0.25, neck.y),
        1.6,
        color,
    );
    c.line(neck, Vec2::new(m.x, m.y + s), 1.6, color);
}

fn pencil(c: &mut Canvas, rect: Rect, color: Color) {
    let m = rect.center();
    let s = rect.width.min(rect.height) * 0.22;
    c.line(
        Vec2::new(m.x - s, m.y + s),
        Vec2::new(m.x + s, m.y - s),
        2.0,
        color,
    );
    c.line(
        Vec2::new(m.x - s, m.y + s),
        Vec2::new(m.x - s, m.y + s * 0.4),
        1.4,
        color,
    );
}

fn check(c: &mut Canvas, rect: Rect, color: Color) {
    let m = rect.center();
    let s = rect.width.min(rect.height) * 0.25;
    c.polyline(
        &[
            Vec2::new(m.x - s, m.y),
            Vec2::new(m.x - s * 0.3, m.y + s * 0.8),
            Vec2::new(m.x + s, m.y - s * 0.7),
        ],
        1.8,
        color,
    );
}

/// The way back to the default: an open circle with an arrow head.
fn reset_icon(c: &mut Canvas, rect: Rect, color: Color, scale: f32) {
    let m = rect.center();
    let r = rect.width.min(rect.height) * 0.28 * scale;
    let points: Vec<Vec2> = (0..=14)
        .map(|i| {
            let angle = (-60.0 + i as f32 * 20.0).to_radians() - std::f32::consts::FRAC_PI_2;
            Vec2::new(m.x + r * angle.cos(), m.y + r * angle.sin())
        })
        .collect();
    c.polyline(&points, 1.5, color);
    let tip = points[0];
    c.fill_triangle(
        Vec2::new(tip.x - r * 0.6, tip.y - r * 0.1),
        Vec2::new(tip.x + r * 0.3, tip.y - r * 0.7),
        Vec2::new(tip.x + r * 0.4, tip.y + r * 0.5),
        color,
    );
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
        for (part, run, groups) in self.nav_runs() {
            let folded = self.collapsed_parts.contains(&part);
            items.push(NavItem {
                chrome: Chrome::NavPart(part.clone(), run),
                label: part.clone(),
                indent: false,
                count: self.groups_count(&groups),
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
                    count: 0,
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

    /// The places of the nav items in screen space, scrolled.
    pub(super) fn nav_rects(&self, nav: Rect, count: usize) -> Vec<Rect> {
        let h = self.nav_item_height();
        (0..count)
            .map(|i| Rect::new(nav.x, nav.y + i as f32 * h - self.nav_scroll, nav.width, h))
            .collect()
    }

    pub(super) fn nav_total(&self) -> f32 {
        self.nav_items().len() as f32 * self.nav_item_height()
    }

    /// The chips under the search and where they are.
    pub(super) fn chip_rects(&self, area: Rect, font: &Font) -> Vec<(Chrome, String, bool, Rect)> {
        let z = self.zoom;
        let mut x = area.x;
        let mut out = Vec::new();
        for (chrome, label, on) in self.chips() {
            let w = font.measure(&label, self.help_px()).x + 24.0 * z;
            out.push((chrome, label, on, Rect::new(x, area.y, w, area.height)));
            x += w + 6.0 * z;
        }
        out
    }

    /// Where the reset-all text is at the end of the chips' line.
    pub(super) fn reset_all_rect(&self, area: Rect, font: &Font) -> Option<Rect> {
        if self.modified.is_empty() {
            return None;
        }
        let w = font
            .measure(&resolved(&self.texts.reset_all), self.help_px())
            .x
            + 12.0 * self.zoom;
        Some(Rect::new(area.right() - w, area.y, w, area.height))
    }

    /// The buttons at the end of a row's controls, how wide each is.
    fn button_rects(&self, setting: &UiSetting, ctl: Rect, font: &Font) -> Vec<Rect> {
        let z = self.zoom;
        let h = self.control_height();
        let y = ctl.bottom() - h;
        let mut x = ctl.x;
        let mut out = Vec::new();
        for label in &setting.buttons {
            let w = (font.measure(&resolved(label), self.body_px()).x + 24.0 * z).max(84.0 * z);
            out.push(Rect::new(x, y, w, h));
            x += w + 6.0 * z;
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
            rect.y + geo.pad_y,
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
        let editing = self.editor.as_ref().filter(|e| e.setting == index);
        match setting.kind {
            SettingKind::Flag => {
                let th = (h * 0.7).round();
                let tw = (th * 1.8).round();
                parts.push((
                    Target::Toggle,
                    Rect::new(main.x, main.y + (h - th) * 0.5, tw, th),
                ));
            }
            SettingKind::Choice => {
                parts.push((Target::Dropdown, Rect::new(main.x, main.y, main.width, h)))
            }
            SettingKind::Number | SettingKind::Whole => {
                if setting.slider && setting.most > setting.least {
                    let said = 70.0 * z;
                    parts.push((
                        Target::Slider,
                        Rect::new(
                            main.x + said + 8.0 * z,
                            main.y,
                            (main.width - said - 8.0 * z).max(1.0),
                            h,
                        ),
                    ));
                } else {
                    let w = main.width.min(200.0 * z);
                    parts.push((Target::Number, Rect::new(main.x, main.y, w, h)));
                }
            }
            SettingKind::Text | SettingKind::Secret => {
                parts.push((Target::Text, Rect::new(main.x, main.y, main.width, h)));
            }
            SettingKind::Shortcut => {
                let has = matches!(self.values.get(&setting.key), Some(Value::String(s)) if !s.is_empty());
                let clear = if has { h } else { 0.0 };
                parts.push((
                    Target::Shortcut,
                    Rect::new(main.x, main.y, (main.width - clear - 4.0 * z).max(1.0), h),
                ));
                if has {
                    parts.push((
                        Target::ShortcutClear,
                        Rect::new(main.right() - h, main.y, h, h),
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
                let gap = self.row_gap();
                for at in 0..setting.choices.len() {
                    let (col, line) = (at % cols, at / cols);
                    parts.push((
                        Target::Card(at),
                        Rect::new(
                            main.x + col as f32 * (w + gap),
                            main.y + line as f32 * (self.card_height() + gap),
                            w,
                            self.card_height(),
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
            let line_h = font.line_height(help_px);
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

        // The title row
        if let Some(title) = frame.title {
            put_left(
                ctx.canvas,
                font,
                &resolved(&self.title),
                title,
                px * 1.25,
                theme.text,
            );
            let close = Rect::new(
                title.right() - title.height,
                title.y,
                title.height,
                title.height,
            );
            if self.hover_chrome == Some(Chrome::Close) {
                ctx.canvas.rounded_rect(close, self.radius(), theme.hover);
            }
            cross(ctx.canvas, close, theme.muted);
        }

        // The search
        let search = frame.search;
        let searching_focus = focused && self.focus == Focus::Search;
        field(
            ctx.canvas,
            theme,
            search,
            searching_focus,
            1.0,
            self.radius(),
        );
        let found = self.found_text();
        let (filter, clear) = self.search_buttons(search);
        let clear_w = filter.width + clear.map_or(0.0, |r| r.width);
        let found_w = if found.is_empty() {
            0.0
        } else {
            font.measure(&found, help_px).x + 14.0 * z
        };
        let inner = Rect::new(
            search.x + 10.0 * z,
            search.y,
            (search.width - 20.0 * z - clear_w - found_w).max(1.0),
            search.height,
        );
        if self.search.is_empty() {
            let placeholder = if self.common.is_empty() {
                &self.texts.search_placeholder
            } else {
                &self.texts.search_placeholder_common
            };
            put_left(
                ctx.canvas,
                font,
                &resolved(placeholder),
                inner,
                px,
                theme.muted,
            );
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
        if found_w > 0.0 {
            let r = Rect::new(
                search.right() - clear_w - found_w - 4.0 * z,
                search.y,
                found_w,
                search.height,
            );
            put_right(ctx.canvas, font, &found, r, help_px, theme.muted);
        }
        if let Some(r) = clear {
            if self.hover_chrome == Some(Chrome::SearchClear) {
                ctx.canvas
                    .rounded_rect(inset(r, 4.0 * z), self.radius(), theme.hover);
            }
            cross(ctx.canvas, r, theme.muted);
        }
        let filtering = self.hover_chrome == Some(Chrome::Filter)
            || self.query.only_modified
            || self.query.only_common;
        if self.hover_chrome == Some(Chrome::Filter) {
            ctx.canvas
                .rounded_rect(inset(filter, 4.0 * z), self.radius(), theme.hover);
        }
        funnel(
            ctx.canvas,
            filter,
            if filtering { theme.accent } else { theme.muted },
        );

        // The chips
        if let Some(area) = frame.chips {
            for (chrome, label, on, r) in self.chip_rects(area, font) {
                let hot = self.hover_chrome.as_ref() == Some(&chrome);
                let fill = if on {
                    theme.accent.with_alpha(0.18)
                } else {
                    theme.control()
                };
                ctx.canvas.rounded_rect(
                    r,
                    r.height * 0.5,
                    if hot && !on {
                        mix(fill, theme.hover)
                    } else {
                        fill
                    },
                );
                ctx.canvas.stroke_rect(
                    r,
                    r.height * 0.5,
                    1.0,
                    if on {
                        theme.accent.with_alpha(0.8)
                    } else {
                        theme.border
                    },
                );
                put_center(ctx.canvas, font, &label, r, help_px, theme.text);
            }
            if let Some(r) = self.reset_all_rect(area, font) {
                let hot = self.hover_chrome == Some(Chrome::ResetAll);
                put_center(
                    ctx.canvas,
                    font,
                    &resolved(&self.texts.reset_all),
                    r,
                    help_px,
                    if hot { theme.accent } else { theme.muted },
                );
            }
        }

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
        line: &super::edit::LineEdit,
        rect: Rect,
        px: f32,
        caret: bool,
        dim: f32,
    ) {
        let ty = text_y(font, px, rect);
        let x = rect.x - line.scroll;
        if let Some((from, to)) = line.selection_span(font, px) {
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
            line.text(),
            Vec2::new(x, ty),
            px,
            faded(theme.text, dim),
            rect,
        );
        if caret {
            let cx = x + line.caret_x(font, px);
            self.caret_at.set(Some(Rect::new(cx, rect.y, 1.5, rect.height)));
            c.clipped(
                Rect::new(rect.x - 2.0, rect.y, rect.width + 4.0, rect.height),
                |c| {
                    c.fill_rect(
                        Rect::new(cx, rect.y + 4.0, 1.5, (rect.height - 8.0).max(1.0)),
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
        let px = self.body_px() * 0.95;
        let items = self.nav_items();
        let rects = self.nav_rects(nav, items.len());
        let focused_stop = match &self.focus {
            stop @ (Focus::Nav(_) | Focus::Part(..)) if ctx.focused => Some(stop.clone()),
            _ => None,
        };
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
                if item.lit {
                    c.rounded_rect(*r, self.radius(), theme.accent.with_alpha(0.12));
                    c.fill_rect(
                        Rect::new(r.x, r.y + 5.0 * z, 3.0 * z, r.height - 10.0 * z),
                        theme.accent,
                    );
                } else if hot {
                    c.rounded_rect(*r, self.radius(), theme.hover);
                }
                if keyed {
                    c.stroke_rect(*r, self.radius(), 1.5, theme.accent);
                }
                let indent = if item.indent { 18.0 * z } else { 0.0 };
                let mut label = Rect::new(
                    r.x + 10.0 * z + indent,
                    r.y,
                    (r.width - 20.0 * z - indent).max(1.0),
                    r.height,
                );
                if let Some(folded) = item.folded {
                    chevron(
                        c,
                        Rect::new(r.x + 2.0 * z, r.y, 16.0 * z, r.height),
                        !folded,
                        theme.muted,
                    );
                    label.x += 12.0 * z;
                    label.width = (label.width - 12.0 * z).max(1.0);
                }
                let count = if item.count > 0 {
                    item.count.to_string()
                } else {
                    String::new()
                };
                if !count.is_empty() {
                    let w = font.measure(&count, px * 0.85).x + 12.0 * z;
                    let pill = Rect::new(
                        r.right() - w - 6.0 * z,
                        r.y + 5.0 * z,
                        w,
                        r.height - 10.0 * z,
                    );
                    c.rounded_rect(pill, pill.height * 0.5, theme.accent.with_alpha(0.22));
                    put_center(c, font, &count, pill, px * 0.85, theme.text);
                    label.width = (label.width - w - 6.0 * z).max(1.0);
                }
                let color = if item.folded.is_some() {
                    theme.text
                } else if item.lit {
                    theme.text
                } else {
                    theme.muted
                };
                put_left(c, font, &item.label, label, px, color);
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
        ctx.canvas.clipped(clip, |c| {
            for (at, rect) in &visible {
                match &self.entries[*at] {
                    Entry::Heading(group) => self.paint_heading(c, font, theme, group, *rect),
                    Entry::Advanced(group) => {
                        let open = self.advanced_open.contains(group);
                        let hot =
                            self.hover_chrome.is_none() && self.hover == Some((*at, Target::Title));
                        if hot {
                            c.rounded_rect(*rect, self.radius(), theme.hover);
                        }
                        chevron(
                            c,
                            Rect::new(rect.x + 6.0 * z, rect.y, 18.0 * z, rect.height),
                            open,
                            theme.muted,
                        );
                        put_left(
                            c,
                            font,
                            &resolved(&self.texts.advanced),
                            Rect::new(
                                rect.x + 28.0 * z,
                                rect.y,
                                rect.width - 28.0 * z,
                                rect.height,
                            ),
                            self.body_px(),
                            theme.muted,
                        );
                    }
                    Entry::Nothing => {
                        let r = Rect::new(rect.x, rect.y + 24.0 * z, rect.width, 28.0 * z);
                        put_center(
                            c,
                            font,
                            &self.nothing_text(),
                            r,
                            self.body_px() * 1.1,
                            theme.muted,
                        );
                        let w = font
                            .measure(&resolved(&self.texts.clear_search), self.help_px())
                            .x
                            + 28.0 * z;
                        let button_rect = Rect::new(
                            rect.x + (rect.width - w) * 0.5,
                            r.bottom() + 8.0 * z,
                            w,
                            28.0 * z,
                        );
                        let hot = self.hover_chrome == Some(Chrome::SearchClear);
                        button(
                            c,
                            font,
                            theme,
                            button_rect,
                            &resolved(&self.texts.clear_search),
                            self.help_px(),
                            hot,
                            1.0,
                            self.radius(),
                        );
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
            ctx.canvas.rounded_rect(
                thumb,
                thumb.width * 0.5,
                theme.muted.with_alpha(if lit { 0.85 } else { 0.5 }),
            );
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

    fn paint_heading(&self, c: &mut Canvas, font: &Font, theme: &Theme, group: &str, rect: Rect) {
        let z = self.zoom;
        let px = self.body_px() * 1.2;
        let title = self.group_title(group);
        let mut text = Rect::new(
            rect.x + 4.0 * z,
            rect.y + 6.0 * z,
            rect.width - 8.0 * z,
            rect.height - 6.0 * z,
        );
        if self.collapsible_sections {
            chevron(
                c,
                Rect::new(text.x, text.y, 18.0 * z, text.height),
                !self.folded.contains(group),
                theme.muted,
            );
            text.x += 22.0 * z;
            text.width -= 22.0 * z;
        }
        let shown = if title.contains(" · ") {
            title.replace(" · ", "  ›  ")
        } else {
            title
        };
        put_left(c, font, &shown, text, px, theme.text);
        c.fill_rect(
            Rect::new(rect.x, rect.bottom() - 1.0, (rect.width - 16.0).max(0.0), 1.0),
            theme.hairline(),
        );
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
            0.45
        } else if self.parent_off(setting) {
            // C# SettingRow.cs:34 DIMMED = 0.65f ("At half it was near enough gone, and it can still be set")
            0.65
        } else {
            1.0
        };
        let px = self.body_px();
        let help_px = self.help_px();
        let row = Rect::new(
            rect.x,
            rect.y,
            rect.width,
            (rect.height - self.row_gap() * 0.5).max(1.0),
        );

        let hovered = self.hover.is_some_and(|(h, _)| h == at);
        if hovered {
            c.rounded_rect(
                row,
                self.radius(),
                theme.hover.with_alpha(theme.hover.a * 0.5),
            );
        }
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
            c.fill_rect(
                Rect::new(
                    row.x,
                    row.y + 4.0 * z,
                    3.0 * z,
                    (row.height - 8.0 * z).max(1.0),
                ),
                theme.accent,
            );
        }
        let row_focused = focused && self.focus == Focus::Row(index);
        if row_focused {
            c.stroke_rect(row, self.radius(), 1.5, theme.accent.with_alpha(0.8));
        }

        // The name, lit where the search found it, then what it was found by and a note
        let title = Rect::new(
            rect.x + geo.pad_x,
            rect.y + geo.pad_y,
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
            c.rounded_rect(r, r.height * 0.5, theme.accent.with_alpha(0.16));
            put_center(c, font, &pill, r, help_px * 0.9, faded(theme.text, dim));
            pill_x += w + 6.0 * z;
        }

        // Its sentence and the lines under it
        let line_h = font.line_height(help_px);
        let mut y = title.bottom();
        let block = &geo.block;
        for range in &block.help {
            let text = &block.help_text[range.clone()];
            put(
                c,
                font,
                text,
                Vec2::new(title.x, y),
                help_px,
                faded(theme.readable_muted(), dim),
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
                faded(theme.text, dim),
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
                faded(theme.warning(), dim),
                Rect::new(title.x, y, geo.text_w + 2.0, line_h),
            );
            y += line_h;
        }

        for (target, r) in &parts {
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
                theme.muted,
            );
            put_left(
                c,
                font,
                &resolved(&self.texts.pair_value),
                Rect::new(head.x + half + 24.0 * z, head.y, half, head.height),
                help_px,
                theme.muted,
            );
        }
        c.fill_rect(
            Rect::new(
                row.x + 4.0 * z,
                rect.bottom() - 1.0,
                (row.width - 4.0 * z - 16.0).max(0.0),
                1.0,
            ),
            theme.hairline(),
        );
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
                faded(theme.text, dim),
                rect,
            );
            return;
        }
        let mut x = rect.x;
        let mut from = 0;
        let paint = |c: &mut Canvas, text: &str, lit: bool, x: &mut f32| {
            if text.is_empty() {
                return;
            }
            put(
                c,
                font,
                text,
                Vec2::new(*x, ty),
                px,
                faded(if lit { theme.accent } else { theme.text }, dim),
                rect,
            );
            *x += font.measure(text, px).x;
        };
        for range in &ranges {
            paint(c, &title[from..range.start], false, &mut x);
            paint(c, &title[range.clone()], true, &mut x);
            from = range.end;
        }
        paint(c, &title[from..], false, &mut x);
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
            Some(Value::Number(n)) => trim_number(*n as f32, 3),
            Some(Value::Null) | None => String::new(),
            Some(other) => horizon_hidl::write_value(other),
        }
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
                if hot {
                    c.rounded_rect(r, r.height * 0.5, theme.hover);
                }
                reset_icon(
                    c,
                    r,
                    if hot { theme.accent } else { theme.muted },
                    self.icon_scale(),
                );
            }
            Target::Toggle => {
                let on = matches!(value, Some(Value::Bool(true)));
                let track = if on { theme.accent } else { theme.control() };
                c.rounded_rect(
                    r,
                    r.height * 0.5,
                    faded(
                        if hot && !on {
                            mix(track, theme.hover)
                        } else {
                            track
                        },
                        dim,
                    ),
                );
                c.stroke_rect(
                    r,
                    r.height * 0.5,
                    1.0,
                    faded(if on { theme.accent } else { theme.border }, dim),
                );
                let knob = (r.height - 6.0).max(2.0);
                let x = if on {
                    r.right() - knob - 3.0
                } else {
                    r.x + 3.0
                };
                c.circle(
                    Vec2::new(x + knob * 0.5, r.center().y),
                    knob * 0.5,
                    faded(
                        if on {
                            Color::rgb(0.98, 0.98, 1.0)
                        } else {
                            theme.muted
                        },
                        dim,
                    ),
                );
            }
            Target::Dropdown => {
                let open = self.dropdown.as_ref().is_some_and(|d| d.setting == index);
                field(
                    c,
                    theme,
                    r,
                    open || (row_focused && editing.is_none()),
                    dim,
                    self.radius(),
                );
                if hot {
                    c.rounded_rect(r, self.radius(), theme.hover.with_alpha(0.04));
                }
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
                    faded(theme.text, dim),
                );
                chevron(
                    c,
                    Rect::new(r.right() - 26.0 * z, r.y, 20.0 * z, r.height),
                    open,
                    faded(theme.muted, dim),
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
                        theme.sunken().with_alpha(0.5),
                    );
                } else {
                    field(
                        c,
                        theme,
                        r,
                        caret || (row_focused && editing.is_none()),
                        dim,
                        self.radius(),
                    );
                }
                let inner = Rect::new(r.x + 8.0 * z, r.y, (r.width - 16.0 * z).max(1.0), r.height);
                if editing_this && let Some(e) = editing {
                    let line = match target {
                        Target::Component(i) => e.fields.get(i),
                        _ => e.fields.first(),
                    };
                    if let Some(line) = line {
                        self.paint_line(c, font, theme, line, inner, px, caret, dim);
                    }
                    return;
                }
                let shown = match (target, value) {
                    (Target::Component(i), Some(Value::Vector(v))) => {
                        trim_number(v.get(i).copied().unwrap_or(0.0), 3)
                    }
                    (Target::Number, Some(Value::Number(n))) => trim_number(*n as f32, 3),
                    (Target::Component(_), _) | (Target::Number, _) => String::new(),
                    _ => self.text_shown(setting),
                };
                if shown.is_empty() && target == Target::Text && !setting.placeholder.is_empty() {
                    put_left(
                        c,
                        font,
                        &resolved(&setting.placeholder),
                        inner,
                        px,
                        faded(theme.muted, dim),
                    );
                } else {
                    put_left(c, font, &shown, inner, px, faded(theme.text, dim));
                }
                if target == Target::Number {
                    // What it can be and its unit, dim before the box
                    let range = if setting.most > setting.least {
                        format!(
                            "{}-{}",
                            trim_number(setting.least, 2),
                            trim_number(setting.most, 2)
                        )
                    } else {
                        String::new()
                    };
                    let said_text = [range, setting.unit.clone()]
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let label = Rect::new(
                        control.x,
                        r.y,
                        (r.x - control.x - 8.0 * z).max(1.0),
                        r.height,
                    );
                    put_right(c, font, &said_text, label, help_px, faded(theme.muted, dim));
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
                    faded(theme.text, dim),
                );
                let track = Rect::new(
                    r.x + 8.0 * z,
                    r.center().y - 2.0 * z,
                    (r.width - 16.0 * z).max(1.0),
                    4.0 * z,
                );
                c.rounded_rect(
                    track,
                    track.height * 0.5,
                    faded(theme.border.with_alpha(0.5), dim),
                );
                c.rounded_rect(
                    Rect::new(track.x, track.y, track.width * share, track.height),
                    track.height * 0.5,
                    faded(theme.accent, dim),
                );
                let thumb = Vec2::new(track.x + track.width * share, track.center().y);
                let radius = if hot || self.capture == Some(Capture::Slider(index)) {
                    9.0 * z
                } else {
                    8.0 * z
                };
                c.circle(thumb, radius, faded(theme.accent, dim));
                c.circle(thumb, radius * 0.45, faded(theme.on_accent_for(), dim));
                if row_focused {
                    c.stroke_rect(
                        inset(r, 0.0),
                        self.radius(),
                        1.0,
                        theme.accent.with_alpha(0.5),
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
                    self.radius(),
                );
                let inner = Rect::new(r.x + 10.0 * z, r.y, (r.width - 20.0 * z).max(1.0), r.height);
                if waiting {
                    let said = match self.chord_first {
                        Some((first, _)) => format!("{} …", format_key_stroke(first)),
                        None => resolved(&self.texts.press_a_key).into_owned(),
                    };
                    put_left(c, font, &said, inner, px, faded(theme.accent, dim));
                } else {
                    let text = self.text_shown(setting);
                    if text.is_empty() && !setting.placeholder.is_empty() {
                        put_left(
                            c,
                            font,
                            &resolved(&setting.placeholder),
                            inner,
                            px,
                            faded(theme.muted, dim),
                        );
                    } else {
                        // Each key of the chord on a key cap
                        let mut x = inner.x;
                        for key in text.split_whitespace() {
                            let w = font.measure(key, help_px).x + 14.0 * z;
                            let cap = Rect::new(x, r.y + 4.0 * z, w, (r.height - 8.0 * z).max(1.0));
                            c.rounded_rect(cap, 4.0 * z, faded(theme.elevated, dim));
                            c.stroke_rect(cap, 4.0 * z, 1.0, faded(theme.border, dim));
                            put_center(c, font, key, cap, help_px, faded(theme.text, dim));
                            x += w + 4.0 * z;
                        }
                    }
                }
            }
            Target::ShortcutClear => {
                if hot {
                    c.rounded_rect(inset(r, 3.0 * z), self.radius(), theme.hover);
                }
                cross(c, r, faded(theme.muted, dim));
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
                let radius = (self.radius()).min(r.height * 0.5);
                let fill = if on {
                    theme.accent.with_alpha(0.16)
                } else {
                    theme.control()
                };
                c.rounded_rect(
                    r,
                    radius,
                    faded(
                        if hot && !on {
                            mix(fill, theme.hover)
                        } else {
                            fill
                        },
                        dim,
                    ),
                );
                c.stroke_rect(
                    r,
                    radius,
                    if on { 1.5 } else { 1.0 },
                    faded(
                        if on {
                            theme.accent.with_alpha(0.85)
                        } else {
                            theme.border
                        },
                        dim,
                    ),
                );
                let label = setting.choices.get(at).map_or("", String::as_str);
                if on {
                    let w = font.measure(label, px).x;
                    let total = 14.0 * z + 5.0 * z + w;
                    let x = r.x + ((r.width - total) * 0.5).max(6.0 * z);
                    check(
                        c,
                        Rect::new(x, r.y, 14.0 * z, r.height),
                        faded(theme.accent, dim),
                    );
                    put_left(
                        c,
                        font,
                        label,
                        Rect::new(x + 19.0 * z, r.y, r.width - (x - r.x) - 19.0 * z, r.height),
                        px,
                        faded(theme.text, dim),
                    );
                } else {
                    put_center(c, font, label, r, px, faded(theme.text, dim));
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
                c.rounded_rect(
                    r,
                    radius,
                    faded(
                        if on {
                            theme.accent.with_alpha(0.12)
                        } else {
                            theme.control()
                        },
                        cdim,
                    ),
                );
                c.stroke_rect(
                    r,
                    radius,
                    if on { 2.0 } else { 1.0 },
                    faded(
                        if on {
                            theme.accent
                        } else if hot {
                            theme.muted
                        } else {
                            theme.border
                        },
                        cdim,
                    ),
                );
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
                    c.stroke_rect(swatch, 4.0, 1.0, faded(theme.hairline_strong(), cdim));
                    text.x += swatch.width + self.card_inset();
                    text.width = (text.width - swatch.width - self.card_inset()).max(1.0);
                } else if let Some(col) = parsed_swatch {
                    let swatch = Rect::new(text.x, text.y, text.height, text.height);
                    c.rounded_rect(swatch, 4.0, faded(col, cdim));
                    c.stroke_rect(swatch, 4.0, 1.0, faded(theme.hairline_strong(), cdim));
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
                    faded(theme.text, cdim),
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
                            faded(theme.muted, cdim),
                            area,
                        );
                    }
                }
                if on {
                    check(
                        c,
                        Rect::new(r.right() - 22.0 * z, r.y + 4.0 * z, 16.0 * z, 16.0 * z),
                        faded(theme.accent, cdim),
                    );
                }
            }
            Target::Button(which) => {
                let label = resolved(setting.buttons.get(which).map_or("", String::as_str));
                button(c, font, theme, r, &label, px, hot, dim, self.radius());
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
                    self.radius(),
                );
            }
            Target::ListItem(i) | Target::PairItem(i) => {
                let is_pair = matches!(target, Target::PairItem(_));
                let editing_line = editing.is_some_and(|e| e.target == target);
                // The second rectangle of a line is its edit button
                let is_button = r.width <= self.control_height() + 1.0;
                if is_button {
                    if hot {
                        c.rounded_rect(inset(r, 3.0 * z), self.radius(), theme.hover);
                    }
                    pencil(c, r, faded(theme.muted, dim));
                    return;
                }
                if editing_line {
                    self.paint_editor_fields(c, font, theme, r, px, is_pair, dim);
                    return;
                }
                c.rounded_rect(
                    r,
                    self.radius(),
                    faded(theme.field().with_alpha(theme.field().a * 0.6), dim),
                );
                if hot {
                    c.rounded_rect(r, self.radius(), theme.hover.with_alpha(0.05));
                }
                if is_pair {
                    let (key, text) = pairs_of(value).get(i).cloned().unwrap_or_default();
                    let half = r.width * 0.42;
                    put_left(
                        c,
                        font,
                        &key,
                        Rect::new(r.x + 8.0 * z, r.y, half - 12.0 * z, r.height),
                        px,
                        faded(theme.text, dim),
                    );
                    put_left(
                        c,
                        font,
                        "=",
                        Rect::new(r.x + half - 6.0 * z, r.y, 12.0 * z, r.height),
                        px,
                        faded(theme.muted, dim),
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
                        faded(theme.text, dim),
                    );
                } else {
                    let items = list_items(value);
                    put_left(
                        c,
                        font,
                        items.get(i).map_or("", String::as_str),
                        Rect::new(r.x + 8.0 * z, r.y, r.width - 16.0 * z, r.height),
                        px,
                        faded(theme.text, dim),
                    );
                }
            }
            Target::ListRemove(_) | Target::PairRemove(_) => {
                if hot {
                    c.rounded_rect(inset(r, 3.0 * z), self.radius(), theme.hover);
                }
                cross(
                    c,
                    r,
                    faded(if hot { theme.danger } else { theme.muted }, dim),
                );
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
                        self.radius(),
                    );
                }
            }
            Target::EditorOk => {
                if hot {
                    c.rounded_rect(inset(r, 3.0 * z), self.radius(), theme.hover);
                }
                check(c, r, faded(theme.success, dim));
            }
            Target::EditorCancel => {
                if hot {
                    c.rounded_rect(inset(r, 3.0 * z), self.radius(), theme.hover);
                }
                cross(c, r, faded(theme.muted, dim));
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
            field(c, theme, *rect, active, dim, self.radius());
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
                put_left(c, font, &resolved(hint), inner, px, faded(theme.muted, dim));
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
        ctx.canvas.shadow(
            list,
            self.popup_radius(),
            12.0,
            Color::rgba(0.0, 0.0, 0.0, 0.35),
        );
        ctx.canvas
            .rounded_rect(list, self.popup_radius(), theme.elevated);
        ctx.canvas
            .stroke_rect(list, self.popup_radius(), 1.0, theme.border);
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
                ctx.canvas
                    .rounded_rect(*rect, 5.0 * z, theme.accent.with_alpha(0.2));
            }
            let color = if reason.is_some() {
                theme.muted.with_alpha(0.5)
            } else {
                theme.text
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
                check(
                    ctx.canvas,
                    Rect::new(rect.right() - 24.0 * z, rect.y, 18.0 * z, rect.height),
                    theme.accent,
                );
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
            ctx.canvas.rounded_rect(
                Rect::new(track.x, thumb_y, track.width, thumb_h),
                2.0,
                theme.muted.with_alpha(0.6),
            );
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
        ctx.canvas.shadow(
            card,
            self.popup_radius(),
            12.0,
            Color::rgba(0.0, 0.0, 0.0, 0.35),
        );
        ctx.canvas
            .rounded_rect(card, self.popup_radius(), theme.elevated);
        ctx.canvas
            .stroke_rect(card, self.popup_radius(), 1.0, theme.border);
        let keys_w = card.width * 0.4;
        let mut y = card.y + inset;
        put_left(
            ctx.canvas,
            font,
            &localized("@settings.help.title", "Keyboard"),
            Rect::new(card.x + inset, y, card.width - 2.0 * inset, line),
            px,
            theme.muted,
        );
        y += line;
        for help in self.keyboard_help() {
            put_left(
                ctx.canvas,
                font,
                &resolved(&help.keys),
                Rect::new(card.x + inset, y, keys_w - inset, line),
                px,
                theme.accent,
            );
            put_left(
                ctx.canvas,
                font,
                &resolved(&help.does),
                Rect::new(card.x + keys_w, y, card.width - keys_w - inset, line),
                px,
                theme.text,
            );
            y += line;
        }
    }
}
