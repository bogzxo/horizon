//! What an adapter offers to the 3D renderer beyond core WebGPU, and what a device is asked for.

use horizon_gpu::{Features, Limits};

const MIB: u64 = 1 << 20;

/// What a device can add. None of it is needed for a correct image, and the default is a device with
/// core WebGPU and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps3D {
    pub timestamps: bool,
    /// Inline ray traversal of native triangle acceleration structures.
    pub ray_queries: bool,
    /// Task and mesh shaders, with limits that hold the renderer's own.
    pub mesh_shaders: bool,
    /// 64-bit atomics on buffers.
    pub int64_buffer: bool,
    /// 64-bit atomics on textures.
    pub int64_texture: bool,
    pub subgroups: bool,
    /// Arrays of textures, indexed by a value that differs between invocations.
    pub bindless: bool,
    /// Blending with two colours of one shader.
    pub two_colors: bool,
    pub bc: bool,
    pub astc: bool,
    /// The largest storage binding, at most 2 GiB. 0 stands for the 128 MiB every device has.
    pub max_binding: u64,
}

/// How the hardware draws clusters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareRaster {
    MeshShaders,
    VertexPulling,
}

/// How small clusters are drawn in compute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftwareRaster {
    /// One 64-bit atomic a pixel, on a buffer.
    S64,
    /// The same on a texture.
    S64Texture,
    /// Two dispatches with 32-bit atomics.
    S32,
    /// The hardware draws everything.
    Off,
}

const INT64_BUFFER: Features = Features::SHADER_INT64.union(Features::SHADER_INT64_ATOMIC_MIN_MAX);
const INT64_TEXTURE: Features =
    Features::SHADER_INT64.union(Features::TEXTURE_INT64_ATOMIC).union(Features::TEXTURE_ATOMIC);
const BINDLESS: Features = Features::TEXTURE_BINDING_ARRAY
    .union(Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING);

impl Caps3D {
    /// The most a storage binding is asked to hold.
    pub const LARGEST_BINDING: u64 = 2048 * MIB;

    /// Everything the renderer knows how to use.
    pub const ALL: Self = Self {
        timestamps: true,
        ray_queries: true,
        mesh_shaders: true,
        int64_buffer: true,
        int64_texture: true,
        subgroups: true,
        bindless: true,
        two_colors: true,
        bc: true,
        astc: true,
        max_binding: Self::LARGEST_BINDING,
    };

    /// Tier 1 is `(MeshShaders, S64)`. Each half falls back on its own.
    pub fn raster(&self) -> (HardwareRaster, SoftwareRaster) {
        let hardware = if self.mesh_shaders {
            HardwareRaster::MeshShaders
        } else {
            HardwareRaster::VertexPulling
        };
        let software = match (self.int64_buffer, self.int64_texture) {
            (true, _) => SoftwareRaster::S64,
            (false, true) => SoftwareRaster::S64Texture,
            // S32 was slower than the hardware in the trial, so it has to be asked for.
            (false, false) => SoftwareRaster::Off,
        };
        (hardware, software)
    }

    /// What an adapter with these features and limits offers.
    pub fn offered(features: Features, limits: &Limits) -> Self {
        let largest = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
            .min(Self::LARGEST_BINDING);
        Self {
            timestamps: features.contains(Features::TIMESTAMP_QUERY),
            ray_queries: !cfg!(target_arch = "wasm32")
                && features.contains(Features::EXPERIMENTAL_RAY_QUERY)
                && limits.max_blas_primitive_count > 0
                && limits.max_blas_geometry_count > 0
                && limits.max_tlas_instance_count > 0
                && limits.max_acceleration_structures_per_shader_stage > 0,
            mesh_shaders: features.contains(Features::EXPERIMENTAL_MESH_SHADER)
                && holds_cluster_meshes(limits),
            int64_buffer: features.contains(INT64_BUFFER),
            int64_texture: features.contains(INT64_TEXTURE),
            subgroups: features.contains(Features::SUBGROUP),
            bindless: features.contains(BINDLESS),
            two_colors: features.contains(Features::DUAL_SOURCE_BLENDING),
            bc: features.contains(Features::TEXTURE_COMPRESSION_BC),
            astc: features.contains(Features::TEXTURE_COMPRESSION_ASTC),
            max_binding: if largest > Limits::default().max_storage_buffer_binding_size {
                largest
            } else {
                0
            },
        }
    }

    /// Without what an adapter names but can't do. The software adapter of Chrome and Edge 159 takes textures in BC7 and
    /// BC5 without an error and reads every one of them as black. Without blocks a page unpacks them itself. Mesa's Vulkan
    /// driver for the CPU, 25.2.8 as in Ubuntu 24.04, draws a scene with mesh shaders without its ground. Without them the
    /// vertex shader reads the clusters, and the ground is there.
    ///
    /// On Metal mesh shaders and 64-bit atomics are off until the renderer of today has run with them on a Mac.
    /// `HORIZON_METAL_MESH=1` turns them on.
    pub fn that_work_on(self, backend: horizon_gpu::Backend, kind: horizon_gpu::DeviceType) -> Self {
        let mut caps = self.that_work_with(backend, kind, std::env::var("HORIZON_METAL_MESH").is_ok_and(|on| on == "1"));
        if std::env::var("HORIZON_TEST_VERTEX_ONLY").is_ok_and(|on| on == "1") {
            (caps.mesh_shaders, caps.int64_buffer, caps.int64_texture) = (false, false, false);
        }
        caps
    }

    fn that_work_with(mut self, backend: horizon_gpu::Backend, kind: horizon_gpu::DeviceType, metal_mesh: bool) -> Self {
        self.ray_queries &= kind != horizon_gpu::DeviceType::Cpu && backend != horizon_gpu::Backend::BrowserWebGpu;
        self.bc &= backend != horizon_gpu::Backend::BrowserWebGpu || kind != horizon_gpu::DeviceType::Cpu;
        self.mesh_shaders &= backend != horizon_gpu::Backend::Vulkan || kind != horizon_gpu::DeviceType::Cpu;
        if backend == horizon_gpu::Backend::Metal && !metal_mesh {
            (self.mesh_shaders, self.int64_buffer, self.int64_texture) = (false, false, false);
        }
        self
    }

    /// What both have.
    pub fn and(self, other: Self) -> Self {
        Self {
            timestamps: self.timestamps && other.timestamps,
            ray_queries: self.ray_queries && other.ray_queries,
            mesh_shaders: self.mesh_shaders && other.mesh_shaders,
            int64_buffer: self.int64_buffer && other.int64_buffer,
            int64_texture: self.int64_texture && other.int64_texture,
            subgroups: self.subgroups && other.subgroups,
            bindless: self.bindless && other.bindless,
            two_colors: self.two_colors && other.two_colors,
            bc: self.bc && other.bc,
            astc: self.astc && other.astc,
            max_binding: self.max_binding.min(other.max_binding),
        }
    }

    /// The device features that stand for these.
    pub(crate) fn features(&self) -> Features {
        [
            (self.timestamps, Features::TIMESTAMP_QUERY),
            (self.ray_queries, Features::EXPERIMENTAL_RAY_QUERY),
            (self.mesh_shaders, Features::EXPERIMENTAL_MESH_SHADER),
            (self.int64_buffer, INT64_BUFFER),
            (self.int64_texture, INT64_TEXTURE),
            (self.subgroups, Features::SUBGROUP),
            (self.bindless, BINDLESS),
            (self.two_colors, Features::DUAL_SOURCE_BLENDING),
            (self.bc, Features::TEXTURE_COMPRESSION_BC),
            (self.astc, Features::TEXTURE_COMPRESSION_ASTC),
        ]
        .into_iter()
        .filter(|(wanted, _)| *wanted)
        .fold(Features::empty(), |all, (_, feature)| all | feature)
    }

    /// `base` with what these need raised to what the adapter supports. Nothing is raised for the
    /// default.
    pub(crate) fn limits(&self, base: Limits, supported: &Limits) -> Limits {
        let mut limits = base;
        if self.max_binding > limits.max_storage_buffer_binding_size {
            limits.max_storage_buffer_binding_size = self.max_binding;
            limits.max_buffer_size = limits
                .max_buffer_size
                .max(supported.max_buffer_size.min(Self::LARGEST_BINDING));
        }
        if self.bindless {
            limits.max_binding_array_elements_per_shader_stage =
                supported.max_binding_array_elements_per_shader_stage;
            limits.max_binding_array_sampler_elements_per_shader_stage =
                supported.max_binding_array_sampler_elements_per_shader_stage;
        }
        if self.ray_queries {
            limits.max_blas_primitive_count = supported.max_blas_primitive_count;
            limits.max_blas_geometry_count = supported.max_blas_geometry_count;
            limits.max_tlas_instance_count = supported.max_tlas_instance_count;
            limits.max_acceleration_structures_per_shader_stage = supported.max_acceleration_structures_per_shader_stage;
            limits.max_buffers_and_acceleration_structures_per_shader_stage = supported.max_buffers_and_acceleration_structures_per_shader_stage;
        }
        if self.mesh_shaders {
            // All of these are 0 by default, which allows no mesh draw at all.
            let s = supported;
            limits.max_task_workgroup_total_count = s.max_task_workgroup_total_count;
            limits.max_task_workgroups_per_dimension = s.max_task_workgroups_per_dimension;
            limits.max_mesh_workgroup_total_count = s.max_mesh_workgroup_total_count;
            limits.max_mesh_workgroups_per_dimension = s.max_mesh_workgroups_per_dimension;
            limits.max_task_invocations_per_workgroup = s.max_task_invocations_per_workgroup;
            limits.max_task_invocations_per_dimension = s.max_task_invocations_per_dimension;
            limits.max_mesh_invocations_per_workgroup = s.max_mesh_invocations_per_workgroup;
            limits.max_mesh_invocations_per_dimension = s.max_mesh_invocations_per_dimension;
            limits.max_task_payload_size = s.max_task_payload_size;
            limits.max_mesh_output_vertices = s.max_mesh_output_vertices;
            limits.max_mesh_output_primitives = s.max_mesh_output_primitives;
            limits.max_mesh_output_layers = s.max_mesh_output_layers;
            limits.max_mesh_multiview_view_count = s.max_mesh_multiview_view_count;
        }
        limits
    }
}

/// Whether the cluster shaders fit: a task group hands 32 clusters to 32 mesh groups, a mesh group
/// draws 64 vertices and 124 triangles with 32 invocations, and a full list is 16,384 task groups.
fn holds_cluster_meshes(limits: &Limits) -> bool {
    limits.max_task_workgroups_per_dimension >= 16_384
        && limits.max_task_workgroup_total_count >= 16_384
        && limits.max_mesh_workgroups_per_dimension >= 32
        && limits.max_mesh_workgroup_total_count >= 32
        && limits.max_task_invocations_per_workgroup >= 32
        && limits.max_task_invocations_per_dimension >= 32
        && limits.max_mesh_invocations_per_workgroup >= 32
        && limits.max_mesh_invocations_per_dimension >= 32
        && limits.max_task_payload_size >= 128
        && limits.max_mesh_output_vertices >= 64
        && limits.max_mesh_output_primitives >= 124
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rich() -> Limits {
        Limits {
            max_storage_buffer_binding_size: 1 << 40,
            max_buffer_size: 1 << 40,
            max_binding_array_elements_per_shader_stage: 500_000,
            max_binding_array_sampler_elements_per_shader_stage: 1_000,
            max_bind_groups: 8,
            max_blas_primitive_count: 1 << 20,
            max_blas_geometry_count: 32,
            max_tlas_instance_count: 1024,
            max_acceleration_structures_per_shader_stage: 2,
            max_buffers_and_acceleration_structures_per_shader_stage: 128,
            max_storage_buffers_per_shader_stage: 64,
            ..Limits::default().using_recommended_minimum_mesh_shader_values()
        }
    }

    #[test]
    fn a_software_adapter_of_a_browser_gets_no_blocks() {
        use horizon_gpu::{Backend, DeviceType};
        let bc = |backend, kind| Caps3D::ALL.that_work_on(backend, kind).bc;
        assert!(!bc(Backend::BrowserWebGpu, DeviceType::Cpu));
        assert!(bc(Backend::BrowserWebGpu, DeviceType::Other));
        assert!(bc(Backend::Dx12, DeviceType::Cpu) && bc(Backend::Vulkan, DeviceType::DiscreteGpu));
    }

    /// Vertex pulling with 64-bit atomics would be a third way to draw on a Mac, so both go together.
    #[test]
    fn metal_has_mesh_shaders_and_64_bits_only_when_asked() {
        use horizon_gpu::{Backend, DeviceType};
        let on = |backend, asked| Caps3D::ALL.that_work_with(backend, DeviceType::IntegratedGpu, asked);
        let plain = Caps3D { mesh_shaders: false, int64_buffer: false, int64_texture: false, ..Caps3D::ALL };
        assert_eq!(on(Backend::Metal, false), plain);
        assert_eq!(plain.raster(), (HardwareRaster::VertexPulling, SoftwareRaster::Off));
        assert_eq!(on(Backend::Metal, true), Caps3D::ALL);
        for backend in [Backend::Dx12, Backend::Vulkan] {
            assert_eq!([on(backend, false), on(backend, true)], [Caps3D::ALL; 2]);
        }
    }

    #[test]
    fn vulkan_on_the_cpu_draws_without_mesh_shaders() {
        use horizon_gpu::{Backend, DeviceType};
        let raster = |backend, kind| Caps3D::ALL.that_work_on(backend, kind).raster();
        assert_eq!(raster(Backend::Vulkan, DeviceType::Cpu), (HardwareRaster::VertexPulling, SoftwareRaster::S64));
        for (backend, kind) in [(Backend::Vulkan, DeviceType::DiscreteGpu), (Backend::Dx12, DeviceType::Cpu)] {
            assert_eq!(raster(backend, kind), (HardwareRaster::MeshShaders, SoftwareRaster::S64), "{backend:?} {kind:?}");
        }
    }

    #[test]
    fn an_adapter_with_everything_is_tier_1() {
        let caps = Caps3D::offered(Caps3D::ALL.features(), &rich());
        assert_eq!(caps, Caps3D::ALL);
        assert_eq!(caps.raster(), (HardwareRaster::MeshShaders, SoftwareRaster::S64));
    }

    #[test]
    fn a_plain_adapter_offers_nothing_and_is_asked_for_nothing() {
        let caps = Caps3D::offered(Features::empty(), &Limits::default());
        assert_eq!(caps, Caps3D::default());
        assert_eq!(caps.raster(), (HardwareRaster::VertexPulling, SoftwareRaster::Off));
        assert_eq!(caps.features(), Features::empty());
        // Even on an adapter that has far more.
        assert_eq!(caps.limits(Limits::default(), &rich()), Limits::default());
    }

    #[test]
    fn each_capability_falls_back_on_its_own() {
        let all = Caps3D::ALL.features();
        let without = |f: Features| Caps3D::offered(all - f, &rich());
        assert_eq!(
            without(Features::EXPERIMENTAL_MESH_SHADER).raster(),
            (HardwareRaster::VertexPulling, SoftwareRaster::S64)
        );
        assert_eq!(
            without(Features::SHADER_INT64_ATOMIC_MIN_MAX).raster(),
            (HardwareRaster::MeshShaders, SoftwareRaster::S64Texture)
        );
        assert_eq!(
            without(Features::SHADER_INT64).raster(),
            (HardwareRaster::MeshShaders, SoftwareRaster::Off)
        );
        assert!(!without(Features::EXPERIMENTAL_RAY_QUERY).ray_queries);
        let no_instances = Limits { max_tlas_instance_count: 0, ..rich() };
        assert!(!Caps3D::offered(all, &no_instances).ray_queries);
        assert!(!Caps3D::ALL.that_work_on(horizon_gpu::Backend::Vulkan, horizon_gpu::DeviceType::Cpu).ray_queries);
        // Mesh shaders that cannot draw a whole cluster are no use.
        let small = Limits { max_mesh_output_primitives: 100, ..rich() };
        assert!(!Caps3D::offered(all, &small).mesh_shaders);
    }

    #[test]
    fn only_what_is_used_is_raised() {
        let limits = Caps3D::ALL.limits(Limits::default(), &rich());
        assert_eq!(limits.max_storage_buffer_binding_size, 2 << 30);
        assert_eq!(limits.max_buffer_size, 2 << 30);
        assert_eq!(limits.max_mesh_output_primitives, 256);
        // The shaders keep to the baseline here in both tiers.
        assert_eq!(limits.max_bind_groups, Limits::default().max_bind_groups);
        assert_eq!(
            limits.max_storage_buffers_per_shader_stage,
            Limits::default().max_storage_buffers_per_shader_stage
        );

        let bindings_only = Caps3D { max_binding: 512 * MIB, ..Default::default() };
        let limits = bindings_only.limits(Limits::default(), &rich());
        assert_eq!(limits.max_storage_buffer_binding_size, 512 * MIB);
        assert_eq!(limits.max_mesh_output_vertices, 0);
        assert_eq!(limits.max_binding_array_elements_per_shader_stage, 0);
    }

    #[test]
    fn and_keeps_what_both_have() {
        let left = Caps3D { bc: true, subgroups: true, max_binding: 300 * MIB, ..Default::default() };
        let right = Caps3D { bc: true, max_binding: 200 * MIB, ..Default::default() };
        assert_eq!(left.and(right), right);
        assert_eq!(Caps3D::ALL.and(Caps3D::default()), Caps3D::default());
    }
}
