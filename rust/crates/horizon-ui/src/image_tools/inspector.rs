//! One image to look at closely, with what is known about it in the corners.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::{Filter, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::hdr::{EV_STEP, EV_STOP, HdrBuffer, HdrLook, HdrProbe, MAX_EV, MIN_EV, STRIPES};
use super::{EDGE, REACH, paint_split, say_in_corner};
use crate::accessibility::{AccessNode, Role};
use crate::image_view::ImageView;
use crate::look::parts::{self, Face, Variant};
use crate::look::{State, height, space, text};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Widget};

/// The stripes over what is too bright move by so many pixels in a second.
const STRIPE_SPEED: f32 = 16.0;
/// In a larger image than this they stand still, because each step works out all of it.
const MOST_MOVED: u64 = 1 << 21;
/// The line of a split stays this far away from the edges.
const LEAST_SPLIT: f32 = 0.05;

/// What can be shown over the light of an HDR image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    /// Colors that stand for how bright each part is.
    FalseColor,
    /// Stripes over what an ordinary screen can't show.
    Zebras,
    /// The left part the way an ordinary screen shows it.
    Split,
}

impl Overlay {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::FalseColor => "False color",
            Self::Zebras => "Zebras",
            Self::Split => "Split",
        }
    }

    /// The key that switches it.
    const fn key(self) -> &'static str {
        match self {
            Self::FalseColor => "F",
            Self::Zebras => "Z",
            Self::Split => "S",
        }
    }
}

/// A button in the upper right corner of an HDR image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knob {
    Exposure,
    ToneMap,
    Overlay(Overlay),
}

const KNOBS: [Knob; 5] = [
    Knob::Exposure,
    Knob::ToneMap,
    Knob::Overlay(Overlay::FalseColor),
    Knob::Overlay(Overlay::Zebras),
    Knob::Overlay(Overlay::Split),
];

/// An [`ImageView`] with a zoom that also says what is known about the image: the pixel and the color under the pointer, its size,
/// its zoom, and the facts that the program gives, such as the format.
///
/// An HDR image has buttons for its light as well, and keys. `[` and `]` change the exposure by a quarter of a stop and by a
/// whole one with Shift, `\` puts it back to 0. `T` goes on to the next tone map, `F` shows false colors, `Z` stripes over
/// what an ordinary screen can't show, and `S` shows the left part as such a screen does, from a line on that can be moved.
#[derive(Default)]
pub struct ImageInspector {
    view: ImageView,
    facts: String,
    light: Option<Arc<HdrBuffer>>,
    look: HdrLook,
    is_splitting: bool,
    over: Option<Knob>,
    pressed: Option<Knob>,
}

impl ImageInspector {
    /// One without an image, which shows nothing.
    #[must_use]
    pub fn new() -> Self {
        Self { view: ImageView::new(None).with_zoom(), ..Self::default() }
    }

    /// Shows `image`, all of it and not turned. Nothing of how the last one was looked at is kept, except for the squares behind
    /// it and the lines between its pixels. `facts` stand before its size.
    pub fn show(&mut self, image: Image, facts: impl Into<String>) {
        self.show_nothing();
        self.view.set_image(Some(image));
        self.facts = facts.into();
    }

    /// The same for an HDR image, of which `image` is what `light` gives with the usual look.
    pub fn show_hdr(&mut self, light: Arc<HdrBuffer>, image: Image, facts: impl Into<String>) {
        self.show(image, facts);
        self.light = Some(light);
    }

    pub fn show_nothing(&mut self) {
        self.view.set_image(None);
        self.view.reset();
        *self = Self { view: std::mem::take(&mut self.view), ..Self::default() };
    }

    /// The image and how it is looked at.
    #[must_use]
    pub const fn view(&self) -> &ImageView {
        &self.view
    }

    /// Changes how the image is looked at, for the buttons of a toolbar.
    pub fn change_view<T>(&mut self, change: impl FnOnce(&mut ImageView) -> T) -> T {
        let said = change(&mut self.view);
        // The split goes from the left to the right in a turned image as well.
        if self.look.split.is_some() && self.look.turns != self.view.turns() {
            self.shade();
        }
        said
    }

    /// Whether it is an HDR image.
    #[must_use]
    pub const fn is_hdr(&self) -> bool {
        self.light.is_some()
    }

    /// How an HDR image is shown.
    #[must_use]
    pub const fn look(&self) -> &HdrLook {
        &self.look
    }

    /// Changes how an HDR image is shown. Nothing for any other.
    pub fn change_look(&mut self, change: impl FnOnce(&mut HdrLook)) {
        let before = self.look;
        change(&mut self.look);
        let is_finite = self.look.ev.is_finite();
        self.look.ev = if is_finite { self.look.ev.clamp(MIN_EV, MAX_EV) } else { 0.0 };
        if self.light.is_none() {
            self.look = before;
        } else if self.look != before {
            self.shade();
        }
    }

    /// Changes the exposure by `steps` quarters of a stop, or by whole ones.
    pub fn step_exposure(&mut self, steps: i32, is_whole: bool) {
        let step = if is_whole { EV_STOP } else { EV_STEP };
        self.change_look(|look| look.ev += step * steps as f32);
    }

    /// Switches `overlay`. Whether it is on now, `None` for an image that isn't HDR.
    pub fn toggle(&mut self, overlay: Overlay) -> Option<bool> {
        self.change_look(|look| match overlay {
            Overlay::FalseColor => look.false_color = !look.false_color,
            Overlay::Zebras => look.zebras = !look.zebras,
            Overlay::Split => look.split = if look.split.is_some() { None } else { Some(0.5) },
        });
        self.is_hdr().then(|| self.has(overlay))
    }

    #[must_use]
    pub const fn has(&self, overlay: Overlay) -> bool {
        match overlay {
            Overlay::FalseColor => self.look.false_color,
            Overlay::Zebras => self.look.zebras,
            Overlay::Split => self.look.split.is_some(),
        }
    }

    /// Works out what is shown of the light.
    fn shade(&mut self) {
        self.look.turns = self.view.turns();
        let filter = self.view.image().map_or(Filter::Linear, Image::filter);
        let shown = self.light.as_ref().and_then(|light| light.image(&self.look, filter).ok());
        if shown.is_some() {
            self.view.set_image(shown);
        }
    }

    /// What is known about the pixel under the pointer of an HDR image.
    #[must_use]
    pub fn probe(&self) -> Option<HdrProbe> {
        let (x, y) = self.view.pixel()?;
        self.light.as_ref()?.probe(x, y, &self.look)
    }

    /// Where the pointer is on the image, and the color there: `x 12, y 30   #1E90FF`, with the alpha in percent if one can see
    /// through it.
    fn pixel_line(&self) -> Option<String> {
        if let Some(probe) = self.probe() {
            return Some(probe.line());
        }
        let ((x, y), [red, green, blue, alpha]) = (self.view.pixel()?, self.view.color()?);
        let line = format!("x {x}, y {y}   #{red:02X}{green:02X}{blue:02X}");
        Some(if alpha == u8::MAX { line } else { format!("{line}   {:.0} %", f32::from(alpha) / 2.55) })
    }

    fn light_line(&self) -> Option<String> {
        let light = self.light.as_ref()?;
        Some(format!("{} · {:+.2} EV · {}", light.status(), self.look.ev, self.look.tone_map_name()))
    }

    /// The size and the zoom: `64 × 64   400%`. `None` without an image.
    #[must_use]
    pub fn size_line(&self, bounds: Rect) -> Option<String> {
        self.view.image()?;
        let size = self.view.content_size().as_uvec2();
        Some(format!("{} × {}   {}%", size.x, size.y, self.view.percent(bounds)))
    }

    /// The facts, the size and the zoom: `PNG · 3.4 KB · 64 × 64   400%`. `None` without an image.
    #[must_use]
    pub fn facts_line(&self, bounds: Rect) -> Option<String> {
        let size = self.size_line(bounds)?;
        Some(if self.facts.is_empty() { size } else { format!("{} · {size}", self.facts) })
    }

    fn label(&self, knob: Knob) -> String {
        match knob {
            Knob::Exposure => format!("{:+.2} EV", self.look.ev),
            Knob::ToneMap => self.look.tone_map_name().to_owned(),
            Knob::Overlay(overlay) => overlay.name().to_owned(),
        }
    }

    fn variant(&self, knob: Knob) -> Variant {
        match knob {
            Knob::Overlay(overlay) if self.has(overlay) => Variant::Chosen,
            Knob::Exposure if self.look.ev.abs() > f32::EPSILON => Variant::Chosen,
            Knob::ToneMap => Variant::Lit,
            _ => Variant::Ghost,
        }
    }

    /// Where the buttons for the light are. Those that there is no room for aren't there, the last ones stay.
    fn knobs(&self, bounds: Rect) -> Vec<(Knob, String, Rect)> {
        if !self.is_hdr() {
            return Vec::new();
        }
        let font = Font::ui();
        let mut right = bounds.right() - EDGE - space::TIGHT;
        let mut found = Vec::with_capacity(KNOBS.len());
        for knob in KNOBS.into_iter().rev() {
            let label = self.label(knob);
            let wide = parts::button_width(&font, Face::text(&label).at(text::SMALL), Variant::Ghost);
            if right - wide < bounds.x + EDGE + space::TIGHT {
                break;
            }
            right -= wide;
            found.push((knob, label, Rect::new(right, bounds.y + EDGE + space::TIGHT, wide, height::CHIP)));
            right -= space::HAIR;
        }
        found.reverse();
        found
    }

    fn knob_at(&self, bounds: Rect, point: Vec2) -> Option<Knob> {
        let mut knobs = self.knobs(bounds).into_iter();
        knobs.find(|(_, _, place)| place.contains(point)).map(|(knob, ..)| knob)
    }

    fn press(&mut self, knob: Knob) {
        match knob {
            Knob::Exposure => self.change_look(|look| look.ev = 0.0),
            Knob::ToneMap => self.change_look(HdrLook::next_tone_map),
            Knob::Overlay(overlay) => _ = self.toggle(overlay),
        }
    }

    /// Where the line of a split is.
    fn split_at(&self, bounds: Rect) -> Option<f32> {
        let image = self.view.target_rect(bounds);
        self.look.split.map(|split| image.x + image.width * split)
    }

    fn holds_split(&self, bounds: Rect, point: Vec2) -> bool {
        let is_near = self.split_at(bounds).is_some_and(|x| (point.x - x).abs() <= REACH);
        is_near && bounds.contains(point) && self.view.target_rect(bounds).contains(point)
    }

    /// What is only there for an HDR image: its buttons, its keys and the line of the split.
    fn event_of_light(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let point = pointer.position;
                match pointer.phase {
                    Phase::Down if matches!(pointer.button, MouseButton::Left | MouseButton::Middle) => {
                        self.pressed = self.knob_at(bounds, point);
                        self.is_splitting = self.pressed.is_none() && self.holds_split(bounds, point);
                        if self.pressed.is_none() && !self.is_splitting {
                            return false;
                        }
                        ctx.focus();
                        ctx.capture();
                    }
                    Phase::Move if self.is_splitting => {
                        let image = self.view.target_rect(bounds);
                        let split = (point.x - image.x) / image.width.max(1.0);
                        self.change_look(|look| look.split = Some(split.clamp(LEAST_SPLIT, 1.0 - LEAST_SPLIT)));
                        ctx.emit(Action::Changed);
                    }
                    Phase::Move => {
                        let over = self.knob_at(bounds, point);
                        if over != self.over {
                            self.over = over;
                            ctx.redraw();
                        }
                        return self.pressed.is_some();
                    }
                    Phase::Up | Phase::Cancel if self.is_splitting || self.pressed.is_some() => {
                        self.is_splitting = false;
                        ctx.release();
                        let over = self.knob_at(bounds, point).filter(|_| pointer.phase == Phase::Up);
                        if let Some(knob) = self.pressed.take().filter(|pressed| over == Some(*pressed)) {
                            self.press(knob);
                            ctx.emit(Action::Changed);
                        }
                    }
                    _ => return false,
                }
            }
            InputEvent::Key { key, down: true, .. }
                if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt =>
            {
                match key {
                    Key::LeftBracket => self.step_exposure(-1, event.modifiers.shift),
                    Key::RightBracket => self.step_exposure(1, event.modifiers.shift),
                    Key::BackSlash => self.press(Knob::Exposure),
                    Key::T => self.press(Knob::ToneMap),
                    Key::F => self.press(Knob::Overlay(Overlay::FalseColor)),
                    Key::Z => self.press(Knob::Overlay(Overlay::Zebras)),
                    Key::S => self.press(Knob::Overlay(Overlay::Split)),
                    _ => return false,
                }
                ctx.emit(Action::Changed);
            }
            _ => return false,
        }
        ctx.redraw();
        ctx.consume();
        true
    }
}

impl Widget for ImageInspector {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.view.measure(font, available)
    }

    fn focusable(&self) -> bool {
        self.view.focusable()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let is_free = !self.view.zoom.is_some_and(|zoom| zoom.is_held());
        if self.is_splitting || is_free && self.knob_at(bounds, point).is_none() && self.holds_split(bounds, point) {
            Some(Cursor::ResizeHorizontal)
        } else if is_free && self.knob_at(bounds, point).is_some() {
            Some(Cursor::Pointer)
        } else {
            self.view.cursor(bounds, point)
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.view.tick(ctx, dt);
        if !ctx.hovered && self.over.take().is_some() {
            ctx.redraw();
        }
        let speed = STRIPE_SPEED * Appearance::motion_speed();
        let size = |light: &Arc<HdrBuffer>| u64::from(light.width()) * u64::from(light.height());
        let is_moving = self.look.zebras && speed > 0.0 && self.light.as_ref().is_some_and(|it| size(it) <= MOST_MOVED);
        if is_moving && dt.is_finite() && dt > 0.0 {
            let before = self.look.zebra_phase;
            self.look.zebra_phase = (before + dt * speed) % STRIPES;
            // They are on whole pixels, so nothing is to be seen of less than one.
            if self.look.zebra_phase.floor() != before.floor() {
                self.shade();
                ctx.redraw();
            }
            ctx.redraw_after(1.0 / speed);
        }
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let lines = [self.pixel_line(), self.light_line()];
        let says: Vec<_> = lines.into_iter().flatten().collect();
        let knobs = self.knobs(bounds).into_iter().map(|(knob, label, place)| match knob {
            Knob::Overlay(overlay) => {
                AccessNode::new(Role::Switch, label, place).checked(self.has(overlay)).with_keys(overlay.key())
            }
            Knob::Exposure => AccessNode::new(Role::Button, "Exposure", place).with_value(label).with_keys("\\"),
            Knob::ToneMap => AccessNode::new(Role::Button, "Tone map", place).with_value(label).with_keys("T"),
        });
        Some(
            AccessNode::new(Role::Image, "Image", bounds)
                .with_value(self.facts_line(bounds).unwrap_or_default())
                .describing(says.join(", "))
                .with_children(knobs),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        if bounds.is_empty() {
            return;
        }
        ctx.canvas.fill_rect(bounds, t.background);
        let Some(facts) = self.facts_line(bounds) else {
            return;
        };
        self.view.paint(ctx);
        let font = Font::ui();
        if let Some(x) = self.split_at(bounds) {
            let image = self.view.target_rect(bounds);
            ctx.canvas.clipped(bounds, |canvas| paint_split(canvas, t, image, x));
        }
        let knobs = self.knobs(bounds);
        if let (Some((_, _, first)), Some((_, _, last))) = (knobs.first(), knobs.last()) {
            parts::plate(ctx.canvas, t, first.union(*last).expand(space::TIGHT));
        }
        for (knob, label, place) in &knobs {
            let state = match self.pressed {
                Some(pressed) if pressed == *knob && self.over == Some(*knob) => State::Pressed,
                None => State::over(self.over == Some(*knob)),
                Some(_) => State::Rest,
            };
            let face = Face::text(label).at(text::SMALL);
            parts::button(ctx.canvas, &font, t, *place, face, self.variant(*knob), state);
        }
        let lines = [self.pixel_line(), self.light_line(), Some(facts)];
        let lines: Vec<_> = lines.iter().flatten().map(String::as_str).collect();
        say_in_corner(ctx.canvas, t, &Font::mono(), bounds, &lines, Origin::BottomLeft);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if self.view.image().is_none() || !ctx.enabled || self.is_hdr() && self.event_of_light(ctx, event) {
            return;
        }
        self.change_view(|view| view.event(ctx, event));
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{Modifiers, Pointer, Scroll};

    use super::*;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 600.0, 400.0);

    /// A gray image, as bright at the left as at the right, and three times as bright as white.
    fn hdr() -> ImageInspector {
        let mut file = b"PF\n40 20\n-1.0\n".to_vec();
        file.extend((0..40 * 20 * 3).flat_map(|_| 3.0_f32.to_le_bytes()));
        let light = HdrBuffer::from_pfm(&file).unwrap();
        let image = light.image(&HdrLook::default(), Filter::Nearest).unwrap();
        let mut view = ImageInspector::new();
        view.show_hdr(Arc::new(light), image, "PFM · 9.4 KB");
        view
    }

    fn send(view: &mut ImageInspector, mouse: Vec2, event: InputEvent) -> Vec<Action> {
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, true, false, true, Font::ui());
        view.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse });
        ctx.take_actions()
    }

    fn click(view: &mut ImageInspector, at: Vec2) {
        for phase in [Phase::Move, Phase::Down, Phase::Up] {
            send(view, at, InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)));
        }
    }

    fn type_key(view: &mut ImageInspector, key: Key) {
        send(view, BOUNDS.center(), InputEvent::Key { key, down: true, repeat: false });
    }

    fn color(view: &ImageInspector, x: u32) -> [u8; 4] {
        view.view().image().unwrap().pixel(x, 0).unwrap()
    }

    #[test]
    fn it_says_what_is_known_about_an_image() {
        let mut view = ImageInspector::new();
        assert_eq!((view.facts_line(BOUNDS), view.focusable()), (None, false));
        view.show(Image::from_rgba(2, 1, vec![30, 144, 255, 255, 0, 0, 0, 51], Filter::Nearest).unwrap(), "PNG · 812 B");
        assert_eq!(view.facts_line(BOUNDS).as_deref(), Some("PNG · 812 B · 2 × 1   100%"));
        assert_eq!(view.pixel_line(), None);
        let image = view.view().target_rect(BOUNDS);
        let mut line_at = |x: f32| {
            let at = Vec2::new(image.x + x, image.center().y);
            send(&mut view, at, InputEvent::Pointer(Pointer::mouse(Phase::Move, at, MouseButton::Left)));
            view.pixel_line().unwrap()
        };
        assert_eq!(line_at(0.5), "x 0, y 0   #1E90FF");
        assert_eq!(line_at(1.5), "x 1, y 0   #000000   20 %");

        // It has no light of its own, so nothing answers to the keys for that.
        type_key(&mut view, Key::S);
        assert_eq!((view.toggle(Overlay::Split), view.look()), (None, &HdrLook::default()));
        let node = view.access_node(BOUNDS).unwrap();
        assert_eq!((node.role, node.value.as_str()), (Role::Image, "PNG · 812 B · 2 × 1   100%"));
        assert!(node.children.is_empty());
    }

    #[test]
    fn the_light_of_an_hdr_image_is_changed_with_keys_and_with_buttons() {
        let mut view = hdr();
        let plain = color(&view, 0);
        type_key(&mut view, Key::RightBracket);
        assert_eq!(view.label(Knob::Exposure), "+0.25 EV");
        assert!(color(&view, 0)[0] > plain[0]);

        // Each key has a button that does the same.
        let place = |view: &ImageInspector, knob: Knob| {
            let knobs = view.knobs(BOUNDS);
            knobs.iter().find(|(it, ..)| *it == knob).unwrap().2.center()
        };
        let at = place(&view, Knob::Exposure);
        click(&mut view, at);
        assert_eq!((view.look().ev, color(&view, 0)), (0.0, plain));
        for (knob, key) in KNOBS.into_iter().skip(1).zip([Key::T, Key::F, Key::Z, Key::S]) {
            let (mut by_key, mut by_button) = (hdr(), hdr());
            type_key(&mut by_key, key);
            let at = place(&by_button, knob);
            click(&mut by_button, at);
            assert_ne!(by_key.look(), &HdrLook::default());
            assert_eq!(by_key.look(), by_button.look());
        }

        // Another image begins anew.
        view.show(Image::solid(horizon_core::Color::WHITE), "");
        assert!(!view.is_hdr() && view.knobs(BOUNDS).is_empty());
    }

    #[test]
    fn the_line_of_a_split_is_moved_and_stays_upright_when_the_image_is_turned() {
        let mut view = hdr();
        type_key(&mut view, Key::S);
        assert_eq!([color(&view, 19)[0], color(&view, 20)[0]].map(|red| red == 255), [true, false]);

        let image = view.view().target_rect(BOUNDS);
        let drag = |view: &mut ImageInspector, phase, x: f32| {
            let at = Vec2::new(x, image.center().y);
            send(view, at, InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)))
        };
        drag(&mut view, Phase::Down, image.center().x + 3.0);
        assert_eq!(drag(&mut view, Phase::Move, image.x + image.width * 0.25), [Action::Changed]);
        drag(&mut view, Phase::Up, image.x);
        assert_eq!((view.look().split, view.view().target_rect(BOUNDS)), (Some(0.25), image));
        assert_eq!([color(&view, 9)[0], color(&view, 10)[0]].map(|red| red == 255), [true, false]);

        // Turned clockwise, its foot is at the left.
        type_key(&mut view, Key::R);
        let at = |view: &ImageInspector, y| view.view().image().unwrap().pixel(0, y).unwrap()[0] == 255;
        assert_eq!([at(&view, 0), at(&view, 14), at(&view, 15), at(&view, 19)], [false, false, true, true]);
    }

    #[test]
    fn stripes_move_over_what_is_too_bright() {
        let mut view = hdr();
        view.toggle(Overlay::Zebras);
        let row = |view: &ImageInspector| -> Vec<_> { (0..16).map(|x| color(view, x)[1] == 0).collect() };
        let before = row(&view);
        assert_eq!(before.iter().filter(|striped| **striped).count(), 8);
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, true, false, true, Font::ui());
        view.tick(&mut ctx, 0.5 / STRIPE_SPEED);
        assert_eq!(row(&view), before);
        view.tick(&mut ctx, 0.75 / STRIPE_SPEED);
        assert_eq!(row(&view)[..15], before[1..]);
    }

    #[test]
    fn what_is_done_to_the_image_itself_goes_to_its_zoom() {
        let mut view = hdr();
        let notch = InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 3.0)));
        assert_eq!(send(&mut view, BOUNDS.center(), notch), [Action::Changed]);
        assert_eq!(view.size_line(BOUNDS).as_deref(), Some("40 × 20   125%"));
        view.change_view(|view| view.with_view(BOUNDS, |zoom, _, _| zoom.fit()));
        assert_eq!(view.size_line(BOUNDS).as_deref(), Some("40 × 20   100%"));
        view.show_nothing();
        assert_eq!(view.size_line(BOUNDS), None);
    }
}
