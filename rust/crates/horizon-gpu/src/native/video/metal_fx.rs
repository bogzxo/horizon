//! Per-view MetalFX scaling. A scaler has one history and stays alive until
//! the last frame referencing it has retired, even across a resize.
use super::*;

use crate::MetalFxMode;

mod interpolation;
pub use interpolation::*;

fn matches_image(ctx: &Arc<Context>, t: &Texture, format: TextureFormat, size: [u32; 2], usage: TextureUsages) -> bool {
    Arc::ptr_eq(&t.0.ctx, ctx)
        && matches!(t.0.storage, Storage::Device(_))
        && t.format() == format
        && t.usage().contains(usage)
        && t.dimension() == TextureDimension::D2
        && t.size().depth_or_array_layers == 1
        && t.sample_count() == 1
        && t.mip_level_count() == 1
        && [t.width(), t.height()] == size
}

/// Native hardware and OS support. A particular size or texture layout
/// may still be rejected when creating a scaler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MetalFxSupport {
    pub spatial: bool,
    pub temporal: bool,
    pub denoised: bool,
    pub interpolation: bool,
}

impl MetalFxSupport {
    pub fn has(self, mode: MetalFxMode) -> bool {
        match mode {
            MetalFxMode::Spatial => self.spatial,
            MetalFxMode::Temporal => self.temporal,
            MetalFxMode::Denoised => self.denoised,
        }
    }
}

#[derive(Clone)]
pub struct MetalFxScaler {
    ctx: Arc<Context>,
    mode: MetalFxMode,
    input: [u32; 2],
    output: [u32; 2],
    #[cfg(target_vendor = "apple")]
    provider: Arc<Mutex<metal::Scaler>>,
}

impl MetalFxScaler {
    /// Two views of one temporal history, including the same device and size.
    pub fn shares_history(&self, other: &Self) -> bool {
        if !Arc::ptr_eq(&self.ctx, &other.ctx) {
            return false;
        }
        #[cfg(target_vendor = "apple")]
        return Arc::ptr_eq(&self.provider, &other.provider);
        #[cfg(not(target_vendor = "apple"))]
        false
    }
}

impl Device {
    pub fn metal_fx_support(&self) -> MetalFxSupport {
        #[cfg(target_vendor = "apple")]
        return *self.0.ctx.metal_fx.get_or_init(|| metal::support(&*self.0.ctx.device));
        #[cfg(not(target_vendor = "apple"))]
        MetalFxSupport::default()
    }

    pub fn create_metal_fx(&self, mode: MetalFxMode, input: [u32; 2], output: [u32; 2]) -> VideoResult<MetalFxScaler> {
        if (0..2).any(|i| input[i] == 0 || input[i] > output[i] || output[i] > self.limits().max_texture_dimension_2d) {
            return Err(VideoError::InvalidInput);
        }
        if !self.metal_fx_support().has(mode) {
            return Err(VideoError::MetalFxUnavailable);
        }
        #[cfg(target_vendor = "apple")]
        {
            let ctx = self.0.ctx.clone();
            let scaler = metal::Scaler::new(&*ctx.device, mode, input, output)?;
            Ok(MetalFxScaler { ctx, mode, input, output, provider: Arc::new(Mutex::new(scaler)) })
        }
        #[cfg(not(target_vendor = "apple"))]
        Err(VideoError::MetalFxUnavailable)
    }
}

pub struct MetalFxTemporal<'a> {
    /// Reversed R32Float depth, zero at infinity.
    pub depth: &'a Texture,
    /// Rg16Float motion in normalized UVs, current pixel to previous frame.
    pub motion: &'a Texture,
    /// Subpixel displacement from the pixel centre, positive down and right.
    pub jitter_pixels: [f32; 2],
    pub reset: bool,
    /// Required only by the denoised scaler. MetalFX takes a separate
    /// single-channel R16Float roughness image alongside the world normals.
    pub denoise: Option<(RayGuides<'a>, &'a Texture)>,
}

pub struct MetalFxFrame<'a> {
    /// Linear HDR scene, Rgba16Float.
    pub color: &'a Texture,
    /// Rgba16Float storage image at the presentation extent.
    pub output: &'a Texture,
    pub temporal: Option<MetalFxTemporal<'a>>,
}

pub(in crate::native) struct MetalFxDispatch {
    scaler: MetalFxScaler,
    inputs: smallvec::SmallVec<[Texture; 3]>,
    output: Texture,
    jitter: [f32; 2],
    reset: bool,
    receipt: Evaluation,
    fallback: CommandBuffer,
}

impl CommandEncoder {
    /// Record after HDR lighting and before output-space post-processing.
    /// Keep a simple spatial fallback on the same queue if encoding fails.
    pub fn metal_fx(
        &mut self,
        scaler: &MetalFxScaler,
        frame: MetalFxFrame<'_>,
        fallback: CommandBuffer,
    ) -> VideoResult<Evaluation> {
        use TextureFormat::*;
        let ctx = &self.stream.ctx;
        let valid = |t: &Texture, format, size, usage| matches_image(ctx, t, format, size, usage);
        if !Arc::ptr_eq(&scaler.ctx, ctx)
            || !Arc::ptr_eq(&fallback.ctx, ctx)
            || !valid(
                frame.output,
                Rgba16Float,
                scaler.output,
                TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            )
            || frame.temporal.is_some() != (scaler.mode != MetalFxMode::Spatial)
        {
            return Err(VideoError::InvalidInput);
        }
        let mut inputs = smallvec::SmallVec::<[Texture; 3]>::new();
        let mut read = |t: &Texture, format| {
            if !valid(t, format, scaler.input, TextureUsages::TEXTURE_BINDING)
                || t == frame.output
                || inputs.contains(t)
            {
                return Err(VideoError::InvalidInput);
            }
            inputs.push(t.clone());
            Ok(())
        };
        read(frame.color, Rgba16Float)?;
        let (mut jitter, mut reset) = ([0.0; 2], false);
        if let Some(t) = frame.temporal {
            if t.denoise.is_some() != (scaler.mode == MetalFxMode::Denoised)
                || t.jitter_pixels.iter().any(|v| !v.is_finite() || v.abs() > 0.5)
            {
                return Err(VideoError::InvalidInput);
            }
            read(t.depth, R32Float)?;
            read(t.motion, Rg16Float)?;
            (jitter, reset) = (t.jitter_pixels, t.reset);
            if let Some((g, roughness)) = t.denoise {
                read(g.diffuse_albedo, Rgba16Float)?;
                read(g.specular_albedo, Rgba16Float)?;
                read(g.normal_roughness, Rgba16Float)?;
                read(roughness, R16Float)?;
                read(g.specular_hit_distance, R32Float)?;
            }
        }
        let receipt = Evaluation::default();
        self.push(Command::MetalFx(Box::new(MetalFxDispatch {
            scaler: scaler.clone(),
            inputs,
            output: frame.output.clone(),
            jitter,
            reset,
            receipt: receipt.clone(),
            fallback,
        })));
        Ok(receipt)
    }
}

impl<'a> Batch<'a> {
    pub(in crate::native) fn encode_metal_fx(&mut self, job: &'a MetalFxDispatch) -> Result<(), driver::DeviceError> {
        self.flush();
        for input in &job.inputs {
            self.texture(input, whole(), Tu::RESOURCE);
        }
        self.texture(&job.output, whole(), Tu::STORAGE_WRITE_ONLY);
        self.flush();
        #[cfg(target_vendor = "apple")]
        let status = job.scaler.provider.lock().encode(self.raw, &job.inputs, &job.output, job.jitter, job.reset);
        #[cfg(not(target_vendor = "apple"))]
        let status = {
            let _ = (&job.scaler, job.jitter, job.reset);
            Err(VideoError::MetalFxUnavailable)
        };
        let _ = job.receipt.0.set(status);
        if status.is_err() {
            self.execute(&job.fallback.commands)?;
        }
        Ok(())
    }
}
