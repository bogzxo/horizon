//! Two versions of an image, to see what changed: beside each other, one over the other from a line on, or with the pixels that
//! differ marked. Both are zoomed and moved together, and a pixel of one is always where that pixel is in the other.

use glam::Vec2;
use horizon_core::{Color, Origin, Rect};
use horizon_graphics::{Canvas, Filter, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{ImageTool, REACH, paint_split, say_in_corner};
use crate::accessibility::{AccessNode, Role};
use crate::controls::Tool;
use crate::image_view::{GRID_FROM, Zoom, check_colors, paint_checks, paint_grid, room_in};
use crate::look::parts;
use crate::look::{line, space, text};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// Two images of more pixels than this together aren't compared pixel by pixel.
const MOST_COMPARED: u64 = 1 << 26;
/// The room around an image.
const PADDING: f32 = space::APART;
/// How much is seen of what stayed the same while the differences are marked.
const UNCHANGED: f32 = 0.3;

/// How two versions of an image are looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PairMode {
    #[default]
    SideBySide,
    /// The second one over the first one, from a line on that can be moved.
    Swipe,
    /// The pixels that differ, over what stayed the same.
    Difference,
}

/// One of the two versions.
#[derive(Clone, Debug, Default)]
pub struct ImageVersion {
    /// What this version is called.
    pub caption: String,
    /// What else is known about it, such as the size of its file. It stands behind the size of the image.
    pub facts: String,
    /// Why it can't be shown in place of the image, and `None` when there is no such version.
    pub image: Option<Result<Image, String>>,
}

impl ImageVersion {
    fn shown(&self) -> Option<&Image> {
        self.image.as_ref()?.as_ref().ok()
    }

    fn size(&self) -> Vec2 {
        self.shown().map_or(Vec2::ZERO, Image::size)
    }

    /// `Index · 64 × 64 · 3.4 KB`.
    fn line(&self) -> String {
        let size = self.shown().map(|image| format!("{} × {}", image.width(), image.height()));
        let facts = size.is_some().then(|| self.facts.clone());
        let parts = [Some(self.caption.clone()), size, facts];
        parts.into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

/// The pixels that differ, as an image in white that is as strong as they do.
struct Marks {
    image: Image,
    differ: u64,
    of: u64,
}

impl Marks {
    fn between(before: &Image, after: &Image) -> Option<Self> {
        let (width, height) = (before.width().max(after.width()), before.height().max(after.height()));
        let of = u64::from(width) * u64::from(height);
        if of > MOST_COMPARED {
            return None;
        }
        let images = [(before, before.rgba()), (after, after.rgba())];
        let row_of = |side: usize, y: u32| {
            let (image, pixels) = &images[side];
            let row = image.width() as usize * 4;
            if y < image.height() { &pixels[y as usize * row..][..row] } else { &[] }
        };
        let mut marks = vec![0; of as usize * 4];
        let mut differ = 0;
        for (y, out) in (0..height).zip(marks.chunks_exact_mut(width as usize * 4)) {
            let (old, new) = (row_of(0, y), row_of(1, y));
            if old == new {
                continue;
            }
            for (x, out) in out.chunks_exact_mut(4).enumerate() {
                let strength = match (old.get(x * 4..x * 4 + 4), new.get(x * 4..x * 4 + 4)) {
                    // The color of what is transparent is nobody's business.
                    (Some(old), Some(new)) if old[3] == 0 && new[3] == 0 => 0,
                    (Some(old), Some(new)) => old.iter().zip(new).map(|(old, new)| old.abs_diff(*new)).max().unwrap_or(0),
                    (None, None) => 0,
                    _ => u8::MAX,
                };
                if strength > 0 {
                    differ += 1;
                    out.copy_from_slice(&[255, 255, 255, 120 + (u16::from(strength) * 135 / 255) as u8]);
                }
            }
        }
        let is_smooth = [before, after].iter().any(|image| image.filter() == Filter::Linear);
        let filter = if is_smooth { Filter::Linear } else { Filter::Nearest };
        Some(Self { image: Image::from_rgba(width, height, marks, filter).ok()?, differ, of })
    }

    fn line(&self) -> String {
        match self.differ {
            0 => "All pixels are the same".to_owned(),
            1 => "1 pixel differs".to_owned(),
            differ => {
                let part = differ as f64 * 100.0 / self.of as f64;
                let part = if part < 0.1 { "less than 0.1".to_owned() } else { format!("{part:.1}") };
                format!("{differ} pixels differ, {part} %")
            }
        }
    }
}

/// Both versions of an image and what is different in them.
pub struct ImagePair {
    versions: [ImageVersion; 2],
    marks: Option<Marks>,
}

impl ImagePair {
    /// Compares the older version with the newer one. That takes a while for large images, so do it beside the window.
    #[must_use]
    pub fn new(versions: [ImageVersion; 2]) -> Self {
        let marks = match versions.each_ref().map(ImageVersion::shown) {
            [Some(before), Some(after)] => Marks::between(before, after),
            _ => None,
        };
        Self { versions, marks }
    }

    /// Which version there is when there is only one.
    fn only(&self) -> Option<usize> {
        match self.versions.each_ref().map(|version| version.image.is_some()) {
            [true, true] => None,
            [true, false] => Some(0),
            [false, _] => Some(1),
        }
    }

    /// The room that both of them need.
    fn extent(&self) -> Vec2 {
        self.versions[0].size().max(self.versions[1].size())
    }

    fn difference(&self) -> String {
        self.marks.as_ref().map_or_else(|| "These versions can't be compared".to_owned(), Marks::line)
    }

    /// What is said about the only version there is.
    fn alone(&self, which: usize) -> String {
        let what = if which == 1 { "New file" } else { "Deleted file" };
        format!("{what} · {}", self.versions[which].line())
    }
}

/// Two versions of an image to look at closely. The keys are those of an [`ImageView`](crate::image_view::ImageView) with a zoom,
/// and `S`, `W` and `D` for the three ways to look at them.
pub struct ImagePairView {
    pair: Option<ImagePair>,
    mode: PairMode,
    zoom: Zoom,
    /// Where the line of [`PairMode::Swipe`] is, as a part of the width.
    split: f32,
    is_splitting: bool,
    pub has_checks: bool,
    /// Lines between the pixels from [`GRID_FROM`] on.
    pub has_grid: bool,
}

impl Default for ImagePairView {
    fn default() -> Self {
        Self {
            pair: None,
            mode: PairMode::default(),
            zoom: Zoom::new(),
            split: 0.5,
            is_splitting: false,
            has_checks: false,
            has_grid: true,
        }
    }
}

impl ImagePairView {
    /// One without images, which says that they are read.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `pair`. The zoom and the way it is looked at stay, because it may be the same image after a change.
    pub fn set_pair(&mut self, pair: ImagePair) {
        self.pair = Some(pair);
    }

    /// Whether there are two versions, so that there is a choice of how to look at them.
    #[must_use]
    pub fn has_two(&self) -> bool {
        self.pair.as_ref().is_some_and(|pair| pair.only().is_none())
    }

    #[must_use]
    pub const fn mode(&self) -> PairMode {
        self.mode
    }

    pub const fn set_mode(&mut self, mode: PairMode) {
        self.mode = mode;
    }

    /// The buttons for a toolbar over the images. How they are looked at can't be chosen while there is only one of them.
    #[must_use]
    pub fn tools(&self) -> Vec<Tool> {
        let modes = ImageTool::MODES.into_iter().map(|tool| {
            Tool { is_off: !self.has_two(), ..tool.button(tool == ImageTool::Mode(self.mode)) }
        });
        let zoom = ImageTool::ZOOM.into_iter().map(|tool| tool.button(false));
        let rest = [ImageTool::Checks.button(self.has_checks), ImageTool::Grid.button(self.has_grid)];
        modes.chain(zoom).chain(rest).collect()
    }

    /// Does what a button of [`tools`](Self::tools) says while the control is at `bounds`. Whether there is such a button.
    pub fn press(&mut self, tool: ImageTool, bounds: Rect) -> bool {
        match tool {
            ImageTool::Mode(mode) => self.mode = mode,
            ImageTool::Checks => self.has_checks = !self.has_checks,
            ImageTool::Grid => self.has_grid = !self.has_grid,
            _ if ImageTool::ZOOM.contains(&tool) => {
                let (extent, room) = (self.extent(), self.room(bounds));
                tool.change_zoom(&mut self.zoom, extent, room);
            }
            _ => return false,
        }
        true
    }

    fn extent(&self) -> Vec2 {
        self.pair.as_ref().map_or(Vec2::ZERO, ImagePair::extent)
    }

    /// Whether the versions stand beside each other. One alone gets all the room.
    fn is_beside(&self) -> bool {
        self.mode == PairMode::SideBySide && self.has_two()
    }

    /// The parts of the view that a version is shown in.
    fn parts(&self, bounds: Rect) -> [Rect; 2] {
        if !self.is_beside() {
            return [bounds, bounds];
        }
        let width = ((bounds.width - line::THIN) * 0.5).max(0.0);
        let part = |x| Rect::new(x, bounds.y, width, bounds.height);
        [part(bounds.x), part(bounds.right() - width)]
    }

    fn room(&self, bounds: Rect) -> Vec2 {
        room_in(self.parts(bounds)[0], PADDING).size()
    }

    /// Where both versions together are in `part`.
    fn frame(&self, part: Rect) -> Rect {
        self.zoom.image_rect(self.extent(), room_in(part, PADDING))
    }

    /// The sizes and the zoom: `4 × 4 → 8 × 4   400%`. `None` without an image.
    #[must_use]
    pub fn size_line(&self, bounds: Rect) -> Option<String> {
        let pair = self.pair.as_ref()?;
        let size = |version: &ImageVersion| version.shown().map(|image| format!("{} × {}", image.width(), image.height()));
        let sizes = match pair.versions.each_ref().map(size) {
            [Some(before), Some(after)] if before != after => format!("{before} → {after}"),
            [_, Some(size)] | [Some(size), None] => size,
            [None, None] => return None,
        };
        Some(format!("{sizes}   {}%", self.zoom.percent(pair.extent(), self.room(bounds))))
    }

    fn split_at(&self, bounds: Rect) -> Option<f32> {
        let frame = self.frame(bounds);
        (self.mode == PairMode::Swipe && self.has_two()).then(|| frame.x + frame.width * self.split)
    }

    fn holds_split(&self, bounds: Rect, point: Vec2) -> bool {
        self.split_at(bounds).is_some_and(|x| (point.x - x).abs() <= REACH && bounds.contains(point))
    }

    /// Paints one version where it belongs in `frame`, as far as it is in `seen`.
    fn paint_version(&self, canvas: &mut Canvas, t: &Theme, version: &ImageVersion, frame: Rect, seen: Rect) {
        let Some(image) = version.shown() else {
            return;
        };
        let scale = frame.width / self.extent().x.max(1.0);
        let place = Rect::from_min_size(frame.min(), version.size() * scale);
        canvas.clipped(seen, |canvas| {
            if self.has_checks {
                paint_checks(canvas, place, seen, check_colors(t));
            }
            canvas.image(image, place, Color::WHITE);
            canvas.stroke_rect(place, 0.0, line::THIN, t.line());
            if self.has_grid && scale >= GRID_FROM {
                paint_grid(canvas, place, seen, version.size());
            }
        });
    }

    /// What stayed the same is dim, and what differs is in the red of the theme.
    fn paint_marks(&self, canvas: &mut Canvas, t: &Theme, pair: &ImagePair, bounds: Rect) {
        let frame = self.frame(bounds);
        let scale = frame.width / self.extent().x.max(1.0);
        let below = pair.versions.iter().rev().find_map(|version| Some((version.shown()?, version.size())));
        canvas.clipped(bounds, |canvas| {
            if let Some((image, size)) = below {
                let place = Rect::from_min_size(frame.min(), size * scale);
                canvas.image(image, place, Color::WHITE.with_alpha(UNCHANGED));
            }
            if let Some(marks) = &pair.marks {
                canvas.image(&marks.image, frame, t.danger);
            }
            canvas.stroke_rect(frame, 0.0, line::THIN, t.line());
        });
    }

    /// Why there is nothing to see, in the middle of `room`.
    fn paint_reason(canvas: &mut Canvas, t: &Theme, room: Rect, why: &str) {
        let room = room.expand(-space::EDGE);
        if !room.is_empty() {
            parts::word_in_middle(canvas, &Font::ui(), room, why, text::NAME, t.quiet());
        }
    }

    fn changed(ctx: &mut EventCtx) {
        ctx.emit(Action::Changed);
        ctx.redraw();
        ctx.consume();
    }

    /// What is only there for two versions: the line between them and the keys for how they are looked at.
    fn event_of_pair(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down
                    if matches!(pointer.button, MouseButton::Left | MouseButton::Middle)
                        && self.holds_split(bounds, pointer.position) =>
                {
                    self.is_splitting = true;
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                }
                Phase::Move if self.is_splitting => {
                    let frame = self.frame(bounds);
                    self.split = ((pointer.position.x - frame.x) / frame.width.max(1.0)).clamp(0.0, 1.0);
                    Self::changed(ctx);
                }
                Phase::Up | Phase::Cancel if self.is_splitting => {
                    self.is_splitting = false;
                    ctx.release();
                    ctx.redraw();
                }
                _ => return false,
            },
            InputEvent::Key { key, down: true, .. }
                if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt =>
            {
                match key {
                    Key::S => self.mode = PairMode::SideBySide,
                    Key::W => self.mode = PairMode::Swipe,
                    Key::D => self.mode = PairMode::Difference,
                    Key::B => self.has_checks = !self.has_checks,
                    Key::G => self.has_grid = !self.has_grid,
                    _ => return false,
                }
                Self::changed(ctx);
            }
            _ => return false,
        }
        true
    }
}

impl Widget for ImagePairView {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        self.extent()
    }

    fn focusable(&self) -> bool {
        self.pair.is_some()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.pair.as_ref()?;
        Some(if self.is_splitting || !self.zoom.is_held() && self.holds_split(bounds, point) {
            Cursor::ResizeHorizontal
        } else if self.zoom.is_held() {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let node = AccessNode::new(Role::Group, "Comparison of two images", bounds);
        let Some(pair) = &self.pair else {
            return Some(node.with_value("Reading both versions"));
        };
        let parts = self.parts(bounds);
        let images = pair.versions.iter().zip(parts).filter_map(|(version, part)| {
            let why = version.image.as_ref()?.as_ref().err().cloned();
            Some(AccessNode::new(Role::Image, version.line(), part).describing(why.unwrap_or_default()))
        });
        let says = pair.only().map_or_else(|| pair.difference(), |only| pair.alone(only));
        Some(node.with_value(self.size_line(bounds).unwrap_or_default()).describing(says).with_children(images))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        if bounds.is_empty() {
            return;
        }
        ctx.canvas.fill_rect(bounds, t.background);
        let Some(pair) = &self.pair else {
            Self::paint_reason(ctx.canvas, t, bounds, "Reading both versions...");
            return;
        };
        let parts = self.parts(bounds);
        let font = Font::ui();
        let say = |canvas: &mut Canvas, part, line: &str, corner| say_in_corner(canvas, t, &font, part, &[line], corner);

        if let Some(only) = pair.only() {
            let version = &pair.versions[only];
            self.paint_version(ctx.canvas, t, version, self.frame(bounds), bounds);
            if let Some(Err(why)) = &version.image {
                Self::paint_reason(ctx.canvas, t, bounds, why);
            }
            say(ctx.canvas, bounds, &pair.alone(only), Origin::BottomLeft);
            return;
        }
        if self.mode == PairMode::Difference {
            self.paint_marks(ctx.canvas, t, pair, bounds);
            say(ctx.canvas, bounds, &pair.difference(), Origin::BottomLeft);
            return;
        }

        let split = self.split_at(bounds);
        let seen = match split.map(|x| x.clamp(bounds.x, bounds.right())) {
            Some(x) => [
                Rect::new(bounds.x, bounds.y, x - bounds.x, bounds.height),
                Rect::new(x, bounds.y, bounds.right() - x, bounds.height),
            ],
            None => parts,
        };
        for ((version, part), seen) in pair.versions.iter().zip(parts).zip(seen) {
            if !seen.is_empty() {
                self.paint_version(ctx.canvas, t, version, self.frame(part), seen);
            }
            if let Some(Err(why)) = &version.image {
                Self::paint_reason(ctx.canvas, t, seen, why);
            }
        }
        if let Some(x) = split {
            let frame = self.frame(bounds);
            ctx.canvas.clipped(bounds, |canvas| paint_split(canvas, t, frame, x));
        } else {
            let between = Rect::new(parts[0].right(), bounds.y, line::THIN, bounds.height);
            ctx.canvas.fill_rect(between, t.line());
        }
        let second = if split.is_some() { Origin::BottomRight } else { Origin::BottomLeft };
        for ((version, part), corner) in pair.versions.iter().zip(parts).zip([Origin::BottomLeft, second]) {
            say(ctx.canvas, part, &version.line(), corner);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if self.pair.is_none() || !ctx.enabled || self.event_of_pair(ctx, event) {
            return;
        }
        let parts = self.parts(ctx.bounds);
        let part = parts.into_iter().find(|part| part.contains(event.mouse)).unwrap_or(parts[0]);
        let extent = self.extent();
        self.zoom.event(ctx, event, extent, room_in(part, PADDING));
    }
}

#[cfg(test)]
mod tests {
    use horizon_input::{Modifiers, Pointer};

    use super::*;

    const RED: [u8; 4] = [200, 0, 0, 255];
    const CLEAR: [u8; 4] = [9, 9, 9, 0];

    fn image(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Image {
        let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| color(x, y));
        Image::from_rgba(width, height, pixels.collect::<Vec<_>>(), Filter::Nearest).unwrap()
    }

    fn red(width: u32, height: u32) -> Option<Result<Image, String>> {
        Some(Ok(image(width, height, |_, _| RED)))
    }

    fn pair(before: Option<Result<Image, String>>, after: Option<Result<Image, String>>) -> ImagePair {
        let version = |caption: &str, image| ImageVersion { caption: caption.to_owned(), facts: "9 B".to_owned(), image };
        ImagePair::new([version("Index", before), version("Working Tree", after)])
    }

    #[test]
    fn the_pixels_that_differ_are_counted_and_a_larger_version_differs_where_it_is_larger() {
        let marks = |after| pair(red(4, 4), Some(Ok(after))).difference();
        assert_eq!(marks(image(4, 4, |_, _| RED)), "All pixels are the same");
        assert_eq!(marks(image(4, 4, |x, y| if (x, y) == (1, 2) { [201, 0, 0, 255] } else { RED })), "1 pixel differs");
        assert_eq!(marks(image(4, 6, |_, _| RED)), "8 pixels differ, 33.3 %");

        // The color behind what is transparent isn't seen, so another one is no difference.
        let clear = |color| Some(Ok(image(2, 2, move |_, _| color)));
        assert_eq!(pair(clear(CLEAR), clear([0; 4])).difference(), "All pixels are the same");
    }

    #[test]
    fn a_version_that_is_missing_or_cannot_be_shown_says_so() {
        let only = |before, after| pair(before, after).only();
        assert_eq!([only(None, red(4, 2)), only(red(4, 2), None), only(red(4, 2), red(4, 2))], [Some(1), Some(0), None]);
        assert_eq!(pair(None, red(4, 2)).alone(1), "New file · Working Tree · 4 × 2 · 9 B");

        let mut view = ImagePairView::new();
        let bounds = Rect::new(0.0, 0.0, 401.0, 300.0);
        assert_eq!(view.access_node(bounds).unwrap().value, "Reading both versions");
        view.set_pair(pair(red(4, 2), Some(Err("It is no image".to_owned()))));
        assert!(view.has_two());
        let node = view.access_node(bounds).unwrap();
        assert_eq!((node.value.as_str(), node.description.as_str()), ("4 × 2   100%", "These versions can't be compared"));
        let says: Vec<_> = node.children.iter().map(|image| (image.name.as_str(), image.description.as_str())).collect();
        assert_eq!(says, [("Index · 4 × 2 · 9 B", ""), ("Working Tree", "It is no image")]);
    }

    #[test]
    fn a_pixel_is_at_the_same_place_in_both_versions() {
        let mut view = ImagePairView::new();
        view.set_pair(pair(red(4, 4), red(8, 4)));
        let bounds = Rect::new(10.0, 20.0, 401.0, 300.0);
        let [left, right] = view.parts(bounds);
        assert_eq!((left.width, right.x - left.right(), right.right()), (200.0, line::THIN, bounds.right()));
        let (extent, room) = (view.extent(), view.room(bounds));
        view.zoom.zoom_by(4.0, Vec2::new(-70.0, 30.0), extent, room);
        assert_eq!(view.frame(right).min() - view.frame(left).min(), right.min() - left.min());
        assert_eq!(view.size_line(bounds).as_deref(), Some("4 × 4 → 8 × 4   400%"));

        // Alone or over each other they get all the room.
        view.set_mode(PairMode::Swipe);
        assert_eq!(view.parts(bounds), [bounds, bounds]);
        assert!(view.split_at(bounds).is_some());
        view.set_pair(pair(None, red(8, 4)));
        view.set_mode(PairMode::SideBySide);
        assert_eq!(view.parts(bounds), [bounds, bounds]);
        assert_eq!(view.size_line(bounds).as_deref(), Some("8 × 4   400%"));
    }

    #[test]
    fn the_line_between_two_versions_is_moved_and_the_images_stay() {
        let mut view = ImagePairView::new();
        view.set_pair(pair(red(100, 50), red(100, 50)));
        let bounds = Rect::new(0.0, 0.0, 400.0, 300.0);
        let mut send = |x: f32, event: InputEvent| {
            let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
            let mouse = Vec2::new(x, 150.0);
            view.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse });
            (ctx.take_actions(), view.split, view.frame(bounds).x)
        };
        let pointer = |phase, x| InputEvent::Pointer(Pointer::mouse(phase, Vec2::new(x, 150.0), MouseButton::Left));
        assert_eq!(send(0.0, InputEvent::Key { key: Key::W, down: true, repeat: false }).0, [Action::Changed]);
        send(204.0, pointer(Phase::Down, 204.0));
        assert_eq!(send(175.0, pointer(Phase::Move, 175.0)), (vec![Action::Changed], 0.25, 150.0));
        send(175.0, pointer(Phase::Up, 175.0));
        // Beside the line it's the images that are moved.
        send(230.0, pointer(Phase::Down, 230.0));
        assert_eq!(send(250.0, pointer(Phase::Move, 250.0)), (vec![Action::Changed], 0.25, 170.0));
    }
}
