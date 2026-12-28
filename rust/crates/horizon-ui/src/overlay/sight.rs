//! Where the places of a scene are on the screen.

use glam::{Vec2, Vec3};
use horizon_core::Rect;

/// Turns a place of a scene into a point of the window and back. A camera in 3D has one, and [`FlatSight`] is the one of a
/// scene in 2D or a board.
pub trait Sight {
    /// Where a place is in the window, `None` for one behind the camera.
    fn on_screen(&self, place: Vec3) -> Option<Vec2>;

    /// How much of the scene one logical pixel covers at a place.
    fn per_pixel(&self, place: Vec3) -> f32;

    /// How far a place is from whoever looks. The smaller one of two is in front.
    fn depth(&self, place: Vec3) -> f32;

    /// Where a point of the window looks from, and the direction.
    fn ray(&self, point: Vec2) -> (Vec3, Vec3);
}

/// How far in front of it a flat scene is looked at from. Any number does, since nothing gets smaller there.
const BEFORE: f32 = 1.0;

/// A flat scene that is moved and made larger, and never turned. Its places have 0 for the depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlatSight {
    /// Where the origin of the scene is in the window.
    pub origin: Vec2,
    /// How many logical pixels a unit is.
    pub zoom: f32,
    /// Whether greater numbers are further up, as in a scene of a game. On a board they are further down.
    pub is_up: bool,
}

impl FlatSight {
    fn way(self) -> Vec2 {
        Vec2::new(self.zoom, if self.is_up { -self.zoom } else { self.zoom })
    }

    /// Where a place is in the window.
    #[must_use]
    pub fn point(self, place: Vec2) -> Vec2 {
        self.origin + place * self.way()
    }

    /// What place a point of the window shows.
    #[must_use]
    pub fn place(self, point: Vec2) -> Vec2 {
        (point - self.origin) / self.way()
    }

    /// Where a part of the scene is in the window.
    #[must_use]
    pub fn area(self, part: Rect) -> Rect {
        Rect::from_corners(self.point(part.min()), self.point(part.max()))
    }

    /// The part of the scene that is seen in `room`.
    #[must_use]
    pub fn seen(self, room: Rect) -> Rect {
        Rect::from_corners(self.place(room.min()), self.place(room.max()))
    }
}

impl Sight for FlatSight {
    fn on_screen(&self, place: Vec3) -> Option<Vec2> {
        Some(self.point(place.truncate()))
    }

    fn per_pixel(&self, _place: Vec3) -> f32 {
        1.0 / self.zoom
    }

    fn depth(&self, place: Vec3) -> f32 {
        BEFORE - place.z
    }

    fn ray(&self, point: Vec2) -> (Vec3, Vec3) {
        (self.place(point).extend(BEFORE), Vec3::NEG_Z)
    }
}

/// How far along a line the place is that is nearest to a ray. `None` when they run side by side.
#[must_use]
pub fn line_meets((from, to): (Vec3, Vec3), at: Vec3, way: Vec3) -> Option<f32> {
    let slope = way.dot(to);
    let rest = 1.0 - slope * slope;
    let between = at - from;
    (rest > 1e-4).then(|| (slope * between.dot(to) - between.dot(way)) / rest)
}

/// Where a ray meets a plane in front of it.
#[must_use]
pub fn plane_meets((from, to): (Vec3, Vec3), at: Vec3, normal: Vec3) -> Option<Vec3> {
    let slope = to.dot(normal);
    let away = (at - from).dot(normal) / slope;
    (slope.abs() > 1e-4 && away > 0.0).then(|| from + to * away)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_on_the_screen_is_found_again() {
        for is_up in [true, false] {
            let sight = FlatSight { origin: Vec2::new(400.0, 300.0), zoom: 2.5, is_up };
            let place = Vec2::new(-12.0, 31.0);
            let point = sight.point(place);
            assert_eq!(point.y < 300.0, is_up);
            assert!(sight.place(point).distance(place) < 1e-4);
            let hit = plane_meets(sight.ray(point), Vec3::ZERO, Vec3::Z).expect("it looks at the scene");
            assert!(hit.distance(place.extend(0.0)) < 1e-4);
        }
    }

    #[test]
    fn a_part_of_a_scene_that_goes_up_is_a_rectangle_of_the_window() {
        let sight = FlatSight { origin: Vec2::new(100.0, 100.0), zoom: 2.0, is_up: true };
        let part = Rect::new(10.0, 10.0, 20.0, 5.0);
        assert_eq!(sight.area(part), Rect::new(120.0, 70.0, 40.0, 10.0));
        assert_eq!(sight.seen(Rect::new(120.0, 70.0, 40.0, 10.0)), part);
    }

    #[test]
    fn the_nearest_place_on_an_axis_is_the_one_the_pointer_shows() {
        let ray = (Vec3::new(3.0, 0.0, 5.0), Vec3::NEG_Z);
        assert_eq!(line_meets(ray, Vec3::ZERO, Vec3::X), Some(3.0));
        assert_eq!(line_meets(ray, Vec3::ZERO, Vec3::Z), None);
        assert_eq!(plane_meets(ray, Vec3::ZERO, Vec3::Z), Some(Vec3::new(3.0, 0.0, 0.0)));
        assert_eq!(plane_meets(ray, Vec3::new(0.0, 0.0, 9.0), Vec3::Z), None);
    }
}
