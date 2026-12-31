//! All that lies over a viewport at a moment, as one description that draws itself and says what the pointer is on.

use glam::{Quat, Vec2, Vec3};
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};

use super::{Handle, Handles, Shapes, Sight, Signs, frame, note, note_beside, spot};
use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, control, corner, height, line, parts, space, text};
use crate::view_axes::{self, ViewAxes};
use crate::{Cursor, Paint, Widget};

/// Between the edge of the viewport and what stands at it.
pub const AWAY: f32 = space::GAP + space::HAIR;
/// A viewport smaller than so many axes has none, since they would stand before the scene.
const ROOM_FOR_AXES: f32 = 4.0;
/// A notice: how wide at most, and how far its middle is above the lower edge where it doesn't stand in the middle.
const NOTICE: f32 = 560.0;
const LOW: f32 = 90.0;
const NOTICE_LINE: f32 = 21.0;

/// Where a plate stands. Several in one corner stand above each other, the first one lowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlateCorner {
    BottomLeft,
    BottomRight,
}

/// What stands before a line of a plate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PlateSign {
    #[default]
    Nothing,
    /// What a color of the viewport means.
    Color(Color),
    Icon(Icon, Color),
}

/// Lines of words over the scene, such as statistics or what the colors mean. A click goes through it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub corner: PlateCorner,
    pub lines: Vec<(PlateSign, String)>,
}

impl Plate {
    #[must_use]
    pub const fn new(corner: PlateCorner) -> Self {
        Self { corner, lines: Vec::new() }
    }

    #[must_use]
    pub fn line(self, says: impl Into<String>) -> Self {
        self.with(PlateSign::Nothing, says)
    }

    #[must_use]
    pub fn with(mut self, sign: PlateSign, says: impl Into<String>) -> Self {
        self.lines.push((sign, says.into()));
        self
    }

    fn sign_width(&self) -> f32 {
        let has_sign = self.lines.iter().any(|(sign, _)| *sign != PlateSign::Nothing);
        if has_sign { control::SWATCH + space::INNER } else { 0.0 }
    }

    fn size(&self, font: &Font) -> Vec2 {
        let wide = self.lines.iter().map(|(_, says)| font.measure(says, text::SIDE).x).fold(0.0, f32::max);
        let wide = (wide + self.sign_width() + space::GAP * 2.0).ceil();
        Vec2::new(wide, self.lines.len() as f32 * height::BADGE + space::INNER)
    }

    fn paint(&self, ctx: &mut Paint<'_>, area: Rect) {
        parts::plate(ctx.canvas, ctx.theme, area);
        let aside = self.sign_width();
        for (row, (sign, says)) in self.lines.iter().enumerate() {
            let line = Rect::new(area.x + space::GAP, area.y + space::TIGHT + row as f32 * height::BADGE, area.width - space::GAP * 2.0, height::BADGE);
            let place = Rect::from_center_size(Vec2::new(line.x + control::SWATCH * 0.5, line.center().y), Vec2::splat(control::SWATCH));
            match sign {
                PlateSign::Nothing => {}
                PlateSign::Color(color) => ctx.canvas.rounded_rect(place.expand(-line::THIN), corner::FIELD, *color),
                PlateSign::Icon(icon, color) => parts::disc(ctx.canvas, place, *icon, *color),
            }
            let words = Rect::new(line.x + aside, line.y, line.width - aside + line::THIN, line.height);
            parts::word(ctx.canvas, ctx.font, words, says, text::SIDE, ctx.theme.ink());
        }
    }

    fn node(&self, area: Rect) -> AccessNode {
        let says: Vec<&str> = self.lines.iter().map(|(_, says)| says.as_str()).collect();
        AccessNode::new(Role::Label, says.join("\n"), area)
    }
}

/// Why the viewport doesn't show what it should.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub reason: String,
    /// It stands low, so that the rest of the scene is seen and worked in.
    pub is_low: bool,
}

/// What the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OnScene<Id> {
    /// The end of an axis, by its [`number`](view_axes::End::number).
    Axis(usize),
    Sign(u32),
    Handle(Id),
}

/// Text attached to a point in the scene.
#[derive(Clone, Debug)]
pub struct SceneLabel {
    /// The anchor in world coordinates.
    pub at: Vec3,
    /// The displacement from the projected anchor, in logical pixels.
    pub offset: Vec2,
    /// What appears at the anchor.
    pub text: String,
}

/// What lies over the scene of a viewport.
///
/// A program fills it from what is chosen and from where it looks, and tells it with [`lay`](Self::lay) where the viewport is. It
/// is drawn with the scene below it, and what a click means is asked of the same description.
#[derive(Clone, Debug)]
pub struct SceneOverlay<Id> {
    pub shapes: Shapes,
    pub signs: Signs,
    pub handles: Handles<Id>,
    /// The handle that is pulled. While there is none, the one under the pointer is drawn stronger.
    pub held: Option<Id>,
    /// Where something that is held over the scene would stand.
    pub spot: Option<(Vec3, Quat)>,
    /// The frame that selects, in the window.
    pub frame: Option<Rect>,
    /// Some words, and the point of the window that they stand beside.
    pub note: Option<(Vec2, String)>,
    pub labels: Vec<SceneLabel>,
    pub plates: Vec<Plate>,
    pub notices: Vec<Notice>,
    /// How whoever looks is turned, for the axes in the corner.
    pub axes: Option<Quat>,
    area: Rect,
    axes_at: Option<Rect>,
    places: Vec<Option<Rect>>,
}

impl<Id> Default for SceneOverlay<Id> {
    fn default() -> Self {
        Self {
            shapes: Shapes::default(),
            signs: Signs::default(),
            handles: Handles::default(),
            held: None,
            spot: None,
            frame: None,
            note: None,
            labels: Vec::new(),
            plates: Vec::new(),
            notices: Vec::new(),
            axes: None,
            area: Rect::ZERO,
            axes_at: None,
            places: Vec::new(),
        }
    }
}

impl<Id: Copy + PartialEq> SceneOverlay<Id> {
    /// Takes everything away, and keeps the memory for the next one.
    pub fn clear(&mut self) {
        self.shapes.clear();
        self.signs.clear();
        self.handles.clear();
        self.labels.clear();
        self.plates.clear();
        self.notices.clear();
        (self.held, self.spot, self.frame, self.note, self.axes) = (None, None, None, None, None);
        (self.axes_at, self.area) = (None, Rect::ZERO);
        self.places.clear();
    }

    /// Finds the place of the plates and of the axes in the viewport `area`.
    pub fn lay(&mut self, font: &Font, area: Rect) {
        self.area = area;
        let side = view_axes::SIDE;
        let has_room = area.size().min_element() >= side * ROOM_FOR_AXES;
        self.axes_at = self.axes.filter(|_| has_room).map(|_| Rect::from_min_size(area.max() - Vec2::splat(AWAY + side), Vec2::splat(side)));
        let foot = area.bottom() - AWAY;
        let mut feet = [foot, self.axes_at.map_or(foot, |axes| axes.y - space::NEAR)];
        self.places.clear();
        for plate in &self.plates {
            let mut size = plate.size(font);
            size.x = size.x.min(area.width - AWAY * 2.0);
            let foot = &mut feet[usize::from(plate.corner == PlateCorner::BottomRight)];
            let x = if plate.corner == PlateCorner::BottomLeft { area.x + AWAY } else { area.right() - AWAY - size.x };
            let place = Rect::new(x, *foot - size.y, size.x, size.y);
            let fits = !plate.lines.is_empty() && size.x > space::EDGE && place.y >= area.y;
            self.places.push(fits.then_some(place));
            if fits {
                *foot = place.y - space::NEAR;
            }
        }
    }

    /// The height of the window above which there is room over the plates of a corner.
    #[must_use]
    pub fn foot(&self, corner: PlateCorner) -> f32 {
        let own = self.plates.iter().zip(&self.places).filter(|(plate, _)| plate.corner == corner);
        let top = own.filter_map(|(_, place)| Some(place.as_ref()?.y - space::NEAR)).fold(self.area.bottom() - AWAY, f32::min);
        match self.axes_at.filter(|_| corner == PlateCorner::BottomRight) {
            Some(axes) => top.min(axes.y - space::NEAR),
            None => top,
        }
    }

    /// What a press at a point of the window means. The buttons of the axes come first, then the handles, then the icons.
    #[must_use]
    pub fn at(&self, point: Vec2) -> Option<OnScene<Id>> {
        if !self.area.contains(point) {
            return None;
        }
        let axis = self.axes_at.zip(self.axes).and_then(|(place, turn)| ViewAxes::new(turn).end_at(place, point));
        axis.map(|end| OnScene::Axis(end.number()))
            .or_else(|| self.handles.at(point).map(|handle| OnScene::Handle(handle.id)))
            .or_else(|| self.signs.at(point).map(OnScene::Sign))
    }

    /// Where something is that [`at`](Self::at) has found.
    #[must_use]
    pub fn bounds(&self, on: OnScene<Id>) -> Option<Rect> {
        match on {
            OnScene::Axis(number) => {
                let ends = view_axes::ends(self.axes_at?, self.axes?);
                ends.iter().find(|end| end.number() == number).map(view_axes::End::area)
            }
            OnScene::Sign(id) => self.signs.bounds(id),
            OnScene::Handle(id) => self.handles.get(id).map(Handle::bounds),
        }
    }

    #[must_use]
    pub fn cursor(&self, point: Vec2) -> Option<Cursor> {
        if self.held.is_some() {
            return Some(Cursor::Grabbing);
        }
        Some(match self.at(point)? {
            OnScene::Axis(_) | OnScene::Sign(_) => Cursor::Pointer,
            OnScene::Handle(id) => self.handles.get(id)?.cursor,
        })
    }

    /// Draws all of it over the scene. `pointer` is where it is, while it is over the viewport, nothing covers it there and it holds
    /// nothing.
    pub fn paint(&self, ctx: &mut Paint<'_>, sight: &impl Sight, pointer: Option<Vec2>) {
        let (theme, font, area) = (ctx.theme, ctx.font, self.area);
        let on = pointer.and_then(|point| self.at(point));
        ctx.canvas.clipped(area, |canvas| {
            self.shapes.paint(canvas, sight);
            self.signs.paint(canvas, font, pointer);
            let under = match on {
                Some(OnScene::Handle(id)) => Some(id),
                _ => None,
            };
            self.handles.paint(canvas, theme, self.held.or(under));
            if let Some((at, turn)) = self.spot {
                spot(canvas, theme, sight, at, turn);
            }
            if let Some(area) = self.frame {
                frame(canvas, theme, area);
            }
        });
        if let (Some(place), Some(turn)) = (self.axes_at, self.axes) {
            let mut axes = ViewAxes::new(turn);
            axes.over = pointer.filter(|point| place.contains(*point));
            axes.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: place, focused: false, ..*ctx });
        }
        for (plate, place) in self.plates.iter().zip(&self.places) {
            if let Some(place) = place {
                plate.paint(ctx, *place);
            }
        }
        for notice in &self.notices {
            paint_notice(ctx, area, notice);
        }
        for label in &self.labels {
            if let Some(at) = sight.on_screen(label.at).filter(|at| area.contains(*at)) {
                note(ctx.canvas, font, theme, at + label.offset, &label.text, area);
            }
        }
        if let Some((point, says)) = &self.note {
            note_beside(ctx.canvas, font, theme, *point, says, area.expand(-space::NEAR));
        }
    }

    /// What a screen reader says of it.
    #[must_use]
    pub fn access(&self) -> Vec<AccessNode> {
        let axes = self.axes_at.zip(self.axes).and_then(|(place, turn)| ViewAxes::new(turn).access_node(place));
        let plates = self.plates.iter().zip(&self.places).filter_map(|(plate, place)| Some(plate.node((*place)?)));
        let notices = self.notices.iter().map(|notice| AccessNode::new(Role::Alert, &*notice.title, self.area).describing(&*notice.reason));
        let mut nodes = self.signs.access();
        nodes.extend(self.handles.access());
        nodes.extend(axes);
        nodes.extend(plates.chain(notices));
        nodes
    }
}

/// A translucent reference with its name and opacity in the lower left of the viewport.
pub fn paint_reference(ctx: &mut Paint<'_>, area: Rect, image: &Image, name: &str, opacity: f32) {
    let edge = (area.width * 0.22).min(area.height * 0.42).min(240.0);
    if edge <= 24.0 {
        return;
    }
    let caption = Plate::new(PlateCorner::BottomLeft).line(format!("{name} \u{b7} {:.0}%", opacity * 100.0));
    let caption_size = caption.size(ctx.font);
    let left = area.x + AWAY;
    let bottom = area.bottom() - AWAY;
    let place = Rect::new(left, bottom - caption_size.y, caption_size.x.min(area.width - AWAY * 2.0), caption_size.y);
    let size = image.size() * (edge / image.size().max_element());
    let picture = Rect::from_min_size(Vec2::new(left, place.y - space::NEAR - size.y), size);
    if picture.y >= area.y {
        ctx.canvas.image(image, picture, Color::WHITE.with_alpha(opacity));
        caption.paint(ctx, place);
    }
}

fn paint_notice(ctx: &mut Paint<'_>, area: Rect, notice: &Notice) {
    let wide = (area.width - space::APART * 2.0).min(NOTICE);
    let room = wide - space::EDGE * 2.0;
    if room < space::APART * 2.0 {
        return;
    }
    let title = parts::wrap(ctx.font, &notice.title, text::NAME, room);
    let reason = parts::wrap(ctx.font, &notice.reason, text::SIDE, room);
    let high = (title.len() + reason.len()) as f32 * NOTICE_LINE + space::EDGE * 2.0;
    let middle = if notice.is_low { area.bottom() - LOW } else { area.center().y };
    let place = Rect::new(area.center().x - wide * 0.5, middle - high * 0.5, wide, high);
    parts::plate(ctx.canvas, ctx.theme, place);
    let edge = Rect::new(place.x, place.y + space::NEAR, line::MARK, high - space::NEAR * 2.0);
    ctx.canvas.fill_rect(edge, ctx.theme.danger);
    let lines = title.iter().map(|line| (line, text::NAME, ctx.theme.ink())).chain(reason.iter().map(|line| (line, text::SIDE, ctx.theme.quiet())));
    for (row, (line, size, ink)) in lines.enumerate() {
        let line_at = Rect::new(place.x + space::EDGE, place.y + space::EDGE + row as f32 * NOTICE_LINE, room, NOTICE_LINE);
        parts::word(ctx.canvas, ctx.font, line_at, line, size, ink);
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Canvas;

    use super::*;
    use crate::overlay::{HandleForm, Knob, Sign, SignPlace};
    use crate::theme::Theme;

    const AREA: Rect = Rect::new(100.0, 50.0, 600.0, 400.0);

    fn overlay() -> SceneOverlay<u8> {
        let sight = crate::overlay::FlatSight { origin: AREA.min(), zoom: 1.0, is_up: false };
        let mut overlay = SceneOverlay { axes: Some(Quat::IDENTITY), ..SceneOverlay::default() };
        let place = SignPlace { id: 7, at: Vec3::new(200.0, 200.0, 0.0), is_chosen: false };
        overlay.signs.fill(&sight, AREA, [place], |_, _| Sign {
            name: "Lamp".into(),
            icon: None,
            color: Color::WHITE,
            is_named: false,
            is_hidden: false,
            is_locked: false,
        });
        overlay.handles.push(Handle {
            id: 1,
            name: "Corner".into(),
            form: HandleForm::Knob { at: AREA.min() + Vec2::splat(200.0), knob: Knob::Square, size: 5.0 },
            ink: Theme::default().accent,
            cursor: Cursor::Move,
        });
        overlay.plates.push(Plate::new(PlateCorner::BottomLeft).line("12 triangles"));
        overlay.plates.push(Plate::new(PlateCorner::BottomLeft).line("Click to place"));
        overlay.plates.push(Plate::new(PlateCorner::BottomRight).with(PlateSign::Color(Color::WHITE), "Drawn"));
        overlay.lay(&Font::ui(), AREA);
        overlay
    }

    #[test]
    fn a_press_finds_the_axes_then_the_handles_then_the_icons() {
        let mut overlay = overlay();
        let middle = AREA.min() + Vec2::splat(200.0);
        assert_eq!(overlay.at(middle), Some(OnScene::Handle(1)));
        assert_eq!(overlay.cursor(middle), Some(Cursor::Move));
        // The knob is smaller than the disc of the icon below it.
        assert_eq!(overlay.at(middle + Vec2::splat(10.0)), Some(OnScene::Sign(7)));
        assert!(overlay.bounds(OnScene::Sign(7)).is_some_and(|area| area.center() == middle));
        let corner = AREA.max() - Vec2::splat(AWAY + view_axes::SIDE * 0.5);
        let end = view_axes::ends(Rect::from_center_size(corner, Vec2::splat(view_axes::SIDE)), Quat::IDENTITY)[5];
        assert_eq!(overlay.at(end.at), Some(OnScene::Axis(end.number())));
        assert_eq!(overlay.bounds(OnScene::Axis(end.number())), Some(end.area()));
        assert_eq!(overlay.at(AREA.min() - Vec2::ONE), None);
        overlay.held = Some(1);
        assert_eq!(overlay.cursor(AREA.min() - Vec2::ONE), Some(Cursor::Grabbing), "it is pulled out of the viewport");
    }

    #[test]
    fn plates_stand_above_each_other_and_above_the_axes() {
        let overlay = overlay();
        let [Some(first), Some(second), Some(legend)] = overlay.places[..] else { panic!("{:?}", overlay.places) };
        assert!(second.bottom() < first.y && first.bottom() <= AREA.bottom() - AWAY);
        assert!(legend.bottom() < overlay.axes_at.expect("the axes").y);
        assert!(overlay.foot(PlateCorner::BottomLeft) < second.y && overlay.foot(PlateCorner::BottomRight) < legend.y);
    }

    #[test]
    fn a_small_viewport_has_neither_axes_nor_plates_that_do_not_fit() {
        let mut overlay = overlay();
        overlay.lay(&Font::ui(), Rect::new(0.0, 0.0, 120.0, 30.0));
        assert!(overlay.axes_at.is_none());
        assert_eq!(overlay.places.iter().flatten().count(), 0, "{:?}", overlay.places);
    }

    fn drawn(overlay: &SceneOverlay<u8>, pointer: Option<Vec2>) -> Canvas {
        let (font, theme, mut canvas) = (Font::ui(), Theme::default(), Canvas::new());
        let sight = crate::overlay::FlatSight { origin: AREA.min(), zoom: 1.0, is_up: false };
        let mut ctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: AREA,
            viewport: AREA,
            scale: 1.0,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        overlay.paint(&mut ctx, &sight, pointer);
        canvas
    }

    /// How many calls a frame of it makes.
    fn calls(overlay: &SceneOverlay<u8>, pointer: Option<Vec2>) -> usize {
        drawn(overlay, pointer).len()
    }

    #[test]
    fn a_label_uses_the_projected_anchor_and_is_absent_outside_the_view() {
        let mut overlay = SceneOverlay { area: AREA, ..SceneOverlay::<u8>::default() };
        let bare = drawn(&overlay, None);
        let at = Vec3::new(200.0, 100.0, 0.0);
        let offset = Vec2::new(3.0, -10.0);
        overlay.labels.push(SceneLabel { at, offset, text: "2.5 m".into() });
        let (font, theme, mut expected) = (Font::ui(), Theme::default(), bare.clone());
        note(&mut expected, &font, &theme, AREA.min() + at.truncate() + offset, "2.5 m", AREA);
        assert!(drawn(&overlay, None).draws_the_same(&expected));
        overlay.labels[0].at.x = -1.0;
        assert!(drawn(&overlay, None).draws_the_same(&bare));
    }

    #[test]
    fn a_large_scene_costs_no_more_than_what_is_seen_of_it() {
        let sight = crate::overlay::FlatSight { origin: AREA.min(), zoom: 1.0, is_up: false };
        let filled = |count: u32| {
            let mut overlay = overlay();
            // All but the first one stand beside the viewport.
            let places = (0..count).map(|id| SignPlace { id, at: Vec3::new(200.0 + id as f32 * 5_000.0, 200.0, 0.0), is_chosen: false });
            overlay.signs.fill(&sight, AREA, places, |id, _| Sign {
                name: id.to_string().into(),
                icon: None,
                color: Color::WHITE,
                is_named: true,
                is_hidden: false,
                is_locked: false,
            });
            calls(&overlay, None)
        };
        let one = filled(1);
        assert!(one > 0);
        assert_eq!(filled(10_000), one);
    }

    #[test]
    fn it_is_empty_after_it_was_cleared_and_keeps_its_memory() {
        let mut overlay = overlay();
        let room = overlay.plates.capacity();
        overlay.held = Some(1);
        overlay.clear();
        overlay.lay(&Font::ui(), AREA);
        assert_eq!((overlay.at(AREA.min() + Vec2::splat(200.0)), overlay.access().len()), (None, 0));
        assert_eq!(overlay.cursor(AREA.center()), None);
        assert_eq!(overlay.plates.capacity(), room);
        assert_eq!(calls(&overlay, None), calls(&SceneOverlay { area: AREA, ..SceneOverlay::default() }, None));
    }

    #[test]
    fn a_screen_reader_hears_all_of_it() {
        let nodes = overlay().access();
        let has = |role, name: &str| nodes.iter().any(|node| node.role == role && node.name == name);
        assert!(has(Role::Button, "Lamp") && has(Role::Slider, "Corner") && has(Role::Toolbar, "Look from") && has(Role::Label, "12 triangles"));
    }

    #[test]
    fn long_plate_stays_inside_narrow_viewport() {
        let mut overlay: SceneOverlay<u8> = SceneOverlay::default();
        let long = "Can't read models/very/long/nested/directory/HouseWithVeryLongAssetName.gltf: the file does not exist or could not be opened on disk.";
        overlay.plates.push(Plate::new(PlateCorner::BottomLeft).line(long));
        let narrow = Rect::new(10.0, 20.0, 260.0, 180.0);
        overlay.lay(&Font::ui(), narrow);
        let place = overlay.places[0].expect("plate should be placed in a 260px viewport");
        assert!(place.x >= narrow.x && place.right() <= narrow.right(), "horizontal overflow: {place:?} vs {narrow:?}");
        assert!(place.y >= narrow.y && place.bottom() <= narrow.bottom(), "vertical overflow: {place:?} vs {narrow:?}");
    }
}
