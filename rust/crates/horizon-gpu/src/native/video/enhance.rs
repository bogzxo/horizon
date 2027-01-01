//! Explicit single-frame enhancements. Hold all images until retirement,
//! including the fallback recorded for a rejected NIS dispatch.
use super::*;

pub struct NisFrame<'a> {
    pub frame: u32,
    pub view: u32,
    /// Linear Rgba16Float after temporal antialiasing.
    pub input: &'a Texture,
    /// A dedicated Rgba16Float storage image. Equal dimensions select sharpening only.
    pub output: &'a Texture,
    pub sharpness: f32,
}

pub struct DynamicVibranceFrame<'a> {
    pub frame: u32,
    pub view: u32,
    /// Display-referred image before UI, modified in place.
    pub scene: &'a Texture,
    pub intensity: f32,
    pub saturation_boost: f32,
}

pub(in crate::native) struct Enhancement {
    pub(super) frame: u32,
    pub(super) view: u32,
    pub(super) input: Option<Texture>,
    pub(super) output: Texture,
    pub(super) strength: f32,
    pub(super) boost: f32,
    receipt: Evaluation,
    fallback: Option<CommandBuffer>,
}

fn valid(t: &Texture, ctx: &Arc<Context>, usage: TextureUsages) -> bool {
    Arc::ptr_eq(&t.0.ctx, ctx)
        && matches!(t.0.storage, Storage::Device(_))
        && t.usage().contains(usage)
        && t.dimension() == TextureDimension::D2
        && t.size().depth_or_array_layers == 1
        && t.mip_level_count() == 1
        && t.sample_count() == 1
}

impl CommandEncoder {
    pub fn nvidia_image_scaling(&mut self, f: NisFrame<'_>, fallback: CommandBuffer) -> VideoResult<Evaluation> {
        let ctx = &self.stream.ctx;
        ctx.video.support.image_scaling?;
        let (a, b) = (f.input, f.output);
        if !valid(a, ctx, TextureUsages::TEXTURE_BINDING)
            || !valid(b, ctx, TextureUsages::STORAGE_BINDING)
            || a.format() != TextureFormat::Rgba16Float
            || b.format() != a.format()
            || a == b
            || !Arc::ptr_eq(&fallback.ctx, ctx)
            || !(0.0..=1.0).contains(&f.sharpness)
            || a.width() > b.width()
            || a.height() > b.height()
            || a.width().saturating_mul(2) < b.width()
            || a.height().saturating_mul(2) < b.height()
        {
            return Err(VideoError::InvalidInput);
        }
        let receipt = Evaluation::default();
        self.push(Command::Enhance(Box::new(Enhancement {
            frame: f.frame,
            view: f.view,
            input: Some(a.clone()),
            output: b.clone(),
            strength: f.sharpness,
            boost: 0.,
            receipt: receipt.clone(),
            fallback: Some(fallback),
        })));
        Ok(receipt)
    }

    pub fn dynamic_vibrance(&mut self, f: DynamicVibranceFrame<'_>) -> VideoResult<Evaluation> {
        let ctx = &self.stream.ctx;
        ctx.video.support.dynamic_vibrance?;
        let scene = f.scene;
        if !valid(scene, ctx, TextureUsages::STORAGE_BINDING)
            || !matches!(
                scene.format(),
                TextureFormat::Rgb10a2Unorm | TextureFormat::Rgba8Unorm | TextureFormat::Rgba16Float
            )
            || !(0.0..=1.0).contains(&f.intensity)
            || !(0.0..=1.0).contains(&f.saturation_boost)
        {
            return Err(VideoError::InvalidInput);
        }
        let receipt = Evaluation::default();
        self.push(Command::Enhance(Box::new(Enhancement {
            frame: f.frame,
            view: f.view,
            input: None,
            output: scene.clone(),
            strength: f.intensity,
            boost: f.saturation_boost,
            receipt: receipt.clone(),
            fallback: None,
        })));
        Ok(receipt)
    }
}

impl<'a> Batch<'a> {
    pub(in crate::native) fn enhance(&mut self, job: &'a Enhancement) -> Result<(), driver::DeviceError> {
        self.flush();
        if let Some(t) = &job.input {
            self.texture(t, whole(), Tu::RESOURCE);
            self.texture(&job.output, whole(), Tu::STORAGE_WRITE_ONLY);
        } else {
            self.texture(&job.output, whole(), Tu::STORAGE_READ_WRITE);
        }
        self.flush();
        #[cfg(horizon_streamline)]
        let status =
            self.ctx.video.session.as_ref().ok_or(VideoError::NotBuilt).and_then(|s| s.lock().enhance(self.raw, job));
        #[cfg(not(horizon_streamline))]
        let status = {
            let _ = (job.frame, job.view, job.strength, job.boost);
            Err(VideoError::NotBuilt)
        };
        let _ = job.receipt.0.set(status);
        if status.is_err()
            && let Some(fallback) = &job.fallback
        {
            self.execute(&fallback.commands)?;
        }
        Ok(())
    }
}
