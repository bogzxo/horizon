//! The camera of a [`SceneView`](super::SceneView). Plain arithmetic, so that every movement is tested without a window.

use glam::{Quat, Vec2, Vec3, vec2};
use horizon_core::Rect;

use crate::render3d::{Camera, Projection3D};

/// Radians for each logical pixel the pointer moves while looking around.
pub(super) const TURN: f32 = 0.0045;
const FASTER: f32 = 4.0;
/// How quickly it gets to the speed that is asked for, and to a place it was sent to, in 1/s.
const EAGER: f32 = 16.0;
const GLIDE: f32 = 11.0;
/// Straight up and down have no heading.
pub(super) const STEEPEST: f32 = 1.55;
const SPEEDS: (f32, f32) = (0.05, 500.0);
/// The nearest and farthest the point it turns about can be.
const REACH: (f32, f32) = (0.05, 20_000.0);

/// The keys that fly, while the camera looks around.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlyKeys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub fast: bool,
}

impl FlyKeys {
    /// To the right, up in the world, and ahead.
    fn way(self) -> Vec3 {
        let axis = |plus: bool, minus: bool| f32::from(u8::from(plus)) - f32::from(u8::from(minus));
        Vec3::new(
            axis(self.right, self.left),
            axis(self.up, self.down),
            axis(self.forward, self.back),
        )
    }
}

/// Where a scene is seen from. It flies, turns about a place, moves along with the pointer, zooms to it and glides to what it
/// should show.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewCamera {
    pub position: Vec3,
    /// To the left, and up, in radians.
    pub angles: Vec2,
    /// Metres a second.
    pub speed: f32,
    /// How far ahead the point is that it turns about, pans and zooms by.
    pub distance: f32,
    /// The vertical field of view in degrees.
    pub fov: f32,
    /// Without perspective.
    pub is_orthographic: bool,
    velocity: Vec3,
    /// Where it glides to, and the distance there.
    goal: Option<(Vec3, f32)>,
}

impl Default for ViewCamera {
    fn default() -> Self {
        Self::towards(Vec3::new(6.0, 4.5, 8.0), Vec3::ZERO)
    }
}

impl ViewCamera {
    /// One at `from` that looks to a place.
    #[must_use]
    pub fn towards(from: Vec3, to: Vec3) -> Self {
        let d = to - from;
        Self {
            position: from,
            angles: vec2((-d.x).atan2(-d.z), d.y.atan2(d.x.hypot(d.z))),
            speed: 5.0,
            distance: d.length().clamp(REACH.0, REACH.1),
            fov: 60.0,
            is_orthographic: false,
            velocity: Vec3::ZERO,
            goal: None,
        }
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.angles.x) * Quat::from_rotation_x(self.angles.y)
    }

    pub fn ahead(&self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }

    /// From the middle of the viewport to its top, at one metre.
    fn half(&self) -> f32 {
        (self.fov.to_radians() * 0.5).tan()
    }

    /// Without perspective nothing in front of the near plane is seen, so it stands far back, and further for a scene
    /// that is seen from further away. The renderer ends 10 km behind the plane, so what is looked at is never more than half of
    /// that away from it.
    fn back(&self) -> Vec3 {
        let away = (self.distance + self.distance.max(1000.0)).min(5000.0);
        self.position + self.ahead() * (self.distance - away)
    }

    /// The camera as the renderer takes it.
    pub fn render_camera(&self) -> Camera {
        let (position, projection) = if self.is_orthographic {
            (
                self.back(),
                Projection3D::Orthographic {
                    height: 2.0 * self.half() * self.distance,
                },
            )
        } else {
            (self.position, Projection3D::Perspective { fov: self.fov })
        };
        Camera {
            position,
            rotation: self.rotation(),
            projection,
            near: 0.03,
        }
    }

    /// Where a point of a viewport of this size looks from, and the direction.
    pub fn ray(&self, point: Vec2, size: Vec2) -> (Vec3, Vec3) {
        let to = (point - size * 0.5) * vec2(1.0, -1.0) * 2.0 * self.half() / size.y.max(1.0);
        let turn = self.rotation();
        if self.is_orthographic {
            let from = self.position + turn * (to * self.distance).extend(0.0);
            (from + self.back() - self.position, self.ahead())
        } else {
            (self.position, (turn * to.extend(-1.0)).normalize())
        }
    }

    /// Where a place is in a viewport of this size. `None` behind the camera.
    pub fn on_screen(&self, place: Vec3, size: Vec2) -> Option<Vec2> {
        let seen = self.rotation().inverse() * (place - self.position);
        let away = if self.is_orthographic { self.distance } else { -seen.z };
        (away > 1e-3).then(|| {
            size * 0.5 + vec2(seen.x, -seen.y) * size.y / (2.0 * self.half() * away)
        })
    }

    /// Metres that one logical pixel covers at a place.
    pub fn metres_per_pixel(&self, place: Vec3, size: Vec2) -> f32 {
        let away = if self.is_orthographic { self.distance } else { (place - self.position).dot(self.ahead()).max(1e-3) };
        2.0 * self.half() * away / size.y.max(1.0)
    }

    /// The direction in which a place is seen.
    pub fn way_to(&self, place: Vec3) -> Vec3 {
        if self.is_orthographic { self.ahead() } else { (place - self.position).normalize_or(self.ahead()) }
    }

    fn stop(&mut self) {
        (self.velocity, self.goal) = (Vec3::ZERO, None);
    }

    pub fn look(&mut self, by: Vec2) {
        self.goal = None;
        self.angles -= by * TURN;
        self.angles.x = self.angles.x.rem_euclid(std::f32::consts::TAU);
        self.angles.y = self.angles.y.clamp(-STEEPEST, STEEPEST);
    }

    /// Turns about a place, which stays where it is in the viewport.
    pub fn orbit(&mut self, by: Vec2, about: Vec3) {
        let away = self.rotation().inverse() * (self.position - about);
        self.stop();
        self.look(by * 1.4);
        self.position = about + self.rotation() * away;
        self.distance = away.length().clamp(REACH.0, REACH.1);
    }

    /// The scene follows the pointer, at the distance it turns about.
    pub fn pan(&mut self, by: Vec2, height: f32) {
        self.stop();
        let metres = 2.0 * self.half() * self.distance / height.max(1.0);
        self.position += self.rotation() * Vec3::new(-by.x, by.y, 0.0) * metres;
    }

    /// Goes towards what a point of the viewport shows, by a share of the way for each step of the wheel.
    pub fn zoom(&mut self, steps: f32, point: Vec2, size: Vec2) {
        // Steps come faster than the glide ends, and each counts from where the last one leads.
        let (at, reach) = self.goal.unwrap_or((self.position, self.distance));
        let next = (reach * 0.85_f32.powf(steps)).clamp(REACH.0, REACH.1);
        let place = if self.is_orthographic {
            // The place under the pointer stays there.
            let side = (point - size * 0.5) * vec2(1.0, -1.0) * 2.0 * self.half() / size.y.max(1.0);
            at + self.rotation() * (side * (reach - next)).extend(0.0)
        } else {
            at + self.ray(point, size).1 * (reach - next)
        };
        self.goal = Some((place, next));
    }

    pub fn change_speed(&mut self, steps: f32) {
        self.speed = (self.speed * 1.2_f32.powf(steps)).clamp(SPEEDS.0, SPEEDS.1);
    }

    /// Glides to where a box fills the viewport, looking the same way.
    pub fn frame(&mut self, low: Vec3, high: Vec3, size: Vec2) {
        let radius = ((high - low).length() * 0.5).max(0.05);
        let half = (self.half() * (size.x / size.y.max(1.0)).min(1.0)).atan();
        let away = (radius * 1.15 / half.sin()).clamp(REACH.0, REACH.1);
        self.velocity = Vec3::ZERO;
        self.goal = Some(((low + high) * 0.5 - self.ahead() * away, away));
    }

    /// Looks along an axis at the point it turned about before.
    pub fn look_along(&mut self, turn: Vec2) {
        let about = self.position + self.ahead() * self.distance;
        self.stop();
        self.angles = turn;
        self.position = about - self.ahead() * self.distance;
    }

    /// Looks from an end of an axis (0 is X, 1 is Y, 2 is Z) at the point it turned about before. `is_ahead` is the end that the axis
    /// points to. From above and below it isn't quite straight, so that the view still has an upper side.
    pub fn look_from(&mut self, axis: usize, is_ahead: bool) {
        use std::f32::consts::{FRAC_PI_2, PI};
        self.look_along(match (axis, is_ahead) {
            (0, true) => vec2(FRAC_PI_2, 0.0),
            (0, false) => vec2(-FRAC_PI_2, 0.0),
            (1, true) => vec2(0.0, -STEEPEST),
            (1, false) => vec2(0.0, STEEPEST),
            (_, true) => Vec2::ZERO,
            (_, false) => vec2(PI, 0.0),
        });
    }

    /// One frame of flying and gliding. Whether it still moves.
    pub fn step(&mut self, keys: FlyKeys, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.1);
        let way = keys.way();
        let mut moves = false;
        if way != Vec3::ZERO || self.velocity != Vec3::ZERO {
            let turn = self.rotation();
            let way = turn * Vec3::new(way.x, 0.0, -way.z) + Vec3::Y * way.y;
            let speed = self.speed * if keys.fast { FASTER } else { 1.0 };
            let wanted = way.normalize_or_zero() * speed;
            self.velocity += (wanted - self.velocity) * (1.0 - (-EAGER * dt).exp());
            if wanted == Vec3::ZERO && self.velocity.length() < self.speed * 0.01 {
                self.velocity = Vec3::ZERO;
            }
            self.position += self.velocity * dt;
            self.goal = None;
            moves = true;
        }
        if let Some((place, reach)) = self.goal {
            let share = 1.0 - (-GLIDE * dt).exp();
            self.position += (place - self.position) * share;
            self.distance += (reach - self.distance) * share;
            if self.position.distance(place) < reach * 0.001 && (self.distance - reach).abs() < reach * 0.001 {
                (self.position, self.distance, self.goal) = (place, reach, None);
            }
            moves = true;
        }
        moves
    }

    /// Is at once where it glides to.
    pub fn arrive(&mut self) {
        if let Some((place, reach)) = self.goal.take() {
            (self.position, self.distance) = (place, reach);
        }
    }

    /// Whether [`step`](Self::step) has something to do without a key.
    pub fn is_moving(&self) -> bool {
        self.goal.is_some() || self.velocity != Vec3::ZERO
    }

    /// Turns places into points of the window and back, for a viewport in this area.
    #[must_use]
    pub fn sight(&self, area: Rect) -> CameraSight {
        let rotation = self.rotation();
        CameraSight { pixels: area.height / (2.0 * self.half()), ahead: self.ahead(), to_view: rotation.inverse(), camera: self.clone(), area }
    }
}

/// Where the places of a scene are in the window, for one camera and one viewport. It has worked out what each of them needs, so
/// that thousands of icons and lines cost little. For the tools of `horizon_ui::overlay` it is a `Sight`.
#[derive(Clone, Debug)]
pub struct CameraSight {
    camera: ViewCamera,
    area: Rect,
    to_view: Quat,
    ahead: Vec3,
    /// How many logical pixels a metre is at a distance of one metre.
    pixels: f32,
}

impl CameraSight {
    pub const fn camera(&self) -> &ViewCamera {
        &self.camera
    }

    /// The viewport in the window.
    pub const fn area(&self) -> Rect {
        self.area
    }

    /// How far a place is in the direction of the camera.
    pub fn depth(&self, place: Vec3) -> f32 {
        (place - self.camera.position).dot(self.ahead)
    }

    /// Where a place is in the window, `None` for one behind the camera.
    pub fn on_screen(&self, place: Vec3) -> Option<Vec2> {
        let seen = self.to_view * (place - self.camera.position);
        let away = if self.camera.is_orthographic { self.camera.distance } else { -seen.z };
        (away > 1e-3).then(|| self.area.center() + vec2(seen.x, -seen.y) * self.pixels / away)
    }

    /// Metres that one logical pixel covers at a place.
    pub fn per_pixel(&self, place: Vec3) -> f32 {
        let away = if self.camera.is_orthographic { self.camera.distance } else { self.depth(place).max(1e-3) };
        away / self.pixels.max(1e-3)
    }

    /// Where a point of the window looks from, and the direction.
    pub fn ray(&self, point: Vec2) -> (Vec3, Vec3) {
        self.camera.ray(point - self.area.min(), self.area.size())
    }
}

#[cfg(feature = "tool-controls")]
impl horizon_ui::overlay::Sight for CameraSight {
    fn on_screen(&self, place: Vec3) -> Option<Vec2> {
        Self::on_screen(self, place)
    }

    fn per_pixel(&self, place: Vec3) -> f32 {
        Self::per_pixel(self, place)
    }

    fn depth(&self, place: Vec3) -> f32 {
        Self::depth(self, place)
    }

    fn ray(&self, point: Vec2) -> (Vec3, Vec3) {
        Self::ray(self, point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    fn settle(camera: &mut ViewCamera) {
        for _ in 0..600 {
            if !camera.step(FlyKeys::default(), 1.0 / 60.0) {
                return;
            }
        }
        panic!("it never comes to rest");
    }

    #[test]
    fn frame_selection_fits_bounds() {
        for size in [SIZE, Vec2::new(300.0, 900.0)] {
            for flat in [false, true] {
                let mut camera = ViewCamera { is_orthographic: flat, ..ViewCamera::default() };
                let (low, high) = (Vec3::new(20.0, 1.0, -7.0), Vec3::new(24.0, 9.0, -6.0));
                camera.frame(low, high, size);
                settle(&mut camera);
                let mut most = 0.0_f32;
                for corner in 0..8 {
                    let at = |axis: usize| if corner >> axis & 1 == 1 { high[axis] } else { low[axis] };
                    let seen = camera.on_screen(Vec3::new(at(0), at(1), at(2)), size).unwrap();
                    let off = ((seen - size * 0.5) / (size * 0.5)).abs();
                    assert!(off.max_element() <= 1.0, "{seen} is outside of {size}");
                    most = most.max(off.max_element());
                }
                assert!(most > 0.35, "it is far too small: {most}");
            }
        }
    }

    #[test]
    fn a_ray_goes_through_the_point_it_was_made_for() {
        for flat in [false, true] {
            let camera = ViewCamera { is_orthographic: flat, ..ViewCamera::default() };
            let point = Vec2::new(123.0, 456.0);
            let (from, way) = camera.ray(point, SIZE);
            let far = if flat { 1007.0 } else { 7.0 };
            let seen = camera.on_screen(from + way * far, SIZE).unwrap();
            assert!(seen.distance(point) < 0.05, "{seen}");
        }
    }

    /// The renderer draws up to 10 km behind the plane of such a picture.
    #[test]
    fn without_perspective_what_is_looked_at_is_drawn_from_however_far() {
        for reach in [0.05, 7.0, 900.0, 3000.0, 8000.0, 20_000.0] {
            let camera = ViewCamera { is_orthographic: true, distance: reach, ..ViewCamera::default() };
            let place = camera.position + camera.ahead() * reach;
            let behind = (place - camera.render_camera().position).dot(camera.ahead());
            assert!((1000.0..=5001.0).contains(&behind), "{behind} m from a reach of {reach}");
            // And as much room before it as the scene is wide, or half of all there is.
            assert!(behind >= reach.min(4999.0), "{behind} m from a reach of {reach}");
            let (from, _) = camera.ray(SIZE * 0.5, SIZE);
            assert!(from.distance(camera.render_camera().position) < 0.1);
        }
    }

    #[test]
    fn orbit_keeps_the_place_it_turns_about_in_the_picture() {
        let mut camera = ViewCamera::default();
        let about = Vec3::new(1.0, 0.5, -0.5);
        let before = camera.on_screen(about, SIZE).unwrap();
        camera.orbit(Vec2::new(80.0, -30.0), about);
        assert!(camera.on_screen(about, SIZE).unwrap().distance(before) < 0.05);
    }

    #[test]
    fn a_sight_says_the_same_as_its_camera() {
        let area = Rect::new(100.0, 50.0, SIZE.x, SIZE.y);
        for is_orthographic in [false, true] {
            let camera = ViewCamera { is_orthographic, ..ViewCamera::default() };
            let sight = camera.sight(area);
            for place in [Vec3::ZERO, Vec3::new(2.0, 1.0, -3.0), Vec3::new(-1.0, 0.5, 4.0)] {
                let point = camera.on_screen(place, SIZE).unwrap() + area.min();
                assert!(sight.on_screen(place).unwrap().distance(point) < 0.01);
                let covers = camera.metres_per_pixel(place, SIZE);
                assert!((sight.per_pixel(place) - covers).abs() < covers * 1e-4);
            }
            assert_eq!(sight.ray(area.center()), camera.ray(SIZE * 0.5, SIZE));
        }
        let camera = ViewCamera::default();
        let behind = camera.position - camera.ahead();
        assert!(camera.sight(area).on_screen(behind).is_none() && camera.sight(area).depth(behind) < 0.0);
    }

    #[test]
    fn pan_moves_the_scene_with_the_pointer() {
        let mut camera = ViewCamera::default();
        let place = camera.position + camera.ahead() * camera.distance;
        camera.pan(Vec2::new(40.0, 25.0), SIZE.y);
        let seen = camera.on_screen(place, SIZE).unwrap();
        assert!(seen.distance(SIZE * 0.5 + Vec2::new(40.0, 25.0)) < 0.05, "{seen}");
    }

    #[test]
    fn zoom_goes_to_what_is_under_the_pointer() {
        for flat in [false, true] {
            let mut camera = ViewCamera { is_orthographic: flat, ..ViewCamera::default() };
            let point = Vec2::new(600.0, 200.0);
            let reach = camera.distance;
            let (from, way) = camera.ray(point, SIZE);
            let place = from + way * (reach + if flat { 1000.0 } else { 0.0 });
            camera.zoom(3.0, point, SIZE);
            settle(&mut camera);
            assert!(camera.distance < reach);
            assert!(camera.on_screen(place, SIZE).unwrap().distance(point) < 0.5);
        }
    }

    #[test]
    fn flying_starts_and_ends_softly() {
        let mut camera = ViewCamera::towards(Vec3::ZERO, Vec3::NEG_Z);
        let ahead = FlyKeys { forward: true, ..FlyKeys::default() };
        camera.step(ahead, 1.0 / 60.0);
        let first = -camera.position.z;
        for _ in 0..60 {
            camera.step(ahead, 1.0 / 60.0);
        }
        let before = -camera.position.z;
        camera.step(ahead, 1.0 / 60.0);
        assert!(first > 0.0 && first < (-camera.position.z - before) * 0.5);
        settle(&mut camera);
        assert!(!camera.is_moving());
    }
}
