//! Final real-frame reprojection. The game keeps its unmodified scene for
//! fallback and composites the HUD only after seeing the evaluation result.
use super::*;

#[derive(Clone)]
pub struct FrameWarp {
    ctx: Arc<Context>,
    size: [u32; 2],
    #[cfg(horizon_streamline)]
    effect: Arc<streamline::Warp>,
}

pub struct WarpInputs<'a> {
    pub frame: u32,
    pub rendered: CameraPose,
    pub target: CameraPose,
    /// Display-referred scene color before user interface composition.
    pub scene: &'a Texture,
    /// Reversed device depth at the same output resolution.
    pub depth: &'a Texture,
    /// Dedicated storage, never the swapchain or the original scene.
    pub output: &'a Texture,
}

pub(in crate::native) struct WarpDispatch {
    warp: FrameWarp,
    frame: u32,
    rendered: CameraPose,
    target: CameraPose,
    images: [Texture; 3],
    receipt: Evaluation,
}

impl Device {
    /// Allocate once per view and output extent. Submitted frames hold the
    /// previous allocation through their own completion fence on resize.
    pub fn create_frame_warp(&self, size: [u32; 2]) -> VideoResult<FrameWarp> {
        if size.contains(&0) || size.into_iter().any(|n| n > self.limits().max_texture_dimension_2d) {
            return Err(VideoError::InvalidInput);
        }
        self.video_support().frame_warp?;
        #[cfg(horizon_streamline)]
        {
            let ctx = self.0.ctx.clone();
            let effect = Arc::new(streamline::Warp::new(ctx.clone(), size)?);
            Ok(FrameWarp { ctx, size, effect })
        }
        #[cfg(not(horizon_streamline))]
        Err(VideoError::NotBuilt)
    }
}

impl CommandEncoder {
    /// Submit after scene rendering, then check the receipt before choosing
    /// the image for presentation. Keep the original if evaluation failed.
    pub fn frame_warp(&mut self, warp: &FrameWarp, input: WarpInputs<'_>) -> VideoResult<Evaluation> {
        let ctx = &self.stream.ctx;
        ctx.video.support.frame_warp?;
        let WarpInputs { frame, rendered, target, scene, depth, output } = input;
        let valid = |t: &Texture, format: TextureFormat, usage: TextureUsages| {
            Arc::ptr_eq(&t.0.ctx, ctx)
                && matches!(t.0.storage, Storage::Device(_))
                && t.format() == format
                && t.usage().contains(usage)
                && t.dimension() == TextureDimension::D2
                && t.size().depth_or_array_layers == 1
                && t.sample_count() == 1
                && t.mip_level_count() == 1
                && [t.width(), t.height()] == warp.size
        };
        if !Arc::ptr_eq(&warp.ctx, ctx)
            || !rendered.is_valid()
            || !target.is_valid()
            || !valid(scene, TextureFormat::Rgba16Float, TextureUsages::TEXTURE_BINDING)
            || !valid(depth, TextureFormat::R32Float, TextureUsages::TEXTURE_BINDING)
            || !valid(
                output,
                TextureFormat::Rgba16Float,
                TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            )
            || scene == output
        {
            return Err(VideoError::InvalidInput);
        }
        let receipt = Evaluation::default();
        self.push(Command::FrameWarp(Box::new(WarpDispatch {
            warp: warp.clone(),
            frame,
            rendered,
            target,
            images: [scene.clone(), depth.clone(), output.clone()],
            receipt: receipt.clone(),
        })));
        Ok(receipt)
    }
}

impl<'a> Batch<'a> {
    pub(in crate::native) fn warp(&mut self, job: &'a WarpDispatch) {
        self.flush();
        self.texture(&job.images[0], whole(), Tu::RESOURCE);
        self.texture(&job.images[1], whole(), Tu::RESOURCE);
        self.texture(&job.images[2], whole(), Tu::STORAGE_WRITE_ONLY);
        #[cfg(horizon_streamline)]
        let result = job.warp.effect.record(self.raw, job.frame, &job.images, &job.rendered, &job.target);
        #[cfg(not(horizon_streamline))]
        let result = {
            let _ = (&job.warp, job.frame, job.rendered, job.target);
            Err(VideoError::NotBuilt)
        };
        let _ = job.receipt.0.set(result);
    }
}
