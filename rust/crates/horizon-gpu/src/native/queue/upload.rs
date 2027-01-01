use super::*;

// Small uniform and mesh writes share a page and one map. Very large texture
// uploads leave the pool after their fence so a loading screen cannot set a
// permanent high-water mark for the game.
const PAGE: u64 = 256 * 1024;
const KEEP: usize = 16;

#[derive(Default)]
pub(super) struct Uploads {
    active: Vec<Buffer>,
    spare: Vec<Buffer>,
    position: u64,
    commands: Vec<Command>,
    bytes: u64,
    allocations: u64,
}

impl Uploads {
    fn reserve(&mut self, queue: &Queue, length: u64, alignment: u64) -> (Buffer, u64) {
        let mut offset = self.position.next_multiple_of(alignment);
        if self.active.last().is_none_or(|p| offset + length > p.size()) {
            let buffer = if length <= PAGE
                && let Some(page) = self.spare.pop()
            {
                page.remap_upload();
                page
            } else {
                self.allocations += 1;
                Device(queue.0.clone()).create_buffer(&BufferDescriptor {
                    label: Some("Horizon upload page"),
                    size: length.max(PAGE).next_multiple_of(4),
                    usage: BufferUsages::COPY_SRC | BufferUsages::MAP_WRITE,
                    mapped_at_creation: true,
                })
            };
            self.active.push(buffer);
            offset = 0;
        }
        self.position = offset + length;
        (self.active.last().unwrap().clone(), offset)
    }

    pub fn seal(&mut self, work: &mut SmallVec<[CommandBuffer; 2]>, stats: &mut QueueStats) -> Vec<Buffer> {
        if let Some(page) = self.active.first() {
            for p in &self.active {
                p.unmap();
            }
            work.push(CommandBuffer { ctx: page.0.raw.ctx.clone(), commands: std::mem::take(&mut self.commands) });
            stats.upload_bytes += std::mem::take(&mut self.bytes);
            stats.upload_pages += std::mem::take(&mut self.allocations);
        }
        self.position = 0;
        std::mem::take(&mut self.active)
    }

    pub fn recycle(&mut self, pages: Vec<Buffer>) {
        for p in pages {
            if p.size() == PAGE && self.spare.len() < KEEP {
                self.spare.push(p);
            }
        }
    }
}

impl Queue {
    pub fn write_buffer(&self, dst: &Buffer, offset: u64, data: &[u8]) {
        self.upload_then(dst, offset, data, None);
    }

    // Keep acceleration structure input and its build adjacent even if a
    // different thread submits a frame or refits the same scene concurrently.
    pub(in crate::native) fn upload_then(&self, dst: &Buffer, offset: u64, data: &[u8], after: Option<Command>) {
        if data.is_empty() || self.0.ctx.errors.gone() {
            return;
        }
        let length = data.len() as u64;
        dst.check(&self.0.ctx, BufferUsages::COPY_DST, offset, length);
        assert!((offset | length) % 4 == 0);
        let uploads = &mut self.0.state.lock().uploads;
        let (page, start) = uploads.reserve(self, length, 4);
        page.get_mapped_range_mut(start..start + length).unwrap().copy_from_slice(data);
        uploads.bytes += length;
        uploads.commands.push(Command::Copy(
            page,
            dst.clone(),
            driver::BufferCopy { src_offset: start, dst_offset: offset, size: BufferSize::new(length).unwrap() },
        ));
        uploads.commands.extend(after);
    }

    pub fn write_texture(
        &self,
        dst: TexelCopyTextureInfo<'_>,
        data: &[u8],
        layout: TexelCopyBufferLayout,
        size: Extent3d,
    ) {
        if empty(size) || self.0.ctx.errors.gone() {
            return;
        }
        let rows = Rows::for_copy(dst.texture.format(), dst.aspect, size, layout);
        let align = &self.0.ctx.adapter.0.raw.capabilities.alignments;
        let pitch = rows.bytes.next_multiple_of(align.buffer_copy_pitch.get() as u32);
        let offset_alignment = align
            .buffer_copy_offset
            .get()
            .max(u64::from(dst.texture.format().block_copy_size(Some(dst.aspect)).unwrap()));
        let mut per_image = rows.count;
        if dst.texture.dimension() != TextureDimension::D3 && size.depth_or_array_layers > 1 {
            while (u64::from(per_image) * u64::from(pitch)) % offset_alignment != 0 {
                per_image += 1;
            }
        }
        let region = Region::checked(&self.0.ctx, dst, TextureUsages::COPY_DST, size);
        let src = &data[usize::try_from(layout.offset).expect("upload offset")..];
        assert!(src.len() as u64 >= rows.required, "texture source data is too short");
        let length = u64::from(size.depth_or_array_layers) * u64::from(per_image) * u64::from(pitch);
        let uploads = &mut self.0.state.lock().uploads;
        let (page, start) = uploads.reserve(self, length, offset_alignment);
        {
            let mut bytes = page.get_mapped_range_mut(start..start + length).unwrap();
            if rows.pitch == pitch && rows.per_image == per_image && rows.bytes == pitch && rows.count == per_image {
                bytes.copy_from_slice(&src[..length as usize]);
            } else {
                for z in 0..size.depth_or_array_layers as usize {
                    for y in 0..rows.count as usize {
                        let read = (z * rows.per_image as usize + y) * rows.pitch as usize;
                        let write = (z * per_image as usize + y) * pitch as usize;
                        bytes[write..write + rows.bytes as usize]
                            .copy_from_slice(&src[read..read + rows.bytes as usize]);
                    }
                }
            }
        }
        uploads.bytes += u64::from(rows.bytes) * u64::from(rows.count) * u64::from(size.depth_or_array_layers);
        uploads.commands.push(Command::Upload(
            page,
            region,
            TexelCopyBufferLayout { offset: start, bytes_per_row: Some(pitch), rows_per_image: Some(per_image) },
            size,
        ));
    }
}
