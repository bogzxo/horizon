use bytemuck::{Pod, Zeroable};

use crate::{GraphicsDevice, GraphicsError};

use super::blur::BlurParams;
use super::compat::{BLOOM_MOST_LEVELS, resolve_bloom_levels};
use super::target::EffectTexture;
use super::{Batch, FullscreenPass, PassOptions, PostContext, PostEffect, blit};

/// The pyramid is summed up, so it keeps half floats. C# keeps `R11G11B10F` here, which WebGPU
/// cannot render to without a feature.
const PYRAMID_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba16Float;

/// The most levels there can be, a picture halved this often is a few pixels across.
const MOST_LEVELS: usize = BLOOM_MOST_LEVELS as usize;

/// `BloomDownParams` of C#, 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DownParams {
    texel: [f32; 2],
    threshold: f32,
    first: i32,
}

/// `BloomMixParams` of C#, 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MixParams {
    intensity: f32,
    _pad: [f32; 3],
}

struct BloomPasses {
    down: FullscreenPass,
    up: FullscreenPass,
    mix: FullscreenPass,
}

impl BloomPasses {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Result<Self, GraphicsError> {
        let additive = horizon_gpu::BlendComponent {
            src_factor: horizon_gpu::BlendFactor::One,
            dst_factor: horizon_gpu::BlendFactor::One,
            operation: horizon_gpu::BlendOperation::Add,
        };
        Ok(Self {
            down: FullscreenPass::new_with(
                gpu,
                include_str!("bloom_threshold.wgsl"),
                "bloom-down",
                1,
                std::mem::size_of::<DownParams>() as u64,
                PYRAMID_FORMAT,
                None,
            )?,
            up: FullscreenPass::new_with(
                gpu,
                include_str!("bloom_upsample.wgsl"),
                "bloom-up",
                1,
                BlurParams::SIZE,
                PYRAMID_FORMAT,
                Some(horizon_gpu::BlendState {
                    color: additive,
                    alpha: additive,
                }),
            )?,
            mix: FullscreenPass::new(
                gpu,
                format,
                include_str!("bloom_mix.wgsl"),
                "bloom-mix",
                2,
                std::mem::size_of::<MixParams>() as u64,
            )?,
        })
    }
}

/// A glow round whatever is bright, a port of C# `BloomEffect`. What is over the threshold is
/// taken out of the picture and shrunk by halves a few times, each level a careful blur of the
/// one before so that nothing shimmers, then blown back up level by level with every size added
/// in, and laid over the picture by `intensity`. The whole effect is one submission.
pub struct BloomEffect {
    attachment: super::Attachment,
    passes_gpu: Option<BloomPasses>,
    downs: Vec<Option<EffectTexture>>,
    /// Brightest-channel level (0 to 1) below which pixels do not glow, softly, no hard edge.
    /// Default 0.7, as in C#.
    pub threshold_value: f32,
    /// Strength of the glow added back onto the scene, 0 for none. Default 0.35.
    pub intensity: f32,
    /// Legacy width request, `0` (the default) is not supplied. With `levels == 0`, 1 to 4 (more
    /// clamps to 4) gives `3 + passes` levels, so 2 is the C# default of 5. Explicit `levels` win.
    /// The rule lives in [`resolve_bloom_levels`](super::resolve_bloom_levels).
    pub passes: u32,
    /// How many times the picture is halved, which is how wide the glow is, 1 to 8. `0` (the
    /// default) is not supplied: the legacy `passes` decide, and with none there are 5 levels.
    pub levels: u32,
    /// How far the taps reach on the way back up, in pixels of each level. Default 1.0, as in
    /// C#. It has no legacy counterpart and `passes` does not touch it.
    pub radius: f32,
}

impl Default for BloomEffect {
    fn default() -> Self {
        Self {
            attachment: Default::default(),
            passes_gpu: None,
            downs: Vec::new(),
            threshold_value: 0.7,
            intensity: 0.35,
            passes: 0,
            levels: 0,
            radius: 1.0,
        }
    }
}

impl BloomEffect {
    /// C# `BloomEffect.Levels` default.
    pub const DEFAULT_LEVELS: u32 = super::compat::BLOOM_DEFAULT_LEVELS;

    pub fn new() -> Self {
        Self::default()
    }

    fn effective_intensity(&self) -> f32 {
        if self.intensity.is_finite() {
            self.intensity.max(0.0)
        } else {
            0.0
        }
    }

    /// The number of levels the pyramid has, from `levels` and the legacy `passes`.
    pub fn effective_levels(&self) -> u32 {
        resolve_bloom_levels(self.levels, self.passes)
    }

    /// Releases the pyramid, keeping the compiled passes.
    pub fn release_targets(&mut self) {
        self.downs.clear();
    }
}

/// The sizes of the levels of a pyramid over a picture of `size`, each half of the one before.
pub fn bloom_level_sizes(size: [u32; 2], levels: u32) -> Vec<[u32; 2]> {
    let mut at = size;
    (0..levels.clamp(1, BLOOM_MOST_LEVELS))
        .map(|_| {
            at = [(at[0] / 2).max(1), (at[1] / 2).max(1)];
            at
        })
        .collect()
}

impl PostEffect for BloomEffect {
    fn is_active(&self) -> bool {
        self.effective_intensity() > 0.0
    }

    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        if self.attachment.changed(ctx.gpu, ctx.output.format()) {
            self.passes_gpu = None;
            self.downs.clear();
        }
        let intensity = self.effective_intensity();
        if intensity <= 0.0 {
            return blit(ctx.gpu, ctx.source, ctx.output);
        }
        if self.passes_gpu.is_none() {
            self.passes_gpu = Some(BloomPasses::new(ctx.gpu, ctx.output.format())?);
        }

        let levels = (self.effective_levels() as usize).clamp(1, MOST_LEVELS);
        let sizes = bloom_level_sizes(ctx.source_size, levels as u32);
        // Levels that are no longer used give their memory back, the others are made anew when
        // the picture changes size.
        self.downs.truncate(levels);
        self.downs.resize_with(levels, || None);
        for (slot, size) in self.downs.iter_mut().zip(&sizes) {
            if slot.as_ref().is_none_or(|t| t.size() != *size) {
                *slot = Some(EffectTexture::new(
                    ctx.gpu,
                    size[0],
                    size[1],
                    PYRAMID_FORMAT,
                    "Horizon bloom level",
                )?);
            }
        }
        let missing = || super::pass_error("bloom level missing");
        let Some(passes) = self.passes_gpu.as_ref() else {
            return Err(super::pass_error("bloom passes missing"));
        };
        let mut views = Vec::with_capacity(levels);
        for slot in &self.downs {
            views.push(slot.as_ref().ok_or_else(missing)?);
        }

        // The whole glow is one submission, every pass of it with a slot of its own.
        let mut batch = Batch::new(ctx.gpu, "Horizon bloom");

        // The way down, the first level keeping only what is bright.
        let threshold = if self.threshold_value.is_finite() {
            self.threshold_value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut read_size = ctx.source_size;
        for (level, target) in views.iter().enumerate() {
            let params = DownParams {
                texel: [
                    1.0 / read_size[0].max(1) as f32,
                    1.0 / read_size[1].max(1) as f32,
                ],
                threshold,
                first: i32::from(level == 0),
            };
            let input = if level == 0 {
                ctx.source.view()
            } else {
                views[level - 1].view()
            };
            passes.down.encode(
                ctx.gpu,
                &mut batch,
                &[input],
                target.view(),
                bytemuck::bytes_of(&params),
                PassOptions::default(),
            )?;
            read_size = target.size();
        }

        // And back up, each level blown up and added onto the level of its size from the way down.
        let radius = if self.radius.is_finite() {
            self.radius.max(0.0)
        } else {
            1.0
        };
        for level in (0..levels.saturating_sub(1)).rev() {
            let low = views[level + 1];
            let [lw, lh] = low.size();
            let params = BlurParams {
                texel: [1.0 / lw.max(1) as f32, 1.0 / lh.max(1) as f32],
                radius,
                _pad: 0.0,
            };
            passes.up.encode(
                ctx.gpu,
                &mut batch,
                &[low.view()],
                views[level].view(),
                bytemuck::bytes_of(&params),
                PassOptions {
                    preserve: true,
                    scissor: None,
                },
            )?;
        }

        // Over the picture.
        let mix = MixParams {
            intensity,
            _pad: [0.0; 3],
        };
        passes.mix.encode(
            ctx.gpu,
            &mut batch,
            &[ctx.source.view(), views[0].view()],
            ctx.output.view(),
            bytemuck::bytes_of(&mix),
            PassOptions::default(),
        )?;
        batch.submit(ctx.gpu);
        Ok(())
    }
}
