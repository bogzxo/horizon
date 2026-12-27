//! Images: one that stands in a layout, and one to look at closely.
//!
//! [`ImageView`] shows an image or a part of it, fitted, stretched with nine slices or mirrored. With a [`Zoom`] it is one to
//! look at. The wheel and a pinch zoom at the pointer, dragging and the arrow keys move it, and a double click goes between
//! the whole image and its real size. [`Zoom`] works by itself too, for a control that shows more than one image.

use std::cell::RefCell;

use glam::Vec2;
use horizon_core::{Color, Insets, Origin, Rect};
use horizon_graphics::{Canvas, Filter, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, NOTCH_POINTS, Phase, Scroll, ScrollUnit};

use crate::display::{disabled_color, place_rect};
use crate::look::{line, space};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// As far as an image is zoomed in, in pixels of the interface for one of its own.
pub const MOST: f32 = 32.0;
/// As far as it is zoomed out.
pub const LEAST: f32 = 0.05;
/// What a notch of the wheel and the keys for it zoom by.
pub const STEP: f32 = 1.25;
/// How far an arrow key moves an image.
pub const KEY_MOVE: f32 = 40.0;
/// From here on the pixels of an image have hard edges, even if it is drawn smoothly from further away.
pub const SHARP_FROM: f32 = 4.0;
/// From here on there are lines between its pixels.
pub const GRID_FROM: f32 = 8.0;
/// So much of an image stays in sight, however far it is moved.
const KEPT: f32 = 48.0;
const CHECK: f32 = 16.0;
const DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DOUBLE_CLICK_REACH: f32 = 6.0;

/// How an image or content rectangle scales to fit a destination container.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageFit {
    /// Preserve aspect ratio and fit entirely inside bounds.
    #[default]
    Contain,
    /// Preserve aspect ratio and cover the entire bounds (may clip).
    Cover,
    /// Stretch non-uniformly to fill bounds.
    Stretch,
    /// Draw at intrinsic 1:1 size, aligned inside bounds.
    Center,
    /// Like `Contain`, but never scales larger than intrinsic size.
    ScaleDown,
}

impl ImageFit {
    /// Computes the fitted target rectangle for `content` inside `bounds`.
    #[must_use]
    pub fn fit_rect(self, content: Vec2, bounds: Rect, align: Origin) -> Rect {
        if content.x <= 0.0 || content.y <= 0.0 || bounds.is_empty() {
            return Rect::ZERO;
        }
        let scale = bounds.size() / content;
        let size = match self {
            Self::Stretch => bounds.size(),
            Self::Center => content,
            Self::Contain => content * scale.min_element(),
            Self::Cover => content * scale.max_element(),
            Self::ScaleDown => content * scale.min_element().min(1.0),
        };
        place_rect(size, bounds, align)
    }
}

/// How an image sits in its room: all of it in sight, or zoomed and moved. A small one is never enlarged by itself.
///
/// `content` is the size of the image and `room` the place it is looked at in, everywhere in here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zoom {
    /// Pixels of the interface for one of the image, 0 while all of it is in sight.
    scale: f32,
    /// From the middle of the room to that of the image.
    offset: Vec2,
    /// Where the pointer was last while it drags.
    held: Option<Vec2>,
    last_down: Option<(f64, Vec2)>,
}

impl Zoom {
    /// All of the image in sight, in the middle.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the image goes along with its room, in place of having a zoom that somebody chose.
    #[must_use]
    pub fn is_fitted(&self) -> bool {
        self.scale <= 0.0
    }

    #[must_use]
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Pixels of the interface for one of the image.
    #[must_use]
    pub fn scale(&self, content: Vec2, room: Vec2) -> f32 {
        if !self.is_fitted() {
            return self.scale;
        }
        let is_usual = |size: Vec2| size.is_finite() && size.min_element() > 0.0;
        if is_usual(content) && is_usual(room) {
            (room / content).min_element().min(1.0)
        } else {
            1.0
        }
    }

    /// The zoom in whole percent.
    #[must_use]
    pub fn percent(&self, content: Vec2, room: Vec2) -> u32 {
        (self.scale(content, room) * 100.0).round() as u32
    }

    /// Where the image is drawn. At its real size it begins at a whole pixel, or all of it would be blurred.
    #[must_use]
    pub fn image_rect(&self, content: Vec2, room: Rect) -> Rect {
        let scale = self.scale(content, room.size());
        let size = content * scale;
        let corner = room.center() + self.offset - size * 0.5;
        let is_real_size = (scale - 1.0).abs() < f32::EPSILON;
        Rect::from_min_size(if is_real_size { corner.round() } else { corner }, size)
    }

    pub fn fit(&mut self) {
        (self.scale, self.offset) = (0.0, Vec2::ZERO);
    }

    /// A pixel of the image for one of the interface, in the middle.
    pub fn real_size(&mut self) {
        (self.scale, self.offset) = (1.0, Vec2::ZERO);
    }

    /// As large as it takes to leave nothing of the room empty.
    pub fn cover(&mut self, content: Vec2, room: Vec2) {
        let scale = (room / content).max_element();
        if scale.is_finite() && scale > 0.0 {
            (self.scale, self.offset) = (scale.clamp(LEAST, MOST), Vec2::ZERO);
        }
    }

    /// Zooms by `factor`. What is at `at`, a point seen from the middle of the room, stays there.
    pub fn zoom_by(&mut self, factor: f32, at: Vec2, content: Vec2, room: Vec2) {
        if factor.is_finite() && factor > 0.0 {
            let was = self.scale(content, room);
            self.scale = (was * factor).clamp(LEAST, MOST);
            self.offset = at - (at - self.offset) * (self.scale / was);
            self.keep_in_sight(content, room);
        }
    }

    pub fn move_by(&mut self, delta: Vec2, content: Vec2, room: Vec2) {
        self.offset += delta;
        self.keep_in_sight(content, room);
    }

    /// Between the whole image and its real size, for a double click at `at`, seen from the middle of the room.
    pub fn switch(&mut self, at: Vec2, content: Vec2, room: Vec2) {
        if (self.scale - 1.0).abs() < 0.01 {
            self.fit();
        } else {
            self.zoom_by(1.0 / self.scale(content, room), at, content, room);
            self.scale = 1.0;
        }
    }

    fn keep_in_sight(&mut self, content: Vec2, room: Vec2) {
        let size = content * self.scale(content, room);
        let most = ((room + size) * 0.5 - size.min(room).min(Vec2::splat(KEPT))).max(Vec2::ZERO);
        self.offset = self.offset.clamp(-most, most);
    }

    /// The keys for zooming and moving: `+`, `-`, `0` for the whole image, `1` for its real size, and the arrows. `false`
    /// for any other.
    pub fn key(&mut self, key: &Key, content: Vec2, room: Vec2) -> bool {
        match key {
            Key::Equal | Key::KeypadAdd => self.zoom_by(STEP, Vec2::ZERO, content, room),
            Key::Minus | Key::KeypadSubtract => self.zoom_by(1.0 / STEP, Vec2::ZERO, content, room),
            Key::Number0 | Key::Keypad0 => self.fit(),
            Key::Number1 | Key::Keypad1 => self.real_size(),
            Key::Left => self.move_by(Vec2::new(KEY_MOVE, 0.0), content, room),
            Key::Right => self.move_by(Vec2::new(-KEY_MOVE, 0.0), content, room),
            Key::Up => self.move_by(Vec2::new(0.0, KEY_MOVE), content, room),
            Key::Down => self.move_by(Vec2::new(0.0, -KEY_MOVE), content, room),
            _ => return false,
        }
        true
    }

    /// Takes what a pointer, a trackpad and the keyboard do with an image in `room`, a part of the bounds of the control. Says
    /// whether it was meant for the zoom. When something changed it reports [`Action::Changed`].
    pub fn event(&mut self, ctx: &mut EventCtx, event: &Event, content: Vec2, room: Rect) -> bool {
        let at = event.mouse - room.center();
        let is_over = ctx.bounds.contains(event.mouse);
        let before = (self.scale, self.offset);
        match &event.event {
            InputEvent::Scroll(scroll) if is_over && !scroll.glides() => {
                let Some(factor) = wheel_factor(scroll, room.size()) else {
                    return false;
                };
                self.zoom_by(factor, at, content, room.size());
            }
            InputEvent::Magnify(amount) if is_over => {
                self.zoom_by((1.0 + amount).clamp(0.25, 4.0), at, content, room.size());
            }
            InputEvent::SmartMagnify if is_over => self.switch(at, content, room.size()),
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down
                    if matches!(pointer.button, MouseButton::Left | MouseButton::Middle)
                        && is_over =>
                {
                    ctx.focus();
                    ctx.capture();
                    let is_second = self.last_down.take().is_some_and(|(time, place)| {
                        event.time - time < DOUBLE_CLICK_SECONDS
                            && place.distance(pointer.position) < DOUBLE_CLICK_REACH
                    });
                    if is_second {
                        self.switch(at, content, room.size());
                    } else {
                        self.last_down = Some((event.time, pointer.position));
                    }
                    self.held = Some(pointer.position);
                }
                Phase::Move => {
                    let Some(last) = self.held.replace(pointer.position) else {
                        self.held = None;
                        return false;
                    };
                    self.move_by(pointer.position - last, content, room.size());
                }
                Phase::Up | Phase::Cancel if self.held.take().is_some() => ctx.release(),
                _ => return false,
            },
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt => {
                if !self.key(key, content, room.size()) {
                    return false;
                }
            }
            _ => return false,
        }
        if (self.scale, self.offset) != before {
            ctx.emit(Action::Changed);
        }
        ctx.redraw();
        ctx.consume();
        true
    }
}

/// What a turn of the wheel zooms by. A trackpad says parts of a notch, which count as such.
fn wheel_factor(scroll: &Scroll, room: Vec2) -> Option<f32> {
    let notches = scroll.pixels(room).y / NOTCH_POINTS;
    let is_turned = notches.abs() > f32::EPSILON;
    is_turned.then(|| {
        STEP.powf(if scroll.unit == ScrollUnit::Pixels {
            notches
        } else {
            notches.signum()
        })
    })
}

/// `bounds` with `padding` kept free along its edges, unless that leaves nothing.
#[must_use]
pub fn room_in(bounds: Rect, padding: f32) -> Rect {
    let room = bounds.inset(Insets::all(padding.max(0.0)));
    if room.is_empty() { bounds } else { room }
}

/// The two colors of the squares behind an image that one can see through.
#[must_use]
pub fn check_colors(theme: &Theme) -> [Color; 2] {
    let (light, dark) = if theme.is_dark() {
        (0.18, 0.13)
    } else {
        (0.9, 0.8)
    };
    [light, dark].map(|gray| Color::rgb(gray, gray, gray))
}

/// Squares behind `image`, as far as it is in `view`. They go along when it is moved.
pub fn paint_checks(canvas: &mut Canvas, image: Rect, view: Rect, [light, dark]: [Color; 2]) {
    let Some(seen) = image.intersection(view) else {
        return;
    };
    canvas.fill_rect(seen, light);
    let first = ((seen.min() - image.min()) / CHECK).floor().as_ivec2();
    let last = ((seen.max() - image.min()) / CHECK).ceil().as_ivec2();
    for row in first.y..last.y {
        for column in (first.x..last.x).filter(|column| (row + column) % 2 != 0) {
            let corner = image.min() + Vec2::new(column as f32, row as f32) * CHECK;
            if let Some(square) = Rect::from_min_size(corner, Vec2::splat(CHECK)).intersection(seen)
            {
                canvas.fill_rect(square, dark);
            }
        }
    }
}

/// Lines between the pixels of `image`, whose size is `content`, as far as it is in `view`.
pub fn paint_grid(canvas: &mut Canvas, image: Rect, view: Rect, content: Vec2) {
    let Some(seen) = image.intersection(view) else {
        return;
    };
    let ink = Color::BLACK.with_alpha(0.35);
    let scale = image.width / content.x.max(1.0);
    let first = ((seen.min() - image.min()) / scale).ceil().as_uvec2();
    let last = ((seen.max() - image.min()) / scale)
        .floor()
        .min(content)
        .as_uvec2();
    for column in first.x..=last.x {
        let x = (image.x + column as f32 * scale).round();
        canvas.fill_rect(Rect::new(x, seen.y, line::THIN, seen.height), ink);
    }
    for row in first.y..=last.y {
        let y = (image.y + row as f32 * scale).round();
        canvas.fill_rect(Rect::new(seen.x, y, seen.width, line::THIN), ink);
    }
}

/// Shows an image or a part of it, with nine slices or mirrored if need be, and with a [`Zoom`] to look at closely.
///
/// One with a zoom takes more keys: `C` fills the room, `R` turns by a quarter, `B` shows squares behind what one can see
/// through, and `G` shows or hides the lines between pixels.
pub struct ImageView {
    image: Option<Image>,
    pub source: Option<Rect>,
    pub fit: ImageFit,
    pub align: Origin,
    pub tint: Color,
    pub nine_slice: Option<Insets>,
    pub mirrored: bool,
    pub background: Option<Color>,
    pub border: Option<Color>,
    /// With one the image can be looked at closely. It is fitted by the zoom then, and `fit` and `align` say nothing.
    pub zoom: Option<Zoom>,
    /// The room that is kept free around an image with a zoom.
    pub padding: f32,
    pub has_checks: bool,
    /// Lines between the pixels from [`GRID_FROM`] on.
    pub has_grid: bool,
    /// Quarters clockwise.
    turns: u8,
    turned: Option<Image>,
    /// An image, its revision, and the same one with hard edges.
    sharp: RefCell<Option<(Image, u64, Image)>>,
    pixel: Option<(u32, u32)>,
}

impl Default for ImageView {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ImageView {
    #[must_use]
    pub fn new(image: Option<Image>) -> Self {
        Self {
            image,
            source: None,
            fit: ImageFit::Contain,
            align: Origin::Center,
            tint: Color::WHITE,
            nine_slice: None,
            mirrored: false,
            background: None,
            border: None,
            zoom: None,
            padding: 0.0,
            has_checks: false,
            has_grid: true,
            turns: 0,
            turned: None,
            sharp: RefCell::new(None),
            pixel: None,
        }
    }

    #[must_use]
    pub fn from_image(image: Image) -> Self {
        Self::new(Some(image))
    }

    #[must_use]
    pub fn with_fit(mut self, fit: ImageFit) -> Self {
        self.fit = fit;
        self
    }

    #[must_use]
    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    /// One to look at closely, with some room around it.
    #[must_use]
    pub fn with_zoom(mut self) -> Self {
        self.zoom = Some(Zoom::new());
        self.padding = space::APART;
        self
    }

    /// The image as it is, without its turns.
    #[must_use]
    pub fn image(&self) -> Option<&Image> {
        self.image.as_ref()
    }

    /// Shows another image. The zoom and the turns stay, because it may be the same one after a change. [`Self::reset`]
    /// takes them back.
    pub fn set_image(&mut self, image: Option<Image>) {
        self.pixel = self
            .pixel
            .filter(|&(x, y)| image.as_ref().is_some_and(|new| new.pixel(x, y).is_some()));
        self.image = image;
        self.turn_to(self.turns);
    }

    /// All of the image in sight again, and not turned.
    pub fn reset(&mut self) {
        self.turn_to(0);
        if let Some(zoom) = &mut self.zoom {
            *zoom = Zoom::new();
        }
    }

    /// How many quarters the image is turned clockwise, 0 to 3.
    #[must_use]
    pub fn turns(&self) -> u8 {
        self.turns
    }

    /// Turns the image by a quarter clockwise, and shows all of it.
    pub fn turn(&mut self) {
        self.turn_to(self.turns + 1);
        if let Some(zoom) = &mut self.zoom {
            zoom.fit();
        }
    }

    fn turn_to(&mut self, turns: u8) {
        self.turns = turns % 4;
        self.turned = None;
        for _ in 0..self.turns {
            self.turned = self.shown().map(Image::quarter_turned);
        }
    }

    fn shown(&self) -> Option<&Image> {
        self.turned.as_ref().or(self.image.as_ref())
    }

    /// The size of what is shown, in pixels of the image.
    #[must_use]
    pub fn content_size(&self) -> Vec2 {
        match self.source {
            Some(source) => source.size().abs(),
            None => self.shown().map_or(Vec2::splat(64.0), Image::size),
        }
    }

    /// The part of `bounds` that a zoom takes for its room.
    #[must_use]
    pub fn room(&self, bounds: Rect) -> Rect {
        room_in(bounds, self.padding)
    }

    /// Where the image is drawn within `bounds`.
    #[must_use]
    pub fn target_rect(&self, bounds: Rect) -> Rect {
        match &self.zoom {
            Some(zoom) => zoom.image_rect(self.content_size(), self.room(bounds)),
            None => self.fit.fit_rect(self.content_size(), bounds, self.align),
        }
    }

    /// Calls `change` with the zoom, the size of the image and that of its room, for the buttons of a toolbar.
    pub fn with_view(&mut self, bounds: Rect, change: impl FnOnce(&mut Zoom, Vec2, Vec2)) {
        let (content, room) = (self.content_size(), self.room(bounds).size());
        if let Some(zoom) = &mut self.zoom {
            change(zoom, content, room);
        }
    }

    /// The zoom in whole percent.
    #[must_use]
    pub fn percent(&self, bounds: Rect) -> u32 {
        let zoom = self.zoom.unwrap_or_default();
        zoom.percent(self.content_size(), self.room(bounds).size())
    }

    /// The pixel under the pointer, as it is counted in the image before any turn. For one with a zoom.
    #[must_use]
    pub fn pixel(&self) -> Option<(u32, u32)> {
        self.pixel
    }

    /// The color of the pixel under the pointer: red, green, blue and alpha.
    #[must_use]
    pub fn color(&self) -> Option<[u8; 4]> {
        let (x, y) = self.pixel?;
        self.image.as_ref()?.pixel(x, y)
    }

    /// The pixel at `point`, as it is counted in the image before any turn.
    #[must_use]
    pub fn pixel_at(&self, bounds: Rect, point: Vec2) -> Option<(u32, u32)> {
        let shown = self.shown()?;
        let target = self.target_rect(bounds);
        if target.is_empty() || !target.contains(point) || !bounds.contains(point) {
            return None;
        }
        let content = self.content_size();
        let mut at = (point - target.min()) / target.size() * content;
        if self.mirrored {
            at.x = content.x - at.x;
        }
        at += self.source.map_or(Vec2::ZERO, |source| source.min());
        let (mut wide, mut high) = (shown.width(), shown.height());
        let (mut x, mut y) = (
            (at.x.max(0.0) as u32).min(wide - 1),
            (at.y.max(0.0) as u32).min(high - 1),
        );
        for _ in 0..self.turns {
            (x, y) = (y, wide - 1 - x);
            (wide, high) = (high, wide);
        }
        Some((x, y))
    }

    /// The image as it is drawn at `scale`: from close by its pixels have hard edges.
    fn drawn(&self, scale: f32) -> Option<Image> {
        let shown = self.shown()?;
        if self.zoom.is_none() || scale < SHARP_FROM || shown.filter() == Filter::Nearest {
            return Some(shown.clone());
        }
        let mut sharp = self.sharp.borrow_mut();
        let is_of = |(of, revision, _): &(Image, u64, Image)| {
            of.is_same(shown) && *revision == shown.revision()
        };
        if !sharp.as_ref().is_some_and(is_of) {
            *sharp = Some((
                shown.clone(),
                shown.revision(),
                shown.with_filter(Filter::Nearest),
            ));
        }
        sharp.as_ref().map(|(_, _, sharp)| sharp.clone())
    }

    fn paint_image(&self, canvas: &mut Canvas, image: &Image, target: Rect, tint: Color) {
        let mut source = self
            .source
            .unwrap_or_else(|| Rect::from_min_size(Vec2::ZERO, image.size()));
        if self.mirrored {
            source = Rect::new(source.right(), source.y, -source.width, source.height);
        }
        if let Some(border) = self.nine_slice {
            canvas.nine_slice(image, source, target, border, tint);
        } else if self.source.is_some() || self.mirrored {
            canvas.sprite(image, source, target, tint);
        } else {
            canvas.image(image, target, tint);
        }
    }

    /// The keys that a zoom doesn't know.
    fn key(&mut self, key: &Key, bounds: Rect) -> bool {
        match key {
            Key::C => self.with_view(bounds, Zoom::cover),
            Key::R => self.turn(),
            Key::B => self.has_checks = !self.has_checks,
            Key::G => self.has_grid = !self.has_grid,
            _ => return false,
        }
        true
    }
}

impl Widget for ImageView {
    fn hit_test_visible(&self) -> bool {
        self.zoom.is_some()
    }

    fn focusable(&self) -> bool {
        self.zoom.is_some() && self.image.is_some()
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.content_size()
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        let zoom = self.zoom.as_ref().filter(|_| self.image.is_some())?;
        Some(if zoom.is_held() {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, theme) = (ctx.bounds, ctx.theme);
        if bounds.is_empty() {
            return;
        }
        if let Some(background) = self.background {
            ctx.canvas.fill_rect(bounds, background);
        }
        let target = self.target_rect(bounds);
        let content = self.content_size();
        let scale = target.width / content.x.max(1.0);
        let tint = disabled_color(self.tint, ctx.enabled);
        ctx.canvas
            .clipped(bounds, |canvas| match self.drawn(scale) {
                Some(image) => {
                    if self.has_checks {
                        paint_checks(canvas, target, bounds, check_colors(theme));
                    }
                    self.paint_image(canvas, &image, target, tint);
                    if self.zoom.is_some() {
                        canvas.stroke_rect(target, 0.0, line::THIN, theme.line());
                        if self.has_grid && scale >= GRID_FROM {
                            paint_grid(canvas, target, bounds, content);
                        }
                    }
                }
                // A cross says that an image is missing. A place to look at one closely is empty without it.
                None if self.zoom.is_none() => {
                    let place = bounds.inset(Insets::all(4.0));
                    canvas.fill_rect(place, theme.filled());
                    canvas.line(place.min(), place.max(), line::THIN, theme.line());
                    let (from, to) = (
                        Vec2::new(place.right(), place.y),
                        Vec2::new(place.x, place.bottom()),
                    );
                    canvas.line(from, to, line::THIN, theme.line());
                }
                None => {}
            });
        if let Some(border) = self.border {
            ctx.canvas.stroke_rect(bounds, 0.0, line::THIN, border);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.image.is_none() {
            return;
        }
        let (content, room) = (self.content_size(), self.room(ctx.bounds));
        let Some(zoom) = &mut self.zoom else {
            return;
        };
        let is_done = zoom.event(ctx, event, content, room);
        if !is_done
            && let InputEvent::Key {
                key, down: true, ..
            } = &event.event
            && ctx.focused
            && !event.modifiers.primary()
            && !event.modifiers.alt
            && self.key(key, ctx.bounds)
        {
            ctx.emit(Action::Changed);
            ctx.redraw();
            ctx.consume();
        }
        let pixel = self.pixel_at(ctx.bounds, event.mouse);
        if pixel != self.pixel {
            self.pixel = pixel;
            ctx.redraw();
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.pixel.take().is_some() {
            ctx.redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{Modifiers, Pointer};

    use super::*;

    const ROOM: Vec2 = Vec2::new(400.0, 300.0);
    const LARGE: Vec2 = Vec2::new(1600.0, 600.0);

    /// An image whose pixels say in red and green where they are.
    fn image(wide: u32, high: u32, filter: Filter) -> Image {
        let pixels =
            (0..high).flat_map(|y| (0..wide).flat_map(move |x| [x as u8, y as u8, 7, 255]));
        Image::from_rgba(wide, high, pixels.collect::<Vec<_>>(), filter).unwrap()
    }

    fn view(wide: u32, high: u32) -> ImageView {
        let mut view = ImageView::from_image(image(wide, high, Filter::Linear)).with_zoom();
        view.padding = 0.0;
        view
    }

    fn send(view: &mut ImageView, time: f64, mouse: Vec2, event: InputEvent) -> Vec<Action> {
        let bounds = Rect::from_min_size(Vec2::ZERO, ROOM);
        let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
        view.event(
            &mut ctx,
            &Event {
                time,
                event,
                modifiers: Modifiers::default(),
                mouse,
            },
        );
        ctx.take_actions()
    }

    fn pointer(phase: Phase, position: Vec2) -> InputEvent {
        InputEvent::Pointer(Pointer::mouse(phase, position, MouseButton::Left))
    }

    #[test]
    fn a_large_image_is_fitted_and_a_small_one_keeps_its_size() {
        let zoom = Zoom::new();
        assert_eq!(zoom.scale(LARGE, ROOM), 0.25);
        assert_eq!(zoom.percent(LARGE, ROOM), 25);
        assert_eq!(zoom.scale(Vec2::splat(16.0), ROOM), 1.0);
        assert_eq!(
            zoom.image_rect(LARGE, Rect::from_min_size(Vec2::ZERO, ROOM)),
            Rect::new(0.0, 75.0, 400.0, 150.0)
        );
        for odd in [Vec2::ZERO, Vec2::new(f32::NAN, 1.0), Vec2::new(-1.0, 4.0)] {
            assert_eq!(zoom.scale(odd, ROOM), 1.0);
        }
    }

    #[test]
    fn what_is_under_the_pointer_stays_there() {
        let mut zoom = Zoom::new();
        let room = Rect::from_min_size(Vec2::new(30.0, 10.0), ROOM);
        let at = Vec2::new(90.0, -20.0);
        let on_image = |zoom: &Zoom| {
            let image = zoom.image_rect(LARGE, room);
            (room.center() + at - image.min()) / image.width
        };
        let before = on_image(&zoom);
        for factor in [2.0, 1.25, 0.8, 3.0] {
            zoom.zoom_by(factor, at, LARGE, ROOM);
            assert!(
                on_image(&zoom).abs_diff_eq(before, 0.002),
                "{} and {before}",
                on_image(&zoom)
            );
        }
        zoom.zoom_by(1e6, at, LARGE, ROOM);
        assert_eq!(zoom.scale(LARGE, ROOM), MOST);
        zoom.zoom_by(1e-9, at, LARGE, ROOM);
        assert_eq!(zoom.scale(LARGE, ROOM), LEAST);
        zoom.zoom_by(f32::NAN, at, LARGE, ROOM);
        assert_eq!(zoom.scale(LARGE, ROOM), LEAST);
    }

    #[test]
    fn an_image_cannot_be_lost_out_of_sight() {
        let room = Rect::from_min_size(Vec2::ZERO, ROOM);
        for (content, seen) in [(LARGE, KEPT), (Vec2::splat(16.0), 16.0)] {
            let mut zoom = Zoom::new();
            zoom.move_by(Vec2::new(1e5, -1e5), content, ROOM);
            let left = zoom.image_rect(content, room).intersection(room).unwrap();
            assert!(
                (left.size() - Vec2::splat(seen)).abs().max_element() <= 1.0,
                "{left:?}"
            );
        }
    }

    #[test]
    fn a_double_click_shows_the_place_at_its_real_size_and_goes_back() {
        let mut view = view(1600, 600);
        let at = Vec2::new(300.0, 160.0);
        let click = |view: &mut ImageView, time: f64| {
            send(view, time, at, pointer(Phase::Down, at));
            send(view, time + 0.01, at, pointer(Phase::Up, at));
        };
        let pixel = view
            .pixel_at(Rect::from_min_size(Vec2::ZERO, ROOM), at)
            .unwrap();
        click(&mut view, 1.0);
        assert!(view.zoom.unwrap().is_fitted());
        click(&mut view, 1.2);
        let bounds = Rect::from_min_size(Vec2::ZERO, ROOM);
        assert_eq!(view.percent(bounds), 100);
        let now = view.pixel_at(bounds, at).unwrap();
        assert!(
            now.0.abs_diff(pixel.0) <= 4 && now.1.abs_diff(pixel.1) <= 4,
            "{now:?} and {pixel:?}"
        );
        // A third click soon after is the first of the next two.
        click(&mut view, 1.3);
        assert_eq!(view.percent(bounds), 100);
        click(&mut view, 1.4);
        assert!(view.zoom.unwrap().is_fitted());
    }

    #[test]
    fn the_wheel_zooms_and_dragging_moves() {
        let mut view = view(1600, 600);
        let at = Vec2::new(200.0, 150.0);
        let notch = |y: f32| InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, y)));
        assert_eq!(send(&mut view, 0.0, at, notch(3.0)), [Action::Changed]);
        let bounds = Rect::from_min_size(Vec2::ZERO, ROOM);
        assert_eq!(view.percent(bounds), 31);
        assert!(send(&mut view, 0.0, Vec2::new(-5.0, 0.0), notch(3.0)).is_empty());

        let before = view.target_rect(bounds);
        send(&mut view, 1.0, at, pointer(Phase::Down, at));
        let to = at + Vec2::new(12.0, -7.0);
        assert_eq!(
            send(&mut view, 1.1, to, pointer(Phase::Move, to)),
            [Action::Changed]
        );
        send(&mut view, 1.2, to, pointer(Phase::Up, to));
        assert!(send(&mut view, 1.3, at, pointer(Phase::Move, at)).is_empty());
        assert_eq!(
            view.target_rect(bounds).min() - before.min(),
            Vec2::new(12.0, -7.0)
        );

        let key = |key: Key| InputEvent::Key {
            key,
            down: true,
            repeat: false,
        };
        send(&mut view, 2.0, at, key(Key::Number1));
        assert_eq!(view.percent(bounds), 100);
        send(&mut view, 2.0, at, key(Key::C));
        assert_eq!(view.percent(bounds), 50);
        send(&mut view, 2.0, at, key(Key::Number0));
        assert_eq!(view.percent(bounds), 25);
    }

    #[test]
    fn the_pixel_under_the_pointer_is_that_of_the_file_after_a_turn_too() {
        let mut view = view(40, 20);
        let bounds = Rect::from_min_size(Vec2::ZERO, ROOM);
        view.with_view(bounds, |zoom, content, room| {
            zoom.zoom_by(5.0, Vec2::ZERO, content, room)
        });
        for turns in 0..5_u8 {
            assert_eq!(view.turns(), turns % 4);
            let target = view.target_rect(bounds);
            for part in [
                Vec2::new(0.02, 0.03),
                Vec2::new(0.71, 0.43),
                Vec2::new(0.99, 0.98),
            ] {
                let at = target.min() + target.size() * part;
                let (x, y) = view.pixel_at(bounds, at).unwrap();
                // What is drawn there is the pixel that it says.
                let shown = view.shown().unwrap();
                let there = (part * shown.size()).as_uvec2();
                assert_eq!(
                    shown.pixel(there.x, there.y),
                    Some([x as u8, y as u8, 7, 255]),
                    "turned {turns} times"
                );
            }
            view.turn();
        }
        assert_eq!(view.pixel_at(bounds, Vec2::ZERO), None);
        let middle = bounds.center();
        send(&mut view, 0.0, middle, pointer(Phase::Move, middle));
        let (x, y) = view.pixel().unwrap();
        assert_eq!(view.color(), Some([x as u8, y as u8, 7, 255]));
    }

    #[test]
    fn pixels_have_hard_edges_from_close_by_only() {
        let view = view(40, 20);
        assert_eq!(view.drawn(1.0).unwrap().filter(), Filter::Linear);
        let near = view.drawn(SHARP_FROM).unwrap();
        assert_eq!(
            (near.filter(), near.rgba()),
            (Filter::Nearest, view.image().unwrap().rgba())
        );
        assert!(
            near.is_same(&view.drawn(20.0).unwrap()),
            "one copy is enough"
        );
        view.image()
            .unwrap()
            .update(0, 0, 1, 1, &[1, 2, 3, 4])
            .unwrap();
        assert_eq!(view.drawn(20.0).unwrap().pixel(0, 0), Some([1, 2, 3, 4]));
    }
}
