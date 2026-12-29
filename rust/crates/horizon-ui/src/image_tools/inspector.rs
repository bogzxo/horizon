//! One image to look at closely, with what is known about it in the corners.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::{Filter, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::hdr::{EV_STEP, EV_STOP, HdrBuffer, HdrLook, HdrProbe, MAX_EV, MIN_EV, STRIPES};
use super::{ImageTool, REACH, paint_split, say_in_corner};
use crate::accessibility::{AccessNode, Role};
use crate::controls::Tool;
use crate::image_view::ImageView;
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

}

/// An [`ImageView`] with a zoom that also says what is known about the image: the pixel and the color under the pointer, its size,
/// its zoom, and the facts that the program gives, such as the format.
///
/// An HDR image has keys for its light as well. `[` and `]` change the exposure by a quarter of a stop and by a whole one with
/// Shift, `\` puts it back to 0. `T` goes on to the next tone map, `F` shows false colors, `Z` stripes over what an ordinary
/// screen can't show, and `S` shows the left part as such a screen does, from a line on that can be moved.
///
/// [`tools`](Self::tools) are the buttons for a toolbar that do the same.
#[derive(Default)]
pub struct ImageInspector {
    view: ImageView,
    facts: String,
    light: Option<Arc<HdrBuffer>>,
    look: HdrLook,
    is_splitting: bool,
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

    /// The buttons for a toolbar over the image. Those for the light are only there for an HDR image.
    #[must_use]
    pub fn tools(&self) -> Vec<Tool> {
        let light = if self.is_hdr() { &ImageTool::LIGHT[..] } else { &[] };
        let own = [ImageTool::Turn, ImageTool::Checks, ImageTool::Grid];
        let all = ImageTool::ZOOM.iter().chain(&own).chain(light);
        all.map(|tool| {
            let is_on = match tool {
                ImageTool::Checks => self.view.has_checks,
                ImageTool::Grid => self.view.has_grid,
                ImageTool::Exposure => self.look.ev.abs() > f32::EPSILON,
                ImageTool::Overlay(overlay) => self.has(*overlay),
                _ => false,
            };
            let button = tool.button(is_on);
            // These two say what is set now, and stay as wide as the longest of what they can say.
            match tool {
                ImageTool::Exposure => Tool { text: format!("{:+.2} EV", self.look.ev), among: &["+0.00 EV"], ..button },
                ImageTool::ToneMap => {
                    Tool { text: self.look.tone_map_name().to_owned(), among: &["Reinhard", "Linear"], ..button }
                }
                _ => button,
            }
        })
        .collect()
    }

    /// Does what a button of [`tools`](Self::tools) says while the control is at `bounds`. Gives what there is to say about it,
    /// such as `Exposure +0.25 EV, Reinhard`, for a status bar.
    pub fn press(&mut self, tool: ImageTool, bounds: Rect) -> Option<String> {
        let on = |is_on| if is_on { "on" } else { "off" };
        match tool {
            ImageTool::Turn => self.change_view(ImageView::turn),
            ImageTool::Checks => {
                self.view.has_checks = !self.view.has_checks;
                return Some(format!("Checkerboard {}", on(self.view.has_checks)));
            }
            ImageTool::Grid => {
                self.view.has_grid = !self.view.has_grid;
                return Some(format!("Pixel grid {}", on(self.view.has_grid)));
            }
            ImageTool::Darker | ImageTool::Brighter | ImageTool::Exposure => {
                match tool {
                    ImageTool::Darker => self.step_exposure(-1, false),
                    ImageTool::Brighter => self.step_exposure(1, false),
                    _ => self.change_look(|look| look.ev = 0.0),
                }
                let says = format!("Exposure {:+.2} EV, {}", self.look.ev, self.look.tone_map_name());
                return self.is_hdr().then_some(says);
            }
            ImageTool::ToneMap => {
                self.change_look(HdrLook::next_tone_map);
                return self.is_hdr().then(|| format!("Tone mapping: {}", self.look.tone_map_name()));
            }
            ImageTool::Overlay(overlay) => {
                return self.toggle(overlay).map(|is_on| format!("{} {}", overlay.name(), on(is_on)));
            }
            _ => self.view.with_view(bounds, |zoom, content, room| tool.change_zoom(zoom, content, room)),
        }
        None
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

    /// Where the line of a split is.
    fn split_at(&self, bounds: Rect) -> Option<f32> {
        let image = self.view.target_rect(bounds);
        self.look.split.map(|split| image.x + image.width * split)
    }

    fn holds_split(&self, bounds: Rect, point: Vec2) -> bool {
        let is_near = self.split_at(bounds).is_some_and(|x| (point.x - x).abs() <= REACH);
        is_near && bounds.contains(point) && self.view.target_rect(bounds).contains(point)
    }

    /// What is only there for an HDR image: its keys and the line of the split.
    fn event_of_light(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let point = pointer.position;
                match pointer.phase {
                    Phase::Down
                        if matches!(pointer.button, MouseButton::Left | MouseButton::Middle)
                            && self.holds_split(bounds, point) =>
                    {
                        self.is_splitting = true;
                        ctx.focus();
                        ctx.capture();
                    }
                    Phase::Move if self.is_splitting => {
                        let image = self.view.target_rect(bounds);
                        let split = (point.x - image.x) / image.width.max(1.0);
                        self.change_look(|look| look.split = Some(split.clamp(LEAST_SPLIT, 1.0 - LEAST_SPLIT)));
                        ctx.emit(Action::Changed);
                    }
                    Phase::Up | Phase::Cancel if self.is_splitting => {
                        self.is_splitting = false;
                        ctx.release();
                    }
                    _ => return false,
                }
            }
            InputEvent::Key { key, down: true, .. }
                if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt =>
            {
                let tool = match key {
                    Key::LeftBracket | Key::RightBracket if event.modifiers.shift => {
                        self.step_exposure(if *key == Key::LeftBracket { -1 } else { 1 }, true);
                        None
                    }
                    Key::LeftBracket => Some(ImageTool::Darker),
                    Key::RightBracket => Some(ImageTool::Brighter),
                    Key::BackSlash => Some(ImageTool::Exposure),
                    Key::T => Some(ImageTool::ToneMap),
                    Key::F => Some(ImageTool::Overlay(Overlay::FalseColor)),
                    Key::Z => Some(ImageTool::Overlay(Overlay::Zebras)),
                    Key::S => Some(ImageTool::Overlay(Overlay::Split)),
                    _ => return false,
                };
                if let Some(tool) = tool {
                    self.press(tool, bounds);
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
        if self.is_splitting || is_free && self.holds_split(bounds, point) {
            Some(Cursor::ResizeHorizontal)
        } else {
            self.view.cursor(bounds, point)
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.view.tick(ctx, dt);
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
        Some(
            AccessNode::new(Role::Image, "Image", bounds)
                .with_value(self.facts_line(bounds).unwrap_or_default())
                .describing(says.join(", ")),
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
        if let Some(x) = self.split_at(bounds) {
            let image = self.view.target_rect(bounds);
            let font = Font::ui();
            // Each half says what it is, as far as it is in sight.
            let halves = [("SDR", image.x, x, Origin::TopRight), ("HDR", x, image.right(), Origin::TopLeft)];
            ctx.canvas.clipped(bounds, |canvas| {
                for (name, from, to, corner) in halves {
                    if let Some(half) = Rect::new(from, image.y, to - from, image.height).intersection(bounds) {
                        say_in_corner(canvas, t, &font, half, &[name], corner);
                    }
                }
                paint_split(canvas, t, image, x);
            });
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
        let button = |view: &ImageInspector, tool: ImageTool| {
            let is_it = |button: &Tool| ImageTool::of(&Action::Custom(button.id.clone())) == Some(tool);
            view.tools().into_iter().find(is_it).unwrap()
        };
        let mut view = hdr();
        let plain = color(&view, 0);
        type_key(&mut view, Key::RightBracket);
        assert_eq!(button(&view, ImageTool::Exposure).text, "+0.25 EV");
        assert!(color(&view, 0)[0] > plain[0]);
        assert_eq!(view.press(ImageTool::Exposure, BOUNDS).as_deref(), Some("Exposure +0.00 EV, Reinhard"));
        assert_eq!((view.look().ev, color(&view, 0)), (0.0, plain));
        assert_eq!(view.press(ImageTool::ToneMap, BOUNDS).as_deref(), Some("Tone mapping: ACES"));
        assert_eq!(button(&view, ImageTool::ToneMap).text, "ACES");

        // Each key has a button that does the same.
        let keys = [Key::LeftBracket, Key::RightBracket, Key::T, Key::F, Key::Z, Key::S];
        let buttons = ImageTool::LIGHT.into_iter().filter(|tool| *tool != ImageTool::Exposure);
        for (tool, key) in buttons.zip(keys) {
            let (mut by_key, mut by_button) = (hdr(), hdr());
            type_key(&mut by_key, key);
            by_button.press(tool, BOUNDS);
            assert_ne!(by_key.look(), &HdrLook::default());
            assert_eq!(by_key.look(), by_button.look());
            let is_switch = matches!(tool, ImageTool::Overlay(_));
            assert_eq!(button(&by_key, tool).is_chosen, is_switch);
        }

        // Another image begins anew, and one that isn't HDR has no buttons for its light.
        view.show(Image::solid(horizon_core::Color::WHITE), "");
        assert!(!view.is_hdr());
        assert_eq!(view.tools().iter().map(|tool| tool.id.as_str()).collect::<Vec<_>>(), ["Fit", "1:1", "-", "+", "Rotate", "α", "Grid"]);
        assert_eq!(view.press(ImageTool::Brighter, BOUNDS), None);
        assert_eq!(view.look(), &HdrLook::default());
        assert_eq!(view.press(ImageTool::Grid, BOUNDS).as_deref(), Some("Pixel grid off"));
        assert!(!button(&view, ImageTool::Grid).is_chosen);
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
