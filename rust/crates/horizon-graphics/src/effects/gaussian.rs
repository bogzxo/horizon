//! The engine's Gaussian blur, a port of `Horizon/Rendering/Common/PostProcessing/GaussianBlur.cs`.
//!
//! The picture is shrunk to half its size (a quarter and further halves for a big radius), blurred
//! there in rounds of two passes, one sideways and one up and down, and the result is a picture of
//! half the size that whoever shows it lays over the sharp one by [`blur_share`].

use bytemuck::{Pod, Zeroable};

use crate::{GraphicsDevice, GraphicsError, RenderTarget};

use super::blur::{SeparableBlur, ensure_target, half_size};
use super::{Batch, COPY_WGSL, FullscreenPass, PassOptions, pass_error};

/// The radius from which the blurred picture is shown by itself. Below it, it is blended with the
/// sharp one.
const FULL_RADIUS: f32 = 2.0;
/// From this radius (pixels of the picture) the blur is worked out at a quarter of the size.
const QUARTER_FROM: f32 = 12.0;
/// The furthest read of the blur shader, in steps. A radius is divided by it to get the step.
const TAP_REACH: f32 = 3.25;
/// One round only reaches so far before the gaps between its reads show.
const RADIUS_PER_ROUND: f32 = 8.0;
const MAX_ROUNDS: u32 = 3;
/// Past this radius in pixels of the level it is blurred at, it is halved again first.
const DEEPER_FROM: f32 = 12.0;
const MOST_DEEPER: usize = 3;

/// How much of the blurred picture to show over the sharp one for a radius, 0 for none of it to 1
/// for nothing else. `GaussianBlur.Share`.
pub fn blur_share(radius: f32) -> f32 {
    if radius.is_nan() {
        0.0
    } else {
        (radius / FULL_RADIUS).clamp(0.0, 1.0)
    }
}

fn sane(radius: f32) -> f32 {
    if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    }
}

fn quarter_size([w, h]: [u32; 2]) -> [u32; 2] {
    [(w / 4).max(1), (h / 4).max(1)]
}

/// Levels past the quarter and the factor of the level the taps run at, for a quarter blur.
fn deeper_plan(radius: f32, size: [u32; 2]) -> (usize, f32) {
    let mut at = quarter_size(size);
    let mut factor = 4.0f32;
    let mut depth = 0;
    while depth < MOST_DEEPER && radius / factor > DEEPER_FROM && at[0] >= 8 && at[1] >= 8 {
        at = half_size(at);
        factor *= 2.0;
        depth += 1;
    }
    (depth, factor)
}

/// What a blur of a radius does to a picture of a size: where its taps run and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurPlan {
    /// Worked out at a quarter of the size or less rather than at half.
    pub quarter: bool,
    /// Halvings past the quarter, 0 to 3.
    pub depth: usize,
    /// Pixels of the picture in a pixel of the level the taps run at.
    pub factor: f32,
    /// Rounds of a sideways and an up and down pass, 1 to 3, up to 4 for a legacy minimum.
    pub rounds: u32,
    /// The distance between the reads of a pass, in pixels of the level the taps run at.
    pub step: f32,
    /// The size of the level the taps run at.
    pub level: [u32; 2],
    /// The size of the blurred picture, half of the source.
    pub result: [u32; 2],
}

/// Works out a blur of `radius` pixels of a picture of `size`.
pub fn blur_plan(radius: f32, size: [u32; 2]) -> BlurPlan {
    blur_plan_with(radius, size, 0)
}

/// [`blur_plan`] with at least `min_rounds` rounds (0 for none, see the legacy `passes` rules in
/// `compat.rs`). The step is divided by the root of the rounds, so more rounds smooth the blur
/// and leave its reach at `radius`.
pub fn blur_plan_with(radius: f32, size: [u32; 2], min_rounds: u32) -> BlurPlan {
    let radius = sane(radius);
    let result = half_size(size);
    let floor = min_rounds.min(super::compat::BLUR_MOST_LEGACY_ROUNDS);
    if radius < QUARTER_FROM {
        let rounds = ((radius / RADIUS_PER_ROUND).ceil() as u32)
            .clamp(1, MAX_ROUNDS)
            .max(floor);
        return BlurPlan {
            quarter: false,
            depth: 0,
            factor: 2.0,
            rounds,
            step: radius * 0.5 / (rounds as f32).sqrt() / TAP_REACH,
            level: result,
            result,
        };
    }
    let (depth, factor) = deeper_plan(radius, size);
    let here = radius / factor;
    let rounds = ((here / (RADIUS_PER_ROUND * 0.5)).ceil() as u32)
        .clamp(1, MAX_ROUNDS)
        .max(floor);
    let mut level = quarter_size(size);
    for _ in 0..depth {
        level = half_size(level);
    }
    BlurPlan {
        quarter: true,
        depth,
        factor,
        rounds,
        step: here / (rounds as f32).sqrt() / TAP_REACH,
        level,
        result,
    }
}

/// How many full-resolution pixels outside a blurred region the blur's taps and downsampling can
/// reach. `GaussianBlur.Margin`.
pub fn blur_margin(radius: f32, size: [u32; 2]) -> i32 {
    if !(radius > 0.0) || !radius.is_finite() {
        return 4;
    }
    let plan = blur_plan(radius, size);
    let value: i64 = if !plan.quarter {
        let rounds = i64::from(plan.rounds);
        (radius * (plan.rounds as f32).sqrt()).ceil() as i64 + 4 * rounds + 6
    } else {
        let here = radius / plan.factor;
        let rounds = i64::from(plan.rounds);
        let f = plan.factor as i64;
        let taps = (here / (plan.rounds as f32).sqrt()).ceil() as i64;
        5 * f - 6 + f * rounds * (taps + 1)
    };
    value.clamp(0, i64::from(i32::MAX)) as i32
}

/// The rectangle of a level of `level` pixels that a region (`x, y, width, height`) of a picture
/// of `full` pixels falls in, grown to whole pixels, or `None` when the region is all of the
/// picture. `GaussianBlur.ApplyLevelScissor`. Always inside the level and at least a pixel.
pub fn blur_level_scissor(full: [u32; 2], level: [u32; 2], region: [u32; 4]) -> Option<[u32; 4]> {
    let [rx, ry, rw, rh] = region;
    let (fw, fh) = (u64::from(full[0].max(1)), u64::from(full[1].max(1)));
    let (lw, lh) = (u64::from(level[0].max(1)), u64::from(level[1].max(1)));
    let (rx, ry) = (u64::from(rx), u64::from(ry));
    let (rx1, ry1) = (rx + u64::from(rw), ry + u64::from(rh));
    if rx == 0 && ry == 0 && rx1 >= fw && ry1 >= fh {
        return None;
    }
    let axis = |lo: u64, hi: u64, full: u64, level: u64| {
        let a = (lo * level / full).min(level - 1);
        let b = ((hi * level).div_ceil(full)).min(level);
        let len = b.saturating_sub(a).max(1).min(level - a);
        (a as u32, len as u32)
    };
    let (x, w) = axis(rx, rx1, fw, lw);
    let (y, h) = axis(ry, ry1, fh, lh);
    Some([x, y, w, h])
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DownsampleParams {
    texel: [f32; 2],
    _pad: [f32; 2],
}

struct Passes {
    copy: FullscreenPass,
    downsample: FullscreenPass,
    blur: SeparableBlur,
}

impl Passes {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Result<Self, GraphicsError> {
        Ok(Self {
            copy: FullscreenPass::new(gpu, format, COPY_WGSL, "gaussian-copy", 1, 0)?,
            downsample: FullscreenPass::new(
                gpu,
                format,
                include_str!("downsample.wgsl"),
                "gaussian-downsample",
                1,
                std::mem::size_of::<DownsampleParams>() as u64,
            )?,
            blur: SeparableBlur::new(gpu, format, "gaussian")?,
        })
    }
}

/// The scratch targets of a blur, kept between frames and made anew when the picture changes size.
#[derive(Default)]
pub(super) struct GaussianBlur {
    passes: Option<Passes>,
    scratch: Option<RenderTarget>,
    quarter: Option<RenderTarget>,
    quarter_scratch: Option<RenderTarget>,
    deeper: [Option<RenderTarget>; MOST_DEEPER],
    deeper_scratch: [Option<RenderTarget>; MOST_DEEPER],
}

impl GaussianBlur {
    /// Builds the passes if there are none yet.
    pub(super) fn ensure_passes(
        &mut self,
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
    ) -> Result<(), GraphicsError> {
        if self.passes.is_none() {
            self.passes = Some(Passes::new(gpu, format)?);
        }
        Ok(())
    }

    /// Records a copy of `from` onto `to`, over `scissor` of it if there is one. Bilinear when the
    /// sizes differ.
    pub(super) fn encode_copy(
        &self,
        gpu: &GraphicsDevice,
        batch: &mut Batch,
        from: &RenderTarget,
        to: &RenderTarget,
        scissor: Option<[u32; 4]>,
    ) -> Result<(), GraphicsError> {
        let passes = self
            .passes
            .as_ref()
            .ok_or_else(|| pass_error("blur passes missing"))?;
        passes.copy.encode(
            gpu,
            batch,
            &[from.view()],
            to.view(),
            &[],
            PassOptions {
                preserve: false,
                scissor,
            },
        )
    }

    /// Records the blur of `source` by `radius` pixels into `into`, a target of half its size that
    /// is made if there is none and made anew if it is the wrong size. At least `min_rounds`
    /// rounds run, 0 for what the radius asks for.
    ///
    /// With a `region` (`x, y, width, height` in pixels of `source`) only that part of every level
    /// is worked out, as in C#. The caller grows the region by [`blur_margin`] so the taps that
    /// reach outside of what it needs read pixels that were worked out too. What is outside of
    /// the region in `into` is whatever was there before.
    pub(super) fn blur<'a>(
        &mut self,
        format: crate::TargetFormat,
        gpu: &GraphicsDevice,
        batch: &mut Batch,
        source: &RenderTarget,
        radius: f32,
        min_rounds: u32,
        into: &'a mut Option<RenderTarget>,
        region: Option<[u32; 4]>,
    ) -> Result<&'a RenderTarget, GraphicsError> {
        let size = source.size();
        let plan = blur_plan_with(radius, size, min_rounds);
        self.ensure_passes(gpu, format.texture_format())?;
        let result = ensure_target(gpu, format, into, plan.result)?;
        if plan.quarter {
            let small = quarter_size(size);
            ensure_target(gpu, format, &mut self.quarter, small)?;
            let mut at = small;
            for k in 0..plan.depth {
                at = half_size(at);
                ensure_target(gpu, format, &mut self.deeper[k], at)?;
            }
            if plan.depth == 0 {
                ensure_target(gpu, format, &mut self.quarter_scratch, at)?;
            } else {
                ensure_target(gpu, format, &mut self.deeper_scratch[plan.depth - 1], at)?;
            }
        } else {
            ensure_target(gpu, format, &mut self.scratch, plan.result)?;
        }

        let missing = || pass_error("blur target missing");
        let passes = self.passes.as_ref().ok_or_else(missing)?;
        let scissor_of =
            |target: &RenderTarget| region.and_then(|r| blur_level_scissor(size, target.size(), r));
        let copy = |batch: &mut Batch, from: &RenderTarget, to: &RenderTarget| {
            passes.copy.encode(
                gpu,
                batch,
                &[from.view()],
                to.view(),
                &[],
                PassOptions {
                    preserve: false,
                    scissor: scissor_of(to),
                },
            )
        };
        if !plan.quarter {
            let scratch = self.scratch.as_ref().ok_or_else(missing)?;
            // Shrunk first, every pixel of the small picture is four of the big one.
            copy(batch, source, result)?;
            passes.blur.encode(
                gpu,
                batch,
                result,
                scratch,
                plan.step,
                plan.rounds,
                scissor_of(result),
            )?;
            return Ok(result);
        }

        let small = self.quarter.as_ref().ok_or_else(missing)?;
        let texel = DownsampleParams {
            texel: [1.0 / size[0].max(1) as f32, 1.0 / size[1].max(1) as f32],
            _pad: [0.0; 2],
        };
        passes.downsample.encode(
            gpu,
            batch,
            &[source.view()],
            small.view(),
            bytemuck::bytes_of(&texel),
            PassOptions {
                preserve: false,
                scissor: scissor_of(small),
            },
        )?;
        // Halved again while the blur is still big at the size it is at.
        let mut at = small;
        for k in 0..plan.depth {
            let next = self.deeper[k].as_ref().ok_or_else(missing)?;
            copy(batch, at, next)?;
            at = next;
        }
        let other = if plan.depth == 0 {
            self.quarter_scratch.as_ref()
        } else {
            self.deeper_scratch[plan.depth - 1].as_ref()
        }
        .ok_or_else(missing)?;
        passes.blur.encode(
            gpu,
            batch,
            at,
            other,
            plan.step,
            plan.rounds,
            scissor_of(at),
        )?;
        // Blown back up a size at a time, then to half the size.
        for level in (0..plan.depth).rev() {
            let up = if level == 0 {
                small
            } else {
                self.deeper[level - 1].as_ref().ok_or_else(missing)?
            };
            copy(batch, at, up)?;
            at = up;
        }
        copy(batch, small, result)?;
        Ok(result)
    }

    /// Releases every scratch and pyramid target, keeping the compiled passes.
    pub(super) fn release_targets(&mut self) {
        self.scratch = None;
        self.quarter = None;
        self.quarter_scratch = None;
        self.deeper = Default::default();
        self.deeper_scratch = Default::default();
    }
}
