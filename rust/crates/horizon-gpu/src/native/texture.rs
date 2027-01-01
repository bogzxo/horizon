use super::*;
use smallvec::SmallVec;
use std::sync::atomic::AtomicU32;

handle!(Texture, Image);
handle!(TextureView, View);
handle!(Sampler, Sampling);

pub(super) struct Sampling {
    pub raw: Owned<dyn driver::DynSampler>,
    pub comparison: bool,
    pub filtering: bool,
}
pub(super) struct View {
    pub raw: Owned<dyn driver::DynTextureView>,
    pub texture: Texture,
    pub format: TextureFormat,
    pub dimension: TextureViewDimension,
    pub usage: TextureUsages,
    pub range: ImageSubresourceRange,
}
pub(super) enum Storage {
    Device(Owned<dyn driver::DynTexture>),
    Surface(Arc<Lease>),
}
pub(super) struct Image {
    pub storage: Storage,
    pub ctx: Arc<Context>,
    pub size: Extent3d,
    pub dimension: TextureDimension,
    pub format: TextureFormat,
    pub mips: u32,
    pub layers: u32,
    pub samples: u32,
    pub usage: TextureUsages,
    pub view_formats: Vec<TextureFormat>,
    pub states: SmallVec<[AtomicU32; 1]>,
}

pub(super) fn texture_flags(usage: TextureUsages, format: TextureFormat) -> Tu {
    use TextureUsages as U;
    let mut flags = Tu::empty();
    flags.set(Tu::COPY_SRC, usage.contains(U::COPY_SRC));
    flags.set(Tu::COPY_DST, usage.contains(U::COPY_DST));
    flags.set(Tu::RESOURCE, usage.contains(U::TEXTURE_BINDING));
    flags.set(
        Tu::STORAGE_READ_ONLY | Tu::STORAGE_WRITE_ONLY | Tu::STORAGE_READ_WRITE,
        usage.contains(U::STORAGE_BINDING),
    );
    flags.set(Tu::STORAGE_ATOMIC, usage.contains(U::STORAGE_ATOMIC));
    if usage.contains(U::RENDER_ATTACHMENT) {
        if format.has_depth_aspect() {
            flags |= Tu::DEPTH_WRITE | Tu::DEPTH_READ;
        }
        if format.has_stencil_aspect() {
            flags |= Tu::STENCIL_WRITE | Tu::STENCIL_READ;
        }
        if !format.is_depth_stencil_format() {
            flags |= Tu::COLOR_TARGET;
        }
    }
    flags
}

impl Image {
    pub fn with<T>(&self, f: impl FnOnce(&dyn driver::DynTexture) -> T) -> T {
        match &self.storage {
            Storage::Device(raw) => f(&**raw),
            Storage::Surface(frame) => {
                let lease = frame.raw.read();
                let image = lease.as_deref().expect("surface frame already presented");
                f(std::borrow::Borrow::<dyn driver::DynTexture>::borrow(image))
            }
        }
    }
    pub fn state(&self, level: u32, layer: u32) -> &AtomicU32 {
        &self.states[(layer * self.mips + level) as usize]
    }
}

impl Device {
    pub fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Texture {
        let ctx = &self.0.ctx;
        let size = desc.size;
        let dim = desc.dimension;
        let limits = &ctx.limits;
        let limit = match dim {
            TextureDimension::D1 => limits.max_texture_dimension_1d,
            TextureDimension::D2 => limits.max_texture_dimension_2d,
            TextureDimension::D3 => limits.max_texture_dimension_3d,
        };
        let layers = match dim {
            TextureDimension::D1 => {
                assert!(size.height == 1 && size.depth_or_array_layers == 1);
                1
            }
            TextureDimension::D2 => {
                assert!(size.depth_or_array_layers <= limits.max_texture_array_layers);
                size.depth_or_array_layers
            }
            TextureDimension::D3 => {
                assert!(size.depth_or_array_layers <= limit);
                1
            }
        };
        assert!(
            size.width > 0
                && size.height > 0
                && size.depth_or_array_layers > 0
                && size.width <= limit
                && size.height <= limit,
            "invalid image extent {size:?}"
        );
        let mips = desc.mip_level_count;
        assert!(mips > 0 && mips <= size.max_mips(dim));
        let format = desc.format;
        let caps = ctx.adapter.get_texture_format_features(format);
        assert!(
            caps.allowed_usages.contains(desc.usage),
            "unsupported use of {format:?}: {:?} (available {:?})",
            desc.usage,
            caps.allowed_usages
        );
        assert!(caps.flags.sample_count_supported(desc.sample_count), "unsupported sample count");
        assert!(desc.view_formats.iter().all(|f| f.remove_srgb_suffix() == format.remove_srgb_suffix()));
        let mut usage = texture_flags(desc.usage, format);
        let transient = desc.usage.contains(TextureUsages::TRANSIENT_ATTACHMENT);
        if transient {
            assert_eq!(desc.usage, crate::transient_attachment_usage(), "transient attachments cannot be read back");
            assert!(dim == TextureDimension::D2 && mips == 1 && size.depth_or_array_layers == 1);
            assert!(desc.view_formats.iter().all(|f| *f == format), "transient attachment cannot be aliased");
        } else if desc.sample_count == 1 && !format.is_depth_stencil_format() {
            usage |= Tu::COPY_DST;
        } else {
            usage |= texture_flags(TextureUsages::RENDER_ATTACHMENT, format);
        }
        let on_chip = transient && ctx.adapter.0.raw.info.transient_saves_memory == Some(true);
        usage.set(Tu::TRANSIENT, on_chip);
        let view_formats: Vec<_> = desc.view_formats.iter().copied().filter(|f| *f != format).collect();
        let native = driver::TextureDescriptor {
            label: desc.label,
            size,
            mip_level_count: mips,
            sample_count: desc.sample_count,
            dimension: dim,
            format,
            usage,
            memory_flags: if on_chip { driver::MemoryFlags::TRANSIENT } else { driver::MemoryFlags::empty() },
            texture_binding_view_dimension: desc.texture_binding_view_dimension,
            view_formats,
        };
        // SAFETY: extent, subresource counts and usage were validated above.
        let object = unsafe { ctx.device.create_texture(&native) }
            .unwrap_or_else(|e| panic!("Cannot allocate {:?} {size:?} {format:?}: {e}", desc.label));
        Texture(Arc::new(Image {
            storage: Storage::Device(owned!(ctx, object, destroy_texture)),
            ctx: ctx.clone(),
            size,
            dimension: dim,
            format,
            mips,
            layers,
            samples: desc.sample_count,
            usage: desc.usage,
            view_formats: native.view_formats,
            states: (0..mips * layers).map(|_| AtomicU32::new(Tu::UNINITIALIZED.bits())).collect(),
        }))
    }

    pub fn create_sampler(&self, desc: &SamplerDescriptor<'_>) -> Sampler {
        let ctx = &self.0.ctx;
        assert!((1..=16).contains(&desc.anisotropy_clamp));
        assert!(desc.lod_min_clamp >= 0. && desc.lod_max_clamp >= desc.lod_min_clamp);
        let desc = driver::SamplerDescriptor {
            label: desc.label,
            address_modes: [desc.address_mode_u, desc.address_mode_v, desc.address_mode_w],
            mag_filter: desc.mag_filter,
            min_filter: desc.min_filter,
            mipmap_filter: desc.mipmap_filter,
            lod_clamp: desc.lod_min_clamp..desc.lod_max_clamp,
            compare: desc.compare,
            anisotropy_clamp: desc.anisotropy_clamp,
            border_color: desc.border_color,
        };
        // SAFETY: this descriptor contains only checked values, no object handles.
        let object = unsafe { ctx.device.create_sampler(&desc) }.expect("native sampler");
        Sampler(Arc::new(Sampling {
            raw: owned!(ctx, object, destroy_sampler),
            comparison: desc.compare.is_some(),
            filtering: desc.mag_filter == FilterMode::Linear
                || desc.min_filter == FilterMode::Linear
                || desc.mipmap_filter == MipmapFilterMode::Linear,
        }))
    }
}

impl Texture {
    pub fn size(&self) -> Extent3d {
        self.0.size
    }
    pub fn width(&self) -> u32 {
        self.0.size.width
    }
    pub fn height(&self) -> u32 {
        self.0.size.height
    }
    pub fn depth_or_array_layers(&self) -> u32 {
        self.0.size.depth_or_array_layers
    }
    pub fn mip_level_count(&self) -> u32 {
        self.0.mips
    }
    pub fn sample_count(&self) -> u32 {
        self.0.samples
    }
    pub fn format(&self) -> TextureFormat {
        self.0.format
    }
    pub fn usage(&self) -> TextureUsages {
        self.0.usage
    }
    pub fn dimension(&self) -> TextureDimension {
        self.0.dimension
    }
    pub fn as_image_copy(&self) -> TexelCopyTextureInfo<'_> {
        TexelCopyTextureInfo { texture: self, mip_level: 0, origin: Origin3d::ZERO, aspect: TextureAspect::All }
    }
    pub fn create_view(&self, desc: &TextureViewDescriptor<'_>) -> TextureView {
        use TextureViewDimension as V;
        let image = &self.0;
        let format =
            desc.format.unwrap_or_else(|| image.format.aspect_specific_format(desc.aspect).unwrap_or(image.format));
        assert!(
            format == image.format
                || image.view_formats.contains(&format)
                || image.format.aspect_specific_format(desc.aspect) == Some(format),
            "unsupported view format"
        );
        let dimension = desc.dimension.unwrap_or(match image.dimension {
            TextureDimension::D1 => V::D1,
            TextureDimension::D2 if image.layers == 1 => V::D2,
            TextureDimension::D2 => V::D2Array,
            TextureDimension::D3 => V::D3,
        });
        assert_eq!(dimension.compatible_texture_dimension(), image.dimension);
        if image.usage.contains(TextureUsages::TRANSIENT_ATTACHMENT) {
            assert!(dimension == V::D2 && format == image.format && desc.aspect == TextureAspect::All);
        }
        let usage = desc.usage.unwrap_or(image.usage);
        assert!(image.usage.contains(usage));
        assert!(desc.base_mip_level < image.mips && desc.base_array_layer < image.layers);
        let levels = desc.mip_level_count.unwrap_or(image.mips - desc.base_mip_level);
        let layers = desc.array_layer_count.unwrap_or_else(|| match dimension {
            V::D1 | V::D2 | V::D3 => 1,
            V::Cube => 6,
            _ => image.layers - desc.base_array_layer,
        });
        assert!(levels > 0 && levels <= image.mips - desc.base_mip_level);
        assert!(layers > 0 && layers <= image.layers - desc.base_array_layer);
        match dimension {
            V::D1 | V::D2 | V::D3 => assert_eq!(layers, 1),
            V::Cube | V::CubeArray => {
                assert!(image.size.width == image.size.height && layers % 6 == 0);
                if dimension == V::Cube {
                    assert_eq!(layers, 6);
                }
            }
            _ => {}
        }
        let range = ImageSubresourceRange {
            aspect: desc.aspect,
            base_mip_level: desc.base_mip_level,
            mip_level_count: Some(levels),
            base_array_layer: desc.base_array_layer,
            array_layer_count: Some(layers),
        };
        let mut flags = texture_flags(usage, image.format) - Tu::COPY_SRC - Tu::COPY_DST;
        if levels > 1 || matches!(dimension, V::Cube | V::CubeArray) {
            flags &= Tu::RESOURCE;
        }
        let native = driver::TextureViewDescriptor {
            label: desc.label,
            format,
            dimension,
            usage: flags,
            range,
            swizzle: desc.swizzle,
        };
        // SAFETY: the selected levels and layers belong to the image, and the
        // view keeps it alive. A presented drawable cannot be borrowed again.
        let object = image.with(|t| unsafe { image.ctx.device.create_texture_view(t, &native) }).expect("native view");
        TextureView(Arc::new(View {
            raw: owned!(&image.ctx, object, destroy_texture_view),
            texture: self.clone(),
            format,
            dimension,
            usage,
            range,
        }))
    }
}

impl TextureView {
    pub fn texture(&self) -> &Texture {
        &self.0.texture
    }
    pub(super) fn extent(&self) -> Extent3d {
        self.texture().size().mip_level_size(self.0.range.base_mip_level, self.texture().dimension())
    }
}
