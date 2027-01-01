//! NVIDIA RTXGI SHaRC for Horizon's 3D renderer. Native shader bytes are
//! restricted to the three fixed, reviewed build outputs in this module.
//! Ordinary game shaders still pass through the WGSL validator.
use super::*;

pub const RTXGI_COMPILED: bool = cfg!(horizon_sharc);
pub const RTXGI_FEATURES: Features = Features::SHADER_F16
    .union(Features::SHADER_INT64)
    .union(Features::SHADER_INT64_ATOMIC_ALL_OPS)
    .union(Features::EXPERIMENTAL_RAY_QUERY);

/// Device-wide, shared across views. Pipelines and their private structured
/// layouts stay together. Callers cannot pair them with arbitrary bytecode.
pub struct RtxGi {
    update: ComputePipeline,
    resolve: ComputePipeline,
    query: ComputePipeline,
}

pub struct RtxGiInputs<'a> {
    pub view: &'a Buffer,
    pub sky: &'a Buffer,
    pub scene: &'a RayScene,
    pub depth: &'a TextureView,
    pub normals: &'a TextureView,
    pub sky_map: &'a TextureView,
    /// Instance bases in pairs, then one (normal, slot) pair per triangle. The high
    /// 24 bits of the slot can point forward in u32s to three half2 UVs.
    pub hits: &'a Buffer,
    pub instances: &'a Buffer,
    pub slots: &'a Buffer,
    /// Two float4s per material, diffuse RGB and emission RGB. Optional fourth words
    /// hold a packed half2 UV scale and a byte offset to a 16x16 RGBA8 emission mask.
    /// A zero offset means the surface has constant emission.
    pub materials: &'a Buffer,
    pub lamps: &'a Buffer,
    pub samples: &'a TextureView,
}

/// One view owns an independent spatial cache. It survives viewport resizing
/// and instance motion and is cleared explicitly at a discontinuity.
pub struct RtxGiCache {
    buffers: [Buffer; 3],
    uniform: Buffer,
    capacity: u32,
}

pub struct RtxGiView {
    group: BindGroup,
    size: [u32; 2],
    entries: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    to_sun: [f32; 3],
    reach: f32,
    phase: u32,
    capacity: u32,
    lights: u32,
    scale: f32,
    ambient: [f32; 3],
    max_history: u32,
}

pub struct RtxGiFrame {
    pub to_sun: [f32; 3],
    pub reach: f32,
    pub phase: u32,
    pub lights: u32,
    pub scale: f32,
    pub ambient: [f32; 3],
    pub history: u32,
}

impl Device {
    /// Available means that the SDK was present at build time and that the
    /// actual open device can use its kernels. Pipeline creation can still
    /// fail independently and is reported to the caller.
    pub fn rtxgi_support(&self) -> Result<(), &'static str> {
        if !matches!(self.adapter_info().backend, Backend::Dx12 | Backend::Vulkan) {
            return Err("RTXGI requires DX12 or Vulkan");
        }
        if !RTXGI_COMPILED {
            return Err("Built without NVIDIA SHaRC");
        }
        if !self.features().contains(RTXGI_FEATURES) {
            return Err("RTXGI needs ray queries, native FP16 and 64-bit buffer atomics");
        }
        Ok(())
    }

    pub fn create_rtxgi(&self, cache: Option<&PipelineCache>) -> Result<RtxGi, String> {
        self.rtxgi_support()?;
        #[cfg(horizon_sharc)]
        {
            kernels::build(self, cache)
        }
        #[cfg(not(horizon_sharc))]
        {
            let _ = cache;
            Err("Built without NVIDIA SHaRC".into())
        }
    }
}

impl RtxGi {
    pub fn create_cache(&self, device: &Device, entries: u32) -> Result<RtxGiCache, &'static str> {
        device.0.ctx.check(&self.update.0.layout.0.raw.ctx);
        if !entries.is_power_of_two()
            || !(65536..=4_194_304).contains(&entries)
            || u64::from(entries) * 16 > device.limits().max_storage_buffer_binding_size
        {
            return Err("RTXGI cache size is outside the device limits");
        }
        let buffer = |name, width| {
            device.create_buffer(&BufferDescriptor {
                label: Some(name),
                size: u64::from(entries) * width,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("RTXGI view"),
            size: size_of::<Params>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(RtxGiCache {
            buffers: [buffer("RTXGI hashes", 8), buffer("RTXGI accumulation", 16), buffer("RTXGI radiance", 16)],
            uniform,
            capacity: entries,
        })
    }

    pub fn bind(&self, device: &Device, cache: &RtxGiCache, inputs: RtxGiInputs<'_>) -> RtxGiView {
        use BindingResource::TextureView;
        let depth = inputs.depth.extent();
        let size = [depth.width, depth.height];
        let samples = inputs.samples.extent();
        assert_eq!(inputs.normals.extent(), depth);
        assert_eq!([samples.width, samples.height], size.map(|v| v.div_ceil(2)));
        let [hash, accumulated, resolved] = &cache.buffers;
        let mut slot = 0;
        let entries = [
            inputs.view.as_entire_binding(),
            inputs.sky.as_entire_binding(),
            cache.uniform.as_entire_binding(),
            inputs.scene.as_binding(),
            TextureView(inputs.depth),
            TextureView(inputs.normals),
            TextureView(inputs.sky_map),
            inputs.hits.as_entire_binding(),
            inputs.instances.as_entire_binding(),
            inputs.slots.as_entire_binding(),
            inputs.materials.as_entire_binding(),
            inputs.lamps.as_entire_binding(),
            hash.as_entire_binding(),
            accumulated.as_entire_binding(),
            resolved.as_entire_binding(),
            TextureView(inputs.samples),
        ]
        .map(|resource| {
            let binding = slot;
            slot += 1;
            BindGroupEntry { binding, resource }
        });
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("RTXGI"),
            layout: &self.update.get_bind_group_layout(0),
            entries: &entries,
        });
        RtxGiView { group, size, entries: cache.capacity }
    }

    pub fn update(&self, pass: &mut ComputePass<'_>, view: &RtxGiView) {
        view.launch(pass, &self.update, 32);
    }
    pub fn resolve(&self, pass: &mut ComputePass<'_>, view: &RtxGiView) {
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, &view.group, &[]);
        pass.dispatch_workgroups(view.entries.div_ceil(128), 1, 1);
    }
    pub fn query(&self, pass: &mut ComputePass<'_>, view: &RtxGiView) {
        view.launch(pass, &self.query, 16);
    }
}

impl RtxGiView {
    fn launch(&self, pass: &mut ComputePass<'_>, program: &ComputePipeline, tile: u32) {
        pass.set_pipeline(program);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(self.size[0].div_ceil(tile), self.size[1].div_ceil(tile), 1);
    }
}

impl RtxGiCache {
    pub fn clear(&self, encoder: &mut CommandEncoder) {
        for buffer in &self.buffers {
            encoder.clear_buffer(buffer, 0, None);
        }
    }
    pub fn size(&self) -> u64 {
        u64::from(self.capacity) * 40
    }
    pub fn entries(&self) -> u32 {
        self.capacity
    }
    pub fn prepare(&self, queue: &Queue, frame: RtxGiFrame) {
        let params = Params {
            to_sun: frame.to_sun,
            reach: frame.reach,
            phase: frame.phase,
            capacity: self.capacity,
            lights: frame.lights,
            scale: frame.scale.clamp(1., 1024.),
            ambient: frame.ambient,
            max_history: frame.history.clamp(1, 1024),
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
    }
}

#[cfg(horizon_sharc)]
mod kernels {
    use super::super::pipeline::ComputeProgram;
    use super::*;

    /// Exactly the register order in rtxgi.hlsl. DX12 numbers CBVs, SRVs
    /// and UAVs separately. Vulkan uses the explicit slot attributes.
    fn signature(device: &Device) -> PipelineLayout {
        let uniform = |bytes| BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: BufferSize::new(bytes),
        };
        let storage = |read_only| BindingType::Buffer {
            ty: BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let image = |sample_type| BindingType::Texture {
            sample_type,
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let mut slot = 0;
        let entries = [
            uniform(320),
            uniform(192),
            uniform(size_of::<Params>() as u64),
            BindingType::AccelerationStructure { vertex_return: false },
            image(TextureSampleType::Depth),
            image(TextureSampleType::Uint),
            image(TextureSampleType::Float { filterable: false }),
            storage(true),
            storage(true),
            storage(true),
            storage(true),
            storage(true),
            storage(false),
            storage(false),
            storage(false),
            BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: TextureFormat::Rgba16Float,
                view_dimension: TextureViewDimension::D2,
            },
        ]
        .map(|ty| {
            let binding = slot;
            slot += 1;
            BindGroupLayoutEntry { binding, visibility: ShaderStages::COMPUTE, ty, count: None }
        });
        let label = Some("NVIDIA RTXGI");
        let group = device
            .table_layout(&BindGroupLayoutDescriptor { label, entries: &entries }, &[(12, 8), (13, 16), (14, 16)]);
        device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(&group)],
            immediate_size: 0,
        })
    }

    pub(super) fn build(device: &Device, cache: Option<&PipelineCache>) -> Result<RtxGi, String> {
        let ctx = &device.0.ctx;
        let layout = signature(device);
        let backend = device.adapter_info().backend;
        let pipeline = |name: &'static str, src: driver::ShaderInput<'_>| -> Result<ComputePipeline, String> {
            let label = Some(name);
            let module = driver::ShaderModuleDescriptor { label, runtime_checks: ShaderRuntimeChecks::default() };
            // SAFETY: the only inputs are the build-time DXC outputs matched
            // to this backend below. No user or project bytecode is accepted.
            let raw = unsafe { ctx.device.create_shader_module(&module, src) }.map_err(|e| e.to_string())?;
            let shader = owned!(ctx, raw, destroy_shader_module);
            let desc = driver::ComputePipelineDescriptor {
                label,
                layout: &*layout.0.raw,
                stage: driver::ProgrammableStage {
                    module: &*shader,
                    entry_point: "main",
                    constants: &Default::default(),
                    zero_initialize_workgroup_memory: true,
                },
                cache: ctx.cache(cache),
            };
            // SAFETY: all three fixed kernels use the single layout above.
            // The layout and module belong to this device and outlive creation.
            let native = unsafe { ctx.device.create_compute_pipeline(&desc) }.map_err(|e| e.to_string())?;
            Ok(ComputePipeline(Arc::new(ComputeProgram {
                raw: Some(owned!(ctx, native, destroy_compute_pipeline)),
                layout: layout.clone(),
                used: 1,
            })))
        };
        macro_rules! kernel {
            ($name:literal) => {{
                let title = concat!("NVIDIA RTXGI ", $name);
                match backend {
                    #[cfg(windows)]
                    Backend::Dx12 => pipeline(
                        title,
                        driver::ShaderInput::Dxil {
                            shader: include_bytes!(concat!(env!("OUT_DIR"), "/sharc_", $name, ".dxil")),
                        },
                    ),
                    Backend::Vulkan => {
                        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/sharc_", $name, ".spv"));
                        let words = bytes
                            .chunks_exact(4)
                            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                            .collect::<Vec<_>>();
                        pipeline(title, driver::ShaderInput::SpirV(&words))
                    }
                    _ => Err("Unsupported RTXGI backend".into()),
                }
            }};
        }
        Ok(RtxGi { update: kernel!("UPDATE")?, resolve: kernel!("RESOLVE")?, query: kernel!("QUERY")? })
    }
}
