use super::*;

pub(in crate::native) struct Region {
    image: Texture,
    level: u32,
    origin: Origin3d,
    aspect: TextureAspect,
}

/// A row is a row of blocks for compressed formats. The caller's image stride
/// can exceed the copied height. A 3D copy uses that stride just like an array.
#[derive(Debug)]
pub(in crate::native) struct Rows {
    pub bytes: u32,
    pub count: u32,
    pub pitch: u32,
    pub per_image: u32,
    pub required: u64,
}

impl Rows {
    pub fn for_copy(
        format: TextureFormat,
        aspect: TextureAspect,
        size: Extent3d,
        layout: TexelCopyBufferLayout,
    ) -> Self {
        let (w, h) = format.block_dimensions();
        let block = format.block_copy_size(Some(aspect)).expect("copyable texture aspect");
        let bytes = size.width.div_ceil(w).checked_mul(block).expect("row size");
        let count = size.height.div_ceil(h);
        let pitch = layout.bytes_per_row.unwrap_or(bytes);
        let per_image = layout.rows_per_image.unwrap_or(count);
        assert!(pitch >= bytes && per_image >= count && count > 0 && size.depth_or_array_layers > 0);
        let rows = u64::from(size.depth_or_array_layers - 1) * u64::from(per_image) + u64::from(count - 1);
        let required =
            rows.checked_mul(u64::from(pitch)).and_then(|v| v.checked_add(u64::from(bytes))).expect("copy size");
        Self { bytes, count, pitch, per_image, required }
    }
}

pub(in crate::native) fn empty(size: Extent3d) -> bool {
    size.width == 0 || size.height == 0 || size.depth_or_array_layers == 0
}

impl Region {
    pub fn checked(ctx: &Context, info: TexelCopyTextureInfo<'_>, usage: TextureUsages, size: Extent3d) -> Self {
        let tex = info.texture;
        ctx.check(&tex.0.ctx);
        assert!(tex.usage().contains(usage) && info.mip_level < tex.mip_level_count() && tex.sample_count() == 1);
        let extent = tex.size().mip_level_size(info.mip_level, tex.dimension()).physical_size(tex.format());
        let o = info.origin;
        let (bw, bh) = tex.format().block_dimensions();
        assert!(o.x % bw == 0 && o.y % bh == 0);
        assert!(
            o.x <= extent.width
                && size.width <= extent.width - o.x
                && o.y <= extent.height
                && size.height <= extent.height - o.y
                && o.z <= extent.depth_or_array_layers
                && size.depth_or_array_layers <= extent.depth_or_array_layers - o.z,
            "texture copy exceeds {extent:?}: {o:?} + {size:?}"
        );
        assert!(size.width % bw == 0 && size.height % bh == 0);
        Self { image: tex.clone(), level: info.mip_level, origin: o, aspect: info.aspect }
    }
    fn full(&self, size: Extent3d) -> bool {
        let t = &self.image;
        let extent = t.size().mip_level_size(self.level, t.dimension()).physical_size(t.format());
        self.aspect == TextureAspect::All
            && size.width == extent.width
            && size.height == extent.height
            && (t.dimension() != TextureDimension::D3 || size.depth_or_array_layers == extent.depth_or_array_layers)
    }
    fn range(&self, size: Extent3d) -> ImageSubresourceRange {
        let volume = self.image.dimension() == TextureDimension::D3;
        ImageSubresourceRange {
            aspect: self.aspect,
            base_mip_level: self.level,
            mip_level_count: Some(1),
            base_array_layer: if volume { 0 } else { self.origin.z },
            array_layer_count: Some(if volume { 1 } else { size.depth_or_array_layers }),
        }
    }
    fn base(&self, layer: u32) -> driver::TextureCopyBase {
        let mut origin = self.origin;
        let mut array_layer = 0;
        if self.image.dimension() != TextureDimension::D3 {
            array_layer = origin.z + layer;
            origin.z = 0;
        }
        driver::TextureCopyBase {
            mip_level: self.level,
            array_layer,
            origin,
            aspect: driver::FormatAspects::new(self.image.format(), self.aspect),
        }
    }
    fn extent(&self, size: Extent3d) -> driver::CopyExtent {
        let mut extent: driver::CopyExtent = size.into();
        if self.image.dimension() != TextureDimension::D3 {
            extent.depth = 1;
        }
        extent
    }
}

impl CommandEncoder {
    pub fn copy_buffer_to_buffer(
        &mut self,
        src: &Buffer,
        src_offset: u64,
        dst: &Buffer,
        dst_offset: u64,
        bytes: impl Into<Option<u64>>,
    ) {
        let bytes = bytes
            .into()
            .unwrap_or_else(|| src.size().saturating_sub(src_offset).min(dst.size().saturating_sub(dst_offset)));
        if bytes == 0 {
            return;
        }
        assert!(src != dst && (src_offset | dst_offset | bytes) % 4 == 0);
        src.check(&self.stream.ctx, BufferUsages::COPY_SRC, src_offset, bytes);
        dst.check(&self.stream.ctx, BufferUsages::COPY_DST, dst_offset, bytes);
        self.push(Command::Copy(
            src.clone(),
            dst.clone(),
            driver::BufferCopy { src_offset, dst_offset, size: BufferSize::new(bytes).unwrap() },
        ));
    }
    pub fn clear_buffer(&mut self, dst: &Buffer, offset: u64, size: Option<u64>) {
        let bytes = size.unwrap_or_else(|| dst.size().saturating_sub(offset));
        if bytes == 0 {
            return;
        }
        assert!((offset | bytes) % 4 == 0);
        dst.check(&self.stream.ctx, BufferUsages::COPY_DST, offset, bytes);
        self.push(Command::Clear(dst.clone(), offset..offset + bytes));
    }
    pub fn copy_texture_to_buffer(
        &mut self,
        src: TexelCopyTextureInfo<'_>,
        dst: TexelCopyBufferInfo<'_>,
        size: Extent3d,
    ) {
        if empty(size) {
            return;
        }
        let layout = dst.layout;
        let rows = Rows::for_copy(src.texture.format(), src.aspect, size, layout);
        dst.buffer.check(&self.stream.ctx, BufferUsages::COPY_DST, layout.offset, rows.required);
        let region = Region::checked(&self.stream.ctx, src, TextureUsages::COPY_SRC, size);
        self.push(Command::Download(region, dst.buffer.clone(), layout, size));
    }
    pub fn copy_buffer_to_texture(
        &mut self,
        src: TexelCopyBufferInfo<'_>,
        dst: TexelCopyTextureInfo<'_>,
        size: Extent3d,
    ) {
        if empty(size) {
            return;
        }
        let layout = src.layout;
        let rows = Rows::for_copy(dst.texture.format(), dst.aspect, size, layout);
        src.buffer.check(&self.stream.ctx, BufferUsages::COPY_SRC, layout.offset, rows.required);
        let region = Region::checked(&self.stream.ctx, dst, TextureUsages::COPY_DST, size);
        self.push(Command::Upload(src.buffer.clone(), region, layout, size));
    }
    pub fn copy_texture_to_texture(
        &mut self,
        src: TexelCopyTextureInfo<'_>,
        dst: TexelCopyTextureInfo<'_>,
        size: Extent3d,
    ) {
        if empty(size) {
            return;
        }
        assert_eq!(src.texture.format().remove_srgb_suffix(), dst.texture.format().remove_srgb_suffix());
        assert_eq!(src.texture.dimension(), dst.texture.dimension());
        let from = Region::checked(&self.stream.ctx, src, TextureUsages::COPY_SRC, size);
        let to = Region::checked(&self.stream.ctx, dst, TextureUsages::COPY_DST, size);
        assert!(
            from.image != to.image
                || from.level != to.level
                || (from.image.dimension() != TextureDimension::D3
                    && from.origin.z.abs_diff(to.origin.z) >= size.depth_or_array_layers)
        );
        self.push(Command::Blit(from, to, size));
    }
}

impl<'a> Batch<'a> {
    pub(super) fn copy_image(
        &mut self,
        buffer: &'a Buffer,
        region: &'a Region,
        layout: TexelCopyBufferLayout,
        size: Extent3d,
        upload: bool,
    ) {
        let texture = &region.image;
        let rows = Rows::for_copy(texture.format(), region.aspect, size, layout);
        self.buffer(
            buffer,
            if upload { Bu::COPY_SRC } else { Bu::COPY_DST },
            !upload
                && layout.offset == 0
                && rows.required == buffer.size()
                && rows.pitch == rows.bytes
                && rows.per_image == rows.count,
        );
        self.flush();
        let range = region.range(size);
        self.use_image(texture, range, if upload { Tu::COPY_DST } else { Tu::COPY_SRC }, upload && region.full(size));
        let stride = u64::from(rows.pitch) * u64::from(rows.per_image);
        let pieces = (0..range.array_layer_count.unwrap())
            .map(|layer| driver::BufferTextureCopy {
                texture_base: region.base(layer),
                buffer_layout: TexelCopyBufferLayout { offset: layout.offset + stride * u64::from(layer), ..layout },
                size: region.extent(size),
            })
            .collect::<SmallVec<[_; 2]>>();
        // SAFETY: both ranges and ownership were checked when recording, and
        // the preceding barriers put each resource into the required state.
        texture.0.with(|raw| unsafe {
            if upload {
                self.raw.copy_buffer_to_texture(&*buffer.0.raw, raw, &pieces);
            } else {
                self.raw.copy_texture_to_buffer(raw, Tu::COPY_SRC, &*buffer.0.raw, &pieces);
            }
        });
    }
    pub(super) fn blit(&mut self, from: &'a Region, to: &'a Region, size: Extent3d) {
        self.texture(&from.image, from.range(size), Tu::COPY_SRC);
        self.use_image(&to.image, to.range(size), Tu::COPY_DST, to.full(size));
        let pieces = (0..from.range(size).array_layer_count.unwrap())
            .map(|layer| driver::TextureCopy {
                src_base: from.base(layer),
                dst_base: to.base(layer),
                size: from.extent(size),
            })
            .collect::<SmallVec<[_; 2]>>();
        // SAFETY: source and destination are compatible, disjoint and live.
        from.image.0.with(|src| {
            to.image.0.with(|dst| unsafe {
                self.raw.copy_texture_to_texture(src, Tu::COPY_SRC, dst, &pieces);
            })
        });
    }
}
