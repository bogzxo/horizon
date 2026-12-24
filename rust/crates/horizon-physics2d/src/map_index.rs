//! The map as particles see it: a flat list of shapes sorted into a grid, so a particle is only
//! tested against the shapes near it. C# `PhysicsStaticGrid` as the particle groups use it
//! (`IsNearAnyShape`, `Contains`, `IntersectsSegment`, `TryIntersectSegment`, `SeparateCircle`).

use glam::Vec2;

use crate::shape::ColliderShape;

/// Cell size of the index, the same as the world's static grid.
const CELL: f32 = 32.0;
/// A map with more cells than this has larger ones, so that a single shape far away doesn't take all memory.
const MOST_CELLS: i64 = 1 << 20;

#[derive(Debug, Clone, Default)]
pub(crate) struct MapIndex {
    shapes: Vec<(ColliderShape, Vec2)>,
    bounds: Vec<(Vec2, Vec2)>,
    min: Vec2,
    max: Vec2,
    origin: Vec2,
    cell: f32,
    width: i32,
    height: i32,
    cells: Vec<Vec<u32>>,
}

impl MapIndex {
    pub fn build(shapes: Vec<(ColliderShape, Vec2)>) -> Self {
        let bounds: Vec<(Vec2, Vec2)> = shapes
            .iter()
            .map(|(shape, pos)| crate::particle::shape_world_aabb(shape, *pos))
            .collect();
        let count = shapes.len();
        let mut index = Self {
            shapes,
            bounds,
            min: Vec2::splat(f32::MAX),
            max: Vec2::splat(f32::MIN),
            origin: Vec2::ZERO,
            cell: CELL,
            width: 0,
            height: 0,
            cells: Vec::new(),
        };
        if count == 0 {
            return index;
        }
        for (bmin, bmax) in &index.bounds {
            index.min = index.min.min(*bmin);
            index.max = index.max.max(*bmax);
        }
        index.origin = index.min;
        // A size that isn't a number or has no end leaves one cell, which is a list of everything.
        let size = index.max - index.min;
        let size = if size.is_finite() { size } else { Vec2::ZERO };
        let cells = |cell: f32| (size / cell).to_array().map(|count| (count as i64).saturating_add(1));
        while cells(index.cell).into_iter().fold(1, i64::saturating_mul) > MOST_CELLS {
            index.cell *= 2.0;
        }
        [index.width, index.height] = cells(index.cell).map(|count| count as i32);
        index.cells = vec![Vec::new(); (index.width * index.height) as usize];
        for i in 0..count {
            let (bmin, bmax) = index.bounds[i];
            let (x0, y0, x1, y1) = index.cell_range(bmin, bmax);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    index.cells[(y * index.width + x) as usize].push(i as u32);
                }
            }
        }
        index
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    pub fn shapes(&self) -> &[(ColliderShape, Vec2)] {
        &self.shapes
    }

    /// The box around the whole map.
    pub fn bounds(&self) -> Option<(Vec2, Vec2)> {
        (!self.is_empty()).then_some((self.min, self.max))
    }

    fn cell_range(&self, min: Vec2, max: Vec2) -> (i32, i32, i32, i32) {
        let inv = 1.0 / self.cell;
        let x0 = (((min.x - self.origin.x) * inv).floor() as i32).clamp(0, self.width - 1);
        let y0 = (((min.y - self.origin.y) * inv).floor() as i32).clamp(0, self.height - 1);
        let x1 = (((max.x - self.origin.x) * inv).floor() as i32).clamp(0, self.width - 1);
        let y1 = (((max.y - self.origin.y) * inv).floor() as i32).clamp(0, self.height - 1);
        (x0, y0, x1, y1)
    }

    /// Calls `visit` once for every shape whose box touches `min..max`, nearest cells first.
    pub fn for_each_near(&self, min: Vec2, max: Vec2, mut visit: impl FnMut(usize)) {
        if self.is_empty()
            || max.x < self.min.x
            || max.y < self.min.y
            || min.x > self.max.x
            || min.y > self.max.y
        {
            return;
        }
        let (x0, y0, x1, y1) = self.cell_range(min, max);
        for y in y0..=y1 {
            for x in x0..=x1 {
                for &i in &self.cells[(y * self.width + x) as usize] {
                    // A shape sits in every cell it covers and is visited from the first of them
                    // the query covers too.
                    let (bmin, bmax) = self.bounds[i as usize];
                    let (ex0, ey0, _, _) = self.cell_range(bmin, bmax);
                    if x == ex0.max(x0) && y == ey0.max(y0) {
                        visit(i as usize);
                    }
                }
            }
        }
    }

    /// Whether anything of the map has a box within `reach` of the point.
    pub fn is_near(&self, point: Vec2, reach: f32) -> bool {
        let mut near = false;
        self.for_each_near(
            point - Vec2::splat(reach),
            point + Vec2::splat(reach),
            |i| {
                let (bmin, bmax) = self.bounds[i];
                if point.x >= bmin.x - reach
                    && point.x <= bmax.x + reach
                    && point.y >= bmin.y - reach
                    && point.y <= bmax.y + reach
                {
                    near = true;
                }
            },
        );
        near
    }

    /// Whether the point is inside of anything of the map.
    pub fn contains(&self, point: Vec2) -> bool {
        let mut inside = false;
        self.for_each_near(point, point, |i| {
            if !inside {
                let (shape, pos) = &self.shapes[i];
                inside = crate::particle::shape_contains_point(shape, *pos, point, 0.0).is_some();
            }
        });
        inside
    }

    /// The first thing of the map the segment from `from` to `to` runs into, as how far along it
    /// (0 to 1) and the way that face of it points.
    pub fn segment_hit(&self, from: Vec2, to: Vec2) -> Option<(f32, Vec2)> {
        let delta = to - from;
        let length = delta.length();
        if length <= 1e-6 {
            return None;
        }
        let dir = delta / length;
        let mut best: Option<(f32, Vec2)> = None;
        self.for_each_near(from.min(to), from.max(to), |i| {
            let (shape, pos) = &self.shapes[i];
            if let Some((distance, normal)) =
                crate::ray::raycast_shape(shape, *pos, from, dir, length)
            {
                let t = distance / length;
                if best.is_none_or(|(b, _)| t < b) {
                    best = Some((t, normal));
                }
            }
        });
        best
    }

    pub fn intersects_segment(&self, from: Vec2, to: Vec2) -> bool {
        self.segment_hit(from, to).is_some()
    }

    /// Pushes a circle out of everything of the map it overlaps. `contact` is set to the way the
    /// hardest push pointed, left alone if there was none.
    pub fn separate_circle(&self, position: &mut Vec2, radius: f32, contact: &mut Vec2) {
        let reach = Vec2::splat(radius);
        // Getting out of one shape can mean getting into the next, a few rounds sort it out
        for _ in 0..3 {
            let mut moved = false;
            let at = *position;
            self.for_each_near(at - reach, at + reach, |i| {
                let (shape, pos) = &self.shapes[i];
                if let Some((normal, depth)) =
                    crate::particle::shape_contains_point(shape, *pos, *position, radius)
                {
                    *position += normal * depth;
                    *contact = normal;
                    moved = true;
                }
            });
            if !moved {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(min: Vec2, size: Vec2) -> (ColliderShape, Vec2) {
        (ColliderShape::rectangle(min, size), Vec2::ZERO)
    }

    /// C#: `Pass7CoreStartupPhysicsTests.PhysicsStaticGrid_uses_rectangle_fast_path_and_deduplicates_multi_cell_shapes`
    #[test]
    fn a_wide_shape_is_found_once_and_pushed_out_once() {
        // One wide rectangle spanning several 32 unit cells, [0..160] x [0..10]
        let map = MapIndex::build(vec![rect(Vec2::ZERO, Vec2::new(160.0, 10.0))]);

        assert!(map.contains(Vec2::new(32.0, 5.0)));
        assert!(!map.contains(Vec2::new(32.0, 15.0)));

        // However many cells a query covers, a shape is visited once
        let mut visits = 0;
        map.for_each_near(Vec2::new(-10.0, -10.0), Vec2::new(200.0, 20.0), |_| {
            visits += 1
        });
        assert_eq!(1, visits);

        // A particle straddling the boundary between two cells is pushed out once, by 2, to y = 13
        let mut at = Vec2::new(32.0, 11.0);
        let mut contact = Vec2::ZERO;
        map.separate_circle(&mut at, 3.0, &mut contact);
        assert!((at.x - 32.0).abs() < 1e-4);
        assert!((at.y - 13.0).abs() < 1e-4);
        assert_eq!(Vec2::Y, contact);

        // A segment across several cells hits the top face halfway
        let (t, normal) = map
            .segment_hit(Vec2::new(20.0, 20.0), Vec2::new(44.0, 0.0))
            .expect("the segment crosses the top face");
        assert!((t - 0.5).abs() < 1e-3, "t = {t}");
        assert_eq!(Vec2::Y, normal);
        assert!(map.intersects_segment(Vec2::new(20.0, 20.0), Vec2::new(44.0, 0.0)));
        assert!(!map.intersects_segment(Vec2::new(20.0, 20.0), Vec2::new(44.0, 15.0)));
    }

    /// C#: `Pass6PhysicsAndCoreTests.StaticGrid_near_mask_rejects_interior_and_preserves_boundary_and_large_reach_queries`
    #[test]
    fn near_is_exact_at_the_boundary_and_at_any_reach() {
        // Two walls far apart, so the middle is more than a cell away from both
        let map = MapIndex::build(vec![
            rect(Vec2::ZERO, Vec2::new(16.0, 16.0)),
            rect(Vec2::new(320.0, 320.0), Vec2::new(16.0, 16.0)),
        ]);

        assert!(!map.is_empty());
        assert!(!map.is_near(Vec2::new(160.0, 160.0), 32.0));
        // Right on the edge of the reach it is near, a unit past it it is not
        assert!(map.is_near(Vec2::new(-32.0, 0.0), 32.0));
        assert!(!map.is_near(Vec2::new(-33.0, 0.0), 32.0));
        assert!(map.is_near(Vec2::new(20.0, 8.0), 8.0));
        // Far further than a cell
        assert!(map.is_near(Vec2::new(160.0, 160.0), 200.0));
    }

    /// One shape far away costs no memory worth naming, and everything is still found.
    #[test]
    fn a_shape_far_away_makes_the_cells_larger() {
        let far = Vec2::new(3e6, -4e6);
        for end in [far, Vec2::new(1e30, 1e30), Vec2::new(f32::INFINITY, 0.0)] {
            let map = MapIndex::build(vec![
                rect(Vec2::ZERO, Vec2::new(16.0, 16.0)),
                rect(Vec2::new(320.0, 320.0), Vec2::new(16.0, 16.0)),
                rect(end, Vec2::new(16.0, 16.0)),
            ]);
            assert!(map.cells.len() as i64 <= MOST_CELLS, "{end}: {}", map.cells.len());
            assert!(map.contains(Vec2::new(8.0, 8.0)) && map.contains(Vec2::new(328.0, 328.0)), "{end}");
            assert!(!map.contains(Vec2::new(100.0, 100.0)), "{end}");
        }
        assert!(MapIndex::build(vec![rect(Vec2::ZERO, Vec2::ONE), rect(far, Vec2::new(16.0, 16.0))]).contains(far + 8.0));
    }

    #[test]
    fn nothing_is_near_nothing() {
        let map = MapIndex::build(Vec::new());
        assert!(map.is_empty());
        assert!(map.bounds().is_none());
        assert!(!map.is_near(Vec2::ZERO, 1000.0));
        assert!(!map.contains(Vec2::ZERO));
        assert!(map.segment_hit(Vec2::ZERO, Vec2::X * 10.0).is_none());
    }

    /// Adding a circle beside the rectangles does not change what the rectangles answer.
    #[test]
    fn a_mix_of_shapes_still_answers() {
        let map = MapIndex::build(vec![
            rect(Vec2::ZERO, Vec2::new(160.0, 10.0)),
            (
                ColliderShape::circle(Vec2::new(80.0, 40.0), 5.0),
                Vec2::ZERO,
            ),
        ]);
        assert!(map.contains(Vec2::new(80.0, 40.0)));
        assert!(map.contains(Vec2::new(32.0, 5.0)));
        assert!(!map.contains(Vec2::new(80.0, 60.0)));
    }
}
