use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind, ScrollPhase};

use crate::motion::ScrollEase;
use crate::theme::{InkRole, SurfaceRole, Tokens};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Widget};

const TILE_WIDTH: f32 = 132.0;
const TILE_HEIGHT: f32 = 92.0;
const TILE_GAP: f32 = 6.0;
const COLUMNS: usize = 5;
const LIST_HEIGHT: f32 = 420.0;
const HEADER_HEIGHT: f32 = 34.0;
const NAME_HEIGHT: f32 = 20.0;
const PADDING: f32 = 16.0;
const MAX_FILTER_LEN: usize = 40;

#[derive(Clone, Debug)]
pub struct ArtEntry {
    pub name: String,
    pub image: Option<Image>,
    pub source: Option<Rect>,
    pub border: Insets,
    pub tint: Color,
    pub preview_color: Option<Color>,
}

impl ArtEntry {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            image: None,
            source: None,
            border: Insets::ZERO,
            tint: Color::WHITE,
            preview_color: None,
        }
    }

    pub fn sprite(name: impl Into<String>, image: Image) -> Self {
        Self {
            name: name.into(),
            image: Some(image),
            source: None,
            border: Insets::ZERO,
            tint: Color::WHITE,
            preview_color: None,
        }
    }

    pub fn with_source(mut self, source: Rect) -> Self {
        self.source = Some(source);
        self
    }

    pub fn with_nine_slice(mut self, border: Insets) -> Self {
        self.border = border;
        self
    }

    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    pub fn with_preview_color(mut self, color: Color) -> Self {
        self.preview_color = Some(color);
        self
    }
}

/// Filterable, scrollable visual art/style picker grid.
///
/// Mirrors C# `Horizon.UI.Components.ArtPicker`: lists entries in a multi-column
/// grid with 9-slice or aspect-fit (up to 3x) previews, substring search filtering,
/// mouse/touch scrolling and selection, keyboard navigation, and `Escape` cancellation.
#[derive(Clone, Debug)]
pub struct ArtPicker {
    entries: Vec<ArtEntry>,
    filtered: Vec<usize>,
    filter: String,
    current: Option<String>,
    original: Option<String>,
    cursor: Option<usize>,
    scroll_y: f32,
    pub enabled: bool,
    filter_focused: bool,
    hovered_tile: Option<usize>,
    drag_origin_y: Option<f32>,
    drag_start_scroll: f32,
    dragged: bool,
    /// Whether the press that may turn into a drag is a finger's or a pen's, which scroll with a rubber band.
    drag_touch: bool,
    drag_last_y: f32,
    drag_last_time: f64,
    /// How fast the grid follows the finger, pixels a second (down positive).
    drag_velocity: f32,
    ease: ScrollEase,
    last_wheel: f64,
    /// What the input method is composing in the filter, shown after what is typed.
    composing: String,
}

impl Default for ArtPicker {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl ArtPicker {
    pub fn new(entries: Vec<ArtEntry>) -> Self {
        let mut picker = Self {
            entries,
            filtered: Vec::new(),
            filter: String::new(),
            current: None,
            original: None,
            cursor: None,
            scroll_y: 0.0,
            enabled: true,
            filter_focused: true,
            hovered_tile: None,
            drag_origin_y: None,
            drag_start_scroll: 0.0,
            dragged: false,
            drag_touch: false,
            drag_last_y: 0.0,
            drag_last_time: 0.0,
            drag_velocity: 0.0,
            ease: ScrollEase::new(),
            last_wheel: 0.0,
            composing: String::new(),
        };
        picker.refilter();
        picker
    }

    pub fn with_current(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.current = Some(name.clone());
        self.original = Some(name);
        self.sync_cursor_to_current();
        self
    }

    pub fn entries(&self) -> &[ArtEntry] {
        &self.entries
    }

    pub fn set_entries(&mut self, entries: Vec<ArtEntry>) {
        self.entries = entries;
        self.ease.stop();
        self.scroll_y = 0.0;
        self.refilter();
        self.sync_cursor_to_current();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: impl Into<String>) {
        let mut s: String = filter.into();
        if s.chars().count() > MAX_FILTER_LEN {
            s = s.chars().take(MAX_FILTER_LEN).collect();
        }
        self.filter = s;
        self.ease.stop();
        self.scroll_y = 0.0;
        self.refilter();
    }

    /// The entry that is picked now, if any.
    pub fn selected_entry(&self) -> Option<&ArtEntry> {
        let name = self.current.as_deref()?;
        self.entries.iter().find(|e| e.name == name)
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn filtered_indices(&self) -> &[usize] {
        &self.filtered
    }

    pub fn count_text(&self) -> String {
        if self.filtered.len() == self.entries.len() {
            format!("{} pieces of art", self.filtered.len())
        } else {
            format!("{} of {}", self.filtered.len(), self.entries.len())
        }
    }

    pub fn pick_by_name(&mut self, name: &str) -> Option<usize> {
        let idx = self.entries.iter().position(|e| e.name == name)?;
        self.current = Some(self.entries[idx].name.clone());
        self.original = self.current.clone();
        self.cursor = self.filtered.iter().position(|&i| i == idx);
        Some(idx)
    }

    pub fn revert(&mut self) -> bool {
        if self.current != self.original {
            self.current = self.original.clone();
            self.sync_cursor_to_current();
            true
        } else {
            false
        }
    }

    fn refilter(&mut self) {
        let needle = self.filter.trim().to_ascii_lowercase();
        self.filtered = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                if needle.is_empty() || entry.name.to_ascii_lowercase().contains(&needle) {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect();
        if self.filtered.is_empty() {
            self.cursor = None;
        } else {
            self.cursor = self
                .cursor
                .map(|c| c.min(self.filtered.len() - 1))
                .or(Some(0));
        }
    }

    fn sync_cursor_to_current(&mut self) {
        if let Some(cur) = &self.current {
            if let Some(pos) = self
                .filtered
                .iter()
                .position(|&idx| self.entries[idx].name == *cur)
            {
                self.cursor = Some(pos);
            }
        }
    }

    fn card_rect(&self, bounds: Rect) -> Rect {
        bounds.inset(horizon_core::Insets::all(PADDING))
    }

    fn filter_rect(&self, bounds: Rect) -> Rect {
        let card = self.card_rect(bounds);
        let w = (card.width * 0.52).clamp(140.0, 280.0);
        Rect::new(card.x, card.y, w, HEADER_HEIGHT)
    }

    fn list_rect(&self, bounds: Rect) -> Rect {
        let card = self.card_rect(bounds);
        let top = card.y + HEADER_HEIGHT + 10.0;
        Rect::new(card.x, top, card.width, (card.bottom() - top).max(40.0))
    }

    fn columns_for(&self, list: Rect) -> usize {
        let usable = (list.width - 8.0).max(TILE_WIDTH);
        ((usable + TILE_GAP) / (TILE_WIDTH + TILE_GAP))
            .floor()
            .clamp(1.0, COLUMNS as f32) as usize
    }

    fn max_scroll(&self, list: Rect) -> f32 {
        let cols = self.columns_for(list);
        let rows = self.filtered.len().div_ceil(cols);
        let total_h = if rows == 0 {
            0.0
        } else {
            rows as f32 * TILE_HEIGHT + (rows - 1) as f32 * TILE_GAP + 8.0
        };
        (total_h - list.height).max(0.0)
    }

    fn tile_rect(&self, list: Rect, visible_pos: usize) -> Rect {
        let cols = self.columns_for(list);
        let col = visible_pos % cols;
        let row = visible_pos / cols;
        let cell_w = ((list.width - 8.0 - TILE_GAP * (cols.saturating_sub(1) as f32))
            / cols as f32)
            .max(64.0);
        let x = list.x + 4.0 + col as f32 * (cell_w + TILE_GAP);
        let y = list.y + 4.0 + row as f32 * (TILE_HEIGHT + TILE_GAP)
            - (self.scroll_y + self.ease.over.stretch);
        Rect::new(x, y, cell_w, TILE_HEIGHT)
    }

    fn hit_tile(&self, list: Rect, point: Vec2) -> Option<usize> {
        if !list.contains(point) {
            return None;
        }
        for pos in 0..self.filtered.len() {
            let r = self.tile_rect(list, pos);
            if r.bottom() < list.y {
                continue;
            }
            if r.y > list.bottom() {
                break;
            }
            if r.contains(point) {
                return Some(pos);
            }
        }
        None
    }

    fn ensure_cursor_visible(&mut self, list: Rect) {
        let Some(pos) = self.cursor else {
            return;
        };
        self.ease.stop();
        let cols = self.columns_for(list);
        let row = pos / cols;
        let top = row as f32 * (TILE_HEIGHT + TILE_GAP);
        let bottom = top + TILE_HEIGHT + 8.0;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if bottom > self.scroll_y + list.height {
            self.scroll_y = bottom - list.height;
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll(list));
    }

    fn commit_visible_pos(&mut self, pos: usize, ctx: &mut EventCtx) {
        let Some(&entry_idx) = self.filtered.get(pos) else {
            return;
        };
        let name = self.entries[entry_idx].name.clone();
        self.current = Some(name.clone());
        self.original = Some(name.clone());
        self.cursor = Some(pos);
        ctx.emit(Action::Selected(entry_idx));
        ctx.emit(Action::Submitted(name));
    }
}

impl Widget for ArtPicker {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let grid_w = COLUMNS as f32 * (TILE_WIDTH + TILE_GAP) + 14.0;
        Vec2::new(
            grid_w + PADDING * 2.0,
            LIST_HEIGHT + HEADER_HEIGHT + 10.0 + PADDING * 2.0,
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let active = self.enabled && ctx.enabled;
        let theme = ctx.theme;
        let tokens = Tokens::new(*theme);
        let panel = tokens.resolve_surface(SurfaceRole::Panel);

        ctx.canvas.rounded_rect(ctx.bounds, 10.0, panel.fill);
        ctx.canvas.stroke_rect(
            ctx.bounds,
            10.0,
            1.0,
            if ctx.focused && active {
                theme.accent
            } else {
                panel.border
            },
        );

        let filter_rect = self.filter_rect(ctx.bounds);
        let field = tokens.resolve_surface(SurfaceRole::Field);
        ctx.canvas.rounded_rect(filter_rect, 6.0, field.fill);
        ctx.canvas.stroke_rect(
            filter_rect,
            6.0,
            1.0,
            if ctx.focused && self.filter_focused && active {
                theme.accent
            } else {
                field.border
            },
        );

        let px = 13.0;
        let shown = format!("{}{}", self.filter, self.composing);
        let text_y = filter_rect.y + (filter_rect.height - ctx.font.line_height(px)).max(0.0) * 0.5;
        let filter_inner = filter_rect.inset(Insets::symmetric(10.0, 4.0));
        ctx.canvas.clipped(filter_inner, |c| {
            if self.filter.is_empty() && self.composing.is_empty() {
                let _ = c.text(
                    ctx.font,
                    "part of a name",
                    Vec2::new(filter_inner.x, text_y),
                    px,
                    tokens.resolve_ink(InkRole::Muted),
                );
            } else {
                let _ = c.text(
                    ctx.font,
                    &shown,
                    Vec2::new(filter_inner.x, text_y),
                    px,
                    theme.ink(),
                );
                if !self.composing.is_empty() {
                    let from = ctx.font.measure(&self.filter, px).x;
                    let to = ctx.font.measure(&shown, px).x;
                    c.fill_rect(
                        Rect::new(
                            filter_inner.x + from,
                            text_y + ctx.font.line_height(px) - 1.0,
                            (to - from).max(1.0),
                            1.0,
                        ),
                        theme.ink(),
                    );
                }
            }
            if ctx.focused && self.filter_focused && active {
                let w = ctx.font.measure(&shown, px).x;
                c.fill_rect(
                    Rect::new(
                        filter_inner.x + w + 1.0,
                        filter_rect.y + 6.0,
                        1.5,
                        filter_rect.height - 12.0,
                    ),
                    theme.accent,
                );
            }
        });

        let count_text = self.count_text();
        let count_px = 12.0;
        let count_pos = Vec2::new(
            filter_rect.right() + 12.0,
            filter_rect.y + (filter_rect.height - ctx.font.line_height(count_px)).max(0.0) * 0.5,
        );
        let _ = ctx.canvas.text(
            ctx.font,
            &count_text,
            count_pos,
            count_px,
            tokens.resolve_ink(InkRole::Muted),
        );

        let list = self.list_rect(ctx.bounds);
        ctx.canvas
            .rounded_rect(list, 6.0, theme.window().with_alpha(0.65));
        ctx.canvas.stroke_rect(list, 6.0, 1.0, theme.line());

        ctx.canvas.clipped(list, |c| {
            if self.filtered.is_empty() {
                let msg = "No matching art";
                let sz = ctx.font.measure(msg, 13.0);
                let _ = c.text(
                    ctx.font,
                    msg,
                    list.center() - sz * 0.5,
                    13.0,
                    tokens.resolve_ink(InkRole::Muted),
                );
                return;
            }

            for (pos, &entry_idx) in self.filtered.iter().enumerate() {
                let tile = self.tile_rect(list, pos);
                if tile.bottom() < list.y {
                    continue;
                }
                if tile.y > list.bottom() {
                    break;
                }
                let entry = &self.entries[entry_idx];
                let chosen = self.current.as_deref() == Some(entry.name.as_str());
                let hovered = self.hovered_tile == Some(pos);
                let is_cursor = ctx.focused && self.cursor == Some(pos);

                let bg = if hovered {
                    tokens.resolve_surface(SurfaceRole::ControlHover).fill
                } else {
                    tokens.resolve_surface(SurfaceRole::Field).fill
                };
                c.rounded_rect(tile, 5.0, bg);

                if chosen {
                    c.stroke_rect(tile, 5.0, 2.0, theme.accent);
                } else if is_cursor {
                    c.stroke_rect(tile, 5.0, 1.5, theme.accent.with_alpha(0.65));
                } else {
                    c.stroke_rect(tile, 5.0, 1.0, theme.line());
                }

                let room = Rect::new(
                    tile.x + 6.0,
                    tile.y + 6.0,
                    (tile.width - 12.0).max(8.0),
                    (tile.height - NAME_HEIGHT - 8.0).max(8.0),
                );

                paint_entry_preview(c, entry, room, theme);

                let label_rect = Rect::new(
                    tile.x + 4.0,
                    tile.bottom() - NAME_HEIGHT - 2.0,
                    (tile.width - 8.0).max(0.0),
                    NAME_HEIGHT,
                );
                let label_px = 11.0;
                let label_color = if chosen {
                    theme.accent
                } else if active {
                    theme.ink()
                } else {
                    tokens.resolve_ink(InkRole::Muted)
                };
                c.clipped(label_rect, |cc| {
                    let tw = ctx.font.measure(&entry.name, label_px).x;
                    let tx = label_rect.x + (label_rect.width - tw).max(0.0) * 0.5;
                    let ty = label_rect.y
                        + (label_rect.height - ctx.font.line_height(label_px)).max(0.0) * 0.5;
                    let _ = cc.text(
                        ctx.font,
                        &entry.name,
                        Vec2::new(tx, ty),
                        label_px,
                        label_color,
                    );
                });
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let bounds = ctx.bounds;
        let filter_rect = self.filter_rect(bounds);
        let list = self.list_rect(bounds);

        match &event.event {
            InputEvent::Pointer(p)
                if matches!(
                    p.kind,
                    PointerKind::Mouse | PointerKind::Touch | PointerKind::Pen
                ) =>
            {
                if p.phase == Phase::Move {
                    self.hovered_tile = self.hit_tile(list, p.position);
                    if let Some(start_y) = self.drag_origin_y {
                        let dy = p.position.y - start_y;
                        if dy.abs() > 6.0 {
                            self.dragged = true;
                        }
                        if self.dragged {
                            let max = self.max_scroll(list);
                            if self.drag_touch {
                                // A finger pulls the grid along and stretches it past the ends.
                                let by = self.drag_last_y - p.position.y;
                                let dt = (event.time - self.drag_last_time).max(1.0 / 240.0) as f32;
                                self.ease.precise(
                                    &mut self.scroll_y,
                                    by,
                                    max,
                                    list.height,
                                    Appearance::motion_speed(),
                                    true,
                                    false,
                                    dt,
                                    false,
                                );
                                let instant = by / dt;
                                self.drag_velocity = if self.drag_velocity == 0.0 {
                                    instant
                                } else {
                                    self.drag_velocity * 0.4 + instant * 0.6
                                };
                            } else {
                                self.ease.stop();
                                self.scroll_y = (self.drag_start_scroll - dy).clamp(0.0, max);
                            }
                            self.drag_last_y = p.position.y;
                            self.drag_last_time = event.time;
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    return;
                }
                if p.button != MouseButton::Left {
                    return;
                }
                match p.phase {
                    Phase::Down => {
                        if filter_rect.contains(p.position) {
                            self.filter_focused = true;
                            ctx.focus();
                            ctx.consume();
                        } else if list.contains(p.position) {
                            self.filter_focused = false;
                            self.ease.stop();
                            self.drag_origin_y = Some(p.position.y);
                            self.drag_start_scroll = self.scroll_y;
                            self.dragged = false;
                            self.drag_touch = p.kind != PointerKind::Mouse;
                            self.drag_last_y = p.position.y;
                            self.drag_last_time = event.time;
                            self.drag_velocity = 0.0;
                            ctx.focus();
                            ctx.capture();
                            ctx.consume();
                        } else if !bounds.contains(p.position) {
                            if self.revert() {
                                ctx.emit(Action::Changed);
                            }
                            ctx.emit(Action::Custom("cancelled".into()));
                        }
                    }
                    Phase::Up => {
                        let was_drag = self.dragged;
                        let had_press = self.drag_origin_y.take().is_some();
                        self.dragged = false;
                        ctx.release();
                        // A flick lets the grid coast on, easing to where it comes to rest.
                        if was_drag
                            && self.drag_touch
                            && event.time - self.drag_last_time < 0.1
                            && Appearance::motion_speed() > 0.0
                        {
                            let max = self.max_scroll(list);
                            let coast = self.drag_velocity.clamp(-6000.0, 6000.0) * 0.35;
                            if coast.abs() > 20.0 {
                                self.ease.to((self.scroll_y + coast).clamp(0.0, max), max);
                            }
                        }
                        if had_press && !was_drag {
                            if let Some(pos) = self.hit_tile(list, p.position) {
                                self.commit_visible_pos(pos, ctx);
                                ctx.consume();
                            }
                        }
                    }
                    Phase::Cancel => {
                        self.drag_origin_y = None;
                        self.dragged = false;
                        ctx.release();
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(scroll) if list.contains(event.mouse) => {
                let max = self.max_scroll(list);
                let delta = scroll.pixels(list.size()).y;
                let speed = Appearance::motion_speed();
                let dt = (event.time - self.last_wheel).clamp(1.0 / 240.0, 0.25) as f32;
                self.last_wheel = event.time;
                let moved = if scroll.unit == horizon_input::ScrollUnit::Lines {
                    let base = self.ease.goal.unwrap_or(self.scroll_y);
                    if (base - delta).clamp(0.0, max) == base {
                        false
                    } else if speed <= 0.0 {
                        self.ease.stop();
                        self.scroll_y = (self.scroll_y - delta).clamp(0.0, max);
                        true
                    } else {
                        self.ease.wheel(self.scroll_y, -delta, max);
                        true
                    }
                } else {
                    let held = scroll.phase == ScrollPhase::Touching;
                    let gliding = scroll.phase == ScrollPhase::Momentum;
                    self.ease.precise(
                        &mut self.scroll_y,
                        -delta,
                        max,
                        list.height,
                        speed,
                        held,
                        gliding,
                        dt,
                        scroll.unit == horizon_input::ScrollUnit::Pages,
                    )
                };
                if moved {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Composition { text, .. } if self.filter_focused => {
                let composing: String = text.chars().filter(|c| !c.is_control()).collect();
                if composing != self.composing {
                    self.composing = composing;
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Paste(text) if self.filter_focused => {
                self.composing.clear();
                let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                let mut next = self.filter.clone();
                for ch in printable.chars() {
                    if next.chars().count() >= MAX_FILTER_LEN {
                        break;
                    }
                    next.push(ch);
                }
                if next != self.filter {
                    self.set_filter(next);
                    ctx.emit(Action::Changed);
                }
                ctx.consume();
            }
            InputEvent::Text(text) if self.filter_focused => {
                self.composing.clear();
                let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                if !printable.is_empty() {
                    let mut next = self.filter.clone();
                    for ch in printable.chars() {
                        if next.chars().count() >= MAX_FILTER_LEN {
                            break;
                        }
                        next.push(ch);
                    }
                    if next != self.filter {
                        self.set_filter(next);
                        ctx.emit(Action::Changed);
                    }
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                let cols = self.columns_for(list);
                match *key {
                    // Tab goes from the filter to the grid and back; past either end it leaves.
                    Key::Tab => {
                        if event.modifiers.shift && !self.filter_focused {
                            self.filter_focused = true;
                            ctx.consume();
                            ctx.redraw();
                        } else if !event.modifiers.shift
                            && self.filter_focused
                            && !self.filtered.is_empty()
                        {
                            self.filter_focused = false;
                            self.composing.clear();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    Key::Backspace if self.filter_focused => {
                        if self.filter.pop().is_some() {
                            self.scroll_y = 0.0;
                            self.refilter();
                            ctx.emit(Action::Changed);
                        }
                        ctx.consume();
                    }
                    Key::Escape => {
                        ctx.consume();
                        if !self.filter.is_empty() {
                            self.set_filter("");
                            ctx.emit(Action::Changed);
                        } else {
                            if self.revert() {
                                ctx.emit(Action::Changed);
                            }
                            ctx.emit(Action::Custom("cancelled".into()));
                        }
                    }
                    Key::Enter => {
                        ctx.consume();
                        if let Some(pos) = self.cursor {
                            self.commit_visible_pos(pos, ctx);
                        }
                    }
                    Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                        if !self.filtered.is_empty() =>
                    {
                        ctx.consume();
                        let len = self.filtered.len();
                        let cur = self.cursor.unwrap_or(0).min(len - 1);
                        let next = match *key {
                            Key::Left => cur.saturating_sub(1),
                            Key::Right => (cur + 1).min(len - 1),
                            Key::Up => cur.saturating_sub(cols),
                            Key::Down => (cur + cols).min(len - 1),
                            Key::Home => 0,
                            Key::End => len - 1,
                            _ => cur,
                        };
                        self.cursor = Some(next);
                        self.filter_focused = false;
                        self.ensure_cursor_visible(list);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn wants_tab(&self) -> bool {
        self.enabled
    }

    fn accepts_scroll(&self) -> bool {
        self.enabled
    }

    fn accepts_text(&self) -> bool {
        self.enabled && self.filter_focused
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.enabled {
            return None;
        }
        if self.dragged {
            return Some(Cursor::Grabbing);
        }
        if self.filter_rect(bounds).contains(point) {
            return Some(Cursor::Text);
        }
        self.hit_tile(self.list_rect(bounds), point)
            .map(|_| Cursor::Pointer)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let list = self.list_rect(ctx.bounds);
        let max = self.max_scroll(list);
        let speed = Appearance::motion_speed();
        let (before, stretch) = (self.scroll_y, self.ease.over.stretch);
        self.scroll_y = self.scroll_y.clamp(0.0, max);
        self.ease.clamp(max);
        self.scroll_y = self.ease.step(self.scroll_y, dt, speed).clamp(0.0, max);
        if speed <= 0.0 {
            self.ease.stop();
        } else {
            let held = self.drag_origin_y.is_some() && self.dragged && self.drag_touch;
            self.ease.over.step(dt.max(0.0), speed, held, false);
        }
        let _ = self.ease.take_needs_frame();
        if self.ease.needs_frame() {
            ctx.request_smooth();
        }
        if self.scroll_y != before
            || self.ease.over.stretch != stretch
            || self.ease.goal.is_some()
            || self.ease.over.active()
        {
            ctx.redraw();
        }
        if ctx.focused && self.filter_focused && self.enabled {
            let filter_rect = self.filter_rect(ctx.bounds);
            let inner = filter_rect.inset(Insets::symmetric(10.0, 4.0));
            let shown = format!("{}{}", self.filter, self.composing);
            let x = inner.x + ctx.font.measure(&shown, 13.0).x + 1.0;
            ctx.set_ime_area(Rect::new(
                x,
                filter_rect.y + 6.0,
                1.5,
                filter_rect.height - 12.0,
            ));
        }
        if !ctx.focused && !self.composing.is_empty() {
            self.composing.clear();
            ctx.redraw();
        }
    }
}

fn paint_entry_preview(canvas: &mut Canvas, entry: &ArtEntry, room: Rect, theme: &crate::Theme) {
    if room.is_empty() {
        return;
    }
    if let Some(image) = &entry.image {
        let img_size = image.size();
        if img_size.x > 0.0 && img_size.y > 0.0 {
            let src = entry
                .source
                .unwrap_or_else(|| Rect::from_min_size(Vec2::ZERO, img_size));
            if !src.is_empty() {
                if entry.border != Insets::ZERO {
                    canvas.nine_slice(image, src, room, entry.border, entry.tint);
                } else {
                    let fit = (room.width / src.width)
                        .min(room.height / src.height)
                        .min(3.0);
                    let dest_size = src.size() * fit;
                    let dest = Rect::from_min_size(room.center() - dest_size * 0.5, dest_size);
                    canvas.sprite(image, src, dest, entry.tint);
                }
                return;
            }
        }
    }

    // Fallback themed vector preview when pack textures haven't been bound yet.
    let fill = entry
        .preview_color
        .unwrap_or_else(|| theme.accent.with_alpha(0.28));
    if entry.border != Insets::ZERO {
        let box_rect = room.inset(Insets::all(4.0));
        canvas.rounded_rect(box_rect, 6.0, fill);
        canvas.stroke_rect(box_rect, 6.0, 2.0, theme.accent.with_alpha(0.85));
    } else {
        let side = room.width.min(room.height) * 0.65;
        let box_rect =
            Rect::from_min_size(room.center() - Vec2::splat(side * 0.5), Vec2::splat(side));
        canvas.rounded_rect(box_rect, 4.0, fill);
        canvas.stroke_rect(box_rect, 4.0, 1.0, theme.line());
    }
}
