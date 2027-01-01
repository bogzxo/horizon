//! Strands of hair in place of the hair cards of a figure.
//!
//! The strands come from a [`Groom`] and follow the bones of the figure as they are in this frame. They go straight into the G-buffer
//! behind the grass, so the sun, lamps, light probes, fog, motion vectors and TAA treat them like every other surface. The lighting
//! has a shader of its own for their pixels, see `lit_hair` in lighting.wgsl, which is only made and only runs with hair in view.
//!
//! The cards of the figure stay in the scene. A view with strands doesn't draw them, see `is_strands` in wind.wgsl, but they still
//! throw the shadow of the hair, and from [`reach`] on they are drawn again.
//!
//! Somebody can change the hair by moving its guides, see [`HairStyle`]. The strands go along with them in a pass that runs once for
//! each change, so in a game hair with a style costs as much as hair without.
//!
//! How many strands there are goes by the height of the hair on the screen, so a view from afar costs next to nothing.

#[cfg(not(target_arch = "wasm32"))]
mod brush;
#[cfg(not(target_arch = "wasm32"))]
mod field;
mod groom;
#[cfg(not(target_arch = "wasm32"))]
mod shade;
mod style;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};
use horizon_nanite::gpu::{GpuInstance, GpuView, INSTANCE_VISIBLE};
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages};

#[cfg(not(target_arch = "wasm32"))]
pub use brush::{Brush, Brushes, GuideMap, Picked, Stroke};
#[cfg(not(target_arch = "wasm32"))]
pub use field::HeadField;
pub use groom::{Follows, Groom, GroomError, Hair, HairPart, HairRegion, MOST_PAIRS};
#[cfg(not(target_arch = "wasm32"))]
pub use shade::Shading;
pub use style::{DENSE, GuideMark, HairRing, HairShade, HairStyle, LONGEST, MOST_PARTING_POINTS, MOST_PARTINGS, MOST_RINGS, Parting};
use style::Extent;

use crate::api::{Camera, Projection3D, RenderWorld3D, Settings3D, View3D};
use crate::at_once::join;
use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::late::{First, Late};
use crate::pass::*;
use crate::resources::*;
use crate::shaders::{COMMON, GEOMETRY, GUSTS, RESOLVE, TYPES, WIND};
use crate::sky::bind;

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;
const SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, include_str!("hair.wgsl")];
const GROUP: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, VF), uniform::<GpuHair>(1, VF), storage(2, V), storage(4, V)];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_hair",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, C), uniform::<GpuHair>(1, C), storage(2, C), storage_mut(3, C)], &[storage(0, C)]],
    },
    PassDesc { entry: "vs_hair", also: &["fs_hair", "fs_hair_pick"], kind: PassKind::Draw, max_storage: 2, shader: SHADER, groups: &[GROUP] },
    PassDesc {
        entry: "cs_follow",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 5,
        shader: &[COMMON, include_str!("follow.wgsl")],
        groups: &[&[uniform::<GpuFollow>(0, C), storage(1, C), storage(2, C), storage(3, C), storage_mut(4, C), storage(5, C)]],
    },
];
const POSE: usize = 0;
const DRAW: usize = 1;
const FOLLOW: usize = 2;

/// Strands for each pixel of height that the hair has on the screen.
const STRANDS_A_PIXEL: f32 = 33.0;
/// A Hair editing view holds the complete groom at this distance, in meters.
const HAIR_EDIT_DISTANCE: f32 = 1.8;
/// The points of a strand by the height of the hair in pixels. In between they go by the logarithm of the height.
const POINTS: [(f32, f32); 5] = [(13.0, 3.0), (40.0, 4.0), (130.0, 6.0), (900.0, 16.0), (2000.0, 24.0)];
/// The height of hair in meters, and in how few pixels of height it is cards again. At 1080 lines that is at about 30 m.
const TALL: f32 = 0.5;
const FEWEST_PIXELS: f32 = 13.0;
/// The share of the reach from which on cards and strands are both drawn, so that no frame has neither.
const BOTH: f32 = 0.93;
/// The share of the strands at the end of a selection that get thinner.
const FADES: f32 = 0.05;
/// Words of a point in `posed_hair`.
const POSED_WORDS: u64 = 6;
/// Points on a strand at most, `MOST_STEPS` in hair.wgsl.
const MOST_STEPS: u32 = 32;
/// Meters that waves and frizz go to the side at most.
const WIDEST_WAVE: f32 = 0.02;
const WIDEST_FRIZZ: f32 = 0.006;
/// Room for so many points is made at least.
const FEWEST_POINTS: u32 = 4096;
/// Frames for which a groom that nobody draws stays on the card.
const PATIENCE: u32 = 300;

/// `GpuHair` in hair.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuHair {
    low: [f32; 3],
    points: u32,
    size: [f32; 3],
    steps: u32,
    root: [f32; 3],
    width: f32,
    tip: [f32; 3],
    roughness: f32,
    instance: u32,
    strands: u32,
    fade_from: f32,
    pixel: f32,
    changes: u32,
    tip_width: f32,
    clumping: f32,
    frizz: f32,
    bones: [u32; MOST_PAIRS],
    wave: f32,
    wave_length: f32,
    strand_words: u32,
    guide_words: u32,
    regions: [[f32; 4]; 5],
}

/// `GpuFollow` in follow.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuFollow {
    low: [f32; 3],
    points: u32,
    size: [f32; 3],
    strand_words: u32,
    new_low: [f32; 3],
    guide_words: u32,
    new_size: [f32; 3],
    guides: u32,
    is_shaded: u32,
    unused: [u32; 3],
}

/// The number that code has set, within what makes sense, or `usual` for one that is none.
fn within(value: f32, from: f32, to: f32, usual: f32) -> f32 {
    if value.is_nan() { usual } else { value.clamp(from, to) }
}

/// How many strands are drawn, with how many points each, and how much thicker than all of them would be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub strands: u32,
    pub steps: u32,
    pub thicker: f32,
}

/// What is drawn of `all` strands when the hair is `pixels` high on the screen.
pub fn selection(all: u32, pixels: f32) -> Selection {
    let strands = ((pixels * STRANDS_A_PIXEL) as u32).clamp(1, all.max(1));
    let after = POINTS.iter().position(|(height, _)| *height > pixels).unwrap_or(POINTS.len());
    let steps = match after {
        0 => POINTS[0].1,
        at if at == POINTS.len() => POINTS[at - 1].1,
        at => {
            let ((low, few), (high, many)) = (POINTS[at - 1], POINTS[at]);
            few + (many - few) * (pixels / low).ln() / (high / low).ln()
        }
    };
    // Those that fade at the end have half of their width on average.
    let whole = strands as f32 * if strands < all { 1.0 - FADES * 0.5 } else { 1.0 };
    Selection { strands, steps: steps.round() as u32, thicker: all.max(1) as f32 / whole }
}

fn view_selection(all: u32, pixels: f32, can_pick: bool, distance: f32) -> Selection {
    let mut selected = selection(all, pixels);
    if can_pick && distance <= HAIR_EDIT_DISTANCE {
        (selected.strands, selected.thicker) = (all, 1.0);
    }
    selected
}

/// The height of a pixel in meters, for each meter of depth with a perspective.
fn pixel_size(camera: &Camera, lines: u32) -> f32 {
    let height = match camera.projection {
        Projection3D::Perspective { fov } => 2.0 * (fov.to_radians() * 0.5).tan(),
        Projection3D::Orthographic { height } => height,
    };
    height / lines.max(1) as f32
}

/// Meters up to which a view draws strands.
fn reach(camera: &Camera, lines: u32) -> f32 {
    let pixels = TALL / pixel_size(camera, lines);
    match camera.projection {
        Projection3D::Perspective { .. } => pixels / FEWEST_PIXELS,
        // The hair has the same size everywhere.
        Projection3D::Orthographic { .. } => if pixels >= FEWEST_PIXELS { 1.0e6 } else { 0.0 },
    }
}

fn place_of(instance: &GpuInstance) -> Vec3 {
    Vec3::from(instance.world.map(|row| row[3]))
}
fn moved_by(instance: &GpuInstance, p: Vec3) -> Vec3 {
    Vec3::from(instance.world.map(|row| Vec3::from_slice(&row).dot(p) + row[3]))
}

/// A figure with hair in view.
struct Seen {
    given: GpuHair,
    /// The pixels it lies on: left, top, width and height.
    on_screen: [u32; 4],
}

/// What a view sees of the hair of a figure, or `None` if that is nothing.
fn seen(world: &RenderWorld3D, hair: &Hair, extent: Extent, view: &View3D, size: [u32; 2], reach: f32, changes: bool) -> Option<Seen> {
    let camera = &view.camera;
    let figure = world.instances.get(hair.instance as usize)?;
    if figure.flags & INSTANCE_VISIBLE == 0 || figure.pose == 0 || (place_of(figure) - camera.position).length() >= reach {
        return None;
    }
    let groom = &*hair.groom;
    let bone = |at: u8| hair.bones.get(usize::from(at)).copied().unwrap_or(0);
    // Around the middle of the hair, as the bone of most of it has it. What hangs from the others can be further away.
    let head = world.instances.get((figure.pose + 1 + bone(groom.pairs.first()?[0])) as usize)?;
    let middle = moved_by(figure, moved_by(head, (extent.low + extent.high) * 0.5)) - camera.position;
    let length = within(hair.length, 0.1, 1.5, 1.0);
    let mut regions = hair.regions.map(|part| {
        let own = within(part.length, 0.1, 1.5, 1.0);
        // Hair that is tied back can end before the knot, and not after it.
        [within(part.density, 0.0, 2.0, 1.0), (length * own).clamp(0.1, 1.5), own.min(1.0), 0.0]
    });
    regions[0][3] = within(hair.root_darkness, 0.0, 1.0, 0.35);
    regions[1][3] = within(hair.variation, 0.0, 1.0, 0.3);
    let wave_length = within(hair.wave_length, 0.02, 1.0, 0.08);
    let widest = (wave_length * 0.22).min(WIDEST_WAVE);
    regions[2][3] = widest;
    regions[3][3] = WIDEST_FRIZZ;
    let longest = extent.longest * regions.iter().fold(1.0, |longest: f32, [_, loose, ..]| longest.max(*loose));
    let radius = (extent.high - extent.low).length() * 0.65 * longest * figure.max_scale;
    if crate::view::planes(camera, size).iter().any(|[x, y, z, w]| Vec3::new(*x, *y, *z).dot(middle) + w < -radius) {
        return None;
    }
    let turned = Mat3::from_quat(camera.rotation).transpose() * middle;
    let pixel = pixel_size(camera, size[1]);
    let near = match camera.projection {
        Projection3D::Perspective { .. } => (-turned.z - radius).max(0.0) * pixel,
        Projection3D::Orthographic { .. } => pixel,
    };
    let on_screen = if near <= 1.0e-6 {
        [0, 0, size[0], size[1]]
    } else {
        // The ends of a ball as if it stood at its nearest point, which is never too little. A pixel more each way.
        let far = match camera.projection {
            Projection3D::Perspective { .. } => (-turned.z + radius) * pixel,
            Projection3D::Orthographic { .. } => pixel,
        };
        let range = |at: f32, long: u32| {
            let (low, high) = (at - radius, at + radius);
            let ends = [low / near, low / far, high / near, high / far].map(|end| end + long as f32 * 0.5);
            let low = ends.into_iter().fold(f32::MAX, f32::min) - 2.0;
            let high = ends.into_iter().fold(f32::MIN, f32::max) + 2.0;
            let [low, high] = [low, high].map(|end| end.clamp(0.0, long as f32) as u32);
            (low, high - low)
        };
        let ((x, width), (y, height)) = (range(turned.x, size[0]), range(-turned.y, size[1]));
        [x, y, width, height]
    };
    if on_screen[2] == 0 || on_screen[3] == 0 {
        return None;
    }
    let density = within(hair.density, 0.0, 2.0, 1.0);
    let all = (groom.strands() as f32 * density.min(1.0)) as u32;
    if all == 0 {
        return None;
    }
    let away = match camera.projection {
        Projection3D::Perspective { .. } => middle.length().max(0.1) * pixel,
        Projection3D::Orthographic { .. } => pixel,
    };
    // As high as in the file, so that no strands come and go while somebody combs.
    let tall = (groom.high.y - groom.low.y) * figure.max_scale;
    let picked = view_selection(all, tall / away * crate::trial::HAIR_AMOUNT.get(), view.pick_strands, middle.length());
    let width = |of: f32, usual: f32| within(of, 0.0, 0.002, usual) * density.max(1.0) * picked.thicker * figure.max_scale * crate::trial::HAIR_WIDTH.get();
    let (wave, frizz) = (within(hair.wave, 0.0, 1.0, 0.0), within(hair.frizz, 0.0, 1.0, 0.0));
    // Waves need more points than hair that is straight.
    let steps = if wave > 0.0 || frizz > 0.0 || extent.is_curled { (picked.steps * 2).min(MOST_STEPS) } else { picked.steps };
    let strand_words = groom.strands() * groom.points * 3;
    let given = GpuHair {
        low: extent.low.into(),
        points: groom.points,
        size: (extent.high - extent.low).into(),
        steps,
        root: hair.root,
        width: width(hair.thickness, 0.000_12),
        tip: hair.tip,
        roughness: 0.65 - 0.45 * within(hair.gloss, 0.0, 1.0, 0.5),
        instance: hair.instance,
        strands: picked.strands,
        fade_from: if picked.strands < all { picked.strands as f32 * (1.0 - FADES) } else { picked.strands as f32 },
        pixel,
        changes: changes.into(),
        tip_width: width(hair.tip_thickness, 0.000_05),
        clumping: within(hair.clumping, 0.0, 1.0, 0.0),
        frizz: frizz * WIDEST_FRIZZ,
        wave: wave * widest,
        wave_length,
        strand_words,
        guide_words: strand_words + groom.strands() * 4,
        regions,
        bones: std::array::from_fn(|at| groom.pairs.get(at).map_or(0, |[a, b]| bone(*a) | bone(*b) << 16)),
    };
    Some(Seen { given, on_screen })
}

struct Kit {
    module: horizon_gpu::ShaderModule,
    layouts: [Vec<horizon_gpu::BindGroupLayout>; 2],
    pose: horizon_gpu::ComputePipeline,
    draw: horizon_gpu::RenderPipeline,
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts = [POSE, DRAW].map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let module = gpu.device.create_shader_module(PASSES[POSE].module());
        let store = horizon_graphics::pipeline_store::of(&gpu.device);
        let cache = || store.cache();
        let pose = || {
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(PASSES[POSE].entry),
                layout: Some(&PASSES[POSE].pipeline_layout(&gpu.device, &layouts[POSE])),
                module: &module,
                entry_point: Some(PASSES[POSE].entry),
                compilation_options: Default::default(),
                cache: cache(),
            })
        };
        let targets = [GB_COLOR_FORMAT, GB_NORMAL_FORMAT, GB_PARAMS_FORMAT, HDR_FORMAT, MOTION_FORMAT];
        let draw = || {
            gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(PASSES[DRAW].entry),
                layout: Some(&PASSES[DRAW].pipeline_layout(&gpu.device, &layouts[DRAW])),
                vertex: horizon_gpu::VertexState {
                    module: &module,
                    entry_point: Some(PASSES[DRAW].entry),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: horizon_gpu::PrimitiveState { topology: horizon_gpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(horizon_gpu::FragmentState {
                    module: &module,
                    entry_point: Some(PASSES[DRAW].also[0]),
                    compilation_options: Default::default(),
                    targets: &targets.map(|format| Some(format.into())),
                }),
                multiview_mask: None,
                cache: cache(),
            })
        };
        let (pose, draw) = join(pose, draw);
        Self { module, layouts, pose, draw }
    }
}

fn strand_pick_pipeline(gpu: &Gpu, layout: horizon_gpu::BindGroupLayout, module: horizon_gpu::ShaderModule) -> horizon_gpu::RenderPipeline {
    let pass = &PASSES[DRAW];
    let depth = horizon_gpu::DepthStencilState {
        depth_write_enabled: Some(false),
        depth_compare: Some(horizon_gpu::CompareFunction::Equal),
        ..crate::raster::hardware::depth_state()
    };
    gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some("pick a drawn strand"),
        layout: Some(&pass.pipeline_layout(&gpu.device, &[layout])),
        vertex: horizon_gpu::VertexState {
            module: &module,
            entry_point: Some(pass.entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: horizon_gpu::PrimitiveState { topology: horizon_gpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: Some(depth),
        multisample: Default::default(),
        fragment: Some(horizon_gpu::FragmentState {
            module: &module,
            entry_point: Some(pass.also[1]),
            compilation_options: Default::default(),
            targets: &[Some(horizon_gpu::TextureFormat::Rg32Uint.into())],
        }),
        multiview_mask: None,
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

/// What moves strands along with their guides. It is only made for hair with a style.
struct FollowKit {
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    follow: horizon_gpu::ComputePipeline,
}

impl FollowKit {
    fn new(gpu: &Gpu) -> Self {
        let pass = &PASSES[FOLLOW];
        let layouts = pass.bind_group_layouts(&gpu.device);
        let follow = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            module: &gpu.device.create_shader_module(pass.module()),
            entry_point: Some(pass.entry),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layouts, follow }
    }
}

/// What of a groom only the pass needs that moves its strands.
struct Follower {
    given: horizon_gpu::Buffer,
    follows: horizon_gpu::Buffer,
    turns: horizon_gpu::Buffer,
    /// A word for each point: its normal and the light that arrives there.
    shades: horizon_gpu::Buffer,
    /// What is in `shades`.
    shade: Option<Arc<HairShade>>,
    group: horizon_gpu::BindGroup,
    /// The last frame in which something changed.
    used: u32,
}

/// Three words for each strand: its guides, the shares of the last two, and where along them it begins and ends.
fn follow_words(groom: &Groom) -> impl Iterator<Item = u32> + '_ {
    groom.follows.iter().flat_map(|Follows { guides: [a, b, c], shares: [second, third], from, to }| {
        [u32::from(*a) | u32::from(*b) << 16, u32::from(*c) | u32::from(*second) << 16 | u32::from(*third) << 24, u32::from_le_bytes([*from, *to, 0, 0])]
    })
}
/// Three words for each guide: the share of its length, its maps, and the variation of its cut ends.
fn mark_words(style: &HairStyle) -> impl Iterator<Item = u32> + '_ {
    style.marks.iter().flat_map(|mark| [
        mark.length.to_bits(),
        u32::from_le_bytes([mark.density, mark.clump, mark.wave, mark.frizz]),
        u32::from(mark.uneven_ends),
    ])
}

impl Follower {
    fn new(gpu: &Gpu, kit: &FollowKit, groom: &Groom, words: &[u32], points: &horizon_gpu::Buffer) -> Self {
        let in_file = storage_buffer(gpu, "groom as in its file", size_of_val(words) as u64);
        gpu.queue.write_buffer(&in_file, 0, bytemuck::cast_slice(words));
        let own: Vec<u32> = follow_words(groom).collect();
        let follows = storage_buffer(gpu, "hair: guides of strands", size_of_val(&own[..]) as u64 + u64::from(groom.guides()) * 12);
        gpu.queue.write_buffer(&follows, 0, bytemuck::cast_slice(&own));
        let turns = storage_buffer(gpu, "hair: turns of guides", groom.guide_places.len() as u64 * 32);
        let given = buffer(gpu, "hair that follows", size_of::<GpuFollow>() as u64, horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST);
        let shades = storage_buffer(gpu, "hair: normals after a change", groom.places.len() as u64 * 4);
        let all = [&given, &in_file, &follows, &turns, points, &shades];
        let all: Vec<_> = all.iter().enumerate().map(|(at, buffer)| (at as u32, buffer.as_entire_binding())).collect();
        let group = bind(gpu, "strands that follow", &kit.layouts[0], &all);
        Self { given, follows, turns, shades, shade: None, group, used: 0 }
    }

    /// Hands over where the guides are now. They are also written into `points`, where clumps are drawn to them.
    fn write(&mut self, gpu: &Gpu, groom: &Groom, style: &HairStyle, extent: Extent, points: &horizon_gpu::Buffer) {
        let strand_words = groom.strands() * groom.points * 3;
        let size = extent.high - extent.low;
        let given = GpuFollow {
            low: groom.low.into(),
            points: groom.points,
            size: (groom.high - groom.low).into(),
            strand_words,
            new_low: extent.low.into(),
            guide_words: strand_words + groom.strands() * 4,
            // A box may be flat.
            new_size: size.max(Vec3::splat(1.0e-6)).into(),
            guides: groom.guides(),
            is_shaded: style.shade.is_some().into(),
            unused: [0; 3],
        };
        gpu.queue.write_buffer(&self.given, 0, bytemuck::bytes_of(&given));
        let marks: Vec<u32> = mark_words(style).collect();
        gpu.queue.write_buffer(&self.follows, u64::from(groom.strands()) * 12, bytemuck::cast_slice(&marks));
        let turns: Vec<[f32; 8]> = style.turns(groom).iter().map(|turn| {
            let ([x, y, z, w], [a, b, c]) = (turn.rotation.to_array(), turn.shift.to_array());
            [x, y, z, w, a, b, c, 0.0]
        }).collect();
        gpu.queue.write_buffer(&self.turns, 0, bytemuck::cast_slice(&turns));
        // It stays the same while somebody combs.
        if let Some(shade) = style.shade.as_ref().filter(|shade| self.shade.as_ref().is_none_or(|known| !Arc::ptr_eq(known, shade))) {
            let words: Vec<u32> = shade.normals.iter().zip(&shade.openness).map(|([u, v], open)| u32::from_le_bytes([*u, *v, *open, 0])).collect();
            gpu.queue.write_buffer(&self.shades, 0, bytemuck::cast_slice(&words));
            self.shade = Some(shade.clone());
        }
        let in_box = |place: &Vec3| ((*place - extent.low) / Vec3::from(given.new_size)).clamp(Vec3::ZERO, Vec3::ONE) * 65535.0;
        let guides: Vec<u32> = style.places.iter().flat_map(|place| {
            let [x, y, z] = in_box(place).round().to_array().map(|value| value as u32);
            [x | y << 16, z]
        }).collect();
        gpu.queue.write_buffer(points, u64::from(given.guide_words) * 4, bytemuck::cast_slice(&guides));
    }
}

/// A groom on the card, with a style or as in its file.
struct Uploaded {
    /// Tells it from all others that there were.
    number: u64,
    groom: Arc<Groom>,
    style: Option<Arc<HairStyle>>,
    points: horizon_gpu::Buffer,
    /// It is given back some time after the last change, because the strands don't need it to be drawn.
    follower: Option<Follower>,
    /// The last frame that drew it.
    used: u32,
}

fn is_same(a: Option<&Arc<HairStyle>>, b: Option<&Arc<HairStyle>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl Hair {
    /// The style, if it was made for the groom.
    fn own_style(&self) -> Option<&Arc<HairStyle>> {
        self.style.as_ref().filter(|style| style.fits(&self.groom))
    }
}

/// The hair of one figure in one view.
struct Figure {
    /// The generations of the scene and of the view, and the number of the groom.
    made_for: [u64; 3],
    /// Points there is room for.
    room: u32,
    uniform: Input,
    pose: [horizon_gpu::BindGroup; 2],
    draw: horizon_gpu::BindGroup,
}

impl Figure {
    fn new(ctx: &FrameContext<'_>, kit: &Kit, groom: &Uploaded, room: u32) -> Self {
        let gpu = ctx.gpu;
        let posed = storage_buffer(gpu, "strands of hair in their pose", u64::from(room) * POSED_WORDS * 4);
        let uniform = Input::of::<GpuHair>(gpu);
        let shared = [(0, ctx.targets.uniform.as_entire_binding()), (1, uniform.binding()), (2, groom.points.as_entire_binding())];
        let with = |number: u32| shared.iter().cloned().chain([(number, posed.as_entire_binding())]).collect::<Vec<_>>();
        let instances = [(0, ctx.scene.instances.as_entire_binding())];
        let pose = [
            bind(gpu, "strands to pose", &kit.layouts[POSE][0], &with(3)),
            bind(gpu, "bones of the hair", &kit.layouts[POSE][1], &instances),
        ];
        let draw = bind(gpu, "strands to draw", &kit.layouts[DRAW][0], &with(4));
        Self { made_for: [ctx.scene.generation(), ctx.targets.generation(), groom.number], room, uniform, pose, draw }
    }
}

#[derive(Default)]
pub struct Strands {
    kit: Late<Kit>,
    pick: Late<horizon_gpu::RenderPipeline>,
    follow: Late<FollowKit>,
    grooms: Vec<Uploaded>,
    /// How many grooms there have been.
    uploads: u64,
    /// What is known of the styles that were drawn, and the last frame that did.
    extents: Vec<(Arc<HairStyle>, Extent, u32)>,
    /// For each view and each hair of the world.
    views: Vec<Vec<Option<Figure>>>,
    /// Which reasons for cards the log has already.
    told: [bool; 2],
}

impl Strands {
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        self.kit.prepare(first.needs(!world.hair.is_empty()), || Kit::new(gpu));
        self.follow.prepare(first.needs(has_style(world)), || FollowKit::new(gpu));
        if let Some(kit) = self.kit.made() {
            self.pick.prepare(world.views.iter().any(|view| view.pick_strands), || {
                strand_pick_pipeline(gpu, kit.layouts[DRAW][0].clone(), kit.module.clone())
            });
        }

    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making() || self.follow.is_making() || self.pick.is_making()
    }

    fn extent(&mut self, hair: &Hair, frame: u32) -> Extent {
        let Some(style) = hair.own_style() else { return Extent::of(&hair.groom, None) };
        if let Some((_, extent, used)) = self.extents.iter_mut().find(|(known, ..)| Arc::ptr_eq(known, style)) {
            *used = frame;
            return *extent;
        }
        let extent = Extent::of(&hair.groom, Some(style));
        self.extents.push((style.clone(), extent, frame));
        extent
    }

    /// The place in `grooms` of the hair in its style. Strands that have to go along with their guides do so in this frame, before
    /// anything draws them.
    fn uploaded(&mut self, ctx: &mut FrameContext<'_>, hair: &Hair, extent: Extent) -> Option<usize> {
        let (gpu, frame, style) = (ctx.gpu, ctx.frame, hair.own_style());
        let of_groom = |kept: &Uploaded| Arc::ptr_eq(&kept.groom, &hair.groom);
        if let Some(at) = self.grooms.iter().position(|kept| of_groom(kept) && is_same(kept.style.as_ref(), style)) {
            self.grooms[at].used = frame;
            return Some(at);
        }
        let kit = if style.is_some() { Some(self.follow.made()?) } else { None };
        // While somebody combs, each frame has a style of its own. It takes the place of the last one, if nothing in this frame draws that.
        let at = self.grooms.iter().position(|kept| of_groom(kept) && kept.style.is_some() && style.is_some() && kept.used != frame);
        let is_new = at.is_none();
        let at = at.unwrap_or(self.grooms.len());
        let words = if is_new || self.grooms[at].follower.is_none() { hair.groom.words() } else { vec![] };
        if is_new {
            let points = storage_buffer(gpu, "groom", size_of_val(&words[..]) as u64);
            if style.is_none() {
                gpu.queue.write_buffer(&points, 0, bytemuck::cast_slice(&words));
            }
            self.uploads += 1;
            self.grooms.push(Uploaded { number: self.uploads, groom: hair.groom.clone(), style: None, points, follower: None, used: frame });
        }
        let kept = &mut self.grooms[at];
        kept.used = frame;
        if let (Some(kit), Some(style)) = (kit, style) {
            let follower = kept.follower.get_or_insert_with(|| Follower::new(gpu, kit, &hair.groom, &words, &kept.points));
            follower.used = frame;
            follower.write(gpu, &hair.groom, style, extent, &kept.points);
            kept.style = Some(style.clone());
            let pass = ctx.encoder.compute("hair follows its guides");
            pass.set_pipeline(&kit.follow);
            pass.set_bind_group(0, &follower.group, &[]);
            pass.dispatch_workgroups(hair.groom.strands(), 1, 1);
            ctx.part("hair: guides");
        }
        Some(at)
    }

    /// Meters up to which this view shows strands in place of cards, 0 if it has none. `lights` says whether the lighting is ready for
    /// them, and is only asked where there is hair.
    pub fn cards_from(&mut self, gpu: &Gpu, world: &RenderWorld3D, view: &View3D, lights: impl FnOnce() -> bool) -> f32 {
        if world.hair.is_empty() {
            return 0.0;
        }
        if !shows(&view.settings) {
            self.tells(0, "the quality setting has no strands");
            return 0.0;
        }
        // Both begin to be made in the same frame.
        let follows = !has_style(world) || self.follow.get(gpu, FollowKit::new).is_some();
        let ready = [self.kit.get(gpu, Kit::new).is_some(), lights(), follows];
        if ready == [true; 3] {
            return reach(&view.camera, crate::view::render_size(view)[1]) * BOTH;
        }
        // Behind a cover nobody sees them.
        if !view.covered {
            self.tells(1, "the pipelines for strands are still being made");
        }
        0.0
    }

    /// Says once why a view has the hair cards of its figures although their strands are there.
    fn tells(&mut self, number: usize, why: &str) {
        if !std::mem::replace(&mut self.told[number], true) {
            horizon_core::log_info!("Hair cards are drawn in place of strands, because {why}.");
        }
    }

    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        ctx.targets.hair = None;
        if ctx.world.hair.is_empty() || ctx.targets.capture || ctx.targets.strands <= 0.0 {
            // What was there is given back when the figure or the setting goes.
            if ctx.world.hair.is_empty() && !self.grooms.is_empty() {
                (self.grooms, self.views, self.extents) = (vec![], vec![], vec![]);
            }
            return;
        }
        if self.kit.made().is_none() {
            return;
        }
        let (world, size, strands) = (ctx.world, ctx.targets.size, ctx.targets.strands);
        let changes = crate::view::is_jittered(ctx.view);
        let frame = ctx.frame;
        let is_fresh = |used: u32| frame.wrapping_sub(used) < PATIENCE;
        self.grooms.retain(|kept| is_fresh(kept.used));
        // While somebody combs there is another style in each frame.
        self.extents.retain(|(.., used)| frame.wrapping_sub(*used) < 4);
        for kept in &mut self.grooms {
            kept.follower.take_if(|follower| !is_fresh(follower.used));
        }
        let mut all = Vec::with_capacity(world.hair.len());
        for hair in &world.hair {
            let extent = self.extent(hair, frame);
            let seen = seen(world, hair, extent, ctx.view, size, strands / BOTH, changes);
            all.push(seen.and_then(|seen| Some((self.uploaded(ctx, hair, extent)?, seen))));
        }
        let Some(kit) = self.kit.made() else { return };
        self.views.resize_with(crate::capture::view_slots(ctx).max(self.views.len()), Vec::new);
        self.views[ctx.view_index].resize_with(all.len(), || None);
        let mut drawn = vec![];
        for (at, seen) in all.iter().enumerate() {
            let Some((kept, Seen { given, on_screen })) = seen else { continue };
            let points = given.strands * given.steps;
            let place = &mut self.views[ctx.view_index][at];
            let made_for = [ctx.scene.generation(), ctx.targets.generation(), self.grooms[*kept].number];
            let fits = |figure: &Figure| {
                figure.made_for == made_for && (points..=points.saturating_mul(8).max(FEWEST_POINTS)).contains(&figure.room)
            };
            if !place.as_ref().is_some_and(fits) {
                *place = Some(Figure::new(ctx, kit, &self.grooms[*kept], points.next_power_of_two().max(FEWEST_POINTS)));
            }
            if let Some(figure) = place {
                figure.uniform.write(0, bytemuck::bytes_of(given));
                drawn.push((at, given.strands, given.steps));
            }
            let [x, y, width, height] = ctx.targets.hair.map_or(*on_screen, |[x, y, width, height]| {
                let (left, top) = (x.min(on_screen[0]), y.min(on_screen[1]));
                [left, top, (x + width).max(on_screen[0] + on_screen[2]) - left, (y + height).max(on_screen[1] + on_screen[3]) - top]
            });
            ctx.targets.hair = Some([x, y, width, height]);
        }
        if drawn.is_empty() {
            return;
        }
        ctx.targets.hair_strands = drawn.iter().map(|(_, strands, _)| *strands).sum();
        let figures = &self.views[ctx.view_index];
        let figures: Vec<_> = drawn.iter().filter_map(|(at, strands, steps)| Some((figures[*at].as_ref()?, *strands, *steps))).collect();
        let pass = ctx.encoder.compute("hair to its pose");
        pass.set_pipeline(&kit.pose);
        for (figure, strands, _) in &figures {
            pass.set_bind_group(0, &figure.pose[0], &[]);
            pass.set_bind_group(1, &figure.pose[1], &[]);
            pass.dispatch_workgroups(*strands, 1, 1);
        }
        ctx.part("hair: pose");
        let t = &*ctx.targets;
        let load = |view| {
            let ops = horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store };
            Some(horizon_gpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("hair"),
            color_attachments: &[&t.gb_color.view, &t.gb_normal.view, &t.gb_params.view, &t.hdr.view, &t.motion.view].map(load),
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &t.depth.view,
                depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&kit.draw);
        for (figure, strands, steps) in &figures {
            pass.set_bind_group(0, &figure.draw, &[]);
            pass.draw(0..steps * 2, 0..*strands);
        }
        drop(pass);
        ctx.part("hair: drawing");
        if ctx.view.pick_strands {
            let (layout, module) = (kit.layouts[DRAW][0].clone(), kit.module.clone());
            if let Some(pipeline) = self.pick.get(ctx.gpu, move |gpu| strand_pick_pipeline(gpu, layout, module)) {
                record_picks(ctx, pipeline, &figures);
            }
        }
    }
}

fn record_picks(ctx: &mut FrameContext<'_>, pipeline: &horizon_gpu::RenderPipeline, figures: &[(&Figure, u32, u32)]) {
    let targets = &mut *ctx.targets;
    let ids = targets.strand_ids.get_or_insert_with(|| Target::new(
        ctx.gpu, "visible strand numbers", targets.size, 1, horizon_gpu::TextureFormat::Rg32Uint, horizon_gpu::TextureUsages::RENDER_ATTACHMENT,
    ));
    let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
        label: Some("visible strand numbers"),
        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
            view: &ids.view,
            depth_slice: None,
            resolve_target: None,
            ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
        })],
        depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
            view: &targets.depth.view,
            depth_ops: None,
            stencil_ops: None,
        }),
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    for (figure, strands, steps) in figures {
        pass.set_bind_group(0, &figure.draw, &[]);
        pass.draw(0..steps * 2, 0..*strands);
    }
    drop(pass);
    targets.strands_answer = true;
    ctx.part("hair: picking");
}

fn has_style(world: &RenderWorld3D) -> bool {
    world.hair.iter().any(|hair| hair.own_style().is_some())
}

fn shows(settings: &Settings3D) -> bool {
    settings.hair && crate::trial::HAIR.on()
}
