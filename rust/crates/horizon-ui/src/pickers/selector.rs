use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

use crate::theme::{InkRole, SurfaceRole, Tokens};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

const DEFAULT_WIDTH: f32 = 220.0;
const MIN_HEIGHT: f32 = 30.0;
const CORNER_RADIUS: f32 = 6.0;
const BASE_FONT_PX: f32 = 14.0;
const H_PADDING: f32 = 10.0;

/// Cycles through a finite list of named options with left/right arrows.
///
/// Clicking or tapping the left half steps backward, the right half steps forward.
/// Supports keyboard navigation (`Left`/`Right`/`Up`/`Down`/`Home`/`End`/`Space`),
/// `Enter` to commit (`Action::Submitted`), and `Escape` to revert to the original
/// selection (`Action::Custom("reverted")`).
#[derive(Clone, Debug)]
pub struct Selector {
    options: Vec<String>,
    index: usize,
    original_index: Option<usize>,
    pub text_scale: f32,
    pub wrap: bool,
    pub enabled: bool,
    hover_pos: Option<Vec2>,
    pointer_down_pos: Option<Vec2>,
    swipe: horizon_input::SwipeSteps,
}

impl Default for Selector {
    fn default() -> Self {
        Self::new(Vec::<String>::new())
    }
}

impl Selector {
    pub fn new<I, S>(options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        let original_index = (!options.is_empty()).then_some(0);
        Self {
            options,
            index: 0,
            original_index,
            text_scale: 1.0,
            wrap: true,
            enabled: true,
            hover_pos: None,
            pointer_down_pos: None,
            swipe: horizon_input::SwipeSteps::default(),
        }
    }

    pub fn with_selected(mut self, index: usize) -> Self {
        self.set_index(index);
        self.original_index = (!self.options.is_empty()).then_some(self.index);
        self
    }

    pub fn with_original(mut self, index: usize) -> Self {
        if !self.options.is_empty() {
            self.original_index = Some(index.min(self.options.len() - 1));
        }
        self
    }

    pub fn options(&self) -> &[String] {
        &self.options
    }

    pub fn set_options<I, S>(&mut self, options: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.options = options.into_iter().map(Into::into).collect();
        if self.options.is_empty() {
            self.index = 0;
            self.original_index = None;
        } else {
            let max_idx = self.options.len() - 1;
            self.index = self.index.min(max_idx);
            self.original_index = self.original_index.map(|o| o.min(max_idx));
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn set_index(&mut self, index: usize) {
        if self.options.is_empty() {
            self.index = 0;
        } else {
            self.index = index.min(self.options.len() - 1);
        }
    }

    pub fn original_index(&self) -> Option<usize> {
        self.original_index
    }

    pub fn commit(&mut self) {
        if !self.options.is_empty() {
            self.original_index = Some(self.index);
        }
    }

    pub fn value(&self) -> &str {
        self.options
            .get(self.index)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn set_value(&mut self, value: &str) -> bool {
        if let Some(found) = self.options.iter().position(|o| o == value) {
            self.index = found;
            true
        } else {
            false
        }
    }

    /// Steps backward (`by < 0`) or forward (`by > 0`). Returns `true` if the index changed.
    pub fn step(&mut self, by: i32) -> bool {
        if self.options.len() < 2 || by == 0 || !self.enabled {
            return false;
        }
        let len = self.options.len() as isize;
        let dir = by.signum() as isize;
        let next = if self.wrap {
            ((self.index as isize + dir).rem_euclid(len)) as usize
        } else {
            (self.index as isize + dir).clamp(0, len - 1) as usize
        };
        if next != self.index {
            self.index = next;
            true
        } else {
            false
        }
    }

    /// Reverts to `original_index` if set. Returns `true` if the selection changed.
    pub fn revert(&mut self) -> bool {
        let Some(orig) = self.original_index else {
            return false;
        };
        let clamped = orig.min(self.options.len().saturating_sub(1));
        if clamped != self.index {
            self.index = clamped;
            true
        } else {
            false
        }
    }

    fn font_px(&self) -> f32 {
        let scale = if self.text_scale.is_finite() && self.text_scale > 0.0 {
            self.text_scale
        } else {
            1.0
        };
        (BASE_FONT_PX * scale).clamp(8.0, 48.0)
    }

    /// Shared paint helper so composite pickers (`SkinPicker`, `RenderScalePicker`) can
    /// render child selectors with independent focus/hover states.
    pub(crate) fn paint_in(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        bounds: Rect,
        focused: bool,
        hovered: bool,
        pressed: bool,
        enabled: bool,
    ) {
        if bounds.is_empty() {
            return;
        }
        let active = self.enabled && enabled;
        let tokens = Tokens::new(*theme);
        let surface = if !active {
            tokens.resolve_surface(SurfaceRole::ControlDisabled)
        } else if pressed {
            tokens.resolve_surface(SurfaceRole::ControlPressed)
        } else if hovered || focused {
            tokens.resolve_surface(SurfaceRole::ControlHover)
        } else {
            tokens.resolve_surface(SurfaceRole::Control)
        };

        canvas.rounded_rect(bounds, CORNER_RADIUS, surface.fill);

        if active && hovered {
            if let Some(pos) = self.hover_pos.filter(|p| bounds.contains(*p)) {
                let left_half = pos.x < bounds.center().x;
                let half_rect = if left_half {
                    Rect::new(bounds.x, bounds.y, bounds.width * 0.5, bounds.height)
                } else {
                    Rect::new(
                        bounds.center().x,
                        bounds.y,
                        bounds.width * 0.5,
                        bounds.height,
                    )
                };
                canvas.rounded_rect(half_rect, CORNER_RADIUS, theme.hover.with_alpha(0.18));
            }
        }

        let border = if focused && active {
            theme.accent
        } else {
            surface.border
        };
        canvas.stroke_rect(bounds, CORNER_RADIUS, 1.0, border);
        if focused && active {
            canvas.stroke_rect(
                bounds.expand(2.0),
                CORNER_RADIUS + 2.0,
                1.5,
                theme.accent.with_alpha(0.45),
            );
        }

        let px = self.font_px();
        let line_h = font.line_height(px);
        let text_y = bounds.y + (bounds.height - line_h).max(0.0) * 0.5;
        let ink = if active {
            tokens.resolve_ink(InkRole::Default)
        } else {
            tokens.resolve_ink(InkRole::Muted)
        };
        let arrow_color = if active && self.options.len() > 1 {
            theme.accent
        } else {
            tokens.resolve_ink(InkRole::Muted)
        };

        let content = Rect::new(
            bounds.x + H_PADDING,
            bounds.y,
            (bounds.width - H_PADDING * 2.0).max(0.0),
            bounds.height,
        );
        let left_arrow_w = font.measure("<", px).x;
        let right_arrow_w = font.measure(">", px).x;

        let _ = canvas.text(font, "<", Vec2::new(content.x, text_y), px, arrow_color);
        let _ = canvas.text(
            font,
            ">",
            Vec2::new((content.right() - right_arrow_w).max(content.x), text_y),
            px,
            arrow_color,
        );

        let label_area = Rect::new(
            content.x + left_arrow_w + 6.0,
            bounds.y,
            (content.width - left_arrow_w - right_arrow_w - 12.0).max(0.0),
            bounds.height,
        );
        let label = if self.options.is_empty() {
            "(none)"
        } else {
            self.value()
        };
        let label_color = if self.options.is_empty() {
            tokens.resolve_ink(InkRole::Muted)
        } else {
            ink
        };
        canvas.clipped(label_area, |c| {
            let text_w = font.measure(label, px).x;
            let x = label_area.x + (label_area.width - text_w).max(0.0) * 0.5;
            let _ = c.text(font, label, Vec2::new(x, text_y), px, label_color);
        });
    }

    pub(crate) fn handle_event_in(
        &mut self,
        ctx: &mut EventCtx,
        bounds: Rect,
        event: &Event,
    ) -> SelectorOutcome {
        if !self.enabled || !ctx.enabled {
            return SelectorOutcome::None;
        }
        match &event.event {
            InputEvent::Pointer(p)
                if matches!(
                    p.kind,
                    PointerKind::Mouse | PointerKind::Touch | PointerKind::Pen
                ) =>
            {
                if p.phase == Phase::Move {
                    self.hover_pos = bounds.contains(p.position).then_some(p.position);
                    return SelectorOutcome::None;
                }
                if p.button != MouseButton::Left {
                    return SelectorOutcome::None;
                }
                match p.phase {
                    Phase::Down if bounds.contains(p.position) => {
                        self.pointer_down_pos = Some(p.position);
                        self.hover_pos = Some(p.position);
                        ctx.focus();
                        ctx.capture();
                        ctx.consume();
                    }
                    Phase::Up => {
                        let started_here = self.pointer_down_pos.take().is_some();
                        ctx.release();
                        if started_here && bounds.contains(p.position) {
                            let step_dir = if p.position.x < bounds.center().x {
                                -1
                            } else {
                                1
                            };
                            ctx.consume();
                            if self.step(step_dir) {
                                return SelectorOutcome::Stepped(self.index);
                            }
                        }
                    }
                    Phase::Cancel => {
                        self.pointer_down_pos = None;
                        ctx.release();
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(scroll) if bounds.contains(event.mouse) => {
                let dir = if scroll.unit == horizon_input::ScrollUnit::Pixels {
                    // The wheel's way for up and down, and to the left the one before.
                    let along = if scroll.delta.y != 0.0 { scroll.delta.y } else { -scroll.delta.x };
                    let steps = if scroll.glides() { 0 } else { self.swipe.take(along, horizon_input::NOTCH_POINTS) };
                    -steps.signum()
                } else if scroll.delta.y > 0.0 || scroll.delta.x < 0.0 {
                    -1
                } else if scroll.delta.y < 0.0 || scroll.delta.x > 0.0 {
                    1
                } else {
                    0
                };
                if dir != 0 {
                    ctx.consume();
                    if self.step(dir) {
                        return SelectorOutcome::Stepped(self.index);
                    }
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => match *key {
                // Left and right step it (C# `OnAdjust`); up and down are the navigation's, to leave it for the
                // control above or below, which a selector that took them would trap
                Key::Left => {
                    ctx.consume();
                    if self.step(-1) {
                        return SelectorOutcome::Stepped(self.index);
                    }
                }
                Key::Right | Key::Space => {
                    ctx.consume();
                    if self.step(1) {
                        return SelectorOutcome::Stepped(self.index);
                    }
                }
                Key::Home if !self.options.is_empty() => {
                    ctx.consume();
                    if self.index != 0 {
                        self.index = 0;
                        return SelectorOutcome::Stepped(self.index);
                    }
                }
                Key::End if !self.options.is_empty() => {
                    ctx.consume();
                    let last = self.options.len() - 1;
                    if self.index != last {
                        self.index = last;
                        return SelectorOutcome::Stepped(self.index);
                    }
                }
                Key::Enter => {
                    ctx.consume();
                    self.commit();
                    return SelectorOutcome::Committed;
                }
                Key::Escape => {
                    ctx.consume();
                    if self.revert() {
                        return SelectorOutcome::Reverted;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        SelectorOutcome::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectorOutcome {
    None,
    Stepped(usize),
    Committed,
    Reverted,
}

impl Widget for Selector {
    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        let px = self.font_px();
        let height = (font.line_height(px) + 12.0).max(MIN_HEIGHT);
        Vec2::new(DEFAULT_WIDTH, height)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_in(
            ctx.canvas,
            ctx.font,
            ctx.theme,
            ctx.bounds,
            ctx.focused,
            ctx.hovered,
            ctx.pressed,
            ctx.enabled,
        );
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match self.handle_event_in(ctx, ctx.bounds, event) {
            SelectorOutcome::None => {}
            SelectorOutcome::Stepped(idx) => {
                ctx.emit(Action::Selected(idx));
                ctx.emit(Action::Changed);
            }
            SelectorOutcome::Committed => {
                ctx.emit(Action::Submitted(self.value().to_owned()));
            }
            SelectorOutcome::Reverted => {
                ctx.emit(Action::Changed);
                ctx.emit(Action::Custom("reverted".into()));
            }
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (self.enabled && !self.options.is_empty() && bounds.contains(point))
            .then_some(Cursor::Pointer)
    }
}
