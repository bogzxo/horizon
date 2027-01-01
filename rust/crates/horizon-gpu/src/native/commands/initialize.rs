//! Newly allocated images can contain data from a previous frame. Initialise
//! only subresources that may be read before a known complete write.
use super::*;

const SIZE: u64 = 4 << 20;

impl Batch<'_> {
    fn zeros(&mut self) -> &dyn driver::DynBuffer {
        let ctx = self.ctx;
        &**ctx.zeros.get_or_init(|| {
            let desc = driver::BufferDescriptor {
                label: Some("Horizon image initialization"),
                size: SIZE,
                usage: Bu::COPY_SRC | Bu::COPY_DST,
                memory_flags: driver::MemoryFlags::empty(),
            };
            // SAFETY: the timeline lock serializes creation and all first uses.
            // Context owns this allocation until the queue retires.
            let (buffer, _) = unsafe { ctx.device.create_buffer(&desc) }.expect("image initialization buffer");
            let transition =
                |from, to| driver::BufferBarrier { buffer: &*buffer, usage: driver::StateTransition { from, to } };
            // SAFETY: the clear covers the complete aligned buffer. All later
            // submissions use it as a read-only copy source on this queue.
            unsafe {
                self.raw.transition_buffers(&[transition(Bu::empty(), Bu::COPY_DST)]);
                self.raw.clear_buffer(&*buffer, 0..SIZE);
                self.raw.transition_buffers(&[transition(Bu::COPY_DST, Bu::COPY_SRC)]);
            }
            self.stats.buffer_barriers += 2;
            buffer
        })
    }

    pub(super) fn initialize_image(&mut self, image: &Image, range: ImageSubresourceRange) -> Tu {
        let target = image.format.is_depth_stencil_format() || image.samples > 1;
        let to = if target {
            texture_flags(TextureUsages::RENDER_ATTACHMENT, image.format) - Tu::DEPTH_READ - Tu::STENCIL_READ
        } else {
            Tu::COPY_DST
        };
        let range = ImageSubresourceRange { aspect: TextureAspect::All, ..range };
        image.with(|texture| {
            let barrier = driver::TextureBarrier {
                texture,
                range,
                usage: driver::StateTransition { from: Tu::UNINITIALIZED, to },
                queue_family_ownership_transfer: None,
            };
            // SAFETY: these contiguous levels and layers have never been used.
            unsafe {
                self.raw.transition_textures(&[barrier]);
            }
            self.stats.texture_barriers += 1;
            if !target {
                self.zeros();
            }
            for mip in range.base_mip_level..range.base_mip_level + range.mip_level_count.unwrap() {
                for layer in range.base_array_layer..range.base_array_layer + range.array_layer_count.unwrap() {
                    if target {
                        self.clear_attachment(image, texture, mip, layer, to);
                    } else {
                        self.clear_color(image, texture, mip, layer);
                    }
                }
            }
        });
        to
    }

    fn clear_color(&mut self, image: &Image, raw: &dyn driver::DynTexture, mip: u32, layer: u32) {
        let fmt = image.format;
        let extent = image.size.mip_level_size(mip, image.dimension).physical_size(fmt);
        let (bw, bh) = fmt.block_dimensions();
        let b = fmt.block_copy_size(None).expect("color block");
        let pitch = (extent.width / bw * b).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let rows = SIZE as u32 / pitch;
        assert_ne!(rows, 0);
        let depth = if image.dimension == TextureDimension::D3 { extent.depth_or_array_layers } else { 1 };
        let zeros = self.ctx.zeros.get().unwrap();
        let mut copies = SmallVec::<[_; 8]>::new();
        for z in 0..depth {
            for y in (0..extent.height).step_by((rows * bh) as usize) {
                let height = (extent.height - y).min(rows * bh);
                copies.push(driver::BufferTextureCopy {
                    texture_base: driver::TextureCopyBase {
                        mip_level: mip,
                        array_layer: layer,
                        origin: Origin3d { x: 0, y, z },
                        aspect: driver::FormatAspects::COLOR,
                    },
                    buffer_layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(pitch),
                        rows_per_image: Some(height / bh),
                    },
                    size: driver::CopyExtent { width: extent.width, height, depth: 1 },
                });
            }
        }
        // SAFETY: each strip fits the immutable zero buffer. The destination
        // mip is in COPY_DST and strips cover whole blocks without overlap.
        unsafe {
            self.raw.copy_buffer_to_texture(&**zeros, raw, &copies);
        }
    }

    fn clear_attachment(&mut self, image: &Image, raw: &dyn driver::DynTexture, mip: u32, layer: u32, usage: Tu) {
        use driver::AttachmentOps as A;
        let desc = driver::TextureViewDescriptor {
            label: Some("Horizon attachment initialization"),
            format: image.format,
            dimension: TextureViewDimension::D2,
            usage,
            range: ImageSubresourceRange { base_mip_level: mip, base_array_layer: layer, ..whole() },
            swizzle: Default::default(),
        };
        // SAFETY: the view selects exactly one live, renderable 2D subresource.
        let object = unsafe { image.ctx.device.create_texture_view(raw, &desc) }.expect("clear attachment");
        let view = owned!(&image.ctx, object, destroy_texture_view);
        let target = driver::Attachment { view: &*view, usage };
        let ops = A::LOAD_CLEAR | A::STORE;
        let skip = A::LOAD_DONT_CARE | A::STORE_DISCARD;
        let mut colors = SmallVec::<[_; 1]>::new();
        let depth_stencil_attachment = if image.format.is_depth_stencil_format() {
            Some(driver::DepthStencilAttachment {
                target,
                depth_ops: if image.format.has_depth_aspect() { ops } else { skip },
                stencil_ops: if image.format.has_stencil_aspect() { ops } else { skip },
                depth_read_only: false,
                stencil_read_only: false,
                clear_value: (0.0, 0),
            })
        } else {
            colors.push(Some(driver::ColorAttachment {
                target,
                depth_slice: None,
                resolve_target: None,
                ops,
                clear_value: Color::TRANSPARENT,
            }));
            None
        };
        let size = image.size.mip_level_size(mip, image.dimension);
        let pass = driver::RenderPassDescriptor {
            label: desc.label,
            extent: Extent3d { depth_or_array_layers: 1, ..size },
            sample_count: image.samples,
            color_attachments: &colors,
            depth_stencil_attachment,
            multiview_mask: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        };
        // SAFETY: no application pass is open. The queue retains the view until
        // completion, and the attachment has already entered the write state.
        unsafe {
            self.raw.begin_render_pass(&pass).expect("clear render pass");
            self.raw.end_render_pass();
        }
        drop(colors);
        self.clears.push(view);
    }
}
