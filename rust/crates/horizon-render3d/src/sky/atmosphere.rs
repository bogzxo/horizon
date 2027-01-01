//! The tables of the sky, and the numbers lighting takes from them.

use std::sync::{Arc, OnceLock};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_nanite::gpu::{GpuEnvironment, GpuView, SKY_ATMOSPHERE, SKY_COLOR, SKY_COLOR_SHIFT, SUN_IS_MOON};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess, TextureViewDimension};

use super::{SKY_LIGHT, TABLE_FORMAT, bind, filtering, texture_smooth};
use crate::at_once::at_once;
use crate::{LightShares, Projection3D};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::Gpu;
use crate::shaders::COMMON;

const C: ShaderStages = ShaderStages::COMPUTE;
const ATMOSPHERE: &str = include_str!("atmosphere.wgsl");

const TRANSMITTANCE_SIZE: [u32; 2] = [256, 64];
const SCATTERED_SIZE: [u32; 2] = [32, 32];
const SKY_VIEW_SIZE: [u32; 2] = [192, 108];
const AIR_SIZE: u32 = 32;
const SKY_MAP_SIZE: u32 = 64;
const SKY_MAP_LEVELS: u32 = 6;

/// `SkyLight` in light.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuSkyLight {
    /// Lux that arrive at the camera across the sun's direction, after the air.
    pub sun: [f32; 3],
    /// `SKY_*`
    pub mode: u32,
    /// Light that leaves the ground below the horizon, in candela a square metre.
    pub ground: [f32; 3],
    /// Kilometres.
    pub altitude: f32,
    /// Lux of the sun above the atmosphere.
    pub outer: [f32; 3],
    /// The streamed daylight curve was used for this sky and its irradiance.
    pub landscape: u32,
    /// What `sky_irradiance` turns into lux for any normal.
    pub sh: [[f32; 4]; 9],
}

/// `SkyInputs` in atmosphere.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct SkyInputs {
    to_sun: [f32; 3],
    altitude: f32,
    sun_color: [f32; 3],
    intensity: f32,
    sin_radius: f32,
    /// Of the [`LightShares`].
    sky: [f32; 3],
    sun: [f32; 3],
    /// How closed clouds have it, from 0 to 1.
    closed: f32,
    // Include this in the cache key. A trial change updates the sky and its
    // reflections together, while the transmittance tables remain valid.
    landscape: u32,
    daylight: u32,
    pad: [u32; 2],
}

impl SkyInputs {
    /// The ground is at y = 0. Steps of 1% in height can't be seen, and a camera that walks keeps the tables.
    fn new(environment: &GpuEnvironment, shares: &LightShares, closed: f32, camera_y: f32) -> Self {
        let height = (camera_y * 0.001).clamp(0.005, 99.0);
        let cos = environment.sun_cos_radius.clamp(0.0, 1.0);
        Self {
            to_sun: (-Vec3::from(environment.sun_direction)).normalize_or(Vec3::Y).into(),
            altitude: ((height.ln() * 100.0).round() * 0.01).exp(),
            sun_color: environment.sun_color,
            intensity: environment.sky_intensity,
            sin_radius: (1.0 - cos * cos).sqrt(),
            sky: shares.sky.map(|share| share.max(0.0)),
            sun: shares.sun.map(|share| share.max(0.0)),
            // As coarse as the shares, so that a sky that hardly changes keeps its tables.
            closed: (closed * 512.0).round() / 512.0,
            landscape: 0,
            daylight: 0,
            pad: [0; 2],
        }
    }
}

/// Variants of a sky at most, and more than the generations that a sky has itself.
pub(crate) const VARIANTS: u64 = 8;

/// The maps of the sky, for every pass that wants to know its light. `light.wgsl` has the functions that read them.
/// Cheap to clone.
///
/// Without an atmosphere every map is a single texel: the sky's colour, or black where there is no sky, and air that
/// takes nothing away. So a reader needs no special case.
#[derive(Clone)]
pub struct SkyMaps {
    generation: u64,
    /// The share of the sun's light that gets to a height, by the angle to it. White without an atmosphere.
    pub transmittance: horizon_gpu::TextureView,
    /// Light by direction, see `sky_view_place`. Alpha is how much of `GpuSkyLight::ground` arrives with it.
    pub sky_view: horizon_gpu::TextureView,
    /// The air before every point of the current view, a volume that `air_before` reads.
    pub air: horizon_gpu::TextureView,
    /// The sky and the ground by direction, see `sky_map_place`, blurred for rough surfaces in its lower levels.
    pub sky_map: horizon_gpu::TextureView,
    /// One [`GpuSkyLight`], a uniform.
    pub light: horizon_gpu::Buffer,
    /// Linear, and clamped at the edges.
    pub sampler: horizon_gpu::Sampler,
}

impl SkyMaps {
    /// Of a world without a sky or a sun.
    pub fn empty(gpu: &Gpu) -> Self {
        let texel = |label, dimension| {
            table(gpu, label, [1, 1, 1], 1, dimension, horizon_gpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default())
        };
        let light = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("sky light"),
            size: size_of::<GpuSkyLight>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM
                | horizon_gpu::BufferUsages::STORAGE
                | horizon_gpu::BufferUsages::COPY_DST
                | horizon_gpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self {
            generation: 0,
            transmittance: texel("no transmittance", horizon_gpu::TextureDimension::D2),
            sky_view: texel("plain sky view", horizon_gpu::TextureDimension::D2),
            air: table(gpu, "no air", [1, 1, 1], 1, horizon_gpu::TextureDimension::D3, horizon_gpu::TextureUsages::empty())
                .create_view(&Default::default()),
            sky_map: texel("plain sky map", horizon_gpu::TextureDimension::D2),
            light,
            sampler: linear_sampler(gpu),
        }
    }

    /// A bind group has to be made again when this changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// This sky with the numbers of `other`, whose map is black, in place of its own map if it is `dark`. `number` is below
    /// [`VARIANTS`] and tells it from others of the same sky.
    pub(crate) fn variant(&self, number: u64, other: &Self, dark: bool) -> Self {
        let map = if dark { &other.sky_map } else { &self.sky_map };
        let generation = (self.generation + 1) * VARIANTS + number;
        Self { generation, light: other.light.clone(), sky_map: map.clone(), ..self.clone() }
    }

    /// Makes the single texels one colour. Their transmittance becomes white.
    fn fill(&self, encoder: &mut horizon_gpu::CommandEncoder, [r, g, b]: [f32; 3]) {
        let sky = horizon_gpu::Color { r: r.into(), g: g.into(), b: b.into(), a: 0.0 };
        for (view, color) in [(&self.sky_view, sky), (&self.sky_map, sky), (&self.transmittance, horizon_gpu::Color::WHITE)] {
            encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("plain sky"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(color), store: horizon_gpu::StoreOp::Store },
                })],
                ..Default::default()
            });
        }
    }
}

pub(crate) fn linear_sampler(gpu: &Gpu) -> horizon_gpu::Sampler {
    gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
        label: Some("linear"),
        mag_filter: horizon_gpu::FilterMode::Linear,
        min_filter: horizon_gpu::FilterMode::Linear,
        mipmap_filter: horizon_gpu::MipmapFilterMode::Linear,
        ..Default::default()
    })
}

fn table(
    gpu: &Gpu,
    label: &str,
    [width, height, depth_or_array_layers]: [u32; 3],
    mip_level_count: u32,
    dimension: horizon_gpu::TextureDimension,
    usage: horizon_gpu::TextureUsages,
) -> horizon_gpu::Texture {
    gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width, height, depth_or_array_layers },
        mip_level_count,
        sample_count: 1,
        dimension,
        format: TABLE_FORMAT,
        usage: usage | horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[test]
fn streamed_daylight_buffers_match_the_atmosphere_shader() {
    let source = TABLES[SKY_VIEW].source();
    let module = horizon_gpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    for (name, size, offset) in [
        ("SkyInputs", size_of::<SkyInputs>(), std::mem::offset_of!(SkyInputs, landscape)),
        ("SkyLight", size_of::<GpuSkyLight>(), std::mem::offset_of!(GpuSkyLight, landscape)),
    ] {
        let (_, ty) = module.types.iter().find(|(_, ty)| ty.name.as_deref() == Some(name)).unwrap();
        let horizon_gpu::naga::TypeInner::Struct { members, span } = &ty.inner else { panic!("{name}") };
        let flag = members.iter().find(|member| member.name.as_deref() == Some("landscape")).unwrap();
        assert_eq!((*span as usize, flag.offset as usize), (size, offset), "{name}");
    }
}

const INPUTS: BindGroupLayoutEntry = uniform::<SkyInputs>(0, C);
const SMOOTH: BindGroupLayoutEntry = filtering(1, C);
const fn seen(binding: u32) -> BindGroupLayoutEntry {
    texture_smooth(binding, C, TextureViewDimension::D2)
}
const fn written(binding: u32, view_dimension: TextureViewDimension) -> BindGroupLayoutEntry {
    let ty = horizon_gpu::BindingType::StorageTexture {
        access: StorageTextureAccess::WriteOnly,
        format: TABLE_FORMAT,
        view_dimension,
    };
    BindGroupLayoutEntry { binding, visibility: C, ty, count: None }
}
const MAP_OUT: &[BindGroupLayoutEntry] = &[written(0, TextureViewDimension::D2)];

const fn stage(entry: &'static str, groups: &'static [&'static [BindGroupLayoutEntry]]) -> PassDesc {
    PassDesc { entry, also: &[], kind: PassKind::Compute, max_storage: 1, shader: &[COMMON, SKY_LIGHT, ATMOSPHERE], groups }
}

const TRANSMITTANCE: usize = 0;
const SCATTERED: usize = 1;
const SKY_VIEW: usize = 2;
const LIGHT: usize = 3;
const SKY_MAP: usize = 4;
const BLUR: usize = 5;
const AIR: usize = 6;

pub(super) const TABLES: [PassDesc; 7] = [
    stage("cs_transmittance", &[&[], MAP_OUT]),
    stage("cs_scattered", &[&[INPUTS, SMOOTH, seen(2)], MAP_OUT]),
    stage("cs_sky_view", &[&[INPUTS, SMOOTH, seen(2), seen(3)], MAP_OUT]),
    stage("cs_sky_light", &[&[INPUTS, SMOOTH, seen(2), seen(4)], &[storage_mut(2, C)]]),
    stage("cs_sky_map", &[&[INPUTS, SMOOTH, seen(4), uniform::<GpuSkyLight>(5, C)], MAP_OUT]),
    stage("cs_sky_blur", &[&[SMOOTH, seen(6)], MAP_OUT]),
    stage(
        "cs_air",
        &[&[INPUTS, SMOOTH, seen(2), seen(3), uniform::<GpuView>(7, C)], &[written(1, TextureViewDimension::D3)]],
    ),
];

/// Bind groups of one view, which has inputs of its own because its camera has a height of its own.
struct ViewGroups {
    generation: u64,
    inputs: Input,
    /// By stage.
    groups: Vec<horizon_gpu::BindGroup>,
}

/// By place in [`TABLES`].
struct Stages {
    pipelines: Vec<horizon_gpu::ComputePipeline>,
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
}

impl Stages {
    fn new(gpu: &Gpu) -> Self {
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("atmosphere.wgsl"),
            source: horizon_gpu::ShaderSource::Wgsl(TABLES[0].source().into()),
        });
        let layouts: Vec<_> = TABLES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let pipelines = at_once(TABLES.len(), |at| {
            let (pass, layouts) = (&TABLES[at], &layouts[at]);
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        });
        Self { pipelines, layouts }
    }
}

/// What an atmosphere needs beyond the maps it fills. Made when the first world with one is drawn.
struct Tables {
    maps: SkyMaps,
    stages: Arc<OnceLock<Stages>>,
    scattered: horizon_gpu::TextureView,
    /// The sharp level of the sky map.
    sharp: horizon_gpu::TextureView,
    /// By stage, and for the blur by level.
    outputs: Vec<Vec<horizon_gpu::BindGroup>>,
    views: Vec<Option<ViewGroups>>,
    /// Whether the tables that never change are there.
    made: bool,
}

impl Tables {
    fn new(gpu: &Gpu, plain: &SkyMaps, stages: &Arc<OnceLock<Stages>>) -> Self {
        let layouts = &stages.get_or_init(|| Stages::new(gpu)).layouts;
        let written = horizon_gpu::TextureUsages::STORAGE_BINDING;
        let flat = |label, [width, height]: [u32; 2], mips| {
            table(gpu, label, [width, height, 1], mips, horizon_gpu::TextureDimension::D2, written)
        };
        let whole = |texture: &horizon_gpu::Texture| texture.create_view(&Default::default());
        let sky_map = flat("sky map", [SKY_MAP_SIZE; 2], SKY_MAP_LEVELS);
        let levels: Vec<_> = (0..SKY_MAP_LEVELS)
            .map(|level| {
                sky_map.create_view(&horizon_gpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let maps = SkyMaps {
            generation: plain.generation + 1,
            transmittance: whole(&flat("transmittance", TRANSMITTANCE_SIZE, 1)),
            sky_view: whole(&flat("sky view", SKY_VIEW_SIZE, 1)),
            air: whole(&table(gpu, "aerial perspective", [AIR_SIZE; 3], 1, horizon_gpu::TextureDimension::D3, written)),
            sky_map: whole(&sky_map),
            ..plain.clone()
        };
        let scattered = whole(&flat("light scattered again", SCATTERED_SIZE, 1));
        let to = |stage: usize, binding: u32, view: &horizon_gpu::TextureView| {
            bind(gpu, "sky output", &layouts[stage][1], &[(binding, BindingResource::TextureView(view))])
        };
        let outputs = vec![
            vec![to(TRANSMITTANCE, 0, &maps.transmittance)],
            vec![to(SCATTERED, 0, &scattered)],
            vec![to(SKY_VIEW, 0, &maps.sky_view)],
            vec![bind(gpu, "sky output", &layouts[LIGHT][1], &[(2, maps.light.as_entire_binding())])],
            vec![to(SKY_MAP, 0, &levels[0])],
            levels[1..].iter().map(|level| to(BLUR, 0, level)).collect(),
            vec![to(AIR, 1, &maps.air)],
        ];
        let sharp = levels[0].clone();
        Self { maps, stages: stages.clone(), scattered, sharp, outputs, views: vec![], made: false }
    }

    fn stages(&self) -> &Stages {
        self.stages.get().expect("the tables were made with them")
    }

    fn view_groups(&self, ctx: &FrameContext<'_>) -> ViewGroups {
        let gpu = ctx.gpu;
        let layouts = &self.stages().layouts;
        let inputs = Input::of::<SkyInputs>(gpu);
        let maps = &self.maps;
        let seen = |binding, view| (binding, BindingResource::TextureView(view));
        let start = [(0, inputs.binding()), (1, BindingResource::Sampler(&maps.sampler))];
        let transmittance = seen(2, &maps.transmittance);
        let scattered = seen(3, &self.scattered);
        let sky_view = seen(4, &maps.sky_view);
        let more: [&[_]; 7] = [
            &[],
            std::slice::from_ref(&transmittance),
            &[transmittance.clone(), scattered.clone()],
            &[transmittance.clone(), sky_view.clone()],
            &[sky_view, (5, maps.light.as_entire_binding())],
            &[seen(6, &self.sharp)],
            &[transmittance.clone(), scattered, (7, ctx.targets.uniform.as_entire_binding())],
        ];
        let groups = more.iter().enumerate().map(|(stage, more)| {
            let start = match stage {
                TRANSMITTANCE => &[][..],
                BLUR => &start[1..],
                _ => &start[..],
            };
            bind(gpu, "sky", &layouts[stage][0], &[start, more].concat())
        });
        let groups = groups.collect();
        ViewGroups { generation: ctx.targets.generation(), inputs, groups }
    }
}

/// What the maps hold.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Nothing,
    /// One colour, and the sun as it is.
    Plain([f32; 3], [f32; 3]),
    Atmosphere(SkyInputs),
}

/// Fills [`SkyMaps`]. It belongs to [`Light`](crate::light::Light), whose first step comes before everything that
/// reads them.
pub struct Atmosphere {
    plain: SkyMaps,
    /// Another atmosphere has the same ones.
    stages: Arc<OnceLock<Stages>>,
    tables: Option<Tables>,
    held: Held,
}

impl Atmosphere {
    pub fn new(gpu: &Gpu) -> Self {
        Self { plain: SkyMaps::empty(gpu), stages: Default::default(), tables: None, held: Held::Nothing }
    }

    /// Another one beside the first, whose maps are others. The faces of the light probes have one with a sun of a fixed strength,
    /// or both skies would be made anew in every frame. Whichever comes first compiles for both.
    pub fn second(gpu: &Gpu, first: &Self) -> Self {
        Self { plain: SkyMaps { generation: 2, ..SkyMaps::empty(gpu) }, stages: first.stages.clone(), ..Self::new(gpu) }
    }

    /// The tables, ahead of the first frame with a sky.
    pub fn make(&mut self, gpu: &Gpu) {
        self.tables.get_or_insert_with(|| Tables::new(gpu, &self.plain, &self.stages));
    }

    /// Makes `SceneResources::sky` right for the view. The tables are made again only if the sun, the sky's
    /// strength, the shares of their light or the camera's height changed. The air is made in every frame, because it belongs to the screen.
    pub fn update(&mut self, ctx: &mut FrameContext<'_>) {
        let (environment, shares) = (*ctx.environment(), *ctx.shares());
        if environment.flags & 3 != SKY_ATMOSPHERE {
            let sky = if environment.flags & 3 == SKY_COLOR {
                let bytes = (environment.flags >> SKY_COLOR_SHIFT).to_le_bytes();
                [0, 1, 2].map(|i| (f32::from(bytes[i]) / 255.0 * environment.sky_intensity * shares.sky[i].max(0.0)).min(60_000.0))
            } else {
                [0.0; 3]
            };
            let sun = shares.on(&environment).sun_color;
            let wanted = Held::Plain(sky, sun);
            if self.held != wanted {
                self.held = wanted;
                self.plain.fill(&mut ctx.encoder, sky);
                let light = GpuSkyLight { mode: environment.flags & 3, ..plain_light(sky, sun) };
                write(ctx, &self.plain.light, bytemuck::bytes_of(&light));
            }
            hand_over(ctx, &self.plain);
            return;
        }

        let tables = self.tables.get_or_insert_with(|| Tables::new(ctx.gpu, &self.plain, &self.stages));
        tables.views.resize_with(view_slots(ctx), || None);
        if tables.views[ctx.view_index].as_ref().is_none_or(|v| v.generation != ctx.targets.generation()) {
            tables.views[ctx.view_index] = Some(tables.view_groups(ctx));
        }
        let Some(view) = &tables.views[ctx.view_index] else { return };
        let mut inputs = SkyInputs::new(&environment, &shares, ctx.closed(), ctx.view.camera.position.y);
        let settings = &ctx.view.settings;
        let day = settings.vegetation.is_some() && settings.landscape_light != crate::LandscapeLight::Basic
            && environment.flags & SUN_IS_MOON == 0;
        inputs.landscape = u32::from(day && crate::trial::CLOUD_LIGHT.on());
        inputs.daylight = u32::from(day);
        // The faces of a cube take the sky as the last view had it, or both would make it anew in every frame.
        if let Held::Atmosphere(held) = self.held
            && ctx.targets.capture
            && held == (SkyInputs { altitude: held.altitude, ..inputs })
        {
            inputs = held;
        }
        ctx.give(&view.inputs, bytemuck::bytes_of(&inputs));

        let made = std::mem::replace(&mut tables.made, true);
        let pass = ctx.encoder.compute("sky");
        let pipelines = &tables.stages().pipelines;
        let mut run = |stage: usize, output: usize, [x, y]: [u32; 2]| {
            pass.set_pipeline(&pipelines[stage]);
            pass.set_bind_group(0, &view.groups[stage], &[]);
            pass.set_bind_group(1, &tables.outputs[stage][output], &[]);
            pass.dispatch_workgroups(x, y, 1);
        };
        let groups = |size: [u32; 2]| size.map(|v| v.div_ceil(8));
        if !made {
            run(TRANSMITTANCE, 0, groups(TRANSMITTANCE_SIZE));
            run(SCATTERED, 0, groups(SCATTERED_SIZE));
        }
        if self.held != Held::Atmosphere(inputs) {
            self.held = Held::Atmosphere(inputs);
            run(SKY_VIEW, 0, groups(SKY_VIEW_SIZE));
            run(LIGHT, 0, [1, 1]);
            run(SKY_MAP, 0, groups([SKY_MAP_SIZE; 2]));
            for level in 1..SKY_MAP_LEVELS {
                run(BLUR, level as usize - 1, groups([SKY_MAP_SIZE >> level; 2]));
            }
        }
        // An orthographic view has no eye that the air could lie before.
        if matches!(ctx.view.camera.projection, Projection3D::Perspective { .. }) && !ctx.targets.capture {
            run(AIR, 0, groups([AIR_SIZE; 2]));
        }
        hand_over(ctx, &tables.maps);
    }
}

/// Puts bytes into a buffer at this place of the frame. `Queue::write_buffer` would do it before the whole frame.
fn write(ctx: &mut FrameContext<'_>, buffer: &horizon_gpu::Buffer, bytes: &[u8]) {
    let size = bytes.len() as u64;
    let staging = ctx.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("sky light upload"),
        size,
        usage: horizon_gpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    // It is mapped from the start, so this can't fail.
    if let Ok(mut range) = staging.slice(..).get_mapped_range_mut() {
        range.copy_from_slice(bytes);
    }
    staging.unmap();
    ctx.encoder.copy_buffer_to_buffer(&staging, 0, buffer, 0, size);
}

fn hand_over(ctx: &mut FrameContext<'_>, maps: &SkyMaps) {
    ctx.scene.sky = maps.clone();
}

/// A sky of one colour all round, and a sun that nothing dims.
fn plain_light(sky: [f32; 3], sun: [f32; 3]) -> GpuSkyLight {
    let mut light = GpuSkyLight { sun, outer: sun, altitude: 0.005, ..Zeroable::zeroed() };
    let [r, g, b] = sky.map(|v| v * std::f32::consts::PI);
    light.sh[0] = [r, g, b, 0.0];
    light
}
