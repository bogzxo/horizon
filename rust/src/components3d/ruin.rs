//! A ruin is a seeded recipe for the regular region cutter and surface growth.

use crate::components3d::{AssetPath, Growth3D, place};
use crate::scene::{Component, Context};
use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
use crate::{
    assets3d::Cut,
    blockout3d::pieces::{DEFAULT_SUPPORT_WIDTH, Region, RegionShape, Removed},
    render3d::nanite::mesh3d::TriMesh,
};
#[cfg(not(target_arch = "wasm32"))]
use glam::{Affine3A, Quat, Vec3};

/// Counts of what a ruin recipe removes, tilts, and breaks into rubble.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuinSummary {
    pub missing: usize,
    pub leaning: usize,
    pub rubble: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
/// A recipe for an editor to apply to an original model and keep beside the baked result.
pub struct Ruin3D {
    /// How far the decay has gone, from 0 for the undamaged model to 1. It scales all the others.
    pub amount: f32,
    /// How many large parts are missing and how big they are, from 0 to 1.
    pub missing: f32,
    /// How many small chips are broken off the edges and how big they are, from 0 to 1.
    pub chips: f32,
    /// How many cracks are cut into the faces and how long they are, from 0 to 1.
    pub cracks: f32,
    /// How far the upper part leans, from 0 to 1.
    pub lean: f32,
    /// How many pieces of each broken part lie around the model, from 0 for none to 1.
    pub rubble: f32,
    /// How much of the surface is overgrown, from 0 to 1.
    pub growth: f32,
    /// Another number breaks other places.
    pub seed: u32,
    /// The original model. Empty when the ruin is made from a procedural block.
    pub model: AssetPath,
    /// The model shown once the recipe has been applied.
    pub baked: AssetPath,
}

impl Default for Ruin3D {
    fn default() -> Self {
        Self {
            amount: 0.5,
            missing: 0.5,
            chips: 0.5,
            cracks: 0.3,
            lean: 0.0,
            rubble: 0.5,
            growth: 0.4,
            seed: 1,
            model: AssetPath::default(),
            baked: AssetPath::default(),
        }
    }
}

impl Component for Ruin3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

fn share(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

impl Ruin3D {
    /// Applies the age and seed to the chosen surface growth preset.
    pub fn growth(&self, mut preset: Growth3D) -> Option<Growth3D> {
        let amount = share(self.amount) * share(self.growth);
        if amount == 0.0 {
            return None;
        }
        preset.amount = amount;
        preset.seed = self.seed;
        Some(preset)
    }

    /// Estimated part counts for editor summaries before the mesh is carved.
    pub fn summary(&self) -> RuinSummary {
        let age = share(self.amount);
        if age == 0.0 {
            return RuinSummary::default();
        }
        let missing = (3.0 * age * share(self.missing)).ceil() as usize;
        let chips = (9.0 * age * share(self.chips)).ceil() as usize;
        let leaning = usize::from(share(self.lean) * age > 0.0);
        let rubble_share = share(self.rubble);
        let rubble = if rubble_share == 0.0 {
            0
        } else {
            missing * (2 + (rubble_share * 9.0).round() as usize)
                + chips * (2 + (rubble_share * 3.0).round() as usize)
        };
        RuinSummary { missing, leaning, rubble }
    }

    /// Regions in their evaluation order. The caller inserts manual cuts before these.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cuts(&self, mesh: &TriMesh, scale: Vec3) -> Vec<Cut> {
        let age = share(self.amount);
        let scale = scale.abs();
        if age == 0.0 || !scale.is_finite() || scale.min_element() <= 0.0 {
            return vec![];
        }
        let Some((low, high)) = mesh.bounds() else {
            return vec![];
        };
        let center = (low + high) * 0.5;
        let extent = (high - low) * scale;
        if !extent.is_finite() || extent.max_element() <= 0.0 {
            return vec![];
        }
        // The long horizontal dimension also gives wall sheets a sensible chip size.
        let size = extent.y.max(0.04).min(extent.x.max(extent.z).max(0.04));
        let span_y = (high.y - low.y).max(1.0e-5);
        let triangles = SurfaceTriangles::of(mesh, scale, low.y, span_y);
        let rubble = share(self.rubble);
        let removed = |most: f32| {
            if rubble == 0.0 {
                Removed::Vanish
            } else {
                Removed::Rubble {
                    pieces: 2 + (rubble * most).round() as u32,
                }
            }
        };
        let mut result = Vec::new();
        let mut missing_spheres: Vec<(Vec3, f32)> = Vec::new();
        let missing_count = (3.0 * age * share(self.missing)).ceil() as u32;
        let missing_base_width = size * age * (0.26 + share(self.missing) * 0.14);
        for turn in 0..missing_count {
            let seed = sample(self.seed, turn);
            let width = (missing_base_width * (0.85 + (seed & 255) as f32 * (0.3 / 255.0))).max(0.008);
            let (mut point, mut normal) = triangles.pick(seed, SurfaceBias::Upper, center);
            for retry in 1..=4 {
                let too_close = missing_spheres.iter().any(|(other, radius)| ((*other - point) * scale).length() < (*radius + width * 0.5) * 0.6);
                if !too_close {
                    break;
                }
                (point, normal) = triangles.pick(sample(seed, 256 + retry), SurfaceBias::Upper, center);
            }
            let center_at = point + normal * (0.12 * width) / scale;
            missing_spheres.push((center_at, width * 0.5));
            result.push(Cut {
                region: Region {
                    center: center_at,
                    size: Vec3::splat(width),
                    jaggedness: 0.52,
                    seed,
                    removed: removed(9.0),
                    support_width: Some(DEFAULT_SUPPORT_WIDTH),
                    ..Region::default()
                },
                ..Cut::default()
            });
        }

        let chip_count = (9.0 * age * share(self.chips)).ceil() as u32;
        let chip_base_width = size * age * (0.05 + share(self.chips) * 0.05);
        for turn in 0..chip_count {
            let seed = sample(self.seed, 32 + turn);
            let width = (chip_base_width * (0.85 + (seed & 255) as f32 * (0.3 / 255.0))).max(0.008);
            let (mut point, mut normal) = triangles.pick(seed, SurfaceBias::Edge, center);
            for retry in 1..=6 {
                let inside_missing = missing_spheres.iter().any(|(other, radius)| ((*other - point) * scale).length() < *radius * 0.9);
                if !inside_missing {
                    break;
                }
                (point, normal) = triangles.pick(sample(seed, 512 + retry), SurfaceBias::Edge, center);
            }
            result.push(Cut {
                region: Region {
                    center: point + normal * (0.12 * width) / scale,
                    size: Vec3::splat(width),
                    jaggedness: 0.73,
                    seed,
                    removed: removed(3.0),
                    support_width: Some(DEFAULT_SUPPORT_WIDTH),
                    ..Region::default()
                },
                ..Cut::default()
            });
        }

        let cracks = share(self.cracks) * age;
        for turn in 0..(cracks * 3.0).ceil() as u32 {
            let seed = sample(self.seed, 64 + turn);
            let (start, normal) = triangles.pick(seed, SurfaceBias::Face, center);
            let tangent = Vec3::Y.cross(normal).try_normalize().unwrap_or(Vec3::X) * 0.35;
            let length = size * (0.12 + cracks * 0.35);
            let points =
                [Vec3::ZERO, -Vec3::Y * 0.37 + tangent, -Vec3::Y * 0.75 - tangent * 0.25, -Vec3::Y].map(|offset| start + offset * length / scale);
            result.push(Cut {
                region: Region {
                    shape: RegionShape::Stroke,
                    points: points.to_vec(),
                    size: Vec3::splat((size * (0.004 + cracks * 0.01)).max(0.008)),
                    jaggedness: 0.4,
                    seed,
                    support_width: Some(DEFAULT_SUPPORT_WIDTH),
                    ..Region::default()
                },
                ..Cut::default()
            });
        }

        let lean = share(self.lean) * age;
        if lean > 0.0 && extent.y >= 0.025 {
            let seed = sample(self.seed, 96);
            let angle = (seed >> 8) as f32 * (std::f32::consts::TAU / 16_777_216.0);
            let (sine, cosine) = angle.sin_cos();
            let axis = Vec3::Y.cross(Vec3::new(cosine, 0.0, sine));
            let pivot = Vec3::new(center.x, low.y + (high.y - low.y) * 0.62, center.z);
            let tilt = Affine3A::from_translation(pivot * scale)
                * Affine3A::from_quat(Quat::from_axis_angle(axis, lean * 1.2))
                * Affine3A::from_translation(-pivot * scale);
            let local = Affine3A::from_scale(scale.recip()) * tilt * Affine3A::from_scale(scale);
            let cap = high.y - pivot.y;
            result.push(Cut {
                region: Region {
                    shape: RegionShape::Box,
                    center: pivot + Vec3::Y * (cap * 0.6),
                    size: Vec3::new(extent.x + size * 0.2, cap * scale.y * 1.2, extent.z + size * 0.2),
                    jaggedness: 0.22,
                    seed,
                    removed: Removed::Moved(local),
                    ..Region::default()
                },
                ..Cut::default()
            });
        }
        result
    }
}

/// A separate sequence per control keeps other parts of the same ruin in place.
#[cfg(not(target_arch = "wasm32"))]
fn sample(seed: u32, part: u32) -> u32 {
    let n = seed.wrapping_add(part.wrapping_mul(0x9e37_79b9));
    let n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    let n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    n ^ (n >> 16)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum SurfaceBias {
    Upper,
    Edge,
    Face,
}

#[cfg(not(target_arch = "wasm32"))]
struct SurfaceTri {
    corners: [Vec3; 3],
    normal: Vec3,
    area: f32,
    height: f32,
}

#[cfg(not(target_arch = "wasm32"))]
struct SurfaceTriangles {
    tris: Vec<SurfaceTri>,
    upper_cdf: Vec<f32>,
    uniform_cdf: Vec<f32>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SurfaceTriangles {
    fn of(mesh: &TriMesh, scale: Vec3, low_y: f32, span_y: f32) -> Self {
        let mut tris = Vec::new();
        let mut upper_cdf = Vec::new();
        let mut uniform_cdf = Vec::new();
        let (mut upper_sum, mut uniform_sum) = (0.0f32, 0.0f32);
        for &[i0, i1, i2] in &mesh.indices {
            let (Some(&a), Some(&b), Some(&c)) = (mesh.positions.get(i0 as usize), mesh.positions.get(i1 as usize), mesh.positions.get(i2 as usize)) else {
                continue;
            };
            if !(a.is_finite() && b.is_finite() && c.is_finite()) {
                continue;
            }
            let cross = ((b - a) * scale).cross((c - a) * scale);
            let twice_area = cross.length();
            if !(twice_area > 1.0e-8 && twice_area.is_finite()) {
                continue;
            }
            let area = twice_area * 0.5;
            let normal = cross / twice_area;
            let mid_y = (a.y + b.y + c.y) / 3.0;
            let height = ((mid_y - low_y) / span_y).clamp(0.0, 1.0);
            // Missing parts favour upper walls and tops while still leaving room for lower breaks.
            let upper_weight = area * (0.2 + 2.0 * height * height);
            upper_sum += upper_weight;
            uniform_sum += area;
            tris.push(SurfaceTri { corners: [a, b, c], normal, area, height });
            upper_cdf.push(upper_sum);
            uniform_cdf.push(uniform_sum);
        }
        Self { tris, upper_cdf, uniform_cdf }
    }

    fn pick(&self, seed: u32, bias: SurfaceBias, fallback: Vec3) -> (Vec3, Vec3) {
        if self.tris.is_empty() {
            return (fallback, Vec3::Y);
        }
        let unit = |part: u32| (sample(seed, part) >> 8) as f32 / 16_777_216.0;
        let cdf = match bias {
            SurfaceBias::Upper => &self.upper_cdf,
            SurfaceBias::Edge | SurfaceBias::Face => &self.uniform_cdf,
        };
        let total = *cdf.last().unwrap_or(&0.0);
        let target = unit(1) * total;
        let index = cdf.partition_point(|&sum| sum < target).min(self.tris.len() - 1);
        let tri = &self.tris[index];
        let [a, b, c] = tri.corners;
        let point = match bias {
            SurfaceBias::Edge => {
                // Sample along one of the triangle's edges, slightly inset toward the interior.
                let edge = sample(seed, 2) % 3;
                let t = unit(3);
                let inset = unit(4) * 0.15;
                let (p0, p1, opp) = match edge {
                    0 => (a, b, c),
                    1 => (b, c, a),
                    _ => (c, a, b),
                };
                p0.lerp(p1, t).lerp(opp, inset)
            }
            SurfaceBias::Upper | SurfaceBias::Face => {
                let mut u = unit(2);
                let mut v = unit(3);
                if u + v > 1.0 {
                    u = 1.0 - u;
                    v = 1.0 - v;
                }
                let _ = (tri.area, tri.height);
                a + (b - a) * u + (c - a) * v
            }
        };
        (point, tri.normal)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::assets3d::{CutModel, CutsOf, Whole};
    use crate::blockout3d::csg::BlockTree;
    use crate::blockout3d::{BlockShape, BlockSpec};

    #[test]
    fn ruin_spreads_damage_across_a_plain_wall_below_the_top() {
        let wall = BlockSpec { shape: BlockShape::Box, size: Vec3::new(4.0, 3.0, 0.3) }.mesh();
        let ruin = Ruin3D { amount: 1.0, missing: 0.8, chips: 1.0, cracks: 0.8, lean: 0.0, rubble: 0.5, seed: 7, ..Default::default() };
        let cuts = ruin.cuts(&wall, Vec3::ONE);
        assert!(cuts.len() >= 10, "expected missing + chips + cracks, got {}", cuts.len());
        assert!(cuts.iter().all(|cut| cut.region.support_width == Some(DEFAULT_SUPPORT_WIDTH)));

        let points: Vec<Vec3> = cuts
            .iter()
            .map(|cut| if cut.region.shape == RegionShape::Stroke { cut.region.points[0] } else { cut.region.center })
            .collect();
        // Count distinct locations separated by at least 0.25 m; old vertex-dot sampling collapsed to 4 top corners.
        let mut distinct: Vec<Vec3> = Vec::new();
        for p in &points {
            if distinct.iter().all(|q| q.distance(*p) > 0.25) {
                distinct.push(*p);
            }
        }
        assert!(distinct.len() >= 7, "damage collapsed to {} locations: {points:?}", distinct.len());
        let (_, high) = wall.bounds().unwrap();
        let below_top = points.iter().filter(|p| p.y < high.y - 0.5).count();
        assert!(below_top >= 3, "expected damage below the top edge (y < {}), got {below_top}: {points:?}", high.y - 0.5);
    }

    #[test]
    fn ruin_drops_unsupported_remnant() {
        // Tall slender column where a mid-height ruin cut severs the upper section so support checking must drop it.
        let pillar = BlockTree::new(BlockSpec { shape: BlockShape::Box, size: Vec3::new(0.4, 3.0, 0.4) }, "stone");
        let mesh = pillar.mesh().unwrap();
        let ruin = Ruin3D { amount: 1.0, missing: 1.0, chips: 0.2, cracks: 0.0, lean: 0.0, rubble: 0.8, seed: 19, ..Default::default() };
        let cuts = ruin.cuts(&mesh, Vec3::ONE);
        assert!(cuts.iter().all(|cut| cut.region.support_width == Some(DEFAULT_SUPPORT_WIDTH)));

        let base = CutsOf { of: Whole::Block(pillar), cuts: vec![], repair: None, scale: Vec3::ONE, support_up: Vec3::Y };
        let model = CutModel::with_ruin(&std::env::temp_dir(), &base, &ruin, false).unwrap();
        let taken: f32 = model.taken().iter().sum();
        assert!(taken > 0.0 && model.pieces() > 0, "ruin should carve and produce rubble (taken={taken}, pieces={})", model.pieces());
        // With support_width enabled, every position-connected shell remaining in `rest` touches the base (no floating remnant).
        let rest = model.rest();
        let (base_low, _) = mesh.bounds().unwrap();
        let mut by_pos: std::collections::HashMap<[i32; 3], usize> = std::collections::HashMap::new();
        let mut weld_y: Vec<f32> = Vec::new();
        let mut vert_to_weld: Vec<usize> = Vec::with_capacity(rest.positions.len());
        for &p in &rest.positions {
            let key = (p * 1000.0).round().as_ivec3().to_array();
            let id = *by_pos.entry(key).or_insert_with(|| {
                let next = weld_y.len();
                weld_y.push(p.y);
                next
            });
            vert_to_weld.push(id);
        }
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); weld_y.len()];
        for &[a, b, c] in &rest.indices {
            let (a, b, c) = (vert_to_weld[a as usize], vert_to_weld[b as usize], vert_to_weld[c as usize]);
            adj[a].extend([b, c]);
            adj[b].extend([a, c]);
            adj[c].extend([a, b]);
        }
        let mut seen = vec![false; weld_y.len()];
        for start in 0..weld_y.len() {
            if seen[start] || adj[start].is_empty() {
                continue;
            }
            let mut min_y = f32::INFINITY;
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(v) = stack.pop() {
                min_y = min_y.min(weld_y[v]);
                for &n in &adj[v] {
                    if !seen[n] {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
            assert!(min_y <= base_low.y + 0.05, "found floating remnant in rest starting at y={min_y} (base={})", base_low.y);
        }
    }
}
