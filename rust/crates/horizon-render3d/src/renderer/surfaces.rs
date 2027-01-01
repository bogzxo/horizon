//! Snapshot of the opaque surface just after lighting. Some input maps
//! are reused for transparent geometry later in the same frame.
use super::*;
use std::path::PathBuf;

// Three vectors per pixel in row-major order. Preserve the exact texture
// encodings for colour, parameters, normal, shadows and half-float light.
const SOURCE: &str = r#"
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var base: texture_2d<f32>;
@group(0) @binding(2) var params: texture_2d<f32>;
@group(0) @binding(3) var normal: texture_2d<u32>;
@group(0) @binding(4) var shadows: texture_2d<u32>;
@group(0) @binding(5) var ao: texture_2d<f32>;
@group(0) @binding(6) var indirect: texture_2d<f32>;
@group(0) @binding(7) var lit: texture_2d<f32>;
@group(0) @binding(8) var<storage, read_write> snapshot: array<vec4<u32>>;

fn halves(v: vec4<f32>) -> vec2<u32> { return vec2<u32>(pack2x16float(v.xy), pack2x16float(v.zw)); }

@compute @workgroup_size(8, 8)
fn capture(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(depth);
    let p = id.xy;
    if any(p >= size) { return; }
    let at = 3u * (p.y * size.x + p.x);
    let position = (vec2<f32>(p) + 0.5) / vec2<f32>(size);
    let ambient = textureLoad(ao, vec2<u32>(position * vec2<f32>(textureDimensions(ao))), 0);
    let bounced = textureLoad(indirect, vec2<u32>(position * vec2<f32>(textureDimensions(indirect))), 0);
    snapshot[at] = vec4<u32>(bitcast<u32>(textureLoad(depth, p, 0)), pack4x8unorm(textureLoad(base, p, 0)),
                             pack4x8unorm(textureLoad(params, p, 0)), textureLoad(normal, p, 0).x);
    snapshot[at + 1u] = vec4<u32>(textureLoad(shadows, p, 0).xy, halves(ambient));
    snapshot[at + 2u] = vec4<u32>(halves(bounced), halves(textureLoad(lit, p, 0)));
}
"#;

pub(super) struct Snapshot {
    copy: Late,
    path: PathBuf,
}

impl Snapshot {
    pub(super) fn record(ctx: &mut FrameContext<'_>) -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("HORIZON_SURFACES_FILE")?);
        let targets = &ctx.targets;
        let [width, height] = targets.size;
        let bytes = u64::from(width) * u64::from(height) * 48;
        let device = &ctx.gpu.device;
        if bytes > u64::from(device.limits().max_storage_buffer_binding_size) {
            log_warning!("Surface snapshot exceeds the storage binding size.");
            return None;
        }
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("opaque surfaces"),
            source: horizon_gpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        let pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some("opaque surfaces"), layout: None, module: &shader, entry_point: Some("capture"),
            compilation_options: Default::default(), cache: None,
        });
        let buffer = storage_buffer(ctx.gpu, "opaque surfaces", bytes);
        let maps = [&targets.depth.view, &targets.gb_color.view, &targets.gb_params.view, &targets.gb_normal.view,
                    &targets.reaching.view, &targets.occlusion, &targets.indirect[targets.indirect_now], &targets.hdr.view];
        let mut entries: Vec<_> = maps.into_iter().enumerate().map(|(i, map)| horizon_gpu::BindGroupEntry {
            binding: i as u32, resource: horizon_gpu::BindingResource::TextureView(map),
        }).collect();
        entries.push(horizon_gpu::BindGroupEntry { binding: 8, resource: buffer.as_entire_binding() });
        let group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("opaque surfaces"), layout: &pipeline.get_bind_group_layout(0), entries: &entries,
        });
        {
            let mut pass = ctx.encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        let copy = Late::new(ctx.gpu, "surface readback", bytes);
        ctx.encoder.copy_buffer_to_buffer(&buffer, 0, &copy.buffer, 0, bytes);
        copy.state.store(Late::RECORDED, Ordering::Release);
        Some(Self { copy, path })
    }

    pub(super) fn save(self, gpu: &Gpu) {
        use std::io::Write;
        self.copy.map();
        if gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).is_err() { return; }
        let result = self.copy.take(|data| std::fs::File::create_new(&self.path).and_then(|mut file| file.write_all(data)));
        if !matches!(result, Some(Some(Ok(())))) {
            log_warning!("Surface readback failed at {:?}, {:?}", self.path, result);
        }
    }
}

#[test]
fn opaque_surface_snapshot_is_valid() {
    use horizon_gpu::naga::{front::wgsl, valid};
    let module = wgsl::parse_str(SOURCE).unwrap_or_else(|e| panic!("{}", e.emit_to_string(SOURCE)));
    let mut validator = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all());
    validator.validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(SOURCE)));
    assert_eq!(module.global_variables.len(), 9);
}
