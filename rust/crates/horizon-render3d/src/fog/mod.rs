//! Volumetric fog (plan section 7.5): a volume of 160 x 90 x 64 froxels in front of the camera, with the light that the air
//! in each sends to the camera. The sun and the lamps come through the same shadows as on surfaces, so shafts of light need
//! nothing more, and inside a volume of light probes the rest of the light comes from the probes. Aerial perspective, the
//! air of a clear day over kilometres, is in `sky/`.
//!
//! Without fog in the world nothing is made and nothing runs.

mod places;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_nanite::gpu::{GpuEnvironment, GpuFroxelView, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureViewDimension};

use crate::api::RenderWorld3D;
use crate::at_once::{array_at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::gi::shares::Factors;
use crate::gi::{Gi, probe_bindings};
use crate::late::{First, Late};
use crate::light::{ARRIVING, FROXEL_GRID, froxel_view};
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::{Gpu, HDR_FORMAT};
use crate::shaders::{CLOUDS, COMMON, COVER, FOG, FOG_LOOK, GI, SHADOW, TYPES, VOLUMES};
use crate::shadow::{sample_bindings, sample_entries};
use crate::sky::{GpuSkyLight, SKY_LIGHT, bind, filtering, over_hdr, texture_smooth};
use crate::trial::FOG_BEHIND;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

/// Bits 0 through 3 select the sky and sun, and the packed sky colour starts at bit 8.
/// Without regional fog the exact height integral is available at every surface.
pub(crate) fn seen_environment(world: &RenderWorld3D) -> GpuEnvironment {
    const FOG_REGIONS: u32 = 16;
    let mut seen = world.shares.on(&world.environment);
    // Shelter makes even uniform weather spatial. An analytic integral
    // across the ray would put the missing density back inside buildings.
    if places::has_regions(world) || world.weather.as_ref().is_some_and(|weather| weather.cover.is_some()) {
        seen.flags |= FOG_REGIONS;
    }
    seen
}

const C: ShaderStages = ShaderStages::COMPUTE;
const F: ShaderStages = ShaderStages::FRAGMENT;
const DEEP: TextureViewDimension = TextureViewDimension::D3;
const SHADER: &[&str] = &[COMMON, TYPES, SKY_LIGHT, CLOUDS, SHADOW, FROXEL_GRID, ARRIVING, VOLUMES, GI, FOG_LOOK, COVER, FOG];

/// The fewest and the most places that [`Settings3D::fog_size`](crate::Settings3D::fog_size) may ask for each way.
const SIZES: [u32; 2] = [16, 256];
/// The share of a new frame once the history is long enough. The places in a froxel come again after 16 frames, and the
/// history is longer than that.
const FRESH: f32 = 0.05;

/// Stable temporal response across frame rates. At 60 Hz the accumulated
/// history retains 95% per frame. A pause still allows the static view to
/// converge. Clamp isolated stalls so they do not discard a whole light shaft.
fn fresh_share(frames: u32, seconds: Option<f32>) -> f32 {
    let dt = seconds.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0 / 60.0);
    let retain = (1.0 - FRESH).powf((dt * 60.0).clamp(0.25, 6.0));
    (1.0 / frames.max(1) as f32).max(1.0 - retain)
}

/// When a light of the surroundings changes by a larger part of itself in a frame, as in a flash, the history counts for no more
/// than so many frames. A flash of 0.2 s would be over before a longer one has seen it.
const STEP: f32 = 0.05;
const AFTER_STEP: u32 = 2;
/// When the light outdoors falls to less than this part of itself in a frame, as from a storm by day to a night, nothing is kept. A
/// day is some 30,000 times as bright, and what the mean still has of it would outshine the night for 250 frames.
const NIGHTFALL: f32 = 0.01;

const fn written(binding: u32) -> BindGroupLayoutEntry {
    let ty = horizon_gpu::BindingType::StorageTexture {
        access: horizon_gpu::StorageTextureAccess::WriteOnly,
        format: HDR_FORMAT,
        view_dimension: DEEP,
    };
    BindGroupLayoutEntry { binding, visibility: C, ty, count: None }
}

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_fog_light",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: SHADER,
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                uniform::<GpuEnvironment>(1, C),
                uniform::<GpuFroxelView>(2, C),
                uniform::<GpuFogView>(3, C),
                uniform::<GpuSkyLight>(4, C),
                filtering(5, C),
                texture_smooth(6, C, DEEP),
                written(7),
                texture_load(9, C),
                texture_load(10, C),
            ],
            &probe_bindings(C),
            &[storage(0, C), storage(1, C)],
            &sample_bindings(C),
        ],
    },
    PassDesc {
        entry: "cs_fog_sum",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 0,
        shader: SHADER,
        groups: &[&[
            uniform::<GpuView>(0, C),
            uniform::<GpuEnvironment>(1, C),
            uniform::<GpuFroxelView>(2, C),
            texture_smooth(6, C, DEEP),
            written(7),
        ]],
    },
    PassDesc {
        entry: "vs_fog",
        also: &["fs_fog"],
        kind: PassKind::Draw,
        max_storage: 0,
        shader: SHADER,
        groups: &[&[
            uniform::<GpuView>(0, F),
            uniform::<GpuEnvironment>(1, F),
            uniform::<GpuFroxelView>(2, F),
            filtering(5, F),
            texture_smooth(6, F, DEEP),
            texture_depth(8, F),
        ]],
    },
];
const LIGHT: usize = 0;
const SUM: usize = 1;
const DRAW: usize = 2;

/// `FogView` in fog.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuFogView {
    before: [[f32; 4]; 4],
    moved: [f32; 3],
    fresh: f32,
    jitter: [f32; 3],
    gi: u32,
    tan_before: [f32; 2],
    skips: u32,
    shafts: f32,
    places: places::Places,
}

/// Pipelines, and what stands in for probes where there are none. Made when the first fog is seen.
struct Tools {
    layouts: [Vec<horizon_gpu::BindGroupLayout>; 3],
    light: horizon_gpu::ComputePipeline,
    sum: horizon_gpu::ComputePipeline,
    draw: horizon_gpu::RenderPipeline,
    no_probes: horizon_gpu::BindGroup,
}

impl Tools {
    fn new(gpu: &Gpu, sampler: &horizon_gpu::Sampler) -> Self {
        let layouts = [LIGHT, SUM, DRAW].map(|at| PASSES[at].bind_group_layouts(&gpu.device));
        let compute = |at: usize| {
            let pass = &PASSES[at];
            let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some(pass.entry),
                source: horizon_gpu::ShaderSource::Wgsl(pass.source().into()),
            });
            // It looks only once for each place in the air, so there is no second pipeline without plants.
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
        let (everywhere, lost) = (horizon_gpu::CompareFunction::Always, horizon_gpu::BlendFactor::OneMinusSrcAlpha);
        let module = gpu.device.create_shader_module(PASSES[DRAW].module());
        let draw = || over_hdr(gpu, &PASSES[DRAW], &module, &layouts[DRAW], everywhere, lost, &[]);
        let ([light, sum], draw) = join(|| array_at_once(|at| compute([LIGHT, SUM][at])), draw);
        Self {
            no_probes: crate::gi::nobody(gpu, &layouts[LIGHT][1], sampler),
            light,
            sum,
            draw,
            layouts,
        }
    }
}

struct Groups {
    /// The generations of the scene, the view and the sky, and those of the probes.
    made_for: ([u64; 3], Option<[u64; 3]>),
    /// By the volume that the light goes to.
    light: [horizon_gpu::BindGroup; 2],
    sum: [horizon_gpu::BindGroup; 2],
    probes: Option<horizon_gpu::BindGroup>,
    lamps: horizon_gpu::BindGroup,
    shadows: horizon_gpu::BindGroup,
    draw: [horizon_gpu::BindGroup; 2],
}

struct ViewState {
    inputs: Input,
    size: [u32; 3],
    /// One gets the light of this frame. The other has that of the frame before, and once that was read it gets the sum.
    volumes: [horizon_gpu::TextureView; 2],
    groups: Option<Groups>,
    /// The last frame with fog, its froxels and its camera.
    last: Option<(u32, GpuFroxelView, Vec3, f64)>,
    /// Frames that the history holds.
    length: u32,
    /// Whether it was made with [`FOG_BEHIND`], which keeps it in another way.
    skips: bool,
    automatic_mist: bool,
    /// The light of the surroundings in the last frame.
    factors: Factors,
}

impl ViewState {
    fn new(gpu: &Gpu, size: [u32; 3]) -> Self {
        let volume = |label| {
            let [width, height, depth_or_array_layers] = size;
            let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                label: Some(label),
                size: horizon_gpu::Extent3d { width, height, depth_or_array_layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: horizon_gpu::TextureDimension::D3,
                format: HDR_FORMAT,
                usage: horizon_gpu::TextureUsages::STORAGE_BINDING
                    | horizon_gpu::TextureUsages::TEXTURE_BINDING
                    // A test looks into it.
                    | if cfg!(test) { horizon_gpu::TextureUsages::COPY_SRC } else { horizon_gpu::TextureUsages::empty() },
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            texture.create_view(&Default::default())
        };
        Self {
            inputs: Input::of::<GpuFogView>(gpu),
            size,
            volumes: [volume("fog 0"), volume("fog 1")],
            groups: None,
            last: None,
            length: 0,
            skips: false,
            automatic_mist: false,
            factors: Factors::ONE,
        }
    }

    fn groups(&self, ctx: &FrameContext<'_>, tools: &Tools, gi: &Gi, made_for: ([u64; 3], Option<[u64; 3]>)) -> Groups {
        use BindingResource::{Sampler, TextureView};
        let (gpu, scene) = (ctx.gpu, &*ctx.scene);
        let base = [
            (0, ctx.targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
        ];
        let light = [0, 1].map(|to: usize| {
            let mut all = base.to_vec();
            all.extend([
                (3, self.inputs.binding()),
                (4, scene.sky.light.as_entire_binding()),
                (5, Sampler(&scene.sky.sampler)),
                (6, TextureView(&self.volumes[1 - to])),
                (7, TextureView(&self.volumes[to])),
                (9, TextureView(&ctx.targets.hzb.view)),
                // A zero cover reach skips the lookup entirely. Reuse a
                // compatible read-only binding in dry, uncovered scenes.
                (10, TextureView(scene.cover.view().unwrap_or(&ctx.targets.hzb.view))),
            ]);
            bind(gpu, "light in the fog", &tools.layouts[LIGHT][0], &all)
        });
        let sum = [0, 1].map(|to: usize| {
            let mut all = base.to_vec();
            all.extend([(6, TextureView(&self.volumes[to])), (7, TextureView(&self.volumes[1 - to]))]);
            bind(gpu, "sum of the fog", &tools.layouts[SUM][0], &all)
        });
        let draw = [0, 1].map(|to: usize| {
            let mut all = base.to_vec();
            all.extend([
                (5, Sampler(&scene.sky.sampler)),
                (6, TextureView(&self.volumes[1 - to])),
                (8, TextureView(&ctx.targets.depth.view)),
            ]);
            bind(gpu, "fog", &tools.layouts[DRAW][0], &all)
        });
        let lamps = [(0, scene.lights.as_entire_binding()), (1, scene.light_masks.as_entire_binding())];
        Groups {
            made_for,
            light,
            sum,
            probes: gi.lent(ctx.view_index).map(|(_, all)| bind(gpu, "probes in the fog", &tools.layouts[LIGHT][1], &all)),
            lamps: bind(gpu, "lamps in the fog", &tools.layouts[LIGHT][2], &lamps),
            shadows: gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("shadows in the fog"),
                layout: &tools.layouts[LIGHT][3],
                entries: &sample_entries(scene),
            }),
            draw,
        }
    }
}

/// The place in a froxel that a frame asks, from -0.5 to 0.5 each way.
fn jitter(frame: u32) -> [f32; 3] {
    let within = |base: u32| {
        let (mut left, mut part, mut sum) = (frame % 16 + 1, 1.0, 0.0);
        while left > 0 {
            part /= base as f32;
            sum += part * (left % base) as f32;
            left /= base;
        }
        sum - 0.5
    };
    [within(2), within(3), within(5)]
}

pub struct Fog {
    tools: Late<Tools>,
    views: Vec<Option<ViewState>>,
}

impl Fog {
    pub fn new(_gpu: &Gpu) -> Self {
        Self { tools: Late::default(), views: vec![] }
    }

    /// The pipelines, ahead of the first frame, if it has fog or `always`.
    pub fn make(&mut self, gpu: &Gpu, sampler: &horizon_gpu::Sampler, world: &RenderWorld3D, first: First) {
        self.tools.prepare(first.needs_or_may(places::needed(world)), || Tools::new(gpu, sampler));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu, sampler: &horizon_gpu::Sampler) {
        let sampler = sampler.clone();
        self.tools.ahead(gpu, move |gpu| Tools::new(gpu, &sampler));
    }

    #[cfg(test)]
    pub fn is_there(&self) -> bool {
        self.tools.is_there()
    }
    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.tools.is_made()
    }

    pub fn is_making(&self) -> bool {
        self.tools.is_making()
    }

    /// Leaves `ViewResources::fog` and lays it over the HDR colour.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, gi: &Gi) {
        self.views.resize_with(view_slots(ctx), || None);
        let slot = &mut self.views[ctx.view_index];
        let settings = &ctx.view.settings;
        let compare = settings.vegetation.is_some() && settings.landscape_light != crate::LandscapeLight::Basic
            && !crate::trial::VALLEY_HAZE.on() && ctx.world.fog_volumes.is_empty();
        if ctx.targets.capture || !crate::trial::AIR_PASS.on() || compare
            || (!places::needed(ctx.world) && ctx.environment().fog_density <= 0.0)
        {
            if slot.take().is_some() {
                ctx.targets.no_fog(ctx.gpu);
            }
            return;
        }
        let now = froxel_view(ctx.view, ctx.targets.size, ctx.scene.lamps.now(ctx.world).len() as u32);
        let camera = ctx.view.camera.position;
        let places = places::collect(ctx.world, camera, &now);
        if ctx.environment().fog_density <= 0.0 && places.empty(ctx.world) {
            if slot.take().is_some() {
                ctx.targets.no_fog(ctx.gpu);
            }
            return;
        }
        let sampler = ctx.scene.sky.sampler.clone();
        let Some(tools) = self.tools.get(ctx.gpu, move |gpu| Tools::new(gpu, &sampler)) else { return };
        let mut size = settings.fog_size.map(|side| side.clamp(SIZES[0], SIZES[1]));
        if settings.vegetation.is_some() && settings.landscape_light == crate::LandscapeLight::Quality {
            // The same depth range as cinematic, at fewer samples.
            size = [size[0].min(96), size[1].min(54), size[2].min(40)];
        }
        if slot.as_ref().is_some_and(|state| state.size != size) {
            *slot = None;
        }
        let state = slot.get_or_insert_with(|| ViewState::new(ctx.gpu, size));
        let [even, odd] = &state.volumes;
        if ctx.targets.fog != [odd.clone(), even.clone()] {
            ctx.targets.fog = [odd.clone(), even.clone()];
            ctx.targets.changed();
        }
        let generations = [ctx.scene.generation(), ctx.targets.generation(), ctx.scene.sky.generation()];
        let made_for = (generations, gi.lent(ctx.view_index).map(|(made_for, _)| made_for));
        if state.groups.as_ref().is_none_or(|g| g.made_for != made_for) {
            state.groups = Some(state.groups(ctx, tools, gi, made_for));
        }
        let Some(groups) = &state.groups else { return };

        let last = state.last.filter(|(frame, ..)| !ctx.view.cut && ctx.frame.wrapping_sub(*frame) == 1);
        state.length = if last.is_some() { (state.length + 1).min(1000) } else { 0 };
        let skips = FOG_BEHIND.on();
        let mist = crate::trial::AUTO_MIST.on();
        let changed = std::mem::replace(&mut state.automatic_mist, mist) != mist;
        if std::mem::replace(&mut state.skips, skips) != skips || changed {
            state.length = 0;
        }
        let factors = Factors::of(ctx.environment(), ctx.shares());
        let before = std::mem::replace(&mut state.factors, factors);
        if factors.outdoors() < before.outdoors() * NIGHTFALL {
            state.length = 0;
        } else if factors.is_apart(&before, STEP) {
            state.length = state.length.min(AFTER_STEP);
        }
        let (_, before, from, time) = last.unwrap_or((0, now, camera, ctx.world.seconds));
        let elapsed = ctx.view.seconds.or(Some((ctx.world.seconds - time) as f32));
        state.last = Some((ctx.frame, now, camera, ctx.world.seconds));
        let inputs = GpuFogView {
            before: before.view,
            moved: (camera - from).into(),
            // Nothing is kept of the first frame. The sun has no shadows in it yet, and shone through every roof for seconds.
            fresh: fresh_share(state.length, elapsed),
            jitter: jitter(ctx.frame),
            gi: ctx.environment().gi_mode.min(ctx.view.settings.gi as u32),
            tan_before: before.tan_half,
            skips: skips.into(),
            shafts: ctx.world.fog_shafts.filter(|x| x.is_finite()).unwrap_or(1.0).clamp(0.0, 2.0),
            places,
        };
        state.inputs.write(0, bytemuck::bytes_of(&inputs));

        let to = (ctx.frame & 1) as usize;
        let pass = ctx.encoder.compute("fog");
        pass.set_pipeline(&tools.light);
        pass.set_bind_group(0, &groups.light[to], &[]);
        pass.set_bind_group(1, groups.probes.as_ref().unwrap_or(&tools.no_probes), &[]);
        pass.set_bind_group(2, &groups.lamps, &[]);
        pass.set_bind_group(3, &groups.shadows, &[]);
        let [width, height, depth] = size;
        pass.dispatch_workgroups(width.div_ceil(4), height.div_ceil(4), depth.div_ceil(4));
        ctx.part("fog: light");
        let pass = ctx.encoder.compute("fog integration");
        pass.set_pipeline(&tools.sum);
        pass.set_bind_group(0, &groups.sum[to], &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        ctx.part("fog: integrate");
        let pass = ctx.encoder.over_hdr(ctx.targets, "fog");
        pass.set_pipeline(&tools.draw);
        pass.set_bind_group(0, &groups.draw[to], &[]);
        pass.draw(0..3, 0..1);
        ctx.part("fog: draw");
    }
}
