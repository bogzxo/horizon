//! Grass made on the GPU (part 7E of the plan for plants).
//!
//! Nobody stores a blade: `grass.wgsl` works it out from the number of its square metre. It is drawn after the surfaces have
//! been shaded, straight into the G-buffer, so lighting, shadows, GTAO and TAA treat it like anything else. It isn't in the
//! visibility buffer and throws no shadows. In wind the blades sway, and their motion says so.
//!
//! A blade has 3 to 11 corners, and most of the work is the same for all of them: what it stands on, the wind and its colours. So
//! `cs_grass_blades` does that once for each blade in view and keeps it for this frame, in one list for all fields. That list has
//! an end. The blades of a bundle that finds no room are worked out by each corner, and look the same.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3, Vec4, Vec4Swizzles};
use horizon_core::log_warning;
use horizon_nanite::gpu::GpuView;
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages};

use crate::api::{Camera, Projection3D, RenderWorld3D};
use crate::at_once::{array_at_once, join};
use crate::frame::FrameContext;
use crate::late::{First, Late};
use crate::material::textures::map_bindings;
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::*;
use crate::shaders::{COMMON, COVER as COVER_MAP, DRIFT, GEOMETRY, GUSTS, RESOLVE, TYPES, WIND};
use crate::sky::bind;
use crate::weather::Weather3D;

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const F: ShaderStages = ShaderStages::FRAGMENT;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;
const SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, DRIFT, GRASS, include_str!("dry.wgsl")];
const WET_SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, DRIFT, GRASS, COVER_MAP, include_str!("wet.wgsl")];
const GROUND_ONCE: &[&str] =
    &[TWO_COLORS_ON, COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, DRIFT, GRASS, include_str!("dry.wgsl"), GROUND_SHADER];
const WET_GROUND_ONCE: &[&str] =
    &[TWO_COLORS_ON, COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, DRIFT, GRASS, COVER_MAP, include_str!("wet.wgsl"), GROUND_SHADER];
const GRASS: &str = include_str!("grass.wgsl");
const GROUND_SHADER: &str = include_str!("ground_once.wgsl");
const TWO_COLORS_ON: &str = "enable dual_source_blending;\n";
/// What a device needs for `GROUND_ONCE` and `WET_GROUND_ONCE`.
const TWO_COLORS: horizon_gpu::Features = horizon_gpu::Features::DUAL_SOURCE_BLENDING;

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_grass",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: SHADER,
        groups: &[&[
            uniform::<GpuView>(0, C),
            uniform::<GpuField>(1, C),
            storage(2, C),
            storage_mut(3, C),
            storage_mut(4, C),
            uniform_offset::<[u32; 4]>(11, C),
        ]],
    },
    PassDesc {
        entry: "vs_grass",
        also: &["fs_grass"],
        kind: PassKind::IndirectDraw,
        max_storage: 3,
        shader: SHADER,
        groups: &[DRAW_GROUP],
    },
    PassDesc {
        entry: "vs_grass_ground",
        also: &["fs_grass_ground"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, F), uniform::<GpuField>(1, F), storage(2, F), texture_depth(6, F), storage(7, F)]],
    },
    PassDesc {
        entry: "cs_grass_earths",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: SHADER,
        groups: &[&[uniform::<GpuField>(1, C), storage(8, C), storage_mut(9, C)], &[], &[storage(0, C)], &map_bindings(C)],
    },
    PassDesc {
        entry: "cs_grass_blades",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 7,
        shader: SHADER,
        groups: &[&[
            uniform::<GpuView>(0, C),
            uniform::<GpuField>(1, C),
            storage(2, C),
            storage(5, C),
            storage(7, C),
            uniform_offset::<[u32; 4]>(11, C),
            storage_mut(13, C),
            storage_mut(14, C),
            storage_mut(15, C),
            storage_mut(16, C),
        ]],
    },
    PassDesc {
        entry: "vs_grass_kept",
        also: &["fs_grass"],
        kind: PassKind::IndirectDraw,
        max_storage: 2,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(5, V), storage(12, V)]],
    },
    PassDesc {
        entry: "vs_grass_ground",
        also: &["fs_grass_ground_once"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: GROUND_ONCE,
        groups: &[&[
            uniform::<GpuView>(0, F),
            uniform::<GpuField>(1, F),
            storage(2, F),
            texture_depth(6, F),
            storage(7, F),
            storage_texture(17, F, horizon_gpu::StorageTextureAccess::WriteOnly, GB_PARAMS_FORMAT),
        ]],
    },
    // The same for wet grass, only made once something is wet. They read the map of what is under a roof.
    PassDesc {
        entry: "vs_grass",
        also: &["fs_grass"],
        kind: PassKind::IndirectDraw,
        max_storage: 3,
        shader: WET_SHADER,
        groups: &[&[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(2, V), storage(5, V), storage(7, V), texture_load(10, V)]],
    },
    PassDesc {
        entry: "vs_grass_ground",
        also: &["fs_grass_ground"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: WET_SHADER,
        groups: &[&[uniform::<GpuView>(0, F), uniform::<GpuField>(1, F), storage(2, F), texture_depth(6, F), storage(7, F), texture_load(10, F)]],
    },
    PassDesc {
        entry: "cs_grass_blades",
        also: &[],
        kind: PassKind::IndirectCompute,
        max_storage: 7,
        shader: WET_SHADER,
        groups: &[&[
            uniform::<GpuView>(0, C),
            uniform::<GpuField>(1, C),
            storage(2, C),
            storage(5, C),
            storage(7, C),
            texture_load(10, C),
            uniform_offset::<[u32; 4]>(11, C),
            storage_mut(13, C),
            storage_mut(14, C),
            storage_mut(15, C),
            storage_mut(16, C),
        ]],
    },
    PassDesc {
        entry: "vs_grass_kept",
        also: &["fs_grass"],
        kind: PassKind::IndirectDraw,
        max_storage: 2,
        shader: WET_SHADER,
        groups: &[&[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(5, V), storage(12, V)]],
    },
    PassDesc {
        entry: "vs_grass_ground",
        also: &["fs_grass_ground_once"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: WET_GROUND_ONCE,
        groups: &[&[
            uniform::<GpuView>(0, F),
            uniform::<GpuField>(1, F),
            storage(2, F),
            texture_depth(6, F),
            storage(7, F),
            texture_load(10, F),
            storage_texture(17, F, horizon_gpu::StorageTextureAccess::WriteOnly, GB_PARAMS_FORMAT),
        ]],
    },
];
const DRAW_GROUP: &[BindGroupLayoutEntry] =
    &[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(2, V), storage(5, V), storage(7, V)];
const PICK: usize = 0;
const DRAW: usize = 1;
const COVER: usize = 2;
const EARTHS: usize = 3;
const KEEP: usize = 4;
const KEPT: usize = 5;
const GROUND: usize = 6;
/// The passes of [`Brushes`], for dry grass and for wet grass.
const DRY: [usize; 5] = [DRAW, COVER, KEEP, KEPT, GROUND];
const WET: [usize; 5] = [7, 8, 9, 10, 11];

/// Those of `WET`, whose shaders can be others while the program runs.
pub(crate) const WET_PASSES: &[PassDesc] = PASSES.split_at(WET[0]).1;

/// `BUNDLE` in grass.wgsl, the most bundles that a field has room for of each detail, and the bends of a blade by its detail.
const BUNDLE: u32 = 32;
/// The same for tools that count.
pub const BLADES: u32 = BUNDLE;
const ROOM: u32 = 32_768;
/// Bytes of the arguments of a draw with corners that are shared.
const DRAW_SIZE: u64 = 20;
/// Bytes of a blade that is kept, `Packed` in grass.wgsl, and how many of them there are at the most. That is 32 MB.
const KEPT_SIZE: u64 = 64;
const MOST_KEPT: u32 = 1 << 19;
/// What lies between two uniforms in a buffer.
const APART: u64 = 256;
const BENDS: [u32; 3] = [4, 2, 0];
// Four full shoots share the same root, shade and wind. Only the
// closest strip also has two short shoots or fallen leaves at its foot.
const SHOOTS: [u32; 3] = [6, 4, 4];
const MEADOW_BENDS: [u32; 3] = [5, 1, 0];
/// `BENDS` in grass.wgsl: metres from which on blades have fewer bends.
const NEAR: [f32; 2] = [4.0, 20.0];
/// Where the rings begin and end in which `cs_grass` looks for bundles, the nearest one first, in groups of 8 squares. The squares
/// go to both sides of the camera in turn, so a group is 4 m further away than the one before it. The last of them is all rings
/// at once.
const RINGS: [[u32; 2]; 4] = [[0, 7], [7, 10], [10, u32::MAX], [0, u32::MAX]];
/// Directions in which [`GrassField::fitting`] looks, and metres from one of its rings to the next.
const AROUND: u32 = 48;
const RING: f32 = 2.0;
/// The most of `Settings3D::foliage` that counts.
pub const MOST_AMOUNT: f32 = 4.0;
// The foliage presets select both the blade budget and the transitions.
// The same world samples and colours stay in use on every card.
#[derive(Clone, Copy)]
struct Meadow {
    blades: f32,
    reach: f32,
    ends: [f32; 3],
    spacing: f32,
}

impl Meadow {
    fn for_view(foliage: f32) -> Self {
        if foliage < 0.5 {
            Self { blades: 0.32, reach: 0.48, ends: [92.0, 184.0, 368.0], spacing: 1.6 }
        } else if foliage < 0.85 {
            Self { blades: 0.43, reach: 0.56, ends: [112.0, 224.0, 448.0], spacing: 1.0 }
        } else if foliage <= 1.0 {
            Self { blades: 0.51, reach: 0.64, ends: [136.0, 272.0, 768.0], spacing: 0.8 }
        } else {
            Self { blades: 0.64, reach: 1.0, ends: [176.0, 344.0, TUFT_REACH], spacing: 0.5 }
        }
    }

    fn field(self, field: &GrassField) -> GrassField {
        let mut out = field.clone();
        if field.has_diagonals() {
            out.blades *= self.blades * 0.53;
            // Keep a thick foot to the stand without widening every tip.
            out.blade_width *= (1.10 / self.blades).sqrt();
            out.full *= 0.84 + 0.12 * self.reach;
            out.reach *= self.reach;
        }
        out
    }

    fn bands(self, reach: f32) -> [f32; 4] {
        let [first, second, last] = self.ends;
        [reach.min(first * 0.75), first, second, last]
    }
}

/// The furthest that grass can reach, in metres.
const MOST_REACH: f32 = 200.0;
/// End of the last tuft band on streamed terrain, in metres.
pub const TUFT_REACH: f32 = 896.0;
/// `FALL` in grass.wgsl: how fast blades get fewer from `full` on. With 1 there are half as many at twice the distance.
const FALL: f32 = 1.25;
/// Up to how many times its reach the ground of a field has the colour of its grass, for a value of `far_ground` in
/// [`trial`](crate::trial). Where the meadow goes on as far slopes it has to be far away before it ends.
fn tint_reach(far_ground: f32) -> f32 {
    if far_ground > 0.0 { 3.0 + 3.0 * (far_ground - 1.0).clamp(0.0, 1.0) } else { 1.0 }
}
/// Metres in which a field ends at its edge, and the largest share of its size that this may take.
const SOFT: f32 = 1.5;
const MOST_SOFT: f32 = 0.15;

/// What grass stands on, from which it can take its colour.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Earth {
    /// Its place in `RenderWorld3D::materials`. One layer of a ground, and not the ground with all of them. `u32::MAX` if it has none.
    pub material: u32,
    /// `GpuInstance::tint` of what wears it.
    pub tint: u32,
    /// What grass on it does with its colour, one of [`gives`].
    pub gives: u32,
}

/// Whether grass takes the colour of what it stands on. Otherwise it has its own there.
pub mod gives {
    pub const NOTHING: u32 = 0;
    /// Only a colour that isn't about grey.
    pub const COLOR: u32 = 1;
    pub const ANY_COLOR: u32 = 2;
}

/// Stands in [`GrassField::under`] where nobody knows what is there.
pub const NO_EARTH: u8 = 255;

/// A piece of land with grass on it.
#[derive(Clone, Debug)]
pub struct GrassField {
    /// Where the first sample lies, in world space. The rows go on along X, and one row follows the other along Z.
    pub origin: Vec2,
    /// Metres from one sample to the next.
    pub spacing: f32,
    /// Samples in a row, and rows.
    pub size: [u32; 2],
    /// See [`GrassField::sample`] and [`GrassField::shorter`]. A new `Arc` is uploaded, and the same one is not looked at again.
    /// Terrain grids can append one diagonal bit per
    /// sample, packed in rows of 32 bits across the full array.
    pub samples: Arc<[u32]>,
    /// For each sample which of `earths` lies there, or [`NO_EARTH`]. Empty if nobody knows it of any.
    pub under: Arc<[u8]>,
    pub earths: Arc<[Earth]>,
    /// The height of the lowest sample, and from there to the highest, in metres.
    pub low: f32,
    pub range: f32,
    /// Metres. The blades are half to one and a half times as tall.
    pub blade_height: f32,
    pub blade_width: f32,
    /// On a square metre where the density is full, with a `Settings3D::foliage` of 1.
    pub blades: f32,
    /// The share of them that are broad leaves close to the ground, in steps of an eighth.
    pub leaves: f32,
    /// Metres up to which all of them are there, and where the last one goes.
    pub full: f32,
    pub reach: f32,
    /// The colours at the ground and at the tip, and how much of each there is. The rest is the colour of the ground, and where
    /// that isn't known they are taken whole.
    pub root: [f32; 3],
    pub tip: [f32; 3],
    pub own: [f32; 2],
    /// Metres from one patch of the meadow to the next, 0 for the same grass everywhere. Then how much shorter the grass between
    /// them is and how much drier, from 0 to 1.
    pub patch_size: f32,
    pub patch_height: f32,
    pub patch_color: f32,
}

impl Default for GrassField {
    fn default() -> Self {
        Self {
            origin: Vec2::ZERO,
            spacing: 1.0,
            size: [0; 2],
            samples: Arc::new([]),
            under: Arc::new([]),
            earths: Arc::new([]),
            low: 0.0,
            range: 0.0,
            blade_height: 0.35,
            blade_width: 0.01,
            blades: 600.0,
            leaves: 0.0,
            full: 8.0,
            reach: 80.0,
            root: [0.03, 0.055, 0.014],
            tip: [0.1, 0.17, 0.035],
            own: [1.0; 2],
            patch_size: 0.0,
            patch_height: 0.5,
            patch_color: 0.5,
        }
    }
}

impl GrassField {
    /// What a field holds of a place: how high the ground is there, as a share of `range`, and how much grows on it.
    pub fn sample(height: f32, density: f32) -> u32 {
        let part = |v: f32, most: f32| (v.clamp(0.0, 1.0) * most + 0.5) as u32;
        part(height, 65535.0) | part(density, 255.0) << 16
    }

    /// The same place with shorter blades. `by` is the share that is taken off, so 0 leaves them as they are.
    pub fn shorter(sample: u32, by: f32) -> u32 {
        sample & 0x00ff_ffff | ((by.clamp(0.0, 1.0) * 255.0 + 0.5) as u32) << 24
    }

    /// Whether there is anything to draw. A field with too few samples has nothing.
    fn grows(&self) -> bool {
        let samples = u64::from(self.size[0]) * u64::from(self.size[1]);
        samples > 0 && self.samples.len() as u64 >= samples && self.blades >= 1.0 && self.reach > 0.0 && self.spacing > 0.0
    }

    fn has_diagonals(&self) -> bool {
        let n = u64::from(self.size[0]) * u64::from(self.size[1]);
        n > 0 && (self.samples.len() as u64).checked_sub(n) == Some(n.div_ceil(32))
    }

    // The streamed terrain already shades the grass between clumps.
    fn ground_reach(&self, far_ground: f32) -> f32 {
        if self.has_diagonals() { 0.0 } else { tint_reach(far_ground) }
    }

    // Each scale gives way to the next over its last quarter. The camera
    // can be above a meadow, so the intervals count height as well.
    fn tufts(&self, eye: Vec3, reach: f32, meadow: Meadow) -> [u32; 3] {
        let [low, high] = self.corners();
        let a = Vec3::new(low.x, self.low, low.y);
        let b = Vec3::new(high.x, self.low + self.range, high.y);
        let first = self.away(eye);
        let last = (eye - a).abs().max((eye - b).abs()).length();
        let bands = meadow.bands(reach);
        std::array::from_fn(|i| {
            if last <= 0.75 * bands[i] || first >= bands[i + 1] {
                return 0;
            }
            // The outer band uses whole metres to cover a wider area at
            // similar cost. Keep the spacing in sync with tuft_corner.
            let spacing = meadow.spacing * (1 << i) as f32;
            let spacing = if i == 2 { spacing.ceil() } else { spacing };
            let roots = ((high - low) / spacing).ceil().as_uvec2();
            roots.x.saturating_mul(roots.y).saturating_mul(6)
        })
    }

    /// What it stands on, if that is known of every sample.
    fn known(&self) -> &[Earth] {
        let n = u64::from(self.size[0]) * u64::from(self.size[1]);
        if self.under.len() as u64 == n && (self.samples.len() as u64 == n || self.has_diagonals()) {
            &self.earths[..self.earths.len().min(NO_EARTH as usize)]
        } else {
            &[]
        }
    }

    /// Its lowest and its highest corner.
    fn corners(&self) -> [Vec2; 2] {
        let size = Vec2::new(self.size[0].max(1) as f32 - 1.0, self.size[1].max(1) as f32 - 1.0) * self.spacing;
        [self.origin, self.origin + size]
    }

    /// Metres from a place to the nearest one where a blade can stand.
    fn away(&self, eye: Vec3) -> f32 {
        let [first, last] = self.corners();
        let low = Vec3::new(first.x, self.low, first.y);
        let high = Vec3::new(last.x, self.low + self.range, last.y);
        (low - eye).max(eye - high).max(Vec3::ZERO).length()
    }

    /// `full`, or less if the blades would be more than there is room for. Then all of the field gets thinner, from afar first,
    /// because blades grow wider and go one by one with the distance anyway. If the picking had to leave bundles out itself, it
    /// would be other squares in each picture.
    ///
    /// Grass is taken to be everywhere around the camera, up to the size of the field. So the answer depends on how high the
    /// camera is and how steep it looks down, and stays the same while it turns or walks on level ground.
    fn fitting(&self, camera: &Camera, extent: [u32; 2], reach: f32, full: f32, amount: f32) -> f32 {
        let tall = self.blade_height * 1.5;
        // As far as a blade of a square can be from its middle, with what the wind does to it.
        let (over, side) = (tall * 1.5, std::f32::consts::SQRT_2);
        let wide = side * (0.5 + over);
        let low = self.low - camera.position.y;
        let high = low + self.range + tall;
        // Metres down to the highest blade, or up to the lowest.
        let away = low.max(-high).max(0.0);
        let [first, last] = self.corners();
        let size = last - first + 2.0;
        let ring = |at: u32, seen: f32| {
            let middle = (at as f32 + 0.5) * RING;
            let nearest = Vec2::new((middle - 0.5 * RING - wide).max(0.0), away).length();
            (nearest, seen * std::f32::consts::TAU * middle * RING)
        };
        let rings = (reach / RING).ceil() as u32 + 1;
        let fits = |rings: &[(f32, f32)], full: f32| {
            let mut sum = [0.0; 3];
            for (nearest, squares) in rings.iter().filter(|(nearest, _)| *nearest < reach) {
                let detail = NEAR.iter().filter(|from| *nearest >= **from).count();
                sum[detail] += squares * (kept(*nearest, full, reach, [near_by(amount), amount]) * self.blades / BUNDLE as f32).ceil();
            }
            sum.iter().all(|sum| *sum <= 0.95 * ROOM as f32)
        };
        // The nearest squares have the most blades, so those are the ones that a small field is taken to have.
        let rings_with = |seen: &dyn Fn(u32) -> f32| -> Vec<_> {
            let mut left = size.x * size.y;
            let cut = |(nearest, squares): (f32, f32)| {
                let squares = squares.min(left);
                left -= squares;
                (nearest, squares)
            };
            (0..rings).map(|at| ring(at, seen(at))).map(cut).collect()
        };
        // Most fields fit even if the camera could see all around.
        if fits(&rings_with(&|_| 1.0), full) {
            return full;
        }
        let planes = crate::view::planes(camera, extent).map(Vec4::from);
        let ahead = camera.rotation * Vec3::NEG_Z;
        let ahead = ahead.z.atan2(ahead.x);
        let seen = |at: u32| {
            let there = (0..AROUND).filter(|part| {
                let (z, x) = (ahead + *part as f32 / AROUND as f32 * std::f32::consts::TAU).sin_cos();
                let place = Vec3::new(x, 0.0, z) * ((at as f32 + 0.5) * RING) + Vec3::Y * 0.5 * (low + high);
                planes.iter().all(|plane| {
                    let much = (wide + 0.5 * RING) * plane.xz().length() + 0.5 * (high - low) * plane.y.abs();
                    plane.dot(place.extend(1.0)) >= -much
                })
            });
            // Between two directions one more may begin to be seen.
            ((there.count() + 1) as f32 / AROUND as f32).min(1.0)
        };
        let all = rings_with(&seen);
        if fits(&all, full) {
            return full;
        }
        let (mut few, mut many) = (0.0, full);
        for _ in 0..12 {
            let middle = 0.5 * (few + many);
            *(if fits(&all, middle) { &mut few } else { &mut many }) = middle;
        }
        few
    }

    /// The square metres on which its blades can stand and be seen by a camera there: the first one, and how many each way.
    fn squares(&self, eye: Vec3, reach: f32) -> ([i32; 2], [u32; 2]) {
        let half = reach.ceil() as i32;
        let around = [eye.x.floor() as i32, eye.z.floor() as i32];
        let [low, high] = self.corners();
        let own = [(low.x, high.x), (low.y, high.y)].map(|(low, high)| (low.floor() as i32 - 1, high.floor() as i32 + 1));
        let mut squares = [(0, 0); 2];
        for (squares, (at, (low, high))) in squares.iter_mut().zip(around.into_iter().zip(own)) {
            let (first, last) = (at.saturating_sub(half), at.saturating_add(half));
            let (first, last) = if crate::trial::GRASS_ROOM.on() { (first.max(low), last.min(high)) } else { (first, last) };
            *squares = (first, last.saturating_sub(first).saturating_add(1).max(0) as u32);
        }
        (squares.map(|(first, _)| first), squares.map(|(_, many)| many))
    }

    /// Where the bundles of each detail begin in the field's list, and where the last ones end. A small field never has as many
    /// as a meadow, wherever the camera is, so it gets less room.
    fn rooms(&self, reach: f32, amount: f32) -> [u32; 4] {
        if !crate::trial::GRASS_ROOM.on() {
            return [0, ROOM, 2 * ROOM, 3 * ROOM];
        }
        let [low, high] = self.corners();
        let own = (high - low).to_array().map(|long| long as u64 + 4);
        let each = u64::from(((self.blades * near_by(amount)).ceil() as u32).div_ceil(BUNDLE));
        // How far a square can be when it still counts as so near, with what its blades lean over.
        let over = 0.5 + self.blade_height * 1.5 * 1.5;
        let mut end = 0;
        let mut rooms = [0; 4];
        for (room, near) in rooms[1..].iter_mut().zip([NEAR[0], NEAR[1], reach.ceil()]) {
            let wide = (2.0 * (near.min(reach.ceil()) + over)).ceil() as u64 + 2;
            let squares = own.map(|long| long.min(wide));
            end += (squares[0] * squares[1]).saturating_mul(each).min(u64::from(ROOM)) as u32;
            *room = end;
        }
        rooms
    }

    // Test the whole tuft, including the tips that bend out of the cell.
    // A cell that straddles the eye plane can still be off to one side.
    fn in_view(&self, camera: &Camera, [width, height]: [u32; 2]) -> bool {
        let clip = crate::view::view_projection(camera, width as f32 / height.max(1) as f32, Vec2::ZERO);
        let [low, high] = self.corners();
        let a = Vec3::new(low.x, self.low, low.y);
        let b = Vec3::new(high.x, self.low + self.range, high.y);
        let center = 0.5 * (a + b) - camera.position;
        let span = 0.5 * (b - a) + Vec3::splat(8.0 * self.blade_height + 1.0);
        let w = clip.row(3);
        [w + clip.row(0), w - clip.row(0), w + clip.row(1), w - clip.row(1)]
            .into_iter()
            .all(|plane| plane.dot(center.extend(1.0)) + plane.truncate().abs().dot(span) >= 0.0)
    }

    /// The part of an image of `size` in which its ground and the shade beside it can be, as a corner and a size. Everything
    /// if the camera is in it.
    fn on_screen(&self, camera: &Camera, size: [u32; 2], shade: bool) -> [u32; 4] {
        let whole = [0, 0, size[0], size[1]];
        if !crate::trial::GRASS_ROOM.on() {
            return whole;
        }
        // `left_beside` goes so far towards the sun.
        let beside = 0.1 + if shade { 6.0 * 1.2 * self.blade_height } else { 0.0 };
        let [first, last] = self.corners();
        let low = Vec3::new(first.x - beside, self.low - 2.0 * self.blade_height, first.y - beside) - camera.position;
        let high = Vec3::new(last.x + beside, self.low + self.range + 2.0 * self.blade_height, last.y + beside) - camera.position;
        let [width, height] = size.map(|side| side as f32);
        let to_clip = crate::view::view_projection(camera, width / height, Vec2::ZERO);
        let (mut from, mut to) = (Vec2::MAX, Vec2::MIN);
        for corner in 0..8 {
            let part = |axis: usize| if corner >> axis & 1 == 0 { low[axis] } else { high[axis] };
            let clip = to_clip * Vec3::new(part(0), part(1), part(2)).extend(1.0);
            if !(clip.w > 0.01) {
                return whole;
            }
            let at = Vec2::new(0.5 + 0.5 * clip.x / clip.w, 0.5 - 0.5 * clip.y / clip.w) * Vec2::new(width, height);
            (from, to) = (from.min(at), to.max(at));
        }
        // The jitter moves it by less than a pixel.
        let most = Vec2::new(width, height);
        let (from, to) = ((from.floor() - 2.0).clamp(Vec2::ZERO, most), (to.ceil() + 2.0).clamp(Vec2::ZERO, most));
        [from.x as u32, from.y as u32, (to.x - from.x) as u32, (to.y - from.y) as u32]
    }

    /// Metres in which it ends at its low and high x and its low and high z. Where another one goes on it doesn't end, so a
    /// large meadow can be made of several.
    fn soft(&self, all: &[&GrassField]) -> [f32; 4] {
        // The streamed samples already include both sides of every cell
        // edge. Scanning the whole cut for neighbours would be quadratic.
        if self.has_diagonals() {
            return [0.0; 4];
        }
        let [low, high] = self.corners();
        let size = high - low;
        let goes_on = |at: Vec2| {
            all.iter().any(|other| {
                let [low, high] = other.corners();
                !std::ptr::eq(*other, self) && at.cmpge(low).all() && at.cmple(high).all()
            })
        };
        std::array::from_fn(|side| {
            let along = |part: f32| match side {
                0 => Vec2::new(low.x - 0.3, low.y + size.y * part),
                1 => Vec2::new(high.x + 0.3, low.y + size.y * part),
                2 => Vec2::new(low.x + size.x * part, low.y - 0.3),
                _ => Vec2::new(low.x + size.x * part, high.y + 0.3),
            };
            let across = if side < 2 { size.x } else { size.y };
            if (0..8).all(|at| goes_on(along((at as f32 + 0.5) / 8.0))) { 0.0 } else { SOFT.min(across * MOST_SOFT) }
        })
    }
}

/// From where a view asks how far away its grass is. That is its camera, unless it has no perspective. Such a camera may stand a
/// kilometre back, and shows things as large as one with an angle of 60 degrees does from 0.866 times its height away. So it asks from
/// there, in front of what it looks at.
fn eye_of(camera: &Camera, fields: &[&GrassField]) -> Vec3 {
    let Projection3D::Orthographic { height } = camera.projection else { return camera.position };
    let ahead = camera.rotation * Vec3::NEG_Z;
    // The place on the line of sight that is as high as the nearest field, so that it goes along with what the camera looks at. One
    // that looks along the ground never gets there, and has the place that is as far ahead as the middle of the field.
    let along = |field: &&GrassField| {
        let [low, high] = field.corners();
        let middle = (low + high) * 0.5;
        let to = Vec3::new(middle.x, field.low + 0.5 * field.range, middle.y) - camera.position;
        let away = ahead.dot(to);
        (if ahead.y.abs() > 0.17 { to.y / ahead.y } else { away }, (to - ahead * away).length())
    };
    let nearest = fields.iter().map(along).min_by(|a, b| a.1.total_cmp(&b.1));
    camera.position + ahead * nearest.map_or(0.0, |(away, _)| away - 0.866 * height)
}

/// `kept` in grass.wgsl: how many of the blades are there at a distance, as a share of `GrassField::blades`. `amount` is what the
/// settings want, and more than 1 of it is only for the ground near by, since far blades hide each other anyway.
fn kept(distance: f32, full: f32, reach: f32, [near, amount]: [f32; 2]) -> f32 {
    let smooth = |from: f32, to: f32| {
        let t = ((distance - from) / (to - from).max(1.0e-3)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let few = amount.min(1.0);
    let amount = near + (few - near) * smooth(full, if amount > 1.0 { 4.0 } else { 2.0 } * full);
    amount * (full / distance.max(0.01)).min(1.0).powf(FALL) * (1.0 - smooth(0.8 * reach, reach))
}

/// What there is of the blades up to `full`, where one sees each of them. From there on they get fewer until there are as many as
/// `amount` wants at twice that distance. Few of all blades are so near, so they cost little.
fn near_by(amount: f32) -> f32 {
    more_of(amount, crate::trial::GRASS_NEAR.get())
}
fn more_of(amount: f32, times: f32) -> f32 {
    amount.max((amount * times).min(1.0))
}

/// What a view gets of the distances of a field: `reach` and `full` are shorter where there are few plants.
fn shorter(amount: f32) -> f32 {
    (0.5 + 0.5 * amount).min(1.0)
}

/// `Field` in grass.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuField {
    origin: [f32; 2],
    spacing: f32,
    low: f32,
    range: f32,
    blade_height: f32,
    blade_width: f32,
    blades: f32,
    size: [u32; 2],
    reach: f32,
    full: f32,
    root: [f32; 3],
    /// Metres that sunlight goes through for each metre down.
    slant: f32,
    tip: [f32; 4],
    own: [f32; 2],
    earths: u32,
    amount: f32,
    start: [i32; 2],
    squares: [u32; 2],
    rooms: [u32; 4],
    soft: [f32; 4],
    /// The way to the sun, and how much of the shade beside the blades there is.
    sun: [f32; 4],
    /// How many of eight blades are broad leaves, how much blade there is in relation to an amount of 1, and up to how many
    /// times its reach the ground has the colour of the grass. The last is 1 in a frame in which blades are kept.
    made: [f32; 4],
    /// From where distances count to the camera, see [`eye_of`], and how much of a meadow stays behind the last blade.
    eye: [f32; 4],
    /// Patches to a metre, and how much shorter and drier the grass is between them.
    patches: [f32; 4],
    bands: [f32; 4],
}

impl GpuField {
    #[allow(clippy::too_many_arguments)]
    fn new(field: &GrassField, eye: Vec3, reach: f32, full: f32, amount: f32, soft: [f32; 4], sun_direction: [f32; 3], meadow: Meadow) -> Self {
        let [r, g, b] = field.tip;
        let (start, squares) = field.squares(eye, reach);
        Self {
            origin: field.origin.into(),
            spacing: field.spacing,
            low: field.low,
            range: field.range,
            blade_height: field.blade_height,
            blade_width: field.blade_width,
            blades: field.blades,
            size: field.size,
            reach,
            full,
            root: field.root,
            slant: 1.0 / (-sun_direction[1]).max(0.1),
            tip: [r, g, b, near_by(amount)],
            own: field.own,
            earths: field.known().len() as u32,
            amount,
            start,
            squares,
            rooms: field.rooms(reach, amount),
            soft,
            sun: [-sun_direction[0], -sun_direction[1], -sun_direction[2], crate::trial::GRASS_SHADE.get()],
            made: [
                (field.leaves.clamp(0.0, 1.0) * crate::trial::LOW_LEAVES.get() * 8.0).round(),
                // Fewer blades are wider, but not so much that they cover as much.
                if amount < 1.0 { amount.max(0.02).powf(0.25) } else { amount },
                field.ground_reach(crate::trial::FAR_GROUND.get()),
                0.0,
            ],
            eye: [0.0, 0.0, 0.0, (crate::trial::FAR_GROUND.get() - 1.0).clamp(0.0, 1.0)],
            bands: meadow.bands(reach),
            patches: [
                if field.patch_size > 0.0 { 1.0 / field.patch_size.max(0.5) } else { 0.0 },
                field.patch_height.clamp(0.0, 0.95),
                field.patch_color.clamp(0.0, 1.0),
                if field.has_diagonals() { meadow.spacing } else { 0.0 },
            ],
        }
    }
}

/// What draws grass. There is a second one for wet grass.
struct Brushes {
    /// `DRY` or `WET`, and the layouts of the first group of each.
    passes: [usize; 5],
    layouts: [Vec<horizon_gpu::BindGroupLayout>; 5],
    keep: horizon_gpu::ComputePipeline,
    cover: [horizon_gpu::RenderPipeline; 2],
    /// Both of `cover` in one, if the card can.
    ground: Option<horizon_gpu::RenderPipeline>,
    /// Two triangles per tuft beyond the individual blades.
    tufts: horizon_gpu::RenderPipeline,
    /// By detail.
    draw: [horizon_gpu::RenderPipeline; 3],
    kept: [horizon_gpu::RenderPipeline; 3],
}

/// Made with the first grass, so a world without any pays nothing.
struct Kit {
    /// Of `pick` and `earths`, by group.
    layouts: [Vec<horizon_gpu::BindGroupLayout>; 2],
    pick: horizon_gpu::ComputePipeline,
    earths: horizon_gpu::ComputePipeline,
    dry: Brushes,
    corners: horizon_gpu::Buffer,
    /// The arguments of nothing, copied before anything is counted, see `nothing`.
    nothing: horizon_gpu::Buffer,
    /// The number of each detail with one of `RINGS`, `APART` from each other.
    details: horizon_gpu::Buffer,
}

/// The list of all blades that are kept, for one view after the other.
struct Pool {
    blades: horizon_gpu::Buffer,
    /// How many it has room for.
    room: u32,
    taken: horizon_gpu::Buffer,
}

/// What a field needs to have its blades kept.
struct Keep {
    /// [`Pool::room`] of the pool it was made for. A pool only ever becomes larger.
    room: u32,
    /// Arguments of the draws of three details, and of three for the bundles that found no room.
    draws: horizon_gpu::Buffer,
    /// The bundles of these draws.
    lists: horizon_gpu::Buffer,
}

/// What a field gives to the [`Brushes`] that draw it.
struct Groups {
    draw: horizon_gpu::BindGroup,
    cover: horizon_gpu::BindGroup,
    ground: Option<horizon_gpu::BindGroup>,
    kept: Option<KeptGroups>,
}

struct KeptGroups {
    find: horizon_gpu::BindGroup,
    draw: horizon_gpu::BindGroup,
    left: horizon_gpu::BindGroup,
}

/// A field in a view.
struct Patch {
    /// Of the view.
    made_for: u64,
    /// The samples that were uploaded, held so that no other ones can get their address.
    samples: Arc<[u32]>,
    under: Arc<[u8]>,
    /// The samples, and behind them what is under them.
    land: horizon_gpu::Buffer,
    earths: Arc<[Earth]>,
    list: horizon_gpu::Buffer,
    /// [`GrassField::rooms`] of its bundles.
    rooms: [u32; 4],
    look: horizon_gpu::BindGroup,
    uniform: Input,
    /// The colours under it.
    colors: horizon_gpu::Buffer,
    /// How many bundles each detail has, as the arguments of three draws or of three dispatches.
    draws: horizon_gpu::Buffer,
    bundles: horizon_gpu::Buffer,
    pick: horizon_gpu::BindGroup,
    /// None in frames in which no blade is kept.
    keep: Option<Keep>,
    /// Those of dry grass have no number. Those of wet grass have the generation of the scene, whose map of what is under a roof
    /// is in them.
    groups: Option<(Option<u64>, Groups)>,
}

#[derive(Default)]
pub struct Grass {
    kit: Late<Kit>,
    wet: Late<Brushes>,
    /// The materials and their pictures, for the generations of the scene and of the maps.
    materials: Option<([u64; 2], [horizon_gpu::BindGroup; 2])>,
    /// By view, and then by field. A field that is out of reach has none.
    views: Vec<Vec<Option<Patch>>>,
    pool: Option<Pool>,
    /// In place of [`MOST_KEPT`].
    #[cfg(test)]
    most_kept: Option<u32>,
    /// Whether the log has it that a field asks for too much.
    told: bool,
}

impl Grass {
    /// The arguments of the draws of every field in a view: five words for each, of which the second is how many bundles of at the
    /// most [`BLADES`] it has in view.
    pub fn draws(&self, view: usize) -> impl Iterator<Item = &horizon_gpu::Buffer> {
        self.views.get(view).into_iter().flatten().flatten().map(|patch| patch.keep.as_ref().map_or(&patch.draws, |keep| &keep.draws))
    }
}

fn compute_of(gpu: &Gpu, module: &horizon_gpu::ShaderModule, pass: &PassDesc, layouts: &[horizon_gpu::BindGroupLayout]) -> horizon_gpu::ComputePipeline {
    gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
        label: Some(pass.entry),
        layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
        module,
        entry_point: Some(pass.entry),
        compilation_options: Default::default(),
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

impl Brushes {
    fn wet(gpu: &Gpu) -> Self {
        Self::new(gpu, &gpu.device.create_shader_module(PASSES[WET[0]].module()), WET)
    }

    fn new(gpu: &Gpu, module: &horizon_gpu::ShaderModule, passes: [usize; 5]) -> Self {
        let layouts = passes.map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let [blades, below, keep, kept, ground] = std::array::from_fn(|at| (&PASSES[passes[at]], &layouts[at]));
        let layout = |(pass, own): (&PassDesc, &Vec<horizon_gpu::BindGroupLayout>)| pass.pipeline_layout(&gpu.device, own);
        let draw = |of: (&PassDesc, &Vec<horizon_gpu::BindGroupLayout>), detail: usize| {
            let (pass, detail) = (of.0, detail as f64);
            let constants = &[("DETAIL", detail)];
            let options = || horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() };
            let targets = [GB_COLOR_FORMAT, GB_NORMAL_FORMAT, GB_PARAMS_FORMAT, HDR_FORMAT, MOTION_FORMAT];
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&layout(of)),
                vertex: horizon_gpu::VertexState {
                    module,
                    entry_point: Some(pass.entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module,
                    entry_point: Some(pass.also[0]),
                    compilation_options: options(),
                    targets: &targets.map(|format| Some(format.into())),
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let cover = |at: usize| {
            let part = at as f64;
            let constants = &[("PART", part)];
            let options = || horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() };
            let (colour, params) = match part {
                0.0 => (horizon_gpu::ColorWrites::COLOR, horizon_gpu::ColorWrites::empty()),
                _ => (horizon_gpu::ColorWrites::ALPHA, horizon_gpu::ColorWrites::ALL),
            };
            let blend = (part == 0.0).then_some(horizon_gpu::BlendState::ALPHA_BLENDING);
            let colour = horizon_gpu::ColorTargetState { format: GB_COLOR_FORMAT, blend, write_mask: colour };
            let params = horizon_gpu::ColorTargetState { format: GB_PARAMS_FORMAT, blend: None, write_mask: params };
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(below.0.entry),
                layout: Some(&layout(below)),
                vertex: horizon_gpu::VertexState {
                    module,
                    entry_point: Some(below.0.entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module,
                    entry_point: Some(below.0.also[0]),
                    compilation_options: options(),
                    targets: &[Some(colour), Some(params)],
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let once = || gpu.device.features().contains(TWO_COLORS).then(|| ground_once(gpu, ground.0, &layout(ground)));
        let draws = || array_at_once(|at| if at < 4 { draw(blades, at) } else { draw(kept, at - 4) });
        let ((keep, draws), (cover, ground)) =
            join(|| join(|| compute_of(gpu, module, keep.0, keep.1), draws), || join(|| array_at_once(cover), once));
        let [near, middle, far, tufts, kept @ ..]: [horizon_gpu::RenderPipeline; 7] = draws;
        Self { passes, layouts, keep, cover, ground, draw: [near, middle, far], kept, tufts }
    }

    /// `details` are those of the [`Kit`], and `map` is what wet grass has to know, the map of what is under a roof.
    fn groups(
        &self,
        ctx: &FrameContext<'_>,
        patch: &Patch,
        pool: Option<&Pool>,
        details: horizon_gpu::BindingResource<'_>,
        map: Option<&horizon_gpu::TextureView>,
    ) -> Groups {
        let t = &*ctx.targets;
        let [view, given] = [(0, t.uniform.as_entire_binding()), (1, patch.uniform.binding())];
        let [land, colors] = [(2, patch.land.as_entire_binding()), (7, patch.colors.as_entire_binding())];
        let bundles = (5, patch.bundles.as_entire_binding());
        let depth = (6, horizon_gpu::BindingResource::TextureView(&t.depth.view));
        let params = (17, horizon_gpu::BindingResource::TextureView(&t.gb_params.view));
        let map = map.map(|map| (10, horizon_gpu::BindingResource::TextureView(map)));
        let plain = |at: usize, entries: &[(u32, horizon_gpu::BindingResource<'_>)]| {
            bind(ctx.gpu, PASSES[self.passes[at]].entry, &self.layouts[at][0], entries)
        };
        let group = |at: usize, entries: &[(u32, horizon_gpu::BindingResource<'_>)]| {
            let entries: Vec<_> = entries.iter().cloned().chain(map.clone()).collect();
            plain(at, &entries)
        };
        let cover = [view.clone(), given.clone(), land.clone(), depth, colors.clone()];
        let ground: Vec<_> = cover.iter().cloned().chain([params]).collect();
        let kept = patch.keep.as_ref().zip(pool).map(|(keep, pool)| {
            let blades = pool.blades.as_entire_binding();
            let lists = keep.lists.as_entire_binding();
            let find = [
                view.clone(),
                given.clone(),
                land.clone(),
                bundles.clone(),
                colors.clone(),
                (11, details),
                (13, blades.clone()),
                (14, keep.draws.as_entire_binding()),
                (15, lists.clone()),
                (16, pool.taken.as_entire_binding()),
            ];
            KeptGroups {
                find: group(2, &find),
                // Their colours are worked out by then, so they don't need the map.
                draw: plain(3, &[view.clone(), given.clone(), (5, lists.clone()), (12, blades)]),
                left: group(0, &[view.clone(), given.clone(), land.clone(), (5, lists), colors.clone()]),
            }
        });
        Groups {
            cover: group(1, &cover),
            ground: self.ground.as_ref().map(|_| group(4, &ground)),
            draw: group(0, &[view, given, land, bundles, colors]),
            kept,
        }
    }
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts = [PICK, EARTHS].map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let module = gpu.device.create_shader_module(PASSES[PICK].module());
        let computes = || array_at_once(|at| compute_of(gpu, &module, &PASSES[[PICK, EARTHS][at]], &layouts[at]));
        let ([pick, earths], dry) = join(computes, || Brushes::new(gpu, &module, DRY));
        let mut corners = vec![];
        let blades = blade_strips(&mut corners, BENDS, [1; 3]);
        let shoots = blade_strips(&mut corners, MEADOW_BENDS, SHOOTS);
        let args = [nothing(&blades), nothing(&shoots)];
        let nothing = storage_buffer(gpu, "no grass", size_of_val(&args) as u64);
        gpu.queue.write_buffer(&nothing, 0, bytemuck::cast_slice(&args));
        let details = uniform_buffer(gpu, "details and rings of grass", APART * RINGS.len() as u64);
        for (at, [from, to]) in (0u32..).zip(RINGS) {
            gpu.queue.write_buffer(&details, u64::from(at) * APART, bytemuck::bytes_of(&[at, from, to, 0]));
        }
        let indices = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("corners of grass"),
            size: size_of_val(&corners[..]) as u64,
            usage: horizon_gpu::BufferUsages::INDEX | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&indices, 0, bytemuck::cast_slice(&corners));
        Self { layouts, pick, earths, dry, corners: indices, nothing, details }
    }

    fn patch(&self, ctx: &FrameContext<'_>, field: &GrassField, rooms: [u32; 4]) -> Patch {
        use horizon_gpu::BufferUsages as U;
        let gpu = ctx.gpu;
        let known = field.known();
        let buffer = storage_buffer(gpu, "land with grass", field.samples.len() as u64 * 4 + field.under.len().next_multiple_of(4) as u64);
        write_land(gpu, &buffer, field);
        let list = storage_buffer(gpu, "what grass stands on", (known.len().max(1) * size_of::<Earth>()) as u64);
        gpu.queue.write_buffer(&list, 0, bytemuck::cast_slice(known));
        let under = storage_buffer(gpu, "colours under grass", known.len().max(1) as u64 * 16);
        let uniform = Input::of::<GpuField>(gpu);
        let draws = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("grass draws"),
            size: DRAW_SIZE * 3,
            usage: U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC,
            mapped_at_creation: false,
        });
        let bundles = storage_buffer(gpu, "bundles of grass", u64::from(rooms[3]).max(1) * 8);
        let view = ctx.targets.uniform.as_entire_binding();
        let (given, land) = (uniform.binding(), buffer.as_entire_binding());
        let pick = [
            (11, self.detail()),
            (0, view),
            (1, given.clone()),
            (2, land),
            (3, draws.as_entire_binding()),
            (4, bundles.as_entire_binding()),
        ];
        let look = [(1, given), (8, list.as_entire_binding()), (9, under.as_entire_binding())];
        let group = |of: usize, entries: &[_]| bind(gpu, PASSES[[PICK, EARTHS][of]].entry, &self.layouts[of][0], entries);
        Patch {
            made_for: ctx.targets.generation(),
            samples: field.samples.clone(),
            under: field.under.clone(),
            land: buffer.clone(),
            earths: field.earths.clone(),
            list: list.clone(),
            rooms,
            look: group(1, &look),
            pick: group(0, &pick),
            keep: None,
            groups: None,
            uniform,
            colors: under.clone(),
            draws,
            bundles,
        }
    }

    /// One of `details`, which one is said with the group.
    fn detail(&self) -> horizon_gpu::BindingResource<'_> {
        horizon_gpu::BindingResource::Buffer(horizon_gpu::BufferBinding { buffer: &self.details, offset: 0, size: std::num::NonZeroU64::new(16) })
    }
}

/// What keeps the blades of a field in a pool.
fn keep(gpu: &Gpu, patch: &Patch, pool: &Pool) -> Keep {
    use horizon_gpu::BufferUsages as U;
    let draws = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("draws of kept grass"),
        size: DRAW_SIZE * 6,
        usage: U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC,
        mapped_at_creation: false,
    });
    Keep { room: pool.room, draws, lists: storage_buffer(gpu, "bundles of kept grass", patch.bundles.size()) }
}

/// Both parts of the ground in one draw, for a device with [`TWO_COLORS`].
fn ground_once(gpu: &Gpu, pass: &PassDesc, layout: &horizon_gpu::PipelineLayout) -> horizon_gpu::RenderPipeline {
    use horizon_gpu::{BlendComponent, BlendFactor, BlendOperation};
    let module = gpu.device.create_shader_module(pass.module());
    let constants = &[("PART", 2.0)];
    let options = || horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() };
    // What was there is lost by the share that the second colour says, which is another one for the alpha.
    let part = |src_factor, dst_factor| BlendComponent { src_factor, dst_factor, operation: BlendOperation::Add };
    let blend = horizon_gpu::BlendState {
        color: part(BlendFactor::Src1, BlendFactor::OneMinusSrc1),
        alpha: part(BlendFactor::Zero, BlendFactor::OneMinusSrc1Alpha),
    };
    let color = horizon_gpu::ColorTargetState { format: GB_COLOR_FORMAT, blend: Some(blend), write_mask: horizon_gpu::ColorWrites::ALL };
    gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some(pass.also[0]),
        layout: Some(layout),
        vertex: horizon_gpu::VertexState { module: &module, entry_point: Some(pass.entry), compilation_options: options(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(horizon_gpu::FragmentState {
            module: &module,
            entry_point: Some(pass.also[0]),
            compilation_options: options(),
            targets: &[Some(color)],
        }),
        multiview_mask: None,
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

/// Whether two of the fields lie over each other. Then their ground has to be drawn in two parts, because nobody says which of two
/// images that one draw writes to a place is the last.
fn overlap(fields: &[&GrassField]) -> bool {
    // Those of one meadow share an edge, or miss it by a rounding.
    const EDGE: f32 = 0.01;
    let corners: Vec<_> = fields.iter().map(|field| field.corners()).collect();
    let over = |[low, high]: &[Vec2; 2], [other_low, other_high]: &[Vec2; 2]| {
        (*low + EDGE).cmplt(*other_high).all() && (*other_low + EDGE).cmplt(*high).all()
    };
    corners.iter().enumerate().any(|(at, one)| corners[..at].iter().any(|other| over(one, other)))
}

/// Arguments of nothing: of the three draws of [`Patch::draws`], of the three dispatches that take their place where blades are
/// kept, and of the six draws of [`Keep::draws`]. `parts` are the corners of each detail. The second word is what is counted.
fn nothing(parts: &[std::ops::Range<usize>; 3]) -> [[u32; 5]; 12] {
    let draws = parts.clone().map(|part| [part.len() as u32, 0, part.start as u32, 0, 0]);
    std::array::from_fn(|at| if at / 3 == 1 { [0, 0, 1, 1, 0] } else { draws[at % 3] })
}

/// The corners of the triangles of a bundle, and which of them belong to each detail. A blade is a strip, so most of its corners
/// are in three triangles, and with these each is worked out once.
fn blade_strips(corners: &mut Vec<u16>, bends: [u32; 3], shoots: [u32; 3]) -> [std::ops::Range<usize>; 3] {
    std::array::from_fn(|tier| {
        let bends = bends[tier];
        let shoots = shoots[tier];
        let from = corners.len();
        let triangles = bends * 2 + 1;
        for blade in 0..BUNDLE * shoots {
            let first = blade * (triangles + 2);
            corners.extend((0..triangles).flat_map(|at| [0, 1, 2].map(|corner| (first + at + corner) as u16)));
        }
        from..corners.len()
    })
}

/// The samples of a field, and behind them what is under them.
fn write_land(gpu: &Gpu, land: &horizon_gpu::Buffer, field: &GrassField) {
    gpu.queue.write_buffer(land, 0, bytemuck::cast_slice(&field.samples));
    let behind = field.samples.len() as u64 * 4;
    let (whole, rest) = field.under.as_chunks::<4>();
    gpu.queue.write_buffer(land, behind, whole.as_flattened());
    if !rest.is_empty() {
        let mut last = [NO_EARTH; 4];
        last[..rest.len()].copy_from_slice(rest);
        gpu.queue.write_buffer(land, behind + whole.len() as u64 * 4, &last);
    }
}

impl Grass {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame, if it has grass or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let grows = world.grass.iter().any(|field| field.grows());
        self.kit.prepare(first.needs_or_may(grows), || Kit::new(gpu));
        self.wet.prepare(first.needs(grows && world.weather.as_ref().is_some_and(Weather3D::gets_wet)), || Brushes::wet(gpu));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.kit.ahead(gpu, Kit::new);
    }

    /// Has what draws wet grass made again from new shaders.
    pub(crate) fn renew(&mut self) {
        self.wet = Late::default();
        self.views.iter_mut().flatten().flatten().for_each(|patch| patch.groups = None);
    }

    #[cfg(test)]
    pub fn is_there(&self) -> bool {
        self.kit.is_there()
    }
    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.kit.is_made()
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making() || self.wet.is_making()
    }

    /// Draws all fields over the G-buffer, the depth and the motion.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        self.views.resize_with(crate::capture::view_slots(ctx), Vec::new);
        let patches = &mut self.views[ctx.view_index];
        // Light probes don't look at grass. It is no occluder to speak of, and it would be in the way of their faces.
        let meadow = Meadow::for_view(ctx.view.settings.foliage);
        let adjusted: Vec<_> = ctx
            .world
            .grass
            .iter()
            .filter(|field| field.grows() && !ctx.targets.capture)
            .map(|field| meadow.field(field))
            .collect();
        let fields: Vec<_> = adjusted.iter().collect();
        patches.resize_with(fields.len(), || None);
        let amount = (ctx.view.settings.foliage * crate::trial::GRASS_AMOUNT.get()).clamp(0.0, MOST_AMOUNT);
        let far_ground = crate::trial::FAR_GROUND.get();
        let distant = crate::trial::DISTANT_GRASS.on();
        // A large meadow is made of many fields, and each is a picture of its own to go over. What is out of reach has no blade
        // and no shade in the picture. It keeps its buffers for some metres more, so that nobody who walks to and fro makes
        // them again and again.
        let mut near = vec![];
        let camera = &ctx.view.camera;
        let eye = eye_of(camera, &fields);
        for (at, field) in fields.iter().enumerate() {
            let reach = field.reach.min(MOST_REACH) * shorter(amount);
            let tints = field.ground_reach(far_ground);
            let away = field.away(eye) - 8.0 * field.blade_height;
            let end = if !field.has_diagonals() {
                tints * reach
            } else if distant {
                meadow.ends[2]
            } else {
                reach
            };
            if amount <= 0.0 {
                patches[at] = None;
            } else if away < end {
                if field.has_diagonals() && !field.in_view(camera, ctx.view.extent) {
                    continue;
                }
                near.push((at, *field));
            } else if away > end + 0.25 * reach {
                patches[at] = None;
            }
        }
        if near.is_empty() {
            return;
        }
        // Only the two closest passes need blades or a screen-space tint.
        let with_ground = |field: &GrassField| {
            !field.has_diagonals() && field.away(eye) < tint_reach(far_ground) * field.reach.min(MOST_REACH) * shorter(amount) + 8.0 * field.blade_height
        };
        let with_blades = |field: &GrassField| field.away(eye) < field.reach.min(MOST_REACH) * shorter(amount) + 8.0 * field.blade_height;
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        // They start to be made with the first drop, and by then nothing is wet yet.
        let weather = ctx.world.weather.as_ref().filter(|weather| weather.gets_wet());
        let wet = weather.and_then(|_| self.wet.get(ctx.gpu, Brushes::wet)).filter(|_| weather.is_some_and(Weather3D::is_wet));
        let wet = wet.and_then(|brushes| Some((&*brushes, ctx.scene.cover.view()?)));
        let (brushes, map) = wet.map_or((&kit.dry, None), |(brushes, map)| (brushes, Some(map)));
        let stores = |field: &GrassField| field.has_diagonals() || crate::trial::GRASS_KEPT.on();
        let keeps = near.iter().any(|(_, field)| stores(field) && with_blades(field));
        if keeps {
            let rooms = near.iter().filter(|(_, field)| stores(field) && with_blades(field)).map(|(_, field)| {
                let [.., all] = field.rooms(field.reach.min(MOST_REACH) * shorter(amount), amount);
                all.saturating_mul(BUNDLE)
            });
            #[cfg(test)]
            let most = self.most_kept.unwrap_or(MOST_KEPT);
            #[cfg(not(test))]
            let most = MOST_KEPT;
            let room = rooms.fold(0u32, u32::saturating_add).clamp(BUNDLE, most).next_power_of_two();
            if self.pool.as_ref().is_none_or(|pool| pool.room < room) {
                let blades = storage_buffer(ctx.gpu, "blades of grass", u64::from(room) * KEPT_SIZE);
                self.pool = Some(Pool { blades, room, taken: storage_buffer(ctx.gpu, "how many blades of grass", 4) });
            }
        }
        let pool = self.pool.as_ref().filter(|_| keeps);
        if let Some(pool) = pool {
            ctx.encoder.clear_buffer(&pool.taken, 0, None);
        }
        for (at, field) in near.iter().copied() {
            let pool = pool.filter(|_| stores(field));
            let (reach, wanted) = (field.reach.min(MOST_REACH) * shorter(amount), field.full * shorter(amount));
            let whole = field.rooms(reach, amount);
            // What has only the colour of its grass has no list of blades until somebody comes nearer, and then it keeps it.
            let (rooms, has_blades) = if with_blades(field) { (whole, true) } else { ([0; 4], false) };
            let fits = |p: &Patch| {
                let lengths = |samples: &[u32], under: &[u8], earths: &[Earth]| [samples.len(), under.len(), earths.len()];
                p.made_for == ctx.targets.generation()
                    && (p.rooms == rooms || !has_blades && p.rooms == whole)
                    && lengths(&p.samples, &p.under, &p.earths) == lengths(&field.samples, &field.under, &field.earths)
            };
            let patch = match &mut patches[at] {
                Some(patch) if fits(patch) => {
                    // Grass that is being painted is new many times a second.
                    if !Arc::ptr_eq(&patch.samples, &field.samples) || !Arc::ptr_eq(&patch.under, &field.under) {
                        write_land(ctx.gpu, &patch.land, field);
                        patch.samples = field.samples.clone();
                        patch.under = field.under.clone();
                    }
                    if !Arc::ptr_eq(&patch.earths, &field.earths) {
                        ctx.gpu.queue.write_buffer(&patch.list, 0, bytemuck::cast_slice(field.known()));
                        patch.earths = field.earths.clone();
                    }
                    patch
                }
                other => other.insert(kit.patch(ctx, field, rooms)),
            };
            let full = if has_blades {
                field.fitting(&Camera { position: eye, ..*camera }, ctx.view.extent, reach, wanted, amount)
            } else {
                wanted
            };
            if full < wanted && !self.told {
                self.told = true;
                log_warning!(
                    "The grass field exceeds the blade limit and is thinned out: full density of {} blades per m² up to {full:.0} m, not {wanted:.0} m. Reduce `blades` or `reach`, or use wider blades.",
                    field.blades
                );
            }
            let mut given = GpuField::new(field, eye, reach, full, amount, field.soft(&fields), ctx.world.environment.sun_direction, meadow);
            given.eye[..3].copy_from_slice(&(camera.position - eye).to_array());
            given.made[3] = if pool.is_some() { 1.0 } else { 0.0 };
            patch.uniform.write(0, bytemuck::bytes_of(&given));
            match pool {
                None if patch.keep.is_some() => (patch.keep, patch.groups) = (None, None),
                Some(pool) if has_blades && patch.keep.as_ref().is_none_or(|keep| keep.room != pool.room) => {
                    (patch.keep, patch.groups) = (Some(keep(ctx.gpu, patch, pool)), None);
                }
                _ => {}
            }
            let made_for = map.map(|_| ctx.scene.generation());
            if patch.groups.as_ref().is_none_or(|(old, _)| *old != made_for) {
                patch.groups = Some((made_for, brushes.groups(ctx, patch, pool, kit.detail(), map)));
            }
            let base = if field.has_diagonals() { DRAW_SIZE * 12 } else { 0 };
            let from = base + if pool.is_some() { DRAW_SIZE * 3 } else { 0 };
            ctx.encoder.copy_buffer_to_buffer(&kit.nothing, from, &patch.draws, 0, DRAW_SIZE * 3);
            if let Some(keep) = &patch.keep {
                ctx.encoder.copy_buffer_to_buffer(&kit.nothing, base + DRAW_SIZE * 6, &keep.draws, 0, DRAW_SIZE * 6);
            }
        }
        let of_patch = |at: usize| patches[at].as_ref().and_then(|patch| Some((patch, &patch.groups.as_ref()?.1)));
        let drawn: Vec<_> = near.iter().filter_map(|(at, field)| of_patch(*at).map(|(patch, groups)| (patch, groups, *field))).collect();
        let pass = ctx.encoder.compute("grass in view");
        if drawn.iter().any(|(.., field)| !field.known().is_empty()) {
            // Every frame, because a picture may have come and a colour may be another one, and it is next to nothing.
            let scene = &*ctx.scene;
            let made_for = [scene.generation(), scene.material_maps.generation()];
            if self.materials.as_ref().is_none_or(|(old, _)| *old != made_for) {
                let layouts = &kit.layouts[1];
                let materials = bind(ctx.gpu, PASSES[EARTHS].entry, &layouts[2], &[(0, scene.materials.as_entire_binding())]);
                self.materials = Some((made_for, [materials, scene.material_maps.bind_group(ctx.gpu, &layouts[3])]));
            }
            pass.set_pipeline(&kit.earths);
            if let Some((_, [materials, maps])) = &self.materials {
                pass.set_bind_group(2, materials, &[]);
                pass.set_bind_group(3, maps, &[]);
            }
            for (patch, _, field) in drawn.iter().filter(|(.., field)| !field.known().is_empty()) {
                pass.set_bind_group(0, &patch.look, &[]);
                pass.dispatch_workgroups((field.known().len() as u32).div_ceil(16), 1, 1);
            }
        }
        pass.set_pipeline(&kit.pick);
        // Two dispatches that write to the same list run one after the other. Those of different fields may run at once.
        let rings = if crate::trial::GRASS_RINGS.on() { 0..3 } else { 3..4 };
        for (at, [from, to]) in (0u32..).zip(RINGS).skip(rings.start).take(rings.len()) {
            for (patch, _, field) in drawn.iter().filter(|(.., field)| with_blades(field)) {
                let (_, squares) = field.squares(eye, field.reach.min(MOST_REACH) * shorter(amount));
                let [wide, long] = squares.map(|many| many.div_ceil(8));
                if wide.max(long) > from {
                    pass.set_bind_group(0, &patch.pick, &[at * APART as u32]);
                    pass.dispatch_workgroups(wide.min(to), long.min(to), 1);
                }
            }
        }
        let kept = drawn.iter().filter(|(.., field)| with_blades(field));
        let kept: Vec<_> = kept.filter_map(|(patch, groups, _)| Some((*patch, patch.keep.as_ref()?, groups.kept.as_ref()?))).collect();
        if !kept.is_empty() {
            pass.set_pipeline(&brushes.keep);
        }
        for (patch, _, groups) in &kept {
            for detail in 0..3u32 {
                pass.set_bind_group(0, &groups.find, &[detail * APART as u32]);
                // How many bundles there are is the second word of each.
                pass.dispatch_workgroups_indirect(&patch.draws, u64::from(detail) * DRAW_SIZE + 4);
            }
        }

        let t = &*ctx.targets;
        let load = |view| {
            let ops = horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store };
            Some(horizon_gpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        let fields: Vec<_> = drawn.iter().filter(|(.., field)| with_ground(field)).map(|(.., field)| *field).collect();
        let ground = brushes.ground.as_ref().filter(|_| crate::trial::GROUND_ONCE.on() && !overlap(&fields));
        // Before the blades, which have a depth of their own.
        let targets = [&t.gb_color.view, &t.gb_params.view].map(load);
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("ground under grass"),
            color_attachments: &targets[..if ground.is_some() { 1 } else { 2 }],
            ..Default::default()
        });
        let shade = crate::trial::GRASS_SHADE.get() > 0.0;
        for (_, groups, field) in drawn.iter().filter(|(.., field)| with_ground(field)) {
            let [x, y, width, height] = field.on_screen(&ctx.view.camera, t.size, shade);
            if width == 0 || height == 0 {
                continue;
            }
            pass.set_scissor_rect(x, y, width, height);
            if let (Some(ground), Some(group)) = (ground, &groups.ground) {
                pass.set_bind_group(0, group, &[]);
                pass.set_pipeline(ground);
                pass.draw(0..3, 0..1);
                continue;
            }
            pass.set_bind_group(0, &groups.cover, &[]);
            for part in &brushes.cover {
                pass.set_pipeline(part);
                pass.draw(0..3, 0..1);
            }
        }
        drop(pass);
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("grass"),
            color_attachments: &[&t.gb_color.view, &t.gb_normal.view, &t.gb_params.view, &t.hdr.view, &t.motion.view].map(load),
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &t.depth.view,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_index_buffer(kit.corners.slice(..), horizon_gpu::IndexFormat::Uint16);
        for (_, keep, groups) in &kept {
            for (group, pipelines, first) in [(&groups.draw, &brushes.kept, 0), (&groups.left, &brushes.draw, 3)] {
                pass.set_bind_group(0, group, &[]);
                for (detail, pipeline) in (first..).zip(pipelines) {
                    pass.set_pipeline(pipeline);
                    pass.draw_indexed_indirect(&keep.draws, detail * DRAW_SIZE);
                }
            }
        }
        for (patch, groups, _) in drawn.iter().filter(|(patch, _, field)| with_blades(field) && patch.keep.is_none()) {
            pass.set_bind_group(0, &groups.draw, &[]);
            for (detail, pipeline) in (0u64..).zip(&brushes.draw) {
                pass.set_pipeline(pipeline);
                pass.draw_indexed_indirect(&patch.draws, detail * DRAW_SIZE);
            }
        }
        if !distant {
            return;
        }
        pass.set_pipeline(&brushes.tufts);
        for (_, groups, field) in drawn.iter().filter(|(.., field)| field.has_diagonals()) {
            pass.set_bind_group(0, &groups.draw, &[]);
            let reach = field.reach.min(MOST_REACH) * shorter(amount);
            for (tier, vertices) in (0u32..).zip(field.tufts(eye, reach, meadow)) {
                if vertices > 0 {
                    pass.draw(0..vertices, tier..tier + 1);
                }
            }
        }
    }
}
