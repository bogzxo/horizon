//! The button: an icon, a label, the keys that do the same, and an arrow where it opens a list.

use glam::{Affine2, Vec2};
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_tween::{UISpring, UISpringPreset};

use crate::accessibility::{AccessNode, Role};
use super::{BASE_TEXT_PX, ease_toward, icon_in, parse_origin, parse_tone, shown};
use crate::look::{
    Face, Icon, Joins, OFF, State, Variant, corner, height, icon, line, parts, space, text, width,
};
use crate::skin::SurfaceState;
use crate::theme::{TextRole, Theme, Tone, towards};
use crate::{Action, Appearance, EventCtx, Paint, ResizeEdges, Ui, Widget, WidgetId};

/// What a button looks like as a whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Usual,
    /// One of a bar of icons at the edge of a window. The one whose view is open has a line at that edge.
    Rail,
    /// It opens something to type in and looks like it: the words at its left, the keys at its right.
    Field,
    /// A word in a line of others, with what holds behind it, such as "Problems 1".
    Word,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub label: String,
    pub enabled: bool,
    variant: Variant,
    shape: Shape,
    tone: Tone,
    tinted: bool,
    selected: bool,
    indicator: ResizeEdges,
    suppress_selected_fill: bool,
    /// The name of the art a skin may have for it, and whether that is only there under the pointer.
    style: String,
    icon: Option<Icon>,
    icon_color: Option<Color>,
    icon_size: Option<f32>,
    keys: String,
    opens: bool,
    joins: Joins,
    /// What holds, behind the word or on the icon, and what that is about.
    note: String,
    note_tone: Tone,
    label_scale: f32,
    align: Origin,
    focusable: bool,
    animated: bool,
    over: bool,
    was_pressed: bool,
    press_scale: UISpring,
    /// How lit the pointer has made it, 0 to 1, eased over time.
    hover_t: f32,
    /// The size of text at scale 1, as the theme says it.
    body_px: f32,
    /// The room around what is on it, where it isn't that of the table.
    padding: Option<Insets>,
    own_padding: bool,
}

/// How much a press squeezes an animated button, and how hard a press with the keyboard bumps it.
const PRESS_SQUEEZE: f32 = 0.025;
const PRESS_BUMP: f32 = 0.35;

impl Default for Button {
    fn default() -> Self {
        Self {
            label: String::new(),
            enabled: true,
            variant: Variant::Secondary,
            shape: Shape::Usual,
            tone: Tone::Neutral,
            tinted: false,
            selected: false,
            indicator: ResizeEdges::NONE,
            suppress_selected_fill: false,
            style: "button".to_owned(),
            icon: None,
            icon_color: None,
            icon_size: None,
            keys: String::new(),
            opens: false,
            joins: Joins::Nothing,
            note: String::new(),
            note_tone: Tone::Neutral,
            label_scale: 0.0,
            align: Origin::Center,
            focusable: true,
            animated: false,
            over: false,
            was_pressed: false,
            press_scale: UISpring::new(1.0),
            hover_t: 0.0,
            body_px: BASE_TEXT_PX,
            padding: None,
            own_padding: false,
        }
    }
}

impl Button {
    /// A filled button, one of several that weigh the same.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }

    /// A button of a bar of tools, which is only a text until the pointer is there. A press on it leaves the keyboard where
    /// it is.
    #[must_use]
    pub fn tool(label: impl Into<String>) -> Self {
        Self::new(label)
            .with_variant(Variant::Ghost)
            .with_focusable(false)
    }

    /// The same with nothing but an icon.
    #[must_use]
    pub fn icon_tool(icon: Icon) -> Self {
        Self::tool("").with_sign(icon)
    }

    /// What the button is for.
    #[must_use]
    pub const fn variant(&self) -> Variant {
        self.variant
    }

    pub fn set_variant(&mut self, variant: Variant) {
        self.variant = variant;
        // A skin with art has one of its own for a button without a ground.
        if let Some(style) = match (self.is_flat(), self.style.as_str()) {
            (true, "button") => Some("button_flat"),
            (false, "button_flat") => Some("button"),
            _ => None,
        } {
            style.clone_into(&mut self.style);
        }
    }

    #[must_use]
    pub fn with_variant(mut self, variant: Variant) -> Self {
        self.set_variant(variant);
        self
    }

    /// Makes it this variant, or a filled one again when it was. A layout writes `primary: true` this way.
    pub fn set_as(&mut self, variant: Variant, is_it: bool) {
        if is_it {
            self.set_variant(variant);
        } else if self.variant == variant {
            self.set_variant(Variant::Secondary);
        }
    }

    /// Whether it has no ground until the pointer is there.
    #[must_use]
    pub const fn is_flat(&self) -> bool {
        matches!(self.variant, Variant::Ghost | Variant::Lit | Variant::Faint)
    }

    #[must_use]
    pub const fn shaped(mut self, shape: Shape) -> Self {
        self.shape = shape;
        self
    }

    /// The icon in front of the label, by its name: one of Horizon (`terrain`) or a Codicon (`home`, `git-branch`). An empty
    /// name takes the icon off. A name that is no icon leaves the button as it was and says so. It is drawn from the font of
    /// the icons, whatever font the text has.
    pub fn set_icon(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            self.icon = None;
            return Ok(());
        }
        let icon = Icon::named(name.split('~').next().unwrap_or(name));
        self.icon = Some(icon.ok_or_else(|| format!("'{name}' is not an icon"))?);
        Ok(())
    }

    #[must_use]
    pub fn with_icon(mut self, name: &str) -> Self {
        let _ = self.set_icon(name);
        self
    }

    pub fn set_sign(&mut self, icon: Icon) {
        self.icon = Some(icon);
    }

    /// The same with an icon that has a name in Rust.
    #[must_use]
    pub const fn with_sign(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The icon in front of the label: the one set, or one a layout put at the head of the label as its Codicon character.
    #[must_use]
    pub fn icon(&self) -> Option<Icon> {
        self.icon_and_label().0
    }

    #[must_use]
    pub const fn icon_size(&self) -> Option<f32> {
        self.icon_size
    }

    pub fn set_icon_size(&mut self, px: Option<f32>) {
        self.icon_size = px.filter(|px| px.is_finite() && *px > 0.0);
    }

    #[must_use]
    pub fn with_icon_size(mut self, px: f32) -> Self {
        self.set_icon_size(Some(px));
        self
    }

    /// The color of the icon alone, while the label keeps the button's.
    #[must_use]
    pub const fn icon_color(&self) -> Option<Color> {
        self.icon_color
    }

    pub fn set_icon_color(&mut self, color: Option<Color>) {
        self.icon_color = color;
    }

    #[must_use]
    pub const fn with_icon_color(mut self, color: Option<Color>) -> Self {
        self.icon_color = color;
        self
    }

    /// The keys that do the same, which stand behind the label.
    #[must_use]
    pub fn keys(&self) -> &str {
        &self.keys
    }

    pub fn set_keys(&mut self, keys: impl Into<String>) {
        self.keys = keys.into();
    }

    #[must_use]
    pub fn with_keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }

    /// Whether it has an arrow, because it opens a list.
    #[must_use]
    pub const fn opens(&self) -> bool {
        self.opens
    }

    pub fn set_opens(&mut self, opens: bool) {
        self.opens = opens;
    }

    #[must_use]
    pub const fn that_opens(mut self) -> Self {
        self.opens = true;
        self
    }

    /// Makes it one piece with the one beside it.
    #[must_use]
    pub const fn joined(mut self, joins: Joins) -> Self {
        self.joins = joins;
        self
    }

    /// What holds, behind the word or on the icon: a number of problems, the state of a file.
    #[must_use]
    pub fn note(&self) -> &str {
        &self.note
    }

    pub fn set_note(&mut self, note: &str, tone: Tone) {
        note.clone_into(&mut self.note);
        self.note_tone = tone;
    }

    /// The room around what is on it.
    #[must_use]
    pub fn padding(&self) -> Insets {
        self.padding.unwrap_or_else(|| {
            let (icon, label) = self.icon_and_label();
            let side = self.face(icon, label).side();
            Insets::new(side, 0.0, side, 0.0)
        })
    }

    pub fn set_padding(&mut self, padding: Insets) {
        self.padding = Some(padding);
        self.own_padding = true;
    }

    #[must_use]
    pub fn with_padding(mut self, padding: Insets) -> Self {
        self.set_padding(padding);
        self
    }

    /// Whether Tab stops at it and a press takes the keyboard.
    #[must_use]
    pub const fn is_focusable(&self) -> bool {
        self.focusable
    }

    pub fn set_focusable(&mut self, focusable: bool) {
        self.focusable = focusable;
    }

    #[must_use]
    pub const fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Makes the label bigger or smaller by a factor of the usual size. Zero, or anything that is no positive number, is the
    /// usual size.
    pub fn set_label_scale(&mut self, scale: f32) {
        self.label_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    #[must_use]
    pub const fn label_scale(&self) -> f32 {
        self.label_scale
    }

    /// Where on the button its label sits, by the name of an origin (`center`, `left`, `top_left`, `bottom_right`). An
    /// unknown name leaves the button as it was and says so.
    pub fn set_align(&mut self, name: &str) -> Result<(), String> {
        self.align = parse_origin(name).ok_or_else(|| {
            format!("align must be an origin name like center, left, top_left (got '{name}')")
        })?;
        Ok(())
    }

    pub fn set_align_origin(&mut self, origin: Origin) {
        self.align = origin;
    }

    #[must_use]
    pub const fn align(&self) -> Origin {
        self.align
    }

    /// The color of the button: what the main one is filled with, and what a tinted one is tinted with.
    #[must_use]
    pub const fn tone(&self) -> Tone {
        self.tone
    }

    pub fn set_tone(&mut self, tone: Tone) {
        self.tone = tone;
    }

    /// The tone by its name (`neutral`, `accent`, `success`, `warning`, `danger`, `info`, in any case). An unknown name leaves
    /// the button as it was and says so.
    pub fn set_tone_name(&mut self, name: &str) -> Result<(), String> {
        let known = "neutral, accent, success, warning, danger, info";
        self.tone = parse_tone(name)
            .ok_or_else(|| format!("tone has to be one of: {known} (got '{name}')"))?;
        Ok(())
    }

    /// Whether it has a faint ground of its tone and a label in it.
    #[must_use]
    pub const fn tinted(&self) -> bool {
        self.tinted
    }

    pub fn set_tinted(&mut self, tinted: bool) {
        self.tinted = tinted;
    }

    /// The name of the art a skin may have for the button (`button`, `button_flat`). A name that ends in `_flat` makes it a
    /// text without a ground.
    #[must_use]
    pub fn style(&self) -> &str {
        &self.style
    }

    pub fn set_style(&mut self, style: impl AsRef<str>) {
        let style = style.as_ref().trim();
        let style = if style.is_empty() { "button" } else { style };
        if self.style != style {
            style.clone_into(&mut self.style);
            self.variant = match (style.ends_with("_flat"), self.is_flat()) {
                (true, false) => Variant::Ghost,
                (false, true) => Variant::Secondary,
                _ => self.variant,
            };
        }
    }

    #[must_use]
    pub fn with_style(mut self, style: impl AsRef<str>) -> Self {
        self.set_style(style);
        self
    }

    /// Whether the button leaves out its own ground while it is the chosen one, because something that glides from one to the
    /// next draws it.
    #[must_use]
    pub const fn suppress_selected_fill(&self) -> bool {
        self.suppress_selected_fill
    }

    pub fn set_suppress_selected_fill(&mut self, suppress: bool) {
        self.suppress_selected_fill = suppress;
    }

    /// The edges that get a line while the button is the chosen one, as the open view has in a bar of icons.
    #[must_use]
    pub const fn indicator(&self) -> ResizeEdges {
        self.indicator
    }

    pub fn set_indicator(&mut self, edges: ResizeEdges) {
        self.indicator = edges;
    }

    /// The same by the names of the edges (`left`, `right, bottom`, `horizontal`, `all`, `none`). An unknown name leaves the
    /// button as it was and says so.
    pub fn set_indicator_name(&mut self, names: &str) -> Result<(), String> {
        let known = "none, left, right, top, bottom, horizontal, vertical, all";
        self.indicator = ResizeEdges::from_names(names)
            .ok_or_else(|| format!("indicator has to be one of: {known} (got '{names}')"))?;
        Ok(())
    }

    /// Whether the button gives a little when something happens to it: a squeeze while it is held and a bump when it is
    /// pressed with the keyboard. Off unless asked for, and less motion in the system's settings stops it.
    #[must_use]
    pub const fn animated(&self) -> bool {
        self.animated
    }

    pub fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }

    /// Whether it is the chosen one of a group, or switched on.
    #[must_use]
    pub const fn selected(&self) -> bool {
        self.selected
    }

    pub fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }

    #[must_use]
    pub const fn with_selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// How much the press has squeezed the button, 1 at rest.
    #[must_use]
    pub fn press_scale(&self) -> f32 {
        self.press_scale.value()
    }

    /// Makes `button` the chosen one, or not. A window whose widgets nobody touches isn't drawn again, so it is looked at
    /// first.
    pub fn select(ui: &mut Ui, button: WidgetId, is_selected: bool) {
        if ui
            .get::<Self>(button)
            .is_some_and(|button| button.selected != is_selected)
            && let Some(button) = ui.get_mut::<Self>(button)
        {
            button.selected = is_selected;
        }
    }

    /// Puts what holds behind the word or on the icon of `button`. `true` when it says something else than before.
    pub fn say(ui: &mut Ui, button: WidgetId, note: &str, tone: Tone) -> bool {
        let is_new = ui
            .get::<Self>(button)
            .is_some_and(|button| button.note != note || button.note_tone != tone);
        if is_new && let Some(button) = ui.get_mut::<Self>(button) {
            button.set_note(note, tone);
        }
        is_new
    }

    fn icon_and_label(&self) -> (Option<Icon>, &str) {
        if self.icon.is_some() {
            return (self.icon, &self.label);
        }
        let (glyph, label) = icon_in(&self.label);
        (glyph.map(Icon::codicon), label)
    }

    fn face<'a>(&'a self, icon: Option<Icon>, label: &'a str) -> Face<'a> {
        Face {
            icon,
            text: label,
            keys: &self.keys,
            opens: self.opens,
            joins: self.joins,
            px: self.label_px(),
            icon_px: self.icon_size.map(|px| px.round().max(1.0)),
            icon_ink: self.icon_color,
            ink: None,
        }
    }

    fn label_px(&self) -> f32 {
        if self.label_scale > 0.0 {
            self.body_px * self.label_scale
        } else {
            self.body_px
        }
    }

    /// How wide it is with all it has to say.
    #[must_use]
    pub fn width(&self, font: &Font) -> f32 {
        let (icon, rest) = self.icon_and_label();
        let label = shown(rest);
        let words = |px: f32| font.measure(&label, px).x;
        match self.shape {
            Shape::Usual => {
                let face = self.face(icon, &label);
                let wide = face.width(&self.shown_variant().font(font));
                if face.is_icon() && self.padding.is_none() {
                    // A square, unless the icon is larger than a button is high.
                    return self.height(font).max((wide + space::TIGHT * 2.0).ceil());
                }
                let pad = self.padding();
                (wide + pad.left + pad.right).ceil()
            }
            Shape::Rail => width::RAIL,
            Shape::Field => {
                let keys = if self.keys.is_empty() {
                    0.0
                } else {
                    parts::keys_width(font, &self.keys) + space::GAP
                };
                (words(text::NAME) + keys + space::GAP * 2.0).ceil()
            }
            Shape::Word => {
                let note = if self.note.is_empty() {
                    0.0
                } else {
                    font.measure(&self.note, text::SIDE).x + space::NEAR
                };
                (words(text::NAME) + note + space::GAP * 2.0).ceil()
            }
        }
    }

    fn height(&self, font: &Font) -> f32 {
        if self.shape == Shape::Rail {
            return height::RAIL;
        }
        let pad = self.padding();
        let line = font
            .line_height(self.label_px())
            .max(self.icon_size.unwrap_or(0.0));
        (line + (pad.top + pad.bottom).max(space::TIGHT * 2.0))
            .ceil()
            .max(height::BUTTON)
    }

    fn state(&self, ctx: &Paint<'_>) -> State {
        let state = if ctx.pressed && self.over {
            State::Pressed
        } else {
            State::over(ctx.hovered && !ctx.pressed)
        };
        state.unless_off(!self.enabled || !ctx.enabled)
    }

    fn shown_variant(&self) -> Variant {
        if self.selected && !self.variant.is_strong() {
            Variant::Chosen
        } else {
            self.variant
        }
    }

    fn colors(&self, t: &Theme, state: State) -> (Option<Color>, Color) {
        let own = (self.tone != Tone::Neutral).then(|| t.tone(self.tone));
        let variant = self.shown_variant();
        let (fill, ink) = match own {
            Some(own) if variant == Variant::Primary => parts::strong(t, own, state),
            _ if variant.is_strong() => variant.colors(t, state),
            // Without a tint the tone is that of the icon alone.
            own if self.tinted || own.is_some() && variant == Variant::Chosen => {
                let strength = match state {
                    State::Rest | State::Off => 0.15,
                    State::Over => 0.22,
                    State::Pressed => 0.28,
                };
                let ink = if own.is_some() {
                    t.ink_of(self.tone)
                } else {
                    t.chosen_ink()
                };
                (Some(own.unwrap_or(t.accent).with_alpha(strength)), ink)
            }
            _ => variant.colors(t, state),
        };
        if self.selected && self.suppress_selected_fill {
            (None, ink)
        } else {
            (fill, ink)
        }
    }

    fn paint_usual(&self, ctx: &mut Paint<'_>, state: State) {
        let (t, area) = (ctx.theme, ctx.bounds);
        let (fill, mut ink) = match state {
            // The pointer lights it up over some frames.
            State::Rest | State::Over => {
                let ((from, ink), (to, lit)) =
                    (self.colors(t, State::Rest), self.colors(t, State::Over));
                let share = if Appearance::motion_speed() > 0.0 {
                    self.hover_t
                } else {
                    f32::from(state == State::Over)
                };
                let fill = match (from, to) {
                    (Some(from), Some(to)) => Some(towards(from, to, share)),
                    (None, Some(to)) if share > 0.0 => Some(to.with_alpha(to.a * share)),
                    _ => None,
                };
                (fill, towards(ink, lit, share))
            }
            _ => self.colors(t, state),
        };
        let strength = if state == State::Off { OFF } else { 1.0 };
        let is_plain = !self.shown_variant().is_strong() && !self.is_flat() && !self.tinted;
        let art = match state {
            State::Off => SurfaceState::Disabled,
            State::Pressed => SurfaceState::Pressed,
            _ if self.selected => SurfaceState::Selected,
            State::Over => SurfaceState::Hover,
            State::Rest if ctx.focused => SurfaceState::Default,
            State::Rest => SurfaceState::Normal,
        };
        let has_art = is_plain
            && crate::skin::semantic::paint_style(
                ctx,
                &self.style,
                art,
                area,
                Color::WHITE,
                Some(t.radius(corner::BUTTON)),
                false,
            );
        if has_art {
            ink = t.control_text();
        } else if let Some(fill) = fill {
            parts::button_ground(
                ctx.canvas,
                t,
                area,
                self.joins,
                fill.with_alpha(fill.a * strength),
            );
        }
        let (icon, rest) = self.icon_and_label();
        let label = shown(rest);
        let mut face = self.face(icon, &label);
        if face.icon_ink.is_none() && self.tone != Tone::Neutral && !self.variant.is_strong() {
            face.icon_ink = Some(t.ink_of(self.tone));
        }
        let font = self.shown_variant().font(ctx.font);
        let pad = self.padding();
        let wide = face.width(&font);
        let room = if face.is_icon() && self.align == Origin::Center {
            area
        } else if wide + pad.left + pad.right <= area.width + 1.0 {
            Rect::new(
                area.x + pad.left,
                area.y + pad.top,
                area.width - pad.left - pad.right,
                area.height - pad.top - pad.bottom,
            )
        } else {
            // Too narrow for what it has around it, which goes before the text does.
            let side = ((area.width - wide) * 0.5).clamp(
                space::TIGHT.min(area.width * 0.5),
                pad.left.max(space::TIGHT),
            );
            Rect::new(
                area.x + side,
                area.y,
                (area.width - side * 2.0).max(0.0),
                area.height,
            )
        };
        face.paint(
            ctx.canvas,
            &font,
            room,
            ink.with_alpha(ink.a * strength),
            self.align.factor(),
        );
        if self.selected && !self.indicator.is_empty() {
            let mark = line::MARK;
            for (edge, place) in [
                (
                    ResizeEdges::LEFT,
                    Rect::new(area.x, area.y, mark, area.height),
                ),
                (
                    ResizeEdges::RIGHT,
                    Rect::new(area.right() - mark, area.y, mark, area.height),
                ),
                (
                    ResizeEdges::TOP,
                    Rect::new(area.x, area.y, area.width, mark),
                ),
                (
                    ResizeEdges::BOTTOM,
                    Rect::new(area.x, area.bottom() - mark, area.width, mark),
                ),
            ] {
                if self.indicator.contains(edge) {
                    ctx.canvas.fill_rect(place, t.accent.with_alpha(1.0));
                }
            }
        }
    }

    fn paint_rail(&self, ctx: &mut Paint<'_>, state: State) {
        let (t, area) = (ctx.theme, ctx.bounds);
        let ink = if self.selected || state != State::Rest {
            t.ink()
        } else {
            t.quiet()
        };
        if let Some(sign) = self.icon {
            parts::sign(ctx.canvas, area, sign, icon::RAIL, ink);
        }
        if self.selected {
            let line = Rect::new(
                area.x,
                area.y + space::INNER,
                line::MARK,
                area.height - space::INNER * 2.0,
            );
            ctx.canvas
                .rounded_rect(line, line.width * 0.5, t.accent.with_alpha(1.0));
        }
        if !self.note.is_empty() {
            let high = height::BADGE - space::HAIR;
            let wide = (ctx.font.measure(&self.note, text::SMALL).x + space::INNER).max(high);
            let badge = Rect::new(
                area.right() - wide - space::TIGHT,
                area.y + space::TIGHT,
                wide,
                high,
            );
            ctx.canvas.rounded_rect(badge, high * 0.5, t.filled());
            parts::word_in_middle(
                ctx.canvas,
                ctx.font,
                badge.expand(space::TIGHT),
                &self.note,
                text::SMALL,
                t.ink(),
            );
        }
    }

    fn paint_field(&self, ctx: &mut Paint<'_>, state: State) {
        let (t, area) = (ctx.theme, ctx.bounds);
        let fill = if state == State::Rest {
            t.card()
        } else {
            t.filled()
        };
        ctx.canvas
            .rounded_rect(area, t.radius(corner::BUTTON), fill);
        let label = shown(&self.label);
        let mut room = Rect::new(
            area.x + space::GAP,
            area.y,
            (area.width - space::GAP * 2.0).max(0.0),
            area.height,
        );
        if !self.keys.is_empty() {
            let right = area.right() - space::NEAR;
            // Where there is no room for both the words stay.
            if right - parts::keys_width(ctx.font, &self.keys)
                > room.x + ctx.font.measure(&label, text::NAME).x + space::GAP
            {
                let keys = parts::keys(ctx.canvas, ctx.font, t, right, area.center().y, &self.keys);
                room.width = keys.x - space::GAP - room.x;
            }
        }
        parts::word(ctx.canvas, ctx.font, room, &label, text::NAME, t.quiet());
    }

    fn paint_word(&self, ctx: &mut Paint<'_>, state: State) {
        let (t, area) = (ctx.theme, ctx.bounds);
        let ink = if self.selected || state != State::Rest {
            t.ink()
        } else {
            t.quiet()
        };
        let room = Rect::new(
            area.x + space::GAP,
            area.y,
            (area.width - space::GAP * 2.0).max(0.0),
            area.height,
        );
        let end = parts::word(
            ctx.canvas,
            ctx.font,
            room,
            &shown(&self.label),
            text::NAME,
            ink,
        ) + space::NEAR;
        let room = Rect::new(end, area.y, (area.right() - end).max(0.0), area.height);
        parts::word(
            ctx.canvas,
            ctx.font,
            room,
            &self.note,
            text::SIDE,
            t.ink_of(self.note_tone),
        );
    }

    fn paint_shape(&self, ctx: &mut Paint<'_>) {
        let state = self.state(ctx);
        match self.shape {
            Shape::Usual => self.paint_usual(ctx, state),
            Shape::Rail => self.paint_rail(ctx, state),
            Shape::Field => self.paint_field(ctx, state),
            Shape::Word => self.paint_word(ctx, state),
        }
        if ctx.focus_visible() && state != State::Off {
            let ink = if self.shown_variant().is_strong() {
                self.colors(ctx.theme, state).1
            } else {
                ctx.theme.ring()
            };
            let round = ctx.theme.radius(corner::FIELD);
            ctx.canvas
                .stroke_rect(ctx.bounds.expand(-line::MARK), round, line::MARK, ink);
        }
    }

    /// Whether the button is held down with the pointer on it.
    const fn is_down(&self, held: bool) -> bool {
        self.enabled && held && self.over
    }

    /// A press with the keyboard gives the button a bump, where the pointer has squeezed it already.
    fn bump(&mut self) {
        if !self.was_pressed && self.animated && Appearance::motion_speed() > 0.0 {
            let velocity = self.press_scale.velocity();
            self.press_scale.set_velocity(velocity - PRESS_BUMP);
            self.press_scale.set_target(1.0);
        }
    }
}

impl Widget for Button {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let node = AccessNode::new(Role::Button, shown(&self.label), bounds)
            .with_value(&*self.note)
            .with_keys(&*self.keys)
            .selected(self.selected)
            .disabled(!self.enabled);
        Some(node.expanded(self.opens.then_some(self.selected)))
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<crate::Cursor> {
        Some(crate::Cursor::Pointer)
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(BASE_TEXT_PX, TextRole::Body);
        if !self.own_padding {
            self.padding = theme.metrics.button_padding;
        }
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(self.width(font), self.height(font))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        // The squeeze of a press, about the middle of the button: what the pointer hits stays where it is.
        let squeeze = self.press_scale.value();
        if (squeeze - 1.0).abs() <= 1.0e-4 {
            self.paint_shape(ctx);
            return;
        }
        let matrix = Affine2::from_scale_angle_translation(
            Vec2::splat(squeeze),
            0.0,
            ctx.bounds.center() * (1.0 - squeeze),
        );
        let (font, theme, bounds, viewport, scale) =
            (ctx.font, ctx.theme, ctx.bounds, ctx.viewport, ctx.scale);
        let (focused, hovered, pressed, enabled) =
            (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
        ctx.canvas.transformed(matrix, |canvas| {
            self.paint_shape(&mut Paint {
                canvas,
                font,
                theme,
                bounds,
                viewport,
                scale,
                focused,
                hovered,
                pressed,
                enabled,
            });
        });
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let speed = Appearance::motion_speed();
        let pressed = self.is_down(ctx.pressed && ctx.enabled);
        let before = self.press_scale.value();
        let mut moving = false;
        if speed <= 0.0 || !self.animated {
            self.press_scale.snap(1.0);
        } else {
            self.press_scale
                .set_target(if pressed { 1.0 - PRESS_SQUEEZE } else { 1.0 });
            moving = self.press_scale.step_preset(
                dt,
                UISpringPreset::INTERACTIVE,
                speed,
                UISpring::POSITION_EPSILON,
            );
        }
        self.was_pressed = pressed;
        let hover = f32::from(ctx.hovered && self.enabled && ctx.enabled);
        if speed <= 0.0 {
            self.hover_t = hover;
        } else {
            moving |= ease_toward(&mut self.hover_t, hover, dt);
        }
        if moving {
            ctx.redraw_after(0.0);
        }
        if moving || before != self.press_scale.value() {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let is_over = ctx.bounds.contains(pointer.position);
                match pointer.phase {
                    // Pulled off it a press does nothing, and pulled back it counts again.
                    Phase::Move if ctx.pressed && is_over != self.over => {
                        self.over = is_over;
                        ctx.redraw();
                    }
                    Phase::Down if pointer.button == MouseButton::Left && is_over => {
                        self.over = true;
                        if self.focusable {
                            ctx.focus();
                        }
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up if pointer.button == MouseButton::Left && ctx.pressed && is_over => {
                        self.over = false;
                        ctx.release();
                        self.bump();
                        ctx.emit(Action::Pressed);
                        ctx.consume();
                    }
                    Phase::Up | Phase::Cancel if self.over => {
                        self.over = false;
                        ctx.release();
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            InputEvent::Key {
                key: Key::Enter | Key::Space,
                down: true,
                ..
            } => {
                self.bump();
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.enabled && self.focusable
    }
}
