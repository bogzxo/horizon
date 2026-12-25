//! A convex body with flat sides, and what a plane leaves of it. Pieces of things that break are cut with it, and what
//! floats has a part below the surface.
//!
//! Everything is worked out with `+`, `-`, `*`, `/` and `sqrt` in 64 bits, so every processor comes to the same bits.

use glam::DVec3;

/// All points with `normal.dot(p) <= distance` are inside. `normal` has the length 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: DVec3,
    pub distance: f64,
}

impl Plane {
    /// `None` for a normal without a direction.
    pub fn new(normal: DVec3, distance: f64) -> Option<Self> {
        let length = normal.length();
        (length > 0.0 && length.is_finite() && distance.is_finite())
            .then(|| Self { normal: normal / length, distance: distance / length })
    }

    /// Through `point`, which is inside together with whatever lies against `normal`.
    pub fn through(point: DVec3, normal: DVec3) -> Option<Self> {
        Self::new(normal, normal.dot(point))
    }

    /// How far `point` is outside. Negative inside.
    pub fn above(&self, point: DVec3) -> f64 {
        self.normal.dot(point) - self.distance
    }
}

/// One side of a [`Convex`].
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub plane: Plane,
    /// Numbers of points, counter-clockwise as seen from outside.
    pub corners: Vec<u32>,
    /// Whatever the cut that made it was called.
    pub tag: u32,
}

/// What [`Convex::cut`] has done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// All of it was inside.
    Missed,
    /// A part is gone.
    Cut,
    /// Nothing was inside, and nothing is left.
    Gone,
}

/// A closed body whose sides are flat and which bends inwards nowhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Convex {
    pub points: Vec<DVec3>,
    pub sides: Vec<Side>,
}

impl Convex {
    /// The tags of a box: its sides against -X, +X, -Y, +Y, -Z and +Z.
    pub const BOX: [u32; 6] = [u32::MAX - 5, u32::MAX - 4, u32::MAX - 3, u32::MAX - 2, u32::MAX - 1, u32::MAX];

    /// Empty if the corners leave it no volume.
    pub fn block(low: DVec3, high: DVec3) -> Self {
        if !(low.is_finite() && high.is_finite() && low.cmplt(high).all()) {
            return Self::default();
        }
        let corner = |i: u32| {
            DVec3::new(
                if i & 1 == 0 { low.x } else { high.x },
                if i & 2 == 0 { low.y } else { high.y },
                if i & 4 == 0 { low.z } else { high.z },
            )
        };
        let side = |at: usize, normal: DVec3, distance: f64, corners: [u32; 4]| Side {
            plane: Plane { normal, distance },
            corners: corners.to_vec(),
            tag: Self::BOX[at],
        };
        Self {
            points: (0..8).map(corner).collect(),
            sides: vec![
                side(0, DVec3::NEG_X, -low.x, [0, 4, 6, 2]),
                side(1, DVec3::X, high.x, [1, 3, 7, 5]),
                side(2, DVec3::NEG_Y, -low.y, [0, 1, 5, 4]),
                side(3, DVec3::Y, high.y, [2, 6, 7, 3]),
                side(4, DVec3::NEG_Z, -low.z, [0, 2, 3, 1]),
                side(5, DVec3::Z, high.z, [4, 5, 7, 6]),
            ],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sides.is_empty()
    }

    /// Lowest and highest corner.
    pub fn bounds(&self) -> Option<(DVec3, DVec3)> {
        let first = *self.points.first()?;
        Some(self.points.iter().fold((first, first), |(low, high), p| (low.min(*p), high.max(*p))))
    }

    /// The point furthest in a direction, as a distance along it.
    pub fn reach(&self, direction: DVec3) -> f64 {
        self.points.iter().map(|p| direction.dot(*p)).fold(f64::NEG_INFINITY, f64::max)
    }

    /// Takes away what is outside of `plane`. The new side has `tag`.
    pub fn cut(&mut self, plane: Plane, tag: u32) -> Cut {
        let Some((low, high)) = self.bounds() else { return Cut::Gone };
        // A point that is so near lies in the plane. Otherwise there would be sides thinner than what numbers can tell.
        let near = 1e-10 * (high - low).max_element().max(low.abs().max(high.abs()).max_element());
        let above: Vec<f64> = self.points.iter().map(|p| plane.above(*p)).collect();
        if above.iter().all(|d| *d <= near) {
            return Cut::Missed;
        }
        if above.iter().all(|d| *d >= -near) {
            *self = Self::default();
            return Cut::Gone;
        }
        // Edges that the plane crosses, each once: the lower number, the higher one, and the new point.
        let mut crossings: Vec<(u32, u32, u32)> = Vec::new();
        let points = &mut self.points;
        let mut cross = |a: u32, b: u32| {
            let (a, b) = (a.min(b), a.max(b));
            if let Some((_, _, point)) = crossings.iter().find(|(x, y, _)| (*x, *y) == (a, b)) {
                return *point;
            }
            let (from, to) = (above[a as usize], above[b as usize]);
            let point = points[a as usize].lerp(points[b as usize], from / (from - to));
            points.push(point);
            crossings.push((a, b, points.len() as u32 - 1));
            points.len() as u32 - 1
        };
        // The edges of the new side.
        let mut rim: Vec<(u32, u32)> = Vec::new();
        let old = above.len() as u32;
        let lies = |point: u32| point >= old || above[point as usize].abs() <= near;
        self.sides.retain_mut(|side| {
            let is_out = |point: u32| above[point as usize] > near;
            if side.corners.iter().any(|corner| is_out(*corner)) {
                let mut kept = Vec::with_capacity(side.corners.len() + 1);
                for (at, corner) in side.corners.iter().enumerate() {
                    let next = side.corners[(at + 1) % side.corners.len()];
                    if !is_out(*corner) {
                        kept.push(*corner);
                    }
                    let (here, there) = (above[*corner as usize], above[next as usize]);
                    if here > near && there < -near || here < -near && there > near {
                        kept.push(cross(*corner, next));
                    }
                }
                side.corners = kept;
            }
            if side.corners.len() < 3 || side.corners.iter().all(|corner| lies(*corner)) {
                return false;
            }
            for (at, corner) in side.corners.iter().enumerate() {
                let next = side.corners[(at + 1) % side.corners.len()];
                if lies(*corner) && lies(next) {
                    // The neighbour goes the other way round.
                    rim.push((next, *corner));
                }
            }
            true
        });
        let corners = ring(&mut rim).unwrap_or_else(|| around(points, &rim, plane.normal));
        if corners.len() >= 3 {
            self.sides.push(Side { plane, corners, tag });
        }
        self.tidy();
        if self.sides.len() < 4 {
            *self = Self::default();
            return Cut::Gone;
        }
        Cut::Cut
    }

    /// Moves every point and makes one of those that come to lie in the same place. Sides that this leaves without an area are
    /// gone, and so is the body if fewer than four are left.
    pub fn moved(&self, to: impl Fn(DVec3) -> DVec3) -> Self {
        let mut points: Vec<DVec3> = Vec::with_capacity(self.points.len());
        let places: Vec<u32> = self
            .points
            .iter()
            .map(|p| {
                let p = to(*p) + 0.0;
                points.iter().position(|known| *known == p).unwrap_or_else(|| {
                    points.push(p);
                    points.len() - 1
                }) as u32
            })
            .collect();
        let mut sides = self.sides.clone();
        sides.retain_mut(|side| {
            side.corners.iter_mut().for_each(|corner| *corner = places[*corner as usize]);
            side.corners.dedup();
            while side.corners.len() > 1 && side.corners.first() == side.corners.last() {
                side.corners.pop();
            }
            let normal = area(&points, &side.corners);
            if let Some(plane) = side.corners.first().and_then(|first| Plane::through(points[*first as usize], normal)) {
                side.plane = plane;
            }
            side.corners.len() >= 3 && normal != DVec3::ZERO
        });
        let mut moved = Self { points, sides };
        moved.tidy();
        if moved.sides.len() < 4 { Self::default() } else { moved }
    }

    /// Its volume and the middle of it.
    pub fn volume(&self) -> (f64, DVec3) {
        let Some(from) = self.points.first().copied() else { return (0.0, DVec3::ZERO) };
        let mut sum = Volume::from(from);
        for side in &self.sides {
            for [a, b, c] in side.triangles() {
                sum.add([a, b, c].map(|corner| self.points[corner as usize]));
            }
        }
        sum.finish()
    }

    /// The area of a side and its middle.
    pub fn area(&self, side: &Side) -> (f64, DVec3) {
        let (mut whole, mut middle) = (0.0, DVec3::ZERO);
        for [a, b, c] in side.triangles() {
            let [a, b, c] = [a, b, c].map(|corner| self.points[corner as usize]);
            let area = (b - a).cross(c - a).length() * 0.5;
            whole += area;
            middle += (a + b + c) * (area / 3.0);
        }
        if whole > 0.0 { (whole, middle / whole) } else { (0.0, middle) }
    }

    /// Leaves out the points that no side has.
    fn tidy(&mut self) {
        let mut places = vec![u32::MAX; self.points.len()];
        let mut points = Vec::with_capacity(self.points.len());
        for corner in self.sides.iter_mut().flat_map(|side| &mut side.corners) {
            let place = &mut places[*corner as usize];
            if *place == u32::MAX {
                *place = points.len() as u32;
                points.push(self.points[*corner as usize]);
            }
            *corner = *place;
        }
        self.points = points;
    }
}

impl Side {
    /// All from its first corner.
    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        let first = self.corners.first().copied().unwrap_or(0);
        self.corners.windows(2).skip(1).map(move |pair| [first, pair[0], pair[1]])
    }
}

/// Adds up the volume of a closed surface, triangle by triangle, and its middle.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    from: DVec3,
    /// Six times it.
    volume: f64,
    /// Twenty-four times it, seen from `from`.
    middle: DVec3,
}

impl From<DVec3> for Volume {
    /// Any point will do. One that is near loses fewer digits.
    fn from(from: DVec3) -> Self {
        Self { from, volume: 0.0, middle: DVec3::ZERO }
    }
}

impl Volume {
    /// Counter-clockwise as seen from outside.
    pub fn add(&mut self, corners: [DVec3; 3]) {
        let [a, b, c] = corners.map(|p| p - self.from);
        let volume = a.dot(b.cross(c));
        self.volume += volume;
        self.middle += (a + b + c) * volume;
    }

    /// The volume and its middle.
    pub fn finish(self) -> (f64, DVec3) {
        if self.volume == 0.0 {
            return (0.0, self.from);
        }
        (self.volume / 6.0, self.from + self.middle / (self.volume * 4.0))
    }
}

/// The part of a flat side whose corners are below 0, for a surface that may be higher at one corner than at another. `corners`
/// are the points and how far each is above the surface. It calls `into` with the corners that are left, in their order, and
/// makes no list, since it is asked for every side of every floating thing in every step.
///
/// The two calls with `true` are where the edge crosses the surface.
pub fn below(corners: impl Iterator<Item = (DVec3, f64)> + Clone, mut into: impl FnMut(DVec3, bool)) {
    let after = corners.clone().skip(1).chain(corners.clone().take(1));
    for ((here, high), (there, next)) in corners.zip(after) {
        if high <= 0.0 {
            into(here, false);
        }
        if (high < 0.0 && next > 0.0) || (high > 0.0 && next < 0.0) {
            into(here.lerp(there, high / (high - next)), true);
        }
    }
}

/// Twice the area, along the normal.
fn area(points: &[DVec3], corners: &[u32]) -> DVec3 {
    let at = |corner: u32| points[corner as usize];
    let Some(from) = corners.first().map(|first| at(*first)) else { return DVec3::ZERO };
    corners.windows(2).skip(1).map(|pair| (at(pair[0]) - from).cross(at(pair[1]) - from)).sum()
}

/// The edges as one round. `None` if they aren't one.
fn ring(edges: &mut Vec<(u32, u32)>) -> Option<Vec<u32>> {
    let doubled: Vec<_> = edges.iter().copied().filter(|(a, b)| edges.contains(&(*b, *a))).collect();
    edges.retain(|edge| !doubled.contains(edge));
    let first = edges.first()?.0;
    let mut round = vec![first];
    loop {
        let here = *round.last()?;
        let mut next = edges.iter().filter(|(from, _)| *from == here);
        let to = next.next()?.1;
        if next.next().is_some() {
            return None;
        }
        if to == first {
            return (round.len() == edges.len()).then_some(round);
        }
        if round.len() > edges.len() {
            return None;
        }
        round.push(to);
    }
}

/// The corners of the edges in the order in which they lie around their middle.
fn around(points: &[DVec3], edges: &[(u32, u32)], normal: DVec3) -> Vec<u32> {
    let mut corners: Vec<u32> = edges.iter().flat_map(|(a, b)| [*a, *b]).collect();
    corners.sort_unstable();
    corners.dedup();
    if corners.is_empty() {
        return corners;
    }
    let middle = corners.iter().map(|corner| points[*corner as usize]).sum::<DVec3>() / corners.len() as f64;
    let across = normal.any_orthonormal_vector();
    let up = normal.cross(across);
    // Grows with the angle and needs no arc tangent.
    let angle = |corner: u32| {
        let from = points[corner as usize] - middle;
        let (x, y) = (from.dot(across), from.dot(up));
        let size = x.abs() + y.abs();
        let along = if size > 0.0 { x / size } else { 0.0 };
        if y < 0.0 { 3.0 + along } else { 1.0 - along }
    };
    corners.sort_by(|a, b| angle(*a).total_cmp(&angle(*b)).then(a.cmp(b)));
    corners
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that are the same in every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ z >> 31) >> 11) as f64 / (1u64 << 53) as f64
        }
        fn point(&mut self) -> DVec3 {
            DVec3::new(self.roll(), self.roll(), self.roll()) * 2.0 - 1.0
        }
    }

    /// Every edge has a side on each side of it, and every point is inside of every side.
    fn is_sound(body: &Convex) -> bool {
        let mut edges = std::collections::BTreeMap::new();
        for side in &body.sides {
            for (at, a) in side.corners.iter().enumerate() {
                let b = side.corners[(at + 1) % side.corners.len()];
                *edges.entry((*a.min(&b), *a.max(&b))).or_insert(0) += if *a < b { 1 } else { -1 };
                *edges.entry((*a.min(&b) + 1_000_000, *a.max(&b))).or_insert(0) += 1;
            }
        }
        let closed = edges.iter().all(|((a, _), sum)| *sum == if *a >= 1_000_000 { 2 } else { 0 });
        let inside = body.sides.iter().all(|side| body.points.iter().all(|p| side.plane.above(*p) < 1e-6));
        // Euler says so for every body without a hole.
        let corners = body.sides.iter().map(|side| side.corners.len()).sum::<usize>() / 2;
        closed && inside && body.points.len() + body.sides.len() == corners + 2
    }

    #[test]
    fn a_plane_takes_away_what_is_outside_of_it() {
        let cube = Convex::block(DVec3::splat(-1.0), DVec3::splat(1.0));
        assert!(is_sound(&cube));
        let (volume, middle) = cube.volume();
        assert!((volume - 8.0).abs() < 1e-12 && middle.length() < 1e-12);

        let mut half = cube.clone();
        assert_eq!(half.cut(Plane::new(DVec3::Y, 0.5).unwrap(), 7), Cut::Cut);
        let (volume, middle) = half.volume();
        assert!((volume - 6.0).abs() < 1e-12 && (middle - DVec3::new(0.0, -0.25, 0.0)).length() < 1e-12);
        let new = half.sides.iter().find(|side| side.tag == 7).unwrap();
        assert!((half.area(new).0 - 4.0).abs() < 1e-12);
        assert!(is_sound(&half));

        assert_eq!(half.clone().cut(Plane::new(DVec3::X, 1.0).unwrap(), 0), Cut::Missed, "it lies in a side");
        assert_eq!(half.cut(Plane::new(DVec3::X, -1.0).unwrap(), 0), Cut::Gone, "only a side is left");
        assert!(half.is_empty() && half.volume().0 == 0.0);
        assert_eq!(half.cut(Plane::new(DVec3::X, 0.0).unwrap(), 0), Cut::Gone);

        // Through four corners at once, and through one only.
        let mut prism = cube.clone();
        prism.cut(Plane::new(DVec3::new(1.0, 1.0, 0.0), 0.0).unwrap(), 1);
        assert!((prism.volume().0 - 4.0).abs() < 1e-12 && is_sound(&prism) && prism.sides.len() == 5);
        let mut corner = cube;
        assert_eq!(corner.cut(Plane::new(DVec3::ONE, 3.0).unwrap(), 1), Cut::Missed);
        assert_eq!(corner.cut(Plane::new(DVec3::ONE, 1.0).unwrap(), 1), Cut::Cut);
        assert!((corner.volume().0 - (8.0 - 8.0 / 6.0)).abs() < 1e-12 && is_sound(&corner));
    }

    #[test]
    fn both_halves_make_the_whole_however_often_it_is_cut() {
        let mut dice = Dice(3);
        for round in 0..300 {
            let size = DVec3::new(0.01 + dice.roll(), 0.01 + dice.roll(), 0.01 + dice.roll()) * 5.0;
            let mut body = Convex::block(-size, size);
            for tag in 0..40 {
                let (volume, middle) = body.volume();
                let Some(plane) = Plane::through(middle + dice.point() * size * 0.5, dice.point()) else { continue };
                let mut other = body.clone();
                let back = Plane { normal: -plane.normal, distance: -plane.distance };
                let cuts = (body.cut(plane, tag), other.cut(back, tag));
                let parts = body.volume().0 + other.volume().0;
                assert!((parts - volume).abs() < 1e-9 * volume.max(1e-3), "round {round}, cut {tag}: {parts} of {volume}");
                if body.is_empty() || body.volume().0 < other.volume().0 {
                    body = other;
                }
                assert!(is_sound(&body), "round {round}, cut {tag}, {cuts:?}");
            }
        }
    }

    /// As in a Voronoi diagram of points on a grid, where more than three planes meet in every corner.
    #[test]
    fn planes_that_meet_in_one_point_leave_a_sound_body() {
        let mut body = Convex::block(DVec3::splat(-1.0), DVec3::splat(1.0));
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let to = DVec3::new(f64::from(x), f64::from(y), f64::from(z)) * 0.6;
                    if let Some(plane) = Plane::through(to * 0.5, to) {
                        body.cut(plane, 0);
                        assert!(is_sound(&body), "{to}");
                    }
                }
            }
        }
        assert!((body.volume().0 - 0.216).abs() < 1e-9, "{}", body.volume().0);
    }

    #[test]
    fn a_body_on_a_grid_stays_closed() {
        let mut dice = Dice(11);
        for _ in 0..200 {
            let mut body = Convex::block(DVec3::splat(-1.0), DVec3::splat(1.0));
            for tag in 0..20 {
                if let Some(plane) = Plane::new(dice.point(), 0.2 + dice.roll()) {
                    body.cut(plane, tag);
                }
            }
            let on_grid = body.moved(|p| (p * 64.0).round() / 64.0);
            let edges: usize = on_grid.sides.iter().map(|side| side.corners.len()).sum();
            assert_eq!(on_grid.points.len() + on_grid.sides.len(), edges / 2 + 2);
            assert!(on_grid.moved(|p| p * DVec3::new(1.0, 0.0, 1.0)).volume().0.abs() < 1e-12);
        }
    }

    #[test]
    fn the_part_of_a_side_below_the_water_is_cut_at_each_corner_by_itself() {
        let side = [DVec3::ZERO, DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y];
        let left = |above: [f64; 4]| {
            let mut left = Vec::new();
            below(side.into_iter().zip(above), |p, edge| left.push((p, edge)));
            left
        };
        assert_eq!(left([1.0; 4]).len(), 0);
        assert_eq!(left([-1.0; 4]).len(), 4);
        let half = left([-0.5, -0.5, 0.5, 0.5]);
        assert_eq!(half[2], (DVec3::new(1.0, 0.5, 0.0), true));
        assert_eq!(half[3], (DVec3::new(0.0, 0.5, 0.0), true));
        // One corner only, and the two edges that go there.
        assert_eq!(left([-1.0, 1.0, 1.0, 1.0]).iter().filter(|(_, edge)| *edge).count(), 2);
    }
}
