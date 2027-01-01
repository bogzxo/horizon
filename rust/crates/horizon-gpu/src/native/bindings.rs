//! Binding tables are immutable. Validate them once and keep the native
//! transition list beside the table for replay without shader reflection.
use super::*;
use smallvec::SmallVec;

handle!(BindGroupLayout, TableLayout);
handle!(PipelineLayout, Signature);
handle!(BindGroup, Table);

#[derive(Clone, Debug, Default)]
pub struct BindGroupLayoutDescriptor<'a> {
    pub label: Label<'a>,
    pub entries: &'a [BindGroupLayoutEntry],
}
#[derive(Clone, Debug, Default)]
pub struct PipelineLayoutDescriptor<'a> {
    pub label: Label<'a>,
    pub bind_group_layouts: &'a [Option<&'a BindGroupLayout>],
    pub immediate_size: u32,
}
#[derive(Clone, Debug)]
pub struct BindGroupDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: &'a BindGroupLayout,
    pub entries: &'a [BindGroupEntry<'a>],
}
#[derive(Clone, Debug)]
pub struct BindGroupEntry<'a> {
    pub binding: u32,
    pub resource: BindingResource<'a>,
}
#[derive(Clone, Debug)]
pub enum BindingResource<'a> {
    Buffer(BufferBinding<'a>),
    Sampler(&'a Sampler),
    AccelerationStructure(&'a RayScene),
    TextureView(&'a TextureView),
    TextureViewArray(&'a [&'a TextureView]),
}
#[derive(Clone, Debug)]
pub struct BufferBinding<'a> {
    pub buffer: &'a Buffer,
    pub offset: BufferAddress,
    pub size: Option<BufferSize>,
}
impl Buffer {
    pub fn as_entire_binding(&self) -> BindingResource<'_> {
        BindingResource::Buffer(self.as_entire_buffer_binding())
    }
    pub fn as_entire_buffer_binding(&self) -> BufferBinding<'_> {
        BufferBinding { buffer: self, offset: 0, size: None }
    }
}

pub(super) struct TableLayout {
    pub raw: Owned<dyn driver::DynBindGroupLayout>,
    pub entries: Box<[BindGroupLayoutEntry]>,
    structured: &'static [(u32, u32)],
}
pub(super) struct Signature {
    pub raw: Owned<dyn driver::DynPipelineLayout>,
    pub groups: Box<[Option<BindGroupLayout>]>,
}
pub(super) struct Table {
    pub raw: Owned<dyn driver::DynBindGroup>,
    pub layout: BindGroupLayout,
    pub buffers: Box<[(Buffer, Bu)]>,
    pub views: Box<[(TextureView, Tu)]>,
    _samplers: Box<[Sampler]>,
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
    pub scenes: Box<[RayScene]>,
    // (alignment, maximum offset), in ascending binding order
    dynamic: SmallVec<[(u32, u64); 2]>,
}
impl Table {
    pub fn check(&self, offsets: &[DynamicOffset]) {
        assert_eq!(offsets.len(), self.dynamic.len(), "dynamic offsets");
        for (&offset, &(align, maximum)) in offsets.iter().zip(&self.dynamic) {
            assert!(
                offset.is_multiple_of(align) && u64::from(offset) <= maximum,
                "invalid dynamic offset {offset} (alignment {align}, maximum {maximum})"
            );
        }
    }
}
impl BindGroupLayout {
    pub(super) fn compatible(&self, other: &Self) -> bool {
        self == other || (self.0.entries == other.0.entries && self.0.structured == other.0.structured)
    }
}

impl Device {
    pub fn create_bind_group_layout(&self, desc: &BindGroupLayoutDescriptor<'_>) -> BindGroupLayout {
        self.table_layout(desc, &[])
    }
    pub(super) fn table_layout(
        &self,
        desc: &BindGroupLayoutDescriptor<'_>,
        structured: &'static [(u32, u32)],
    ) -> BindGroupLayout {
        let ctx = &self.0.ctx;
        let mut entries = desc.entries.to_vec();
        entries.sort_unstable_by_key(|e| e.binding);
        assert!(entries.windows(2).all(|w| w[0].binding != w[1].binding), "duplicate binding");
        for e in &entries {
            assert!(e.binding < ctx.limits.max_bindings_per_bind_group);
            if let BindingType::AccelerationStructure { vertex_return } = e.ty {
                assert!(ctx.features.contains(Features::EXPERIMENTAL_RAY_QUERY) && !vertex_return);
            }
            if e.count.is_some() {
                assert!(
                    ctx.features.contains(Features::TEXTURE_BINDING_ARRAY)
                        && matches!(e.ty, BindingType::Texture { .. }),
                    "unsupported binding array"
                );
            }
        }
        let native = driver::BindGroupLayoutDescriptor {
            label: desc.label,
            flags: driver::BindGroupLayoutFlags::empty(),
            entries: &entries,
        };
        // SAFETY: bindings are unique, supported and sorted.
        let raw = unsafe { ctx.device.create_bind_group_layout(&native) }.expect("create GPU binding layout");
        BindGroupLayout(Arc::new(TableLayout {
            raw: owned!(ctx, raw, destroy_bind_group_layout),
            entries: entries.into(),
            structured,
        }))
    }
    pub fn create_pipeline_layout(&self, desc: &PipelineLayoutDescriptor<'_>) -> PipelineLayout {
        let ctx = &self.0.ctx;
        assert!(desc.bind_group_layouts.len() <= ctx.limits.max_bind_groups as usize);
        assert!(desc.immediate_size <= ctx.limits.max_immediate_size && desc.immediate_size.is_multiple_of(4));
        let groups = desc.bind_group_layouts.iter().map(|g| g.cloned()).collect::<Box<[_]>>();
        let refs = groups
            .iter()
            .map(|g| {
                g.as_ref().map(|layout| {
                    ctx.check(&layout.0.raw.ctx);
                    &*layout.0.raw
                })
            })
            .collect::<SmallVec<[_; 4]>>();
        let native = driver::PipelineLayoutDescriptor {
            label: desc.label,
            flags: driver::PipelineLayoutFlags::FIRST_VERTEX_INSTANCE | driver::PipelineLayoutFlags::NUM_WORK_GROUPS,
            bind_group_layouts: &refs,
            immediate_size: desc.immediate_size,
        };
        // SAFETY: the layout owns same-device binding layouts for its lifetime.
        let raw = unsafe { ctx.device.create_pipeline_layout(&native) }.expect("create GPU pipeline layout");
        drop(refs);
        PipelineLayout(Arc::new(Signature { raw: owned!(ctx, raw, destroy_pipeline_layout), groups }))
    }

    pub fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> BindGroup {
        let ctx = &self.0.ctx;
        let layout = &desc.layout.0;
        ctx.check(&layout.raw.ctx);
        assert_eq!(desc.entries.len(), layout.entries.len(), "binding count for {:?}", desc.label);
        let mut sorted = desc.entries.iter().collect::<SmallVec<[_; 16]>>();
        sorted.sort_unstable_by_key(|e| e.binding);
        let mut entries = SmallVec::<[_; 16]>::new();
        let mut buffers = SmallVec::<[_; 8]>::new();
        let mut samplers = SmallVec::<[_; 4]>::new();
        let mut textures = SmallVec::<[_; 8]>::new();
        let mut scenes = SmallVec::<[_; 1]>::new();
        let mut keep_scenes = Vec::new();
        let mut keep_buffers = Vec::new();
        let mut keep_views = Vec::new();
        let mut keep_samplers = Vec::new();
        let mut dynamic = SmallVec::new();
        for (entry, spec) in sorted.iter().zip(&layout.entries) {
            let binding = entry.binding;
            assert_eq!(binding, spec.binding, "binding for {:?}", desc.label);
            let count = spec.count.map_or(1, |n| n.get());
            let index = match (&entry.resource, spec.ty) {
                (BindingResource::Buffer(b), BindingType::Buffer { ty, has_dynamic_offset, min_binding_size }) => {
                    ctx.check(&b.buffer.0.raw.ctx);
                    let (required, state, alignment, limit) = match ty {
                        BufferBindingType::Uniform => (
                            BufferUsages::UNIFORM,
                            Bu::UNIFORM,
                            ctx.limits.min_uniform_buffer_offset_alignment,
                            ctx.limits.max_uniform_buffer_binding_size,
                        ),
                        BufferBindingType::Storage { read_only } => (
                            BufferUsages::STORAGE,
                            if read_only { Bu::STORAGE_READ_ONLY } else { Bu::STORAGE_READ_WRITE },
                            ctx.limits.min_storage_buffer_offset_alignment,
                            ctx.limits.max_storage_buffer_binding_size,
                        ),
                    };
                    assert!(b.buffer.usage().contains(required) && b.offset.is_multiple_of(alignment as u64));
                    let remaining = b.buffer.size().checked_sub(b.offset).expect("binding offset");
                    let size = b.size.or_else(|| BufferSize::new(remaining)).expect("empty binding");
                    assert!(size.get() <= remaining.min(limit) && min_binding_size.is_none_or(|min| size >= min));
                    if required == BufferUsages::STORAGE {
                        assert!(size.get().is_multiple_of(4));
                    }
                    if has_dynamic_offset {
                        dynamic.push((alignment, remaining - size.get()));
                    }
                    let index = buffers.len();
                    let mut native = driver::BufferBinding::new_unchecked(&*b.buffer.0.raw, b.offset, size);
                    if let Some(&(_, stride)) = layout.structured.iter().find(|&&(slot, _)| slot == binding) {
                        assert!(b.offset.is_multiple_of(stride as u64) && size.get().is_multiple_of(stride as u64));
                        native.structure_stride = stride;
                    }
                    buffers.push(native);
                    keep_buffers.push((b.buffer.clone(), state));
                    index
                }
                (
                    BindingResource::AccelerationStructure(scene),
                    BindingType::AccelerationStructure { vertex_return: false },
                ) => {
                    ctx.check(&scene.0.raw.ctx);
                    let index = scenes.len();
                    scenes.push(&*scene.0.raw);
                    keep_scenes.push((*scene).clone());
                    index
                }
                (BindingResource::Sampler(s), BindingType::Sampler(ty)) => {
                    ctx.check(&s.0.raw.ctx);
                    assert_eq!(s.0.comparison, ty == SamplerBindingType::Comparison);
                    assert!(ty != SamplerBindingType::NonFiltering || !s.0.filtering);
                    let index = samplers.len();
                    samplers.push(&*s.0.raw);
                    keep_samplers.push((*s).clone());
                    index
                }
                (resource, ty @ (BindingType::Texture { .. } | BindingType::StorageTexture { .. })) => {
                    let index = textures.len();
                    let views = match resource {
                        BindingResource::TextureView(v) => std::slice::from_ref(v),
                        BindingResource::TextureViewArray(v) => *v,
                        _ => panic!("expected texture binding {binding}"),
                    };
                    assert_eq!(views.len(), count as usize);
                    for &view in views {
                        let usage = binding_usage(ctx, &view.0, ty);
                        textures.push(driver::TextureBinding { view: &*view.0.raw, usage });
                        keep_views.push((view.clone(), usage));
                    }
                    index
                }
                _ => panic!("incompatible resource at binding {binding} for {:?}", desc.label),
            };
            entries.push(driver::BindGroupEntry { binding, resource_index: index as u32, count });
        }
        let native = driver::BindGroupDescriptor {
            label: desc.label,
            layout: &*layout.raw,
            buffers: &buffers,
            samplers: &samplers,
            textures: &textures,
            entries: &entries,
            acceleration_structures: &scenes,
            external_textures: &[],
        };
        // SAFETY: each binding has a matching resource of the declared type and
        // count. All offsets are in bounds. Table retains their owners.
        let raw = unsafe { ctx.device.create_bind_group(&native) }.expect("create GPU binding table");
        BindGroup(Arc::new(Table {
            raw: owned!(ctx, raw, destroy_bind_group),
            layout: desc.layout.clone(),
            dynamic,
            buffers: keep_buffers.into(),
            views: keep_views.into(),
            _samplers: keep_samplers.into(),
            scenes: keep_scenes.into(),
        }))
    }
}

fn binding_usage(ctx: &Context, view: &View, ty: BindingType) -> Tu {
    ctx.check(&view.raw.ctx);
    match ty {
        BindingType::Texture { sample_type, view_dimension, multisampled } => {
            assert_eq!(view.dimension, view_dimension);
            assert_eq!(view.texture.0.samples > 1, multisampled);
            assert!(view.usage.contains(TextureUsages::TEXTURE_BINDING));
            let actual =
                view.format.sample_type(Some(view.range.aspect), Some(ctx.features)).expect("texture sample type");
            assert!(
                sample_type == actual
                    || matches!(
                        (sample_type, actual),
                        (
                            TextureSampleType::Float { filterable: false },
                            TextureSampleType::Float { .. } | TextureSampleType::Depth
                        )
                    ),
                "expected {sample_type:?}, got {actual:?} for {:?}",
                view.format
            );
            Tu::RESOURCE
        }
        BindingType::StorageTexture { access, format, view_dimension } => {
            assert_eq!(view.dimension, view_dimension);
            assert_eq!(view.format, format);
            assert_eq!(view.range.mip_level_count, Some(1));
            assert!(view.usage.contains(TextureUsages::STORAGE_BINDING));
            match access {
                StorageTextureAccess::ReadOnly => Tu::STORAGE_READ_ONLY,
                StorageTextureAccess::WriteOnly => Tu::STORAGE_WRITE_ONLY,
                StorageTextureAccess::ReadWrite => Tu::STORAGE_READ_WRITE,
                StorageTextureAccess::Atomic => Tu::STORAGE_ATOMIC,
            }
        }
        _ => unreachable!(),
    }
}
