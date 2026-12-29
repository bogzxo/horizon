//! Plain shapes in the space of a scene, for what the scene itself doesn't show: colliders, bones, the way of a path, the
//! edges of what is chosen.

use std::cell::RefCell;
use std::f32::consts::{PI, TAU};

use glam::{Affine3A, Vec2, Vec3};
use horizon_core::{Color, Rect};
use horizon_graphics::Draw2D;

use super::{NEAR, Sight, away_from_line, is_inside, share_of_line};
use crate::look::line;

/// The points of a round thing.
const ROUND: usize = 32;
/// The left outline of a figure from its foot to its neck, as shares of its height: how far up, and how far beside the middle.
const FIGURE: [(f32, f32); 5] = [(0.0, 0.05), (0.46, 0.085), (0.60, 0.145), (0.79, 0.125), (0.83, 0.05)];
/// The middle of its head and how large that is.
const HEAD: [f32; 2] = [0.925, 0.07];
/// A figure is drawn from this height on in logical pixels. From far away or from above it would be only a dot.
const SMALLEST: f32 = 9.0;
/// Logical pixels from a bone within which a click means it, and within which two of them are equally near.
const NEAR_BONE: f32 = 14.0;
const SAME: f32 = 5.0;
/// Around its joint a bone comes before the one that ends there.
const JOINT: f32 = 6.0;
/// The corners of the six faces of a box.
const FACES: [[usize; 4]; 6] = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];

/// What a shape is, in the space of its scene.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// From place to place. `is_closed` goes back to the first one.
    Line { places: Vec<Vec3>, is_closed: bool },
    /// A flat area without dents.
    Area(Vec<Vec3>),
    /// Where its middle is, and half of its size there.
    Box { place: Affine3A, half: Vec3 },
    /// A ball, pulled to half of its size along each side of `place`.
    Ellipsoid { place: Affine3A, half: Vec3 },
    /// The two ends that are `radius` inside of it.
    Capsule { ends: [Vec3; 2], radius: f32 },
    /// From a joint to where the bone ends.
    Bone { from: Vec3, to: Vec3 },
    /// As large everywhere, `size` in logical pixels.
    Dot { at: Vec3, size: f32 },
    /// Somebody who stands there, to see whether there is room for one.
    Figure { foot: Vec3, tall: f32 },
    /// An arrow that lies in the scene. `side` is as long as half of its head is wide.
    Arrow { from: Vec3, to: Vec3, side: Vec3 },
}

/// A shape, how it is drawn and what the program knows it by.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub form: Form,
    /// Whom a click on it means. A shape without one is only to be looked at.
    pub id: Option<u32>,
    pub fill: Option<Color>,
    /// How wide its line is, and in which color.
    pub line: Option<(f32, Color)>,
}

impl Shape {
    #[must_use]
    pub const fn new(form: Form) -> Self {
        Self { form, id: None, fill: None, line: None }
    }

    #[must_use]
    pub const fn of(mut self, id: u32) -> Self {
        self.id = Some(id);
        self
    }

    #[must_use]
    pub const fn filled(mut self, ink: Color) -> Self {
        self.fill = Some(ink);
        self
    }

    #[must_use]
    pub const fn lined(mut self, width: f32, ink: Color) -> Self {
        self.line = Some((width, ink));
        self
    }

    /// Whether a point is on it: how many logical pixels it is beside it, and how far the shape is from whoever looks.
    fn at(&self, sight: &impl Sight, point: Vec2, points: &mut Vec<Vec2>) -> Option<(f32, f32)> {
        let middle = |places: &[Vec3]| places.iter().map(|place| sight.depth(*place)).sum::<f32>() / places.len() as f32;
        match &self.form {
            Form::Line { places, is_closed } => {
                let last = places.last().zip(places.first()).filter(|_| *is_closed);
                let pairs = places.windows(2).map(|pair| (pair[0], pair[1])).chain(last.map(|(from, to)| (*from, *to)));
                let near = pairs.filter_map(|(from, to)| near_line(sight, point, from, to, NEAR));
                near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(away, share, from, to)| (away, sight.depth(from.lerp(to, share))))
            }
            Form::Area(places) => {
                project(sight, places, points)?;
                is_inside(points, point).then(|| (0.0, middle(places)))
            }
            Form::Box { place, half } => {
                let corners = corners(place, *half).map(|corner| sight.on_screen(corner));
                let is_on = |face: &[usize; 4]| {
                    let [Some(a), Some(b), Some(c), Some(d)] = face.map(|corner| corners[corner]) else { return false };
                    is_inside(&[a, b, c, d], point)
                };
                FACES.iter().any(is_on).then(|| (0.0, sight.depth(place.translation.into())))
            }
            Form::Ellipsoid { place, half } => {
                contour(sight, place, *half, points)?;
                is_inside(points, point).then(|| (0.0, sight.depth(place.translation.into())))
            }
            Form::Capsule { ends, radius } => {
                outline(sight, *ends, *radius, points)?;
                is_inside(points, point).then(|| (0.0, middle(ends) - radius))
            }
            Form::Bone { from, to } => {
                let (away, share, ..) = near_line(sight, point, *from, *to, NEAR_BONE)?;
                let place = from.lerp(*to, share);
                let is_joint = sight.on_screen(*from)?.distance(point) < JOINT;
                let first = if is_joint { sight.per_pixel(place) * JOINT } else { 0.0 };
                Some(((away - SAME).max(0.0), sight.depth(place) - first))
            }
            Form::Dot { at, size } => {
                let away = sight.on_screen(*at)?.distance(point);
                (away < size.max(NEAR)).then(|| (0.0, sight.depth(*at)))
            }
            Form::Figure { foot, tall } => {
                let (away, _, from, to) = near_line(sight, point, *foot, *foot + Vec3::Y * *tall, NEAR)?;
                Some((away, sight.depth(from.lerp(to, 0.5))))
            }
            Form::Arrow { from, to, .. } => {
                let (away, share, ..) = near_line(sight, point, *from, *to, NEAR)?;
                Some((away, sight.depth(from.lerp(*to, share))))
            }
        }
    }

    fn paint<D: Draw2D>(&self, canvas: &mut D, sight: &impl Sight, points: &mut Vec<Vec2>) {
        match &self.form {
            Form::Line { places, is_closed } => {
                if let Some((width, ink)) = self.line {
                    stroke(canvas, sight, places, *is_closed, width, ink, points);
                }
            }
            Form::Area(places) => {
                if let Some(ink) = self.fill
                    && project(sight, places, points).is_some()
                {
                    canvas.fill_polygon(points, ink);
                }
                if let Some((width, ink)) = self.line {
                    stroke(canvas, sight, places, true, width, ink, points);
                }
            }
            Form::Box { place, half } => {
                let corners = corners(place, *half).map(|corner| sight.on_screen(corner));
                for face in self.fill.iter().flat_map(|_| FACES) {
                    if let [Some(a), Some(b), Some(c), Some(d)] = face.map(|corner| corners[corner]) {
                        canvas.fill_convex_polygon(&[a, b, c, d], self.fill.unwrap_or_default());
                    }
                }
                let Some((width, ink)) = self.line else { return };
                for (from, bit) in (0..8_usize).flat_map(|corner| (0..3).map(move |bit| (corner, bit))) {
                    if from >> bit & 1 == 0
                        && let (Some(a), Some(b)) = (corners[from], corners[from | 1 << bit])
                    {
                        canvas.line(a, b, width, ink);
                    }
                }
            }
            Form::Ellipsoid { place, half } => {
                if contour(sight, place, *half, points).is_some() {
                    if let Some(ink) = self.fill {
                        canvas.fill_convex_polygon(points, ink);
                    }
                    if let Some((width, ink)) = self.line {
                        canvas.stroke_polyline(points, width, ink, true);
                    }
                }
                let Some((_, ink)) = self.line else { return };
                // A ring around each side says how it is turned, and is still there for whoever stands in it.
                for (one, other) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                    let ring: [Vec3; ROUND] = std::array::from_fn(|step| {
                        let (sin, cos) = (step as f32 * TAU / ROUND as f32).sin_cos();
                        place.transform_point3((one * cos + other * sin) * *half)
                    });
                    stroke(canvas, sight, &ring, true, line::THIN, ink.with_alpha(ink.a * 0.45), points);
                }
            }
            Form::Capsule { ends, radius } => {
                if outline(sight, *ends, *radius, points).is_none() {
                    return;
                }
                if let Some(ink) = self.fill {
                    canvas.fill_convex_polygon(points, ink);
                }
                let Some((width, ink)) = self.line else { return };
                canvas.stroke_polyline(points, width, ink, true);
                // The rings where its two caps begin say how thick it is.
                let (side, other) = (ends[1] - ends[0]).normalize_or(Vec3::Y).any_orthonormal_pair();
                for end in ends {
                    let ring: [Vec3; ROUND] = std::array::from_fn(|step| {
                        let (sin, cos) = (step as f32 * TAU / ROUND as f32).sin_cos();
                        *end + (side * cos + other * sin) * *radius
                    });
                    stroke(canvas, sight, &ring, true, line::THIN, ink.with_alpha(ink.a * 0.45), points);
                }
            }
            Form::Bone { from, to } => {
                let (Some(from), Some(to)) = (sight.on_screen(*from), sight.on_screen(*to)) else { return };
                let (long, along) = (from.distance(to), (to - from).normalize_or_zero());
                let waist = from + along * long * 0.15;
                let side = along.perp() * (long * 0.08).clamp(1.5, 8.0);
                let corners = [from, waist + side, to, waist - side];
                if let Some(ink) = self.fill {
                    canvas.fill_convex_polygon(&corners, ink);
                    canvas.circle(from, 2.5, ink.with_alpha(1.0));
                }
                if let Some((width, ink)) = self.line {
                    canvas.stroke_polyline(&corners, width, ink, true);
                }
            }
            Form::Dot { at, size } => {
                let Some(at) = sight.on_screen(*at) else { return };
                if let Some(ink) = self.fill {
                    canvas.circle(at, *size, ink);
                }
                if let Some((width, ink)) = self.line {
                    canvas.stroke_circle(at, *size, width, ink);
                }
            }
            Form::Figure { foot, tall } => {
                let Some(head) = figure(sight, *foot, *tall, points) else { return };
                if let Some(ink) = self.fill {
                    canvas.fill_polygon(points, ink);
                    canvas.circle(head.0, head.1, ink);
                }
                if let Some((width, ink)) = self.line {
                    canvas.stroke_polyline(points, width, ink, true);
                }
            }
            Form::Arrow { from, to, side } => {
                let (Some((width, ink)), Some(())) = (self.line, project(sight, &[*from, *to], points)) else { return };
                canvas.line(points[0], points[1], width, ink);
                let back = *to - (*to - *from).normalize_or_zero() * side.length() * 1.8;
                if project(sight, &[*to, back + *side, back - *side], points).is_some() {
                    canvas.fill_convex_polygon(points, ink);
                }
            }
        }
    }
}

/// The shapes over a scene, the later ones over the earlier ones.
#[derive(Clone, Debug, Default)]
pub struct Shapes {
    list: Vec<Shape>,
    /// Points on their way to the canvas, kept so that nothing is allocated for them in each frame.
    points: RefCell<Vec<Vec2>>,
}

impl Shapes {
    pub fn clear(&mut self) {
        self.list.clear();
    }

    pub fn push(&mut self, shape: Shape) {
        self.list.push(shape);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Shape> {
        self.list.iter()
    }

    pub fn paint<D: Draw2D>(&self, canvas: &mut D, sight: &impl Sight) {
        let mut points = self.points.borrow_mut();
        for shape in &self.list {
            shape.paint(canvas, sight, &mut points);
        }
    }

    /// The same with nothing beyond the edge of `area`, for a view that covers a part of the window.
    pub fn paint_in<D: Draw2D>(&self, canvas: &mut D, area: Rect, sight: &impl Sight) {
        canvas.clipped(area, |canvas| self.paint(canvas, sight));
    }

    /// Whom the shapes under a point of the window belong to. The one that a click means comes first, then those behind it.
    #[must_use]
    pub fn under(&self, sight: &impl Sight, point: Vec2) -> Vec<u32> {
        let mut points = self.points.borrow_mut();
        let at = |shape: &Shape| Some((shape.id?, shape.at(sight, point, &mut points)?));
        let mut found: Vec<_> = self.list.iter().filter_map(at).collect();
        found.sort_by(|(_, a), (_, b)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut ids = Vec::new();
        for (id, _) in found {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

impl FromIterator<Shape> for Shapes {
    fn from_iter<I: IntoIterator<Item = Shape>>(shapes: I) -> Self {
        Self { list: shapes.into_iter().collect(), points: RefCell::default() }
    }
}

/// Goes on to what lies behind when somebody clicks the same spot again.
#[derive(Clone, Debug, Default)]
pub struct Clicks {
    last: Option<(Vec2, Vec<u32>, usize)>,
}

impl Clicks {
    /// Which one of those that [`Shapes::under`] has `found` a click at `point` means.
    pub fn choose(&mut self, point: Vec2, found: Vec<u32>) -> Option<u32> {
        let at = match &self.last {
            Some((before, same, at)) if before.distance(point) < 4.0 && *same == found && !found.is_empty() => (at + 1) % found.len(),
            _ => 0,
        };
        let chosen = found.get(at).copied();
        self.last = Some((point, found, at));
        chosen
    }
}

/// Where these places are in the window. `None` if one of them is behind the camera.
fn project(sight: &impl Sight, places: &[Vec3], points: &mut Vec<Vec2>) -> Option<()> {
    points.clear();
    for place in places {
        points.push(sight.on_screen(*place)?);
    }
    Some(())
}

/// How far a point is from a line of the scene, if that is less than `reach`, and at which share of the line.
fn near_line(sight: &impl Sight, point: Vec2, from: Vec3, to: Vec3, reach: f32) -> Option<(f32, f32, Vec3, Vec3)> {
    let (start, end) = (sight.on_screen(from)?, sight.on_screen(to)?);
    let away = away_from_line(point, start, end);
    (away <= reach).then(|| (away, share_of_line(point, start, end), from, to))
}

fn corners(place: &Affine3A, half: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|corner| {
        let sign = |bit: usize| if corner >> bit & 1 == 1 { 1.0 } else { -1.0 };
        place.transform_point3(Vec3::new(sign(0), sign(1), sign(2)) * half)
    })
}

/// Draws a line through places, as far as they are in front of the camera.
fn stroke<D: Draw2D>(canvas: &mut D, sight: &impl Sight, places: &[Vec3], is_closed: bool, width: f32, ink: Color, points: &mut Vec<Vec2>) {
    if project(sight, places, points).is_some() {
        return canvas.stroke_polyline(points, width, ink, is_closed);
    }
    points.clear();
    let first = places.first().filter(|_| is_closed);
    for place in places.iter().chain(first).map(|place| sight.on_screen(*place)).chain([None]) {
        match place {
            Some(point) => points.push(point),
            None => {
                if points.len() > 1 {
                    canvas.stroke_polyline(points, width, ink, false);
                }
                points.clear();
            }
        }
    }
}

/// The outline of somebody who stands at `foot`, and the middle and the radius of the head.
fn figure(sight: &impl Sight, foot: Vec3, tall: f32, points: &mut Vec<Vec2>) -> Option<(Vec2, f32)> {
    let (low, high) = (sight.on_screen(foot)?, sight.on_screen(foot + Vec3::Y * tall)?);
    let long = low.distance(high);
    if long < SMALLEST {
        return None;
    }
    let up = high - low;
    let at = |along: f32, beside: f32| low + up * along + up.perp() * beside;
    points.clear();
    points.extend(FIGURE.map(|(along, beside)| at(along, beside)));
    points.extend(FIGURE.iter().rev().map(|(along, beside)| at(*along, -beside)));
    Some((at(HEAD[0], 0.0), long * HEAD[1]))
}

/// The outline of an ellipsoid in the window, which has no dents: that of points all over it. `None` where a part of it is behind the camera.
fn contour(sight: &impl Sight, place: &Affine3A, half: Vec3, points: &mut Vec<Vec2>) -> Option<()> {
    let mut all = [Vec2::ZERO; ROUND * ROUND / 2];
    for (at, point) in all.iter_mut().enumerate() {
        let (sin, cos) = ((at % ROUND) as f32 * TAU / ROUND as f32).sin_cos();
        let (out, up) = (((at / ROUND) as f32 + 0.5) * TAU / ROUND as f32).sin_cos();
        *point = sight.on_screen(place.transform_point3(Vec3::new(out * cos, up, out * sin) * half))?;
    }
    all.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.clear();
    // Along one side from the left to the right and back along the other, leaving out each point that lies inside.
    let mut go = |from: usize, point: Vec2| {
        while let [.., a, b] = points[from..]
            && (b - a).perp_dot(point - b) <= 0.0
        {
            points.pop();
        }
        points.push(point);
        points.len() - 1
    };
    let mut last = 0;
    for point in all {
        last = go(0, point);
    }
    for point in all.into_iter().rev().skip(1) {
        go(last, point);
    }
    points.pop();
    (points.len() > 2).then_some(())
}

/// The outline of a capsule in the window, which has no dents: the circles around both ends, and the lines that touch them.
fn outline(sight: &impl Sight, ends: [Vec3; 2], radius: f32, points: &mut Vec<Vec2>) -> Option<()> {
    let circle = |end: Vec3| Some((sight.on_screen(end)?, radius / sight.per_pixel(end)));
    let ((from, wide), (to, narrow)) = (circle(ends[0])?, circle(ends[1])?);
    let arc = |middle: Vec2, radius: f32, [begin, end]: [f32; 2]| {
        let step = move |step: usize| begin + (end - begin) * step as f32 / (ROUND / 2) as f32;
        (0..=ROUND / 2).map(move |at| middle + Vec2::from_angle(step(at)) * radius)
    };
    points.clear();
    let away = from.distance(to);
    if away <= (wide - narrow).abs() + 1.0e-3 {
        // One hides the other.
        let (middle, radius) = if wide > narrow { (from, wide) } else { (to, narrow) };
        points.extend(arc(middle, radius, [0.0, PI]));
        points.extend(arc(middle, radius, [PI, TAU]).skip(1).take(ROUND / 2 - 1));
    } else {
        let way = (to - from).to_angle();
        let lean = ((wide - narrow) / away).acos();
        points.extend(arc(to, narrow, [way - lean, way + lean]));
        points.extend(arc(from, wide, [way + lean, way + TAU - lean]));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use glam::Quat;
    use horizon_graphics::DrawList;

    use super::*;
    use crate::overlay::FlatSight;

    const SIGHT: FlatSight = FlatSight { origin: Vec2::new(200.0, 200.0), zoom: 100.0, is_up: true };

    /// Looks along the ground, so that half of the scene is behind it.
    struct Behind;

    impl Sight for Behind {
        fn on_screen(&self, place: Vec3) -> Option<Vec2> {
            (place.z < 0.0).then(|| SIGHT.point(place.truncate()))
        }

        fn per_pixel(&self, place: Vec3) -> f32 {
            SIGHT.per_pixel(place)
        }

        fn depth(&self, place: Vec3) -> f32 {
            SIGHT.depth(place)
        }

        fn ray(&self, point: Vec2) -> (Vec3, Vec3) {
            SIGHT.ray(point)
        }
    }

    fn bone(id: u32, from: Vec3, to: Vec3) -> Shape {
        Shape::new(Form::Bone { from, to }).of(id)
    }

    #[test]
    fn a_click_finds_the_bone_and_the_next_one_what_is_behind_it() {
        let front = bone(1, Vec3::new(-1.0, 0.0, 0.5), Vec3::new(1.0, 0.0, 0.5));
        let behind = bone(2, Vec3::new(-1.0, 0.0, -0.5), Vec3::new(1.0, 0.0, -0.5));
        let shapes: Shapes = [behind, front].into_iter().collect();
        let point = Vec2::new(210.0, 202.0);
        assert_eq!(shapes.under(&SIGHT, point), [1, 2]);
        assert!(shapes.under(&SIGHT, Vec2::new(210.0, 230.0)).is_empty());
        let mut clicks = Clicks::default();
        let mut click = |at: Vec2| clicks.choose(at, shapes.under(&SIGHT, at));
        assert_eq!([click(point), click(point), click(point)], [Some(1), Some(2), Some(1)]);
        assert_eq!(click(point + Vec2::X * 40.0), Some(1));
    }

    #[test]
    fn the_bone_of_a_joint_comes_before_the_one_that_ends_there() {
        let upper = bone(1, Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO);
        let lower = bone(2, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
        let shapes: Shapes = [upper, lower].into_iter().collect();
        assert_eq!(shapes.under(&SIGHT, SIGHT.origin), [2, 1]);
    }

    #[test]
    fn a_capsule_is_hit_inside_of_its_outline_and_a_box_on_each_face() {
        let capsule = Shape::new(Form::Capsule { ends: [Vec3::new(0.0, -0.5, 0.0), Vec3::new(0.0, 0.5, 0.0)], radius: 0.25 }).of(1);
        let turn = Affine3A::from_quat(Quat::from_rotation_y(0.6) * Quat::from_rotation_x(0.4));
        let block = Shape::new(Form::Box { place: Affine3A::from_translation(Vec3::X * 1.5) * turn, half: Vec3::splat(0.25) }).of(2);
        let shapes: Shapes = [capsule, block].into_iter().collect();
        let under = |x: f32, y: f32| shapes.under(&SIGHT, SIGHT.point(Vec2::new(x, y)));
        assert_eq!(under(0.2, 0.0), [1]);
        assert_eq!(under(0.0, 0.7), [1]);
        assert!(under(0.2, 0.74).is_empty());
        assert_eq!(under(1.5, 0.0), [2]);
        assert!(under(1.0, 0.0).is_empty());
    }

    #[test]
    fn an_ellipsoid_is_hit_inside_of_its_outline_however_it_is_turned() {
        let turn = Affine3A::from_quat(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let egg = |place| Shape::new(Form::Ellipsoid { place, half: Vec3::new(1.0, 0.25, 0.5) }).of(1).filled(Color::WHITE);
        let under = |place, x: f32, y: f32| [egg(place)].into_iter().collect::<Shapes>().under(&SIGHT, SIGHT.point(Vec2::new(x, y)));
        assert_eq!(under(Affine3A::IDENTITY, 0.95, 0.0), [1]);
        assert!(under(Affine3A::IDENTITY, 0.8, 0.2).is_empty(), "a corner of its box");
        assert_eq!(under(turn, 0.0, 0.95), [1]);
        assert!(under(turn, 0.95, 0.0).is_empty());
        // Around whoever looks it has no outline, only its rings.
        let mut points = vec![];
        assert!(contour(&Behind, &Affine3A::IDENTITY, Vec3::ONE, &mut points).is_none());
        assert!(contour(&Behind, &Affine3A::from_translation(Vec3::NEG_Z * 3.0), Vec3::ONE, &mut points).is_some());
        assert!((24..=ROUND + 8).contains(&points.len()), "{}", points.len());
    }

    #[test]
    fn a_figure_is_as_tall_as_it_is_said_to_be_and_left_out_from_afar() {
        let mut points = vec![];
        let head = figure(&SIGHT, Vec3::ZERO, 1.8, &mut points).expect("somebody");
        let (top, foot) = (head.0.y - head.1, points[0].y);
        assert!((foot - top - 180.0).abs() < 2.0, "{foot} {top}");
        assert!(figure(&SIGHT, Vec3::ZERO, 0.05, &mut points).is_none());
    }

    #[test]
    fn an_arrow_is_hit_on_its_line_and_drawn_only_in_front_of_the_camera() {
        let arrow = |z: f32| {
            let at = Vec3::Z * z;
            Shape::new(Form::Arrow { from: at, to: at + Vec3::X, side: Vec3::Y * 0.1 }).of(1).lined(2.0, Color::WHITE)
        };
        let shapes: Shapes = [arrow(0.0)].into_iter().collect();
        assert_eq!(shapes.under(&SIGHT, SIGHT.point(Vec2::new(0.5, 0.0))), [1]);
        assert!(shapes.under(&SIGHT, SIGHT.point(Vec2::new(0.5, 0.3))).is_empty());
        let is_drawn = |z: f32| {
            let mut list = DrawList::default();
            [arrow(z)].into_iter().collect::<Shapes>().paint(&mut list, &Behind);
            !list.is_empty()
        };
        assert!(is_drawn(-1.0) && !is_drawn(1.0));
    }

    #[test]
    fn a_shape_without_an_id_is_only_to_be_looked_at() {
        let shape = Shape::new(Form::Dot { at: Vec3::ZERO, size: 5.0 }).filled(Color::WHITE);
        let shapes: Shapes = [shape].into_iter().collect();
        assert!(shapes.under(&SIGHT, SIGHT.origin).is_empty());
    }

    /// How many calls a line makes that goes from in front of the camera to behind it.
    #[test]
    fn a_line_is_drawn_as_far_as_it_is_in_front_of_the_camera() {
        let line = |depths: &[f32], is_closed| {
            let places = depths.iter().enumerate().map(|(x, z)| Vec3::new(x as f32 * 0.1, 0.0, *z)).collect();
            let shape = Shape::new(Form::Line { places, is_closed }).lined(2.0, Color::WHITE);
            let mut list = DrawList::default();
            [shape].into_iter().collect::<Shapes>().paint(&mut list, &Behind);
            list
        };
        assert!(line(&[1.0, 1.0], false).is_empty());
        assert!(!line(&[-1.0, -1.0, 1.0], false).is_empty());
        // Only one place of it is seen, and that is no line.
        assert!(line(&[-1.0, 1.0, 1.0], false).is_empty());
        assert!(!line(&[-1.0, 1.0, -1.0], true).is_empty());
    }
}
