//! Path traced 2D lighting by radiance cascades, the C# `PathTracedLighting2D` and its shaders
//! `gi_radiance`, `gi_cascade` and `gi_resolve`.
//!
//! Every pixel looks in every direction for what lights it: walls and sprites that throw the light
//! of the lamps back, and whatever glows by itself. Looking that far from every pixel is not
//! affordable, so the picture is traced at a share of its size by a stack of probe grids. The
//! nearest has a probe every few pixels with a handful of short rays, each one above has a quarter
//! of the probes, four times the rays and an interval four times as long that starts where the one
//! below stops. A ray that hits nothing goes on in the four rays above it, so the grids are worked
//! out from the top down and the nearest one ends up knowing everything out to the edge.
//!
//! What a ray needs to know of a frame is worked out once: how far the nearest solid or glowing
//! pixel is (a jump flood over the small picture, where C# keeps a distance field) and what that
//! pixel throws back. The light a surface got last frame counts towards what it throws back in this
//! one, which is how light bounces more than once.
//!
//! The last pass lays the frame over the ones before it, where the camera has moved them to. The
//! rays turn a little every frame, so a few frames together have looked everywhere.

use glam::Vec2;
use horizon_core::Rect;

/// How the light of a frame is found, C# `DeferredRenderer2D.LightingMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LightingMode {
    /// Straight from the lamps, with their shadows, over an even ambient light.
    #[default]
    Direct,
    /// The lamps and everything their light bounces off, see [`PathTracing2D`].
    PathTraced,
}

/// The settings of the path traced light. The defaults are the ones of C#.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathTracing2D {
    /// How big the traced picture is against the lit one, 0.1 to 1.
    pub scale: f32,
    /// Pixels of the traced picture between the probes of the nearest grid.
    pub probe_spacing: u32,
    /// How many pixels the rays of the nearest grid reach. Every grid above reaches four times
    /// as far as the one below it.
    pub base_interval: f32,
    /// The most grids there are. As many as the picture needs are used.
    pub max_cascades: u32,
    /// Rays of a probe of the nearest grid: 4, 16 or 64, the nearest of them is used.
    pub rays: u32,
    /// How often light is thrown back before it is lost. 0 leaves only what glows by itself,
    /// 1 is the light of the lamps off the first wall.
    pub bounces: u32,
    /// How much of the light that falls on a wall it throws back, below 1.
    pub bounce: f32,
    /// How much the traced light counts.
    pub strength: f32,
    /// How much of the even ambient light is left, now that the real thing is there.
    pub ambient_scale: f32,
    /// How much of the traced light hangs in the air, whatever colour is behind it.
    pub fog: f32,
    /// How many seconds a pixel looks back to steady its light. 0 shows every frame by itself.
    pub accumulation: f32,
    /// How readily a pixel lets go of the light it held when something happens, 0 for never.
    pub responsiveness: f32,
    /// Whether the rays turn from frame to frame.
    pub jitter: bool,
    /// Whether sprites that cast shadows stop the rays, as walls do.
    pub sprites_block: bool,
}

impl Default for PathTracing2D {
    fn default() -> Self {
        Self {
            scale: 0.5,
            probe_spacing: 2,
            base_interval: 4.0,
            max_cascades: 6,
            rays: 4,
            bounces: 16,
            bounce: 0.8,
            strength: 1.0,
            ambient_scale: 0.5,
            fog: 0.0,
            accumulation: 0.1,
            responsiveness: 1.0,
            jitter: true,
            sprites_block: true,
        }
    }
}

impl PathTracing2D {
    /// The number of rays that is used: a power of four, as each ray splits into four above it.
    pub fn used_rays(&self) -> u32 {
        match self.rays {
            0..=7 => 4,
            8..=31 => 16,
            _ => 64,
        }
    }

    /// What share of the light a surface held last frame it throws back again, so that all the
    /// frames together come to what [`bounces`](Self::bounces) reflections would.
    pub fn feedback(&self) -> f32 {
        let keep = clean(self.bounce, 0.8).clamp(0.0, 0.98);
        if self.bounces < 2 || keep <= 0.0 {
            return 0.0;
        }
        let all = (1.0 - keep.powi(self.bounces.min(64) as i32)) / (1.0 - keep);
        ((1.0 - 1.0 / all) / keep).clamp(0.0, 1.0)
    }
}

fn clean(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// One grid of probes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cascade {
    spacing: f32,
    directions: u32,
    side: u32,
    probes: [u32; 2],
    start: f32,
    end: f32,
}

/// Everything about the grids that follows from the size of the picture and the settings.
#[derive(Clone, Debug, PartialEq)]
struct Plan {
    size: [u32; 2],
    cascade_size: [u32; 2],
    cascades: Vec<Cascade>,
    floods: u32,
}

impl Plan {
    const MOST: usize = 8;

    fn new(width: u32, height: u32, settings: &PathTracing2D, limit: u32) -> Self {
        let scale = clean(settings.scale, 0.5).clamp(0.1, 1.0);
        let across = |full: u32| ((full as f32 * scale).ceil() as u32).clamp(1, limit);
        let size = [across(width), across(height)];
        let diagonal = Vec2::new(size[0] as f32, size[1] as f32).length();
        let interval = clean(settings.base_interval, 4.0).clamp(1.0, 64.0);
        let rays = settings.used_rays();
        let most = settings.max_cascades.clamp(1, Self::MOST as u32);
        let mut spacing = settings.probe_spacing.clamp(1, 32);
        loop {
            let mut cascades = Vec::with_capacity(most as usize);
            for i in 0..most {
                let reach = 4f32.powi(i as i32);
                let start = interval * (reach - 1.0) / 3.0;
                if i > 0 && start >= diagonal {
                    break;
                }
                let apart = spacing << i;
                cascades.push(Cascade {
                    spacing: apart as f32,
                    directions: rays << (2 * i),
                    side: rays.isqrt() << i,
                    probes: size.map(|pixels| pixels.div_ceil(apart) + 1),
                    start,
                    end: interval * (reach * 4.0 - 1.0) / 3.0,
                });
            }
            if let Some(top) = cascades.last_mut() {
                top.end = top.end.max(diagonal);
            }
            let cascade_size = [0, 1].map(|axis| {
                cascades
                    .iter()
                    .map(|c| c.probes[axis] * c.side)
                    .max()
                    .unwrap_or(1)
            });
            // Probes twice as far apart rather than a texture the device does not have.
            if cascade_size.iter().all(|&side| side <= limit) || spacing >= 32 {
                let longest = size[0].max(size[1]);
                return Self {
                    size,
                    cascade_size: cascade_size.map(|side| side.min(limit)),
                    cascades,
                    floods: u32::BITS - (longest - 1).leading_zeros(),
                };
            }
            spacing *= 2;
        }
    }
}

/// How far the first probe of a grid is before the corner of the picture, in its pixels. The
/// probes stand still in the world, or the light would breathe with every pixel the camera moves.
fn probe_offset(view: Rect, pixel: f32, spacing: f32, y_up: bool) -> Vec2 {
    let into = |edge: f32| (edge / pixel).rem_euclid(spacing);
    Vec2::new(
        -into(view.x),
        if y_up {
            into(view.y + view.height) - spacing
        } else {
            -into(view.y)
        },
    )
}

/// The uniforms of every pass, one slot of the buffer each.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuGi {
    size: [f32; 2],
    cascade_size: [f32; 2],
    probes: [f32; 2],
    upper_probes: [f32; 2],
    offset: [f32; 2],
    upper_offset: [f32; 2],
    shift: [f32; 2],
    spacing: f32,
    upper_spacing: f32,
    directions: f32,
    side: f32,
    upper_side: f32,
    has_upper: f32,
    start: f32,
    end: f32,
    turn: f32,
    stride: f32,
    bounce: f32,
    feedback: f32,
    settle: f32,
    frame_time: f32,
    responsiveness: f32,
    sprites_block: f32,
    pad: [f32; 2],
}

const SLOT: u64 = 256;
// The seeds and the radiance, a flood for every power of two of a side, the grids, the resolve.
const SLOTS: u64 = 1 + 16 + Plan::MOST as u64 + 1;

const LIGHT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba16Float;
const MOMENTS: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rg16Float;
const SEEDS: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba16Uint;

/// The pipelines, made the first time a frame is path traced.
struct Pipelines {
    layout: horizon_gpu::BindGroupLayout,
    uniforms: horizon_gpu::Buffer,
    sampler: horizon_gpu::Sampler,
    no_light: horizon_gpu::TextureView,
    no_seeds: horizon_gpu::TextureView,
    seed: horizon_gpu::RenderPipeline,
    radiance: horizon_gpu::RenderPipeline,
    flood: horizon_gpu::RenderPipeline,
    cascade: horizon_gpu::RenderPipeline,
    resolve: horizon_gpu::RenderPipeline,
}

/// The textures of one size of picture and the bindings between them, which do not change from
/// frame to frame.
struct Targets {
    plan: Plan,
    seeds: [horizon_gpu::TextureView; 2],
    radiance: horizon_gpu::TextureView,
    cascades: [horizon_gpu::TextureView; 2],
    light: [horizon_gpu::TextureView; 2],
    moments: [horizon_gpu::TextureView; 2],
    seed_group: horizon_gpu::BindGroup,
    /// By the texture they read.
    flood_groups: [horizon_gpu::BindGroup; 2],
    radiance_groups: [horizon_gpu::BindGroup; 2],
    cascade_groups: [horizon_gpu::BindGroup; 2],
    resolve_groups: [horizon_gpu::BindGroup; 2],
}

/// What the path traced light keeps from frame to frame.
#[derive(Default)]
pub(crate) struct GiState {
    pipelines: Option<Pipelines>,
    targets: Option<Targets>,
    frame: u32,
    /// Which of the two light textures holds the last frame.
    last: usize,
    view: Option<Rect>,
    time: f32,
}

/// What a frame is traced from, besides the settings.
pub(crate) struct GiFrame<'a> {
    pub device: &'a horizon_gpu::Device,
    pub queue: &'a horizon_gpu::Queue,
    /// The bindings of the lit pass, without the traced light in them.
    pub lit_group: &'a horizon_gpu::BindGroup,
    pub lit_layout: &'a horizon_gpu::BindGroupLayout,
    /// The shader of the lit pass, which the radiance shares its lights with.
    pub lit_shader: fn() -> String,
    pub view: Rect,
    pub width: u32,
    pub height: u32,
    pub y_up: bool,
    pub time: f32,
}

impl GiState {
    /// Compiles the shaders now rather than when the first frame is traced.
    pub(crate) fn warm_up(
        &mut self,
        device: &horizon_gpu::Device,
        lit_layout: &horizon_gpu::BindGroupLayout,
        lit_shader: &str,
    ) {
        self.pipelines
            .get_or_insert_with(|| Pipelines::new(device, lit_layout, lit_shader));
    }

    /// Gives the textures back. The light starts over when it is wanted again.
    pub(crate) fn release(&mut self) {
        self.targets = None;
        self.view = None;
    }

    /// The light of the last frame that was traced.
    pub(crate) fn light(&self) -> Option<&horizon_gpu::TextureView> {
        self.targets.as_ref().map(|t| &t.light[self.last])
    }

    /// Makes the textures a frame needs, before anything is bound to them.
    pub(crate) fn prepare(&mut self, frame: &GiFrame<'_>, settings: &PathTracing2D) {
        let pipelines = self
            .pipelines
            .get_or_insert_with(|| {
                Pipelines::new(frame.device, frame.lit_layout, &(frame.lit_shader)())
            });
        let limit = frame.device.limits().max_texture_dimension_2d;
        let plan = Plan::new(frame.width, frame.height, settings, limit);
        if self.targets.as_ref().is_none_or(|t| t.plan != plan) {
            self.targets = Some(Targets::new(frame.device, pipelines, plan));
            self.view = None;
        }
    }

    /// Traces the frame. [`light`](Self::light) is the result afterwards.
    pub(crate) fn trace(
        &mut self,
        frame: &GiFrame<'_>,
        settings: &PathTracing2D,
        encoder: &mut horizon_gpu::CommandEncoder,
    ) {
        let (Some(pipelines), Some(targets)) = (&self.pipelines, &self.targets) else {
            return;
        };
        let plan = &targets.plan;
        let view = frame.view;
        let since = frame.time - self.time;
        // A clock that stands still or was set back is a frame like any other.
        let frame_time = if since > 0.0 { since } else { 1.0 / 60.0 };
        let shift = self
            .view
            .filter(|_| frame_time <= 0.25)
            .map(|before| shift(view, before, frame.y_up))
            .filter(|s| s.abs().max_element() <= 0.5)
            // Nothing of the last picture is left on this one.
            .unwrap_or(Vec2::splat(2.0));
        self.view = Some(view);
        self.time = frame.time;
        self.frame = self.frame.wrapping_add(1);
        let before = self.last;
        self.last ^= 1;

        let rays = settings.used_rays();
        let turn = if settings.jitter {
            (self.frame as f64 * 0.618_034).fract() as f32 * std::f32::consts::TAU / rays as f32
        } else {
            0.0
        };
        let pair = |v: [u32; 2]| [v[0] as f32, v[1] as f32];
        let pixel = (view.width.abs() / plan.size[0] as f32).max(1e-6);
        let base = GpuGi {
            size: pair(plan.size),
            cascade_size: pair(plan.cascade_size),
            shift: shift.to_array(),
            turn,
            bounce: if settings.bounces == 0 {
                0.0
            } else {
                clean(settings.bounce, 0.8).clamp(0.0, 0.98)
            },
            feedback: settings.feedback(),
            settle: clean(settings.accumulation, 0.1).clamp(0.0, 2.0),
            frame_time: frame_time.min(0.25),
            responsiveness: clean(settings.responsiveness, 1.0).max(0.0),
            sprites_block: f32::from(u8::from(settings.sprites_block)),
            ..GpuGi::default()
        };
        let mut slots = [0u8; (SLOT * SLOTS) as usize];
        let mut put = |slot: u64, params: &GpuGi| {
            let at = (slot * SLOT) as usize;
            slots[at..at + size_of::<GpuGi>()].copy_from_slice(bytemuck::bytes_of(params));
        };
        put(0, &base);
        for flood in 0..plan.floods {
            let stride = (1u32 << (plan.floods - 1 - flood)) as f32;
            put(1 + u64::from(flood), &GpuGi { stride, ..base });
        }
        let grid = |i: usize| {
            let c = plan.cascades[i];
            (c, probe_offset(view, pixel, c.spacing, frame.y_up).to_array())
        };
        for i in 0..plan.cascades.len() {
            let (c, offset) = grid(i);
            let mut params = GpuGi {
                probes: pair(c.probes),
                offset,
                spacing: c.spacing,
                directions: c.directions as f32,
                side: c.side as f32,
                start: c.start,
                end: c.end,
                ..base
            };
            if i + 1 < plan.cascades.len() {
                let (upper, upper_offset) = grid(i + 1);
                params.has_upper = 1.0;
                params.upper_probes = pair(upper.probes);
                params.upper_offset = upper_offset;
                params.upper_spacing = upper.spacing;
                params.upper_side = upper.side as f32;
            }
            put(17 + i as u64, &params);
            if i == 0 {
                put(SLOTS - 1, &params);
            }
        }
        frame.queue.write_buffer(&pipelines.uniforms, 0, &slots);

        let mut pass = |label: &str,
                        views: &[&horizon_gpu::TextureView],
                        area: [u32; 2],
                        pipeline: &horizon_gpu::RenderPipeline,
                        lit: bool,
                        group: &horizon_gpu::BindGroup,
                        slot: u64| {
            let attachment = |view| {
                Some(horizon_gpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })
            };
            let both = [attachment(views[0]), attachment(views[views.len() - 1])];
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &both[..views.len()],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0.0, 0.0, area[0] as f32, area[1] as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, area[0], area[1]);
            pass.set_pipeline(pipeline);
            if lit {
                pass.set_bind_group(0, frame.lit_group, &[]);
            }
            pass.set_bind_group(u32::from(lit), group, &[(slot * SLOT) as u32]);
            pass.draw(0..3, 0..1);
        };

        let t = targets;
        pass("gi seeds", &[&t.seeds[0]], plan.size, &pipelines.seed, true, &t.seed_group, 0);
        for flood in 0..plan.floods {
            let from = (flood & 1) as usize;
            let slot = 1 + u64::from(flood);
            let (to, group) = (&t.seeds[from ^ 1], &t.flood_groups[from]);
            pass("gi flood", &[to], plan.size, &pipelines.flood, false, group, slot);
        }
        let group = &t.radiance_groups[before];
        pass("gi radiance", &[&t.radiance], plan.size, &pipelines.radiance, true, group, 0);
        for i in (0..plan.cascades.len()).rev() {
            let c = &plan.cascades[i];
            let to = (plan.cascades.len() - 1 - i) & 1;
            let area = [0, 1].map(|axis| (c.probes[axis] * c.side).min(plan.cascade_size[axis]));
            let (view, group) = (&t.cascades[to], &t.cascade_groups[to ^ 1]);
            pass("gi cascade", &[view], area, &pipelines.cascade, false, group, 17 + i as u64);
        }
        pass(
            "gi resolve",
            &[&t.light[self.last], &t.moments[self.last]],
            plan.size,
            &pipelines.resolve,
            false,
            &t.resolve_groups[before],
            SLOTS - 1,
        );
    }
}

/// Where this picture was on the last one, in texture coordinates to add. A picture of another
/// size has nothing in common with it.
fn shift(view: Rect, before: Rect, y_up: bool) -> Vec2 {
    let same = |a: f32, b: f32| (a - b).abs() <= 1e-3 * a.abs().max(1e-3);
    if !same(view.width, before.width) || !same(view.height, before.height) {
        return Vec2::splat(2.0);
    }
    let moved = Vec2::new(
        (view.x - before.x) / view.width,
        (view.y - before.y) / view.height,
    );
    if y_up { Vec2::new(moved.x, -moved.y) } else { moved }
}

impl Targets {
    fn new(device: &horizon_gpu::Device, pipelines: &Pipelines, plan: Plan) -> Self {
        let usage = horizon_gpu::TextureUsages::RENDER_ATTACHMENT | horizon_gpu::TextureUsages::TEXTURE_BINDING;
        let make = |label, size, format| {
            super::make_target_texture(device, label, size, format, usage).1
        };
        let two = |label, size, format| [make(label, size, format), make(label, size, format)];
        let seeds = two("gi seeds", plan.size, SEEDS);
        let radiance = make("gi radiance", plan.size, LIGHT);
        let cascades = two("gi cascades", plan.cascade_size, LIGHT);
        let light = two("gi light", plan.size, LIGHT);
        let moments = two("gi moments", plan.size, MOMENTS);

        let none = &pipelines.no_light;
        let group = |a, b, c, seeds| pipelines.group(device, a, b, c, seeds);
        let nearest = &cascades[(plan.cascades.len() - 1) & 1];
        let flooded = &seeds[(plan.floods & 1) as usize];
        Self {
            seed_group: group(none, none, none, &pipelines.no_seeds),
            flood_groups: [0, 1].map(|from| group(none, none, none, &seeds[from])),
            radiance_groups: [0, 1].map(|before| group(&light[before], none, none, flooded)),
            cascade_groups: [0, 1]
                .map(|from| group(&radiance, &cascades[from], none, &pipelines.no_seeds)),
            resolve_groups: [0, 1].map(|before| {
                group(nearest, &light[before], &moments[before], &pipelines.no_seeds)
            }),
            plan,
            seeds,
            radiance,
            cascades,
            light,
            moments,
        }
    }
}

impl Pipelines {
    fn new(device: &horizon_gpu::Device, lit_layout: &horizon_gpu::BindGroupLayout, lit_shader: &str) -> Self {
        let texture = |binding, sample_type| horizon_gpu::BindGroupLayoutEntry {
            binding,
            visibility: horizon_gpu::ShaderStages::FRAGMENT,
            ty: horizon_gpu::BindingType::Texture {
                sample_type,
                view_dimension: horizon_gpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = horizon_gpu::TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("horizon-lighting-2d-gi-bgl"),
            entries: &[
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: horizon_gpu::BufferSize::new(size_of::<GpuGi>() as u64),
                    },
                    count: None,
                },
                texture(1, float),
                texture(2, float),
                texture(3, float),
                texture(4, horizon_gpu::TextureSampleType::Uint),
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let module = |label, source: String| {
            device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some(label),
                source: horizon_gpu::ShaderSource::Wgsl(source.into()),
            })
        };
        // The seeds and the radiance look at the frame the lit pass lights, with its lights.
        let lit = module(
            "horizon-lighting-2d-gi-lit",
            format!("{lit_shader}{}{RADIANCE}", bindings(1)),
        );
        let own = module("horizon-lighting-2d-gi", format!("{}{TRACE}", bindings(0)));
        let pipeline_layout = |label, groups: &[Option<&horizon_gpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let lit_layout = pipeline_layout("gi lit", &[Some(lit_layout), Some(&layout)]);
        let own_layout = pipeline_layout("gi", &[Some(&layout)]);
        let pipeline = |module, layout, entry, formats: &[horizon_gpu::TextureFormat]| {
            let targets: Vec<_> = formats.iter().map(|&format| Some(format.into())).collect();
            device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                vertex: horizon_gpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(horizon_gpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: horizon_graphics::pipeline_store::of(device).cache(),
            })
        };
        let [seed, radiance, flood, cascade, resolve] = super::at_once([
            &|| pipeline(&lit, &lit_layout, "fs_seed", &[SEEDS]),
            &|| pipeline(&lit, &lit_layout, "fs_radiance", &[LIGHT]),
            &|| pipeline(&own, &own_layout, "fs_flood", &[SEEDS]),
            &|| pipeline(&own, &own_layout, "fs_cascade", &[LIGHT]),
            &|| pipeline(&own, &own_layout, "fs_resolve", &[LIGHT, MOMENTS]),
        ]);
        let empty = |label, format| {
            let usage = horizon_gpu::TextureUsages::TEXTURE_BINDING;
            super::make_target_texture(device, label, [1, 1], format, usage).1
        };
        Self {
            uniforms: device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("horizon-lighting-2d-gi-uniforms"),
                size: SLOT * SLOTS,
                usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&horizon_gpu::SamplerDescriptor {
                label: Some("horizon-lighting-2d-gi-sampler"),
                mag_filter: horizon_gpu::FilterMode::Linear,
                min_filter: horizon_gpu::FilterMode::Linear,
                ..Default::default()
            }),
            no_light: empty("gi no light", LIGHT),
            no_seeds: empty("gi no seeds", SEEDS),
            seed,
            radiance,
            flood,
            cascade,
            resolve,
            layout,
        }
    }

    fn group(
        &self,
        device: &horizon_gpu::Device,
        a: &horizon_gpu::TextureView,
        b: &horizon_gpu::TextureView,
        c: &horizon_gpu::TextureView,
        seeds: &horizon_gpu::TextureView,
    ) -> horizon_gpu::BindGroup {
        let view = |binding, view| horizon_gpu::BindGroupEntry {
            binding,
            resource: horizon_gpu::BindingResource::TextureView(view),
        };
        device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("horizon-lighting-2d-gi-bg"),
            layout: &self.layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: horizon_gpu::BindingResource::Buffer(horizon_gpu::BufferBinding {
                        buffer: &self.uniforms,
                        offset: 0,
                        size: horizon_gpu::BufferSize::new(size_of::<GpuGi>() as u64),
                    }),
                },
                view(1, a),
                view(2, b),
                view(3, c),
                view(4, seeds),
                horizon_gpu::BindGroupEntry {
                    binding: 5,
                    resource: horizon_gpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

fn bindings(group: u32) -> String {
    BINDINGS.replace("GROUP", &group.to_string())
}

const BINDINGS: &str = r#"
struct Gi {
    size: vec2<f32>,          // the traced picture, in pixels
    cascade_size: vec2<f32>,  // the texture of the grids
    probes: vec2<f32>,        // of this grid, across and down
    upper_probes: vec2<f32>,
    offset: vec2<f32>,        // where the grid starts against the picture, in pixels
    upper_offset: vec2<f32>,
    shift: vec2<f32>,         // where this picture was on the last frame's
    spacing: f32,
    upper_spacing: f32,
    directions: f32,
    side: f32,                // the rays of a probe are laid out in a square this many a side
    upper_side: f32,
    has_upper: f32,
    start: f32,               // the interval of a ray, in pixels
    end: f32,
    turn: f32,
    stride: f32,
    bounce: f32,
    feedback: f32,
    settle: f32,
    frame_time: f32,
    responsiveness: f32,
    sprites_block: f32,
    pad: vec2<f32>,
};
@group(GROUP) @binding(0) var<uniform> gi: Gi;
@group(GROUP) @binding(1) var gi_a: texture_2d<f32>;
@group(GROUP) @binding(2) var gi_b: texture_2d<f32>;
@group(GROUP) @binding(3) var gi_c: texture_2d<f32>;
@group(GROUP) @binding(4) var gi_seeds: texture_2d<u32>;
@group(GROUP) @binding(5) var gi_samp: sampler;
const NOBODY: u32 = 65535u;
"#;

/// After the shader of the lit pass: which pixels stop a ray, and what those throw back.
const RADIANCE: &str = r#"
fn gi_world(uv: vec2<f32>) -> vec2<f32> {
    let y = select(uv.y, 1.0 - uv.y, uniforms.shadow_ao.w > 0.5);
    return uniforms.viewport.xy + vec2<f32>(uv.x, y) * uniforms.viewport.zw;
}

// What a pixel gives off by itself: its emissive map and the share of it that is its own light.
fn gi_glow(uv: vec2<f32>, albedo: vec3<f32>) -> vec3<f32> {
    var glow = vec3<f32>(0.0);
    if (uniforms.post.w > 0.5) {
        glow = emitted(textureSampleLevel(glow_tex, scene_samp, uv, 0.0).rgb);
    }
    if (uniforms.material_flags.x != 0u) {
        let blue = textureSampleLevel(surface_tex, scene_samp, uv, 0.0).b * 255.0;
        glow += albedo * clamp((blue - 128.0) / 127.0, 0.0, 1.0);
    }
    return glow;
}

// The pixels rays stop at (their own place in xy) and the ones they do not (in zw), for the flood.
@fragment
fn fs_seed(in: VsOut) -> @location(0) vec4<u32> {
    let me = vec2<u32>(in.pos.xy);
    let uv = in.pos.xy / gi.size;
    let occluder = occ_sample_at(gi_world(uv));
    var solid = occluder.r < 0.5 && occluder.a < 0.5;
    if (!solid && gi.sprites_block > 0.5) {
        if (uniforms.material_flags.z != 0u) {
            solid = textureSampleLevel(material_tex, scene_samp, uv, 0.0).g > 0.5;
        } else {
            solid = occluder.r < 0.5;
        }
    }
    if (!solid) {
        let albedo = textureSampleLevel(scene_tex, scene_samp, uv, 0.0).rgb;
        let glow = gi_glow(uv, albedo);
        solid = max(glow.r, max(glow.g, glow.b)) > 0.08;
    }
    if (solid) { return vec4<u32>(me, NOBODY, NOBODY); }
    return vec4<u32>(NOBODY, NOBODY, me);
}

// How far the nearest edge is in pixels of the traced picture, negative inside something solid,
// and what is thrown back there. Only what a ray can land on is worked out.
@fragment
fn fs_radiance(in: VsOut) -> @location(0) vec4<f32> {
    let me = vec2<u32>(in.pos.xy);
    let found = textureLoad(gi_seeds, vec2<i32>(me), 0);
    let at = vec2<f32>(me);
    var distance_to = 60000.0;
    if (all(found.xy == me)) {
        distance_to = -60000.0;
        if (found.z != NOBODY) { distance_to = 0.5 - distance(at, vec2<f32>(found.zw)); }
    } else if (found.x != NOBODY) {
        distance_to = distance(at, vec2<f32>(found.xy)) - 0.5;
    }
    if (distance_to > 2.0) { return vec4<f32>(0.0, 0.0, 0.0, distance_to); }

    // A pixel beside an edge stands for the solid one next to it, or the filtered sample a ray ends
    // on would mix the floor into what the wall throws back.
    var hit = at;
    if (found.x != NOBODY) { hit = vec2<f32>(found.xy); }
    let uv = (hit + 0.5) / gi.size;
    let albedo = textureSampleLevel(scene_tex, scene_samp, uv, 0.0).rgb;
    let screen = uv * max(uniforms.params1.xy, vec2<f32>(1.0));
    let lamps = gather_lights(gi_world(uv), screen, vec3<f32>(0.0, 0.0, 1.0), 1.0, 0.0, true).surface;
    var before = vec3<f32>(0.0);
    let was_at = uv + gi.shift;
    if (all(was_at >= vec2<f32>(0.0)) && all(was_at <= vec2<f32>(1.0))) {
        before = textureSampleLevel(gi_a, gi_samp, was_at, 0.0).rgb * gi.feedback;
    }
    let thrown = gi_glow(uv, albedo) + albedo * (lamps + before) * gi.bounce;
    return vec4<f32>(min(thrown, vec3<f32>(64.0)), distance_to);
}
"#;

const TRACE: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let x = f32(vid & 1u) * 4.0 - 1.0;
    let y = f32(vid >> 1u) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// One round of the jump flood: who of the nine pixels a stride away knows the nearest one.
@fragment
fn fs_flood(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<u32> {
    let me = vec2<i32>(pos.xy);
    let size = vec2<i32>(gi.size);
    let stride = i32(gi.stride);
    var best = vec4<u32>(NOBODY);
    var solid = 1.0e12;
    var open = 1.0e12;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let ask = me + vec2<i32>(i, j) * stride;
            if (any(ask < vec2<i32>(0)) || any(ask >= size)) { continue; }
            let knows = textureLoad(gi_seeds, ask, 0);
            if (knows.x != NOBODY) {
                let to = vec2<f32>(vec2<i32>(knows.xy) - me);
                if (dot(to, to) < solid) { solid = dot(to, to); best = vec4<u32>(knows.xy, best.zw); }
            }
            if (knows.z != NOBODY) {
                let to = vec2<f32>(vec2<i32>(knows.zw) - me);
                if (dot(to, to) < open) { open = dot(to, to); best = vec4<u32>(best.xy, knows.zw); }
            }
        }
    }
    return best;
}

const MOST_STEPS: i32 = 48;

fn edge_distance(pixel: vec2<f32>) -> f32 {
    return textureSampleLevel(gi_a, gi_samp, pixel / gi.size, 0.0).a;
}

// One ray over the interval of its grid. What it found, and in the alpha how much of what is
// further away still gets through: 1 for a ray that hit nothing.
fn trace(probe: vec2<f32>, ray: vec2<f32>) -> vec4<f32> {
    let through = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    // Where the ray is over the picture. There is nothing to be seen beyond it.
    let safe = select(ray, vec2<f32>(1e-6), abs(ray) < vec2<f32>(1e-6));
    let near = (vec2<f32>(0.0) - probe) / safe;
    let far = (gi.size - probe) / safe;
    let enters = max(min(near.x, far.x), min(near.y, far.y));
    let leaves = min(max(near.x, far.x), max(near.y, far.y));
    let end = min(gi.end, leaves);
    var t = max(gi.start, enters);
    if (leaves <= max(enters, 0.0)) { return through; }

    // A probe inside something solid sees out of the face of it. The rays that go deeper in see
    // nothing at all, and neither does a probe too deep to be near a face.
    if (all(probe >= vec2<f32>(0.0)) && all(probe <= gi.size)) {
        let depth = edge_distance(probe);
        if (depth <= 0.0) {
            let slope = vec2<f32>(
                edge_distance(probe + vec2<f32>(1.0, 0.0)) - edge_distance(probe - vec2<f32>(1.0, 0.0)),
                edge_distance(probe + vec2<f32>(0.0, 1.0)) - edge_distance(probe - vec2<f32>(0.0, 1.0)),
            );
            if (dot(slope, ray) <= 0.0) { return vec4<f32>(0.0); }
            var out = 0.0;
            var free = false;
            for (var i = 0; i < 16; i++) {
                let d = edge_distance(probe + ray * out);
                if (d >= 0.5) { free = true; break; }
                out += max(-d, 0.5);
            }
            if (!free) { return vec4<f32>(0.0); }
            t = max(t, out);
        }
    }
    for (var i = 0; i < MOST_STEPS; i++) {
        if (t >= end) { break; }
        let here = textureSampleLevel(gi_a, gi_samp, (probe + ray * t) / gi.size, 0.0);
        if (here.a < 0.25) { return vec4<f32>(here.rgb, 0.0); }
        t += max(here.a, 0.5);
    }
    return through;
}

// What the grid above found around a probe, in the four rays this one splits into. The probes of a
// direction lie next to each other in the texture, so the four around are one filtered sample,
// kept away from the next direction over.
fn upper(probe: vec2<f32>, direction: u32) -> vec4<f32> {
    let at = clamp(
        (probe - gi.upper_offset) / gi.upper_spacing - 0.5,
        vec2<f32>(0.0),
        gi.upper_probes - 1.0,
    );
    let side = u32(gi.upper_side);
    var total = vec4<f32>(0.0);
    for (var k = 0u; k < 4u; k++) {
        let d = direction * 4u + k;
        let cell = vec2<f32>(f32(d % side), f32(d / side));
        let uv = (cell * gi.upper_probes + at + 0.5) / gi.cascade_size;
        total += textureSampleLevel(gi_b, gi_samp, uv, 0.0);
    }
    return total * 0.25;
}

@fragment
fn fs_cascade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = floor(pos.xy);
    let cell = floor(texel / gi.probes);
    let probe = (texel - cell * gi.probes + 0.5) * gi.spacing + gi.offset;
    let direction = u32(cell.y * gi.side + cell.x);
    let angle = (f32(direction) + 0.5) / gi.directions * 6.28318530718 + gi.turn;
    var found = trace(probe, vec2<f32>(cos(angle), sin(angle)));
    if (gi.has_upper > 0.5 && found.a > 0.0) {
        let above = upper(probe, direction);
        found = vec4<f32>(found.rgb + found.a * above.rgb, found.a * above.a);
    }
    return found;
}

// The least share of a frame that counts, below it a half float would never get there.
const LEAST_SHARE: f32 = 0.02;
// A change is something that happened when it is past this many times the usual wavering, plus
// this share of the light, plus a hair for the dark.
const WAVERING: f32 = 3.0;
const SHARE: f32 = 0.5;
const HAIR: f32 = 0.01;

struct Resolved {
    @location(0) light: vec4<f32>,
    @location(1) moments: vec4<f32>,
};

fn is_number(v: vec4<f32>) -> bool {
    return all(v == v) && all(abs(v) < vec4<f32>(65000.0));
}

@fragment
fn fs_resolve(@builtin(position) pos: vec4<f32>) -> Resolved {
    let at = clamp((pos.xy - gi.offset) / gi.spacing - 0.5, vec2<f32>(0.0), gi.probes - 1.0);
    let side = u32(gi.side);
    let directions = u32(gi.directions);
    var total = vec3<f32>(0.0);
    for (var d = 0u; d < directions; d++) {
        let cell = vec2<f32>(f32(d % side), f32(d / side));
        let uv = (cell * gi.probes + at + 0.5) / gi.cascade_size;
        total += textureSampleLevel(gi_a, gi_samp, uv, 0.0).rgb;
    }
    total /= gi.directions;

    let brightness = dot(total, vec3<f32>(0.2126, 0.7152, 0.0722));
    var light = total;
    var moments = vec2<f32>(brightness, brightness * brightness);
    var held = 0.0;
    let before = pos.xy / gi.size + gi.shift;
    if (gi.settle > 0.0 && all(before >= vec2<f32>(0.0)) && all(before <= vec2<f32>(1.0))) {
        let history = textureSampleLevel(gi_b, gi_samp, before, 0.0);
        let known = textureSampleLevel(gi_c, gi_samp, before, 0.0);
        if (is_number(history) && is_number(known)) {
            held = history.a;
            if (gi.responsiveness > 0.0 && held > 0.0) {
                let spread = sqrt(max(known.y - known.x * known.x, 0.0));
                let allowed = (WAVERING * spread + SHARE * known.x + HAIR) / gi.responsiveness;
                if (abs(brightness - known.x) > allowed) { held = min(held, gi.frame_time); }
            }
            let share = max(gi.frame_time / (held + gi.frame_time), LEAST_SHARE);
            light = mix(history.rgb, total, share);
            moments = mix(known.xy, moments, share);
        }
    }
    held = min(held + gi.frame_time, max(gi.settle, gi.frame_time));
    var out: Resolved;
    out.light = vec4<f32>(light, held);
    out.moments = vec4<f32>(moments, 0.0, 0.0);
    return out;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_cost_the_same_and_their_rays_carry_on_where_the_ones_below_stop() {
        let plan = Plan::new(1280, 720, &PathTracing2D::default(), 8192);
        assert_eq!(plan.size, [640, 360]);
        assert_eq!(plan.floods, 10);
        assert_eq!(plan.cascades.len(), 5);
        for pair in plan.cascades.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
            assert_eq!(pair[1].directions, pair[0].directions * 4);
            assert_eq!(pair[1].side * pair[1].side, pair[1].directions);
            assert_eq!(pair[1].spacing, pair[0].spacing * 2.0);
        }
        // The last one reaches from corner to corner.
        assert!(plan.cascades.last().unwrap().end >= 734.0);
        let small = Plan::new(64, 64, &PathTracing2D::default(), 8192);
        assert_eq!(small.cascades.len(), 3);
    }

    #[test]
    fn a_grid_too_big_for_the_device_has_its_probes_further_apart() {
        let fine = PathTracing2D {
            scale: 1.0,
            probe_spacing: 1,
            rays: 64,
            ..PathTracing2D::default()
        };
        let plan = Plan::new(1024, 1024, &fine, 4096);
        assert!(plan.cascade_size.iter().all(|&side| side <= 4096));
        assert!(plan.cascades[0].spacing > 1.0);
    }

    #[test]
    fn rays_snap_to_powers_of_four_and_bounces_add_up() {
        let with = |rays, bounces| PathTracing2D {
            rays,
            bounces,
            ..PathTracing2D::default()
        };
        assert_eq!([1, 4, 9, 16, 40].map(|r| with(r, 1).used_rays()), [4, 4, 16, 16, 64]);
        assert_eq!(with(4, 1).feedback(), 0.0);
        // Light that is fed back forever comes to the sum of the bounces that were asked for.
        for bounces in [2, 3, 8] {
            let feedback = with(4, bounces).feedback();
            let forever = 1.0 / (1.0 - feedback * 0.8);
            let counted: f32 = (0..bounces).map(|k| 0.8f32.powi(k as i32)).sum();
            assert!((forever - counted).abs() < 1e-3, "{bounces}: {forever} {counted}");
        }
    }

    #[test]
    fn probes_stand_still_in_the_world() {
        for y_up in [true, false] {
            for step in 0..40 {
                let view = Rect::new(step as f32 * 0.7 - 9.0, 5.0 - step as f32, 64.0, 32.0);
                let offset = probe_offset(view, 0.5, 8.0, y_up);
                assert!(offset.x <= 0.0 && offset.x > -8.001, "{offset}");
                assert!(offset.y <= 0.0 && offset.y >= -8.001, "{offset}");
                let world_x = view.x + offset.x * 0.5;
                let world_y = if y_up {
                    view.y + view.height - offset.y * 0.5
                } else {
                    view.y + offset.y * 0.5
                };
                for along in [world_x, world_y] {
                    let cells = along / 4.0;
                    assert!((cells - cells.round()).abs() < 1e-3, "{along}");
                }
            }
        }
        // A camera that moved right finds the last frame's light to the right of where it is now.
        let (now, before) = (Rect::new(8., 4., 64., 32.), Rect::new(0., 0., 64., 32.));
        assert_eq!(shift(now, before, true), Vec2::new(0.125, -0.125));
        assert_eq!(shift(now, Rect::new(0., 0., 32., 32.), true), Vec2::splat(2.0));
    }
}
