//! Helpers for transfers spanning several passes.
use super::*;

pub fn pipeline_cache_key(info: &AdapterInfo) -> Option<String> {
    (info.backend == Backend::Vulkan).then(|| format!("horizon-vk-{:04x}-{:04x}", info.vendor, info.device))
}

/// Staging pages inserted at precise points between passes. The queue
/// retains each page until its last copy completes. Reusing one therefore
/// requires neither a per-page callback nor a CPU wait.
#[derive(Debug)]
pub struct StagingBelt {
    device: Device,
    chunk: u64,
    used: Vec<(Buffer, u64)>,
    retired: Vec<Buffer>,
}

impl StagingBelt {
    pub fn new(device: Device, chunk_size: u64) -> Self {
        assert!(chunk_size > 0);
        Self { device, chunk: chunk_size, used: Vec::new(), retired: Vec::new() }
    }

    pub fn allocate(&mut self, size: BufferSize, alignment: BufferSize) -> BufferSlice<'_> {
        let size = size.get();
        assert!(alignment.get().is_power_of_two());
        let alignment = alignment.get().max(8);
        let available = self.used.iter().rposition(|(buffer, offset)| {
            offset
                .checked_next_multiple_of(alignment)
                .and_then(|o| o.checked_add(size))
                .is_some_and(|n| n <= buffer.size())
        });
        let index = available.unwrap_or_else(|| {
            let reuse = self.retired.iter().position(|b| b.size() >= size && Arc::strong_count(&b.0) == 1);
            let page = if let Some(i) = reuse {
                let page = self.retired.swap_remove(i);
                page.remap_upload();
                page
            } else {
                self.device.create_buffer(&BufferDescriptor {
                    label: Some("Horizon pass uploads"),
                    size: size.max(self.chunk).next_multiple_of(8),
                    usage: BufferUsages::COPY_SRC | BufferUsages::MAP_WRITE,
                    mapped_at_creation: true,
                })
            };
            self.used.push((page, 0));
            self.used.len() - 1
        });
        let (buffer, offset) = &mut self.used[index];
        let begin = offset.next_multiple_of(alignment);
        *offset = begin + size;
        buffer.slice(begin..*offset)
    }

    pub fn finish_and_recall_on_submit(&mut self, encoder: &CommandEncoder) {
        self.device.0.ctx.check(&encoder.stream.ctx);
        for (page, _) in self.used.drain(..) {
            page.unmap();
            if self.retired.len() < 64 {
                self.retired.push(page);
            }
        }
    }
}

pub struct DownloadBuffer(Vec<u8>);
impl Deref for DownloadBuffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl DownloadBuffer {
    pub fn read_buffer(
        device: &Device,
        queue: &Queue,
        source: &BufferSlice<'_>,
        done: impl FnOnce(Result<Self, BufferAsyncError>) + Send + 'static,
    ) {
        let read = device.create_buffer(&BufferDescriptor {
            label: Some("Horizon asynchronous readback"),
            size: source.size(),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(source.buffer(), source.offset(), &read, 0, source.size());
        if queue.submit([encoder.finish()]).is_none() {
            return done(Err(BufferAsyncError));
        }
        let mapped = read.clone();
        read.map_async(MapMode::Read, .., move |result| {
            let data = result.and_then(|_| mapped.get_mapped_range(..).map(|v| Self(v.to_vec())));
            mapped.unmap();
            done(data);
        });
    }
}

/// Present a captured frame through the target's format conversion.
#[derive(Debug)]
pub struct TextureBlitter(RenderPipeline);
impl TextureBlitter {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        Self::with_cache(device, format, None)
    }
    pub fn with_cache(device: &Device, format: TextureFormat, cache: Option<&PipelineCache>) -> Self {
        let label = Some("Horizon captured presentation");
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label,
            source: ShaderSource::Wgsl(
                r#"
                @group(0) @binding(0) var frame: texture_2d<f32>;
                struct Vertex { @builtin(position) clip: vec4f, @location(0) uv: vec2f }
                @vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
                    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
                    return Vertex(vec4f(uv * vec2f(2,-2) + vec2f(-1,1),0,1), uv);
                }
                @fragment fn fs(v: Vertex) -> @location(0) vec4f {
                    return textureLoad(frame, vec2i(v.uv * vec2f(textureDimensions(frame))), 0);
                }
            "#
                .into(),
            ),
        });
        Self(device.create_render_pipeline(&RenderPipelineDescriptor {
            label,
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache,
        }))
    }
    pub fn copy(&self, device: &Device, encoder: &mut CommandEncoder, source: &TextureView, target: &TextureView) {
        let label = Some("Horizon captured presentation");
        let group = device.create_bind_group(&BindGroupDescriptor {
            label,
            layout: &self.0.get_bind_group_layout(0),
            entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(source) }],
        });
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label,
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.0);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
