use super::pool::{PooledTarget, TargetPool};
use super::post::{COPY_WGSL, DualInputShader, GaussianBlurKernel, MIX_WGSL, SingleInputShader};
use horizon_core::Color;
use horizon_graphics::{GraphicsDevice, GraphicsError};
use std::f32::consts::FRAC_PI_2;

/// Easing curves used by C# `SceneTransition` subclasses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransitionCurve {
    #[default]
    Linear,
    InQuad,
    OutQuad,
    InOutSine,
    OutCubic,
}

impl TransitionCurve {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::InQuad => t * t,
            Self::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Self::InOutSine => 0.5 - 0.5 * (std::f32::consts::PI * t).cos(),
            Self::OutCubic => {
                let u = 1.0 - t;
                1.0 - u * u * u
            }
        }
    }
}

/// Visual kind for a 2D screen transition, mirroring C# `FadeTransition`,
/// `CrossfadeTransition`, `BlurTransition`, and `RotTransition`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransitionKind {
    Fade {
        color: Color,
    },
    Crossfade,
    Blur {
        radius: f32,
    },
    Rot {
        color: Color,
        edge_color: Color,
        blotch_size: f32,
        pixel_size: f32,
        seed: f32,
    },
}

/// Full timing + style specification for a 2D screen transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionSpec2D {
    pub kind: TransitionKind,
    pub out_time: f32,
    pub in_time: f32,
    pub out_curve: TransitionCurve,
    pub in_curve: TransitionCurve,
}

impl TransitionSpec2D {
    pub fn fade(color: Color, out_time: f32, in_time: f32) -> Self {
        Self {
            kind: TransitionKind::Fade { color },
            out_time: sanitize_nonneg(out_time, 0.2),
            in_time: sanitize_nonneg(in_time, 0.3),
            out_curve: TransitionCurve::InQuad,
            in_curve: TransitionCurve::OutQuad,
        }
    }

    pub fn crossfade(in_time: f32) -> Self {
        Self {
            kind: TransitionKind::Crossfade,
            out_time: 0.0,
            in_time: sanitize_nonneg(in_time, 0.3),
            out_curve: TransitionCurve::Linear,
            in_curve: TransitionCurve::OutCubic,
        }
    }

    pub fn blur(radius: f32, out_time: f32, in_time: f32) -> Self {
        Self {
            kind: TransitionKind::Blur {
                radius: sanitize_nonneg(radius, 18.0),
            },
            out_time: sanitize_nonneg(out_time, 0.25),
            in_time: sanitize_nonneg(in_time, 0.35),
            out_curve: TransitionCurve::OutQuad,
            in_curve: TransitionCurve::InOutSine,
        }
    }

    pub fn rot(color: Color, edge_color: Color, seed: f32) -> Self {
        let clean_seed = if seed.is_finite() {
            seed.rem_euclid(64.0)
        } else {
            0.0
        };
        Self {
            kind: TransitionKind::Rot {
                color,
                edge_color,
                blotch_size: 0.2,
                pixel_size: 4.0,
                seed: clean_seed,
            },
            out_time: 0.45,
            in_time: 0.50,
            out_curve: TransitionCurve::Linear,
            in_curve: TransitionCurve::Linear,
        }
    }
}

fn sanitize_nonneg(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        fallback
    }
}

fn pack_rgb8(color: Color) -> u32 {
    let ch = |v: f32| -> u32 {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u32
        } else {
            0
        }
    };
    ch(color.r) | (ch(color.g) << 8) | (ch(color.b) << 16)
}

impl Default for TransitionSpec2D {
    fn default() -> Self {
        Self::fade(Color::BLACK, 0.2, 0.3)
    }
}

/// Result of advancing a [`TransitionPlayer2D`] by `dt`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TransitionProgress {
    pub active: bool,
    pub arriving: bool,
    pub cover: f32,
    pub swapped_this_step: bool,
    pub finished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Covering,
    Arriving,
}

/// WebGPU implementation of C# `ScreenTransition`s (`Fade`, `Crossfade`, `Blur`, `Rot`).
#[derive(Default)]
pub struct TransitionPlayer2D {
    spec: Option<TransitionSpec2D>,
    phase: Option<Phase>,
    elapsed: f32,
    cover: f32,
    manual_cover: bool,
    old_share: f32,
    outgoing: Option<PooledTarget>,
    stale_outgoing: Vec<PooledTarget>,

    copy: Option<SingleInputShader>,
    fade: Option<SingleInputShader>,
    rot: Option<SingleInputShader>,
    mix: Option<DualInputShader>,
    blur: GaussianBlurKernel,
}

impl TransitionPlayer2D {
    const BLUR_OLD_SCENE_GONE: f32 = 0.5;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.spec.is_some()
    }

    pub fn is_arriving(&self) -> bool {
        self.phase == Some(Phase::Arriving)
    }

    pub fn cover(&self) -> f32 {
        self.cover
    }

    pub fn start(&mut self, spec: TransitionSpec2D) {
        if let Some(old) = self.outgoing.take() {
            self.stale_outgoing.push(old);
        }
        self.spec = Some(spec);
        self.phase = Some(if spec.out_time <= 0.0 {
            Phase::Arriving
        } else {
            Phase::Covering
        });
        self.elapsed = 0.0;
        self.cover = if spec.out_time <= 0.0 { 1.0 } else { 0.0 };
        self.manual_cover = false;
        self.old_share = 0.0;
    }

    /// Sets cover/phase directly when driven by an external `SceneManager` transition clock.
    pub fn set_manual(&mut self, spec: TransitionSpec2D, cover: f32, arriving: bool) {
        self.spec = Some(spec);
        self.phase = Some(if arriving {
            Phase::Arriving
        } else {
            Phase::Covering
        });
        self.cover = if cover.is_finite() {
            cover.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.manual_cover = true;
    }

    pub fn cancel(&mut self) {
        self.spec = None;
        self.phase = None;
        self.elapsed = 0.0;
        self.cover = 0.0;
        self.old_share = 0.0;
        if let Some(old) = self.outgoing.take() {
            self.stale_outgoing.push(old);
        }
    }

    pub(crate) fn drain_stale_into(&mut self, pool: &mut TargetPool, retired: &mut Vec<u64>) {
        for stale in self.stale_outgoing.drain(..) {
            pool.recycle(stale, retired);
        }
    }

    pub(crate) fn cancel_into(&mut self, pool: &mut TargetPool, retired: &mut Vec<u64>) {
        self.cancel();
        self.drain_stale_into(pool, retired);
    }

    pub(crate) fn reset_gpu(&mut self) {
        self.outgoing = None;
        self.stale_outgoing.clear();
        self.copy = None;
        self.fade = None;
        self.rot = None;
        self.mix = None;
        self.blur.reset_gpu();
    }

    pub fn advance(&mut self, dt: f32) -> TransitionProgress {
        let Some(spec) = self.spec else {
            return TransitionProgress::default();
        };
        if self.manual_cover {
            return TransitionProgress {
                active: true,
                arriving: self.phase == Some(Phase::Arriving),
                cover: self.cover,
                swapped_this_step: false,
                finished: false,
            };
        }

        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let mut swapped_this_step = false;

        match self.phase {
            Some(Phase::Covering) => {
                self.elapsed += dt;
                let dur = spec.out_time.max(f32::EPSILON);
                let raw = (self.elapsed / dur).clamp(0.0, 1.0);
                self.cover = spec.out_curve.apply(raw);
                if raw >= 1.0 {
                    self.cover = 1.0;
                    self.phase = Some(Phase::Arriving);
                    self.elapsed = 0.0;
                    swapped_this_step = true;
                }
                TransitionProgress {
                    active: true,
                    arriving: false,
                    cover: self.cover,
                    swapped_this_step,
                    finished: false,
                }
            }
            Some(Phase::Arriving) => {
                self.elapsed += dt;
                let dur = spec.in_time.max(f32::EPSILON);
                let raw = (self.elapsed / dur).clamp(0.0, 1.0);
                self.cover = 1.0 - spec.in_curve.apply(raw);
                if raw >= 1.0 || spec.in_time <= 0.0 {
                    self.cancel();
                    return TransitionProgress {
                        active: false,
                        arriving: true,
                        cover: 0.0,
                        swapped_this_step: false,
                        finished: true,
                    };
                }
                TransitionProgress {
                    active: true,
                    arriving: true,
                    cover: self.cover,
                    swapped_this_step: false,
                    finished: false,
                }
            }
            None => TransitionProgress::default(),
        }
    }

    pub(crate) fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        pool: &mut TargetPool,
        current: PooledTarget,
        extent: [u32; 2],
        retired: &mut Vec<u64>,
    ) -> Result<PooledTarget, GraphicsError> {
        let Some(spec) = self.spec else {
            return Ok(current);
        };
        let arriving = self.phase == Some(Phase::Arriving);
        let cover = self.cover.clamp(0.0, 1.0);

        match spec.kind {
            TransitionKind::Fade { color } => {
                if cover <= 0.0 {
                    return Ok(current);
                }
                let fade = self.fade.get_or_insert_with(|| {
                    SingleInputShader::new(
                        gpu,
                        current.target().format(),
                        "Horizon 2D fade transition",
                        TRANSITION_FADE_WGSL,
                    )
                });
                let next = pool.acquire(gpu, extent)?;
                let alpha = (cover * color.a.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                fade.run(
                    gpu,
                    "Horizon 2D fade transition",
                    current.target(),
                    next.target(),
                    [
                        color.r.to_bits(),
                        color.g.to_bits(),
                        color.b.to_bits(),
                        alpha.to_bits(),
                        0,
                        0,
                        0,
                        0,
                    ],
                );
                pool.recycle(current, retired);
                Ok(next)
            }
            TransitionKind::Crossfade => {
                if !arriving {
                    if cover >= 1.0 || self.outgoing.is_none() {
                        let copy = self.copy.get_or_insert_with(|| {
                            SingleInputShader::new(
                                gpu,
                                current.target().format(),
                                "Horizon 2D crossfade grab",
                                COPY_WGSL,
                            )
                        });
                        if let Some(old) = self.outgoing.take() {
                            pool.recycle(old, retired);
                        }
                        let grabbed = pool.acquire(gpu, extent)?;
                        copy.run(
                            gpu,
                            "Horizon 2D crossfade grab",
                            current.target(),
                            grabbed.target(),
                            [0; 8],
                        );
                        self.outgoing = Some(grabbed);
                    }
                    return Ok(current);
                }
                let Some(outgoing) = self.outgoing.as_ref() else {
                    return Ok(current);
                };
                if outgoing.size() != extent || cover <= 0.0 {
                    return Ok(current);
                }
                let mix = self.mix.get_or_insert_with(|| {
                    DualInputShader::new(
                        gpu,
                        current.target().format(),
                        "Horizon 2D crossfade mix",
                        MIX_WGSL,
                    )
                });
                let next = pool.acquire(gpu, extent)?;
                mix.run(
                    gpu,
                    "Horizon 2D crossfade mix",
                    current.target(),
                    outgoing.target(),
                    next.target(),
                    [cover.to_bits(), 0, 0, 0],
                );
                pool.recycle(current, retired);
                Ok(next)
            }
            TransitionKind::Blur { radius } => {
                let effective_radius = radius.max(GaussianBlurKernel::FULL_RADIUS) * cover;
                let mut smear = pool.acquire(gpu, extent)?;
                self.blur.blur(
                    gpu,
                    pool,
                    current.target(),
                    smear.target(),
                    effective_radius,
                    retired,
                )?;

                if arriving {
                    let left = ((cover - Self::BLUR_OLD_SCENE_GONE)
                        / (1.0 - Self::BLUR_OLD_SCENE_GONE))
                        .clamp(0.0, 1.0);
                    self.old_share = self
                        .old_share
                        .min(0.5 - 0.5 * (FRAC_PI_2 * 2.0 * left).cos());
                }

                if self.old_share > 0.0
                    && let Some(outgoing) = self.outgoing.as_ref()
                    && outgoing.size() == extent
                {
                    let mix = self.mix.get_or_insert_with(|| {
                        DualInputShader::new(
                            gpu,
                            current.target().format(),
                            "Horizon 2D blur mix",
                            MIX_WGSL,
                        )
                    });
                    let blended = pool.acquire(gpu, extent)?;
                    mix.run(
                        gpu,
                        "Horizon 2D blur mix",
                        smear.target(),
                        outgoing.target(),
                        blended.target(),
                        [self.old_share.to_bits(), 0, 0, 0],
                    );
                    pool.recycle(smear, retired);
                    smear = blended;
                }

                if !arriving && cover >= 1.0 {
                    if let Some(old) = self.outgoing.take() {
                        pool.recycle(old, retired);
                    }
                    let copy = self.copy.get_or_insert_with(|| {
                        SingleInputShader::new(
                            gpu,
                            current.target().format(),
                            "Horizon 2D blur store",
                            COPY_WGSL,
                        )
                    });
                    let saved = pool.acquire(gpu, extent)?;
                    copy.run(
                        gpu,
                        "Horizon 2D blur store",
                        smear.target(),
                        saved.target(),
                        [0; 8],
                    );
                    self.outgoing = Some(saved);
                    self.old_share = 1.0;
                }

                let share = GaussianBlurKernel::share(effective_radius);
                let out = pool.acquire(gpu, extent)?;
                let mix = self.mix.get_or_insert_with(|| {
                    DualInputShader::new(
                        gpu,
                        current.target().format(),
                        "Horizon 2D blur resolve",
                        MIX_WGSL,
                    )
                });
                mix.run(
                    gpu,
                    "Horizon 2D blur resolve",
                    current.target(),
                    smear.target(),
                    out.target(),
                    [share.to_bits(), 0, 0, 0],
                );
                pool.recycle(smear, retired);
                pool.recycle(current, retired);
                Ok(out)
            }
            TransitionKind::Rot {
                color,
                edge_color,
                blotch_size,
                pixel_size,
                seed,
            } => {
                if cover <= 0.0 {
                    return Ok(current);
                }
                let rot = self.rot.get_or_insert_with(|| {
                    SingleInputShader::new(
                        gpu,
                        current.target().format(),
                        "Horizon 2D rot transition",
                        ROT_WGSL,
                    )
                });
                let next = pool.acquire(gpu, extent)?;
                let w = extent[0].max(1) as f32;
                let h = extent[1].max(1) as f32;
                let px = pixel_size.max(1.0);
                let blocks_x = w / px;
                let blocks_y = h / px;
                let blotch_px = (blotch_size.max(0.01) * h).max(1.0);
                let cells_x = w / blotch_px;
                let cells_y = h / blotch_px;
                let packed_color = pack_rgb8(color);
                let packed_edge = pack_rgb8(edge_color);

                rot.run(
                    gpu,
                    "Horizon 2D rot transition",
                    current.target(),
                    next.target(),
                    [
                        cover.to_bits(),
                        seed.to_bits(),
                        cells_x.to_bits(),
                        cells_y.to_bits(),
                        blocks_x.to_bits(),
                        blocks_y.to_bits(),
                        packed_color,
                        packed_edge,
                    ],
                );
                pool.recycle(current, retired);
                Ok(next)
            }
        }
    }
}

const TRANSITION_FADE_WGSL: &str = r#"
struct FadeUniforms {
    color: vec4<f32>,
    _pad: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: FadeUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let base = textureSample(source_tex, source_samp, in.uv);
    return vec4<f32>(mix(base.rgb, uniforms.color.rgb, uniforms.color.a), base.a);
}
"#;

const ROT_WGSL: &str = r#"
struct RotUniforms {
    cover_seed_cells: vec4<f32>,
    blocks_packed: vec4<u32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: RotUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

fn unpack_rgb(packed: u32) -> vec3<f32> {
    let r = f32(packed & 255u) / 255.0;
    let g = f32((packed >> 8u) & 255u) / 255.0;
    let b = f32((packed >> 16u) & 255u) / 255.0;
    return vec3<f32>(r, g, b);
}

fn gradient_at(corner: vec2<f32>, seed: f32) -> vec2<f32> {
    let angle = 6.2831853 * fract(sin(dot(corner, vec2<f32>(127.1, 311.7)) + seed) * 43758.5453);
    return vec2<f32>(cos(angle), sin(angle));
}

fn perlin(point: vec2<f32>, seed: f32) -> f32 {
    let corner = floor(point);
    let within = fract(point);
    let fade = within * within * within * (within * (within * 6.0 - 15.0) + 10.0);

    let bl = dot(gradient_at(corner, seed), within);
    let br = dot(gradient_at(corner + vec2<f32>(1.0, 0.0), seed), within - vec2<f32>(1.0, 0.0));
    let tl = dot(gradient_at(corner + vec2<f32>(0.0, 1.0), seed), within - vec2<f32>(0.0, 1.0));
    let tr = dot(gradient_at(corner + vec2<f32>(1.0, 1.0), seed), within - vec2<f32>(1.0, 1.0));

    return mix(mix(bl, br, fade.x), mix(tl, tr, fade.x), fade.y);
}

fn blotches(start: vec2<f32>, seed: f32) -> f32 {
    var point = start;
    var sum = 0.0;
    var weight = 0.5;
    var total = 0.0;
    for (var layer: i32 = 0; layer < 4; layer = layer + 1) {
        sum = sum + perlin(point, seed) * weight;
        total = total + weight;
        point = point * 2.03;
        weight = weight * 0.5;
    }
    return clamp(sum / total * 1.7 + 0.5, 0.0, 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let base = textureSample(source_tex, source_samp, in.uv);
    let cover = uniforms.cover_seed_cells.x;
    let seed = uniforms.cover_seed_cells.y;
    let cells = uniforms.cover_seed_cells.zw;
    let blocks = vec2<f32>(
        bitcast<f32>(uniforms.blocks_packed.x),
        bitcast<f32>(uniforms.blocks_packed.y)
    );
    let rot_color = unpack_rgb(uniforms.blocks_packed.z);
    let edge_color = unpack_rgb(uniforms.blocks_packed.w);

    let block = (floor(in.uv * blocks) + 0.5) / blocks;
    let noise = blotches(block * cells, seed);
    let stain_w = 0.16;
    let crust_w = 0.05;
    let front = cover * (1.0 + stain_w + crust_w);
    let behind = front - noise;
    if (behind <= 0.0) {
        return base;
    }
    if (behind < stain_w) {
        let stain = behind / stain_w;
        let alpha = stain * stain * 0.75;
        let col = mix(rot_color, edge_color, 0.35);
        return vec4<f32>(mix(base.rgb, col, alpha), base.a);
    }
    let crust = clamp((behind - stain_w) / crust_w, 0.0, 1.0);
    return vec4<f32>(mix(edge_color, rot_color, crust), 1.0);
}
"#;
