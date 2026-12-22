//! One floating window for every dialog of an application, and the stack that orders them.
//!
//! [`FloatingWindow`] owns the whole frame: the scrim, a 44 px raised header with its icon, title and close
//! button, the body slot (its children in the [`Ui`]), an optional 52 px footer with right-aligned buttons, the
//! enter and leave motion, the focus trap (with [`Ui::set_modal`]), `Escape` and the click-outside rule. A host
//! gives it a title and contents and opens it through a [`WindowStack`], which owns the z order.
//!
//! The node covers the whole viewport and places the card in its middle, so the scrim is never clipped and a
//! press outside the card reaches the window that decides what it means.
//!
//! ```no_run
//! # use horizon_ui::{FloatingWindow, WindowSize, WindowStack, Ui, controls::Button};
//! # let mut ui = Ui::new();
//! let mut windows = WindowStack::new();
//! let window = ui.add(FloatingWindow::new("Publish Game").with_size(WindowSize::Medium));
//! ui.add_child(window, Button::new("Body"));
//! windows.open(&mut ui, window);
//! // each frame, after `ui.update(..)`:
//! windows.update(&mut ui);
//! ```

use std::cell::{Cell, RefCell};

use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::controls::ButtonVariant;
use crate::theme::{Elevation, Theme, paint_elevation};
use crate::widget::{Appearance, Cursor, EventCtx, Paint, Presentation, Widget};
use crate::{Action, Ui, WidgetId};

/// The height of the header.
pub const WINDOW_HEADER_H: f32 = 44.0;
/// The height of the footer of a window that has footer buttons.
pub const WINDOW_FOOTER_H: f32 = 52.0;
/// The radius of a window.
pub const WINDOW_RADIUS: f32 = 14.0;
/// The most of the viewport's height a window takes.
pub const WINDOW_MAX_HEIGHT_SHARE: f32 = 0.8;
/// How long a window takes to arrive and to leave, in seconds.
pub const WINDOW_ENTER_TIME: f32 = 0.2;
pub const WINDOW_EXIT_TIME: f32 = 0.14;
/// What a window emits (as [`Action::Custom`]) when it starts to close.
pub const WINDOW_CLOSING: &str = "floating.closing";
/// What a window with [`FloatingWindow::with_confirm_close`] emits instead of closing.
pub const WINDOW_CLOSE_REQUESTED: &str = "floating.close_requested";

const MARGIN: f32 = 16.0;
const CLOSE_SIDE: f32 = 28.0;
const ACTION_GAP: f32 = 8.0;
const BUTTON_H: f32 = 32.0;
const ENTER_SCALE: f32 = 0.97;
const RISE: f32 = 6.0;
/// The share of the motion in which the surface becomes opaque; the contents fade in after it, so text is
/// never drawn over a see-through surface with other text behind it.
const SURFACE_SHARE: f32 = 0.4;
const TITLE_PX: f32 = 15.0;
const SUBTITLE_PX: f32 = 11.5;
const BUTTON_PX: f32 = 13.0;

/// The three widths a window comes in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowSize {
    /// 600 px.
    Small,
    /// 800 px.
    #[default]
    Medium,
    /// 960 px.
    Large,
}

impl WindowSize {
    #[must_use]
    pub const fn width(self) -> f32 {
        match self {
            Self::Small => 600.0,
            Self::Medium => 800.0,
            Self::Large => 960.0,
        }
    }
}

/// A button of the footer. The window emits [`Action::Command`] with `command` when it is pressed.
#[derive(Clone, Debug)]
pub struct FooterButton {
    pub label: String,
    pub variant: ButtonVariant,
    pub command: u64,
    pub enabled: bool,
}

/// How near an edge of the card a press resizes it.
const RESIZE_REACH: f32 = 6.0;

/// A drag of the card: the edges it moves (none moves the whole card), where the pointer started and
/// the card as it was then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    left: bool,
    top: bool,
    right: bool,
    bottom: bool,
    from: Vec2,
    card: Rect,
}

impl Drag {
    fn moves(&self) -> bool {
        !(self.left || self.top || self.right || self.bottom)
    }

    fn cursor(&self) -> Option<Cursor> {
        match (self.left || self.right, self.top || self.bottom) {
            (true, false) => Some(Cursor::ResizeHorizontal),
            (false, true) => Some(Cursor::ResizeVertical),
            (true, true) if self.left == self.top => Some(Cursor::ResizeNwSe),
            (true, true) => Some(Cursor::ResizeNeSw),
            (false, false) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Close,
    Footer(usize),
}

/// A modal floating window, see the [module documentation](self).
#[derive(Debug)]
pub struct FloatingWindow {
    title: String,
    subtitle: String,
    icon: String,
    size: WindowSize,
    height: Option<f32>,
    /// The height is that of a fixed layout, so it may take more than the usual share.
    fixed_layout: bool,
    body_padding: f32,
    footer: Vec<FooterButton>,
    closable: bool,
    dismiss_outside: bool,
    modified: bool,
    confirm_close: bool,
    open: bool,
    /// 0 is gone, 1 is fully there.
    progress: f32,
    close_requested: bool,
    hover: Option<Part>,
    pressed: Option<Part>,
    /// The footer button the arrow keys are on.
    selected: Option<usize>,
    content_height: Cell<f32>,
    /// The room the whole window has: the screen, for a window that fills it.
    available: Cell<Vec2>,
    /// The insets last given out, which [`Widget::measure`]'s room is short of the whole by.
    given: Cell<Insets>,
    footer_widths: RefCell<Vec<f32>>,
    /// The smallest a resizable card gets. `None` is a card that stays where and as it is.
    min_size: Option<Vec2>,
    /// The card the reader dragged out, instead of the fitted one.
    placed: Option<Rect>,
    drag: Option<Drag>,
}

impl FloatingWindow {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: String::new(),
            icon: String::new(),
            size: WindowSize::Medium,
            height: None,
            fixed_layout: false,
            body_padding: 16.0,
            footer: Vec::new(),
            closable: true,
            dismiss_outside: true,
            modified: false,
            confirm_close: false,
            open: true,
            progress: 0.0,
            close_requested: false,
            hover: None,
            pressed: None,
            selected: None,
            content_height: Cell::new(f32::INFINITY),
            available: Cell::new(Vec2::ZERO),
            given: Cell::new(Insets::default()),
            footer_widths: RefCell::new(Vec::new()),
            min_size: None,
            placed: None,
            drag: None,
        }
    }

    /// The card can be moved by its header and resized by its edges, down to `min`.
    #[must_use]
    pub fn with_resizable(mut self, min: Vec2) -> Self {
        self.min_size = Some(min);
        self
    }

    #[must_use]
    pub fn with_size(mut self, size: WindowSize) -> Self {
        self.size = size;
        self
    }

    /// A card of this height instead of one fitted to the contents, still within 80 % of the viewport.
    #[must_use]
    pub fn with_height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// A card of this height for contents laid out at fixed places, which would be cut off by the
    /// usual 80 %: it only stays inside the viewport.
    #[must_use]
    pub fn with_fixed_height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self.fixed_layout = true;
        self
    }

    /// The room round the body, 16 px unless told. Lists that reach the edges use 0.
    #[must_use]
    pub fn with_body_padding(mut self, padding: f32) -> Self {
        self.body_padding = padding.max(0.0);
        self
    }

    /// A Codicon in front of the title, by name.
    #[must_use]
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = icon.into();
        self
    }

    #[must_use]
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Adds a footer button after those there are. Add Cancel first and the primary button last.
    #[must_use]
    pub fn with_footer_button(
        mut self,
        label: impl Into<String>,
        variant: ButtonVariant,
        command: u64,
    ) -> Self {
        self.footer.push(FooterButton {
            label: label.into(),
            variant,
            command,
            enabled: true,
        });
        self
    }

    /// Whether there is a close button and `Escape` closes.
    #[must_use]
    pub fn with_closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    /// Whether a press on the scrim closes (it does, unless told or the window is [modified](Self::set_modified)).
    #[must_use]
    pub fn with_dismiss_outside(mut self, dismiss: bool) -> Self {
        self.dismiss_outside = dismiss;
        self
    }

    /// Ask the host instead of closing: the window emits [`WINDOW_CLOSE_REQUESTED`] and stays.
    #[must_use]
    pub fn with_confirm_close(mut self, confirm: bool) -> Self {
        self.confirm_close = confirm;
        self
    }

    /// A form with changes stays when the scrim is pressed.
    pub fn set_modified(&mut self, modified: bool) {
        self.modified = modified;
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    pub fn set_subtitle(&mut self, subtitle: impl Into<String>) {
        self.subtitle = subtitle.into();
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_footer_enabled(&mut self, command: u64, enabled: bool) {
        if let Some(button) = self.footer.iter_mut().find(|b| b.command == command) {
            button.enabled = enabled;
        }
    }

    /// Where a [resizable](Self::with_resizable) card is, in place of the fitted one: a host restores
    /// what the reader left, or starts a large window with its share of the screen.
    pub fn place(&mut self, card: Rect) {
        self.placed = Some(card);
    }

    /// Start to arrive, from wherever a leave had got to.
    pub fn open(&mut self) {
        self.open = true;
        self.close_requested = false;
    }

    /// Start to leave.
    pub fn close(&mut self) {
        self.open = false;
        self.drag = None;
        self.hover = None;
        self.pressed = None;
        self.selected = None;
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Closed and done leaving.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        !self.open && self.progress <= 0.0
    }

    /// How far in it is, 0 to 1.
    #[must_use]
    pub fn presence(&self) -> f32 {
        self.progress
    }

    /// The window was asked to close while it confirms closing. Taken once.
    pub fn take_close_requested(&mut self) -> bool {
        std::mem::take(&mut self.close_requested)
    }

    /// The card within `bounds`, the node's bounds (the viewport).
    #[must_use]
    pub fn card(&self, bounds: Rect) -> Rect {
        if let (Some(placed), Some(min)) = (self.placed, self.min_size) {
            // A smaller viewport than the card was placed in still shows its header.
            let width = placed
                .width
                .max(min.x)
                .min(bounds.width - MARGIN * 2.0)
                .max(0.0);
            let height = placed
                .height
                .max(min.y)
                .min(bounds.height - MARGIN * 2.0)
                .max(0.0);
            let right = (bounds.right() - MARGIN - width).max(bounds.x + MARGIN);
            let bottom = (bounds.bottom() - MARGIN - height).max(bounds.y + MARGIN);
            return Rect::new(
                placed.x.clamp(bounds.x + MARGIN, right).round(),
                placed.y.clamp(bounds.y + MARGIN, bottom).round(),
                width,
                height,
            );
        }
        let width = self.size.width().min(bounds.width - MARGIN * 2.0).max(0.0);
        let most = (bounds.height * WINDOW_MAX_HEIGHT_SHARE).floor().max(0.0);
        let content = self.content_height.get();
        let natural = match self.height {
            Some(height) => height,
            // A body that measures nothing (one that only grows) gets all there is.
            None if content.is_finite() && content >= 1.0 => {
                content + WINDOW_HEADER_H + self.footer_height() + self.body_padding * 2.0
            }
            None => most,
        };
        let most = if self.fixed_layout {
            (bounds.height - MARGIN * 2.0).max(0.0)
        } else {
            most
        };
        let height = natural.min(most).ceil();
        Rect::new(
            (bounds.x + (bounds.width - width) * 0.5).round(),
            (bounds.y + (bounds.height - height) * 0.5).round(),
            width,
            height,
        )
    }

    fn footer_height(&self) -> f32 {
        if self.footer.is_empty() {
            0.0
        } else {
            WINDOW_FOOTER_H
        }
    }

    fn close_rect(card: Rect) -> Rect {
        Rect::new(
            card.right() - 8.0 - CLOSE_SIDE,
            card.y + (WINDOW_HEADER_H - CLOSE_SIDE) * 0.5,
            CLOSE_SIDE,
            CLOSE_SIDE,
        )
    }

    /// The footer button at `index`, right aligned with the last one at the right edge.
    #[must_use]
    pub fn footer_button_rect(&self, bounds: Rect, index: usize) -> Option<Rect> {
        let card = self.card(bounds);
        let widths = self.footer_widths.borrow();
        let width = *widths.get(index)?;
        let after: f32 = widths.iter().skip(index + 1).map(|w| w + ACTION_GAP).sum();
        Some(Rect::new(
            card.right() - MARGIN - after - width,
            card.bottom() - WINDOW_FOOTER_H + (WINDOW_FOOTER_H - BUTTON_H) * 0.5,
            width,
            BUTTON_H,
        ))
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<Part> {
        if self.closable && Self::close_rect(self.card(bounds)).contains(point) {
            return Some(Part::Close);
        }
        (0..self.footer.len())
            .find(|&i| {
                self.footer[i].enabled
                    && self
                        .footer_button_rect(bounds, i)
                        .is_some_and(|r| r.contains(point))
            })
            .map(Part::Footer)
    }

    /// What a press at `point` would drag, when the card can be dragged.
    fn drag_at(&self, bounds: Rect, point: Vec2) -> Option<Drag> {
        self.min_size?;
        let card = self.card(bounds);
        if !card.expand(RESIZE_REACH).contains(point) || self.part_at(bounds, point).is_some() {
            return None;
        }
        let drag = Drag {
            left: point.x < card.x + RESIZE_REACH,
            top: point.y < card.y + RESIZE_REACH,
            right: point.x > card.right() - RESIZE_REACH,
            bottom: point.y > card.bottom() - RESIZE_REACH,
            from: point,
            card,
        };
        (!drag.moves() || point.y < card.y + WINDOW_HEADER_H).then_some(drag)
    }

    fn drag_to(&mut self, bounds: Rect, point: Vec2) {
        let (Some(drag), Some(min)) = (self.drag, self.min_size) else {
            return;
        };
        let by = point - drag.from;
        let mut card = drag.card;
        if drag.moves() {
            card.x += by.x;
            card.y += by.y;
        }
        // The edge opposite the dragged one stays put, also at the smallest size.
        if drag.left {
            card.width = (drag.card.width - by.x).max(min.x);
            card.x = drag.card.right() - card.width;
        } else if drag.right {
            card.width = (drag.card.width + by.x).max(min.x);
        }
        if drag.top {
            card.height = (drag.card.height - by.y).max(min.y);
            card.y = drag.card.bottom() - card.height;
        } else if drag.bottom {
            card.height = (drag.card.height + by.y).max(min.y);
        }
        self.placed = Some(card);
        self.placed = Some(self.card(bounds));
    }

    fn request_close(&mut self, ctx: &mut EventCtx) {
        if !self.open {
            return;
        }
        if self.confirm_close {
            self.close_requested = true;
            ctx.emit(Action::Custom(WINDOW_CLOSE_REQUESTED.into()));
        } else {
            self.close();
            ctx.emit(Action::Custom(WINDOW_CLOSING.into()));
        }
        ctx.redraw();
    }

    fn activate(&mut self, ctx: &mut EventCtx, index: usize) {
        if let Some(button) = self.footer.get(index).filter(|b| b.enabled) {
            ctx.emit(Action::Command(button.command));
        }
    }

    /// What `Enter` presses: the button the arrows are on, else the primary one.
    fn default_button(&self) -> Option<usize> {
        self.selected.or_else(|| {
            self.footer
                .iter()
                .rposition(|b| b.variant == ButtonVariant::Primary && b.enabled)
        })
    }

    fn eased(&self) -> f32 {
        let left = 1.0 - self.progress;
        1.0 - left * left * left
    }

    fn surface_alpha(&self) -> f32 {
        (self.progress / SURFACE_SHARE).clamp(0.0, 1.0)
    }

    fn content_alpha(&self) -> f32 {
        ((self.progress - SURFACE_SHARE) / (1.0 - SURFACE_SHARE)).clamp(0.0, 1.0)
    }

    fn paint_footer(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, bounds: Rect) {
        let card = self.card(bounds);
        let semi = font.semibold();
        canvas.fill_rect(
            Rect::new(card.x, card.bottom() - WINDOW_FOOTER_H, card.width, 1.0),
            theme.hairline(),
        );
        for (index, button) in self.footer.iter().enumerate() {
            let Some(rect) = self.footer_button_rect(bounds, index) else {
                continue;
            };
            let part = Some(Part::Footer(index));
            let lit = button.enabled && (self.hover == part || self.pressed == part);
            let (mut fill, mut ink) = match button.variant {
                ButtonVariant::Primary => (theme.accent, theme.on_accent_for()),
                ButtonVariant::Danger => (theme.danger, Color::WHITE),
                ButtonVariant::Secondary => (theme.raised(), theme.text),
                ButtonVariant::Ghost | ButtonVariant::Icon => (Color::TRANSPARENT, theme.text),
            };
            if lit {
                fill = if fill.a <= 0.0 {
                    theme.hover
                } else {
                    mix(fill, Color::WHITE, 0.1)
                };
            }
            if !button.enabled {
                fill = fill.with_alpha(fill.a * 0.45);
                ink = ink.with_alpha(ink.a * 0.55);
            }
            if fill.a > 0.0 {
                canvas.rounded_rect(rect, 6.0, fill);
            }
            let width = semi.measure(&button.label, BUTTON_PX).x;
            canvas.text(
                &semi,
                &button.label,
                Vec2::new(
                    (rect.center().x - width * 0.5).round(),
                    (rect.center().y - semi.line_height(BUTTON_PX) * 0.5).round(),
                ),
                BUTTON_PX,
                ink,
            );
            // The arrows move the choice, so it shows whenever they have been used.
            if self.selected == Some(index) {
                canvas.stroke_rect(rect.expand(2.0), 8.0, 2.0, theme.accent);
            }
        }
    }
}

fn mix(from: Color, to: Color, amount: f32) -> Color {
    Color::rgba(
        from.r + (to.r - from.r) * amount,
        from.g + (to.g - from.g) * amount,
        from.b + (to.b - from.b) * amount,
        from.a,
    )
}

impl Widget for FloatingWindow {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        // What is offered here is the room inside the insets; the card is placed in all of it.
        let available = available + self.given.get().size();
        self.available.set(available);
        let semi = font.semibold();
        let mut widths = self.footer_widths.borrow_mut();
        widths.clear();
        widths.extend(self.footer.iter().map(|b| {
            (semi.measure(&b.label, BUTTON_PX).x + 28.0)
                .max(80.0)
                .ceil()
        }));
        available
    }

    fn child_insets(&self) -> Insets {
        let available = self.available.get();
        if available.x <= 0.0 || available.y <= 0.0 {
            return Insets::default();
        }
        let bounds = Rect::new(0.0, 0.0, available.x, available.y);
        let card = self.card(bounds);
        let pad = self.body_padding;
        let insets = Insets::new(
            card.x + pad,
            card.y + WINDOW_HEADER_H + pad,
            bounds.width - card.right() + pad,
            bounds.height - card.bottom() + self.footer_height() + pad,
        );
        self.given.set(insets);
        insets
    }

    fn begin_content_fit(&self) {
        self.content_height.set(f32::INFINITY);
    }

    fn end_content_fit(&self, height: f32) {
        self.content_height.set(height);
    }

    fn clips_children(&self) -> bool {
        true
    }

    fn presentation(&self, bounds: Rect) -> Option<Presentation> {
        let t = self.eased();
        Some(Presentation {
            pivot: self.card(bounds).center(),
            scale: ENTER_SCALE + (1.0 - ENTER_SCALE) * t,
            offset: Vec2::new(0.0, RISE * (1.0 - t)),
            children_opacity: self.content_alpha(),
        })
    }

    fn backdrop_scrim(&self, theme: &Theme) -> Option<Color> {
        let scrim = theme.scrim();
        let alpha = scrim.a * self.eased();
        (alpha > 0.001).then(|| scrim.with_alpha(alpha))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.progress <= 0.0 {
            return;
        }
        let card = self.card(ctx.bounds);
        let surface = self.surface_alpha();
        let content = self.content_alpha();
        let theme = ctx.theme;
        let header = Rect::new(card.x, card.y, card.width, WINDOW_HEADER_H);
        ctx.canvas.with_opacity(surface, |canvas| {
            paint_elevation(
                canvas,
                card,
                WINDOW_RADIUS,
                theme.floating(),
                Elevation::E4,
                theme,
            );
            // The raised header keeps the card's rounded top corners.
            canvas.clipped(header, |canvas| {
                canvas.rounded_rect(card, WINDOW_RADIUS, theme.raised());
            });
            canvas.fill_rect(
                Rect::new(card.x, header.bottom() - 1.0, card.width, 1.0),
                theme.hairline(),
            );
        });
        if content <= 0.0 {
            return;
        }
        let mut x = card.x + MARGIN;
        let title_right = if self.closable {
            Self::close_rect(card).x - 8.0
        } else {
            card.right() - MARGIN
        };
        let scale = ctx.scale;
        let semi = ctx.font.semibold();
        let font = ctx.font;
        ctx.canvas.with_opacity(content, |canvas| {
            if let Some(glyph) = crate::display::codicon_char(&self.icon) {
                let icon = Rect::new(x.round(), (header.center().y - 8.0).round(), 16.0, 16.0);
                crate::display::draw_codicon(canvas, glyph, icon, theme.text_dim(), scale);
                x += 24.0;
            }
            let room = (title_right - x).max(0.0);
            canvas.clipped(Rect::new(x, header.y, room, header.height), |canvas| {
                canvas.text(
                    &semi,
                    &self.title,
                    Vec2::new(
                        x,
                        (header.center().y - semi.line_height(TITLE_PX) * 0.5).round(),
                    ),
                    TITLE_PX,
                    theme.text,
                );
                if !self.subtitle.is_empty() {
                    let after = semi.measure(&self.title, TITLE_PX).x + 8.0;
                    canvas.text(
                        font,
                        &self.subtitle,
                        Vec2::new(
                            x + after,
                            (header.center().y - font.line_height(SUBTITLE_PX) * 0.5).round(),
                        ),
                        SUBTITLE_PX,
                        theme.readable_muted(),
                    );
                }
            });
            if self.closable {
                let close = Self::close_rect(card);
                let lit = self.hover == Some(Part::Close);
                if lit {
                    canvas.rounded_rect(close, 6.0, theme.danger_hover());
                }
                if let Some(glyph) = crate::display::codicon_char("close") {
                    let icon = Rect::new(
                        (close.center().x - 8.0).round(),
                        (close.center().y - 8.0).round(),
                        16.0,
                        16.0,
                    );
                    let ink = if lit { Color::WHITE } else { theme.text_dim() };
                    crate::display::draw_codicon(canvas, glyph, icon, ink, scale);
                }
            }
        });
        if !self.footer.is_empty() {
            let bounds = ctx.bounds;
            ctx.canvas.with_opacity(content, |canvas| {
                self.paint_footer(canvas, font, theme, bounds);
            });
        }
        if ctx.focus_visible() && self.selected.is_none() {
            ctx.canvas
                .stroke_rect(card, WINDOW_RADIUS, 2.0, theme.accent.with_alpha(0.6));
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(drag) = self.drag {
            return drag.cursor();
        }
        if let Some(drag) = self.drag_at(bounds, point).filter(|drag| !drag.moves()) {
            return drag.cursor();
        }
        self.part_at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        (self.part_at(bounds, point) == Some(Part::Close)).then(|| "Close (Esc)".to_owned())
    }

    fn focusable(&self) -> bool {
        self.open
    }

    fn subtree_interactive(&self) -> bool {
        self.open
    }

    fn hit_test_visible(&self) -> bool {
        self.open || self.progress > 0.0
    }

    fn shields_pointer(&self, _modal: bool) -> bool {
        !self.open && self.progress > 0.0
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let target = if self.open { 1.0 } else { 0.0 };
        if self.progress == target {
            return;
        }
        let speed = Appearance::motion_speed();
        if speed <= 0.0 {
            self.progress = target;
        } else {
            // A long first frame (the contents being built) does not skip the motion.
            let dt = dt.clamp(0.0, 1.0 / 30.0) * speed;
            self.progress = if self.open {
                (self.progress + dt / WINDOW_ENTER_TIME).min(1.0)
            } else {
                (self.progress - dt / WINDOW_EXIT_TIME).max(0.0)
            };
            if self.progress != target {
                ctx.request_smooth();
            }
        }
        ctx.redraw();
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) => {
                let part = self.part_at(ctx.bounds, p.position);
                match p.phase {
                    Phase::Move => {
                        if self.drag.is_some() {
                            self.drag_to(ctx.bounds, p.position);
                            ctx.relayout();
                            ctx.redraw();
                        }
                        if self.hover != part {
                            self.hover = part;
                            ctx.redraw();
                        }
                    }
                    Phase::Down if p.button == MouseButton::Left => {
                        self.pressed = part;
                        self.drag = self.drag_at(ctx.bounds, p.position);
                        if self.drag.is_some() {
                            ctx.capture();
                        }
                        if part.is_none()
                            && self.drag.is_none()
                            && !self.card(ctx.bounds).contains(p.position)
                            && self.dismiss_outside
                            && !self.modified
                            && self.closable
                        {
                            self.request_close(ctx);
                        }
                        ctx.redraw();
                    }
                    Phase::Up if p.button == MouseButton::Left => {
                        if self.drag.take().is_some() {
                            ctx.release();
                        }
                        if self.pressed.take().filter(|p| Some(*p) == part).is_some() {
                            match part {
                                Some(Part::Close) => self.request_close(ctx),
                                Some(Part::Footer(index)) => self.activate(ctx, index),
                                None => {}
                            }
                        }
                        ctx.redraw();
                    }
                    Phase::Cancel => {
                        self.pressed = None;
                        self.drag = None;
                    }
                    _ => {}
                }
                ctx.consume();
            }
            InputEvent::MouseMotion(point) => {
                let part = self.part_at(ctx.bounds, *point);
                if self.hover != part {
                    self.hover = part;
                    ctx.redraw();
                }
            }
            InputEvent::Scroll(_) => ctx.consume(),
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                Key::Escape if self.closable => {
                    self.request_close(ctx);
                    ctx.consume();
                }
                Key::Enter | Key::KeypadEnter => {
                    if let Some(index) = self.default_button() {
                        self.activate(ctx, index);
                        ctx.consume();
                    }
                }
                Key::Left | Key::Right if !self.footer.is_empty() && ctx.focused => {
                    let count = self.footer.len();
                    let step = if *key == Key::Left { count - 1 } else { 1 };
                    let from = self.selected.or_else(|| self.default_button());
                    self.selected = Some(from.map_or(count - 1, |at| (at + step) % count));
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// The z of the bottom window of a [`WindowStack`], above any bar or panel of an application.
pub const WINDOW_STACK_Z: i32 = 10_000;

/// The open [`FloatingWindow`]s of a [`Ui`] in order, the last on top. No window sets its own z.
#[derive(Debug, Default)]
pub struct WindowStack {
    open: Vec<WidgetId>,
}

impl WindowStack {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Show the window on top of the others, or raise it, and trap the keyboard in it.
    pub fn open(&mut self, ui: &mut Ui, id: WidgetId) {
        if ui.get::<FloatingWindow>(id).is_none() {
            return;
        }
        self.open.retain(|&other| other != id);
        self.open.push(id);
        self.restack(ui);
        ui.set_visible(id, true);
        if let Some(window) = ui.get_mut::<FloatingWindow>(id) {
            window.open();
        }
        ui.set_modal(id, true);
    }

    /// Start the window's leave. [`update`](Self::update) hides it when that is done.
    pub fn close(&mut self, ui: &mut Ui, id: WidgetId) -> bool {
        match ui.get_mut::<FloatingWindow>(id) {
            Some(window) if window.is_open() => {
                window.close();
                true
            }
            _ => false,
        }
    }

    /// Close the front window that is still open. Says whether there was one.
    pub fn close_top(&mut self, ui: &mut Ui) -> bool {
        match self.top(ui) {
            Some(id) => self.close(ui, id),
            None => false,
        }
    }

    /// The front window that is still open.
    #[must_use]
    pub fn top(&self, ui: &Ui) -> Option<WidgetId> {
        self.open.iter().rev().copied().find(|&id| {
            ui.get::<FloatingWindow>(id)
                .is_some_and(FloatingWindow::is_open)
        })
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// The windows on screen, back to front, those still leaving included.
    #[must_use]
    pub fn windows(&self) -> &[WidgetId] {
        &self.open
    }

    /// Hide the windows that have finished leaving. Call it once a frame after [`Ui::update`]; it costs one
    /// look at each open window.
    pub fn update(&mut self, ui: &mut Ui) {
        let mut index = 0;
        while index < self.open.len() {
            let id = self.open[index];
            let gone = ui.get::<FloatingWindow>(id).map(FloatingWindow::is_gone);
            match gone {
                Some(false) => index += 1,
                Some(true) => {
                    self.open.remove(index);
                    ui.set_modal(id, false);
                    ui.set_visible(id, false);
                }
                None => {
                    self.open.remove(index);
                }
            }
        }
    }

    fn restack(&self, ui: &mut Ui) {
        for (index, &id) in self.open.iter().enumerate() {
            ui.set_z(id, WINDOW_STACK_Z + index as i32);
        }
    }
}
