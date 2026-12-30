//! A ruin is a seeded recipe for the regular region cutter and surface growth.

use crate::components3d::{AssetPath, Growth3D};
use crate::scene::Component;
use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
use crate::{
    assets3d::Cut,
    blockout3d::pieces::{Region, RegionShape, Removed},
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
    pub amount: f32,
    pub missing: f32,
    pub chips: f32,
    pub cracks: f32,
    pub lean: f32,
    pub rubble: f32,
    pub growth: f32,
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
        let model_span = (high - low).max(Vec3::splat(1.0e-5));
        let exterior = |direction: Vec3| {
            mesh.positions
                .iter()
                .copied()
                .filter(|point| point.is_finite())
                .max_by(|a, b| {
                    let height = |point: Vec3| ((point - center) / model_span).dot(direction);
                    height(*a).total_cmp(&height(*b))
                })
                .unwrap_or(center)
        };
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
        for (number, count, width, jaggedness, top, pieces) in [
            (
                0,
                3.0 * age * share(self.missing),
                size * age * (0.26 + share(self.missing) * 0.14),
                0.52,
                0.36,
                9.0,
            ),
            (
                32,
                9.0 * age * share(self.chips),
                size * age * (0.05 + share(self.chips) * 0.05),
                0.73,
                0.10,
                3.0,
            ),
        ] {
            for turn in 0..count.ceil() as u32 {
                let seed = sample(self.seed, number + turn);
                let angle = (seed >> 8) as f32 * (std::f32::consts::TAU / 16_777_216.0);
                let (sine, cosine) = angle.sin_cos();
                let direction = Vec3::new(cosine, top, sine);
                let width = (width * (0.85 + (seed & 255) as f32 * (0.3 / 255.0))).max(0.008);
                result.push(Cut {
                    region: Region {
                        center: exterior(direction) + direction * (0.12 * width) / scale,
                        size: Vec3::splat(width),
                        jaggedness,
                        seed,
                        removed: removed(pieces),
                        ..Region::default()
                    },
                    ..Cut::default()
                });
            }
        }

        let cracks = share(self.cracks) * age;
        for turn in 0..(cracks * 3.0).ceil() as u32 {
            let seed = sample(self.seed, 64 + turn);
            let angle = (seed >> 8) as f32 * (std::f32::consts::TAU / 16_777_216.0);
            let (sine, cosine) = angle.sin_cos();
            let face = Vec3::new(cosine, 0.1, sine);
            let tangent = Vec3::new(-sine, 0.0, cosine) * 0.35;
            let length = size * (0.12 + cracks * 0.35);
            let start = exterior(face);
            let points =
                [Vec3::ZERO, -Vec3::Y * 0.37 + tangent, -Vec3::Y * 0.75 - tangent * 0.25, -Vec3::Y].map(|offset| start + offset * length / scale);
            result.push(Cut {
                region: Region {
                    shape: RegionShape::Stroke,
                    points: points.to_vec(),
                    size: Vec3::splat((size * (0.004 + cracks * 0.01)).max(0.008)),
                    jaggedness: 0.4,
                    seed,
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
