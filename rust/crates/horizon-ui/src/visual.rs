//! What a layout can ask of any widget besides its style: `scale`, `lift`, the `hover*` effects, the `intro*`
//! entrance, the `slide*` drawer and the `resize` edges of the C# `UIComponent`. A [`Visual`] belongs to a node of
//! the [`Ui`](crate::Ui), not to the widget, so every widget has them.
//!
//! None of it moves the layout except `scale` (it multiplies the size the widget asks for) and `slide` (the size
//! it asks for goes from all of it to nothing); the rest is how the widget is drawn, the same as the C# tweens, and
//! they add up: a button that pops in and grows under the pointer does both.
//!
//! Set them through [`Ui::set_visual_property`](crate::Ui::set_visual_property) with the name a layout file uses,
//! or through the typed fields of [`Visual`] from [`Ui::visual_mut`](crate::Ui::visual_mut). All offsets are in
//! the screen's own space, y pointing down, like `Style::position`.

use crate::theme::Theme;
use glam::{Affine2, Vec2};
use horizon_core::{Color, Rect};
use horizon_tween::{Easing, UISpring};
use std::cell::Cell;
use std::ops::BitOr;

/// What a widget does while the pointer is over it, see [`Visual::hover`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HoverEffect {
    /// Nothing, it sits there.
    #[default]
    None,
    /// Gets a little bigger, around its middle.
    Grow,
    /// Gets a little smaller, as if it was being pushed in.
    Shrink,
    /// Rises up off whatever it is on.
    Lift,
    /// Steps along to the right, the way the rows of a menu do.
    Nudge,
    /// Breathes in and out for as long as the pointer stays.
    Pulse,
    /// Lights up, the theme's hover colour laid over it.
    Glow,
}

impl HoverEffect {
    /// The effect a layout names (`"grow"`), case and `_` ignored.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match normalize(name).as_str() {
            "none" => Self::None,
            "grow" => Self::Grow,
            "shrink" => Self::Shrink,
            "lift" => Self::Lift,
            "nudge" => Self::Nudge,
            "pulse" => Self::Pulse,
            "glow" => Self::Glow,
            _ => return None,
        })
    }

    /// How much of it when the widget says 0: a fraction of its size for grow, shrink and pulse, pixels for lift
    /// and nudge, times the theme's hover colour for glow.
    pub fn default_amount(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Grow | Self::Shrink => 0.025,
            Self::Lift => 1.5,
            Self::Nudge => 2.0,
            Self::Pulse => 0.02,
            Self::Glow => 1.0,
        }
    }
}

/// How a widget makes its entrance, see [`Visual::intro`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Intro {
    /// It is simply there.
    #[default]
    None,
    /// Grows out of nothing, a little too far and back.
    Pop,
    Fade,
    /// Slides into its place from [`Visual::intro_offset`].
    Slide,
}

impl Intro {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match normalize(name).as_str() {
            "none" => Self::None,
            "pop" => Self::Pop,
            "fade" => Self::Fade,
            "slide" => Self::Slide,
            _ => return None,
        })
    }
}

/// Which way a widget goes when it is put away with [`Ui::show`](crate::Ui::show), see [`Visual::slide`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlideDirection {
    /// It is there or it isn't.
    #[default]
    None,
    /// Off to the left, a side bar on the left of the screen.
    Left,
    /// Off to the right.
    Right,
    /// Up and away, a bar along the top.
    Up,
    /// Down and away, a panel along the bottom.
    Down,
}

impl SlideDirection {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match normalize(name).as_str() {
            "none" => Self::None,
            "left" => Self::Left,
            "right" => Self::Right,
            "up" => Self::Up,
            "down" => Self::Down,
            _ => return None,
        })
    }

    fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// The edges of a widget that can be dragged to make it bigger or smaller. Several are joined with `|`, and
/// where two of them meet the corner drags both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ResizeEdges(u8);

impl ResizeEdges {
    pub const NONE: Self = Self(0);
    pub const LEFT: Self = Self(1);
    pub const RIGHT: Self = Self(2);
    pub const TOP: Self = Self(4);
    pub const BOTTOM: Self = Self(8);
    pub const HORIZONTAL: Self = Self(1 | 2);
    pub const VERTICAL: Self = Self(4 | 8);
    pub const ALL: Self = Self(1 | 2 | 4 | 8);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every edge of `other` is in this.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether any edge of `other` is in this.
    pub fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// The edges a layout names, `"right, bottom"`, `"all"`, `"horizontal"`, `"none"`, with `,` or `|` between.
    pub fn from_names(names: &str) -> Option<Self> {
        let mut edges = Self::NONE;
        for part in names.split([',', '|']) {
            edges = edges
                | match normalize(part).as_str() {
                    "" | "none" => Self::NONE,
                    "left" => Self::LEFT,
                    "right" => Self::RIGHT,
                    "top" => Self::TOP,
                    "bottom" => Self::BOTTOM,
                    "horizontal" => Self::HORIZONTAL,
                    "vertical" => Self::VERTICAL,
                    "all" => Self::ALL,
                    _ => return None,
                };
        }
        Some(edges)
    }

    /// The cursor over these edges.
    pub fn cursor(self) -> Option<crate::widget::Cursor> {
        use crate::widget::Cursor;
        let (h, v) = (
            self.intersects(Self::HORIZONTAL),
            self.intersects(Self::VERTICAL),
        );
        match (h, v) {
            (false, false) => None,
            (true, false) => Some(Cursor::ResizeHorizontal),
            (false, true) => Some(Cursor::ResizeVertical),
            (true, true) => {
                let same = self.contains(Self::LEFT) == self.contains(Self::TOP);
                Some(if same {
                    Cursor::ResizeNwSe
                } else {
                    Cursor::ResizeNeSw
                })
            }
        }
    }
}

impl BitOr for ResizeEdges {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A value a layout file gives a property, for [`Ui::set_visual_property`](crate::Ui::set_visual_property).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VisualValue<'a> {
    Number(f32),
    /// A pair; a [`Number`](Self::Number) given where a pair is wanted fills both.
    Pair(Vec2),
    Bool(bool),
    Text(&'a str),
    Null,
}

impl VisualValue<'_> {
    fn number(self, name: &str) -> Result<f32, String> {
        match self {
            Self::Number(n) if n.is_finite() => Ok(n),
            _ => Err(format!("`{name}` takes a number")),
        }
    }

    fn pair(self, name: &str) -> Result<Vec2, String> {
        match self {
            Self::Number(n) if n.is_finite() => Ok(Vec2::splat(n)),
            Self::Pair(v) if v.is_finite() => Ok(v),
            _ => Err(format!("`{name}` takes a pair of numbers")),
        }
    }

    fn flag(self, name: &str) -> Result<bool, String> {
        match self {
            Self::Bool(b) => Ok(b),
            _ => Err(format!("`{name}` takes true or false")),
        }
    }
}

/// Every [`Easing`] by name, to look one up from a layout (`"out_cubic"`).
const EASINGS: [Easing; 31] = [
    Easing::Linear,
    Easing::InSine,
    Easing::OutSine,
    Easing::InOutSine,
    Easing::InQuad,
    Easing::OutQuad,
    Easing::InOutQuad,
    Easing::InCubic,
    Easing::OutCubic,
    Easing::InOutCubic,
    Easing::InQuart,
    Easing::OutQuart,
    Easing::InOutQuart,
    Easing::InQuint,
    Easing::OutQuint,
    Easing::InOutQuint,
    Easing::InExpo,
    Easing::OutExpo,
    Easing::InOutExpo,
    Easing::InCirc,
    Easing::OutCirc,
    Easing::InOutCirc,
    Easing::InBack,
    Easing::OutBack,
    Easing::InOutBack,
    Easing::InElastic,
    Easing::OutElastic,
    Easing::InOutElastic,
    Easing::InBounce,
    Easing::OutBounce,
    Easing::InOutBounce,
];

/// The easing a layout names, case and `_` ignored (`"out_cubic"`, `"OutCubic"`).
pub fn easing_from_name(name: &str) -> Option<Easing> {
    let wanted = normalize(name);
    EASINGS
        .into_iter()
        .find(|easing| normalize(&format!("{easing:?}")) == wanted)
}

fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The names of the properties of a layout file that [`Visual::set_property`] and
/// [`Ui::set_visual_property`](crate::Ui::set_visual_property) take: `scale`, `lift`, `hover*`, `intro*`,
/// `slide*`, `shown` and `resize`. `min_size` and `max_size` are the node's style, and limit the resize.
pub const VISUAL_PROPERTIES: &[&str] = &[
    "scale",
    "lift",
    "hover",
    "hover_amount",
    "hover_time",
    "intro",
    "intro_time",
    "intro_delay",
    "intro_offset",
    "intro_easing",
    "slide",
    "slide_as_unit",
    "slide_time",
    "shown",
    "resize",
    "resizable",
    "grip_size",
    "grip_reach",
];

/// How long the pointer takes to light a hover, in seconds.
pub const DEFAULT_HOVER_TIME: f32 = 0.14;
/// How long an entrance takes, in seconds.
pub const DEFAULT_INTRO_TIME: f32 = 0.35;
/// How long a slide takes, in seconds.
pub const DEFAULT_SLIDE_TIME: f32 = 0.22;
/// How see-through a drawer is when it is all the way shut, it fades up from this as it slides out.
const SLIDE_FADE: f32 = 0.35;
/// How fast a pulse breathes, in and out this many times a second.
const PULSE_RATE: f32 = 1.4;
/// How long the tab on an edge is at most, and how thick, in pixels.
const TAB_LENGTH: f32 = 44.0;
const TAB_THICKNESS: f32 = 4.0;

/// An entrance that is playing: what it started from and how it is timed.
#[derive(Clone, Copy, Debug)]
struct IntroRun {
    kind: Intro,
    from: Vec2,
    easing: Easing,
    /// Seconds still to wait, then seconds played, and how long it lasts, all already scaled to the UI's speed.
    wait: f32,
    played: f32,
    time: f32,
}

/// Dragging an edge: what it started with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResizeDrag {
    pub edges: ResizeEdges,
    pub from: Vec2,
    pub size: Vec2,
    /// The style's position when it was taken hold of.
    pub position: Vec2,
}

/// The motion and resize properties of one node, see the [module](self).
#[derive(Clone, Debug)]
pub struct Visual {
    /// Multiplies the size the widget asks for. The layout notices, unlike with [`zoom`](Self::zoom).
    pub scale: Vec2,
    /// How far the shadow under it reaches, 0 for none.
    pub lift: f32,
    /// Moves where it and everything in it is drawn, away from where the layout put it.
    pub offset: Vec2,
    pub(crate) previous: Option<(Vec2, Vec2, f32)>,
    /// Scales how it and everything in it is drawn, around the middle of its bounds.
    pub zoom: Vec2,
    /// How see-through it and everything in it is drawn, 0 not at all to 1. Applied to the colours of the theme
    /// the widgets paint with.
    pub opacity: f32,
    /// What it does while the pointer is over it or anything inside it.
    pub hover: HoverEffect,
    /// How much of it, 0 for what suits the effect, see [`HoverEffect::default_amount`].
    pub hover_amount: f32,
    /// How many seconds the hover takes to come on, and to go off again.
    pub hover_time: f32,
    /// Keeps the hover on whatever the pointer is doing, for an editor or a tutorial pointing something out.
    pub hover_held: bool,
    pub intro: Intro,
    pub intro_time: f32,
    pub intro_delay: f32,
    /// Where an entrance that slides comes from, relative to where it belongs.
    pub intro_offset: Vec2,
    /// How the entrance is timed, `None` for what it does by itself (a pop overshoots, the rest ease out cubic).
    pub intro_easing: Option<Easing>,
    pub slide: SlideDirection,
    /// Moves the whole surface with the contents and clips both at the drawer's edge, without fading.
    pub slide_as_unit: bool,
    pub slide_time: f32,
    /// The edges that can be dragged.
    pub resizable: ResizeEdges,
    /// How far in from an edge the pointer still has hold of it, in pixels.
    pub grip_size: f32,
    /// How far outside of an edge it has hold already.
    pub grip_reach: f32,
    hoverness: f32,
    hover_clock: f32,
    hover_spring: UISpring,
    intro_run: Option<IntroRun>,
    slide_spring: UISpring,
    slide_wanted: Option<bool>,
    slide_full: Cell<Vec2>,
    grip: ResizeEdges,
    pub(crate) drag: Option<ResizeDrag>,
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            scale: Vec2::ONE,
            lift: 0.0,
            offset: Vec2::ZERO,
            previous: None,
            zoom: Vec2::ONE,
            opacity: 1.0,
            hover: HoverEffect::None,
            hover_amount: 0.0,
            hover_time: DEFAULT_HOVER_TIME,
            hover_held: false,
            intro: Intro::None,
            intro_time: DEFAULT_INTRO_TIME,
            intro_delay: 0.0,
            intro_offset: Vec2::ZERO,
            intro_easing: None,
            slide: SlideDirection::None,
            slide_as_unit: false,
            slide_time: DEFAULT_SLIDE_TIME,
            resizable: ResizeEdges::NONE,
            grip_size: 7.0,
            grip_reach: 4.0,
            hoverness: 0.0,
            hover_clock: 0.0,
            hover_spring: UISpring::new(0.0),
            intro_run: None,
            slide_spring: UISpring::new(1.0),
            slide_wanted: None,
            slide_full: Cell::new(Vec2::ZERO),
            grip: ResizeEdges::NONE,
            drag: None,
        }
    }
}

impl Visual {
    pub fn new() -> Self {
        Self::default()
    }

    /// How far into its hover it is, 0 not at all to 1 all the way.
    pub fn hover_progress(&self) -> f32 {
        self.hoverness
    }

    fn hover_strength(&self) -> f32 {
        if self.hover_amount != 0.0 {
            self.hover_amount
        } else {
            self.hover.default_amount()
        }
    }

    /// Whether anything but the resize edges is on: the node costs nothing to paint otherwise.
    pub(crate) fn is_plain(&self) -> bool {
        self.lift <= 0.0
            && self.offset == Vec2::ZERO
            && self.zoom == Vec2::ONE
            && self.opacity >= 1.0
            && self.hover == HoverEffect::None
            && self.slide_wanted.is_none()
            && self.resizable.is_empty()
            && self.intro_run.is_none()
    }

    /// Whether it is sliding right now.
    pub fn sliding(&self) -> bool {
        self.slide_wanted.is_some()
    }

    /// Whether it is wanted on screen: true on its way in as well, false on its way out, while it stays visible
    /// until it has slid all the way out.
    pub fn shown(&self, visible: bool) -> bool {
        self.slide_wanted.unwrap_or(visible)
    }

    /// How much of it is out, 0 put away and 1 all of it.
    pub fn slide_amount(&self, visible: bool) -> f32 {
        match self.slide_wanted {
            None => f32::from(visible),
            Some(_) => self.slide_spring.value().clamp(0.0, 1.0),
        }
    }

    /// The edges the pointer is on or has hold of right now.
    pub fn active_grip(&self) -> ResizeEdges {
        self.grip
    }

    /// Whether an edge is being dragged.
    pub fn is_resizing(&self) -> bool {
        self.drag.is_some()
    }

    /// Shows it or puts it away, sliding the way [`slide`](Self::slide) says, or at once when it says none, when
    /// told to be instant or when the UI doesn't move (`speed` 0). Returns whether the node is to be visible now.
    pub(crate) fn show(&mut self, shown: bool, instantly: bool, visible: bool, speed: f32) -> bool {
        if self.slide == SlideDirection::None
            || speed <= 0.0
            || self.slide_time <= 0.0
            || instantly
            || (!visible && !shown)
        {
            self.slide_wanted = None;
            self.slide_spring.snap(f32::from(shown));
            return shown;
        }
        // Hidden and asked back it comes in from nothing; mid-flight reversals keep position and velocity.
        if !visible {
            self.slide_spring.snap(0.0);
        }
        self.slide_spring.set_target(f32::from(shown));
        self.slide_wanted = if shown && self.slide_spring.is_settled() {
            None
        } else {
            Some(shown)
        };
        true
    }

    /// The size a widget that measured `measured` asks for while it slides, and remembers the whole of it.
    pub(crate) fn slid_size(&self, measured: Vec2, visible: bool) -> Vec2 {
        if self.slide == SlideDirection::None {
            return measured;
        }
        self.slide_full.set(measured);
        let amount = self.slide_amount(visible);
        if self.slide.horizontal() {
            Vec2::new(measured.x * amount, measured.y)
        } else {
            Vec2::new(measured.x, measured.y * amount)
        }
    }

    /// Where what is in it is laid out while it slides: its whole size, with the part that has gone hanging off
    /// the edge it goes out of. Up is more, so a panel going down shows the top of itself last.
    pub(crate) fn slid_content(&self, bounds: Rect) -> Rect {
        if self.slide_wanted.is_none() || self.slide == SlideDirection::None {
            return bounds;
        }
        let full = self.slide_full.get().max(Vec2::ZERO);
        match self.slide {
            SlideDirection::Left => {
                Rect::new(bounds.right() - full.x, bounds.y, full.x, bounds.height)
            }
            SlideDirection::Right => Rect::new(bounds.x, bounds.y, full.x, bounds.height),
            SlideDirection::Down => Rect::new(bounds.x, bounds.y, bounds.width, full.y),
            SlideDirection::Up => {
                Rect::new(bounds.x, bounds.bottom() - full.y, bounds.width, full.y)
            }
            SlideDirection::None => bounds,
        }
    }

    /// Plays the entrance of this node: puts it where the entrance starts and sets it going. `delay` is waited on
    /// top of its own, `speed` is the UI's animation speed (0: it is simply there).
    pub(crate) fn play_intro(&mut self, delay: f32, speed: f32) {
        let still = self.intro != Intro::None && speed <= 0.0 && self.intro_time > 0.0;
        self.intro_run = None;
        if still || self.intro == Intro::None {
            if still {
                self.offset = Vec2::ZERO;
                self.zoom = Vec2::ONE;
                self.opacity = 1.0;
            }
            return;
        }
        let k = 1.0 / speed.max(f32::EPSILON);
        let (easing, from) = match self.intro {
            Intro::Pop => (self.intro_easing.unwrap_or(Easing::OutBack), Vec2::ZERO),
            Intro::Fade => (self.intro_easing.unwrap_or(Easing::OutCubic), Vec2::ZERO),
            Intro::Slide => (
                self.intro_easing.unwrap_or(Easing::OutCubic),
                self.intro_offset,
            ),
            Intro::None => return,
        };
        let run = IntroRun {
            kind: self.intro,
            from,
            easing,
            wait: (self.intro_delay + delay).max(0.0) * k,
            played: 0.0,
            time: self.intro_time.max(0.0) * k,
        };
        self.opacity = 0.0;
        match run.kind {
            Intro::Pop => self.zoom = Vec2::ZERO,
            Intro::Slide => self.offset = run.from,
            _ => {}
        }
        self.intro_run = Some(run);
    }

    fn step_intro(&mut self, dt: f32) -> bool {
        let Some(mut run) = self.intro_run else {
            return false;
        };
        let mut dt = dt.max(0.0);
        if run.wait > 0.0 {
            let waited = run.wait.min(dt);
            run.wait -= waited;
            dt -= waited;
        }
        if run.wait <= 0.0 {
            run.played += dt;
        }
        let t = if run.time <= 0.0 {
            1.0
        } else {
            (run.played / run.time).clamp(0.0, 1.0)
        };
        let fade = |share: f32, curve: Easing| {
            let part = if run.time <= 0.0 {
                1.0
            } else {
                (run.played / (run.time * share)).clamp(0.0, 1.0)
            };
            curve.apply(part)
        };
        match run.kind {
            Intro::Pop => {
                self.zoom = Vec2::splat(run.easing.apply(t));
                self.opacity = fade(0.5, Easing::OutCubic);
            }
            Intro::Fade => self.opacity = run.easing.apply(t),
            Intro::Slide => {
                self.offset = run.from * (1.0 - run.easing.apply(t));
                self.opacity = fade(0.6, Easing::OutCubic);
            }
            Intro::None => {}
        }
        if t >= 1.0 && run.wait <= 0.0 {
            self.offset = Vec2::ZERO;
            self.zoom = Vec2::ONE;
            self.opacity = 1.0;
            self.intro_run = None;
            return false;
        }
        self.intro_run = Some(run);
        true
    }

    /// Moves the hover, the entrance and the slide along. `lit` says whether the pointer is on the node or
    /// anything inside it. Says whether anything is still moving (the UI wants another frame), and whether a
    /// slide just ended, with whether the node is wanted visible.
    pub(crate) fn step(&mut self, dt: f32, lit: bool, speed: f32) -> (bool, Option<bool>) {
        let mut moving = false;
        let target = f32::from(lit && self.hover != HoverEffect::None);
        if speed <= 0.0 || self.hover_time <= 0.0 {
            self.hover_spring.snap(target);
            self.hoverness = target;
        } else {
            self.hover_spring.set_target(target);
            let response = (self.hover_time * 1.15).max(0.05);
            moving |= self.hover_spring.step_with(dt, response, 1.0, speed, 0.002);
            self.hoverness = self.hover_spring.value().clamp(0.0, 1.0);
        }
        // The pulse starts from its rest every time, so it swells as the pointer arrives and doesn't jump.
        self.hover_clock = if speed > 0. && self.hoverness > 0.0 {
            self.hover_clock + dt
        } else {
            0.0
        };
        moving |= speed > 0. && self.hover == HoverEffect::Pulse && self.hoverness > 0.0;
        if speed <= 0. && self.intro_run.take().is_some() {
            self.offset = Vec2::ZERO;
            self.zoom = Vec2::ONE;
            self.opacity = 1.;
            moving = true;
        } else {
            moving |= self.step_intro(dt);
        }
        let mut ended = None;
        if let Some(wanted) = self.slide_wanted {
            let response = if self.slide_time > 0.0 {
                (self.slide_time * 0.65).max(0.06)
            } else {
                0.0
            };
            if self
                .slide_spring
                .step_with(dt, response, 1.0, speed, UISpring::POSITION_EPSILON)
            {
                moving = true;
            } else {
                self.slide_wanted = None;
                ended = Some(wanted);
            }
        }
        (moving, ended)
    }

    /// How it is drawn on top of where the layout put it: the offset, the scale and the opacity, with the hover
    /// and the slide's fade in. `None` for drawn as it is.
    pub(crate) fn drawing(&self, visible: bool) -> Option<(Vec2, Vec2, f32)> {
        let mut offset = self.offset;
        let mut zoom = self.zoom;
        let eased = self.hoverness;
        let amount = self.hover_strength();
        if eased > 0.0 {
            match self.hover {
                HoverEffect::Grow => zoom *= 1.0 + amount * eased,
                HoverEffect::Shrink => zoom *= 1.0 - amount * eased,
                // Up is up: the screen's y points down.
                HoverEffect::Lift => offset.y -= amount * eased,
                HoverEffect::Nudge => offset.x += amount * eased,
                HoverEffect::Pulse => {
                    let swell =
                        0.5 - 0.5 * (self.hover_clock * PULSE_RATE * std::f32::consts::TAU).cos();
                    zoom *= 1.0 + amount * eased * swell;
                }
                HoverEffect::Glow | HoverEffect::None => {}
            }
        }
        let mut opacity = self.opacity.clamp(0.0, 1.0);
        if self.slide_wanted.is_some() && !self.slide_as_unit {
            opacity *= SLIDE_FADE + (1.0 - SLIDE_FADE) * self.slide_amount(visible);
        }
        (offset != Vec2::ZERO || zoom != Vec2::ONE || opacity < 1.0)
            .then_some((offset, zoom, opacity))
    }

    /// The matrix that draws what is in `bounds` moved by `offset` and scaled by `zoom` round its middle.
    pub(crate) fn matrix(bounds: Rect, offset: Vec2, zoom: Vec2) -> Affine2 {
        let centre = bounds.center();
        Affine2::from_translation(centre + offset)
            * Affine2::from_scale(zoom)
            * Affine2::from_translation(-centre)
    }

    /// The colour the glow lays over the node, `None` for no glow right now.
    pub(crate) fn glow(&self, theme: &Theme) -> Option<Color> {
        (self.hover == HoverEffect::Glow && self.hoverness > 0.0).then(|| {
            let hover = theme.hover;
            hover.with_alpha((hover.a * self.hover_strength() * self.hoverness).min(1.0))
        })
    }

    /// Which of the edges that can be dragged a point is on. The corner where two of them meet is both.
    pub fn edges_at(&self, bounds: Rect, point: Vec2, of: ResizeEdges) -> ResizeEdges {
        Self::edges_at_with(bounds, point, of, self.grip_size, self.grip_reach)
    }
    pub(crate) fn edges_at_with(
        bounds: Rect,
        point: Vec2,
        of: ResizeEdges,
        grip_size: f32,
        grip_reach: f32,
    ) -> ResizeEdges {
        // Never more than a third of the way in, or something small is all edge and has no middle to hold.
        let across = grip_size.max(0.).min(bounds.width / 3.0);
        let down = grip_size.max(0.).min(bounds.height / 3.0);
        let outside = grip_reach.max(0.);
        let left = of.contains(ResizeEdges::LEFT)
            && point.x >= bounds.x - outside
            && point.x <= bounds.x + across;
        let right = !left
            && of.contains(ResizeEdges::RIGHT)
            && point.x <= bounds.right() + outside
            && point.x >= bounds.right() - across;
        let top = of.contains(ResizeEdges::TOP)
            && point.y >= bounds.y - outside
            && point.y <= bounds.y + down;
        let bottom = !top
            && of.contains(ResizeEdges::BOTTOM)
            && point.y <= bounds.bottom() + outside
            && point.y >= bounds.bottom() - down;
        // Only along the edge itself. Past its ends it is somebody else's, unless that is a corner of this
        // one's own and the other edge of the corner can be dragged as well.
        let alongside = point.y >= bounds.y && point.y <= bounds.bottom();
        let above = point.x >= bounds.x && point.x <= bounds.right();
        let mut on = ResizeEdges::NONE;
        if left && (alongside || top || bottom) {
            on = on | ResizeEdges::LEFT;
        }
        if right && (alongside || top || bottom) {
            on = on | ResizeEdges::RIGHT;
        }
        if top && (above || left || right) {
            on = on | ResizeEdges::TOP;
        }
        if bottom && (above || left || right) {
            on = on | ResizeEdges::BOTTOM;
        }
        on
    }

    /// The edges of the node a point is on, none while it has none that can be dragged.
    pub fn grip_at(&self, bounds: Rect, point: Vec2) -> ResizeEdges {
        if self.resizable.is_empty() {
            ResizeEdges::NONE
        } else {
            self.edges_at(bounds, point, self.resizable)
        }
    }

    pub(crate) fn set_active_grip(&mut self, grip: ResizeEdges) -> bool {
        let changed = self.grip != grip;
        self.grip = grip;
        changed
    }

    /// Paints the tab on each edge that can be dragged, lit where the pointer is on it or has hold of it.
    pub(crate) fn paint_grips(
        &self,
        canvas: &mut horizon_graphics::Canvas,
        bounds: Rect,
        theme: &Theme,
    ) {
        let lit = if self.drag.is_some() {
            self.drag.map_or(ResizeEdges::NONE, |d| d.edges)
        } else {
            self.grip
        };
        let tab = |edge: ResizeEdges| {
            let on = lit.intersects(edge);
            let colour = if on {
                theme.accent
            } else {
                theme.muted.with_alpha(theme.muted.a * 0.6)
            };
            (on, colour)
        };
        let long_x = TAB_LENGTH.min(bounds.width * 0.5);
        let long_y = TAB_LENGTH.min(bounds.height * 0.5);
        let t = TAB_THICKNESS;
        let c = bounds.center();
        let radius = t * 0.5;
        if self.resizable.contains(ResizeEdges::LEFT) {
            let (_, colour) = tab(ResizeEdges::LEFT);
            canvas.rounded_rect(
                Rect::new(bounds.x + 1.0, c.y - long_y * 0.5, t, long_y),
                radius,
                colour,
            );
        }
        if self.resizable.contains(ResizeEdges::RIGHT) {
            let (_, colour) = tab(ResizeEdges::RIGHT);
            canvas.rounded_rect(
                Rect::new(bounds.right() - t - 1.0, c.y - long_y * 0.5, t, long_y),
                radius,
                colour,
            );
        }
        if self.resizable.contains(ResizeEdges::TOP) {
            let (_, colour) = tab(ResizeEdges::TOP);
            canvas.rounded_rect(
                Rect::new(c.x - long_x * 0.5, bounds.y + 1.0, long_x, t),
                radius,
                colour,
            );
        }
        if self.resizable.contains(ResizeEdges::BOTTOM) {
            let (_, colour) = tab(ResizeEdges::BOTTOM);
            canvas.rounded_rect(
                Rect::new(c.x - long_x * 0.5, bounds.bottom() - t - 1.0, long_x, t),
                radius,
                colour,
            );
        }
    }

    /// Whether `name` is a property [`set_property`](Self::set_property) takes.
    pub fn handles(name: &str) -> bool {
        VISUAL_PROPERTIES.contains(&name)
    }

    /// Sets a property by the name a layout file uses. `Ok(false)` says the name is not one of these, an `Err`
    /// that its value is wrong. `shown` is not handled here, see [`Ui::set_visual_property`](crate::Ui::set_visual_property).
    pub fn set_property(&mut self, name: &str, value: VisualValue<'_>) -> Result<bool, String> {
        match name {
            "scale" => self.scale = value.pair(name)?,
            "lift" => self.lift = value.number(name)?.max(0.0),
            "hover" => {
                self.hover = text_of(value, name).and_then(|t| {
                    HoverEffect::from_name(t).ok_or_else(|| {
                        format!("`hover` is none, grow, shrink, lift, nudge, pulse or glow, not `{t}`")
                    })
                })?
            }
            "hover_amount" => self.hover_amount = value.number(name)?,
            "hover_time" => self.hover_time = value.number(name)?.max(0.0),
            "intro" => {
                self.intro = text_of(value, name).and_then(|t| {
                    Intro::from_name(t)
                        .ok_or_else(|| format!("`intro` is none, pop, fade or slide, not `{t}`"))
                })?
            }
            "intro_time" => self.intro_time = value.number(name)?.max(0.0),
            "intro_delay" => self.intro_delay = value.number(name)?.max(0.0),
            "intro_offset" => self.intro_offset = value.pair(name)?,
            "intro_easing" => {
                self.intro_easing = match value {
                    VisualValue::Null => None,
                    other => Some(text_of(other, name).and_then(|t| {
                        easing_from_name(t).ok_or_else(|| format!("`{t}` is not an easing"))
                    })?),
                }
            }
            "slide" => {
                self.slide = text_of(value, name).and_then(|t| {
                    SlideDirection::from_name(t)
                        .ok_or_else(|| format!("`slide` is none, left, right, up or down, not `{t}`"))
                })?
            }
            "slide_as_unit" => self.slide_as_unit = value.flag(name)?,
            "slide_time" => self.slide_time = value.number(name)?.max(0.0),
            "resize" | "resizable" => {
                self.resizable = text_of(value, name).and_then(|t| {
                    ResizeEdges::from_names(t).ok_or_else(|| {
                        format!("`resize` names left, right, top, bottom, horizontal, vertical or all, not `{t}`")
                    })
                })?
            }
            "grip_size" => self.grip_size = value.number(name)?.max(0.0),
            "grip_reach" => self.grip_reach = value.number(name)?.max(0.0),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn text_of<'a>(value: VisualValue<'a>, name: &str) -> Result<&'a str, String> {
    match value {
        VisualValue::Text(text) => Ok(text),
        _ => Err(format!("`{name}` takes a name")),
    }
}
