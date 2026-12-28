use super::super::{CELL, Detail, Node, Placement};
use super::Land;
use glam::{Affine3, Mat3, Vec2, Vec3};

fn divisions(detail: Detail) -> usize {
    match detail {
        Detail::Trees => 8,
        Detail::Groups => 4,
        Detail::Canopy => 1,
    }
}

// A finer tile must meet the line between the two coarse samples on a cell boundary.
// Both sides apply the same rule even while a neighbor is being replaced.
fn vertex(p: Vec2, detail: Detail, height: &impl Fn(Vec2) -> f32) -> f32 {
    if detail == Detail::Trees {
        let half = CELL / divisions(detail) as f32;
        let k = (p / half).as_ivec2();
        let along = if k.x % 8 == 0 && k.y % 2 != 0 {
            Vec2::Y
        } else if k.y % 8 == 0 && k.x % 2 != 0 {
            Vec2::X
        } else {
            return height(p);
        };
        return (height(p - along * half) + height(p + along * half)) * 0.5;
    }
    height(p)
}

// The shared right triangle has a 128 m leg. Keep its vertical axis for
// skirts and for the trunks of canopy instances on the same plane.
fn triangle(origin: Vec2, width: f32, y: f32, east: f32, south: f32) -> Affine3 {
    let x = Vec3::new(width, east - y, 0.0) / CELL;
    let z = Vec3::new(0.0, south - y, width) / CELL;
    Affine3 {
        matrix3: Mat3::from_cols(x, Vec3::Y, z),
        translation: Vec3::new(origin.x, y, origin.y),
    }
}

impl Land {
    pub fn plane(&self, key: Node, flip: bool, height: impl Fn(Vec2) -> f32) -> Affine3 {
        let size = key.size();
        let origin = if flip {
            key.min() + Vec2::splat(size)
        } else {
            key.min()
        };
        let width = if flip { -size } else { size };
        triangle(
            origin,
            width,
            height(origin),
            height(origin + width * Vec2::X),
            height(origin + width * Vec2::Y),
        )
    }

    /// Height and gradient on the rendered triangle in a 128 m leaf cell.
    pub fn surface(&self, p: Vec2, detail: Detail, height: impl Fn(Vec2) -> f32) -> (f32, Vec2) {
        let step = CELL / divisions(detail) as f32;
        let base = (p / step).floor() * step;
        let flip = (p - base).element_sum() > step;
        let origin = if flip { base + Vec2::splat(step) } else { base };
        let width = if flip { -step } else { step };
        let sample = |p| vertex(p, detail, &height);
        let y = sample(origin);
        let grad = Vec2::new(
            sample(origin + Vec2::X * width) - y,
            sample(origin + Vec2::Y * width) - y,
        ) / width;
        (y + grad.dot(p - origin), grad)
    }

    pub fn triangulate(
        &self,
        key: Node,
        detail: Detail,
        template: usize,
        height: impl Fn(Vec2) -> f32,
        out: &mut Vec<Placement>,
    ) {
        let n = divisions(detail);
        let step = key.size() / n as f32;
        let point = |x: usize, z: usize| key.min() + Vec2::new(x as f32, z as f32) * step;
        let mut samples = [0.0; 81];
        for z in 0..=n {
            for x in 0..=n {
                samples[z * (n + 1) + x] = vertex(point(x, z), detail, &height);
            }
        }
        out.reserve(2 * n * n);
        for z in 0..n {
            for x in 0..n {
                let i = z * (n + 1) + x;
                let [a, b, c, d] = [i, i + 1, i + n + 1, i + n + 2].map(|k| samples[k]);
                for transform in [
                    triangle(point(x, z), step, a, b, c),
                    triangle(point(x + 1, z + 1), -step, d, c, b),
                ] {
                    out.push(Placement {
                        template,
                        transform,
                        tint: u32::MAX,
                    });
                }
            }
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
        let key = Node {
            x: -1,
            z: -2,
            level: 0,
        };
        for detail in [Detail::Trees, Detail::Groups, Detail::Canopy] {
            let mut out = Vec::new();
            land.triangulate(key, detail, 0, height, &mut out);
            assert_eq!(out.len(), 2 * divisions(detail).pow(2));
            for (i, placement) in out.iter().enumerate() {
                let transform = placement.transform;
                if detail == Detail::Canopy {
                    assert_eq!(land.plane(key, i != 0, height), transform);
                }
                let p = transform.transform_point3(Vec3::new(13.0, 0.0, 45.0));
                let (y, grad) = land.surface(Vec2::new(p.x, p.z), detail, height);
                assert!((y - p.y).abs() < 0.0001);
                let along = transform.matrix3.x_axis;
                assert!((along.y - along.x * grad.x).abs() < 0.0001);
            }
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
