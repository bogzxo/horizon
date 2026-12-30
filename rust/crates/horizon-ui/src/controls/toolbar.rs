//! A row of buttons in one widget.

use std::sync::LazyLock;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{
    Face, Icon, Joins, State, Variant, control, corner, height, line, parts, space, text,
};
use crate::theme::{Elevation, Theme, Tone};
use crate::tip::{self, Said};
use crate::{Action, EventCtx, Paint, Widget};

/// How wide a switch with letters is.
const LETTERS: f32 = 26.0;
static CODE: LazyLock<Font> = LazyLock::new(Font::mono);

/// What a [`Tool`] of a bar is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolShape {
    #[default]
    Button,
    /// Words that only say something, such as a count.
    Words,
    /// One of several names of which one is chosen. Those beside each other lie on one ground.
    Choice,
    /// A switch with two letters in the font of code, such as `.*` for a regular expression.
    Letters,
    /// A switch that slides, behind its words. `is_chosen` says whether it is on.
    Switch,
    /// The value that holds, with an arrow for the list of the others.
    Opens,
    /// A name in the font of code that leads to what it names.
    Link,
    /// The name of one of several pages of a panel, with a line below the one that is shown. It is as high as the bar has room.
    Tab,
}

/// One button of a [`Toolbar`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    /// What [`Action::Custom`] says when it is pressed.
    pub id: String,
    pub text: String,
    /// What its text is the value of, in quiet words before it, such as `Light` before `Noon`.
    pub label: String,
    pub icon: Option<Icon>,
    /// A color before its text, for one that leads to a color.
    pub swatch: Option<Color>,
    /// The keys that do the same, on the button itself.
    pub keys: String,
    /// What it does, for the tooltip.
    pub tip: String,
    /// Why it can't be used now, for the tooltip of one that is off.
    pub why: String,
    /// What it looks like as long as it isn't chosen. Most have no ground until the pointer is there.
    pub variant: Variant,
    /// What its icon says with its color, such as the red of one that ends something.
    pub tone: Tone,
    /// Switched on, or the chosen one of several.
    pub is_chosen: bool,
    pub is_off: bool,
    /// It stands a little apart from the one before it.
    pub begins_group: bool,
    /// It and those after it stand at the right end of the bar, where one row has room for all of them.
    pub is_at_end: bool,
    /// It has an arrow, for one that opens a menu.
    pub opens: bool,
    /// It is one piece with the one before it, such as the arrow with the other ways to do the same.
    pub is_joined: bool,
    /// It is there while the pointer is over the bar, or over the head that the bar is in, and while the keyboard is on it.
    pub is_shy: bool,
    /// What else it says at other times. It is as wide as the longest of them, so that what stands beside it stays.
    pub among: &'static [&'static str],
    pub shape: ToolShape,
}

impl Default for Tool {
    fn default() -> Self {
        Self {
            id: String::new(),
            text: String::new(),
            label: String::new(),
            icon: None,
            swatch: None,
            keys: String::new(),
            tip: String::new(),
            why: String::new(),
            variant: Variant::Ghost,
            tone: Tone::Neutral,
            is_chosen: false,
            is_off: false,
            begins_group: false,
            is_at_end: false,
            opens: false,
            is_joined: false,
            is_shy: false,
            among: &[],
            shape: ToolShape::Button,
        }
    }
}

impl Tool {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            ..Self::default()
        }
    }

    /// An arrow that is one piece with the button before it and opens a menu.
    pub fn arrow(id: impl Into<String>) -> Self {
        Self {
            opens: true,
            is_joined: true,
            ..Self::new(id, "")
        }
    }

    /// Quiet words between the buttons, or in the ink of a [tone](Self::with_tone).
    pub fn words(text: impl Into<String>) -> Self {
        Self {
            shape: ToolShape::Words,
            ..Self::new("", text)
        }
    }

    /// One of several names of which `is_chosen` says whether it is this one.
    pub fn choice(id: impl Into<String>, text: impl Into<String>, is_chosen: bool) -> Self {
        Self {
            shape: ToolShape::Choice,
            is_chosen,
            ..Self::new(id, text)
        }
    }

    /// A switch with letters such as `Aa` beside a field to search in.
    pub fn letters(id: impl Into<String>, letters: impl Into<String>, is_on: bool) -> Self {
        Self {
            shape: ToolShape::Letters,
            is_chosen: is_on,
            ..Self::new(id, letters)
        }
    }

    /// A switch behind its words. Without any its tooltip has to say what it switches.
    pub fn switch(id: impl Into<String>, text: impl Into<String>, is_on: bool) -> Self {
        Self {
            shape: ToolShape::Switch,
            is_chosen: is_on,
            ..Self::new(id, text)
        }
    }

    /// The value that holds, with an arrow for the others.
    pub fn opens(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            shape: ToolShape::Opens,
            opens: true,
            variant: Variant::Secondary,
            ..Self::new(id, text)
        }
    }

    /// A name that leads to what it names.
    pub fn link(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            shape: ToolShape::Link,
            ..Self::new(id, text)
        }
    }

    /// The name of a page of a panel, of which `is_shown` says whether it is this one.
    pub fn tab(id: impl Into<String>, name: impl Into<String>, is_shown: bool) -> Self {
        Self {
            shape: ToolShape::Tab,
            is_chosen: is_shown,
            ..Self::new(id, name)
        }
    }

    #[must_use]
    pub fn with_icon(mut self, icon: Option<Icon>) -> Self {
        self.icon = icon;
        self
    }

    /// Says what its text is the value of.
    #[must_use]
    pub fn labelled(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    #[must_use]
    pub const fn with_swatch(mut self, color: Color) -> Self {
        self.swatch = Some(color);
        self
    }

    #[must_use]
    pub const fn among(mut self, words: &'static [&'static str]) -> Self {
        self.among = words;
        self
    }

    #[must_use]
    pub fn with_tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }

    #[must_use]
    pub fn with_keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }

    #[must_use]
    pub const fn with_variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    #[must_use]
    pub const fn with_tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    #[must_use]
    pub const fn chosen(mut self, is_chosen: bool) -> Self {
        self.is_chosen = is_chosen;
        self
    }

    #[must_use]
    pub const fn off(mut self, is_off: bool) -> Self {
        self.is_off = is_off;
        self
    }

    /// Off with the reason for it, or on as long as there is none.
    #[must_use]
    pub fn off_because(mut self, why: impl Into<String>) -> Self {
        self.why = why.into();
        self.is_off = !self.why.is_empty();
        self
    }

    /// Its tooltip, with the reason why it is off.
    pub(crate) fn says(&self) -> String {
        let why = if self.is_off { &*self.why } else { "" };
        let name = if self.tip.is_empty() && !why.is_empty() { &self.text } else { &self.tip };
        tip::with_why(name, why)
    }

    /// Leaves its place empty until the pointer comes near.
    #[must_use]
    pub const fn shy(mut self) -> Self {
        self.is_shy = true;
        self
    }

    /// Begins a group of buttons, apart from the ones before it.
    #[must_use]
    pub const fn apart(mut self) -> Self {
        self.begins_group = true;
        self
    }

    /// Stands at the right end of the bar with those after it.
    #[must_use]
    pub const fn at_end(mut self) -> Self {
        self.is_at_end = true;
        self
    }

    /// The button as data. One with only an icon is called what its tooltip says.
    pub(crate) fn access_node(&self, place: Rect) -> AccessNode {
        let role = match self.shape {
            ToolShape::Button => Role::Button,
            ToolShape::Words => Role::Label,
            ToolShape::Choice => Role::RadioButton,
            ToolShape::Letters | ToolShape::Switch => Role::Switch,
            ToolShape::Opens => Role::ComboBox,
            ToolShape::Link => Role::Link,
            ToolShape::Tab => Role::Tab,
        };
        // Two letters say nothing to somebody who hears them.
        let has_name = !self.text.is_empty() && self.shape != ToolShape::Letters;
        let tip = Said::of(&self.tip);
        let (name, more) = if has_name { (&*self.text, tip.name) } else { (tip.name, &*self.text) };
        let why = if self.is_off { &*self.why } else { "" };
        let more = [if name == more { "" } else { more }, &tip.rest(), why];
        let mut node = AccessNode::new(role, name, place)
            .describing(more.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
            .with_keys(if self.keys.is_empty() { tip.keys } else { &self.keys })
            .disabled(self.is_off);
        if role == Role::Switch {
            return node.checked(self.is_chosen);
        }
        if !self.label.is_empty() {
            node.value = std::mem::replace(&mut node.name, self.label.clone());
        }
        node.is_selected = self.is_chosen;
        node
    }

    pub(crate) fn face(&self) -> Face<'_> {
        let mut face = Face::text(&self.text).with_keys(&self.keys).with_beside(&self.label, "");
        (face.icon, face.swatch, face.opens) = (self.icon, self.swatch, self.opens);
        face
    }

    const fn shown_as(&self) -> Variant {
        if self.is_chosen {
            Variant::Chosen
        } else {
            self.variant
        }
    }

    /// Whether nothing happens when it is pressed.
    pub(crate) fn is_dead(&self) -> bool {
        self.is_off || self.shape == ToolShape::Words
    }

    /// Whether it is seen as a button without the pointer. Two of those need some room between them.
    fn has_ground(&self) -> bool {
        let is_filled = matches!(
            self.variant,
            Variant::Primary | Variant::Go | Variant::Danger | Variant::Secondary
        );
        self.shape == ToolShape::Button && is_filled
    }

    fn width(&self, font: &Font) -> f32 {
        let around = |px: f32| font.measure(&self.text, px).x.ceil() + 2.0 * space::INNER;
        match self.shape {
            // An arrow alone is as wide as an icon.
            ToolShape::Button | ToolShape::Opens => {
                let wide = |face| parts::button_width(font, face, self.shown_as());
                let others = self.among.iter().map(|text| {
                    let mut face = self.face();
                    face.text = text;
                    wide(face)
                });
                others.fold(wide(self.face()).max(height::BUTTON), f32::max)
            }
            ToolShape::Words => around(text::SIDE),
            ToolShape::Choice => around(text::NAME) + self.swatch.map_or(0.0, |_| control::SWATCH + space::NEAR),
            ToolShape::Letters => LETTERS,
            ToolShape::Switch if self.text.is_empty() => control::SWITCH[0],
            ToolShape::Switch => {
                font.measure(&self.text, text::NAME).x.ceil() + space::GAP + control::SWITCH[0]
            }
            ToolShape::Link => CODE.measure(&self.text, text::SIDE).x.ceil() + space::GAP,
            ToolShape::Tab => parts::tab_width(&self.text) + 2.0 * space::INNER,
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>, place: Rect, state: State, joins: Joins) {
        let t = ctx.theme;
        match self.shape {
            ToolShape::Button | ToolShape::Opens => {}
            ToolShape::Switch => {
                let [wide, high] = control::SWITCH;
                let track = Rect::new(
                    place.right() - wide,
                    (place.center().y - high * 0.5).round(),
                    wide,
                    high,
                );
                parts::switch(ctx.canvas, t, track, Some(self.is_chosen), state);
                let mut words = place;
                words.width = (track.x - space::GAP - place.x).max(0.0);
                let ink = if state == State::Off { t.quiet() } else { t.ink() };
                parts::word(ctx.canvas, ctx.font, words, &self.text, text::NAME, ink);
                return;
            }
            ToolShape::Link => {
                let end = parts::word(ctx.canvas, &CODE, place, &self.text, text::SIDE, t.link());
                if matches!(state, State::Over | State::Pressed) {
                    let y = place.center().y + CODE.line_height(text::SIDE) * 0.5;
                    let line = Rect::new(place.x, y.round(), end - place.x, line::THIN);
                    ctx.canvas.fill_rect(line, t.link());
                }
                return;
            }
            ToolShape::Tab => {
                let name = Rect::new(
                    place.x + space::INNER,
                    place.y,
                    (place.width - 2.0 * space::INNER).max(0.0),
                    place.height,
                );
                return parts::tab(ctx.canvas, ctx.font, t, name, &self.text, self.is_chosen, true, state);
            }
            ToolShape::Words => {
                return parts::word_in_middle(
                    ctx.canvas,
                    ctx.font,
                    place,
                    &self.text,
                    text::SIDE,
                    t.ink_of(self.tone),
                );
            }
            ToolShape::Choice => {
                if self.is_chosen {
                    let ground = place.expand(-line::MARK);
                    ctx.canvas
                        .rounded_rect(ground, t.radius(corner::FIELD), t.filled());
                }
                let is_lit = self.is_chosen || matches!(state, State::Over | State::Pressed);
                let ink = if is_lit { t.ink() } else { t.quiet() };
                if let Some(color) = self.swatch {
                    let side = control::SWATCH;
                    let x = place.x + space::INNER;
                    let y = (place.center().y - side * 0.5).round();
                    let chip = Rect::new(x, y, side, side);
                    ctx.canvas.rounded_rect(chip, t.radius(corner::FIELD), color);
                    let left = chip.right() + space::NEAR;
                    let words = Rect::new(left, place.y, (place.right() - left - space::INNER).max(0.0), place.height);
                    parts::word(ctx.canvas, ctx.font, words, &self.text, text::NAME, ink);
                    return;
                }
                return parts::word_in_middle(
                    ctx.canvas,
                    ctx.font,
                    place,
                    &self.text,
                    text::NAME,
                    ink,
                );
            }
            ToolShape::Letters => {
                let is_over = matches!(state, State::Over | State::Pressed);
                let ink = match (self.is_chosen, is_over) {
                    (true, _) => t.chosen_ink(),
                    (false, true) => t.ink(),
                    (false, false) => t.quiet(),
                };
                if self.is_chosen || is_over {
                    let side = Vec2::splat(place.width.min(place.height));
                    let ground = Rect::from_center_size(place.center(), side);
                    let fill = if self.is_chosen {
                        t.chosen()
                    } else {
                        t.filled()
                    };
                    ctx.canvas
                        .rounded_rect(ground, t.radius(corner::FIELD), fill);
                }
                return parts::word_in_middle(
                    ctx.canvas,
                    &CODE,
                    place,
                    &self.text,
                    text::SMALL,
                    ink,
                );
            }
        }
        let mut face = self.face().joined(joins);
        // The keys are the first to go where there is little room.
        if parts::button_width(ctx.font, face, self.shown_as()) > place.width {
            face.keys = "";
        }
        if self.tone != Tone::Neutral {
            face.icon_ink = Some(ctx.theme.ink_of(self.tone));
        }
        parts::button(
            ctx.canvas,
            ctx.font,
            ctx.theme,
            place,
            face,
            self.shown_as(),
            state,
        );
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
    /// The buttons stay in one row, and the first one has all the room that the others leave.
    pub fills: bool,
    at: usize,
    under: Option<usize>,
    held: Option<usize>,
}

impl Toolbar {
    pub fn new(tools: Vec<Tool>) -> Self {
        let mut bar = Self {
            tools,
            ..Self::default()
        };
        // A program that gives the bar the keyboard doesn't come through `focus_entered`.
        bar.go_to_end(false);
        bar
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
        let id = |tools: &[Tool], at: usize| tools.get(at).map(|tool| tool.id.clone());
        let stays = |at: &usize| id(&self.tools, *at) == id(&tools, *at);
        self.under = self.under.filter(stays);
        self.held = self.held.filter(stays);
        let was_nowhere = self.tools.get(self.at).is_none_or(Tool::is_dead);
        self.tools = tools;
        self.at = self.at.min(self.tools.len().saturating_sub(1));
        // A button that goes off keeps the keyboard, as it may be on again soon.
        if was_nowhere && self.tools.get(self.at).is_none_or(Tool::is_dead) {
            self.go_to_end(false);
        }
    }

    /// Over the whole width, for the main button of a view with what belongs to it.
    #[must_use]
    pub const fn filling(mut self) -> Self {
        self.fills = true;
        self
    }

    fn room(&self) -> f32 {
        if self.floats { space::TIGHT } else { 0.0 }
    }

    /// The place of every button from the corner of the bar, and how large the bar is in `width`.
    fn places(&self, font: &Font, width: f32) -> (Vec<Rect>, Vec2) {
        let room = self.room();
        if self.fills {
            return self.places_that_fill(font, width);
        }
        let mut places = Vec::with_capacity(self.tools.len());
        let (mut x, mut y, mut widest) = (room, room, 0.0_f32);
        let high = self.high();
        let lower = (high - height::BUTTON) * 0.5;
        for (index, tool) in self.tools.iter().enumerate() {
            let wide = tool.width(font);
            let wide = if tool.shape == ToolShape::Opens { wide.min((width - 2.0 * room).max(0.0)) } else { wide };
            let gap = match (x > room, tool.begins_group) {
                (false, _) => 0.0,
                (true, _) if tool.is_joined => line::THIN,
                (true, true) => space::EDGE,
                (true, false) if self.goes_on(index) => 0.0,
                (true, false) if tool.shape == ToolShape::Tab => space::HAIR,
                (true, false) if self.is_choice(index) || self.is_choice(index - 1) => space::INNER,
                (true, false) if tool.has_ground() && self.tools[index - 1].has_ground() => {
                    space::NEAR
                }
                (true, false) => space::HAIR,
            };
            if x > room && x + gap + wide + room > width {
                let below = if tool.has_ground() {
                    space::NEAR
                } else {
                    space::HAIR
                };
                (x, y) = (room, y + high + below);
            } else {
                x += gap;
            }
            places.push(match tool.shape {
                ToolShape::Tab => Rect::new(x, y, wide, high),
                _ => Rect::new(x, y + lower, wide, height::BUTTON),
            });
            x += wide;
            widest = widest.max(x);
        }
        // What is at the end goes there when all of them are in one row.
        let end = self.tools.iter().position(|tool| tool.is_at_end);
        if let Some(end) = end.filter(|_| y == room && width.is_finite()) {
            let by = (width - room - widest).max(0.0);
            for place in &mut places[end..] {
                place.x += by;
            }
            widest += by;
        }
        (places, Vec2::new(widest + room, y + high + room))
    }

    /// How high one row of it is. The names of pages reach from the upper to the lower edge of the bar that they are in.
    fn high(&self) -> f32 {
        if self.has_tabs() { height::HEAD } else { height::BUTTON }
    }

    pub(crate) fn has_tabs(&self) -> bool {
        self.tools.iter().any(|tool| tool.shape == ToolShape::Tab)
    }

    /// The same in one row, from the right, where the first one takes what is left.
    fn places_that_fill(&self, font: &Font, width: f32) -> (Vec<Rect>, Vec2) {
        let room = self.room();
        let mut end = width - room;
        let mut places = Vec::with_capacity(self.tools.len());
        for (index, tool) in self.tools.iter().enumerate().rev() {
            let left = (end - room).max(0.0);
            let wide = if index == 0 {
                left
            } else {
                tool.width(font).min(left)
            };
            places.push(Rect::new(end - wide, room, wide, height::BUTTON));
            end -= wide
                + if tool.is_joined {
                    line::THIN
                } else {
                    space::NEAR
                };
        }
        places.reverse();
        (places, Vec2::new(width, height::BUTTON + room * 2.0))
    }

    /// Whether a button is one piece with one beside it.
    fn joins(&self, index: usize) -> Joins {
        let is_joined = |at: usize| self.tools.get(at).is_some_and(|tool| tool.is_joined);
        match (is_joined(index), is_joined(index + 1)) {
            (true, _) => Joins::Left,
            (false, true) => Joins::Right,
            (false, false) => Joins::Nothing,
        }
    }

    fn is_choice(&self, index: usize) -> bool {
        self.tools[index].shape == ToolShape::Choice
    }

    /// Whether it is another name of the same choice as the one before it.
    fn goes_on(&self, index: usize) -> bool {
        index > 0
            && self.is_choice(index)
            && self.is_choice(index - 1)
            && !self.tools[index].begins_group
    }

    /// The ground below the names of each choice, a further one where the bar goes on in another row.
    fn grounds(&self, places: &[Rect]) -> Vec<Rect> {
        let mut grounds: Vec<Rect> = Vec::new();
        for (index, place) in places.iter().enumerate() {
            if self.tools[index].shape != ToolShape::Choice {
                continue;
            }
            match grounds.last_mut() {
                Some(ground) if self.goes_on(index) && ground.y == place.y => {
                    ground.width = place.right() - ground.x;
                }
                _ => grounds.push(*place),
            }
        }
        grounds
    }

    pub(crate) fn tool_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<usize> {
        let (places, _) = self.places(font, bounds.width);
        places
            .iter()
            .position(|place| place.translate(bounds.min()).contains(point))
    }

    /// Puts the keyboard on a button.
    pub(crate) fn go_to(&mut self, index: usize) {
        self.at = index.min(self.tools.len().saturating_sub(1));
    }

    /// Whether there is a button at a point that does something.
    #[cfg(feature = "tool-controls")]
    pub(crate) fn is_live_at(&self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let tool = self.tool_at(bounds, font, point);
        tool.is_some_and(|at| !self.tools[at].is_dead())
    }

    /// Where a button is.
    pub(crate) fn place_of(&self, bounds: Rect, font: &Font, index: usize) -> Option<Rect> {
        let (places, _) = self.places(font, bounds.width);
        Some(places.get(index)?.translate(bounds.min()))
    }

    fn press(&self, ctx: &mut EventCtx, index: usize) {
        if let Some(tool) = self.tools.get(index).filter(|tool| !tool.is_dead()) {
            ctx.emit(Action::Custom(tool.id.clone()));
        }
    }

    /// Where the button with this id is while the bar has `bounds`, such as for the menu that it opens.
    #[must_use]
    pub fn place(&self, font: &Font, bounds: Rect, id: &str) -> Option<Rect> {
        let at = self.tools.iter().position(|tool| tool.id == id)?;
        Some(self.places(font, bounds.width).0[at].translate(bounds.min()))
    }

    /// Whether the arrow keys have no button left to go to on this side, so that a bar of several parts goes on in the next.
    #[must_use]
    pub fn is_at_end(&self, forward: bool) -> bool {
        let further = if forward {
            self.tools.get(self.at + 1..)
        } else {
            self.tools.get(..self.at)
        };
        further.is_none_or(|further| further.iter().all(Tool::is_dead))
    }

    /// The arrow keys begin at this side of the bar.
    pub fn go_to_end(&mut self, last: bool) {
        let mut live = (0..self.tools.len()).filter(|&at| !self.tools[at].is_dead());
        let end = if last { live.next_back() } else { live.next() };
        self.at = end.unwrap_or(0);
    }

    /// The next button that can be pressed, `by` places on.
    fn go_on(&mut self, by: isize) {
        let mut at = self.at;
        while let Some(next) = at
            .checked_add_signed(by)
            .filter(|next| *next < self.tools.len())
        {
            at = next;
            if !self.tools[at].is_dead() {
                self.at = at;
                return;
            }
        }
    }
}

/// The line between a group and the one before it.
fn paint_gap(canvas: &mut Canvas, t: &Theme, first: Rect) {
    let high = first.height - space::GAP;
    let x = (first.x - space::EDGE * 0.5).round();
    canvas.fill_rect(
        Rect::new(x, first.y + space::GAP * 0.5, line::THIN, high),
        t.line(),
    );
}

impl Toolbar {
    /// Its buttons as data, for a widget that has the bar as a part of itself and knows whether it has the keyboard.
    pub(crate) fn buttons_aloud(
        &self,
        bounds: Rect,
        font: &Font,
        has_keyboard: bool,
    ) -> Vec<AccessNode> {
        let (places, _) = self.places(font, bounds.width);
        let buttons = self.tools.iter().zip(places).enumerate();
        let buttons = buttons.map(|(index, (tool, place))| {
            let mut node = tool.access_node(place.translate(bounds.min()));
            node.is_focused = has_keyboard && self.at == index;
            node
        });
        buttons.collect()
    }
}

impl Widget for Toolbar {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let bar = AccessNode::new(Role::Toolbar, "", bounds);
        Some(bar.with_children(self.buttons_aloud(bounds, &Font::ui(), true)))
    }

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
        for ground in self.grounds(&places) {
            let ground = ground.translate(ctx.bounds.min());
            let radius = ctx.theme.radius(corner::BUTTON);
            ctx.canvas.rounded_rect(ground, radius, ctx.theme.field());
        }
        for (index, (tool, place)) in self.tools.iter().zip(places).enumerate() {
            let place = place.translate(ctx.bounds.min());
            if tool.is_shy && !ctx.hovered && !(ctx.focus_visible() && index == self.at) {
                continue;
            }
            let state = if tool.is_off || !ctx.enabled {
                State::Off
            } else if self.held == Some(index) && self.under == Some(index) {
                State::Pressed
            } else {
                State::over(self.under == Some(index) && ctx.hovered)
            };
            if tool.begins_group && place.x > ctx.bounds.x + self.room() {
                paint_gap(ctx.canvas, ctx.theme, place);
            }
            tool.paint(ctx, place, state, self.joins(index));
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
        self.tools.iter().any(|tool| !tool.is_dead())
    }

    /// The keyboard comes to a button that does something.
    fn focus_entered(&mut self, _reverse: bool) {
        if self.tools.get(self.at).is_none_or(Tool::is_dead) {
            self.at = self
                .tools
                .iter()
                .position(|tool| !tool.is_dead())
                .unwrap_or(0);
        }
    }

    /// A press on a tool leaves the keyboard with what the tool is for.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, _point: Vec2) -> Option<String> {
        let _ = bounds;
        let tool = self.tools.get(self.under?)?;
        Some(tool.says()).filter(|text| !text.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_reserves_and_draws_its_swatch() {
        let font = Font::ui();
        let plain = Tool::choice("sides", "Sides", false);
        let colored = plain.clone().with_swatch(Color::WHITE);
        assert_eq!(colored.width(&font) - plain.width(&font), control::SWATCH + space::NEAR);
        let theme = Theme::default();
        let bounds = Rect::new(0.0, 0.0, colored.width(&font), height::BUTTON);
        let draw = |tool: &Tool| {
            let mut canvas = Canvas::new();
            tool.paint(&mut Paint {
                canvas: &mut canvas, font: &font, theme: &theme, bounds, viewport: bounds,
                scale: 1.0, focused: false, hovered: false, pressed: false, enabled: true,
            }, bounds, State::Rest, Joins::default());
            canvas
        };
        let a = draw(&plain);
        let b = draw(&colored);
        assert!(!a.draws_the_same(&b));
    }
}
