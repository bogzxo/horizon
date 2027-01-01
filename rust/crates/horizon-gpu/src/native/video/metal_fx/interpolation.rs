//! A post-tone-map interpolation uses the exact motion, depth and history
//! of a temporal scaler. The host decides how to pace and compose the pair.
use super::*;

/// Guides of one successfully reconstructed real frame.
#[derive(Clone)]
pub struct MetalFxMotion {
    pub scaler: MetalFxScaler,
    /// Single-channel R32Float reversed depth, zero at infinity.
    pub depth: Texture,
    /// Rg16Float motion from the current sample to the preceding one in UV units.
    pub motion: Texture,
    pub jitter_pixels: [f32; 2],
    pub near: f32,
    pub vertical_degrees: f32,
    /// Discard this pair on a cut. Use this frame as the next reference.
    pub reset: bool,
}

/// An interpolator belongs to one view. Replace it when the history or
/// the post-tonemap format changes. Its intermediate output is Rgba16Float.
#[derive(Clone)]
pub struct MetalFxInterpolator {
    scaler: MetalFxScaler,
    format: TextureFormat,
    #[cfg(target_vendor = "apple")]
    provider: Arc<Mutex<metal::Interpolation>>,
}

impl Device {
    /// Both real images are at display resolution without a HUD. Their
    /// pixel format can differ from the HDR input to the temporal scaler.
    pub fn create_metal_fx_interpolator(
        &self,
        scaler: &MetalFxScaler,
        format: TextureFormat,
    ) -> VideoResult<MetalFxInterpolator> {
        if !Arc::ptr_eq(&self.0.ctx, &scaler.ctx) || scaler.mode == MetalFxMode::Spatial {
            return Err(VideoError::InvalidInput);
        }
        if !self.metal_fx_support().interpolation {
            return Err(VideoError::MetalFxUnavailable);
        }
        #[cfg(target_vendor = "apple")]
        {
            let native = metal::Interpolation::new(
                &*scaler.ctx.device,
                &scaler.provider.lock(),
                scaler.input,
                scaler.output,
                format,
            )?;
            Ok(MetalFxInterpolator { scaler: scaler.clone(), format, provider: Arc::new(Mutex::new(native)) })
        }
        #[cfg(not(target_vendor = "apple"))]
        {
            let _ = format;
            Err(VideoError::MetalFxUnavailable)
        }
    }
}

impl MetalFxInterpolator {
    pub fn matches(&self, scaler: &MetalFxScaler, format: TextureFormat) -> bool {
        self.format == format && self.scaler.shares_history(scaler)
    }
}

pub(in crate::native) struct Interpolate {
    provider: MetalFxInterpolator,
    guides: MetalFxMotion,
    previous: Texture,
    current: Texture,
    output: Texture,
    delta_seconds: f32,
    reset: bool,
    receipt: Evaluation,
}

impl CommandEncoder {
    /// Encode the midpoint between two successive, HUD-free real images.
    /// Check the receipt after submission before displaying the result.
    /// On a failed encode the real image is still available unchanged.
    pub fn interpolate_metal_fx(
        &mut self,
        provider: &MetalFxInterpolator,
        guides: &MetalFxMotion,
        previous: &Texture,
        current: &Texture,
        output: &Texture,
        delta_seconds: f32,
        reset: bool,
    ) -> VideoResult<Evaluation> {
        use TextureFormat::*;
        let ctx = &self.stream.ctx;
        let scaler = &guides.scaler;
        let read = |t, format, extent| matches_image(ctx, t, format, extent, TextureUsages::TEXTURE_BINDING);
        if guides.reset
            || !provider.matches(scaler, current.format())
            || !(0.0..=0.25).contains(&delta_seconds)
            || delta_seconds == 0.
            || !guides.near.is_finite()
            || guides.near <= 0.
            || !(0.01..179.99).contains(&guides.vertical_degrees)
            || guides.jitter_pixels.iter().any(|p| !p.is_finite() || p.abs() > 0.5)
            || !read(&guides.depth, R32Float, scaler.input)
            || !read(&guides.motion, Rg16Float, scaler.input)
            || !read(previous, provider.format, scaler.output)
            || !read(current, provider.format, scaler.output)
            || current == previous
            || current == output
            || previous == output
            || !matches_image(
                ctx,
                output,
                Rgba16Float,
                scaler.output,
                TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            )
        {
            return Err(VideoError::InvalidInput);
        }
        let receipt = Evaluation::default();
        self.push(Command::Interpolate(Box::new(Interpolate {
            provider: provider.clone(),
            guides: guides.clone(),
            previous: previous.clone(),
            current: current.clone(),
            output: output.clone(),
            delta_seconds,
            reset,
            receipt: receipt.clone(),
        })));
        Ok(receipt)
    }
}

impl<'a> Batch<'a> {
    pub(in crate::native) fn encode_interpolation(&mut self, job: &'a Interpolate) {
        self.flush();
        for t in [&job.previous, &job.current, &job.guides.depth, &job.guides.motion] {
            self.texture(t, whole(), Tu::RESOURCE);
        }
        self.texture(&job.output, whole(), Tu::STORAGE_WRITE_ONLY);
        self.flush();
        #[cfg(target_vendor = "apple")]
        let result = job.provider.provider.lock().encode(
            self.raw,
            &job.guides,
            &job.previous,
            &job.current,
            &job.output,
            job.delta_seconds,
            job.reset,
        );
        #[cfg(not(target_vendor = "apple"))]
        let result = {
            let _ = (&job.provider, job.delta_seconds, job.reset);
            Err(VideoError::MetalFxUnavailable)
        };
        let _ = job.receipt.0.set(result);
    }
}
