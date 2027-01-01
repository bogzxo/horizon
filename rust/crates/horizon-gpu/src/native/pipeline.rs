//! Native pipelines.

use super::*;
pub use driver::VertexBufferLayout;
use smallvec::SmallVec;
use std::num::NonZeroU32;

handle!(RenderPipeline, GraphicsProgram);
handle!(ComputePipeline, ComputeProgram);
handle!(PipelineCache, Cache);

#[derive(Clone, Debug)]
pub struct PipelineCompilationOptions<'a> {
    pub constants: &'a [(&'a str, f64)],
    pub zero_initialize_workgroup_memory: bool,
}
impl Default for PipelineCompilationOptions<'_> {
    fn default() -> Self {
        Self { constants: &[], zero_initialize_workgroup_memory: true }
    }
}
#[derive(Clone, Debug)]
pub struct PipelineCacheDescriptor<'a> {
    pub label: Label<'a>,
    pub data: Option<&'a [u8]>,
    pub fallback: bool,
}
#[derive(Clone, Debug)]
pub struct ComputePipelineDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: Option<&'a PipelineLayout>,
    pub module: &'a ShaderModule,
    pub entry_point: Label<'a>,
    pub compilation_options: PipelineCompilationOptions<'a>,
    pub cache: Option<&'a PipelineCache>,
}

macro_rules! stage_descriptor {
    ($name:ident $(,$field:ident: $ty:ty)?) => {
        #[derive(Clone, Debug)]
        pub struct $name<'a> {
            pub module: &'a ShaderModule,
            pub entry_point: Label<'a>,
            pub compilation_options: PipelineCompilationOptions<'a>,
            $(pub $field: $ty,)?
        }
    };
}
stage_descriptor!(VertexState, buffers: &'a [Option<VertexBufferLayout<'a>>]);
stage_descriptor!(FragmentState, targets: &'a [Option<ColorTargetState>]);
stage_descriptor!(TaskState);
stage_descriptor!(MeshState);
#[derive(Clone, Debug)]
pub struct RenderPipelineDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: Option<&'a PipelineLayout>,
    pub vertex: VertexState<'a>,
    pub primitive: PrimitiveState,
    pub depth_stencil: Option<DepthStencilState>,
    pub multisample: MultisampleState,
    pub fragment: Option<FragmentState<'a>>,
    pub multiview_mask: Option<NonZeroU32>,
    pub cache: Option<&'a PipelineCache>,
}
#[derive(Clone, Debug)]
pub struct MeshPipelineDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: Option<&'a PipelineLayout>,
    pub task: Option<TaskState<'a>>,
    pub mesh: MeshState<'a>,
    pub primitive: PrimitiveState,
    pub depth_stencil: Option<DepthStencilState>,
    pub multisample: MultisampleState,
    pub fragment: Option<FragmentState<'a>>,
    pub multiview: Option<NonZeroU32>,
    pub cache: Option<&'a PipelineCache>,
}

#[macro_export]
macro_rules! vertex_attr_array {
    ($($loc:expr => $fmt:ident),* $(,)?) => {
        $crate::packed_vertex_attributes([$($crate::VertexAttribute {
            format: $crate::VertexFormat::$fmt, offset: 0, shader_location: $loc
        }),*])
    };
}
#[doc(hidden)]
pub const fn packed_vertex_attributes<const N: usize>(mut a: [VertexAttribute; N]) -> [VertexAttribute; N] {
    let mut i = 1;
    while i < N {
        a[i].offset = a[i - 1].offset + a[i - 1].format.size();
        i += 1;
    }
    a
}

pub(super) struct Cache {
    raw: Owned<dyn driver::DynPipelineCache>,
    key: [u8; 16],
}
const CACHE_FORMAT: &[u8; 8] = b"HZPSO001";
impl PipelineCache {
    pub fn get_data(&self) -> Option<Vec<u8>> {
        let cache = &self.0;
        // SAFETY: cache and the creating device outlive this call.
        let data = unsafe { cache.raw.ctx.device.pipeline_cache_get_data(&*cache.raw) }?;
        let mut out = Vec::with_capacity(data.len() + 32);
        out.extend_from_slice(CACHE_FORMAT);
        out.extend_from_slice(&cache.key);
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(&data);
        Some(out)
    }
}
fn decode_cache<'a>(key: &[u8; 16], data: &'a [u8]) -> Option<&'a [u8]> {
    let rest = data.strip_prefix(CACHE_FORMAT)?.strip_prefix(key)?;
    let bytes = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?);
    (rest.len() - 8 == usize::try_from(bytes).ok()?).then_some(&rest[8..])
}
impl Device {
    /// # Safety
    /// Data must originate from a previous get_data call and be stored in a
    /// trusted location. Header checks reject stale adapters and truncated data.
    pub unsafe fn create_pipeline_cache(&self, desc: &PipelineCacheDescriptor<'_>) -> PipelineCache {
        let ctx = &self.0.ctx;
        assert!(ctx.features.contains(Features::PIPELINE_CACHE));
        let key = ctx.device.pipeline_cache_validation_key().expect("native pipeline cache key");
        let data = desc.data.and_then(|bytes| decode_cache(&key, bytes));
        if !desc.fallback && desc.data.is_some() && data.is_none() {
            ctx.errors.invalid("Incompatible pipeline cache");
        }
        let native = driver::PipelineCacheDescriptor { label: desc.label, data };
        // SAFETY: the caller vouches for provenance. The adapter and schema match.
        let raw = unsafe { ctx.device.create_pipeline_cache(&native) }.expect("create native pipeline cache");
        PipelineCache(Arc::new(Cache { raw: owned!(ctx, raw, destroy_pipeline_cache), key }))
    }
}
impl Context {
    pub(super) fn cache<'a>(&self, cache: Option<&'a PipelineCache>) -> Option<&'a dyn driver::DynPipelineCache> {
        cache.map(|c| {
            self.check(&c.0.raw.ctx);
            &*c.0.raw
        })
    }
}

struct Stage<'a> {
    module: &'a dyn driver::DynShaderModule,
    entry: &'a Entry,
    constants: naga::back::PipelineConstants,
    zero: bool,
}
impl<'a> Stage<'a> {
    fn new(
        ctx: &Context,
        module: &'a ShaderModule,
        kind: ShaderStages,
        name: Label<'_>,
        options: &PipelineCompilationOptions<'_>,
    ) -> Result<Self, String> {
        let entry = module.entry(kind, name)?;
        let raw = module.0.raw.as_ref().ok_or("Invalid shader")?;
        ctx.check(&raw.ctx);
        let [x, y, z] = entry.workgroup;
        let limits = &ctx.limits;
        if kind == ShaderStages::COMPUTE
            && (x > limits.max_compute_workgroup_size_x
                || y > limits.max_compute_workgroup_size_y
                || z > limits.max_compute_workgroup_size_z
                || x.saturating_mul(y).saturating_mul(z) > limits.max_compute_invocations_per_workgroup)
        {
            return Err(format!("Workgroup {x}x{y}x{z} exceeds device limits"));
        }
        let constants = options.constants.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        Ok(Self { module: &**raw, entry, constants, zero: options.zero_initialize_workgroup_memory })
    }

    fn native(&self) -> driver::ProgrammableStage<'_, dyn driver::DynShaderModule> {
        driver::ProgrammableStage {
            module: self.module,
            entry_point: &self.entry.name,
            constants: &self.constants,
            zero_initialize_workgroup_memory: self.zero,
        }
    }
}

pub(super) struct ComputeProgram {
    pub raw: Option<Owned<dyn driver::DynComputePipeline>>,
    pub layout: PipelineLayout,
    pub used: u32,
}
pub(super) struct GraphicsProgram {
    pub raw: Option<Owned<dyn driver::DynRenderPipeline>>,
    pub layout: PipelineLayout,
    pub used: u32,
    pub colors: Box<[Option<TextureFormat>]>,
    pub depth: Option<TextureFormat>,
    pub samples: u32,
    pub mesh: bool,
    pub vertices: u32,
}

fn used_groups(entries: &[&Entry]) -> u32 {
    entries.iter().flat_map(|e| &e.bindings).fold(0, |mask, (group, _)| mask | (1 << group))
}

impl PipelineLayout {
    fn group(&self, index: u32) -> BindGroupLayout {
        self.0.groups[index as usize].clone().expect("pipeline has no group at this index")
    }
}
impl ComputePipeline {
    /// Optional effects may keep their existing provider on a compilation
    /// failure. The diagnostic is still delivered through the error scope.
    pub fn is_valid(&self) -> bool {
        self.0.raw.is_some()
    }
    pub fn get_bind_group_layout(&self, index: u32) -> BindGroupLayout {
        self.0.layout.group(index)
    }
}
impl RenderPipeline {
    pub fn get_bind_group_layout(&self, index: u32) -> BindGroupLayout {
        self.0.layout.group(index)
    }
}

fn accepts(actual: BindingType, expected: BindingType) -> bool {
    use BindingType::*;
    match (actual, expected) {
        (Buffer { ty: a, min_binding_size: size, .. }, Buffer { ty: b, min_binding_size: min, .. }) => {
            a == b && (size.is_none() || size >= min)
        }
        (Sampler(a), Sampler(b)) => {
            a == b || a == SamplerBindingType::NonFiltering && b == SamplerBindingType::Filtering
        }
        (
            Texture { sample_type: a, view_dimension: av, multisampled: am },
            Texture { sample_type: b, view_dimension: bv, multisampled: bm },
        ) => {
            av == bv
                && am == bm
                && (a == b || matches!((a, b), (TextureSampleType::Float { .. }, TextureSampleType::Float { .. })))
        }
        _ => actual == expected,
    }
}

impl Device {
    fn signature(
        &self,
        label: Label<'_>,
        given: Option<&PipelineLayout>,
        stages: &[&Entry],
    ) -> Result<PipelineLayout, String> {
        let ctx = &self.0.ctx;
        if let Some(layout) = given {
            ctx.check(&layout.0.raw.ctx);
            for &(group, shader) in stages.iter().flat_map(|s| &s.bindings) {
                let entry = layout
                    .0
                    .groups
                    .get(group as usize)
                    .and_then(Option::as_ref)
                    .and_then(|g| g.0.entries.iter().find(|e| e.binding == shader.binding));
                if !entry.is_some_and(|e| {
                    e.visibility.contains(shader.visibility) && e.count == shader.count && accepts(e.ty, shader.ty)
                }) {
                    return Err(format!("Group {group}, shader requires {shader:?}, layout supplied {entry:?}"));
                }
            }
            return Ok(layout.clone());
        }
        let mut groups: Vec<Vec<BindGroupLayoutEntry>> = Vec::new();
        for &(group, shader) in stages.iter().flat_map(|s| &s.bindings) {
            if group >= ctx.limits.max_bind_groups {
                return Err("Too many bind groups".into());
            }
            let index = group as usize;
            if groups.len() <= index {
                groups.resize_with(index + 1, Vec::new);
            }
            let entries = &mut groups[index];
            if let Some(old) = entries.iter_mut().find(|e| e.binding == shader.binding) {
                if old.count != shader.count || !accepts(old.ty, shader.ty) && !accepts(shader.ty, old.ty) {
                    return Err(format!("Incompatible bindings {old:?} and {shader:?}"));
                }
                old.visibility |= shader.visibility;
                match (&mut old.ty, shader.ty) {
                    (
                        BindingType::Buffer { min_binding_size: a, .. },
                        BindingType::Buffer { min_binding_size: b, .. },
                    ) => *a = (*a).max(b),
                    (
                        BindingType::Texture { sample_type: TextureSampleType::Float { filterable: a }, .. },
                        BindingType::Texture { sample_type: TextureSampleType::Float { filterable: b }, .. },
                    ) => *a |= b,
                    _ => {}
                }
            } else {
                entries.push(shader);
            }
        }
        let owned = groups
            .iter()
            .map(|entries| self.create_bind_group_layout(&BindGroupLayoutDescriptor { label, entries }))
            .collect::<Vec<_>>();
        let groups = owned.iter().map(Some).collect::<SmallVec<[_; 4]>>();
        Ok(self.create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &groups,
            immediate_size: 0,
        }))
    }

    fn failed_layout(&self, label: Label<'_>, message: String, layout: Option<&PipelineLayout>) -> PipelineLayout {
        self.0.ctx.errors.invalid(format!("Pipeline {}: {message}", label.unwrap_or("<unnamed>")));
        layout.cloned().unwrap_or_else(|| self.create_pipeline_layout(&Default::default()))
    }

    pub fn create_compute_pipeline(&self, desc: &ComputePipelineDescriptor<'_>) -> ComputePipeline {
        let ctx = &self.0.ctx;
        let build = || -> Result<_, String> {
            let stage =
                Stage::new(ctx, desc.module, ShaderStages::COMPUTE, desc.entry_point, &desc.compilation_options)?;
            let layout = self.signature(desc.label, desc.layout, &[stage.entry])?;
            let native = driver::ComputePipelineDescriptor {
                label: desc.label,
                layout: &*layout.0.raw,
                stage: stage.native(),
                cache: ctx.cache(desc.cache),
            };
            // SAFETY: module and layout were validated together on this device.
            let p = unsafe { ctx.device.create_compute_pipeline(&native) }.map_err(|e| e.to_string())?;
            Ok(ComputeProgram {
                raw: Some(owned!(ctx, p, destroy_compute_pipeline)),
                layout,
                used: used_groups(&[stage.entry]),
            })
        };
        ComputePipeline(Arc::new(build().unwrap_or_else(|e| ComputeProgram {
            raw: None,
            layout: self.failed_layout(desc.label, e, desc.layout),
            used: 0,
        })))
    }
}

enum Geometry<'a> {
    Vertex(&'a VertexState<'a>),
    Mesh(Option<&'a TaskState<'a>>, &'a MeshState<'a>),
}

impl Device {
    pub fn create_render_pipeline(&self, desc: &RenderPipelineDescriptor<'_>) -> RenderPipeline {
        self.graphics(
            desc.label,
            desc.layout,
            Geometry::Vertex(&desc.vertex),
            desc.primitive,
            desc.depth_stencil.as_ref(),
            desc.multisample,
            desc.fragment.as_ref(),
            desc.multiview_mask,
            desc.cache,
        )
    }
    pub fn create_mesh_pipeline(&self, desc: &MeshPipelineDescriptor<'_>) -> RenderPipeline {
        self.graphics(
            desc.label,
            desc.layout,
            Geometry::Mesh(desc.task.as_ref(), &desc.mesh),
            desc.primitive,
            desc.depth_stencil.as_ref(),
            desc.multisample,
            desc.fragment.as_ref(),
            desc.multiview,
            desc.cache,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn graphics(
        &self,
        label: Label<'_>,
        given: Option<&PipelineLayout>,
        geometry: Geometry<'_>,
        primitive: PrimitiveState,
        depth: Option<&DepthStencilState>,
        multisample: MultisampleState,
        fragment: Option<&FragmentState<'_>>,
        multiview_mask: Option<NonZeroU32>,
        cache: Option<&PipelineCache>,
    ) -> RenderPipeline {
        let ctx = &self.0.ctx;
        let targets = fragment.map_or(&[][..], |s| s.targets);
        let build = || -> Result<_, String> {
            let mut entries = SmallVec::<[_; 3]>::new();
            let primary;
            let task;
            let mut vertices = 0;
            let vertex_processor = match geometry {
                Geometry::Vertex(v) => {
                    if v.buffers.len() > ctx.limits.max_vertex_buffers.min(32) as usize {
                        return Err("Too many vertex buffers".into());
                    }
                    for (i, b) in v.buffers.iter().enumerate() {
                        let Some(b) = b else { continue };
                        if b.array_stride > ctx.limits.max_vertex_buffer_array_stride as u64
                            || b.array_stride % 4 != 0
                            || b.attributes.iter().any(|a| {
                                a.shader_location >= ctx.limits.max_vertex_attributes
                                    || a.offset.saturating_add(a.format.size())
                                        > if b.array_stride == 0 {
                                            ctx.limits.max_vertex_buffer_array_stride as u64
                                        } else {
                                            b.array_stride
                                        }
                            })
                        {
                            return Err(format!("Invalid vertex buffer layout {i}"));
                        }
                        if !b.attributes.is_empty() {
                            vertices |= 1 << i;
                        }
                    }
                    primary = Stage::new(ctx, v.module, ShaderStages::VERTEX, v.entry_point, &v.compilation_options)?;
                    entries.push(primary.entry);
                    driver::VertexProcessor::Standard { vertex_buffers: v.buffers, vertex_stage: primary.native() }
                }
                Geometry::Mesh(t, m) => {
                    if !ctx.features.contains(Features::EXPERIMENTAL_MESH_SHADER) {
                        return Err("Mesh shaders unavailable".into());
                    }
                    task = t
                        .map(|s| Stage::new(ctx, s.module, ShaderStages::TASK, s.entry_point, &s.compilation_options))
                        .transpose()?;
                    if let Some(t) = &task {
                        entries.push(t.entry);
                    }
                    primary = Stage::new(ctx, m.module, ShaderStages::MESH, m.entry_point, &m.compilation_options)?;
                    entries.push(primary.entry);
                    driver::VertexProcessor::Mesh {
                        task_stage: task.as_ref().map(Stage::native),
                        mesh_stage: primary.native(),
                    }
                }
            };
            let frag = fragment
                .map(|s| Stage::new(ctx, s.module, ShaderStages::FRAGMENT, s.entry_point, &s.compilation_options))
                .transpose()?;
            if let Some(f) = &frag {
                entries.push(f.entry);
            }
            if targets.len() > ctx.limits.max_color_attachments as usize {
                return Err("Too many color targets".into());
            }
            let layout = self.signature(label, given, &entries)?;
            let native = driver::RenderPipelineDescriptor {
                label,
                layout: &*layout.0.raw,
                vertex_processor,
                primitive,
                depth_stencil: depth.cloned(),
                multisample,
                fragment_stage: frag.as_ref().map(Stage::native),
                color_targets: targets,
                multiview_mask,
                cache: ctx.cache(cache),
            };
            // SAFETY: all stages, their resource types and the pipeline
            // signature are checked and belong to the same device.
            let p = unsafe { ctx.device.create_render_pipeline(&native) }.map_err(|e| e.to_string())?;
            Ok((Some(owned!(ctx, p, destroy_render_pipeline)), layout, vertices, used_groups(&entries)))
        };
        let (raw, layout, vertices, used) =
            build().unwrap_or_else(|e| (None, self.failed_layout(label, e, given), 0, 0));
        RenderPipeline(Arc::new(GraphicsProgram {
            raw,
            layout,
            used,
            vertices,
            mesh: matches!(geometry, Geometry::Mesh(..)),
            samples: multisample.count,
            colors: targets.iter().map(|t| t.as_ref().map(|c| c.format)).collect(),
            depth: depth.map(|d| d.format),
        }))
    }
}
