//! Parse once. Keep only the interface of each entry point in the runtime.
//! The driver owns the validated IR and can compile further variants from it.
use super::*;
use std::borrow::Cow;

handle!(ShaderModule, Shader);

#[derive(Debug, Clone)]
pub enum ShaderSource<'a> {
    Wgsl(Cow<'a, str>),
}
#[derive(Debug, Clone)]
pub struct ShaderModuleDescriptor<'a> {
    pub label: Label<'a>,
    pub source: ShaderSource<'a>,
}

#[macro_export]
macro_rules! include_wgsl {
    ($file:expr $(,)?) => {
        $crate::ShaderModuleDescriptor {
            label: Some($file),
            source: $crate::ShaderSource::Wgsl(::std::borrow::Cow::Borrowed(include_str!($file))),
        }
    };
}

pub(super) struct Shader {
    pub raw: Option<Owned<dyn driver::DynShaderModule>>,
    pub entries: Vec<Entry>,
    info: CompilationInfo,
}
pub(super) struct Entry {
    pub name: String,
    pub stage: ShaderStages,
    pub bindings: Vec<(u32, BindGroupLayoutEntry)>,
    pub workgroup: [u32; 3],
}

impl ShaderModule {
    pub async fn get_compilation_info(&self) -> CompilationInfo {
        self.0.info.clone()
    }

    pub(super) fn entry(&self, stage: ShaderStages, name: Label<'_>) -> Result<&Entry, String> {
        let mut found = self.0.entries.iter().filter(|e| e.stage == stage && name.is_none_or(|n| n == e.name));
        match (found.next(), found.next()) {
            (Some(e), None) => Ok(e),
            _ => Err(format!("Expected one {stage:?} shader entry point matching {name:?}")),
        }
    }
}

impl Device {
    pub fn create_shader_module(&self, desc: ShaderModuleDescriptor<'_>) -> ShaderModule {
        self.compile(desc, ShaderRuntimeChecks::checked())
    }

    /// # Safety
    /// The caller must guarantee every property for which it disables a
    /// runtime check. Source and IR validation always run.
    pub unsafe fn create_shader_module_trusted(
        &self,
        desc: ShaderModuleDescriptor<'_>,
        checks: ShaderRuntimeChecks,
    ) -> ShaderModule {
        self.compile(desc, checks)
    }

    fn compile(&self, desc: ShaderModuleDescriptor<'_>, checks: ShaderRuntimeChecks) -> ShaderModule {
        let ctx = &self.0.ctx;
        let ShaderSource::Wgsl(source) = desc.source;
        let shader = match ctx.compile(desc.label, &source, checks) {
            Ok(shader) => shader,
            Err(message) => {
                ctx.errors.invalid(format!("Shader {}: {message}", desc.label.unwrap_or("<unnamed>")));
                Shader {
                    raw: None,
                    entries: Vec::new(),
                    info: CompilationInfo {
                        messages: vec![CompilationMessage {
                            message,
                            message_type: CompilationMessageType::Error,
                            location: None,
                        }],
                    },
                }
            }
        };
        ShaderModule(Arc::new(shader))
    }
}

impl Context {
    fn compile(
        self: &Arc<Self>,
        label: Label<'_>,
        source: &str,
        checks: ShaderRuntimeChecks,
    ) -> Result<Shader, String> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        let info = wgpu_naga_bridge::create_validator(
            self.features,
            self.adapter.0.raw.capabilities.downlevel.flags,
            naga::valid::ValidationFlags::all(),
        )
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).map_err(|e| e.to_string())?;
        let mut entries = Vec::with_capacity(module.entry_points.len());
        for (i, entry) in module.entry_points.iter().enumerate() {
            let usage = info.get_entry_point(i);
            let stage = wgpu_naga_bridge::map_naga_stage(entry.stage);
            let mut bindings = Vec::new();
            for (handle, var) in module.global_variables.iter() {
                let Some(id) = var.binding.as_ref() else { continue };
                if usage[handle].is_empty() {
                    continue;
                }
                let filter = usage.sampling_set.iter().any(|pair| pair.image == handle);
                let (base, count) = match module.types[var.ty].inner {
                    naga::TypeInner::BindingArray { base, size: naga::ArraySize::Constant(n) } => (base, Some(n)),
                    _ => (var.ty, None),
                };
                let ty = binding_type(var.space, &module.types[base].inner, filter, layouter[base].size)?;
                bindings.push((id.group, BindGroupLayoutEntry { binding: id.binding, visibility: stage, ty, count }));
            }
            entries.push(Entry { name: entry.name.clone(), stage, bindings, workgroup: entry.workgroup_size });
        }
        let shader =
            driver::ShaderInput::Naga(driver::NagaShader { module: Cow::Owned(module), info, debug_source: None });
        let native = driver::ShaderModuleDescriptor { label, runtime_checks: checks };
        // SAFETY: the module was validated with this device's features and
        // limits on runtime check removal are enforced at the caller boundary.
        let raw = unsafe { self.device.create_shader_module(&native, shader) }.map_err(|e| e.to_string())?;
        Ok(Shader { raw: Some(owned!(self, raw, destroy_shader_module)), entries, info: CompilationInfo::default() })
    }
}

fn binding_type(
    space: naga::AddressSpace,
    inner: &naga::TypeInner,
    filterable: bool,
    size: u32,
) -> Result<BindingType, String> {
    use TextureViewDimension as V;
    use naga::{
        AddressSpace as A, ImageClass as I, ImageDimension as D, ScalarKind as K, StorageAccess as S, TypeInner as T,
    };
    let buffer =
        |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: BufferSize::new(size as u64) };
    match space {
        A::Uniform => return Ok(buffer(BufferBindingType::Uniform)),
        A::Storage { access } => {
            return Ok(buffer(BufferBindingType::Storage { read_only: !access.intersects(S::STORE | S::ATOMIC) }));
        }
        _ => {}
    }
    Ok(match *inner {
        T::Sampler { comparison } => BindingType::Sampler(if comparison {
            SamplerBindingType::Comparison
        } else {
            SamplerBindingType::Filtering
        }),
        T::Image { dim, arrayed, class } => {
            let view_dimension = match (dim, arrayed) {
                (D::D1, false) => V::D1,
                (D::D2, false) => V::D2,
                (D::D2, true) => V::D2Array,
                (D::Cube, false) => V::Cube,
                (D::Cube, true) => V::CubeArray,
                (D::D3, false) => V::D3,
                _ => return Err("Unsupported image dimensions".into()),
            };
            match class {
                I::Sampled { kind, multi } => BindingType::Texture {
                    sample_type: match kind {
                        K::Sint => TextureSampleType::Sint,
                        K::Uint => TextureSampleType::Uint,
                        K::Float => TextureSampleType::Float { filterable },
                        _ => return Err("Invalid texture scalar".into()),
                    },
                    view_dimension,
                    multisampled: multi,
                },
                I::Depth { multi } => {
                    BindingType::Texture { view_dimension, multisampled: multi, sample_type: TextureSampleType::Depth }
                }
                I::Storage { format, access } => BindingType::StorageTexture {
                    view_dimension,
                    format: wgpu_naga_bridge::map_storage_format_from_naga(format),
                    access: if access.contains(S::ATOMIC) {
                        StorageTextureAccess::Atomic
                    } else if access.contains(S::LOAD | S::STORE) {
                        StorageTextureAccess::ReadWrite
                    } else if access.contains(S::STORE) {
                        StorageTextureAccess::WriteOnly
                    } else {
                        StorageTextureAccess::ReadOnly
                    },
                },
                I::External => return Err("External textures are browser only".into()),
            }
        }
        T::AccelerationStructure { vertex_return } => BindingType::AccelerationStructure { vertex_return },
        _ => return Err(format!("Unsupported resource {inner:?}")),
    })
}
