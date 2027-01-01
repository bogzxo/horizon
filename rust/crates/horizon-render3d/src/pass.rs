//! Descriptions of passes as data: which shader, which entry point, which bindings. A pass makes its
//! layouts from its description, so the tests can check every pass without a GPU.
//!
//! WebGPU counts every binding of a layout, used or not. So each entry point has layouts of its own, with
//! only the bindings it uses, and keeps the numbers its shader gives them.

use std::num::NonZeroU64;

use horizon_gpu::{
    BindGroupLayoutEntry, BindingType, BufferBindingType, ShaderStages, StorageTextureAccess, TextureFormat,
    TextureSampleType, TextureViewDimension,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassKind {
    Compute,
    /// A dispatch or draw whose size comes from the GPU.
    IndirectCompute,
    Draw,
    IndirectDraw,
    IndirectMeshTasks,
}

/// For pipelines that find the shadows of plants that sway, see shadow.wgsl.
pub const WITH_PLANTS: &[(&str, f64)] = &[("SHADOW_PLANTS", 1.0)];

/// One pipeline of the frame.
#[derive(Clone, Copy, Debug)]
pub struct PassDesc {
    /// The compute, vertex or task entry point, which also names the pass in messages.
    pub entry: &'static str,
    /// Further entry points: fragment, or mesh and fragment.
    pub also: &'static [&'static str],
    pub kind: PassKind,
    /// Storage buffers the plan's pass table gives it, at most 8.
    pub max_storage: u32,
    /// Modules from [`shaders`](crate::shaders), joined in this order.
    pub shader: &'static [&'static str],
    /// The bindings of group 0, group 1 and so on. Empty until the slot that owns the pass has designed them.
    pub groups: &'static [&'static [BindGroupLayoutEntry]],
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const RAY_SCENE: &[BindGroupLayoutEntry] = &[
    entry(0, ShaderStages::COMPUTE, BindingType::AccelerationStructure { vertex_return: false }),
];

impl PassDesc {
    /// A native pass whose bindings are inferred from each entry point.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) const fn inferred(
        entry: &'static str, fragments: &'static [&'static str], shader: &'static [&'static str],
    ) -> Self {
        let kind = if fragments.is_empty() { PassKind::Compute } else { PassKind::Draw };
        Self { entry, also: fragments, kind, max_storage: 0, shader, groups: &[] }
    }

    pub fn source(&self) -> String {
        crate::fresh::source(crate::shaders::compose(self.shader))
    }

    /// What its shader module is made of.
    pub(crate) fn module(&self) -> horizon_gpu::ShaderModuleDescriptor<'static> {
        horizon_gpu::ShaderModuleDescriptor {
            label: Some(self.entry),
            source: horizon_gpu::ShaderSource::Wgsl(self.source().into()),
        }
    }

    /// Storage buffers that `stage` sees.
    pub fn storage_buffers(&self, stage: ShaderStages) -> u32 {
        self.count(stage, |ty| {
            matches!(ty, BindingType::Buffer { ty: BufferBindingType::Storage { .. }, .. })
        })
    }

    /// Bindings of one kind that `stage` sees.
    pub fn count(&self, stage: ShaderStages, kind: impl Fn(&BindingType) -> bool) -> u32 {
        let all = self.groups.iter().flat_map(|group| group.iter());
        all.filter(|e| e.visibility.contains(stage) && kind(&e.ty)).count() as u32
    }

    pub fn bind_group_layouts(&self, device: &horizon_gpu::Device) -> Vec<horizon_gpu::BindGroupLayout> {
        let one = |entries: &&[BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor { label: Some(self.entry), entries })
        };
        self.groups.iter().map(one).collect()
    }

    pub fn pipeline_layout(&self, device: &horizon_gpu::Device, groups: &[horizon_gpu::BindGroupLayout]) -> horizon_gpu::PipelineLayout {
        let groups: Vec<_> = groups.iter().map(Some).collect();
        device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some(self.entry),
            bind_group_layouts: &groups,
            immediate_size: 0,
        })
    }
}

const fn entry(binding: u32, visibility: ShaderStages, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry { binding, visibility, ty, count: None }
}

const fn buffer(binding: u32, stages: ShaderStages, ty: BufferBindingType, offset: bool, size: u64) -> BindGroupLayoutEntry {
    let min_binding_size = NonZeroU64::new(size);
    entry(binding, stages, BindingType::Buffer { ty, has_dynamic_offset: offset, min_binding_size })
}

/// A uniform buffer that holds one `T`.
pub const fn uniform<T>(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    buffer(binding, stages, BufferBindingType::Uniform, false, size_of::<T>() as u64)
}

/// One of several `T`s in a uniform buffer, picked by a dynamic offset.
pub const fn uniform_offset<T>(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    buffer(binding, stages, BufferBindingType::Uniform, true, size_of::<T>() as u64)
}

/// `var<storage, read>`
pub const fn storage(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    buffer(binding, stages, BufferBindingType::Storage { read_only: true }, false, 0)
}

/// `var<storage, read_write>`
pub const fn storage_mut(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    buffer(binding, stages, BufferBindingType::Storage { read_only: false }, false, 0)
}

pub const fn texture(
    binding: u32,
    stages: ShaderStages,
    sample_type: TextureSampleType,
    view_dimension: TextureViewDimension,
) -> BindGroupLayoutEntry {
    entry(binding, stages, BindingType::Texture { sample_type, view_dimension, multisampled: false })
}

/// `texture_2d<f32>` that is only loaded, which is all `R32Float` allows.
pub const fn texture_load(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture(binding, stages, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2)
}

/// `texture_2d<u32>`
pub const fn texture_uint(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture(binding, stages, TextureSampleType::Uint, TextureViewDimension::D2)
}

/// `texture_depth_2d`
pub const fn texture_depth(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture(binding, stages, TextureSampleType::Depth, TextureViewDimension::D2)
}

/// A two-dimensional storage texture.
pub const fn storage_texture(
    binding: u32,
    stages: ShaderStages,
    access: StorageTextureAccess,
    format: TextureFormat,
) -> BindGroupLayoutEntry {
    entry(binding, stages, BindingType::StorageTexture { access, format, view_dimension: TextureViewDimension::D2 })
}
