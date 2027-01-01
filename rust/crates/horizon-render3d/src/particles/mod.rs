//! Particles: smoke, sparks, dust, rain. The CPU knows the emitters and how many each has born. Where the particles are,
//! how old they are and when they are gone only the card knows.
//!
//! `move.wgsl` runs once a frame. For each view `see.wgsl` then finds out how they look from there, `sort.wgsl` puts the
//! furthest first, `light.wgsl` asks once for each what light it gets from the sun, the lamps and the probes, all with their
//! shadows, and what fog lies in front of it, and `draw.wgsl` lays them over the image. Where one touches a surface it gets
//! thinner, so no line is seen there.
//!
//! They throw no shadows, light nothing, and light probes don't see them. They are drawn after glass, so those behind a pane
//! aren't dyed by it. Without an emitter in the world nothing is made and nothing runs.

mod pool;
mod puffs;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::{Affine3, IVec2, Vec3};
use horizon_nanite::gpu::{GpuEnvironment, GpuFroxelView, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureFormat, TextureViewDimension};

use self::pool::{CHUNK, GpuEmitter, MOST_EMITTERS, Plan, Pool, Task};
use crate::api::{Projection3D, RenderWorld3D};
use crate::at_once::{array_at_once, at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::gi::{Gi, probe_bindings};
use crate::late::{First, Late};
use crate::light::{ARRIVING, FROXEL_GRID};
use crate::material::textures::map_bindings;
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::*;
use crate::shaders::{CLOUDS, COMMON, FOG_LOOK, GEOMETRY, GI, GUSTS, RESOLVE, SHADOW, TYPES, VOLUMES, WIND};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::{GpuSkyLight, SKY_LIGHT, bind, filtering, texture_smooth};
use crate::trial::{self, our_module};

/// Where they are born.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Point,
    Box,
    Ball,
    /// Flat, as seen from above.
    Disc,
}

/// How one looks without a picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Dot,
    Smoke,
    Spark,
    Drop,
}

/// What becomes of one that comes down on the [`Floor`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lands {
    /// It flies through.
    #[default]
    Passes,
    Ends,
    Bounces,
    /// It lies there until its time is over.
    Stays,
    /// It is gone with a little splash.
    Splashes,
}

/// How high the ground is in a square around an emitter. The cell with the whole numbers `x` and `z` lies from `x * cell` to
/// `(x + 1) * cell` in the world, and its height at the remainders of both by `side`, so that a square that goes along
/// with an emitter keeps nearly all of them where they are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Floor {
    /// The cell with the lowest numbers.
    pub low: IVec2,
    /// Metres.
    pub cell: f32,
    pub side: u32,
    /// `side * side` of them, rows along x. [`NO_GROUND`] where there is none.
    pub heights: Vec<f32>,
}

/// Stands in [`Floor::heights`] where nothing lies below.
pub const NO_GROUND: f32 = -1.0e9;

/// One place in the world that particles come from, in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Emitter {
    /// The same in each frame, and nobody else's.
    pub id: u64,
    pub place: Affine3,
    /// Seconds that the world has run.
    pub time: f64,
    /// How many it has born since it is there.
    pub born: f64,
    /// Seconds for which it bears by its `rate` already. The renderer may see it later, and then makes up for them.
    pub since: f32,
    /// How many a second.
    pub rate: f32,
    /// How many of `born` were thrown at once and don't belong to the rate.
    pub thrown: u32,
    /// The most that there can be at once. It is taken up to the next 64.
    pub maximum: u32,
    pub seed: u32,
    /// Goes with the camera. When that is put somewhere else, the emitter starts there as if it had always been there.
    pub follows: bool,
    /// Its particles go along with it instead of staying behind.
    pub local: bool,
    /// None begins below what [`floor`](Self::floor) has there, as rain does under a roof.
    pub outside: bool,

    pub shape: Shape,
    /// Metres of the shape.
    pub size: Vec3,
    pub direction: Vec3,
    /// Degrees of the whole cone around `direction`.
    pub spread: f32,
    /// Metres a second.
    pub speed: f32,
    pub speed_spread: f32,
    pub lifetime: f32,
    pub lifetime_spread: f32,

    /// What pulls them, in metres a second in every second.
    pub pull: Vec3,
    /// How fast they get as slow as the air. Without any the air has no hold on them.
    pub drag: f32,
    /// How much of the wind of the world they feel, from 0 to 1.
    pub wind: f32,
    /// Metres a second in which the air turns, and metres that one turn is wide.
    pub turbulence: f32,
    pub turbulence_size: f32,
    pub lands: Lands,
    pub bounce: f32,
    pub floor: Option<Arc<Floor>>,

    pub look: Look,
    /// Its place in `RenderWorld3D::materials`, whose picture it has.
    pub material: Option<u32>,
    /// Metres of half the width.
    pub start_size: f32,
    pub end_size: f32,
    pub size_spread: f32,
    /// Seconds of its way that it is drawn out by.
    pub stretch: f32,
    /// Degrees a second at most.
    pub turn: f32,
    /// Linear, with the opacity.
    pub start_color: [f32; 4],
    pub end_color: [f32; 4],
    pub start_glow: f32,
    pub end_glow: f32,
    /// How much of the light around it takes.
    pub lit: f32,
    /// Adds its light and hides nothing.
    pub additive: bool,
    pub fade_in: f32,
    pub fade_out: f32,
    /// Metres in front of a surface in which it gets thinner.
    pub softness: f32,
}

impl Default for Emitter {
    fn default() -> Self {
        Self {
            id: 0,
            place: Affine3::IDENTITY,
            time: 0.0,
            born: 0.0,
            since: 0.0,
            rate: 0.0,
            thrown: 0,
            maximum: 1024,
            seed: 1,
            follows: false,
            local: false,
            outside: false,
            shape: Shape::Point,
            size: Vec3::ONE,
            direction: Vec3::Y,
            spread: 0.0,
            speed: 0.0,
            speed_spread: 0.0,
            lifetime: 1.0,
            lifetime_spread: 0.0,
            pull: Vec3::ZERO,
            drag: 0.0,
            wind: 0.0,
            turbulence: 0.0,
            turbulence_size: 1.0,
            lands: Lands::Passes,
            bounce: 0.0,
            floor: None,
            look: Look::Dot,
            material: None,
            start_size: 0.05,
            end_size: 0.05,
            size_spread: 0.0,
            stretch: 0.0,
            turn: 0.0,
            start_color: [1.0; 4],
            end_color: [1.0; 4],
            start_glow: 0.0,
            end_glow: 0.0,
            lit: 1.0,
            additive: false,
            fade_in: 0.0,
            fade_out: 0.0,
            softness: 0.0,
        }
    }
}

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const F: ShaderStages = ShaderStages::FRAGMENT;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;
const SHARED: &str = include_str!("shared.wgsl");
const SORT: &[&str] = &[COMMON, include_str!("sort.wgsl")];
const FRESH_FORMAT: TextureFormat = TextureFormat::R8Unorm;
/// Particles that a workgroup sorts by itself, `BLOCK` in sort.wgsl.
const BLOCK: u32 = 512;
/// Bytes from one entry of a uniform buffer with several to the next.
const STRIDE: u64 = 256;

const SORT_GROUPS: &[&[BindGroupLayoutEntry]] = &[&[uniform_offset::<GpuSorting>(0, C), storage_mut(1, C)]];

const fn sort_pass(entry: &'static str) -> PassDesc {
    PassDesc {
        entry,
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: SORT,
        groups: SORT_GROUPS,
    }
}

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_particles_move",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: &[COMMON, GUSTS, SHARED, include_str!("move.wgsl")],
        groups: &[&[
            uniform::<[GpuEmitter; MOST_EMITTERS]>(0, C),
            storage_mut(1, C),
            storage(2, C),
            storage(3, C),
            uniform::<GpuView>(4, C),
        ]],
    },
    PassDesc {
        entry: "cs_particles_see",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, SHARED, include_str!("see.wgsl")],
        groups: &[&[
            uniform::<GpuView>(0, C),
            uniform::<[GpuEmitter; MOST_EMITTERS]>(1, C),
            uniform::<GpuSeeing>(2, C),
            storage(3, C),
            storage(4, C),
            storage_mut(5, C),
            storage_mut(6, C),
        ]],
    },
    sort_pass("cs_particles_sort_block"),
    sort_pass("cs_particles_sort_step"),
    PassDesc {
        entry: "cs_particles_light",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 7,
        shader: &[COMMON, TYPES, SKY_LIGHT, CLOUDS, SHADOW, FROXEL_GRID, ARRIVING, VOLUMES, GI, FOG_LOOK, SHARED, include_str!("light.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<GpuSeeing>(3, C),
                uniform::<GpuSkyLight>(4, C),
                filtering(5, C),
                texture_smooth(6, C, TextureViewDimension::D3),
                storage_mut(7, C),
            ],
            &probe_bindings(C),
            &[storage(0, C), storage(1, C)],
            &sample_bindings(C),
        ],
    },
    PassDesc {
        entry: "vs_particles",
        also: &["fs_particles"],
        kind: PassKind::Draw,
        max_storage: 2,
        shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, SHARED, include_str!("draw.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, VF),
                storage(1, VF),
                storage(2, V),
                texture_depth(3, F),
                texture_smooth(4, F, TextureViewDimension::D2),
                filtering(5, F),
                texture_depth(6, F),
            ],
            &[],
            &[storage(0, F)],
            &map_bindings(F),
        ],
    },
];
const MOVE: usize = 0;
const SEE: usize = 1;
const SORT_BLOCK: usize = 2;
const SORT_STEP: usize = 3;
const LIGHT: usize = 4;
const DRAW: usize = 5;

/// `Seeing` in see.wgsl and light.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuSeeing {
    chunks: u32,
    sorted: u32,
    pixels: f32,
    gi: u32,
    pad: [u32; 4],
}

/// `Sorting` in sort.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct GpuSorting {
    reach: u32,
    first: u32,
    pad: [u32; 2],
}

/// One dispatch of the sorting: whether it is a step over more than a block, and what it is told.
fn sorting(places: u32) -> Vec<(bool, GpuSorting)> {
    let told = |reach, first: bool| GpuSorting { reach, first: first.into(), pad: [0; 2] };
    let mut all = vec![(false, told(0, true))];
    let mut whole = BLOCK * 2;
    while whole <= places {
        all.push((true, told(whole, true)));
        let mut reach = whole / 2;
        while reach > BLOCK {
            all.push((true, told(reach, false)));
            reach /= 2;
        }
        all.push((false, told(0, false)));
        whole *= 2;
    }
    all
}

/// Made with the first emitter, so a world without any pays nothing.
struct Kit {
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
    /// By [`PASSES`], without the last.
    compute: Vec<horizon_gpu::ComputePipeline>,
    /// By `SIDE` in draw.wgsl.
    draw: [horizon_gpu::RenderPipeline; 3],
    /// Stands for the glass where all are drawn at once.
    no_glass: horizon_gpu::TextureView,
    puffs: horizon_gpu::TextureView,
    no_probes: horizon_gpu::BindGroup,
    emitters: horizon_gpu::Buffer,
    sampler: horizon_gpu::Sampler,
}

impl Kit {
    fn new(gpu: &Gpu, sampler: &horizon_gpu::Sampler) -> Self {
        let layouts: Vec<_> = PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let compute = |at: usize| {
            let pass = &PASSES[at];
            let module = our_module(&gpu.device, pass.module());
            // They look only once for each particle, so there is no second pipeline without plants.
            let constants = if at == LIGHT { WITH_PLANTS } else { &[] };
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts[at])),
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: horizon_gpu::PipelineCompilationOptions { constants, ..Default::default() },
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let pass = &PASSES[DRAW];
        let module = our_module(&gpu.device, pass.module());
        let over = horizon_gpu::BlendComponent {
            src_factor: horizon_gpu::BlendFactor::One,
            dst_factor: horizon_gpu::BlendFactor::OneMinusSrcAlpha,
            operation: horizon_gpu::BlendOperation::Add,
        };
        let target = |format, write_mask| {
            Some(horizon_gpu::ColorTargetState { format, blend: Some(horizon_gpu::BlendState { color: over, alpha: over }), write_mask })
        };
        let layout = pass.pipeline_layout(&gpu.device, &layouts[DRAW]);
        let draw = |side: usize| gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&layout),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(horizon_gpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(horizon_gpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: horizon_gpu::PipelineCompilationOptions { constants: &[("SIDE", side as f64)], ..Default::default() },
                targets: &[target(HDR_FORMAT, horizon_gpu::ColorWrites::COLOR), target(FRESH_FORMAT, horizon_gpu::ColorWrites::ALL)],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        let (compute, draw) = join(|| at_once(DRAW, compute), || array_at_once(draw));
        Self {
            compute,
            draw,
            no_glass: Target::new(gpu, "no glass before particles", [1; 2], 1, DEPTH_FORMAT, horizon_gpu::TextureUsages::empty()).view,
            puffs: puffs::texture(gpu),
            no_probes: crate::gi::nobody(gpu, &layouts[LIGHT][1], sampler),
            emitters: uniform_buffer(gpu, "emitters of particles", size_of::<[GpuEmitter; MOST_EMITTERS]>() as u64),
            sampler: gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
                label: Some("puffs of smoke"),
                mag_filter: horizon_gpu::FilterMode::Linear,
                min_filter: horizon_gpu::FilterMode::Linear,
                mipmap_filter: horizon_gpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            layouts,
        }
    }
}

/// What all views share: the particles, and what this frame says about them.
struct Shared {
    /// Goes up when one of the buffers is another one.
    version: u64,
    particles: horizon_gpu::Buffer,
    chunks: horizon_gpu::Buffer,
    floors: horizon_gpu::Buffer,
    /// The floors that are in the buffer, each behind the one before it.
    laid: Vec<Arc<Floor>>,
    /// The version of the buffers and the generation of the view that it was made for.
    group: Option<([u64; 2], horizon_gpu::BindGroup)>,
}

/// What a view has.
struct ViewState {
    /// Particles that there is room for.
    room: u32,
    seeing: Input,
    shown: horizon_gpu::Buffer,
    order: horizon_gpu::Buffer,
    /// What each dispatch of the sorting is told, and for how many places.
    sorting: horizon_gpu::Buffer,
    steps: (u32, Vec<(bool, GpuSorting)>),
    fresh: Target,
    groups: Option<Groups>,
}

struct Groups {
    /// The generations of the scene, the view, the sky, the maps and the shared buffers, and those of the probes.
    made_for: ([u64; 5], Option<[u64; 3]>),
    see: horizon_gpu::BindGroup,
    sort: horizon_gpu::BindGroup,
    /// By the fog of even and odd frames.
    light: [horizon_gpu::BindGroup; 2],
    probes: Option<horizon_gpu::BindGroup>,
    lamps: horizon_gpu::BindGroup,
    shadows: horizon_gpu::BindGroup,
    draw: horizon_gpu::BindGroup,
    /// The same with the glass of the view, and the number of that.
    beside_glass: Option<(u64, horizon_gpu::BindGroup)>,
    nothing: horizon_gpu::BindGroup,
    materials: horizon_gpu::BindGroup,
    maps: horizon_gpu::BindGroup,
}

#[derive(Default)]
pub struct Particles {
    kit: Late<Kit>,
    pool: Pool,
    shared: Option<Shared>,
    /// Of the frame that is drawn now.
    plan: Plan,
    views: Vec<Option<ViewState>>,
    /// Whether there is anything to draw in this view, once that is known.
    prepared: Option<bool>,
    /// Those behind the glass are in the picture already.
    halved: bool,
}

impl Particles {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame, if it has an emitter, may get one at any moment, or `always`.
    pub fn make(&mut self, gpu: &Gpu, sampler: &horizon_gpu::Sampler, world: &RenderWorld3D, first: First) {
        self.kit.prepare(first.needs_or_may(world.bursts || !world.emitters.is_empty()), || Kit::new(gpu, sampler));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu, sampler: &horizon_gpu::Sampler) {
        let sampler = sampler.clone();
        self.kit.ahead(gpu, move |gpu| Kit::new(gpu, &sampler));
    }

    /// The next world is another one, whose emitters may have the same numbers.
    pub fn forget(&mut self) {
        self.pool.forget();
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
        self.kit.is_making()
    }

    /// Draws them over the HDR colour, all or those that [`Self::behind`] has left.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, gi: &Gi, glass: Option<(u64, &horizon_gpu::TextureView)>) {
        // The step before may have done that, and they mustn't move twice in a frame.
        let ready = self.prepared.take();
        if std::mem::take(&mut self.halved) {
            self.draw(ctx, 2, glass);
        } else if ready.unwrap_or_else(|| self.prepare(ctx, gi)) {
            self.draw(ctx, 0, None);
        }
        self.prepared = None;
    }

    /// After [`Self::prepare`], draws those behind the nearest glass.
    pub fn behind(&mut self, ctx: &mut FrameContext<'_>, glass: (u64, &horizon_gpu::TextureView)) {
        self.draw(ctx, 1, Some(glass));
        self.halved = true;
    }

    /// Moves them, once for all views, and finds out how they look. Says whether there is anything to draw.
    pub fn prepare(&mut self, ctx: &mut FrameContext<'_>, gi: &Gi) -> bool {
        let ready = self.look(ctx, gi);
        self.prepared = Some(ready);
        ready
    }

    fn look(&mut self, ctx: &mut FrameContext<'_>, gi: &Gi) -> bool {
        self.views.resize_with(view_slots(ctx), || None);
        // The faces of probes come in between, and what flies about has no place in light that is kept.
        if ctx.targets.capture {
            return false;
        }
        if ctx.world.emitters.is_empty() {
            if self.views[ctx.view_index].take().is_some() {
                ctx.targets.no_fresh(ctx.gpu);
            }
            if ctx.view_index == 0 {
                (self.pool, self.shared, self.plan) = Default::default();
            }
            if ctx.world.bursts {
                let sampler = ctx.scene.sky.sampler.clone();
                self.kit.get(ctx.gpu, move |gpu| Kit::new(gpu, &sampler));
            }
            return false;
        }
        let sampler = ctx.scene.sky.sampler.clone();
        let Some(kit) = self.kit.get(ctx.gpu, move |gpu| Kit::new(gpu, &sampler)) else { return false };
        if ctx.view_index == 0 {
            let eyes: Vec<_> = ctx.world.views.iter().map(|view| view.camera.position).collect();
            self.plan = self.pool.plan(&ctx.world.emitters, &eyes, ctx.world.wind.speed());
            let shared = self.shared.get_or_insert_with(|| Shared::new(ctx.gpu));
            shared.go_on(ctx, kit, &mut self.plan);
        }
        let Some(shared) = &self.shared else { return false };
        let slot = &mut self.views[ctx.view_index];
        let chunks = self.plan.chunks.len() as u32;
        let size = [ctx.targets.size[0], ctx.targets.size[1]];
        if slot.as_ref().is_some_and(|state| state.fresh.texture.width() != size[0] || state.fresh.texture.height() != size[1]) {
            *slot = None;
        }
        let state = slot.get_or_insert_with(|| ViewState::new(ctx.gpu, size));
        if ctx.targets.fresh != state.fresh.view {
            ctx.targets.fresh = state.fresh.view.clone();
            ctx.targets.changed();
        }
        // Light that is only added doesn't mind an order, and drops are too thin for anybody to see one.
        let minds = |at: &usize| {
            let from = &ctx.world.emitters[*at];
            !from.additive && (from.look != Look::Drop || from.material.is_some())
        };
        let sorts = trial::PARTICLE_SORT.on() && self.plan.from.iter().any(minds);
        let places = if sorts { (chunks * CHUNK).next_power_of_two().max(BLOCK) } else { chunks * CHUNK };
        if chunks > 0 {
            // Both may take the groups away, so they come before those are made. A frame without any groups draws nothing.
            state.make_room(ctx.gpu, places);
            if sorts {
                state.tell_sorting(ctx.gpu, places);
            }
            let made_for = (
                [
                    ctx.scene.generation(),
                    ctx.targets.generation(),
                    ctx.scene.sky.generation(),
                    ctx.scene.material_maps.generation(),
                    shared.version,
                ],
                gi.lent(ctx.view_index).map(|(made_for, _)| made_for),
            );
            if state.groups.as_ref().is_none_or(|groups| groups.made_for != made_for) {
                state.groups = Some(state.groups(ctx, kit, shared, gi, made_for));
            }
            let height = ctx.targets.size[1] as f32;
            let seeing = GpuSeeing {
                chunks,
                sorted: places,
                pixels: match ctx.view.camera.projection {
                    Projection3D::Perspective { fov } => height * 0.5 / (fov.to_radians() * 0.5).tan(),
                    Projection3D::Orthographic { height: metres } => -height / metres,
                },
                gi: ctx.environment().gi_mode.min(ctx.view.settings.gi as u32),
                pad: [0; 4],
            };
            state.seeing.write(0, bytemuck::bytes_of(&seeing));
        }
        let groups = state.groups.as_ref().filter(|_| chunks > 0);
        if let Some(groups) = groups {
            let pass = ctx.encoder.compute("particles in view");
            pass.set_pipeline(&kit.compute[SEE]);
            pass.set_bind_group(0, &groups.see, &[]);
            pass.dispatch_workgroups(places.div_ceil(CHUNK), 1, 1);
            for (at, (over_blocks, _)) in state.steps.1.iter().enumerate().filter(|_| sorts) {
                pass.set_pipeline(&kit.compute[if *over_blocks { SORT_STEP } else { SORT_BLOCK }]);
                pass.set_bind_group(0, &groups.sort, &[at as u32 * STRIDE as u32]);
                // Both look at 512 places in each group.
                pass.dispatch_workgroups(places / BLOCK, 1, 1);
            }
            pass.set_pipeline(&kit.compute[LIGHT]);
            pass.set_bind_group(0, &groups.light[(ctx.frame & 1) as usize], &[]);
            pass.set_bind_group(1, groups.probes.as_ref().unwrap_or(&kit.no_probes), &[]);
            pass.set_bind_group(2, &groups.lamps, &[]);
            pass.set_bind_group(3, &groups.shadows, &[]);
            pass.dispatch_workgroups(chunks, 1, 1);
        }
        true
    }

    /// `side` is `SIDE` in draw.wgsl.
    fn draw(&mut self, ctx: &mut FrameContext<'_>, side: usize, glass: Option<(u64, &horizon_gpu::TextureView)>) {
        let sampler = ctx.scene.sky.sampler.clone();
        let Some(kit) = self.kit.get(ctx.gpu, move |gpu| Kit::new(gpu, &sampler)) else { return };
        let Some(state) = self.views.get_mut(ctx.view_index).and_then(Option::as_mut) else { return };
        let chunks = self.plan.chunks.len() as u32;
        if let (Some(groups), Some((number, depth))) = (&mut state.groups, glass)
            && groups.beside_glass.as_ref().is_none_or(|(made_for, _)| *made_for != number)
        {
            let entries = draw_entries(ctx, kit, &state.shown, &state.order, depth);
            groups.beside_glass = Some((number, bind(ctx.gpu, PASSES[DRAW].entry, &kit.layouts[DRAW][0], &entries)));
        }
        let groups = state.groups.as_ref().filter(|_| chunks > 0);
        // Also without any, or the ones of the last frame would stay in it.
        let onto = |view, load| {
            let ops = horizon_gpu::Operations { load, store: horizon_gpu::StoreOp::Store };
            Some(horizon_gpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        let mut pass = ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("particles"),
            color_attachments: &[
                onto(&ctx.targets.hdr.view, horizon_gpu::LoadOp::Load),
                onto(&state.fresh.view, if side == 2 { horizon_gpu::LoadOp::Load } else { horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT) }),
            ],
            // Without operations the depth is read only, so the shader may load it as well.
            depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                view: &ctx.targets.depth.view,
                depth_ops: None,
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if let Some(groups) = groups {
            let first = groups.beside_glass.as_ref().filter(|_| side != 0).map_or(&groups.draw, |(_, group)| group);
            pass.set_pipeline(&kit.draw[side]);
            pass.set_bind_group(0, first, &[]);
            pass.set_bind_group(1, &groups.nothing, &[]);
            pass.set_bind_group(2, &groups.materials, &[]);
            pass.set_bind_group(3, &groups.maps, &[]);
            // Those that aren't there or can't be seen have no size.
            pass.draw(0..6, 0..chunks * CHUNK);
        }
    }
}

impl Shared {
    fn new(gpu: &Gpu) -> Self {
        Self {
            version: 0,
            particles: storage_buffer(gpu, "particles", u64::from(CHUNK) * PARTICLE),
            chunks: storage_buffer(gpu, "chunks of particles", 64 * 8),
            floors: storage_buffer(gpu, "floors under particles", 16),
            laid: vec![],
            group: None,
        }
    }

    /// Gives everybody their places, tells the card what is new and moves all particles by a frame.
    fn go_on(&mut self, ctx: &mut FrameContext<'_>, kit: &Kit, plan: &mut Plan) {
        for task in &plan.tasks {
            match task {
                Task::Grow(places, moves) => {
                    let new = storage_buffer(ctx.gpu, "particles", u64::from(*places) * PARTICLE);
                    for (room, to) in moves {
                        let bytes = u64::from(room.end - room.start) * PARTICLE;
                        let (from, to) = (u64::from(room.start) * PARTICLE, u64::from(*to) * PARTICLE);
                        ctx.encoder.copy_buffer_to_buffer(&self.particles, from, &new, to, bytes);
                    }
                    self.particles = new;
                    self.version += 1;
                }
                Task::Clear(room) => {
                    let bytes = u64::from(room.end - room.start) * PARTICLE;
                    ctx.encoder.clear_buffer(&self.particles, u64::from(room.start) * PARTICLE, Some(bytes));
                }
            }
        }
        if plan.chunks.is_empty() {
            return;
        }
        self.lay_floors(ctx, plan);
        for (emitter, from) in plan.emitters.iter_mut().zip(&plan.from) {
            // A picture that isn't in the world draws nothing, like one that hasn't arrived.
            let known = |at: &u32| (*at as usize) < ctx.world.materials.len();
            emitter.material = ctx.world.emitters[*from].material.filter(known).unwrap_or(0xffff);
        }
        let bytes = plan.chunks.len() as u64 * 8;
        if self.chunks.size() < bytes {
            self.chunks = storage_buffer(ctx.gpu, "chunks of particles", bytes.next_power_of_two());
            self.version += 1;
        }
        ctx.gpu.queue.write_buffer(&self.chunks, 0, bytemuck::cast_slice(&plan.chunks));
        ctx.gpu.queue.write_buffer(&kit.emitters, 0, bytemuck::cast_slice(&plan.emitters));
        // In a pause everything stays where it is.
        if plan.emitters.iter().all(|emitter| emitter.born == 0 && emitter.seconds <= 0.0) {
            return;
        }
        // The first view has the wind of this frame.
        let made_for = [self.version, ctx.targets.generation()];
        if self.group.as_ref().is_none_or(|(old, _)| *old != made_for) {
            let entries = [
                (0, kit.emitters.as_entire_binding()),
                (1, self.particles.as_entire_binding()),
                (2, self.chunks.as_entire_binding()),
                (3, self.floors.as_entire_binding()),
                (4, ctx.targets.uniform.as_entire_binding()),
            ];
            self.group = Some((made_for, bind(ctx.gpu, PASSES[MOVE].entry, &kit.layouts[MOVE][0], &entries)));
        }
        let Some((_, group)) = &self.group else { return };
        let pass = ctx.encoder.compute("particles");
        pass.set_pipeline(&kit.compute[MOVE]);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(plan.chunks.len() as u32, 1, 1);
    }

    /// Puts the floors one after the other into their buffer, those that are other ones than in the last frame.
    fn lay_floors(&mut self, ctx: &FrameContext<'_>, plan: &mut Plan) {
        let whole = |floor: &&Arc<Floor>| floor.side > 0 && floor.heights.len() == (floor.side * floor.side) as usize;
        let mut floors: Vec<Arc<Floor>> = vec![];
        let mut next = 0;
        for (emitter, from) in plan.emitters.iter_mut().zip(&plan.from) {
            let from = &ctx.world.emitters[*from];
            if let Some(floor) = from.floor.as_ref().filter(whole).filter(|_| from.lands != Lands::Passes) {
                (emitter.floor_first, emitter.floor_side) = (next, floor.side);
                next += floor.heights.len() as u32;
                floors.push(floor.clone());
            }
        }
        let mut same = self.laid.len();
        if self.floors.size() < u64::from(next) * 4 {
            self.floors = storage_buffer(ctx.gpu, "floors under particles", (u64::from(next) * 4).next_power_of_two());
            self.version += 1;
            same = 0;
        }
        let mut at = 0;
        for (number, floor) in floors.iter().enumerate() {
            let old = self.laid.get(number).filter(|_| number < same);
            if !old.is_some_and(|old| Arc::ptr_eq(old, floor)) {
                ctx.gpu.queue.write_buffer(&self.floors, at * 4, bytemuck::cast_slice(&floor.heights));
                // Those behind it stand somewhere else if this one has another size.
                if old.is_none_or(|old| old.heights.len() != floor.heights.len()) {
                    same = 0;
                }
            }
            at += floor.heights.len() as u64;
        }
        self.laid = floors;
    }
}

fn draw_entries<'a>(
    ctx: &'a FrameContext<'_>,
    kit: &'a Kit,
    shown: &'a horizon_gpu::Buffer,
    order: &'a horizon_gpu::Buffer,
    glass: &'a horizon_gpu::TextureView,
) -> [(u32, BindingResource<'a>); 7] {
    [
        (0, ctx.targets.uniform.as_entire_binding()),
        (1, shown.as_entire_binding()),
        (2, order.as_entire_binding()),
        (3, BindingResource::TextureView(&ctx.targets.depth.view)),
        (4, BindingResource::TextureView(&kit.puffs)),
        (5, BindingResource::Sampler(&kit.sampler)),
        (6, BindingResource::TextureView(glass)),
    ]
}

/// Bytes of `Particle` and of `Shown` in shared.wgsl.
const PARTICLE: u64 = 48;
const SHOWN: u64 = 112;

impl ViewState {
    fn new(gpu: &Gpu, size: [u32; 2]) -> Self {
        Self {
            room: 0,
            seeing: Input::of::<GpuSeeing>(gpu),
            shown: storage_buffer(gpu, "particles in view", 16),
            order: storage_buffer(gpu, "order of particles", 16),
            sorting: uniform_buffer(gpu, "sorting of particles", STRIDE),
            steps: (0, vec![]),
            fresh: Target::new(gpu, "particles over the picture", size, 1, FRESH_FORMAT, horizon_gpu::TextureUsages::RENDER_ATTACHMENT),
            groups: None,
        }
    }

    fn make_room(&mut self, gpu: &Gpu, places: u32) {
        if self.room >= places {
            return;
        }
        let room = places.next_power_of_two().max(BLOCK);
        self.shown = storage_buffer(gpu, "particles in view", u64::from(room) * SHOWN);
        self.order = storage_buffer(gpu, "order of particles", u64::from(room) * 8);
        (self.room, self.groups) = (room, None);
    }

    fn tell_sorting(&mut self, gpu: &Gpu, places: u32) {
        if self.steps.0 == places {
            return;
        }
        self.steps = (places, sorting(places));
        let bytes = self.steps.1.len() as u64 * STRIDE;
        if self.sorting.size() < bytes {
            self.sorting = uniform_buffer(gpu, "sorting of particles", bytes);
            self.groups = None;
        }
        for (at, (_, told)) in (0..).zip(&self.steps.1) {
            gpu.queue.write_buffer(&self.sorting, at * STRIDE, bytemuck::bytes_of(told));
        }
    }

    fn groups(
        &self,
        ctx: &FrameContext<'_>,
        kit: &Kit,
        shared: &Shared,
        gi: &Gi,
        made_for: ([u64; 5], Option<[u64; 3]>),
    ) -> Groups {
        use BindingResource::{Sampler, TextureView};
        let (gpu, scene, targets) = (ctx.gpu, &*ctx.scene, &*ctx.targets);
        let group = |pass: usize, group: usize, entries: &[(u32, BindingResource<'_>)]| {
            bind(gpu, PASSES[pass].entry, &kit.layouts[pass][group], entries)
        };
        let see = [
            (0, targets.uniform.as_entire_binding()),
            (1, kit.emitters.as_entire_binding()),
            (2, self.seeing.binding()),
            (3, shared.particles.as_entire_binding()),
            (4, shared.chunks.as_entire_binding()),
            (5, self.shown.as_entire_binding()),
            (6, self.order.as_entire_binding()),
        ];
        let told = horizon_gpu::BufferBinding {
            buffer: &self.sorting,
            offset: 0,
            size: horizon_gpu::BufferSize::new(size_of::<GpuSorting>() as u64),
        };
        let light = [0, 1].map(|frame: usize| {
            group(LIGHT, 0, &[
                (0, targets.uniform.as_entire_binding()),
                (1, scene.environment.as_entire_binding()),
                (2, scene.froxel_view.as_entire_binding()),
                (3, self.seeing.binding()),
                (4, scene.sky.light.as_entire_binding()),
                (5, Sampler(&scene.sky.sampler)),
                (6, TextureView(&targets.fog[frame])),
                (7, self.shown.as_entire_binding()),
            ])
        });
        Groups {
            made_for,
            see: group(SEE, 0, &see),
            sort: group(SORT_BLOCK, 0, &[(0, BindingResource::Buffer(told)), (1, self.order.as_entire_binding())]),
            light,
            probes: gi.lent(ctx.view_index).map(|(_, all)| group(LIGHT, 1, &all)),
            lamps: group(LIGHT, 2, &[(0, scene.lights.as_entire_binding()), (1, scene.light_masks.as_entire_binding())]),
            shadows: gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("shadows on particles"),
                layout: &kit.layouts[LIGHT][3],
                entries: &sample_entries(scene),
            }),
            draw: group(DRAW, 0, &draw_entries(ctx, kit, &self.shown, &self.order, &kit.no_glass)),
            beside_glass: None,
            nothing: group(DRAW, 1, &[]),
            materials: group(DRAW, 2, &[(0, scene.materials.as_entire_binding())]),
            maps: scene.material_maps.bind_group(gpu, &kit.layouts[DRAW][3]),
        }
    }
}

// They stand in arrays, whose stride has to be the one that WGSL gives them.
const _: () = assert!(size_of::<GpuEmitter>() == 336 && size_of::<GpuSeeing>() == 32);
const _: () = assert!(size_of::<[GpuEmitter; MOST_EMITTERS]>() <= 65_536);
const _: () = assert!(BLOCK.is_multiple_of(CHUNK));

#[cfg(test)]
mod order {
    use super::*;

    /// What sort.wgsl does, one pair after the other.
    fn step(all: &mut [u32], reach: usize, first: bool) {
        let half = reach / 2;
        for t in 0..all.len() / 2 {
            let (start, within) = (t / half * reach, t % half);
            let (a, b) = (start + within, if first { start + reach - 1 - within } else { start + within + half });
            if all[a] < all[b] {
                all.swap(a, b);
            }
        }
    }

    #[test]
    fn the_steps_of_the_sorting_put_the_furthest_first() {
        let mut random = 1u32;
        for places in [512u32, 1024, 4096, 16_384] {
            let mut all: Vec<u32> = (0..places)
                .map(|_| {
                    random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    if random >> 30 == 0 { 0 } else { random >> 8 }
                })
                .collect();
            let mut wanted = all.clone();
            wanted.sort_unstable_by(|a, b| b.cmp(a));
            for (over_blocks, told) in sorting(places) {
                if over_blocks {
                    step(&mut all, told.reach as usize, told.first == 1);
                    continue;
                }
                for block in all.chunks_mut(BLOCK as usize) {
                    for top in if told.first == 1 { 1..=9 } else { 9..=9 } {
                        for part in (1..=top).rev() {
                            step(block, 1 << part, told.first == 1 && part == top);
                        }
                    }
                }
            }
            assert!(all == wanted, "{places} places aren't in order");
        }
    }
}
