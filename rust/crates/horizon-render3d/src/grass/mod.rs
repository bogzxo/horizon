//! Grass made on the GPU (part 7E of the plan for plants).
//!
//! Nobody stores a blade: `grass.wgsl` works it out from the number of its square metre. It is drawn after the surfaces have
//! been shaded, straight into the G-buffer, so lighting, shadows, GTAO and TAA treat it like anything else. It isn't in the
//! visibility buffer and throws no shadows. In wind the blades sway, and their motion says so.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3, Vec4, Vec4Swizzles};
use horizon_core::log_warning;
use horizon_nanite::gpu::GpuView;
use wgpu::{BindGroupLayoutEntry, ShaderStages};

use crate::api::{Camera, RenderWorld3D};
use crate::at_once::{array_at_once, join};
use crate::frame::FrameContext;
use crate::late::Late;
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
const GRASS: &str = include_str!("grass.wgsl");

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_grass",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, C), uniform::<GpuField>(1, C), storage(2, C), storage_mut(3, C), storage_mut(4, C)]],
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
    // Only made once something is wet.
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
];
const DRAW_GROUP: &[BindGroupLayoutEntry] =
    &[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(2, V), storage(5, V), storage(7, V)];
const PICK: usize = 0;
const DRAW: usize = 1;
const COVER: usize = 2;
const EARTHS: usize = 3;
const WET_DRAW: usize = 4;
const WET_COVER: usize = 5;

/// `BUNDLE` in grass.wgsl, the most bundles that a field has room for of each detail, and the bends of a blade by its detail.
const BUNDLE: u32 = 32;
const ROOM: u32 = 32_768;
/// Bytes of the arguments of a draw with corners that are shared.
const DRAW_SIZE: u64 = 20;
const BENDS: [u32; 3] = [4, 2, 0];
/// `BENDS` in grass.wgsl: metres from which on blades have fewer bends.
const NEAR: [f32; 2] = [4.0, 20.0];
/// Directions in which [`GrassField::fitting`] looks, and metres from one of its rings to the next.
const AROUND: u32 = 48;
const RING: f32 = 2.0;
/// The furthest that grass can reach, in metres.
const MOST_REACH: f32 = 200.0;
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
    /// On a square metre where the density is full.
    pub blades: f32,
    /// Metres up to which all of them are there, and where the last one goes.
    pub full: f32,
    pub reach: f32,
    /// The colours at the ground and at the tip, and how much of each there is. The rest is the colour of the ground, and where
    /// that isn't known they are taken whole.
    pub root: [f32; 3],
    pub tip: [f32; 3],
    pub own: [f32; 2],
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
            full: 8.0,
            reach: 80.0,
            root: [0.03, 0.055, 0.014],
            tip: [0.1, 0.17, 0.035],
            own: [1.0; 2],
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

    /// What it stands on, if that is known of every sample.
    fn known(&self) -> &[Earth] {
        if self.under.len() == self.samples.len() { &self.earths[..self.earths.len().min(NO_EARTH as usize)] } else { &[] }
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
    fn fitting(&self, camera: &Camera, extent: [u32; 2], reach: f32, full: f32) -> f32 {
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
                sum[detail] += squares * (kept(*nearest, full, reach) * self.blades / BUNDLE as f32).ceil();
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
    fn rooms(&self, reach: f32) -> [u32; 4] {
        if !crate::trial::GRASS_ROOM.on() {
            return [0, ROOM, 2 * ROOM, 3 * ROOM];
        }
        let [low, high] = self.corners();
        let own = (high - low).to_array().map(|long| long as u64 + 4);
        let each = u64::from((self.blades.ceil() as u32).div_ceil(BUNDLE));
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

/// `kept` in grass.wgsl: the share of the blades that is there at a distance.
fn kept(distance: f32, full: f32, reach: f32) -> f32 {
    let end = ((distance / reach - 0.8) / 0.2).clamp(0.0, 1.0);
    (full / distance.max(0.01)).min(1.0) * (1.0 - end * end * (3.0 - 2.0 * end))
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
    pad: u32,
    start: [i32; 2],
    squares: [u32; 2],
    rooms: [u32; 4],
    soft: [f32; 4],
    /// The way to the sun, and how much of the shade beside the blades there is.
    sun: [f32; 4],
}

impl GpuField {
    fn new(field: &GrassField, eye: Vec3, reach: f32, full: f32, soft: [f32; 4], sun_direction: [f32; 3]) -> Self {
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
            tip: [r, g, b, 1.0],
            own: field.own,
            earths: field.known().len() as u32,
            pad: 0,
            start,
            squares,
            rooms: field.rooms(reach),
            soft,
            sun: [-sun_direction[0], -sun_direction[1], -sun_direction[2], crate::trial::GRASS_SHADE.get()],
        }
    }
}

/// What draws grass. There is a second one for wet grass.
struct Brushes {
    /// Of the blades and of the ground under them.
    layouts: [Vec<wgpu::BindGroupLayout>; 2],
    /// By detail.
    draw: [wgpu::RenderPipeline; 3],
    cover: [wgpu::RenderPipeline; 2],
}

/// Made with the first grass, so a world without any pays nothing.
struct Kit {
    /// By pass and group.
    layouts: [Vec<wgpu::BindGroupLayout>; 4],
    pick: wgpu::ComputePipeline,
    earths: wgpu::ComputePipeline,
    dry: Brushes,
    corners: wgpu::Buffer,
    /// Arguments of draws of nothing, copied before the bundles are counted.
    nothing: wgpu::Buffer,
}

/// A field in a view.
struct Patch {
    /// Of the view.
    made_for: u64,
    /// The samples that were uploaded, held so that no other ones can get their address.
    samples: Arc<[u32]>,
    under: Arc<[u8]>,
    /// The samples, and behind them what is under them.
    land: wgpu::Buffer,
    earths: Arc<[Earth]>,
    list: wgpu::Buffer,
    /// [`GrassField::rooms`] of its bundles.
    rooms: [u32; 4],
    look: wgpu::BindGroup,
    uniform: Input,
    /// Arguments of the three draws.
    draws: wgpu::Buffer,
    bundles: wgpu::Buffer,
    /// The colours of `earths`.
    colors: wgpu::Buffer,
    pick: wgpu::BindGroup,
    /// Of the blades and of the ground under them.
    dry: [wgpu::BindGroup; 2],
    /// The same for wet grass, for the generation of the scene, which has the map of what is under a roof.
    wet: Option<(u64, [wgpu::BindGroup; 2])>,
}

impl Patch {
    fn groups(&self, wet: bool) -> &[wgpu::BindGroup; 2] {
        self.wet.as_ref().filter(|_| wet).map_or(&self.dry, |(_, groups)| groups)
    }
}

#[derive(Default)]
pub struct Grass {
    kit: Late<Kit>,
    wet: Late<Brushes>,
    /// The materials and their pictures, for the generations of the scene and of the maps.
    materials: Option<([u64; 2], [wgpu::BindGroup; 2])>,
    /// By view, and then by field. A field that is out of reach has none.
    views: Vec<Vec<Option<Patch>>>,
    /// Whether the log has it that a field asks for too much.
    told: bool,
}

fn module_of(gpu: &Gpu, pass: &PassDesc) -> wgpu::ShaderModule {
    let source = wgpu::ShaderSource::Wgsl(pass.source().into());
    gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("grass"), source })
}

impl Brushes {
    fn wet(gpu: &Gpu) -> Self {
        Self::new(gpu, &module_of(gpu, &PASSES[WET_DRAW]), [WET_DRAW, WET_COVER])
    }

    fn new(gpu: &Gpu, module: &wgpu::ShaderModule, passes: [usize; 2]) -> Self {
        let [blades, below] = passes.map(|at| &PASSES[at]);
        let layouts = [blades, below].map(|pass| pass.bind_group_layouts(&gpu.device));
        let [for_blades, for_below] = [(blades, &layouts[0]), (below, &layouts[1])].map(|(pass, own)| pass.pipeline_layout(&gpu.device, own));
        let draw = |at: usize| {
            let detail = at as f64;
            let constants = &[("DETAIL", detail)];
            let options = || wgpu::PipelineCompilationOptions { constants, ..Default::default() };
            let targets = [GB_COLOR_FORMAT, GB_NORMAL_FORMAT, GB_PARAMS_FORMAT, HDR_FORMAT, MOTION_FORMAT];
            gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(blades.entry),
                layout: Some(&for_blades),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(blades.entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(blades.also[0]),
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
            let options = || wgpu::PipelineCompilationOptions { constants, ..Default::default() };
            let (colour, params) = match part {
                0.0 => (wgpu::ColorWrites::COLOR, wgpu::ColorWrites::empty()),
                _ => (wgpu::ColorWrites::ALPHA, wgpu::ColorWrites::ALL),
            };
            let blend = (part == 0.0).then_some(wgpu::BlendState::ALPHA_BLENDING);
            let colour = wgpu::ColorTargetState { format: GB_COLOR_FORMAT, blend, write_mask: colour };
            let params = wgpu::ColorTargetState { format: GB_PARAMS_FORMAT, blend: None, write_mask: params };
            gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(below.entry),
                layout: Some(&for_below),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(below.entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(below.also[0]),
                    compilation_options: options(),
                    targets: &[Some(colour), Some(params)],
                }),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let (draw, cover) = join(|| array_at_once(draw), || array_at_once(cover));
        Self { layouts, draw, cover }
    }

    /// The groups of a field, of its blades and of the ground under them.
    fn groups(&self, ctx: &FrameContext<'_>, patch: [&wgpu::Buffer; 3], given: &Input, map: Option<&wgpu::TextureView>) -> [wgpu::BindGroup; 2] {
        let [land, bundles, colors] = patch.map(|buffer| buffer.as_entire_binding());
        let shared = [(0, ctx.targets.uniform.as_entire_binding()), (1, given.binding()), (2, land), (7, colors)];
        let depth = wgpu::BindingResource::TextureView(&ctx.targets.depth.view);
        let mut own = [(5, bundles), (6, depth)].into_iter();
        [0, 1].map(|at| {
            let map = map.map(|view| (10, wgpu::BindingResource::TextureView(view)));
            let entries: Vec<_> = shared.iter().cloned().chain(own.next()).chain(map).collect();
            bind(ctx.gpu, PASSES[[DRAW, COVER][at]].entry, &self.layouts[at][0], &entries)
        })
    }
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts = [PICK, DRAW, COVER, EARTHS].map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let module = module_of(gpu, &PASSES[PICK]);
        let compute = |at: usize| {
            gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(PASSES[at].entry),
                layout: Some(&PASSES[at].pipeline_layout(&gpu.device, &layouts[at])),
                module: &module,
                entry_point: Some(PASSES[at].entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let computes = || array_at_once(|at| compute([PICK, EARTHS][at]));
        let ([pick, earths], dry) = join(computes, || Brushes::new(gpu, &module, [DRAW, COVER]));
        let (corners, parts) = corners();
        let args = parts.map(|part| [part.len() as u32, 0, part.start as u32, 0, 0]);
        let nothing = storage_buffer(gpu, "no grass", size_of_val(&args) as u64);
        gpu.queue.write_buffer(&nothing, 0, bytemuck::cast_slice(&args));
        let indices = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("corners of grass"),
            size: size_of_val(&corners[..]) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&indices, 0, bytemuck::cast_slice(&corners));
        Self { layouts, pick, earths, dry, corners: indices, nothing }
    }

    fn patch(&self, ctx: &FrameContext<'_>, field: &GrassField, reach: f32) -> Patch {
        use wgpu::BufferUsages as U;
        let gpu = ctx.gpu;
        let known = field.known();
        let buffer = storage_buffer(gpu, "land with grass", field.samples.len() as u64 * 4 + field.under.len().next_multiple_of(4) as u64);
        write_land(gpu, &buffer, field);
        let list = storage_buffer(gpu, "what grass stands on", (known.len().max(1) * size_of::<Earth>()) as u64);
        gpu.queue.write_buffer(&list, 0, bytemuck::cast_slice(known));
        let colors = storage_buffer(gpu, "colours under grass", known.len().max(1) as u64 * 16);
        let uniform = Input::of::<GpuField>(gpu);
        let draws = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grass draws"),
            size: DRAW_SIZE * 3,
            usage: U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC,
            mapped_at_creation: false,
        });
        let rooms = field.rooms(reach);
        let bundles = storage_buffer(gpu, "bundles of grass", u64::from(rooms[3]).max(1) * 8);
        let view = ctx.targets.uniform.as_entire_binding();
        let (given, land) = (uniform.binding(), buffer.as_entire_binding());
        let pick = [
            (0, view),
            (1, given.clone()),
            (2, land),
            (3, draws.as_entire_binding()),
            (4, bundles.as_entire_binding()),
        ];
        let look = [(1, given), (8, list.as_entire_binding()), (9, colors.as_entire_binding())];
        let group = |at: usize, entries: &[_]| bind(gpu, PASSES[at].entry, &self.layouts[at][0], entries);
        Patch {
            made_for: ctx.targets.generation(),
            samples: field.samples.clone(),
            under: field.under.clone(),
            land: buffer.clone(),
            earths: field.earths.clone(),
            list: list.clone(),
            rooms,
            look: group(EARTHS, &look),
            pick: group(PICK, &pick),
            dry: self.dry.groups(ctx, [&buffer, &bundles, &colors], &uniform, None),
            wet: None,
            uniform,
            draws,
            bundles,
            colors,
        }
    }
}

/// The corners of the triangles of a bundle, and which of them belong to each detail. A blade is a strip, so most of its corners
/// are in three triangles, and with these each is worked out once.
fn corners() -> (Vec<u16>, [std::ops::Range<usize>; 3]) {
    let mut corners = vec![];
    let parts = BENDS.map(|bends| {
        let from = corners.len();
        let triangles = bends * 2 + 1;
        for blade in 0..BUNDLE {
            let first = blade * (triangles + 2);
            corners.extend((0..triangles).flat_map(|at| [0, 1, 2].map(|corner| (first + at + corner) as u16)));
        }
        from..corners.len()
    });
    (corners, parts)
}

/// The samples of a field, and behind them what is under them.
fn write_land(gpu: &Gpu, land: &wgpu::Buffer, field: &GrassField) {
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
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, always: bool) {
        let grows = world.grass.iter().any(|field| field.grows());
        self.kit.prepare(always || grows, || Kit::new(gpu));
        self.wet.prepare(grows && world.weather.as_ref().is_some_and(Weather3D::gets_wet), || Brushes::wet(gpu));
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
        let fields: Vec<_> = ctx.world.grass.iter().filter(|field| field.grows() && !ctx.targets.capture).collect();
        patches.resize_with(fields.len(), || None);
        let amount = ctx.view.settings.grass.clamp(0.05, 1.0);
        // A large meadow is made of many fields, and each is a picture of its own to go over. What is out of reach has no blade
        // and no shade in the picture. It keeps its buffers for some metres more, so that nobody who walks to and fro makes
        // them again and again.
        let mut near = vec![];
        for (at, field) in fields.iter().enumerate() {
            let reach = field.reach.min(MOST_REACH) * amount;
            let past = field.away(ctx.view.camera.position) - reach - 8.0 * field.blade_height;
            if past < 0.0 {
                near.push((at, *field));
            } else if past > 0.25 * reach {
                patches[at] = None;
            }
        }
        if near.is_empty() {
            return;
        }
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        // They start to be made with the first drop, and by then nothing is wet yet.
        let weather = ctx.world.weather.as_ref().filter(|weather| weather.gets_wet());
        let wet = weather.and_then(|_| self.wet.get(ctx.gpu, Brushes::wet)).filter(|_| weather.is_some_and(Weather3D::is_wet));
        let wet = wet.and_then(|brushes| Some((&*brushes, ctx.scene.cover.view()?)));
        for (at, field) in near.iter().copied() {
            let (reach, wanted) = (field.reach.min(MOST_REACH) * amount, field.full * amount);
            let fits = |p: &Patch| {
                let lengths = |samples: &[u32], under: &[u8], earths: &[Earth]| [samples.len(), under.len(), earths.len()];
                p.made_for == ctx.targets.generation()
                    && p.rooms == field.rooms(reach)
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
                other => other.insert(kit.patch(ctx, field, reach)),
            };
            let full = field.fitting(&ctx.view.camera, ctx.view.extent, reach, wanted);
            if full < wanted && !self.told {
                self.told = true;
                log_warning!(
                    "A field of grass asks for more blades than there is room for, so it is thinner: all {} blades of a square metre are there up to {full:.0} m and not up to {wanted:.0}. Fewer or wider `blades`, or a shorter `reach`, leave it as it is written.",
                    field.blades
                );
            }
            let given = GpuField::new(field, ctx.view.camera.position, reach, full, field.soft(&fields), ctx.world.environment.sun_direction);
            patch.uniform.write(0, bytemuck::bytes_of(&given));
            ctx.encoder.copy_buffer_to_buffer(&kit.nothing, 0, &patch.draws, 0, kit.nothing.size());
            if let Some((brushes, map)) = wet {
                let made_for = ctx.scene.generation();
                if patch.wet.as_ref().is_none_or(|(old, _)| *old != made_for) {
                    let groups = brushes.groups(ctx, [&patch.land, &patch.bundles, &patch.colors], &patch.uniform, Some(map));
                    patch.wet = Some((made_for, groups));
                }
            }
        }
        let drawn: Vec<_> = near.iter().filter_map(|(at, field)| Some((patches[*at].as_ref()?, *field))).collect();
        let pass = ctx.encoder.compute("grass in view");
        if drawn.iter().any(|(_, field)| !field.known().is_empty()) {
            // Every frame, because a picture may have come and a colour may be another one, and it is next to nothing.
            let scene = &*ctx.scene;
            let made_for = [scene.generation(), scene.material_maps.generation()];
            if self.materials.as_ref().is_none_or(|(old, _)| *old != made_for) {
                let layouts = &kit.layouts[EARTHS];
                let materials = bind(ctx.gpu, PASSES[EARTHS].entry, &layouts[2], &[(0, scene.materials.as_entire_binding())]);
                self.materials = Some((made_for, [materials, scene.material_maps.bind_group(ctx.gpu, &layouts[3])]));
            }
            pass.set_pipeline(&kit.earths);
            if let Some((_, [materials, maps])) = &self.materials {
                pass.set_bind_group(2, materials, &[]);
                pass.set_bind_group(3, maps, &[]);
            }
            for (patch, field) in drawn.iter().filter(|(_, field)| !field.known().is_empty()) {
                pass.set_bind_group(0, &patch.look, &[]);
                pass.dispatch_workgroups((field.known().len() as u32).div_ceil(16), 1, 1);
            }
        }
        pass.set_pipeline(&kit.pick);
        for (patch, field) in &drawn {
            let (_, squares) = field.squares(ctx.view.camera.position, field.reach.min(MOST_REACH) * amount);
            let [wide, long] = squares.map(|many| many.div_ceil(8));
            pass.set_bind_group(0, &patch.pick, &[]);
            pass.dispatch_workgroups(wide, long, 1);
        }

        let brushes = wet.map_or(&kit.dry, |(brushes, _)| brushes);
        let t = &*ctx.targets;
        let load = |view| {
            let ops = wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store };
            Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        // Before the blades, which have a depth of their own.
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ground under grass"),
            color_attachments: &[&t.gb_color.view, &t.gb_params.view].map(load),
            ..Default::default()
        });
        let shade = crate::trial::GRASS_SHADE.get() > 0.0;
        for (patch, field) in &drawn {
            let [x, y, width, height] = field.on_screen(&ctx.view.camera, t.size, shade);
            if width == 0 || height == 0 {
                continue;
            }
            pass.set_scissor_rect(x, y, width, height);
            pass.set_bind_group(0, &patch.groups(wet.is_some())[1], &[]);
            for part in &brushes.cover {
                pass.set_pipeline(part);
                pass.draw(0..3, 0..1);
            }
        }
        drop(pass);
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grass"),
            color_attachments: &[&t.gb_color.view, &t.gb_normal.view, &t.gb_params.view, &t.hdr.view, &t.motion.view].map(load),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_index_buffer(kit.corners.slice(..), wgpu::IndexFormat::Uint16);
        for (patch, _) in &drawn {
            pass.set_bind_group(0, &patch.groups(wet.is_some())[0], &[]);
            for (detail, pipeline) in (0u64..).zip(&brushes.draw) {
                pass.set_pipeline(pipeline);
                pass.draw_indexed_indirect(&patch.draws, detail * DRAW_SIZE);
            }
        }
    }
}
