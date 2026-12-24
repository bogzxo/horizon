use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use horizon_graphics::{GraphicsDevice, GraphicsError, wgpu};

use crate::types::{ParticleInstance, ParticleState};

const WORKGROUP_SIZE: u32 = 64;
static NEXT_SIMULATOR_ID: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    count: u32,
    capacity: u32,
    _pad0: u32,
    _pad1: u32,
    dt: f32,
    inv_max_age: f32,
    gravity: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuParticle {
    position: [f32; 2],
    velocity: [f32; 2],
    life: f32,
    rate: f32,
}

/// GPU instance layout shared with the particle render shader.
/// Must match `ParticleInstance` field semantics (offset, alive, padding, velocity).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GpuInstance {
    pub offset: [f32; 2],
    pub alive: f32,
    pub _pad: f32,
    pub velocity: [f32; 2],
}

impl From<ParticleState> for GpuParticle {
    fn from(v: ParticleState) -> Self {
        Self {
            position: v.position.to_array(),
            velocity: v.velocity.to_array(),
            life: v.life,
            rate: v.rate,
        }
    }
}

impl From<GpuParticle> for ParticleState {
    fn from(v: GpuParticle) -> Self {
        Self {
            position: Vec2::from_array(v.position),
            velocity: Vec2::from_array(v.velocity),
            life: v.life,
            rate: v.rate,
        }
    }
}

impl GpuInstance {
    pub const SIZE_BYTES: u64 = std::mem::size_of::<Self>() as u64;
}

impl From<GpuInstance> for ParticleInstance {
    fn from(v: GpuInstance) -> Self {
        Self {
            offset: Vec2::from_array(v.offset),
            alive: v.alive,
            padding: v._pad,
            velocity: Vec2::from_array(v.velocity),
        }
    }
}

/// GPU particle simulator using a WebGPU compute shader (wgpu 31, WebGPU-safe).
///
/// This is a portable GPU path for simulation/output buffers. CPU simulation remains the
/// deterministic fallback; this path is useful when a `GraphicsDevice` is available.
pub struct GpuParticleSimulator {
    id: u64,
    device: GraphicsDevice,
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    params: wgpu::Buffer,
    pool: wgpu::Buffer,
    instances: wgpu::Buffer,
    probe: OnceLock<AliveProbe>,
    last_count: std::sync::atomic::AtomicU32,
    capacity: u32,
}

impl std::fmt::Debug for GpuParticleSimulator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuParticleSimulator")
            .field("id", &self.id)
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl GpuParticleSimulator {
    pub fn new(device: GraphicsDevice, capacity: u32) -> Result<Self, GraphicsError> {
        let capacity = capacity.max(1);
        if device.device.limits().max_storage_buffers_per_shader_stage < 2 {
            return Err(GraphicsError::Readback(
                "GPU particle simulator requires at least 2 storage buffers per shader stage"
                    .into(),
            ));
        }
        let shader = device
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("horizon-particles-sim"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
        let bind_group_layout =
            device
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("horizon-particles-sim-bgl"),
                    entries: &[
                        bgl(0, wgpu::BufferBindingType::Uniform),
                        bgl_storage(1, false),
                        bgl_storage(2, false),
                    ],
                });
        let pipeline_layout =
            device
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("horizon-particles-sim-pl"),
                    bind_group_layouts: &[Some(&bind_group_layout)],
                    immediate_size: 0,
                });
        let pipeline = device
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("horizon-particles-sim-pipeline"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: horizon_graphics::pipeline_store::of(&device.device).cache(),
            });

        let particle_bytes = (capacity as u64) * std::mem::size_of::<GpuParticle>() as u64;
        let instance_bytes = (capacity as u64) * std::mem::size_of::<GpuInstance>() as u64;
        check_buffer(&device, particle_bytes)?;
        check_buffer(&device, instance_bytes)?;

        let params = device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("horizon-particles-params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pool = device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("horizon-particles-pool"),
            size: particle_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let instances = device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("horizon-particles-instances"),
            size: instance_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("horizon-particles-sim-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: pool.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: instances.as_entire_binding(),
                },
            ],
        });

        Ok(Self {
            id: NEXT_SIMULATOR_ID.fetch_add(1, Ordering::Relaxed),
            device,
            pipeline,
            bind_group,
            params,
            pool,
            instances,
            probe: OnceLock::new(),
            last_count: std::sync::atomic::AtomicU32::new(0),
            capacity,
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn device_matches(&self, device: &GraphicsDevice) -> bool {
        self.device.device == device.device
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    pub fn device(&self) -> &GraphicsDevice {
        &self.device
    }

    pub fn pool_buffer(&self) -> &wgpu::Buffer {
        &self.pool
    }

    pub fn instances_buffer(&self) -> &wgpu::Buffer {
        &self.instances
    }

    /// Uploads particle states into the GPU pool without intermediate heap allocation.
    pub fn upload_states(&self, states: &[ParticleState]) -> Result<(), GraphicsError> {
        self.upload_states_at(0, states)
    }

    /// Uploads particle states into the GPU pool starting at `start_index`, wrapping at `capacity()`.
    pub fn upload_states_at(
        &self,
        start_index: u32,
        states: &[ParticleState],
    ) -> Result<(), GraphicsError> {
        let cap = self.capacity as usize;
        let count = states.len().min(cap);
        if count == 0 {
            return Ok(());
        }
        let slot = (start_index as usize) % cap;
        let first = count.min(cap - slot);
        self.write_pool_slice(slot, &states[..first])?;
        if first < count {
            self.write_pool_slice(0, &states[first..count])?;
        }
        Ok(())
    }

    fn write_pool_slice(
        &self,
        start_slot: usize,
        states: &[ParticleState],
    ) -> Result<(), GraphicsError> {
        if states.is_empty() {
            return Ok(());
        }
        let total_bytes = (states.len() * std::mem::size_of::<GpuParticle>()) as u64;
        check_buffer(&self.device, total_bytes)?;

        const CHUNK: usize = 256;
        let mut scratch = [GpuParticle::zeroed(); CHUNK];
        let elem_size = std::mem::size_of::<GpuParticle>() as u64;
        let mut offset = 0usize;
        while offset < states.len() {
            let n = (states.len() - offset).min(CHUNK);
            for (dst, src) in scratch[..n].iter_mut().zip(&states[offset..offset + n]) {
                *dst = GpuParticle::from(*src);
            }
            let bytes = bytemuck::cast_slice(&scratch[..n]);
            self.device.queue.write_buffer(
                &self.pool,
                ((start_slot + offset) as u64) * elem_size,
                bytes,
            );
            offset += n;
        }
        Ok(())
    }

    /// Runs the GPU simulation step and writes render instances.
    pub fn simulate(
        &self,
        count: u32,
        dt: f32,
        max_age: f32,
        gravity: Vec2,
    ) -> Result<(), GraphicsError> {
        let count = count.min(self.capacity);
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let max_age = if max_age.is_finite() {
            max_age.max(f32::MIN_POSITIVE)
        } else {
            2.5
        };
        let params = Params {
            count,
            capacity: self.capacity,
            _pad0: 0,
            _pad1: 0,
            dt,
            inv_max_age: 1.0 / max_age,
            gravity: [
                if gravity.x.is_finite() {
                    gravity.x
                } else {
                    0.0
                },
                if gravity.y.is_finite() {
                    gravity.y
                } else {
                    0.0
                },
            ],
        };
        self.device
            .queue
            .write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        let mut encoder = self.device.encoder("horizon-particles-sim");
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("horizon-particles-sim-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, Some(&self.bind_group), &[]);
            let max_wg = self
                .device
                .device
                .limits()
                .max_compute_workgroups_per_dimension;
            let wg = count.div_ceil(WORKGROUP_SIZE).min(max_wg);
            if wg > 0 {
                pass.dispatch_workgroups(wg, 1, 1);
            }
        }
        self.device.submit(encoder);
        self.last_count.store(count, Ordering::Release);
        Ok(())
    }

    /// Count positive lifetimes in the most recently submitted simulation prefix.
    /// Returns false when a previous probe is pending. Counting and mapping are
    /// opt-in. The ordinary simulation performs no additional GPU work.
    pub fn request_alive_count(
        &self,
        count: u32,
        done: impl FnOnce(Result<u32, String>) + Send + 'static,
    ) -> bool {
        let probe = self.probe.get_or_init(|| AliveProbe::new(self));
        if probe.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        let end = count.min(self.last_count.load(Ordering::Acquire));
        self.device
            .queue
            .write_buffer(&probe.counter, 0, bytemuck::cast_slice(&[0u32, end]));
        let mut encoder = self.device.encoder("Horizon particle count");
        if end > 0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Horizon live particles"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&probe.pipeline);
            pass.set_bind_group(0, Some(&probe.group), &[]);
            pass.dispatch_workgroups(
                end.div_ceil(64).min(
                    self.device
                        .device
                        .limits()
                        .max_compute_workgroups_per_dimension,
                ),
                1,
                1,
            );
        }
        encoder.copy_buffer_to_buffer(&probe.counter, 0, &probe.staging, 0, 4);
        self.device.submit(encoder);
        let buffer = probe.staging.clone();
        let busy = Arc::clone(&probe.busy);
        probe
            .staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let value = result.map_err(|e| e.to_string()).and_then(|()| {
                    let count = buffer
                        .slice(..)
                        .get_mapped_range()
                        .map(|bytes| u32::from_le_bytes(bytes[..4].try_into().unwrap()))
                        .map_err(|e| e.to_string());
                    buffer.unmap();
                    count
                });
                busy.store(false, Ordering::Release);
                done(value);
            });
        true
    }

    /// Progress a requested count without waiting. Browsers deliver map callbacks on their event loop.
    pub fn poll_alive_count(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self
            .probe
            .get()
            .is_some_and(|p| p.busy.load(Ordering::Acquire))
        {
            let _ = horizon_graphics::poll(&self.device.device, wgpu::PollType::Poll);
        }
    }

    /// Reads simulated instances back to CPU memory (for Canvas draw bridge / tests).
    pub async fn read_instances(&self, count: u32) -> Result<Vec<ParticleInstance>, GraphicsError> {
        let count = count.min(self.capacity) as usize;
        let byte_len = (count * std::mem::size_of::<GpuInstance>()) as u64;
        if byte_len == 0 {
            return Ok(Vec::new());
        }
        check_buffer(&self.device, byte_len)?;
        let readback = self.device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("horizon-particles-readback"),
            size: byte_len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.encoder("horizon-particles-readback");
        encoder.copy_buffer_to_buffer(&self.instances, 0, &readback, 0, byte_len);
        let _submission = self.device.submit(encoder);

        let (tx, rx) = futures_channel::oneshot::channel();
        let slice = readback.slice(0..byte_len);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.device
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: _submission,
                timeout: Some(std::time::Duration::from_secs(15)),
            })
            .map_err(|e| GraphicsError::Readback(e.to_string()))?;
        rx.await
            .map_err(|_| GraphicsError::Readback("device closed".into()))?
            .map_err(|e| GraphicsError::Readback(e.to_string()))?;

        let bytes = slice
            .get_mapped_range()
            .map_err(|e| GraphicsError::Readback(e.to_string()))?;
        let raw: &[GpuInstance] = bytemuck::cast_slice(&bytes);
        let out = raw.iter().copied().map(ParticleInstance::from).collect();
        drop(bytes);
        readback.unmap();
        Ok(out)
    }
}

struct AliveProbe {
    busy: Arc<AtomicBool>,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
    counter: wgpu::Buffer,
    staging: wgpu::Buffer,
}
impl AliveProbe {
    fn new(sim: &GpuParticleSimulator) -> Self {
        let device = &sim.device.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Horizon live particle reduction"),
            source: wgpu::ShaderSource::Wgsl(ALIVE_COUNT_WGSL.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Horizon live particle count"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(device).cache(),
        });
        let counter = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Horizon live count"),
            size: 8,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Horizon live count staging"),
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Horizon count inputs"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim.instances.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: counter.as_entire_binding(),
                },
            ],
        });
        Self {
            pipeline,
            group,
            staging,
            counter,
            busy: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn bgl(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bgl_storage(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    bgl(binding, wgpu::BufferBindingType::Storage { read_only })
}

fn check_buffer(device: &GraphicsDevice, bytes: u64) -> Result<(), GraphicsError> {
    if bytes > device.device.limits().max_buffer_size {
        Err(GraphicsError::BufferSize { bytes })
    } else {
        Ok(())
    }
}

const SHADER: &str = r#"
struct Params {
    count: u32,
    capacity: u32,
    _pad0: u32,
    _pad1: u32,
    dt: f32,
    inv_max_age: f32,
    gravity: vec2<f32>,
};

struct Particle {
    position: vec2<f32>,
    velocity: vec2<f32>,
    life: f32,
    rate: f32,
};

struct Instance {
    offset: vec2<f32>,
    alive: f32,
    _pad: f32,
    velocity: vec2<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> pool: array<Particle>;
@group(0) @binding(2) var<storage, read_write> out_instances: array<Instance>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) groups: vec3u) {
    for (var i = gid.x; i < params.count; i += groups.x * 64u) {
        simulate_one(i);
    }
}
fn simulate_one(i: u32) {
    var p = pool[i];
    p.life = p.life - params.dt * params.inv_max_age * p.rate;
    if (p.life <= 0.0) {
        p.life = 0.0;
        p.velocity = vec2<f32>(0.0, 0.0);
    } else {
        p.velocity = p.velocity + params.gravity * params.dt;
        p.position = p.position + p.velocity * params.dt;
    }
    pool[i] = p;
    out_instances[i] = Instance(p.position, p.life, 0.0, p.velocity);
}
"#;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::types::ParticleState;
    use glam::Vec2;

    fn run<F: std::future::Future>(f: F) -> F::Output {
        pollster::block_on(f)
    }

    #[test]
    #[ignore = "requires real GPU adapter; opt-in with HORIZON_GPU_TEST=1"]
    fn gpu_simulation_produces_expected_instances() {
        if std::env::var("HORIZON_GPU_TEST").as_deref() != Ok("1") {
            eprintln!("skipping GPU test (set HORIZON_GPU_TEST=1)");
            return;
        }

        let device = run(GraphicsDevice::headless()).expect("headless device");
        let sim = GpuParticleSimulator::new(device, 4).expect("gpu simulator");

        let states = vec![
            ParticleState {
                position: Vec2::new(0.0, 0.0),
                velocity: Vec2::new(10.0, 0.0),
                life: 1.0,
                rate: 1.0,
            },
            ParticleState {
                position: Vec2::new(1.0, 2.0),
                velocity: Vec2::new(0.0, -1.0),
                life: 0.0,
                rate: 1.0,
            },
        ];
        sim.upload_states(&states).expect("upload");
        sim.simulate(2, 0.1, 2.0, Vec2::new(0.0, -9.8))
            .expect("simulate");
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        assert!(sim.request_alive_count(2, move |count| tx.send(count).unwrap()));
        let instances = run(sim.read_instances(2)).expect("readback");
        sim.poll_alive_count();
        assert_eq!(rx.try_recv().unwrap().unwrap(), 1);

        assert_eq!(instances.len(), 2);
        // first particle: velocity becomes (10, -0.98), position becomes (1.0, -0.098), life = 1 - 0.1/2*1 = 0.95
        assert!((instances[0].alive - 0.95).abs() < 1e-4);
        assert!((instances[0].velocity.x - 10.0).abs() < 1e-4);
        assert!((instances[0].velocity.y - (-0.98)).abs() < 1e-3);
        assert!((instances[0].offset.x - 1.0).abs() < 1e-3);
        assert!((instances[0].offset.y - (-0.098)).abs() < 1e-3);
        // dead particle stays dead
        assert_eq!(instances[1].alive, 0.0);
    }
}

const ALIVE_COUNT_WGSL: &str = r#"
struct Instance { offset:vec2f, alive:f32, pad:f32, velocity:vec2f, }
struct Counter { live:atomic<u32>, limit:u32, }
@group(0) @binding(0) var<storage,read> instances:array<Instance>;
@group(0) @binding(1) var<storage,read_write> counter:Counter;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid:vec3u,@builtin(num_workgroups) groups:vec3u){
    var n=0u;
    for(var i=gid.x;i<counter.limit;i+=groups.x*64u){
        if instances[i].alive>0.0 {n+=1u;}
    }
    if n>0u {_ = atomicAdd(&counter.live,n);}
}
"#;
