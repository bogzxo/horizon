use crate::controls::ProgressBar;
use crate::display::{codicon_char, draw_codicon};
use crate::panels::StatusBar;
use crate::rich_text::{TextTrimming, trim_text};
use crate::theme::Tone;
use crate::{Action, EventCtx, Paint, Theme, Widget};
use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::draw_list::Draw2D;
use horizon_graphics::{Font, TextAlign, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_syntax::{Highlighter, Language, SyntaxSpan};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

fn disabled_color(color: Color, enabled: bool) -> Color {
    if enabled {
        color
    } else {
        color.with_alpha(color.a * 0.45)
    }
}

fn draw_shared_text(
    ctx: &mut Paint<'_>,
    font: &Font,
    text: &str,
    at: Vec2,
    px: f32,
    options: &TextOptions,
    color: Color,
) -> Vec2 {
    let layout = font.layout_shared(text, px, options);
    ctx.canvas
        .draw_text(font, &layout, at, px, ctx.scale.max(1.0), color);
    layout.size
}

fn draw_indeterminate_bar(
    canvas: &mut horizon_graphics::Canvas,
    track: Rect,
    phase: f32,
    color: Color,
    track_col: Color,
) {
    const SWEEP: f32 = 0.30;
    let r = (track.height * 0.5).min(4.0);
    canvas.rounded_rect(track, r, track_col);
    let t = phase.rem_euclid(1.0);
    let from = (t * (1.0 + SWEEP) - SWEEP).max(0.0);
    let to = (t * (1.0 + SWEEP)).min(1.0);
    if to > from {
        let fill = Rect::new(
            track.x + track.width * from,
            track.y,
            track.width * (to - from),
            track.height,
        );
        canvas.rounded_rect(fill, r, color);
    }
}

fn paint_progress_control(
    ctx: &mut Paint<'_>,
    bounds: Rect,
    progress: Option<f32>,
    sweep_phase: f32,
    label: Option<String>,
) {
    match progress {
        Some(v) if v.is_finite() => {
            let mut bar = ProgressBar::new(v.clamp(0.0, 1.0));
            bar.label = label;
            let mut sub = Paint {
                canvas: ctx.canvas,
                font: ctx.font,
                theme: ctx.theme,
                bounds,
                viewport: ctx.viewport,
                scale: ctx.scale,
                focused: false,
                hovered: false,
                pressed: false,
                enabled: ctx.enabled,
            };
            bar.paint(&mut sub);
        }
        _ => {
            draw_indeterminate_bar(
                ctx.canvas,
                bounds,
                sweep_phase,
                ctx.theme.accent,
                ctx.theme.border.with_alpha(0.35),
            );
        }
    }
}

// ============================================================================
// EmptyState (from C# EmptyState.cs)
// ============================================================================

/// Centered empty-state view with optional Codicon, bold title, wrapped body, and action button.
pub struct EmptyState {
    pub icon: String,
    pub title: String,
    pub body: String,
    pub action_label: Option<String>,
    pub padding: Insets,
    pub spacing: f32,
    button_hovered: bool,
    button_pressed: bool,
}

impl Default for EmptyState {
    fn default() -> Self {
        Self::new("", "", "")
    }
}

impl EmptyState {
    pub fn new(icon: impl Into<String>, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            body: body.into(),
            action_label: None,
            padding: Insets::new(12.0, 32.0, 12.0, 12.0),
            spacing: 8.0,
            button_hovered: false,
            button_pressed: false,
        }
    }

    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        let s = label.into();
        self.action_label = if s.is_empty() { None } else { Some(s) };
        self
    }

    fn layout_parts(&self, font: &Font, bounds: Rect) -> EmptyStateLayout {
        let content = bounds.inset(self.padding);
        let max_w = content.width.max(40.0);
        let wrap_opts = TextOptions {
            max_width: Some(max_w),
            wrap: TextWrap::Word,
            align: TextAlign::Center,
            ..TextOptions::default()
        };

        let icon_h = if !self.icon.is_empty() && codicon_char(&self.icon).is_some() {
            36.0
        } else {
            0.0
        };
        let title_layout =
            (!self.title.is_empty()).then(|| font.layout_shared(&self.title, 15.0, &wrap_opts));
        let body_layout =
            (!self.body.is_empty()).then(|| font.layout_shared(&self.body, 13.0, &wrap_opts));
        let btn_layout = self
            .action_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| font.layout_shared(s, 13.0, &TextOptions::default()));

        let mut total_h = 0.0f32;
        let mut count = 0usize;
        if icon_h > 0.0 {
            total_h += icon_h;
            count += 1;
        }
        if let Some(t) = &title_layout {
            total_h += t.size.y;
            count += 1;
        }
        if let Some(b) = &body_layout {
            total_h += b.size.y;
            count += 1;
        }
        let btn_h = if btn_layout.is_some() { 28.0 } else { 0.0 };
        if btn_h > 0.0 {
            total_h += btn_h;
            count += 1;
        }
        total_h += count.saturating_sub(1) as f32 * self.spacing;

        let mut y = content.y + ((content.height - total_h).max(0.0)) * 0.5;
        let cx = content.center().x;

        let icon_rect = if icon_h > 0.0 {
            let r = Rect::new(cx - 18.0, y, 36.0, icon_h);
            y += icon_h + self.spacing;
            Some(r)
        } else {
            None
        };
        let title_pos = title_layout.as_ref().map(|t| {
            let p = Vec2::new(content.x + (content.width - t.size.x).max(0.0) * 0.5, y);
            y += t.size.y + self.spacing;
            p
        });
        let body_pos = body_layout.as_ref().map(|b| {
            let p = Vec2::new(content.x + (content.width - b.size.x).max(0.0) * 0.5, y);
            y += b.size.y + self.spacing;
            p
        });
        let button_rect = btn_layout.as_ref().map(|bl| {
            let bw = (bl.size.x + 24.0).max(76.0);
            Rect::new(cx - bw * 0.5, y, bw, btn_h)
        });

        EmptyStateLayout {
            total_h,
            max_w,
            icon_rect,
            title_layout,
            title_pos,
            body_layout,
            body_pos,
            btn_layout,
            button_rect,
        }
    }
}

struct EmptyStateLayout {
    total_h: f32,
    max_w: f32,
    icon_rect: Option<Rect>,
    title_layout: Option<Arc<TextLayout>>,
    title_pos: Option<Vec2>,
    body_layout: Option<Arc<TextLayout>>,
    body_pos: Option<Vec2>,
    btn_layout: Option<Arc<TextLayout>>,
    button_rect: Option<Rect>,
}

impl Widget for EmptyState {
    fn focusable(&self) -> bool {
        self.action_label.as_deref().is_some_and(|s| !s.is_empty())
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let w = if available.x.is_finite() && available.x > 0.0 {
            available.x
        } else {
            280.0
        };
        let layout = self.layout_parts(font, Rect::new(0.0, 0.0, w, 10_000.0));
        Vec2::new(
            (layout.max_w + self.padding.horizontal()).min(w),
            layout.total_h + self.padding.vertical(),
        )
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && (self.button_hovered || self.button_pressed) {
            self.button_hovered = false;
            self.button_pressed = false;
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let layout = self.layout_parts(ctx.font, ctx.bounds);
        let muted = disabled_color(ctx.theme.readable_muted(), ctx.enabled);
        let secondary = disabled_color(ctx.theme.text.with_alpha(0.86), ctx.enabled);

        if let (Some(r), Some(ch)) = (layout.icon_rect, codicon_char(&self.icon)) {
            draw_codicon(ctx.canvas, ch, r, muted, ctx.scale);
        }
        if let (Some(tl), Some(pos)) = (&layout.title_layout, layout.title_pos) {
            ctx.canvas
                .draw_text(ctx.font, tl, pos, 15.0, ctx.scale.max(1.0), secondary);
            ctx.canvas.draw_text(
                ctx.font,
                tl,
                pos + Vec2::new(0.5, 0.0),
                15.0,
                ctx.scale.max(1.0),
                secondary.with_alpha(secondary.a * 0.5),
            );
        }
        if let (Some(bl), Some(pos)) = (&layout.body_layout, layout.body_pos) {
            ctx.canvas
                .draw_text(ctx.font, bl, pos, 13.0, ctx.scale.max(1.0), muted);
        }
        if let (Some(btn_rect), Some(bl)) = (layout.button_rect, &layout.btn_layout) {
            let fill = if self.button_pressed {
                ctx.theme.elevated
            } else if self.button_hovered {
                ctx.theme.control()
            } else {
                ctx.theme.surface
            };
            ctx.canvas
                .rounded_rect(btn_rect, 6.0, disabled_color(fill, ctx.enabled));
            let border = if ctx.focused {
                ctx.theme.accent
            } else {
                ctx.theme.border
            };
            ctx.canvas.stroke_rect(
                btn_rect,
                6.0,
                if ctx.focused { 1.5 } else { 1.0 },
                disabled_color(border, ctx.enabled),
            );
            let tpos = btn_rect.min() + (btn_rect.size() - bl.size) * 0.5;
            ctx.canvas.draw_text(
                ctx.font,
                bl,
                tpos,
                13.0,
                ctx.scale.max(1.0),
                disabled_color(ctx.theme.text, ctx.enabled),
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || !self.focusable() {
            return;
        }
        let layout = self.layout_parts(&ctx.font, ctx.bounds);
        let Some(btn) = layout.button_rect else {
            return;
        };
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Move => {
                    let h = btn.contains(p.position);
                    if h != self.button_hovered {
                        self.button_hovered = h;
                        ctx.redraw();
                    }
                }
                Phase::Down if p.button == MouseButton::Left && btn.contains(p.position) => {
                    self.button_pressed = true;
                    ctx.focus();
                    ctx.capture();
                    ctx.redraw();
                    ctx.consume();
                }
                Phase::Up if p.button == MouseButton::Left => {
                    let fire = self.button_pressed && btn.contains(p.position);
                    self.button_pressed = false;
                    ctx.release();
                    if fire {
                        ctx.emit(Action::Pressed);
                        ctx.consume();
                    }
                    ctx.redraw();
                }
                Phase::Cancel => {
                    self.button_pressed = false;
                    ctx.release();
                }
                _ => {}
            },
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && matches!(key, Key::Enter | Key::KeypadEnter | Key::Space) => {
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
            _ => {}
        }
    }
}

// ============================================================================
// CodePreview (from C# CodeView.cs)
// ============================================================================

/// Read-only syntax-highlighted code preview with line numbers and virtualized scrolling.
pub struct CodePreview {
    text: String,
    lines: Vec<String>,
    spans: Vec<Vec<SyntaxSpan>>,
    language: Option<Language>,
    pub font_size: f32,
    pub line_numbers: bool,
    pub padding: Insets,
    pub highlight_line: Option<usize>,
    pub scroll_y: f32,
    pub scroll_x: f32,
    // Bumped whenever the text or its highlighting changes, what a recording of the paint is held against
    revision: crate::draw_list::Revision,
    paint_cache: crate::draw_list::SharedPaint,
}

impl Default for CodePreview {
    fn default() -> Self {
        Self::new("")
    }
}

impl CodePreview {
    const GUTTER_GAP_CHARS: usize = 2;

    pub fn new(text: impl Into<String>) -> Self {
        let mut s = Self {
            text: String::new(),
            lines: Vec::new(),
            spans: Vec::new(),
            language: Some(Language::Hidl),
            font_size: 13.0,
            line_numbers: true,
            padding: Insets::all(8.0),
            highlight_line: None,
            scroll_y: 0.0,
            scroll_x: 0.0,
            revision: crate::draw_list::Revision::default(),
            paint_cache: crate::draw_list::SharedPaint::new(),
        };
        s.set_text(text);
        s
    }

    pub fn with_language(mut self, lang_id: &str) -> Self {
        self.language = Language::from_language_id(lang_id);
        self.rehighlight();
        self
    }

    pub fn with_path(mut self, path: &str) -> Self {
        self.language = Language::from_path(path);
        self.rehighlight();
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let raw = text.into().replace("\r\n", "\n");
        self.lines = raw.split('\n').map(str::to_owned).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.text = raw;
        self.scroll_y = 0.0;
        self.scroll_x = 0.0;
        self.rehighlight();
    }

    pub fn set_code(&mut self, text: impl Into<String>, lang_id: &str) {
        self.language = Language::from_language_id(lang_id);
        self.set_text(text);
    }

    pub fn set_path(&mut self, text: impl Into<String>, path: &str) {
        self.language = Language::from_path(path);
        self.set_text(text);
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn rehighlight(&mut self) {
        self.revision.bump();
        let Some(lang) = self.language else {
            self.spans = vec![Vec::new(); self.lines.len()];
            return;
        };
        let result = Highlighter::new(lang).highlight(&self.text);
        self.spans = (0..self.lines.len())
            .map(|i| result.line(i).map_or_else(Vec::new, <[SyntaxSpan]>::to_vec))
            .collect();
    }

    fn gutter_width(&self, mono: &Font, px: f32) -> f32 {
        if !self.line_numbers {
            return 0.0;
        }
        let mut n = self.lines.len().max(1);
        let mut digits = 1usize;
        while n >= 10 {
            n /= 10;
            digits += 1;
        }
        let digits = digits.max(2);
        let zero_w = mono.layout_shared("0", px, &TextOptions::default()).size.x;
        zero_w * (digits + Self::GUTTER_GAP_CHARS) as f32
    }

    pub fn max_scroll_y(&self, bounds: Rect) -> f32 {
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let content_h = self.lines.len().max(1) as f32 * mono.line_height(px);
        let view_h = bounds.inset(self.padding).height;
        (content_h - view_h).max(0.0)
    }

    pub fn scroll_to_line(&mut self, line: usize, bounds: Rect) {
        let mono = Font::mono();
        let lh = mono.line_height(self.font_size.max(6.0));
        let target = line as f32 * lh;
        self.scroll_y = target.clamp(0.0, self.max_scroll_y(bounds));
    }
}

/// What painting a [`CodePreview`] reads of the widget's [`Paint`], so it can run into a recording as well.
struct CodePaint<'a> {
    theme: &'a Theme,
    bounds: Rect,
    scale: f32,
}

impl CodePreview {
    fn paint_into<D: Draw2D>(&self, canvas: &mut D, ctx: &CodePaint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        canvas.rounded_rect(ctx.bounds, 6.0, ctx.theme.field());
        canvas.stroke_rect(ctx.bounds, 6.0, 1.0, ctx.theme.border);

        let content = ctx.bounds.inset(self.padding);
        if content.is_empty() {
            return;
        }
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let lh = mono.line_height(px).max(1.0);
        let gutter = self.gutter_width(&mono, px);
        let zero_w = mono.layout_shared("0", px, &TextOptions::default()).size.x;
        let opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };

        let first = (self.scroll_y / lh).floor().max(0.0) as usize;
        let visible = (content.height / lh).ceil() as usize + 2;
        let end = (first + visible).min(self.lines.len());
        let ink = ctx.theme.syntax_ink(ctx.theme.field());
        let line_num_col = ctx.theme.line_number();

        canvas.clipped(content, |canvas| {
            for i in first..end {
                let top = content.y + i as f32 * lh - self.scroll_y;
                if self.highlight_line == Some(i) {
                    canvas.fill_rect(
                        Rect::new(content.x, top, content.width, lh),
                        ctx.theme.selection.with_alpha(ctx.theme.selection.a * 0.65),
                    );
                }

                if self.line_numbers {
                    let num = format!("{}", i + 1);
                    let right = content.x + gutter - zero_w * Self::GUTTER_GAP_CHARS as f32;
                    let nl = mono.layout_shared(&num, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &nl,
                        Vec2::new(right - nl.size.x, top),
                        px,
                        ctx.scale.max(1.0),
                        line_num_col,
                    );
                }

                let line = &self.lines[i];
                let code_x = content.x + gutter - self.scroll_x;
                let spans = &self.spans[i];
                if spans.is_empty() {
                    let tl = mono.layout_shared(line, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &tl,
                        Vec2::new(code_x, top),
                        px,
                        ctx.scale.max(1.0),
                        ctx.theme.text,
                    );
                    continue;
                }

                let mut at = 0usize;
                let mut x = code_x;
                for span in spans {
                    if span.start > at && span.start <= line.len() {
                        let gap = &line[at..span.start];
                        let gl = mono.layout_shared(gap, px, &opts);
                        canvas.draw_shared_text(
                            &mono,
                            &gl,
                            Vec2::new(x, top),
                            px,
                            ctx.scale.max(1.0),
                            ctx.theme.text,
                        );
                        x += gl.size.x;
                    }
                    let span_end = (span.start + span.length).min(line.len());
                    if span_end > span.start {
                        let piece = &line[span.start..span_end];
                        let pl = mono.layout_shared(piece, px, &opts);
                        canvas.draw_shared_text(
                            &mono,
                            &pl,
                            Vec2::new(x, top),
                            px,
                            ctx.scale.max(1.0),
                            ink.color(span.kind),
                        );
                        x += pl.size.x;
                        at = span_end;
                    }
                }
                if at < line.len() {
                    let tail = &line[at..];
                    let tl = mono.layout_shared(tail, px, &opts);
                    canvas.draw_shared_text(
                        &mono,
                        &tl,
                        Vec2::new(x, top),
                        px,
                        ctx.scale.max(1.0),
                        ctx.theme.text,
                    );
                }
            }
        });
    }
}

impl Widget for CodePreview {
    fn focusable(&self) -> bool {
        true
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let mono = Font::mono();
        let px = self.font_size.max(6.0);
        let opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };
        let widest = self
            .lines
            .iter()
            .map(|l| mono.layout_shared(l, px, &opts).size.x)
            .fold(0.0f32, f32::max);
        let gutter = self.gutter_width(&mono, px);
        let h = self.lines.len().max(1) as f32 * mono.line_height(px);
        Vec2::new(gutter + widest, h) + self.padding.size()
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        // The recording is held against the text and its highlighting, the scroll and the public styling fields,
        // which a setter cannot see. Size, scale, font and theme are in the context. A scroll is another picture,
        // a repaint with nothing changed (a hover elsewhere, an animation next to it) is a replay.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        {
            use std::hash::Hash;
            self.revision.get().hash(&mut hasher);
            for v in [
                self.font_size,
                self.scroll_y,
                self.scroll_x,
                self.padding.left,
                self.padding.top,
                self.padding.right,
                self.padding.bottom,
            ] {
                (v + 0.0).to_bits().hash(&mut hasher);
            }
            (self.line_numbers, self.highlight_line).hash(&mut hasher);
        }
        let revision = std::hash::Hasher::finish(&hasher);
        let context = crate::draw_list::PaintContext::of(ctx).with(&Font::mono().id());
        let args = CodePaint {
            theme: ctx.theme,
            bounds: ctx.bounds,
            scale: ctx.scale,
        };
        self.paint_cache
            .paint(ctx.canvas, revision, &context, |list| {
                self.paint_into(list, &args);
            });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let px = scroll.pixels(ctx.bounds.size());
                let max_y = self.max_scroll_y(ctx.bounds);
                let next_y = (self.scroll_y - px.y).clamp(0.0, max_y);
                let next_x = (self.scroll_x - px.x).max(0.0);
                if (next_y - self.scroll_y).abs() > 0.01 || (next_x - self.scroll_x).abs() > 0.01 {
                    self.scroll_y = next_y;
                    self.scroll_x = next_x;
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let max_y = self.max_scroll_y(ctx.bounds);
                let step = Font::mono().line_height(self.font_size.max(6.0)) * 3.0;
                match key {
                    Key::Down => self.scroll_y = (self.scroll_y + step).min(max_y),
                    Key::Up => self.scroll_y = (self.scroll_y - step).max(0.0),
                    Key::PageDown => {
                        self.scroll_y = (self.scroll_y + ctx.bounds.height * 0.85).min(max_y);
                    }
                    Key::PageUp => {
                        self.scroll_y = (self.scroll_y - ctx.bounds.height * 0.85).max(0.0);
                    }
                    Key::Home => self.scroll_y = 0.0,
                    Key::End => self.scroll_y = max_y,
                    _ => return,
                }
                ctx.redraw();
                ctx.consume();
            }
            _ => {}
        }
    }
}

// ============================================================================
// NotificationFeed (from C# Notifications.cs — distinct from motion::ToastStack)
// ============================================================================

/// Interactive card inside [`NotificationFeed`], matching C# `UINotification`.
#[derive(Clone, Debug)]
pub struct NotificationCard {
    pub id: u64,
    pub text: String,
    pub detail: String,
    pub icon: String,
    pub tone: Tone,
    /// `None` = no bar; `Some(NaN)` = indeterminate sweep; `Some(0..=1)` = determinate progress.
    pub progress: Option<f32>,
    /// Auto-dismiss time in seconds (`0.0` = persistent until closed).
    pub seconds: f32,
    pub actions: Vec<String>,
    pub closed: bool,
    age: f32,
    alpha: f32,
    arrive: f32,
    lit: f32,
    swipe_offset: f32,
    swipe_velocity: f32,
    swipe_detent_fired: bool,
}

impl NotificationCard {
    pub fn renew(&mut self) {
        self.age = 0.0;
        self.lit = 0.0;
        if !self.closed {
            self.alpha = 1.0;
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
    }

    pub fn swipe_offset(&self) -> f32 {
        self.swipe_offset
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedHit {
    Close(u64),
    Action(u64, usize),
    Card(u64),
}

/// Interactive VS Code-style notification feed with progress bars, action buttons,
/// arrival ring pulse, hover pause, and horizontal swipe-to-dismiss.
pub struct NotificationFeed {
    cards: Vec<NotificationCard>,
    next_id: u64,
    pub width: f32,
    pub max_shown: usize,
    pub font_size: f32,
    text_scale: f32,
    sweep: f32,
    hovered_hit: Option<FeedHit>,
    drag_hit: Option<FeedHit>,
    drag_start_x: f32,
    drag_swiping: bool,
}

impl Default for NotificationFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationFeed {
    const PADDING: f32 = 12.0;
    const GAP: f32 = 8.0;
    const ICON: f32 = 16.0;
    const CLOSE: f32 = 14.0;
    const BAR_H: f32 = 6.0;
    const ACTION_H: f32 = 24.0;
    const ARRIVE: f32 = 0.24;
    const FADE: f32 = 0.40;
    const CALL: f32 = 1.5;
    const SWEEP_SECONDS: f32 = 1.4;
    const SLIDE: f32 = 36.0;
    const SWIPE_START: f32 = 5.0;
    const SWIPE_DISMISS: f32 = 88.0;
    const SWIPE_FADE: f32 = 160.0;

    pub fn new() -> Self {
        Self {
            cards: Vec::new(),
            next_id: 1,
            width: 380.0,
            max_shown: 4,
            font_size: 13.0,
            text_scale: 0.0,
            sweep: 0.0,
            hovered_hit: None,
            drag_hit: None,
            drag_start_x: 0.0,
            drag_swiping: false,
        }
    }

    /// Ratio to the 13 px default. Zero restores the themed font size.
    pub fn set_text_scale(&mut self, ratio: f32) {
        self.text_scale = if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            0.0
        };
    }

    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn text_pixels(&self) -> f32 {
        if self.text_scale > 0.0 {
            13.0 * self.text_scale
        } else {
            self.font_size.max(8.0)
        }
    }

    pub fn cards(&self) -> &[NotificationCard] {
        &self.cards
    }

    pub fn card_mut(&mut self, id: u64) -> Option<&mut NotificationCard> {
        self.cards.iter_mut().find(|c| c.id == id)
    }

    /// Shows a notification card, capitalizing its initial lowercase character like C#.
    pub fn show(
        &mut self,
        text: impl Into<String>,
        icon: impl Into<String>,
        tone: Tone,
        seconds: f32,
        actions: Vec<String>,
    ) -> u64 {
        let mut msg = text.into();
        if let Some(first) = msg.chars().next()
            && first.is_lowercase()
        {
            let rest = &msg[first.len_utf8()..];
            msg = format!("{}{}", first.to_uppercase(), rest);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.cards.push(NotificationCard {
            id,
            text: msg,
            detail: String::new(),
            icon: icon.into(),
            tone,
            progress: None,
            seconds: seconds.max(0.0),
            actions,
            closed: false,
            age: 0.0,
            alpha: 1.0,
            arrive: 0.0,
            lit: 0.0,
            swipe_offset: 0.0,
            swipe_velocity: 0.0,
            swipe_detent_fired: false,
        });
        let keep = self.max_shown.max(1);
        if self.cards.len() > keep {
            let drop = self.cards.len() - keep;
            self.cards.drain(0..drop);
        }
        id
    }

    pub fn close(&mut self, id: u64) {
        if let Some(c) = self.card_mut(id) {
            c.close();
        }
    }

    pub fn renew(&mut self, id: u64) {
        if let Some(c) = self.card_mut(id) {
            c.renew();
        }
    }

    fn card_width(&self, bounds: Rect) -> f32 {
        if bounds.width > 1.0 {
            self.width.min(bounds.width)
        } else {
            self.width
        }
    }

    fn card_layout(&self, card: &NotificationCard, font: &Font, card_w: f32) -> (f32, Vec<Rect>) {
        let px = self.text_pixels();
        let text_w = (card_w - Self::PADDING * 3.0 - Self::ICON - Self::CLOSE).max(40.0);
        let wrap_opts = TextOptions {
            max_width: Some(text_w),
            wrap: TextWrap::Word,
            ..TextOptions::default()
        };
        let text_h = font
            .layout_shared(&card.text, px, &wrap_opts)
            .size
            .y
            .max(font.line_height(px));
        let detail_h = if card.detail.is_empty() {
            0.0
        } else {
            font.line_height(px * 0.85) + Self::GAP * 0.5
        };
        let bar_h = if card.progress.is_some() {
            Self::BAR_H + Self::GAP
        } else {
            0.0
        };

        let mut btn_rects = Vec::with_capacity(card.actions.len());
        let mut btn_area_h = 0.0f32;
        if !card.actions.is_empty() {
            let inset = Self::PADDING.min(card_w * 0.5);
            let edge = card_w - inset;
            let mut right = edge;
            let mut row_top = 0.0f32;
            let single = TextOptions {
                wrap: TextWrap::None,
                ..TextOptions::default()
            };
            for label in &card.actions {
                let nat = font.layout_shared(label, px, &single).size.x + Self::PADDING * 2.0;
                let bw = nat.min((edge - inset).max(24.0));
                if right < edge && right - bw < inset {
                    right = edge;
                    row_top += Self::ACTION_H + Self::GAP;
                }
                btn_rects.push(Rect::new(right - bw, row_top, bw, Self::ACTION_H));
                right -= bw + Self::GAP;
            }
            btn_area_h = row_top + Self::ACTION_H + Self::GAP;
        }

        let total_h = Self::PADDING * 2.0 + Self::ICON.max(text_h) + detail_h + bar_h + btn_area_h;
        (total_h, btn_rects)
    }

    fn card_rects(&self, bounds: Rect, font: &Font) -> Vec<(Rect, Vec<Rect>, Rect)> {
        let card_w = self.card_width(bounds);
        let mut y = bounds.bottom();
        let mut out = vec![(Rect::ZERO, Vec::new(), Rect::ZERO); self.cards.len()];
        for i in (0..self.cards.len()).rev() {
            let card = &self.cards[i];
            let (h, rel_btns) = self.card_layout(card, font, card_w);
            y -= h;
            let slide = (1.0 - card.alpha) * Self::SLIDE + card.swipe_offset;
            let rect = Rect::new(bounds.right() - card_w + slide, y, card_w, h);
            let close = Rect::new(
                rect.right() - Self::PADDING - Self::CLOSE,
                rect.y + Self::PADDING,
                Self::CLOSE,
                Self::CLOSE,
            );
            let btn_base_y = rect.bottom() - Self::PADDING - Self::ACTION_H;
            let max_rel_y = rel_btns.iter().map(|r| r.y).fold(0.0f32, f32::max);
            let btns = rel_btns
                .into_iter()
                .map(|r| {
                    Rect::new(
                        rect.x + r.x,
                        btn_base_y - (max_rel_y - r.y),
                        r.width,
                        r.height,
                    )
                })
                .collect();
            out[i] = (rect, btns, close);
            y -= Self::GAP * card.alpha;
        }
        out
    }

    fn hit_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<FeedHit> {
        let rects = self.card_rects(bounds, font);
        for (i, (rect, btns, close)) in rects.iter().enumerate().rev() {
            let card = &self.cards[i];
            if card.closed || !rect.contains(point) {
                continue;
            }
            if close.contains(point) {
                return Some(FeedHit::Close(card.id));
            }
            for (idx, b) in btns.iter().enumerate() {
                if b.contains(point) {
                    return Some(FeedHit::Action(card.id, idx));
                }
            }
            return Some(FeedHit::Card(card.id));
        }
        None
    }
}

impl Widget for NotificationFeed {
    fn hit_test_visible(&self) -> bool {
        self.cards.iter().any(|card| !card.closed)
    }

    fn contains_hit_point(&self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        self.hit_at(bounds, font, point).is_some()
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let w = if available.x.is_finite() && available.x > 0.0 {
            self.width.min(available.x)
        } else {
            self.width
        };
        let mut h = 0.0f32;
        for card in &self.cards {
            h += self.card_layout(card, font, w).0 + Self::GAP;
        }
        Vec2::new(w, (h - Self::GAP).max(0.0))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.cards.is_empty() {
            return;
        }
        self.sweep = (self.sweep + dt / Self::SWEEP_SECONDS) % 1.0;
        let hovered_card = match self.hovered_hit {
            Some(FeedHit::Close(id) | FeedHit::Action(id, _) | FeedHit::Card(id)) => Some(id),
            None => None,
        };
        let reduced_motion = horizon_tween::MotionPolicy::reduced_motion();
        let mut need_redraw = false;

        for card in &mut self.cards {
            if !card.closed && !(self.drag_swiping && self.drag_hit == Some(FeedHit::Card(card.id)))
            {
                if card.swipe_offset.abs() > 0.2 || card.swipe_velocity.abs() > 0.5 {
                    if reduced_motion {
                        card.swipe_offset = 0.0;
                        card.swipe_velocity = 0.0;
                    } else {
                        let accel = -180.0 * card.swipe_offset - 22.0 * card.swipe_velocity;
                        card.swipe_velocity += accel * dt;
                        card.swipe_offset += card.swipe_velocity * dt;
                    }
                    need_redraw = true;
                } else {
                    card.swipe_offset = 0.0;
                    card.swipe_velocity = 0.0;
                }
            }
            if card.lit < Self::CALL {
                card.lit += dt;
                need_redraw = true;
            }
            let held = hovered_card == Some(card.id);
            if !held && !card.closed && card.seconds > 0.0 {
                card.age += dt;
            }
            card.arrive = (card.arrive + dt / Self::ARRIVE).min(1.0);
            let going = if card.closed {
                card.alpha - dt / Self::FADE
            } else if card.seconds > 0.0 {
                ((card.seconds - card.age) / Self::FADE).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let inv = 1.0 - card.arrive;
            card.alpha = if card.closed {
                going.max(0.0)
            } else {
                going.min(1.0 - inv * inv * inv)
            };
            if card.progress.is_some_and(f32::is_nan) || card.arrive < 1.0 || card.closed {
                need_redraw = true;
            }
        }
        let before = self.cards.len();
        self.cards.retain(|c| c.alpha > 0.001);
        if self.cards.len() != before || need_redraw {
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.cards.is_empty() || ctx.bounds.is_empty() {
            return;
        }
        let px = self.text_pixels();
        let rects = self.card_rects(ctx.bounds, ctx.font);
        let single_opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };

        for (i, card) in self.cards.iter().enumerate() {
            let (rect, btns, close) = &rects[i];
            let swipe_fade = (1.0 - card.swipe_offset / Self::SWIPE_FADE).clamp(0.25, 1.0);
            let alpha = card.alpha * swipe_fade;
            let mark = ctx.theme.tone(card.tone);

            ctx.canvas
                .shadow(*rect, 8.0, 10.0, Color::BLACK.with_alpha(0.32 * alpha));
            ctx.canvas
                .rounded_rect(*rect, 8.0, ctx.theme.elevated.with_alpha(0.96 * alpha));
            ctx.canvas.stroke_rect(
                *rect,
                8.0,
                1.0,
                ctx.theme.border.with_alpha(ctx.theme.border.a * alpha),
            );

            // Left stripe
            let stripe = Rect::new(
                rect.x + 4.0,
                rect.y + 6.0,
                3.0,
                (rect.height - 12.0).max(2.0),
            );
            ctx.canvas
                .rounded_rect(stripe, 1.5, mark.with_alpha(mark.a * alpha));

            // Arrival ring beat
            if !card.closed && card.lit < Self::CALL {
                let through = card.lit / Self::CALL;
                let beat = (1.0 - through) * (0.5 + 0.5 * (through * PI * 4.0).cos());
                ctx.canvas
                    .stroke_rect(*rect, 8.0, 2.0, mark.with_alpha(mark.a * beat * alpha));
            }

            let left = rect.x + Self::PADDING;
            let top = rect.y + Self::PADDING;
            if let Some(ch) = codicon_char(&card.icon) {
                draw_codicon(
                    ctx.canvas,
                    ch,
                    Rect::new(left, top, Self::ICON, Self::ICON),
                    mark.with_alpha(mark.a * alpha),
                    ctx.scale,
                );
            }

            let close_hovered = self.hovered_hit == Some(FeedHit::Close(card.id));
            if let Some(ch) = codicon_char("close") {
                draw_codicon(
                    ctx.canvas,
                    ch,
                    *close,
                    ctx.theme
                        .text
                        .with_alpha((if close_hovered { 0.9 } else { 0.5 }) * alpha),
                    ctx.scale,
                );
            }

            let text_left = left + Self::ICON + Self::PADDING;
            let text_w = (close.x - Self::PADDING - text_left).max(24.0);
            let wrap_opts = TextOptions {
                max_width: Some(text_w),
                wrap: TextWrap::Word,
                ..TextOptions::default()
            };
            let msg_sz = draw_shared_text(
                ctx,
                ctx.font,
                &card.text,
                Vec2::new(text_left, top),
                px,
                &wrap_opts,
                ctx.theme.text.with_alpha(alpha),
            );
            let mut below = top + msg_sz.y.max(Self::ICON) + Self::GAP * 0.5;

            if !card.detail.is_empty() {
                let detail_px = px * 0.85;
                let trimmed =
                    trim_text(ctx.font, &card.detail, detail_px, text_w, TextTrimming::End);
                let d_sz = draw_shared_text(
                    ctx,
                    ctx.font,
                    &trimmed,
                    Vec2::new(text_left, below),
                    detail_px,
                    &single_opts,
                    ctx.theme.readable_muted().with_alpha(0.75 * alpha),
                );
                below += d_sz.y + Self::GAP * 0.5;
            }

            if let Some(progress) = card.progress {
                let track = Rect::new(
                    text_left,
                    below,
                    (rect.right() - Self::PADDING - text_left).max(20.0),
                    Self::BAR_H,
                );
                paint_progress_control(
                    ctx,
                    track,
                    (!progress.is_nan()).then_some(progress),
                    self.sweep,
                    Some(String::new()),
                );
            }

            for (idx, b) in btns.iter().enumerate() {
                let lit = self.hovered_hit == Some(FeedHit::Action(card.id, idx));
                let (bg, fg) = if idx == 0 {
                    let a = if lit { 1.0 } else { 0.82 } * alpha;
                    (
                        ctx.theme.accent.with_alpha(a),
                        ctx.theme.on_accent_for().with_alpha(alpha),
                    )
                } else {
                    let a = if lit { 0.20 } else { 0.11 } * alpha;
                    (
                        ctx.theme.text.with_alpha(a),
                        ctx.theme.text.with_alpha(alpha),
                    )
                };
                ctx.canvas.rounded_rect(*b, 5.0, bg);
                let shown = trim_text(
                    ctx.font,
                    &card.actions[idx],
                    px,
                    (b.width - Self::PADDING).max(0.0),
                    TextTrimming::End,
                );
                let tl = ctx.font.layout_shared(&shown, px, &single_opts);
                let tpos = b.min() + (b.size() - tl.size) * 0.5;
                ctx.canvas
                    .draw_text(ctx.font, &tl, tpos, px, ctx.scale.max(1.0), fg);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.cards.is_empty() {
            return;
        }
        if let InputEvent::Pointer(p) = &event.event {
            match p.phase {
                Phase::Move => {
                    if self.drag_hit.is_some() {
                        let delta = p.position.x - self.drag_start_x;
                        if !self.drag_swiping && delta.abs() >= Self::SWIPE_START {
                            self.drag_swiping = true;
                        }
                        if self.drag_swiping
                            && let Some(
                                FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _),
                            ) = self.drag_hit
                        {
                            let reached_dismiss = if let Some(card) = self.card_mut(id) {
                                let reached = delta >= Self::SWIPE_DISMISS
                                    && card.swipe_offset < Self::SWIPE_DISMISS
                                    && !card.swipe_detent_fired;
                                card.swipe_offset = if delta >= 0.0 { delta } else { delta * 0.22 };
                                if reached {
                                    card.swipe_detent_fired = true;
                                } else if delta < Self::SWIPE_DISMISS {
                                    card.swipe_detent_fired = false;
                                }
                                reached
                            } else {
                                false
                            };
                            if reached_dismiss {
                                // Domain event only; host maps to platform haptic if desired.
                                ctx.emit(Action::Custom(format!("notify:{id}:haptic:alignment")));
                            }
                            ctx.redraw();
                            ctx.consume();
                        }
                    } else {
                        let hit = self.hit_at(ctx.bounds, &ctx.font, p.position);
                        if hit != self.hovered_hit {
                            self.hovered_hit = hit;
                            ctx.redraw();
                        }
                    }
                }
                Phase::Down if p.button == MouseButton::Left => {
                    if let Some(hit) = self.hit_at(ctx.bounds, &ctx.font, p.position) {
                        self.drag_hit = Some(hit);
                        self.drag_start_x = p.position.x;
                        self.drag_swiping = false;
                        ctx.capture();
                        ctx.consume();
                    }
                }
                Phase::Up if p.button == MouseButton::Left => {
                    let started = self.drag_hit.take();
                    let swiped = self.drag_swiping;
                    self.drag_swiping = false;
                    ctx.release();
                    let Some(hit) = started else {
                        return;
                    };
                    if swiped {
                        if let FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _) = hit
                            && let Some(card) = self.card_mut(id)
                        {
                            card.swipe_detent_fired = false;
                            if card.swipe_offset >= Self::SWIPE_DISMISS {
                                card.close();
                                ctx.emit(Action::Custom(format!("notify:{id}:dismiss")));
                            } else if horizon_tween::MotionPolicy::reduced_motion() {
                                card.swipe_offset = 0.0;
                                card.swipe_velocity = 0.0;
                            }
                            // Non-dismissed non-reduced-motion release snaps back via tick spring.
                        }
                        ctx.redraw();
                        ctx.consume();
                        return;
                    }
                    if self.hit_at(ctx.bounds, &ctx.font, p.position) == Some(hit) {
                        match hit {
                            FeedHit::Close(id) => {
                                self.close(id);
                                ctx.emit(Action::Custom(format!("notify:{id}:close")));
                            }
                            FeedHit::Action(id, idx) => {
                                self.close(id);
                                ctx.emit(Action::Custom(format!("notify:{id}:action:{idx}")));
                            }
                            FeedHit::Card(_) => {}
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Cancel => {
                    let started = self.drag_hit.take();
                    let swiped = self.drag_swiping;
                    self.drag_swiping = false;
                    ctx.release();
                    if swiped
                        && let Some(FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _)) =
                            started
                        && let Some(card) = self.card_mut(id)
                    {
                        card.swipe_detent_fired = false;
                        if card.swipe_offset >= Self::SWIPE_DISMISS {
                            card.close();
                            ctx.emit(Action::Custom(format!("notify:{id}:dismiss")));
                        } else {
                            card.swipe_offset = 0.0;
                            card.swipe_velocity = 0.0;
                        }
                        ctx.redraw();
                    }
                }
                _ => {}
            }
        }
    }
}

// ============================================================================
// WorkCards (from C# UIWorkCards.cs)
// ============================================================================

/// Lifecycle state of a background [`WorkItem`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkState {
    #[default]
    Waiting,
    Running,
    Succeeded,
    Cancelled,
    Failed,
}

impl WorkState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }
}

/// Progress/status record for one background operation tracked by [`WorkCards`].
#[derive(Clone, Debug)]
pub struct WorkItem {
    pub id: u64,
    pub key: String,
    pub title: String,
    pub message: String,
    pub state: WorkState,
    pub progress: Option<f32>,
    pub cancellable: bool,
    pub error: Option<String>,
    pub output: Vec<String>,
    pub duration_seconds: Option<f32>,
    pub listed: bool,
    version: u64,
}

impl WorkItem {
    pub fn new(id: u64, key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id,
            key: key.into(),
            title: title.into(),
            message: String::new(),
            state: WorkState::Running,
            progress: None,
            cancellable: true,
            error: None,
            output: Vec::new(),
            duration_seconds: None,
            listed: true,
            version: 1,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn percent(&self) -> Option<i32> {
        self.progress
            .filter(|p| p.is_finite() && *p < 1.0)
            .map(|p| (p.clamp(0.0, 1.0) * 100.0) as i32)
    }

    pub fn set_progress(&mut self, progress: Option<f32>) {
        self.progress = progress.map(|p| p.clamp(0.0, 1.0));
        if self.state == WorkState::Waiting {
            self.state = WorkState::Running;
        }
        self.version = self.version.wrapping_add(1);
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.version = self.version.wrapping_add(1);
    }

    pub fn push_output(&mut self, line: impl Into<String>) {
        self.output.push(line.into());
        self.version = self.version.wrapping_add(1);
    }

    pub fn cancel(&mut self) {
        if self.is_active() && self.cancellable {
            self.state = WorkState::Cancelled;
            self.progress = None;
            self.version = self.version.wrapping_add(1);
        }
    }

    pub fn succeed(&mut self, duration_seconds: Option<f32>) {
        self.state = WorkState::Succeeded;
        self.progress = Some(1.0);
        self.duration_seconds = duration_seconds;
        self.version = self.version.wrapping_add(1);
    }

    pub fn fail(&mut self, error: impl Into<String>, duration_seconds: Option<f32>) {
        self.state = WorkState::Failed;
        self.progress = None;
        self.error = Some(error.into());
        self.duration_seconds = duration_seconds;
        self.version = self.version.wrapping_add(1);
    }
}

/// User interaction emitted by [`WorkCards`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkCardEvent {
    Cancel(u64),
    Output(u64),
    Dismiss(u64),
}

/// Menu row generated by [`WorkCards::menu_entries`], matching C# `UIWorkCards.Menu`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkMenuEntry {
    pub work_id: Option<u64>,
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub cancels: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkHit {
    Cancel(u64),
    Output(u64),
    Dismiss(u64),
}

/// Background work cards with live progress bars, cancel controls, output inspection,
/// [`StatusBar`] synchronization, and optional mirroring to [`NotificationFeed`].
pub struct WorkCards {
    items: Vec<WorkItem>,
    next_id: u64,
    pub width: f32,
    pub failure_seconds: f32,
    pub show_output: bool,
    elapsed: f32,
    events: Vec<WorkCardEvent>,
    hovered_hit: Option<WorkHit>,
    pressed_hit: Option<WorkHit>,
    last_status_summary: Option<(u64, String, usize, i32)>,
    synced_toasts: HashMap<u64, (u64, u64, WorkState)>,
}

impl Default for WorkCards {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkCards {
    const PAD: f32 = 10.0;
    const GAP: f32 = 8.0;
    const BTN_H: f32 = 22.0;

    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
            width: 360.0,
            failure_seconds: 0.0,
            show_output: true,
            elapsed: 0.0,
            events: Vec::new(),
            hovered_hit: None,
            pressed_hit: None,
            last_status_summary: None,
            synced_toasts: HashMap::new(),
        }
    }

    pub fn items(&self) -> &[WorkItem] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&WorkItem> {
        self.items.iter().find(|w| w.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut WorkItem> {
        self.items.iter_mut().find(|w| w.id == id)
    }

    pub fn find_active_by_key(&self, key: &str) -> Option<&WorkItem> {
        self.items.iter().find(|w| w.key == key && w.is_active())
    }

    /// Starts (or renews existing active) work by `key`.
    pub fn start(
        &mut self,
        key: impl Into<String>,
        title: impl Into<String>,
        cancellable: bool,
    ) -> u64 {
        let key = key.into();
        let title = title.into();
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|w| w.key == key && w.is_active())
        {
            existing.title = title;
            existing.version = existing.version.wrapping_add(1);
            return existing.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut item = WorkItem::new(id, key, title);
        item.cancellable = cancellable;
        self.items.push(item);
        id
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        if let Some(item) = self.get_mut(id)
            && item.is_active()
            && item.cancellable
        {
            item.cancel();
            return true;
        }
        false
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|w| w.id != id);
        self.synced_toasts.remove(&id);
    }

    pub fn active_count(&self) -> usize {
        self.items
            .iter()
            .filter(|w| w.listed && w.is_active())
            .count()
    }

    pub fn take_events(&mut self) -> Vec<WorkCardEvent> {
        std::mem::take(&mut self.events)
    }

    /// Updates an existing [`panels::StatusBar`] item with active work count & progress.
    pub fn sync_status_bar(&mut self, bar: &mut StatusBar, item_index: usize) {
        let active: Vec<&WorkItem> = self
            .items
            .iter()
            .filter(|w| w.listed && w.is_active())
            .collect();
        let going = active.len();
        if let Some(slot) = bar.item_mut(item_index) {
            slot.visible = going > 0;
        }
        if going == 0 {
            self.last_status_summary = None;
            return;
        }
        let newest = *active.last().unwrap();
        let pct = newest.percent().unwrap_or(-1);
        let sig = (newest.id, newest.title.clone(), going, pct);
        if self.last_status_summary.as_ref() == Some(&sig) {
            return;
        }
        self.last_status_summary = Some(sig);
        let base = if going == 1 {
            format!("$(sync~spin) {}", newest.title)
        } else {
            format!("$(sync~spin) {} and {} more", newest.title, going - 1)
        };
        let text = if pct >= 0 {
            format!("{base} {pct}%")
        } else {
            base
        };
        bar.set_text(item_index, text);
    }

    /// Mirrors work state changes into a [`NotificationFeed`] matching C# `UIWorkCards`.
    pub fn sync_to_notifications(&mut self, feed: &mut NotificationFeed) {
        for item in &self.items {
            if let Some(&(toast_id, seen_ver, seen_state)) = self.synced_toasts.get(&item.id) {
                if seen_ver == item.version && seen_state == item.state {
                    continue;
                }
                if let Some(card) = feed.card_mut(toast_id) {
                    if item.is_active() {
                        card.detail = item.message.clone();
                        card.progress = if item.state == WorkState::Waiting {
                            Some(f32::NAN)
                        } else {
                            Some(item.progress.unwrap_or(f32::NAN))
                        };
                    } else {
                        card.progress = None;
                        card.actions.clear();
                        match item.state {
                            WorkState::Succeeded => {
                                let took = item
                                    .duration_seconds
                                    .map(|s| format!(", {s:.1} s"))
                                    .unwrap_or_default();
                                card.text = format!("{}, done{took}", item.title);
                                card.icon = "check".to_owned();
                                card.tone = Tone::Success;
                                card.seconds = 6.0;
                                card.detail.clear();
                            }
                            WorkState::Cancelled => {
                                card.text = format!("{}, stopped", item.title);
                                card.icon = "stop".to_owned();
                                card.tone = Tone::Warning;
                                card.seconds = 4.0;
                                card.detail = item.message.clone();
                            }
                            _ => {
                                let err = item.error.as_deref().unwrap_or("failed");
                                card.text = format!("{} didn't work, {err}", item.title);
                                card.icon = "error".to_owned();
                                card.tone = Tone::Danger;
                                card.seconds = self.failure_seconds;
                                card.detail = item.message.clone();
                            }
                        }
                        if self.show_output && !item.output.is_empty() {
                            card.actions.push("Output".to_owned());
                        }
                        card.renew();
                    }
                    self.synced_toasts
                        .insert(item.id, (toast_id, item.version, item.state));
                }
            } else if item.is_active() {
                let actions = if item.cancellable {
                    vec!["Cancel".to_owned()]
                } else {
                    Vec::new()
                };
                let toast_id = feed.show(&item.title, "sync", Tone::Accent, 0.0, actions);
                if let Some(card) = feed.card_mut(toast_id) {
                    card.detail = item.message.clone();
                    card.progress = Some(item.progress.unwrap_or(f32::NAN));
                }
                self.synced_toasts
                    .insert(item.id, (toast_id, item.version, item.state));
            }
        }
    }

    /// Generates work summary rows for menus, matching C# `UIWorkCards.Menu`.
    pub fn menu_entries(&self) -> Vec<WorkMenuEntry> {
        let mut out = Vec::new();
        for w in self.items.iter().filter(|w| w.listed).take(12) {
            let detail = match w.state {
                WorkState::Waiting => "waiting".to_owned(),
                WorkState::Running => w
                    .percent()
                    .map_or_else(|| "going".to_owned(), |p| format!("{p}%")),
                WorkState::Succeeded => "done".to_owned(),
                WorkState::Cancelled => "stopped".to_owned(),
                WorkState::Failed => "failed".to_owned(),
            };
            if w.is_active() && w.cancellable {
                out.push(WorkMenuEntry {
                    work_id: Some(w.id),
                    label: format!("Stop {}", w.title),
                    detail,
                    icon: "stop".to_owned(),
                    cancels: true,
                    enabled: true,
                });
            } else {
                let icon = match w.state {
                    WorkState::Failed => "error",
                    _ if w.is_active() => "sync",
                    _ => "check",
                };
                out.push(WorkMenuEntry {
                    work_id: Some(w.id),
                    label: w.title.clone(),
                    detail,
                    icon: icon.to_owned(),
                    cancels: false,
                    enabled: true,
                });
            }
        }
        if out.is_empty() {
            out.push(WorkMenuEntry {
                work_id: None,
                label: "Nothing going".to_owned(),
                detail: String::new(),
                icon: String::new(),
                cancels: false,
                enabled: false,
            });
        }
        out
    }

    fn card_height(&self, item: &WorkItem, font: &Font) -> f32 {
        let line = font.line_height(13.0);
        let mut h = Self::PAD * 2.0 + line.max(18.0);
        if !item.message.is_empty() || item.error.is_some() {
            h += font.line_height(11.5) + 4.0;
        }
        if item.is_active() {
            h += 14.0 + 6.0;
        }
        if (item.is_active() && item.cancellable)
            || (!item.is_active() && self.show_output && !item.output.is_empty())
        {
            h += Self::BTN_H + 6.0;
        }
        h
    }

    fn layout_cards(
        &self,
        bounds: Rect,
        font: &Font,
    ) -> Vec<(Rect, Option<Rect>, Option<Rect>, Rect)> {
        let w = if bounds.width > 1.0 {
            self.width.min(bounds.width)
        } else {
            self.width
        };
        let mut y = bounds.y;
        let mut out = Vec::with_capacity(self.items.len());
        for item in &self.items {
            let h = self.card_height(item, font);
            let rect = Rect::new(bounds.x, y, w, h);
            let dismiss = Rect::new(
                rect.right() - Self::PAD - 16.0,
                rect.y + Self::PAD,
                16.0,
                16.0,
            );
            let btn_y = rect.bottom() - Self::PAD - Self::BTN_H;
            let cancel = (item.is_active() && item.cancellable)
                .then(|| Rect::new(rect.right() - Self::PAD - 64.0, btn_y, 64.0, Self::BTN_H));
            let output = (!item.is_active() && self.show_output && !item.output.is_empty())
                .then(|| Rect::new(rect.right() - Self::PAD - 64.0, btn_y, 64.0, Self::BTN_H));
            out.push((rect, cancel, output, dismiss));
            y += h + Self::GAP;
        }
        out
    }

    fn hit_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<WorkHit> {
        let layouts = self.layout_cards(bounds, font);
        for (item, (rect, cancel, output, dismiss)) in self.items.iter().zip(layouts) {
            if !rect.contains(point) {
                continue;
            }
            if cancel.is_some_and(|r| r.contains(point)) {
                return Some(WorkHit::Cancel(item.id));
            }
            if output.is_some_and(|r| r.contains(point)) {
                return Some(WorkHit::Output(item.id));
            }
            if dismiss.contains(point) {
                return Some(WorkHit::Dismiss(item.id));
            }
        }
        None
    }
}

impl Widget for WorkCards {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let w = if available.x.is_finite() && available.x > 0.0 {
            self.width.min(available.x)
        } else {
            self.width
        };
        let mut h = 0.0f32;
        for item in &self.items {
            h += self.card_height(item, font) + Self::GAP;
        }
        Vec2::new(w, (h - Self::GAP).max(0.0))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if dt > 0.0 && self.active_count() > 0 {
            self.elapsed = (self.elapsed + dt) % 3600.0;
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.items.is_empty() || ctx.bounds.is_empty() {
            return;
        }
        let layouts = self.layout_cards(ctx.bounds, ctx.font);
        let single_opts = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };

        for (item, (rect, cancel_btn, output_btn, dismiss_btn)) in self.items.iter().zip(layouts) {
            let tone = match item.state {
                WorkState::Waiting | WorkState::Running => Tone::Accent,
                WorkState::Succeeded => Tone::Success,
                WorkState::Cancelled => Tone::Warning,
                WorkState::Failed => Tone::Danger,
            };
            let tone_col = ctx.theme.tone(tone);
            ctx.canvas.rounded_rect(rect, 7.0, ctx.theme.elevated);
            ctx.canvas.stroke_rect(rect, 7.0, 1.0, ctx.theme.border);
            ctx.canvas.rounded_rect(
                Rect::new(
                    rect.x + 3.0,
                    rect.y + 5.0,
                    3.0,
                    (rect.height - 10.0).max(2.0),
                ),
                1.5,
                tone_col,
            );

            let icon_rect = Rect::new(rect.x + Self::PAD + 4.0, rect.y + Self::PAD, 16.0, 16.0);
            if item.is_active() {
                // Inline 8-dot spinner ring matching SpinnerStyle::Ring
                let c = icon_rect.center();
                let head = (self.elapsed / 0.9).fract() * 8.0;
                for i in 0..8 {
                    let ang = -PI * 0.5 + TAU * (i as f32) / 8.0;
                    let behind = (head - i as f32).rem_euclid(8.0) / 8.0;
                    ctx.canvas.circle(
                        c + Vec2::new(ang.cos(), ang.sin()) * 5.8,
                        1.4,
                        tone_col.with_alpha(1.0 - behind * 0.8),
                    );
                }
            } else {
                let icon_name = match item.state {
                    WorkState::Succeeded => "check",
                    WorkState::Cancelled => "stop",
                    _ => "error",
                };
                if let Some(ch) = codicon_char(icon_name) {
                    draw_codicon(ctx.canvas, ch, icon_rect, tone_col, ctx.scale);
                }
            }

            if let Some(ch) = codicon_char("close") {
                let hovered = self.hovered_hit == Some(WorkHit::Dismiss(item.id));
                draw_codicon(
                    ctx.canvas,
                    ch,
                    dismiss_btn,
                    ctx.theme.text.with_alpha(if hovered { 0.9 } else { 0.45 }),
                    ctx.scale,
                );
            }

            let title_x = icon_rect.right() + 8.0;
            let title_avail = (dismiss_btn.x - 6.0 - title_x).max(20.0);
            let title_text = trim_text(ctx.font, &item.title, 13.0, title_avail, TextTrimming::End);
            let title_sz = draw_shared_text(
                ctx,
                ctx.font,
                &title_text,
                Vec2::new(title_x, rect.y + Self::PAD),
                13.0,
                &single_opts,
                ctx.theme.text,
            );
            let mut y = rect.y + Self::PAD + title_sz.y.max(16.0) + 4.0;

            let detail_text = item
                .error
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(item.message.as_str());
            if !detail_text.is_empty() {
                let d_avail = (rect.right() - Self::PAD - title_x).max(20.0);
                let trimmed = trim_text(ctx.font, detail_text, 11.5, d_avail, TextTrimming::End);
                let d_col = if item.state == WorkState::Failed {
                    ctx.theme.danger
                } else {
                    ctx.theme.readable_muted()
                };
                let d_sz = draw_shared_text(
                    ctx,
                    ctx.font,
                    &trimmed,
                    Vec2::new(title_x, y),
                    11.5,
                    &single_opts,
                    d_col,
                );
                y += d_sz.y + 4.0;
            }

            if item.is_active() {
                let bar_w = (rect.right() - Self::PAD - title_x).max(24.0);
                let bar_rect = Rect::new(title_x, y, bar_w, 14.0);
                paint_progress_control(
                    ctx,
                    bar_rect,
                    item.progress,
                    (self.elapsed / 1.4).fract(),
                    None,
                );
            }

            if let Some(btn) = cancel_btn {
                let hovered = self.hovered_hit == Some(WorkHit::Cancel(item.id));
                let pressed = self.pressed_hit == Some(WorkHit::Cancel(item.id));
                let bg = if pressed {
                    ctx.theme.danger.with_alpha(0.28)
                } else if hovered {
                    ctx.theme.danger.with_alpha(0.18)
                } else {
                    ctx.theme.surface
                };
                ctx.canvas.rounded_rect(btn, 5.0, bg);
                ctx.canvas.stroke_rect(
                    btn,
                    5.0,
                    1.0,
                    ctx.theme.danger.with_alpha(if hovered { 0.7 } else { 0.4 }),
                );
                let tl = ctx.font.layout_shared("Cancel", 11.5, &single_opts);
                ctx.canvas.draw_text(
                    ctx.font,
                    &tl,
                    btn.min() + (btn.size() - tl.size) * 0.5,
                    11.5,
                    ctx.scale.max(1.0),
                    ctx.theme.danger,
                );
            } else if let Some(btn) = output_btn {
                let hovered = self.hovered_hit == Some(WorkHit::Output(item.id));
                let bg = if hovered {
                    ctx.theme.control()
                } else {
                    ctx.theme.surface
                };
                ctx.canvas.rounded_rect(btn, 5.0, bg);
                ctx.canvas.stroke_rect(btn, 5.0, 1.0, ctx.theme.border);
                let tl = ctx.font.layout_shared("Output", 11.5, &single_opts);
                ctx.canvas.draw_text(
                    ctx.font,
                    &tl,
                    btn.min() + (btn.size() - tl.size) * 0.5,
                    11.5,
                    ctx.scale.max(1.0),
                    ctx.theme.text,
                );
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.items.is_empty() {
            return;
        }
        if let InputEvent::Pointer(p) = &event.event {
            match p.phase {
                Phase::Move => {
                    let hit = self.hit_at(ctx.bounds, &ctx.font, p.position);
                    if hit != self.hovered_hit {
                        self.hovered_hit = hit;
                        ctx.redraw();
                    }
                }
                Phase::Down if p.button == MouseButton::Left => {
                    if let Some(hit) = self.hit_at(ctx.bounds, &ctx.font, p.position) {
                        self.pressed_hit = Some(hit);
                        ctx.capture();
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Up if p.button == MouseButton::Left => {
                    let pressed = self.pressed_hit.take();
                    ctx.release();
                    if let Some(hit) = pressed
                        && self.hit_at(ctx.bounds, &ctx.font, p.position) == Some(hit)
                    {
                        match hit {
                            WorkHit::Cancel(id) => {
                                if self.cancel(id) {
                                    self.events.push(WorkCardEvent::Cancel(id));
                                    ctx.emit(Action::Custom(format!("work:cancel:{id}")));
                                }
                            }
                            WorkHit::Output(id) => {
                                self.events.push(WorkCardEvent::Output(id));
                                ctx.emit(Action::Custom(format!("work:output:{id}")));
                            }
                            WorkHit::Dismiss(id) => {
                                self.dismiss(id);
                                self.events.push(WorkCardEvent::Dismiss(id));
                                ctx.emit(Action::Custom(format!("work:dismiss:{id}")));
                            }
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Cancel => {
                    self.pressed_hit = None;
                    ctx.release();
                }
                _ => {}
            }
        }
    }
}
