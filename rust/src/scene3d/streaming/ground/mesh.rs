use super::super::{CELL, Detail, Node, Placement};
use super::Land;
use glam::{Affine3, Mat3, Vec2, Vec3};

use crate::terrain::{Area, Part, on_cell};

fn step(detail: Detail) -> f32 {
    match detail {
        Detail::Trees => 2.0,
        Detail::Groups => 8.0,
        Detail::Canopy => CELL,
    }
}

// Match the coarse edge on both sides even while a neighboring cell changes LOD.
fn vertex(p: Vec2, detail: Detail, height: &impl Fn(Vec2) -> f32) -> f32 {
    if detail == Detail::Trees {
        let coarse = step(Detail::Groups);
        let (axis, offset) = if p.x % CELL == 0.0 {
            (Vec2::Y, p.y.rem_euclid(coarse))
        } else if p.y % CELL == 0.0 {
            (Vec2::X, p.x.rem_euclid(coarse))
        } else {
            return height(p);
        };
        if offset != 0.0 {
            let start = p - axis * offset;
            let a = height(start);
            return a + (height(start + axis * coarse) - a) * (offset / coarse);
        }
    }
    height(p)
}

pub(super) fn grid(key: Node, detail: Detail, height: impl Fn(Vec2) -> f32) -> Part {
    let cell = if detail == Detail::Canopy { key.size() / 16.0 } else { step(detail) };
    let min = (key.min() / cell).as_ivec2();
    let area = Area::new(min, min + glam::IVec2::splat((key.size() / cell) as i32 + 1));
    Part::sample(area, cell, |p| vertex(p, detail, &height))
}

// The shared right triangle has a 128 m leg. Keep its vertical axis for
// skirts and for the trunks of canopy instances on the same plane.
fn triangle(origin: Vec2, width: f32, y: f32, east: f32, south: f32) -> Affine3 {
    let x = Vec3::new(width, east - y, 0.0) / CELL;
    let z = Vec3::new(0.0, south - y, width) / CELL;
    Affine3 { matrix3: Mat3::from_cols(x, Vec3::Y, z), translation: Vec3::new(origin.x, y, origin.y) }
}

impl Land {
    pub fn plane(&self, key: Node, flip: bool, height: impl Fn(Vec2) -> f32) -> Affine3 {
        let size = key.size();
        let origin = if flip { key.min() + Vec2::splat(size) } else { key.min() };
        let width = if flip { -size } else { size };
        triangle(origin, width, height(origin), height(origin + width * Vec2::X), height(origin + width * Vec2::Y))
    }

    /// Height and gradient on the rendered triangle in a 128 m leaf cell.
    pub fn surface(&self, p: Vec2, detail: Detail, height: impl Fn(Vec2) -> f32) -> (f32, Vec2) {
        let step = step(detail);
        let base = (p / step).floor() * step;
        let f = (p - base) / step;
        let mut corners = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|offset| vertex(base + offset * step, detail, &height));
        // The shared canopy template has a fixed diagonal.
        if detail == Detail::Canopy {
            if f.element_sum() <= 1.0 {
                corners[3] = corners[1] + corners[2] - corners[0];
            } else {
                corners[0] = corners[1] + corners[2] - corners[3];
            }
        }
        let (y, slope) = on_cell(corners, f);
        (y, slope / step)
    }

    pub fn triangulate(&self, key: Node, detail: Detail, template: usize, height: impl Fn(Vec2) -> f32, out: &mut Vec<Placement>) {
        assert_eq!(detail, Detail::Canopy);
        for flip in [false, true] {
            out.push(Placement { template, transform: self.plane(key, flip, &height), tint: u32::MAX });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_follow_both_triangles_and_the_carved_bed() {
        let land = Land::new(112, 4831);
        let height = |p: Vec2| land.height(p) - 5.0 * (1.0 - p.x.abs() / 30.0).max(0.0);
        let key = Node { x: -1, z: -2, level: 0 };
        for detail in [Detail::Trees, Detail::Groups] {
            let part = grid(key, detail, height);
            let surface = part.surface();
            for triangle in surface.triangles {
                let [a, b, c] = triangle.map(|index| surface.positions[index as usize]);
                let center = (a + b + c) / 3.0;
                let p = Vec2::new(center.x, center.z);
                let (y, grad) = land.surface(p, detail, height);
                assert!((y - center.y).abs() < 0.0001);
                assert_eq!(part.surface_at(p), Some((y, grad)));
            }
        }
        for flip in [false, true] {
            let m = land.plane(key, flip, height);
            let p = m.transform_point3(Vec3::new(13.0, 0.0, 45.0));
            let y = land.surface(Vec2::new(p.x, p.z), Detail::Canopy, height).0;
            assert!((y - p.y).abs() < 0.0001);
        }
    }

    #[test]
    fn adjacent_lods_match_on_both_axes() {
        for seed in [0, 73, 4831, u32::MAX] {
            let land = Land::new(352, seed);
            for axis in [Vec2::X, Vec2::Y] {
                for i in -256..=256 {
                    let p = axis * i as f32 - axis.perp() * CELL;
                    let at = |detail| land.surface(p, detail, |q| land.height(q)).0;
                    assert!((at(Detail::Trees) - at(Detail::Groups)).abs() < 0.0001);
                }
            }
        }
    }
}
