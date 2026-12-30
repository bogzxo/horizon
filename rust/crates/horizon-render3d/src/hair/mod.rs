//! Strands of hair in place of the hair cards of a figure.
//!
//! The strands come from a [`Groom`] and follow the bones of the figure as they are in this frame. They go straight into the G-buffer
//! behind the grass, so the sun, lamps, light probes, fog, motion vectors and TAA treat them like every other surface. The lighting
//! has a shader of its own for their pixels, see `lit_hair` in lighting.wgsl, which is only made and only runs with hair in view.
//!
//! The cards of the figure stay in the scene. A view with strands doesn't draw them, see `is_strands` in wind.wgsl, but they still
//! throw the shadow of the hair, and from [`reach`] on they are drawn again.
//!
//! How many strands there are goes by the height of the hair on the screen, so a view from afar costs next to nothing.

mod groom;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};
use horizon_nanite::gpu::{GpuInstance, GpuView, INSTANCE_VISIBLE};
use wgpu::{BindGroupLayoutEntry, ShaderStages};

pub use groom::{Groom, GroomError, Hair, HairPart, HairRegion, MOST_PAIRS};

use crate::api::{Camera, Projection3D, RenderWorld3D, Settings3D, View3D};
use crate::at_once::join;
use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::late::Late;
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
    PassDesc { entry: "vs_hair", also: &["fs_hair"], kind: PassKind::Draw, max_storage: 2, shader: SHADER, groups: &[GROUP] },
];
const POSE: usize = 0;
const DRAW: usize = 1;

/// Strands for each pixel of height that the hair has on the screen.
const STRANDS_A_PIXEL: f32 = 33.0;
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
struct Seen<'w> {
    hair: &'w Hair,
    given: GpuHair,
    /// The pixels it lies on: left, top, width and height.
    on_screen: [u32; 4],
}

/// What a view sees of the hair of a figure, or `None` if that is nothing.
fn seen<'w>(world: &RenderWorld3D, hair: &'w Hair, camera: &Camera, size: [u32; 2], reach: f32, changes: bool) -> Option<Seen<'w>> {
    let figure = world.instances.get(hair.instance as usize)?;
    if figure.flags & INSTANCE_VISIBLE == 0 || figure.pose == 0 || (place_of(figure) - camera.position).length() >= reach {
        return None;
    }
    let groom = &*hair.groom;
    let bone = |at: u8| hair.bones.get(usize::from(at)).copied().unwrap_or(0);
    // Around the middle of the hair, as the bone of most of it has it. What hangs from the others can be further away.
    let head = world.instances.get((figure.pose + 1 + bone(groom.pairs.first()?[0])) as usize)?;
    let middle = moved_by(figure, moved_by(head, (groom.low + groom.high) * 0.5)) - camera.position;
    let length = within(hair.length, 0.1, 1.5, 1.0);
    let mut regions = hair.regions.map(|part| {
        let own = within(part.length, 0.1, 1.5, 1.0);
        // Hair that is tied back can end before the knot, and not after it.
        [within(part.density, 0.0, 2.0, 1.0), (length * own).clamp(0.1, 1.5), own.min(1.0), 0.0]
    });
    regions[0][3] = within(hair.root_darkness, 0.0, 1.0, 0.35);
    regions[1][3] = within(hair.variation, 0.0, 1.0, 0.3);
    let longest = regions.iter().fold(1.0, |longest: f32, [_, loose, ..]| longest.max(*loose));
    let radius = (groom.high - groom.low).length() * 0.65 * longest * figure.max_scale;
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
    let tall = (groom.high.y - groom.low.y) * figure.max_scale;
    let picked = selection(all, tall / away * crate::trial::HAIR_AMOUNT.get());
    let width = |of: f32, usual: f32| within(of, 0.0, 0.002, usual) * density.max(1.0) * picked.thicker * figure.max_scale * crate::trial::HAIR_WIDTH.get();
    let (wave, frizz) = (within(hair.wave, 0.0, 1.0, 0.0), within(hair.frizz, 0.0, 1.0, 0.0));
    let wave_length = within(hair.wave_length, 0.02, 1.0, 0.08);
    // Waves need more points than hair that is straight.
    let steps = if wave > 0.0 || frizz > 0.0 { (picked.steps * 2).min(MOST_STEPS) } else { picked.steps };
    let strand_words = groom.strands() * groom.points * 3;
    let given = GpuHair {
        low: groom.low.into(),
        points: groom.points,
        size: (groom.high - groom.low).into(),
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
        wave: wave * (wave_length * 0.22).min(WIDEST_WAVE),
        wave_length,
        strand_words,
        guide_words: strand_words + groom.strands() * 2,
        regions,
        bones: std::array::from_fn(|at| groom.pairs.get(at).map_or(0, |[a, b]| bone(*a) | bone(*b) << 16)),
    };
    Some(Seen { hair, given, on_screen })
}

struct Kit {
    layouts: [Vec<wgpu::BindGroupLayout>; 2],
    pose: wgpu::ComputePipeline,
    draw: wgpu::RenderPipeline,
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts = [POSE, DRAW].map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let module = gpu.device.create_shader_module(PASSES[POSE].module());
        let store = horizon_graphics::pipeline_store::of(&gpu.device);
        let cache = || store.cache();
        let pose = || {
            gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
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
            gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(PASSES[DRAW].entry),
                layout: Some(&PASSES[DRAW].pipeline_layout(&gpu.device, &layouts[DRAW])),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(PASSES[DRAW].entry),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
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
        Self { layouts, pose, draw }
    }
}

/// A groom on the card.
struct Uploaded {
    groom: Arc<Groom>,
    points: wgpu::Buffer,
    /// The last frame that drew it.
    used: u32,
}

/// The hair of one figure in one view.
struct Figure {
    /// The generations of the scene and of the view, and the groom.
    made_for: ([u64; 2], Arc<Groom>),
    /// Points there is room for.
    room: u32,
    uniform: Input,
    pose: [wgpu::BindGroup; 2],
    draw: wgpu::BindGroup,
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
        Self { made_for: ([ctx.scene.generation(), ctx.targets.generation()], groom.groom.clone()), room, uniform, pose, draw }
    }
}

#[derive(Default)]
pub struct Strands {
    kit: Late<Kit>,
    grooms: Vec<Uploaded>,
    /// For each view and each hair of the world.
    views: Vec<Vec<Option<Figure>>>,
    /// Which reasons for cards the log has already.
    told: [bool; 2],
}

impl Strands {
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D) {
        self.kit.prepare(!world.hair.is_empty(), || Kit::new(gpu));
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making()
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
        let ready = [self.kit.get(gpu, Kit::new).is_some(), lights()];
        if ready == [true; 2] {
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
                (self.grooms, self.views) = (vec![], vec![]);
            }
            return;
        }
        let Some(kit) = self.kit.made() else { return };
        let (camera, size) = (&ctx.view.camera, ctx.targets.size);
        let changes = crate::view::is_jittered(ctx.view);
        let all: Vec<_> = ctx.world.hair.iter().map(|hair| seen(ctx.world, hair, camera, size, ctx.targets.strands / BOTH, changes)).collect();
        self.grooms.retain(|kept| ctx.frame.wrapping_sub(kept.used) < PATIENCE);
        self.views.resize_with(crate::capture::view_slots(ctx).max(self.views.len()), Vec::new);
        self.views[ctx.view_index].resize_with(all.len(), || None);
        let mut drawn = vec![];
        for (at, seen) in all.iter().enumerate() {
            let Some(Seen { hair, given, on_screen }) = seen else { continue };
            let kept = self.grooms.iter().position(|kept| Arc::ptr_eq(&kept.groom, &hair.groom)).unwrap_or_else(|| {
                let words = hair.groom.words();
                let points = storage_buffer(ctx.gpu, "groom", size_of_val(&words[..]) as u64);
                ctx.gpu.queue.write_buffer(&points, 0, bytemuck::cast_slice(&words));
                self.grooms.push(Uploaded { groom: hair.groom.clone(), points, used: 0 });
                self.grooms.len() - 1
            });
            self.grooms[kept].used = ctx.frame;
            let points = given.strands * given.steps;
            let place = &mut self.views[ctx.view_index][at];
            let made_for = [ctx.scene.generation(), ctx.targets.generation()];
            let fits = |figure: &Figure| {
                figure.made_for.0 == made_for && Arc::ptr_eq(&figure.made_for.1, &hair.groom) && (points..=points.saturating_mul(8).max(FEWEST_POINTS)).contains(&figure.room)
            };
            if !place.as_ref().is_some_and(fits) {
                *place = Some(Figure::new(ctx, kit, &self.grooms[kept], points.next_power_of_two().max(FEWEST_POINTS)));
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
            let ops = wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store };
            Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hair"),
            color_attachments: &[&t.gb_color.view, &t.gb_normal.view, &t.gb_params.view, &t.hdr.view, &t.motion.view].map(load),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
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
    }
}

fn shows(settings: &Settings3D) -> bool {
    settings.hair && crate::trial::HAIR.on()
}
