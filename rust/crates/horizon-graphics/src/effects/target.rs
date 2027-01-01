//! A color texture an effect owns for itself, in a format of its choosing.
//!
//! [`RenderTarget`](crate::RenderTarget) is always RGBA8. A pyramid that is summed up level by
//! level (bloom) needs the headroom of a half float, which the C# engine gets from its
//! `R11G11B10F` `PostTarget.HdrColor`. `rgba16float` is renderable, filterable and blendable in
//! core WebGPU, `rg11b10ufloat` is not renderable without a feature, so this is the portable
//! stand-in.

use crate::{GraphicsDevice, GraphicsError};

pub(crate) struct EffectTexture {
    _texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
    size: [u32; 2],
}

impl EffectTexture {
    pub(crate) fn new(
        gpu: &GraphicsDevice,
        width: u32,
        height: u32,
        format: horizon_gpu::TextureFormat,
        label: &str,
    ) -> Result<Self, GraphicsError> {
        gpu.check_size(width, height)?;
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some(label),
            size: horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format,
            usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT | horizon_gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        Ok(Self {
            _texture: texture,
            view,
            size: [width, height],
        })
    }

    pub(crate) fn view(&self) -> &horizon_gpu::TextureView {
        &self.view
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }
}
