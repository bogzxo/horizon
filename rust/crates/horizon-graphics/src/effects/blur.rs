use bytemuck::{Pod, Zeroable};

use crate::{GraphicsDevice, GraphicsError, RenderTarget};

use super::compat::resolve_blur_min_rounds;
use super::gaussian::{GaussianBlur, blur_level_scissor, blur_margin, blur_share};
use super::{Batch, FullscreenPass, PassOptions, PostContext, PostEffect, blit};

/// Uniform for `blur_h.wgsl`, `blur_v.wgsl` and `bloom_upsample.wgsl`:
/// the UV step of one tap and a radius multiplier.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct BlurParams {
    pub texel: [f32; 2],
    pub radius: f32,
    pub _pad: f32,
}

impl BlurParams {
    pub(super) const SIZE: u64 = std::mem::size_of::<Self>() as u64;

    pub(super) fn horizontal(step: f32, width: u32) -> Self {
        Self {
            texel: [step / width.max(1) as f32, 0.0],
            radius: step,
            _pad: 0.0,
        }
    }

    pub(super) fn vertical(step: f32, height: u32) -> Self {
        Self {
            texel: [0.0, step / height.max(1) as f32],
            radius: step,
            _pad: 0.0,
        }
    }
}

/// Lazily built H/V Gaussian passes shared by the blur effects.
pub(super) struct SeparableBlur {
    horizontal: FullscreenPass,
    vertical: FullscreenPass,
}

impl SeparableBlur {
    pub(super) fn new(
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
        label: &str,
    ) -> Result<Self, GraphicsError> {
        Ok(Self {
            horizontal: FullscreenPass::new(
                gpu,
                format,
                include_str!("blur_h.wgsl"),
                &format!("{label}-h"),
                1,
                BlurParams::SIZE,
            )?,
            vertical: FullscreenPass::new(
                gpu,
                format,
                include_str!("blur_v.wgsl"),
                &format!("{label}-v"),
                1,
                BlurParams::SIZE,
            )?,
        })
    }

    /// Records the blur of `a` in place using `b` as scratch: `a -> b` horizontally, then
    /// `b -> a` vertically, `rounds` times. Both targets must be the same size. `step` is the tap
    /// spacing in texels. Each pass has a slot of its own in the batch.
    ///
    /// With a `scissor` only that part of `a` is worked out by the vertical pass. The sideways
    /// pass always covers all of `b`, the way C# does it, because the vertical pass reads rows
    /// above and below the part.
    pub(super) fn encode(
        &self,
        gpu: &GraphicsDevice,
        batch: &mut Batch,
        a: &RenderTarget,
        b: &RenderTarget,
        step: f32,
        rounds: u32,
        scissor: Option<[u32; 4]>,
    ) -> Result<(), GraphicsError> {
        let [width, height] = a.size();
        for _ in 0..rounds {
            let h = BlurParams::horizontal(step, width);
            self.horizontal.encode(
                gpu,
                batch,
                &[a.view()],
                b.view(),
                bytemuck::bytes_of(&h),
                PassOptions::default(),
            )?;
            let v = BlurParams::vertical(step, height);
            self.vertical.encode(
                gpu,
                batch,
                &[b.view()],
                a.view(),
                bytemuck::bytes_of(&v),
                PassOptions {
                    preserve: false,
                    scissor,
                },
            )?;
        }
        Ok(())
    }
}

/// Makes `slot` hold a target of exactly `size`, reallocating only when it differs.
pub(super) fn ensure_target<'a>(
    gpu: &GraphicsDevice,
    format: crate::TargetFormat,
    slot: &'a mut Option<RenderTarget>,
    size: [u32; 2],
) -> Result<&'a RenderTarget, GraphicsError> {
    if slot.as_ref().is_none_or(|t| t.size() != size) {
        *slot = Some(gpu.target_with_format(size[0], size[1], format)?);
    }
    slot.as_ref()
        .ok_or_else(|| super::pass_error("target missing"))
}

/// Half-resolution size used by blur and bloom intermediates.
pub(super) fn half_size([width, height]: [u32; 2]) -> [u32; 2] {
    [(width / 2).max(1), (height / 2).max(1)]
}

/// Below this radius nothing shows and the picture is passed on as it is (`BlurEffect.MIN_RADIUS`).
const MIN_RADIUS: f32 = 0.05;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MixParams {
    amount: f32,
    _pad: [f32; 3],
}

/// Gaussian blur of the whole picture, a port of C# `BlurEffect` over `GaussianBlur`.
///
/// The radius is how far the taps reach in pixels of the picture, whatever `passes` is. A blur
/// under two pixels is laid over the sharp picture by its share so it comes on without a pop.
pub struct BlurEffect {
    attachment: super::Attachment,
    gaussian: GaussianBlur,
    mix: Option<FullscreenPass>,
    blurred: Option<RenderTarget>,
    /// Blur radius in source pixels.
    pub radius: f32,
    /// Legacy minimum number of rounds. `0` (the default) is not supplied: the rounds are what
    /// C# works out of the radius, 1 to 3. 1 to 4 (more clamps to 4) asks for at least that many
    /// rounds. The step is divided by the root of the rounds, so the reach stays `radius` and
    /// more rounds only smooth. The rule lives in
    /// [`resolve_blur_min_rounds`](super::resolve_blur_min_rounds).
    pub passes: u32,
    /// Blur only this part of the picture, `x, y, width, height` in pixels of the source, and
    /// pass the rest on sharp. The taps outside of the part that the blur reads are worked out
    /// too ([`blur_margin`]), the work is what the part and that margin cost. `None` is all of
    /// the picture.
    pub region: Option<[u32; 4]>,
}

impl Default for BlurEffect {
    fn default() -> Self {
        Self {
            attachment: Default::default(),
            gaussian: GaussianBlur::default(),
            mix: None,
            blurred: None,
            radius: 8.0,
            passes: 0,
            region: None,
        }
    }
}

impl BlurEffect {
    pub fn new(radius: f32) -> Self {
        Self {
            radius,
            ..Self::default()
        }
    }

    /// Releases the pyramid and the blurred picture, keeping the compiled passes.
    pub fn release_targets(&mut self) {
        self.gaussian.release_targets();
        self.blurred = None;
    }

    /// The radius that is blurred, the radius made sane: finite and not negative.
    pub fn effective_radius(&self) -> f32 {
        if self.radius.is_finite() {
            self.radius.max(0.0)
        } else {
            0.0
        }
    }

    /// The minimum number of rounds `passes` asks for, 0 for none.
    pub fn effective_min_rounds(&self) -> u32 {
        resolve_blur_min_rounds(self.passes)
    }
}

impl PostEffect for BlurEffect {
    fn is_active(&self) -> bool {
        self.effective_radius() >= MIN_RADIUS
    }

    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        if self.attachment.changed(ctx.gpu, ctx.output.format()) {
            self.gaussian = GaussianBlur::default();
            self.mix = None;
            self.blurred = None;
        }
        let radius = self.effective_radius();
        if radius < MIN_RADIUS {
            return blit(ctx.gpu, ctx.source, ctx.output);
        }
        let size = ctx.source.size();
        // The part that is blurred, grown by what the blur reads past it. All of the picture
        // when there is no part or the part is all of it.
        let part = self
            .region
            .filter(|r| r[2] > 0 && r[3] > 0)
            .filter(|r| blur_level_scissor(size, size, *r).is_some());
        let margin = blur_margin(radius, size).max(0) as u32;
        let grown = part.map(|[x, y, w, h]| {
            let x0 = x.saturating_sub(margin);
            let y0 = y.saturating_sub(margin);
            let x1 = x.saturating_add(w).saturating_add(margin).min(size[0]);
            let y1 = y.saturating_add(h).saturating_add(margin).min(size[1]);
            [
                x0,
                y0,
                x1.saturating_sub(x0).max(1),
                y1.saturating_sub(y0).max(1),
            ]
        });

        self.gaussian.ensure_passes(ctx.gpu, ctx.output.format())?;
        if self.mix.is_none() {
            self.mix = Some(FullscreenPass::new(
                ctx.gpu,
                ctx.output.format(),
                include_str!("mix.wgsl"),
                "blur-mix",
                2,
                std::mem::size_of::<MixParams>() as u64,
            )?);
        }
        let mut batch = Batch::new(ctx.gpu, "Horizon blur");
        if part.is_some() {
            // The rest of the picture passes on sharp, the part is drawn over it below.
            self.gaussian
                .encode_copy(ctx.gpu, &mut batch, ctx.source, ctx.output, None)?;
        }
        let min_rounds = resolve_blur_min_rounds(self.passes);
        let blurred = self.gaussian.blur(
            ctx.output.target_format(),
            ctx.gpu,
            &mut batch,
            ctx.source,
            radius,
            min_rounds,
            &mut self.blurred,
            grown,
        )?;
        let scissor = part.and_then(|r| blur_level_scissor(size, ctx.output.size(), r));
        let share = blur_share(radius);
        if share >= 1.0 {
            // Only the blurred picture shows, so the sharp one is not read.
            self.gaussian
                .encode_copy(ctx.gpu, &mut batch, blurred, ctx.output, scissor)?;
        } else {
            let Some(mix) = self.mix.as_ref() else {
                return Err(super::pass_error("blur mix missing"));
            };
            let params = MixParams {
                amount: share,
                _pad: [0.0; 3],
            };
            mix.encode(
                ctx.gpu,
                &mut batch,
                &[ctx.source.view(), blurred.view()],
                ctx.output.view(),
                bytemuck::bytes_of(&params),
                PassOptions {
                    preserve: false,
                    scissor,
                },
            )?;
        }
        batch.submit(ctx.gpu);
        Ok(())
    }
}
