//! Keep every Objective-C handle behind the graphics device. MetalFX
//! records into the same Metal command buffer as the rest of the view.
use super::*;
use crate::MetalFxMode;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLDevice, MTLPixelFormat as Pixel, MTLTexture, MTLTextureUsage};
use objc2_metal_fx::{
    MTLFXFrameInterpolatorDescriptor as Interpolator, MTLFXSpatialScaler, MTLFXSpatialScalerBase,
    MTLFXSpatialScalerColorProcessingMode as Processing, MTLFXSpatialScalerDescriptor as Spatial,
    MTLFXTemporalDenoisedScaler, MTLFXTemporalDenoisedScalerBase, MTLFXTemporalDenoisedScalerDescriptor as Denoised,
    MTLFXTemporalScaler, MTLFXTemporalScalerBase, MTLFXTemporalScalerDescriptor as Temporal,
};

type ImageRef<'a> = &'a ProtocolObject<dyn MTLTexture>;

fn device(d: &dyn driver::DynDevice) -> VideoResult<&ProtocolObject<dyn MTLDevice>> {
    let metal = d.as_any().downcast_ref::<driver::metal::Device>().ok_or(VideoError::Backend)?;
    Ok(metal.raw_device())
}

pub(super) fn support(raw: &dyn driver::DynDevice) -> MetalFxSupport {
    let Ok(d) = device(raw) else { return MetalFxSupport::default() };
    let mut caps = MetalFxSupport::default();
    if objc2::available!(macos = 13.0, ios = 16.0, tvos = 16.0, visionos = 1.0) {
        // SAFETY: the device is retained and the two descriptor classes are
        // available on this OS. These class queries do not submit GPU work.
        unsafe {
            caps.spatial = Spatial::supportsDevice(d);
            caps.temporal = Temporal::supportsDevice(d);
        }
    }
    if objc2::available!(macos = 26.0, ios = 26.0, tvos = 26.0, visionos = 26.0) {
        // SAFETY: only ask for the new classes on systems that ship them.
        unsafe {
            caps.denoised = Denoised::supportsDevice(d);
            caps.interpolation = Interpolator::supportsDevice(d);
        }
    }
    caps
}

pub(super) enum Scaler {
    Spatial(Retained<ProtocolObject<dyn MTLFXSpatialScaler>>),
    Temporal(Retained<ProtocolObject<dyn MTLFXTemporalScaler>>),
    Denoised(Retained<ProtocolObject<dyn MTLFXTemporalDenoisedScaler>>),
}

// SAFETY: MetalFX encoders have no thread affinity. A dedicated Mutex
// serializes all mutation and encoding for a single history, and only
// the queue owning that history may use it. Retention lasts to retirement.
unsafe impl Send for Scaler {}

fn image(t: &Texture) -> VideoResult<ImageRef<'_>> {
    let Storage::Device(raw) = &t.0.storage else { return Err(VideoError::InvalidInput) };
    let metal = (**raw).as_any().downcast_ref::<driver::metal::Texture>().ok_or(VideoError::Backend)?;
    Ok(metal.raw_handle())
}

fn checked<'a>(t: &'a Texture, usage: MTLTextureUsage) -> VideoResult<ImageRef<'a>> {
    let image = image(t)?;
    if !image.usage().contains(usage) {
        return Err(VideoError::MetalFxSetup);
    }
    Ok(image)
}

impl Scaler {
    pub(super) fn new(
        raw: &dyn driver::DynDevice,
        mode: MetalFxMode,
        input: [u32; 2],
        output: [u32; 2],
    ) -> VideoResult<Self> {
        let device = device(raw)?;
        let [w, h] = input.map(|v| v as usize);
        let [ow, oh] = output.map(|v| v as usize);
        macro_rules! sizes {
            ($d:ident) => {{
                $d.setInputWidth(w);
                $d.setInputHeight(h);
                $d.setOutputWidth(ow);
                $d.setOutputHeight(oh);
                $d.setColorTextureFormat(Pixel::RGBA16Float);
                $d.setOutputTextureFormat(Pixel::RGBA16Float);
            }};
        }
        macro_rules! temporal {
            ($d:ident) => {{
                sizes!($d);
                $d.setDepthTextureFormat(Pixel::R32Float);
                $d.setMotionTextureFormat(Pixel::RG16Float);
                $d.setAutoExposureEnabled(true);
            }};
        }
        // SAFETY: creation follows a positive OS and supportsDevice check.
        // The descriptor is private, dimensions were bounded by the device,
        // and the format contract is enforced for every submitted image.
        unsafe {
            match mode {
                MetalFxMode::Spatial => {
                    let d = Spatial::new();
                    sizes!(d);
                    d.setColorProcessingMode(Processing::HDR);
                    d.newSpatialScalerWithDevice(device).map(Self::Spatial)
                }
                MetalFxMode::Temporal => {
                    let d = Temporal::new();
                    temporal!(d);
                    d.newTemporalScalerWithDevice(device).map(Self::Temporal)
                }
                MetalFxMode::Denoised => {
                    let d = Denoised::new();
                    temporal!(d);
                    d.setDiffuseAlbedoTextureFormat(Pixel::RGBA16Float);
                    d.setSpecularAlbedoTextureFormat(Pixel::RGBA16Float);
                    d.setNormalTextureFormat(Pixel::RGBA16Float);
                    d.setRoughnessTextureFormat(Pixel::R16Float);
                    d.setSpecularHitDistanceTextureFormat(Pixel::R32Float);
                    d.setSpecularHitDistanceTextureEnabled(true);
                    d.newTemporalDenoisedScalerWithDevice(device).map(Self::Denoised)
                }
            }
        }
        .ok_or(VideoError::MetalFxSetup)
    }

    pub(super) fn encode(
        &mut self,
        raw: &mut dyn driver::DynCommandEncoder,
        inputs: &[Texture],
        output: &Texture,
        jitter: [f32; 2],
        reset: bool,
    ) -> VideoResult<()> {
        let encoder = raw.as_any_mut().downcast_mut::<driver::metal::CommandEncoder>().ok_or(VideoError::Backend)?;
        let buffer = encoder.external_command_buffer().ok_or(VideoError::InvalidInput)?;
        let (w, h) = (inputs[0].width(), inputs[0].height());
        macro_rules! bind {
            ($s:ident) => {{
                $s.setColorTexture(Some(checked(&inputs[0], $s.colorTextureUsage())?));
                $s.setOutputTexture(Some(checked(output, $s.outputTextureUsage())?));
            }};
        }
        macro_rules! temporal {
            ($s:ident) => {{
                bind!($s);
                $s.setDepthTexture(Some(checked(&inputs[1], $s.depthTextureUsage())?));
                $s.setMotionTexture(Some(checked(&inputs[2], $s.motionTextureUsage())?));
                $s.setDepthReversed(true);
                $s.setMotionVectorScaleX(w as f32);
                $s.setMotionVectorScaleY(h as f32);
                $s.setJitterOffsetX(jitter[0]);
                $s.setJitterOffsetY(jitter[1]);
                $s.setPreExposure(1.0);
            }};
        }
        // SAFETY: the queue is outside a pass. The command owns all images
        // (including separate history guides) until GPU completion and
        // validates device, extent, usage and format. The scaler is locked.
        unsafe {
            match self {
                Self::Spatial(s) => {
                    bind!(s);
                    s.setInputContentWidth(w as usize);
                    s.setInputContentHeight(h as usize);
                    s.encodeToCommandBuffer(buffer);
                }
                Self::Temporal(s) => {
                    temporal!(s);
                    s.setInputContentWidth(w as usize);
                    s.setInputContentHeight(h as usize);
                    s.setReset(reset);
                    s.encodeToCommandBuffer(buffer);
                }
                Self::Denoised(s) => {
                    temporal!(s);
                    s.setShouldResetHistory(reset);
                    s.setDiffuseAlbedoTexture(Some(checked(&inputs[3], s.diffuseAlbedoTextureUsage())?));
                    s.setSpecularAlbedoTexture(Some(checked(&inputs[4], s.specularAlbedoTextureUsage())?));
                    s.setNormalTexture(Some(checked(&inputs[5], s.normalTextureUsage())?));
                    s.setRoughnessTexture(Some(checked(&inputs[6], s.roughnessTextureUsage())?));
                    s.setSpecularHitDistanceTexture(Some(checked(&inputs[7], s.specularHitDistanceTextureUsage())?));
                    s.encodeToCommandBuffer(buffer);
                }
            }
        }
        Ok(())
    }
}

use objc2_metal_fx::{MTLFXFrameInterpolatableScaler, MTLFXFrameInterpolator, MTLFXFrameInterpolatorBase};

pub(super) struct Interpolation(Retained<ProtocolObject<dyn MTLFXFrameInterpolator>>);

// SAFETY: A single queue accesses this Metal encoder through a mutex.
// Metal permits encoding on any thread and the associated scaler and
// textures remain retained until the queue retires the command.
unsafe impl Send for Interpolation {}

impl Interpolation {
    pub(super) fn new(
        raw: &dyn driver::DynDevice,
        scaler: &Scaler,
        input: [u32; 2],
        output: [u32; 2],
        format: TextureFormat,
    ) -> VideoResult<Self> {
        let d = device(raw)?;
        let pixel = match format {
            TextureFormat::Rgba16Float => Pixel::RGBA16Float,
            TextureFormat::Bgra8Unorm => Pixel::BGRA8Unorm,
            TextureFormat::Bgra8UnormSrgb => Pixel::BGRA8Unorm_sRGB,
            TextureFormat::Rgba8Unorm => Pixel::RGBA8Unorm,
            TextureFormat::Rgba8UnormSrgb => Pixel::RGBA8Unorm_sRGB,
            _ => return Err(VideoError::InvalidInput),
        };
        let temporal: &ProtocolObject<dyn MTLFXFrameInterpolatableScaler> = match scaler {
            Scaler::Temporal(v) => ProtocolObject::from_ref(&**v),
            Scaler::Denoised(v) => ProtocolObject::from_ref(&**v),
            Scaler::Spatial(_) => return Err(VideoError::InvalidInput),
        };
        // SAFETY: The factory checked OS version and supportsDevice. The
        // descriptor matches this device's retained temporal scaler. The
        // caller validates the five images before recording each frame.
        unsafe {
            let desc = Interpolator::new();
            desc.setScaler(Some(temporal));
            desc.setInputWidth(input[0] as usize);
            desc.setInputHeight(input[1] as usize);
            desc.setOutputWidth(output[0] as usize);
            desc.setOutputHeight(output[1] as usize);
            desc.setColorTextureFormat(pixel);
            desc.setDepthTextureFormat(Pixel::R32Float);
            desc.setMotionTextureFormat(Pixel::RG16Float);
            desc.setOutputTextureFormat(Pixel::RGBA16Float);
            desc.newFrameInterpolatorWithDevice(d).map(Self).ok_or(VideoError::MetalFxSetup)
        }
    }

    pub(super) fn encode(
        &mut self,
        raw: &mut dyn driver::DynCommandEncoder,
        guides: &MetalFxMotion,
        previous: &Texture,
        current: &Texture,
        output: &Texture,
        elapsed: f32,
        reset: bool,
    ) -> VideoResult<()> {
        let encoder = raw.as_any_mut().downcast_mut::<driver::metal::CommandEncoder>().ok_or(VideoError::Backend)?;
        let buffer = encoder.external_command_buffer().ok_or(VideoError::InvalidInput)?;
        let [w, h] = [guides.depth.width() as f32, guides.depth.height() as f32];
        let fx = &self.0;
        // SAFETY: Both frames are post-tone-map images of the same size
        // without UI. The commands retain them and the current guides on
        // this queue. Check native Metal usage before changing encoder state.
        unsafe {
            let prev = checked(previous, fx.colorTextureUsage())?;
            let color = checked(current, fx.colorTextureUsage())?;
            let depth = checked(&guides.depth, fx.depthTextureUsage())?;
            let motion = checked(&guides.motion, fx.motionTextureUsage())?;
            let target = checked(output, fx.outputTextureUsage())?;
            fx.setPrevColorTexture(Some(prev));
            fx.setColorTexture(Some(color));
            fx.setDepthTexture(Some(depth));
            fx.setMotionTexture(Some(motion));
            fx.setOutputTexture(Some(target));
            fx.setMotionVectorScaleX(w);
            fx.setMotionVectorScaleY(h);
            fx.setDepthReversed(true);
            fx.setJitterOffsetX(guides.jitter_pixels[0]);
            fx.setJitterOffsetY(guides.jitter_pixels[1]);
            fx.setDeltaTime(elapsed);
            fx.setNearPlane(guides.near);
            // Horizon has an infinite reversed projection. Supply a finite
            // proxy for MetalFX's distance normalization at the sky plane.
            fx.setFarPlane((guides.near * 1.0e6).max(10_000.));
            fx.setFieldOfView(guides.vertical_degrees);
            fx.setAspectRatio(current.width() as f32 / current.height() as f32);
            fx.setShouldResetHistory(reset);
            fx.encodeToCommandBuffer(buffer);
        }
        Ok(())
    }
}
