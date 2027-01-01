//! Panes of frosted, liquid and acrylic glass, a port of the UI's `UIGlassPass`: what is behind a
//! pane is blurred, bent at the bevel, dyed and laid inside the pane's rounded box.
//!
//! [`GlassEffect`] is a [`PostEffect`]. The source is everything drawn so far and the output gets
//! the source with every pane laid over it. All panes of a frame see the same backdrop, a pane does
//! not show another pane of the same frame behind it. Blurs are cached by radius, so panes that
//! blur alike share one, and the blur targets of a radius nobody uses any more are released.

use std::num::NonZeroU64;

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use horizon_gpu::{BindingResource, BindingType, ShaderStages};

use crate::renderer::{layout_entry, shader_texture};
use crate::{Color, GraphicsDevice, GraphicsError, Rect, RenderTarget};

use super::gaussian::{blur_level_scissor, blur_margin};
use super::{PostContext, PostEffect};

/// From this blur radius, in pixels, the blurred picture is shown by itself. Below it, it is
/// blended with the sharp one so a blur comes on without a pop.
pub const FULL_BLUR_RADIUS: f32 = 2.0;
/// The largest bend, in UI pixels.
pub const MAX_BEND: f32 = 24.0;
/// A blur from this radius is worked out at a quarter of the size or less.
const QUARTER_FROM: f32 = 12.0;
const DEEPER_FROM: f32 = 12.0;
const MOST_DEEPER: usize = 3;
const RADIUS_PER_ROUND: f32 = 8.0;
const MAX_ROUNDS: u32 = 3;
/// How far from the middle the blur shader reads, in steps.
const TAP_REACH: f32 = 3.25;
/// Blurs of different radii (and picture sizes) kept at once.
const MAX_BLURS: usize = 6;
/// Frames a blur may go unused before its targets are released.
const IDLE_FRAMES: u64 = 120;
/// What stands in for a backdrop that nothing was drawn on.
const DARK_BACKING: f32 = 0.12;
const LIGHT_BACKING: f32 = 0.96;
const FAR: f32 = 1.0e9;

/// What kind of glass a pane is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassStyle {
    /// Frosted when the bend is zero, liquid glass with a bevel otherwise.
    #[default]
    Glass,
    /// A flat blur without grain, refraction or rim highlights.
    Clean,
    /// Flat in-app acrylic, a tinted, nearly opaque blur over the application's own content.
    Acrylic,
    /// Acrylic that replaces what was drawn under the pane, premultiplied, for a window whose
    /// system backdrop should show through it. The edge is cut at half coverage.
    SeeThroughAcrylic,
}

/// One pane of glass. Coordinates are in the pixels of the UI, from the top left of the output,
/// [`GlassEffect::scale`] turns them into pixels of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassParams {
    pub rect: Rect,
    /// Where the pane is visible, none for everywhere.
    pub clip: Option<Rect>,
    pub radius: f32,
    /// How far what is behind it is smeared.
    pub blur: f32,
    /// How much of the blur shows through the background painted over the pane, 0 to 1.
    pub clarity: f32,
    /// How far what is behind is bent at the edge, 0 for flat frosted glass.
    pub bend: f32,
    /// The lens strength 0 to 1, or the bend over [`MAX_BEND`] when none.
    pub lens: Option<f32>,
    pub opacity: f32,
    /// The pane's own background colour. Its alpha scales the dye the glass takes.
    pub tint: Color,
    pub style: GlassStyle,
    /// Where the pointer is, for the glint along the rim.
    pub pointer: Option<Vec2>,
    /// The display's headroom, 1 for SDR.
    pub headroom: f32,
}

impl Default for GlassParams {
    fn default() -> Self {
        Self::frosted(Rect::new(0., 0., 0., 0.))
    }
}

impl GlassParams {
    /// A glass with its three sliders held to valid bounds: a blur up to 64 pixels, a clarity of
    /// 0 for solid to 1 for all of the blur, and a bend up to [`MAX_BEND`].
    pub fn lens(rect: Rect, blur: f32, clarity: f32, bend: f32) -> Self {
        Self {
            rect,
            clip: None,
            radius: 0.,
            blur: blur.clamp(0., 64.),
            clarity: clarity.clamp(0., 1.),
            bend: bend.clamp(0., MAX_BEND),
            lens: None,
            opacity: 1.,
            tint: Color::rgba(0.1, 0.11, 0.14, 1.),
            style: GlassStyle::Glass,
            pointer: None,
            headroom: 1.,
        }
    }
    /// What a component sits on unless it says otherwise, a fair smear and most of its colour kept.
    pub fn frosted(rect: Rect) -> Self {
        Self::lens(rect, 18., 0.35, 4.)
    }
    /// Clear liquid glass with a strong bevel lens.
    pub fn liquid(rect: Rect) -> Self {
        Self::lens(rect, 10., 0.82, 16.)
    }
    /// Flat in-app acrylic.
    pub fn acrylic(rect: Rect) -> Self {
        Self {
            style: GlassStyle::Acrylic,
            ..Self::lens(rect, 30., 1., 0.)
        }
    }
    /// Acrylic that lets the window's own backdrop through.
    pub fn see_through_acrylic(rect: Rect) -> Self {
        Self {
            style: GlassStyle::SeeThroughAcrylic,
            ..Self::acrylic(rect)
        }
    }
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }
    pub fn with_clip(mut self, clip: Rect) -> Self {
        self.clip = Some(clip);
        self
    }
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
    /// The color of the pane's background, which dyes the glass.
    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }
    pub fn with_pointer(mut self, pointer: Vec2) -> Self {
        self.pointer = Some(pointer);
        self
    }
    pub fn with_headroom(mut self, headroom: f32) -> Self {
        self.headroom = headroom;
        self
    }
    /// A flat blur without grain, refraction or rim highlights.
    pub fn clean(mut self) -> Self {
        self.style = GlassStyle::Clean;
        self
    }
    /// A background as it is painted over the glass: the see-through part of it taken off its
    /// alpha with its colour left untouched.
    pub fn over(&self, background: Color) -> Color {
        background.with_alpha(background.a * (1. - self.clarity).clamp(0., 1.))
    }
    /// Strength of the dye the glass takes, from its clarity.
    pub fn dye(&self) -> f32 {
        (1.07 - 0.6 * self.clarity).clamp(0.25, 0.8)
    }
}

/// The optics of one pane in pixels of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassOptics {
    pub bevel_width: f32,
    pub refraction: f32,
    pub bevel_depth: f32,
    pub magnify: f32,
    pub aberration: f32,
}

impl GlassOptics {
    /// How far the rim's extra taps go to either side of where it reads.
    pub const RIM_SPREAD: f32 = 8.;
    const FLAT: Self = Self {
        bevel_width: 0.,
        refraction: 0.,
        bevel_depth: 0.,
        magnify: 1.,
        aberration: 0.,
    };

    /// Optics for a bend in output pixels, a lens strength and the shorter side of the pane.
    pub fn compute(bend: f32, lens: f32, min_box: f32) -> Self {
        let max_bevel = 0.32 * min_box;
        if !bend.is_finite()
            || !lens.is_finite()
            || !min_box.is_finite()
            || lens <= 0.
            || bend <= 0.
            || min_box < 8.
            || max_bevel <= 0.
        {
            return Self::FLAT;
        }
        let bevel_width = (3. * bend).clamp(4f32.min(max_bevel), max_bevel);
        let refraction = (2.2 * bend).min(0.11 * min_box).max(0.);
        // The lip folds in what is up to a bevel and a half outside the pane. Further squeezed a
        // dozen lines of the backdrop into every pixel of the rim, which over text is a shimmer.
        let bevel_depth = (4.5 * bend).min(0.24 * min_box).max(0.);
        Self {
            bevel_width,
            refraction,
            bevel_depth,
            magnify: 1. + 0.12 * lens,
            // The colours part by a quarter of the bend at the most.
            aberration: 0.25 * lens,
        }
    }
    /// Pixels around the visible pane that a backdrop must hold so that bent and dispersed reads
    /// stay inside it.
    pub fn padding(&self) -> f32 {
        if self.bevel_width <= 0. {
            2.
        } else {
            ((self.refraction + self.bevel_depth) * (1. + self.aberration)).ceil()
                + 2.
                + Self::RIM_SPREAD
        }
    }
}

// ---------------------------------------------------------------------------------------------
// GPU side
// ---------------------------------------------------------------------------------------------

/// Mirror of `Params` in glass.wgsl, 112 bytes.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaneUniform {
    rect: [f32; 4],
    clip: [f32; 4],
    tint: [f32; 4],
    texel: [f32; 2],
    radius: f32,
    opacity: f32,
    share: f32,
    refraction: f32,
    bevel_depth: f32,
    bevel_width: f32,
    magnify: f32,
    aberration: f32,
    pointer: [f32; 2],
    headroom: f32,
    mode: f32,
    backing: f32,
    pad: f32,
}

/// Mirror of `Blur` in glass_blur.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniform {
    texel: [f32; 2],
    step: [f32; 2],
}

/// A pane ready to draw: its uniform, which blur it reads, and the pixels it can touch.
struct Prepared {
    uniform: PaneUniform,
    /// The key of the blur radius the pane reads, none for a pane that reads no blur.
    blur_key: Option<u32>,
    replace: bool,
    scissor: [u32; 4],
    /// The pixels the pane's backdrop is read from, its scissor grown by what the blur and the
    /// bend reach (`x0, y0, x1, y1`). A pane whose reach holds an earlier pane sees it.
    reach: [u32; 4],
}

impl Prepared {
    /// The pixels the pane is drawn in, `x0, y0, x1, y1`.
    fn visible(&self) -> [u32; 4] {
        let [x, y, w, h] = self.scissor;
        [x, y, x + w, y + h]
    }
}

fn overlap(a: [u32; 4], b: [u32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Splits panes, in order, into runs that can share one backdrop. A pane whose backdrop reaches an
/// earlier pane of the run starts a new run, which is the C# order of capture and composite: it
/// blurs what is drawn so far, the earlier pane included.
fn overlap_groups(prepared: &[Prepared]) -> Vec<std::ops::Range<usize>> {
    let mut groups = Vec::new();
    let mut start = 0;
    for (i, pane) in prepared.iter().enumerate() {
        if prepared[start..i]
            .iter()
            .any(|earlier| overlap(earlier.visible(), pane.reach))
        {
            groups.push(start..i);
            start = i;
        }
    }
    groups.push(start..prepared.len());
    groups
}

struct Gpu {
    blur_layout: horizon_gpu::BindGroupLayout,
    glass_layout: horizon_gpu::BindGroupLayout,
    sampler: horizon_gpu::Sampler,
    down: horizon_gpu::RenderPipeline,
    blur: horizon_gpu::RenderPipeline,
    copy: horizon_gpu::RenderPipeline,
    over: horizon_gpu::RenderPipeline,
    replace: horizon_gpu::RenderPipeline,
    blur_stride: u64,
    glass_stride: u64,
    panes: Option<horizon_gpu::Buffer>,
}

fn dynamic_uniform(size: u64) -> BindingType {
    BindingType::Buffer {
        ty: horizon_gpu::BufferBindingType::Uniform,
        has_dynamic_offset: true,
        min_binding_size: NonZeroU64::new(size),
    }
}

fn fullscreen(
    format: horizon_gpu::TextureFormat,
    device: &horizon_gpu::Device,
    label: &str,
    layout: &horizon_gpu::PipelineLayout,
    module: &horizon_gpu::ShaderModule,
    fragment: &str,
    blend: Option<horizon_gpu::BlendState>,
) -> horizon_gpu::RenderPipeline {
    device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: horizon_gpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(horizon_gpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(horizon_gpu::ColorTargetState {
                format,
                blend,
                write_mask: horizon_gpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        depth_stencil: None,
        multiview_mask: None,
        cache: crate::pipeline_store::of(device).cache(),
    })
}

impl Gpu {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(1);
        let sampler_entry = |binding| {
            layout_entry(
                binding,
                ShaderStages::FRAGMENT,
                BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
            )
        };
        let blur_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon glass blur"),
            entries: &[
                layout_entry(0, ShaderStages::FRAGMENT, shader_texture()),
                sampler_entry(1),
                layout_entry(
                    2,
                    ShaderStages::FRAGMENT,
                    dynamic_uniform(size_of::<BlurUniform>() as u64),
                ),
            ],
        });
        let glass_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon glass"),
            entries: &[
                layout_entry(0, ShaderStages::FRAGMENT, shader_texture()),
                layout_entry(1, ShaderStages::FRAGMENT, shader_texture()),
                sampler_entry(2),
                layout_entry(
                    3,
                    ShaderStages::FRAGMENT,
                    dynamic_uniform(size_of::<PaneUniform>() as u64),
                ),
            ],
        });
        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("Horizon glass"),
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_w: horizon_gpu::AddressMode::ClampToEdge,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let layouts = |label, layout| {
            device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            })
        };
        let blur_pipeline_layout = layouts("Horizon glass blur", &blur_layout);
        let glass_pipeline_layout = layouts("Horizon glass", &glass_layout);
        let blur_module = device.create_shader_module(horizon_gpu::include_wgsl!("glass_blur.wgsl"));
        let glass_module = device.create_shader_module(horizon_gpu::include_wgsl!("glass.wgsl"));
        Self {
            down: fullscreen(
                format,
                device,
                "Horizon glass shrink",
                &blur_pipeline_layout,
                &blur_module,
                "fs_down",
                None,
            ),
            blur: fullscreen(
                format,
                device,
                "Horizon glass blur",
                &blur_pipeline_layout,
                &blur_module,
                "fs_blur",
                None,
            ),
            copy: fullscreen(
                format,
                device,
                "Horizon glass backdrop",
                &glass_pipeline_layout,
                &glass_module,
                "fs_copy",
                None,
            ),
            over: fullscreen(
                format,
                device,
                "Horizon glass pane",
                &glass_pipeline_layout,
                &glass_module,
                "fs_glass",
                Some(horizon_gpu::BlendState::ALPHA_BLENDING),
            ),
            replace: fullscreen(
                format,
                device,
                "Horizon glass see-through pane",
                &glass_pipeline_layout,
                &glass_module,
                "fs_replace",
                None,
            ),
            blur_layout,
            glass_layout,
            sampler,
            blur_stride: (size_of::<BlurUniform>() as u64).next_multiple_of(align),
            glass_stride: (size_of::<PaneUniform>() as u64).next_multiple_of(align),
            panes: None,
        }
    }

    fn blur_bind(
        &self,
        device: &horizon_gpu::Device,
        view: &horizon_gpu::TextureView,
        params: &horizon_gpu::Buffer,
    ) -> horizon_gpu::BindGroup {
        device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("Horizon glass blur"),
            layout: &self.blur_layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(view),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Buffer(horizon_gpu::BufferBinding {
                        buffer: params,
                        offset: 0,
                        size: NonZeroU64::new(size_of::<BlurUniform>() as u64),
                    }),
                },
            ],
        })
    }
}

fn pass(
    encoder: &mut horizon_gpu::CommandEncoder,
    label: &str,
    view: &horizon_gpu::TextureView,
    pipeline: &horizon_gpu::RenderPipeline,
    bind: &horizon_gpu::BindGroup,
    offset: u32,
    scissor: Option<[u32; 4]>,
) {
    let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: horizon_gpu::Operations {
                // A clear would wipe all of the attachment, a part keeps the rest as it was.
                load: if scissor.is_some() {
                    horizon_gpu::LoadOp::Load
                } else {
                    horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT)
                },
                store: horizon_gpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    if let Some([x, y, w, h]) = scissor {
        pass.set_scissor_rect(x, y, w, h);
    }
    pass.set_bind_group(0, bind, &[offset]);
    pass.draw(0..3, 0..1);
}

fn half(size: [u32; 2]) -> [u32; 2] {
    [(size[0] / 2).max(1), (size[1] / 2).max(1)]
}

/// How many levels the blur of a radius is worked out at: one at half the size of the picture, a
/// quarter from [`QUARTER_FROM`], and again halved while the blur is still big at the size it is at.
fn blur_depth(radius: f32, size: [u32; 2]) -> usize {
    if radius < QUARTER_FROM {
        return 1;
    }
    let mut at = half(half(size));
    let mut factor = 4.;
    let mut depth = 2;
    while depth < 2 + MOST_DEEPER && radius / factor > DEEPER_FROM && at[0] >= 8 && at[1] >= 8 {
        at = half(at);
        factor *= 2.;
        depth += 1;
    }
    depth
}

/// The shrunk pictures and scratch of one blur, with the bind groups between them.
struct Blur {
    size: [u32; 2],
    levels: Vec<RenderTarget>,
    scratch: RenderTarget,
    params: horizon_gpu::Buffer,
    /// Level i-1 into level i, for i from 1.
    downs: Vec<horizon_gpu::BindGroup>,
    sideways: horizon_gpu::BindGroup,
    upwards: horizon_gpu::BindGroup,
}

impl Blur {
    fn new(
        gpu: &GraphicsDevice,
        format: crate::TargetFormat,
        g: &Gpu,
        size: [u32; 2],
        depth: usize,
    ) -> Result<Self, GraphicsError> {
        let mut levels = Vec::with_capacity(depth);
        let mut at = size;
        for _ in 0..depth {
            at = half(at);
            levels.push(gpu.target_with_format(at[0], at[1], format)?);
        }
        let scratch = gpu.target_with_format(at[0], at[1], format)?;
        let params = crate::renderer::uniform(
            &gpu.device,
            "Horizon glass blur",
            g.blur_stride * (depth as u64 + 2),
        );
        let downs = (1..depth)
            .map(|i| g.blur_bind(&gpu.device, levels[i - 1].view(), &params))
            .collect();
        let last = &levels[depth - 1];
        Ok(Self {
            size,
            sideways: g.blur_bind(&gpu.device, last.view(), &params),
            upwards: g.blur_bind(&gpu.device, scratch.view(), &params),
            levels,
            scratch,
            params,
            downs,
        })
    }

    fn result(&self) -> &RenderTarget {
        &self.levels[self.levels.len() - 1]
    }

    /// Record the shrinks and the rounds of the blur of a picture by a radius in its pixels.
    /// With a `region` (`x, y, width, height` in pixels of the picture) only that part of every
    /// level is worked out, the sideways passes still cover all of their target because the up and
    /// down passes read rows beside the part (`GaussianBlur.Blur`).
    fn encode(
        &self,
        gpu: &GraphicsDevice,
        g: &Gpu,
        encoder: &mut horizon_gpu::CommandEncoder,
        source: &RenderTarget,
        radius: f32,
        region: Option<[u32; 4]>,
    ) {
        let n = self.levels.len();
        let last = self.result().size();
        let factor = self.size[0] as f32 / last[0] as f32;
        let here = radius / factor;
        let rounds = ((here / (RADIUS_PER_ROUND * 0.5)).ceil() as u32).clamp(1, MAX_ROUNDS);
        let step = here / (rounds as f32).sqrt() / TAP_REACH;

        let stride = g.blur_stride as usize;
        let mut bytes = vec![0u8; stride * (n + 2)];
        let mut put = |slot: usize, uniform: BlurUniform| {
            let at = slot * stride;
            bytes[at..at + size_of::<BlurUniform>()].copy_from_slice(bytemuck::bytes_of(&uniform));
        };
        put(
            0,
            BlurUniform {
                texel: [1. / self.size[0] as f32, 1. / self.size[1] as f32],
                step: [0.; 2],
            },
        );
        for i in 1..n {
            let from = self.levels[i - 1].size();
            put(
                i,
                BlurUniform {
                    texel: [1. / from[0] as f32, 1. / from[1] as f32],
                    step: [0.; 2],
                },
            );
        }
        put(
            n,
            BlurUniform {
                texel: [0.; 2],
                step: [step / last[0] as f32, 0.],
            },
        );
        put(
            n + 1,
            BlurUniform {
                texel: [0.; 2],
                step: [0., step / last[1] as f32],
            },
        );
        gpu.queue.write_buffer(&self.params, 0, &bytes);

        let offset = |slot: usize| (slot * stride) as u32;
        let part = |level: &RenderTarget| {
            region.and_then(|r| blur_level_scissor(self.size, level.size(), r))
        };
        let first = g.blur_bind(&gpu.device, source.view(), &self.params);
        pass(
            encoder,
            "Horizon glass shrink",
            self.levels[0].view(),
            &g.down,
            &first,
            offset(0),
            part(&self.levels[0]),
        );
        for i in 1..n {
            pass(
                encoder,
                "Horizon glass shrink",
                self.levels[i].view(),
                &g.down,
                &self.downs[i - 1],
                offset(i),
                part(&self.levels[i]),
            );
        }
        for _ in 0..rounds {
            pass(
                encoder,
                "Horizon glass blur sideways",
                self.scratch.view(),
                &g.blur,
                &self.sideways,
                offset(n),
                None,
            );
            pass(
                encoder,
                "Horizon glass blur upwards",
                self.levels[n - 1].view(),
                &g.blur,
                &self.upwards,
                offset(n + 1),
                part(&self.levels[n - 1]),
            );
        }
    }
}

/// What a blur was last worked out from, so that the next invocation can show it again when the
/// picture behind is known to be the same.
#[derive(Clone, Copy)]
struct BlurStamp {
    /// Hash of the caller's backdrop version, the run and the panes drawn before the run.
    key: u64,
    /// The part of the picture that was worked out, `x, y, width, height`.
    region: [u32; 4],
    /// The invocation it was made in.
    made: u64,
}

/// A blur is shown again for at most this many invocations, whatever the caller's version says.
const REUSE_INVOCATIONS: u64 = 240;
/// The grid regions of a reused blur are worked out on, as `UICompositor.GlassCaptureRegion`.
const REGION_GRID: u32 = 128;

fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn region_contains(outer: [u32; 4], inner: [u32; 4]) -> bool {
    outer[0] <= inner[0]
        && outer[1] <= inner[1]
        && outer[0] + outer[2] >= inner[0] + inner[2]
        && outer[1] + outer[3] >= inner[1] + inner[3]
}

/// The part of a picture of `picture` pixels that the panes of `reaches` (pixels of an output of
/// `output` pixels) read, on a grid of [`REGION_GRID`] so that a pane that moves a little stays
/// inside it.
fn blur_region(reaches: &[[u32; 4]], output: [u32; 2], picture: [u32; 2]) -> [u32; 4] {
    let mut x0 = u32::MAX;
    let mut y0 = u32::MAX;
    let mut x1 = 0;
    let mut y1 = 0;
    for r in reaches {
        x0 = x0.min(r[0]);
        y0 = y0.min(r[1]);
        x1 = x1.max(r[2]);
        y1 = y1.max(r[3]);
    }
    if x0 >= x1 || y0 >= y1 {
        return [0, 0, picture[0], picture[1]];
    }
    let scale = |v: u32, from: u32, to: u32, up: bool| {
        let n = u64::from(v) * u64::from(to);
        let d = u64::from(from.max(1));
        (if up { n.div_ceil(d) } else { n / d }) as u32
    };
    let grid = |lo: u32, hi: u32, limit: u32| {
        let a = lo / REGION_GRID * REGION_GRID;
        let b = hi
            .div_ceil(REGION_GRID)
            .saturating_mul(REGION_GRID)
            .min(limit);
        (a.min(limit.saturating_sub(1)), b.max(a + 1).min(limit))
    };
    let (ax, bx) = grid(
        scale(x0, output[0], picture[0], false),
        scale(x1, output[0], picture[0], true),
        picture[0],
    );
    let (ay, by) = grid(
        scale(y0, output[1], picture[1], false),
        scale(y1, output[1], picture[1], true),
        picture[1],
    );
    [ax, ay, bx - ax, by - ay]
}

struct BlurSlot {
    /// The radius in half pixels this slot blurs.
    key: u32,
    /// The size of the picture it blurs.
    size: [u32; 2],
    blur: Option<Blur>,
    used: u64,
    stamp: Option<BlurStamp>,
}

/// Panes of glass laid over a picture. Fill [`GlassEffect::panes`] before each frame.
pub struct GlassEffect {
    /// The panes to draw, in order, each over the ones before it.
    pub panes: Vec<GlassParams>,
    /// Pixels of the output in one pixel of the UI the panes are in.
    pub scale: f32,
    attachment: super::Attachment,
    gpu: Option<Gpu>,
    slots: Vec<BlurSlot>,
    frame: u64,
    /// What is behind a run of panes that comes after another run, the picture so far.
    chain: [Option<RenderTarget>; 2],
    chain_used: u64,
    /// The caller's version of what is behind the panes. `None` (the default) never shows a blur
    /// again, every invocation works its blurs out. With `Some(v)` a blur is shown again when `v`,
    /// the size of the picture, the radius, the run and the panes drawn before the run are the
    /// same, the part it was worked out over holds the part the panes need, and it is under
    /// 240 invocations old. `v` has to change whenever anything that can show behind the glass
    /// changes: the scene, the UI under the glass, an earlier glass segment, the camera. Moving
    /// content that is not versioned must keep this `None`.
    pub backdrop_version: Option<u64>,
}

impl Default for GlassEffect {
    fn default() -> Self {
        Self {
            panes: Vec::new(),
            scale: 1.,
            attachment: Default::default(),
            gpu: None,
            slots: Vec::new(),
            frame: 0,
            chain: [None, None],
            chain_used: 0,
            backdrop_version: None,
        }
    }
}

impl GlassEffect {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_pane(mut self, pane: GlassParams) -> Self {
        self.panes.push(pane);
        self
    }
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
    pub fn push(&mut self, pane: GlassParams) {
        self.panes.push(pane);
    }
    /// Take every pane away, the next frame draws none.
    pub fn clear(&mut self) {
        self.panes.clear();
    }
    /// Release the blur targets, for a window that is minimized or a frame without glass.
    pub fn release(&mut self) {
        self.slots.clear();
        self.chain = [None, None];
    }
    /// How many blurs are kept and the bytes of their targets, for diagnostics.
    pub fn blur_memory(&self) -> (usize, u64) {
        let mut count = 0;
        let mut bytes = 0;
        for blur in self.slots.iter().filter_map(|s| s.blur.as_ref()) {
            count += 1;
            for t in blur.levels.iter().chain(std::iter::once(&blur.scratch)) {
                let [w, h] = t.size();
                bytes +=
                    u64::from(w) * u64::from(h) * u64::from(t.target_format().bytes_per_pixel());
            }
        }
        for t in self.chain.iter().flatten() {
            let [w, h] = t.size();
            bytes += u64::from(w) * u64::from(h) * u64::from(t.target_format().bytes_per_pixel());
        }
        (count, bytes)
    }

    /// How many runs the visible panes of a frame at `output` pixels fall into, and how many
    /// panes each holds. A pane whose backdrop reaches an earlier pane starts a run of its own and
    /// blurs the picture with that pane drawn in it, panes that do not touch share one backdrop.
    pub fn pane_runs(&self, output: [u32; 2]) -> Vec<usize> {
        let prepared = self.prepare([output[0].max(1), output[1].max(1)]);
        overlap_groups(&prepared)
            .into_iter()
            .map(|r| r.len())
            .collect()
    }

    /// The slot of a blur radius of a picture size, its own if there is one or room for one, else
    /// the nearest.
    fn slot_for(&mut self, key: u32, size: [u32; 2]) -> usize {
        let i = self.find_slot(key, size);
        self.slots[i].used = self.frame;
        i
    }

    fn find_slot(&mut self, key: u32, size: [u32; 2]) -> usize {
        if let Some(i) = self
            .slots
            .iter()
            .position(|s| s.key == key && s.size == size)
        {
            return i;
        }
        if self.slots.len() < MAX_BLURS {
            self.slots.push(BlurSlot {
                key,
                size,
                blur: None,
                used: 0,
                stamp: None,
            });
            return self.slots.len() - 1;
        }
        let frame = self.frame;
        if let Some(i) = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.used != frame)
            .min_by_key(|(_, s)| s.used)
            .map(|(i, _)| i)
        {
            self.slots[i].key = key;
            self.slots[i].size = size;
            self.slots[i].stamp = None;
            return i;
        }
        (0..self.slots.len())
            .min_by_key(|&i| self.slots[i].key.abs_diff(key))
            .unwrap_or(0)
    }

    fn prepare(&self, output: [u32; 2]) -> Vec<Prepared> {
        let (w, h) = (output[0] as f32, output[1] as f32);
        let scale = if self.scale.is_finite() && self.scale > 0. {
            self.scale
        } else {
            1.
        };
        let panes = self.panes.clone();
        let mut prepared = Vec::with_capacity(panes.len());
        for pane in panes {
            let opacity = pane.opacity.clamp(0., 1.);
            let r = pane.rect;
            if opacity <= 0.
                || ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite())
                || r.is_empty()
            {
                continue;
            }
            let rect = [
                pane.rect.x * scale,
                pane.rect.y * scale,
                pane.rect.right() * scale,
                pane.rect.bottom() * scale,
            ];
            let clip = pane.clip.map_or([-FAR, -FAR, FAR, FAR], |c| {
                [
                    c.x * scale,
                    c.y * scale,
                    c.right() * scale,
                    c.bottom() * scale,
                ]
            });
            // The scissor takes in a pixel more than the pane, for its anti-aliased edge.
            let cut = [
                clip[0].max(-1.),
                clip[1].max(-1.),
                clip[2].min(w + 1.),
                clip[3].min(h + 1.),
            ];
            let x0 = ((rect[0].max(cut[0]).floor() - 1.).clamp(0., w)) as u32;
            let y0 = ((rect[1].max(cut[1]).floor() - 1.).clamp(0., h)) as u32;
            let x1 = ((rect[2].min(cut[2]).ceil() + 1.).clamp(x0 as f32, w)) as u32;
            let y1 = ((rect[3].min(cut[3]).ceil() + 1.).clamp(y0 as f32, h)) as u32;
            if x1 <= x0 || y1 <= y0 {
                continue;
            }

            let radius = pane.blur.max(0.) * scale;
            let share = (radius / FULL_BLUR_RADIUS).clamp(0., 1.);
            let min_box = (rect[2] - rect[0]).min(rect[3] - rect[1]);
            let flat = matches!(
                pane.style,
                GlassStyle::Acrylic | GlassStyle::SeeThroughAcrylic | GlassStyle::Clean
            );
            let lens = pane.lens.unwrap_or(pane.bend / MAX_BEND).clamp(0., 1.);
            let optics = if flat {
                GlassOptics::FLAT
            } else {
                GlassOptics::compute(pane.bend * scale, lens, min_box)
            };
            let light = pane.tint.r * 0.2126 + pane.tint.g * 0.7152 + pane.tint.b * 0.0722 > 0.5;
            let uniform = PaneUniform {
                rect,
                clip: cut,
                tint: [
                    pane.tint.r,
                    pane.tint.g,
                    pane.tint.b,
                    (pane.tint.a * pane.dye()).clamp(0., 1.),
                ],
                texel: [1. / w, 1. / h],
                radius: pane.radius * scale,
                opacity,
                share,
                refraction: optics.refraction,
                bevel_depth: optics.bevel_depth,
                bevel_width: optics.bevel_width,
                magnify: optics.magnify,
                aberration: optics.aberration,
                pointer: pane
                    .pointer
                    .map_or([-FAR, -FAR], |p| [p.x * scale, p.y * scale]),
                headroom: pane.headroom.max(1.),
                mode: match pane.style {
                    GlassStyle::Glass => 0.,
                    GlassStyle::Clean => -1.,
                    GlassStyle::Acrylic => 1.,
                    GlassStyle::SeeThroughAcrylic => 2.,
                },
                backing: if light { LIGHT_BACKING } else { DARK_BACKING },
                pad: 0.,
            };
            // A blur is only made for a pane that shows any of it.
            let blur_key = (share > 0.001 && pane.style != GlassStyle::SeeThroughAcrylic)
                .then(|| (radius.max(FULL_BLUR_RADIUS) * 2.).round() as u32);
            // What the capture reads round the pane: the blur's taps and the bend's reads.
            let margin = if share > 0.001 {
                blur_margin(radius, output).max(0) as u32
            } else {
                2
            };
            let grow = margin.saturating_add(optics.padding().ceil() as u32);
            let reach = [
                x0.saturating_sub(grow),
                y0.saturating_sub(grow),
                x1.saturating_add(grow).min(output[0]),
                y1.saturating_add(grow).min(output[1]),
            ];
            prepared.push(Prepared {
                uniform,
                blur_key,
                replace: pane.style == GlassStyle::SeeThroughAcrylic,
                scissor: [x0, y0, x1 - x0, y1 - y0],
                reach,
            });
        }
        prepared
    }
}

impl GlassEffect {
    /// Makes sure the pictures a later run of panes reads exist, `runs - 1` of them up to two.
    fn ensure_chain(
        &mut self,
        gpu: &GraphicsDevice,
        runs: usize,
        format: crate::TargetFormat,
        size: [u32; 2],
    ) -> Result<(), GraphicsError> {
        for slot in self.chain.iter_mut().take(runs.saturating_sub(1)) {
            if slot.as_ref().is_none_or(|t| t.size() != size) {
                *slot = Some(gpu.target_with_format(size[0], size[1], format)?);
            }
        }
        Ok(())
    }
}

impl PostEffect for GlassEffect {
    fn is_active(&self) -> bool {
        !self.panes.is_empty()
    }

    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        if self.attachment.changed(ctx.gpu, ctx.output.format()) {
            self.release();
            self.gpu = None;
        }
        self.frame += 1;
        let frame = self.frame;
        let invocation = frame;
        let output_size = [ctx.output_size[0].max(1), ctx.output_size[1].max(1)];
        let prepared = self.prepare(output_size);
        let runs = overlap_groups(&prepared);

        // Blurs and pictures nobody has used for a while give their memory back.
        for slot in &mut self.slots {
            if slot.blur.is_some() && frame.saturating_sub(slot.used) > IDLE_FRAMES {
                slot.blur = None;
            }
        }
        if runs.len() > 1 {
            self.chain_used = frame;
            self.ensure_chain(ctx.gpu, runs.len(), ctx.output.target_format(), output_size)?;
        } else if frame.saturating_sub(self.chain_used) > IDLE_FRAMES {
            self.chain = [None, None];
        }
        if self.gpu.is_none() {
            self.gpu = Some(Gpu::new(ctx.gpu, ctx.output.format()));
        }

        // One blur per radius and per picture it reads. The first run reads the source, the later
        // ones the picture so far, which is the size of the output.
        let mut assigned: Vec<Option<usize>> = vec![None; prepared.len()];
        let mut needed: Vec<(usize, [u32; 2])> = Vec::new();
        for (r, run) in runs.iter().enumerate() {
            let size = if r == 0 {
                ctx.source.size()
            } else {
                output_size
            };
            for i in run.clone() {
                let Some(key) = prepared[i].blur_key else {
                    continue;
                };
                let slot = self.slot_for(key, size);
                assigned[i] = Some(slot);
                if !needed.contains(&(slot, size)) {
                    needed.push((slot, size));
                }
            }
        }
        let Some(g) = self.gpu.as_mut() else {
            return Ok(());
        };
        for (i, size) in needed {
            let slot = &mut self.slots[i];
            let radius = slot.key as f32 * 0.5;
            let depth = blur_depth(radius, size);
            if slot
                .blur
                .as_ref()
                .is_none_or(|b| b.size != size || b.levels.len() != depth)
            {
                slot.blur = Some(Blur::new(
                    ctx.gpu,
                    ctx.output.target_format(),
                    g,
                    size,
                    depth,
                )?);
                // What was shown again would be an empty picture.
                slot.stamp = None;
            }
        }

        // The panes' uniforms, one slot each.
        let device = &ctx.gpu.device;
        let stride = g.glass_stride as usize;
        let needed_bytes = (stride * prepared.len().max(1)) as u64;
        ctx.gpu.check_buffer(needed_bytes)?;
        if g.panes.as_ref().is_none_or(|b| b.size() < needed_bytes) {
            g.panes = Some(crate::renderer::uniform(
                device,
                "Horizon glass panes",
                needed_bytes.next_power_of_two(),
            ));
        }
        let g: &Gpu = g;
        let Some(panes) = g.panes.as_ref() else {
            return Ok(());
        };
        let mut bytes = vec![0u8; stride * prepared.len().max(1)];
        for (i, p) in prepared.iter().enumerate() {
            let at = i * stride;
            bytes[at..at + size_of::<PaneUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&p.uniform));
        }
        ctx.gpu.queue.write_buffer(panes, 0, &bytes);

        // The source and the blur a pane reads, the source again for those that read none.
        let glass_bind = |sharp: &horizon_gpu::TextureView, blur: &horizon_gpu::TextureView| {
            device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("Horizon glass"),
                layout: &g.glass_layout,
                entries: &[
                    horizon_gpu::BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(sharp),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(blur),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&g.sampler),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 3,
                        resource: BindingResource::Buffer(horizon_gpu::BufferBinding {
                            buffer: panes,
                            offset: 0,
                            size: NonZeroU64::new(size_of::<PaneUniform>() as u64),
                        }),
                    },
                ],
            })
        };

        let mut encoder = ctx.gpu.encoder("Horizon glass");
        let last = runs.len() - 1;
        for (r, run) in runs.iter().enumerate() {
            let chain_ref = |index: usize| {
                self.chain[index]
                    .as_ref()
                    .ok_or_else(|| super::pass_error("glass picture missing"))
            };
            let source: &RenderTarget = if r == 0 {
                ctx.source
            } else {
                chain_ref((r - 1) % 2)?
            };
            let destination: &RenderTarget = if r == last {
                ctx.output
            } else {
                chain_ref(r % 2)?
            };

            // The blurs of the run, of the picture it reads. A blur that is known to be of the
            // same picture over a part that holds what the panes need is shown again.
            let mut blurs: Vec<(usize, horizon_gpu::BindGroup)> = Vec::new();
            let picture = source.size();
            let earlier = prepared[..run.start].iter().fold(
                self.backdrop_version
                    .map(|v| fnv(0xcbf2_9ce4_8422_2325, &v.to_le_bytes())),
                |hash, p| hash.map(|h| fnv(h, bytemuck::bytes_of(&p.uniform))),
            );
            for i in run.clone() {
                let Some(slot) = assigned[i] else { continue };
                if blurs.iter().any(|(s, _)| *s == slot) {
                    continue;
                }
                let reaches: Vec<[u32; 4]> = run
                    .clone()
                    .filter(|j| assigned[*j] == Some(slot))
                    .map(|j| prepared[j].reach)
                    .collect();
                let region = blur_region(&reaches, output_size, picture);
                let BlurSlot {
                    key, blur, stamp, ..
                } = &mut self.slots[slot];
                let Some(blur) = blur.as_ref().filter(|b| b.size == picture) else {
                    continue;
                };
                let version = earlier.map(|h| {
                    let mut h = fnv(h, &(run.start as u64).to_le_bytes());
                    h = fnv(h, &key.to_le_bytes());
                    h = fnv(h, &picture[0].to_le_bytes());
                    fnv(h, &picture[1].to_le_bytes())
                });
                let reuse = match (version, *stamp) {
                    (Some(v), Some(s)) => {
                        s.key == v
                            && region_contains(s.region, region)
                            && invocation.saturating_sub(s.made) <= REUSE_INVOCATIONS
                    }
                    _ => false,
                };
                if !reuse {
                    blur.encode(
                        ctx.gpu,
                        g,
                        &mut encoder,
                        source,
                        *key as f32 * 0.5,
                        Some(region),
                    );
                    *stamp = version.map(|key| BlurStamp {
                        key,
                        region,
                        made: invocation,
                    });
                }
                blurs.push((slot, glass_bind(source.view(), blur.result().view())));
            }
            let plain = glass_bind(source.view(), source.view());

            let mut rp = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("Horizon glass"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: destination.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            // What is behind the panes, then the panes over it.
            rp.set_pipeline(&g.copy);
            rp.set_bind_group(0, &plain, &[0]);
            rp.draw(0..3, 0..1);
            for i in run.clone() {
                let p = &prepared[i];
                let bind = assigned[i]
                    .and_then(|s| blurs.iter().find(|(slot, _)| *slot == s))
                    .map_or(&plain, |(_, b)| b);
                let [x, y, w, h] = p.scissor;
                rp.set_scissor_rect(x, y, w, h);
                rp.set_pipeline(if p.replace { &g.replace } else { &g.over });
                rp.set_bind_group(0, bind, &[(i * stride) as u32]);
                rp.draw(0..3, 0..1);
            }
        }
        ctx.gpu.submit(encoder);
        Ok(())
    }
}
