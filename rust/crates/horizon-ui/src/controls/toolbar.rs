//! A row of buttons in one widget.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::look::{Face, Icon, State, Variant, height, parts, space};
use crate::theme::Elevation;
use crate::{Action, EventCtx, Paint, Widget};

/// One button of a [`Toolbar`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tool {
    /// What [`Action::Custom`] says when it is pressed.
    pub id: String,
    pub text: String,
    pub icon: Option<Icon>,
    /// What it does, for the tooltip.
    pub tip: String,
    /// Switched on, or the chosen one of several.
    pub is_chosen: bool,
    pub is_off: bool,
    /// It stands a little apart from the one before it.
    pub begins_group: bool,
}

impl Tool {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: Option<Icon>) -> Self {
        self.icon = icon;
        self
    }

    #[must_use]
    pub fn with_tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }

    /// Begins a group of buttons, apart from the ones before it.
    #[must_use]
    pub const fn apart(mut self) -> Self {
        self.begins_group = true;
        self
    }

    fn face(&self) -> Face<'_> {
        let face = Face::text(&self.text);
        match self.icon {
            Some(icon) => face.with_icon(icon),
            None => face,
        }
    }
}

/// A row of buttons that goes on in a second one where there is no room, on a plate over a picture, a page or a scene, or
/// without a ground of its own in a bar.
///
/// [`Action::Custom`] has the id of the one that was pressed. The arrow keys go from one to the next, Enter and the space bar
/// press it.
#[derive(Clone, Debug, Default)]
pub struct Toolbar {
    tools: Vec<Tool>,
    /// Whether it lies on a plate over something else.
    pub floats: bool,
    at: usize,
    under: Option<usize>,
    held: Option<usize>,
}

impl Toolbar {
    pub fn new(tools: Vec<Tool>) -> Self {
        Self {
            tools,
            ..Self::default()
        }
    }

    /// On a plate, for a bar over something else.
    #[must_use]
    pub const fn floating(mut self) -> Self {
        self.floats = true;
        self
    }

    pub fn tools(&self) -> &[Tool] {
        &self.tools
    }

    pub fn set_tools(&mut self, tools: Vec<Tool>) {
        self.tools = tools;
        self.under = None;
        self.held = None;
        self.at = self.at.min(self.tools.len().saturating_sub(1));
    }

    fn room(&self) -> f32 {
        if self.floats { space::TIGHT } else { 0.0 }
    }

    /// The place of every button from the corner of the bar, and how large the bar is in `width`.
    fn places(&self, font: &Font, width: f32) -> (Vec<Rect>, Vec2) {
        let room = self.room();
        let mut places = Vec::with_capacity(self.tools.len());
        let (mut x, mut y, mut widest) = (room, room, 0.0_f32);
        for tool in &self.tools {
            let wide = parts::button_width(font, tool.face(), Variant::Ghost);
            let gap = match (x > room, tool.begins_group) {
                (false, _) => 0.0,
                (true, false) => space::HAIR,
                (true, true) => space::GAP,
            };
            if x > room && x + gap + wide + room > width {
                (x, y) = (room, y + height::BUTTON + space::HAIR);
            } else {
                x += gap;
            }
            places.push(Rect::new(x, y, wide, height::BUTTON));
            x += wide;
            widest = widest.max(x);
        }
        (places, Vec2::new(widest + room, y + height::BUTTON + room))
    }

    fn tool_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<usize> {
        let (places, _) = self.places(font, bounds.width);
        places
            .iter()
            .position(|place| place.translate(bounds.min()).contains(point))
    }

    fn press(&self, ctx: &mut EventCtx, index: usize) {
        if let Some(tool) = self.tools.get(index).filter(|tool| !tool.is_off) {
            ctx.emit(Action::Custom(tool.id.clone()));
        }
    }

    /// The next button that can be pressed, `by` places on.
    fn go_on(&mut self, by: isize) {
        let mut at = self.at;
        while let Some(next) = at
            .checked_add_signed(by)
            .filter(|next| *next < self.tools.len())
        {
            at = next;
            if !self.tools[at].is_off {
                self.at = at;
                return;
            }
        }
    }
}

impl Widget for Toolbar {
    fn visual_outset(&self) -> f32 {
        if self.floats {
            Elevation::E2.outset()
        } else {
            0.0
        }
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.places(font, available.x).1
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.floats {
            parts::plate(ctx.canvas, ctx.theme, ctx.bounds);
        }
        let (places, _) = self.places(ctx.font, ctx.bounds.width);
        for (index, (tool, place)) in self.tools.iter().zip(places).enumerate() {
            let place = place.translate(ctx.bounds.min());
            let state = if tool.is_off || !ctx.enabled {
                State::Off
            } else if self.held == Some(index) && self.under == Some(index) {
                State::Pressed
            } else {
                State::over(self.under == Some(index) && ctx.hovered)
            };
            let variant = if tool.is_chosen {
                Variant::Chosen
            } else {
                Variant::Ghost
            };
            parts::button(
                ctx.canvas,
                ctx.font,
                ctx.theme,
                place,
                tool.face(),
                variant,
                state,
            );
            if ctx.focus_visible() && index == self.at {
                parts::ring(ctx.canvas, ctx.theme, place, 0.0);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let under = self.tool_at(ctx.bounds, &ctx.font, pointer.position);
                if under != self.under {
                    self.under = under;
                    ctx.redraw();
                }
                match pointer.phase {
                    Phase::Down if pointer.button == MouseButton::Left && under.is_some() => {
                        self.held = under;
                        ctx.capture();
                    }
                    Phase::Up | Phase::Cancel if self.held.is_some() => {
                        let held = self.held.take();
                        ctx.release();
                        if pointer.phase == Phase::Up
                            && under == held
                            && let Some(index) = held
                        {
                            self.at = index;
                            self.press(ctx, index);
                        }
                    }
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                match key {
                    Key::Left => self.go_on(-1),
                    Key::Right => self.go_on(1),
                    Key::Enter | Key::KeypadEnter | Key::Space => self.press(ctx, self.at),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.tools.iter().any(|tool| !tool.is_off)
    }

    /// A press on a tool leaves the keyboard with what the tool is for.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, _point: Vec2) -> Option<String> {
        let _ = bounds;
        let tool = self.tools.get(self.under?)?;
        (!tool.tip.is_empty()).then(|| tool.tip.clone())
    }
}
