//! Compiles every shader of the renderer the way a program does, for DirectX with DXC and for Vulkan as SPIR-V, and draws nothing
//! with them. The other tests read the shaders with naga, and what naga takes the compiler behind it may still refuse. A game then
//! runs on without that pass, as nothing asks for a pipeline until a scene needs it.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use horizon_gpu::naga::{self, Binding, ScalarKind, ShaderStage, TypeInner};

use crate::frame::pass_table;
use crate::pass::PassDesc;
use crate::raster::hardware::{depth_state, rig::Rig};
use crate::resources::Gpu;

/// The values that programs give the numbers in shaders which aren't yes or no.
const NUMBERS: [(&str, &[f64]); 5] = [("STEP", &[1., 2.]), ("KERNEL_LIST", &[9.0, 14.0]), ("DETAIL", &[0.0, 1.0]), ("PART", &[0.0, 1.0, 2.0]), ("SIDE", &[0.0, 1.0])];

/// One pipeline to be made.
struct Job {
    pass: &'static PassDesc,
    /// All stages of it.
    entries: Vec<(ShaderStage, &'static str)>,
    targets: Targets,
    constants: Vec<(String, f64)>,
}

/// What a fragment shader writes to.
#[derive(Clone, Default)]
struct Targets {
    formats: Vec<Option<horizon_gpu::TextureFormat>>,
    /// Both colours go to one target, and the second one says how much of what was there is left.
    two_colors: bool,
}

impl Targets {
    fn of(module: &naga::Module, entry: &naga::EntryPoint) -> Self {
        let mut targets = Self::default();
        let Some(result) = &entry.function.result else { return targets };
        let parts: Vec<(Option<&Binding>, naga::Handle<naga::Type>)> = match &module.types[result.ty].inner {
            TypeInner::Struct { members, .. } => members.iter().map(|member| (member.binding.as_ref(), member.ty)).collect(),
            _ => vec![(result.binding.as_ref(), result.ty)],
        };
        for (binding, ty) in parts {
            let Some(Binding::Location { location, blend_src, .. }) = binding else { continue };
            let (kind, count) = match module.types[ty].inner {
                TypeInner::Scalar(scalar) => (scalar.kind, 1),
                TypeInner::Vector { size, scalar } => (scalar.kind, size as u8),
                ref other => panic!("{}: {other:?} isn't a color", entry.name),
            };
            use horizon_gpu::TextureFormat::*;
            let format = match (kind, count) {
                (ScalarKind::Float, 1) => R16Float,
                (ScalarKind::Float, 2) => Rg16Float,
                (ScalarKind::Float, _) => Rgba8Unorm,
                (ScalarKind::Uint, 1) => R32Uint,
                (ScalarKind::Uint, 2) => Rg32Uint,
                (ScalarKind::Uint, _) => Rgba16Uint,
                _ => panic!("{}: no target takes {kind:?}", entry.name),
            };
            targets.two_colors |= blend_src.is_some();
            targets.formats.resize(targets.formats.len().max(*location as usize + 1), None);
            targets.formats[*location as usize] = Some(format);
        }
        targets
    }
}

/// Every pipeline of a pass, once as its shader stands there and once for each other value that a program gives one of its numbers.
fn jobs_of(pass: &'static PassDesc) -> Vec<Job> {
    let source = pass.source();
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}: {}", pass.entry, e.emit_to_string(&source)));
    let names: Vec<_> = std::iter::once(&pass.entry).chain(pass.also).copied().collect();
    let entry = |name: &str| module.entry_points.iter().find(|entry| entry.name == name).unwrap_or_else(|| panic!("no {name}"));
    let mut constants = vec![vec![]];
    for (_, number) in module.overrides.iter() {
        let name = number.name.clone().unwrap();
        // Counts and leaves out what somebody measures, and nothing else uses it.
        if ["LEAVE_OUT", "COUNTS_READS"].contains(&name.as_str()) {
            continue;
        }
        match NUMBERS.iter().find(|(other, _)| *other == name) {
            Some((_, values)) => constants.extend(values.iter().map(|value| vec![(name.clone(), *value)])),
            None => {
                let usual = source.contains(&format!("override {name}: bool = true;"));
                assert!(usual || source.contains(&format!("override {name}: bool = false;")), "which values does {name} have?");
                constants.push(vec![(name, f64::from(u8::from(!usual)))]);
            }
        }
    }
    let stages = |names: &[&'static str]| names.iter().map(|name| (entry(name).stage, *name)).collect::<Vec<_>>();
    let (fragments, before): (Vec<_>, Vec<_>) = names.iter().copied().partition(|name| entry(name).stage == ShaderStage::Fragment);
    let sets: Vec<Vec<&'static str>> = match entry(pass.entry).stage {
        ShaderStage::Compute => names.iter().map(|name| vec![*name]).collect(),
        _ if fragments.is_empty() => vec![before],
        _ => fragments.iter().map(|last| before.iter().copied().chain([*last]).collect()).collect(),
    };
    let mut jobs = vec![];
    for set in sets {
        let last = entry(set[set.len() - 1]);
        let targets = if last.stage == ShaderStage::Fragment { Targets::of(&module, last) } else { Targets::default() };
        jobs.extend(constants.iter().map(|constants| Job {
            pass,
            entries: stages(&set),
            targets: targets.clone(),
            constants: constants.clone(),
        }));
    }
    jobs
}

impl Job {
    fn name(&self) -> String {
        let stages: Vec<_> = self.entries.iter().map(|(_, name)| *name).collect();
        let constants: Vec<_> = self.constants.iter().map(|(name, value)| format!(" {name} = {value}")).collect();
        stages.join(" + ") + &constants.concat()
    }

    /// What the device has against it. `own` says whether the shader comes without counters in its loops, as most of them do.
    /// Nothing runs here, so it doesn't matter which loops are known to end.
    fn refused(&self, gpu: &Gpu, own: bool) -> Option<String> {
        let device = &gpu.device;
        let scopes = [horizon_gpu::ErrorFilter::Internal, horizon_gpu::ErrorFilter::Validation].map(|filter| device.push_error_scope(filter));
        let layouts = self.pass.bind_group_layouts(device);
        let layout = (!layouts.is_empty()).then(|| self.pass.pipeline_layout(device, &layouts));
        let module = match own {
            true => horizon_graphics::own_shader(device, self.pass.module()),
            false => device.create_shader_module(self.pass.module()),
        };
        let constants: Vec<_> = self.constants.iter().map(|(name, value)| (name.as_str(), *value)).collect();
        let options = || horizon_gpu::PipelineCompilationOptions { constants: &constants, ..Default::default() };
        let at = |stage: ShaderStage| self.entries.iter().find(|(other, _)| *other == stage).map(|(_, name)| *name);
        let blend = self.targets.two_colors.then(|| {
            let part = horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::Src1,
                dst_factor: horizon_gpu::BlendFactor::OneMinusSrc1,
                operation: horizon_gpu::BlendOperation::Add,
            };
            horizon_gpu::BlendState { color: part, alpha: part }
        });
        let target = |format| horizon_gpu::ColorTargetState { format, blend, write_mask: horizon_gpu::ColorWrites::ALL };
        let targets: Vec<_> = self.targets.formats.iter().map(|format| format.map(target)).collect();
        let fragment = at(ShaderStage::Fragment).map(|name| horizon_gpu::FragmentState {
            module: &module,
            entry_point: Some(name),
            compilation_options: options(),
            targets: &targets,
        });
        // No pipeline store, as what lies in there was compiled by somebody else.
        if let Some(name) = at(ShaderStage::Compute) {
            let _ = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: layout.as_ref(),
                module: &module,
                entry_point: Some(name),
                compilation_options: options(),
                cache: None,
            });
        } else if let Some(name) = at(ShaderStage::Vertex) {
            let _ = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: layout.as_ref(),
                vertex: horizon_gpu::VertexState {
                    module: &module, entry_point: Some(name), compilation_options: options(),
                    // All other passes fetch vertices from storage or use the vertex index.
                    buffers: if name == "vs_draw" { crate::debug_draw::VERTICES } else { &[] },
                },
                primitive: Default::default(),
                depth_stencil: Some(depth_state()),
                multisample: Default::default(),
                fragment,
                multiview_mask: None,
                cache: None,
            });
        } else {
            let task = at(ShaderStage::Task);
            let _ = device.create_mesh_pipeline(&horizon_gpu::MeshPipelineDescriptor {
                label: at(ShaderStage::Mesh),
                layout: layout.as_ref(),
                task: task.map(|name| horizon_gpu::TaskState { module: &module, entry_point: Some(name), compilation_options: options() }),
                mesh: horizon_gpu::MeshState { module: &module, entry_point: at(ShaderStage::Mesh), compilation_options: options() },
                primitive: Default::default(),
                depth_stencil: Some(depth_state()),
                multisample: Default::default(),
                fragment,
                multiview: None,
                cache: None,
            });
        }
        let [internal, validation] = scopes;
        let errors = [validation, internal].map(|scope| pollster::block_on(scope.pop()));
        errors.into_iter().flatten().next().map(|error| error.to_string())
    }
}

/// The entry points of all files with shaders in this folder and those below it, but for the shaders of tests, which no program has.
fn entries_below(folder: &std::path::Path, found: &mut BTreeSet<String>) {
    for file in std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()) {
        if file.is_dir() {
            if !file.ends_with("tests") {
                entries_below(&file, found);
            }
        } else if file.ends_with("hardware_counts.wgsl") {
            // Draws a list again to count its pixels when somebody asks for that, with pipelines of its own.
        } else if file.extension().is_some_and(|kind| kind == "wgsl") {
            let text = std::fs::read_to_string(&file).unwrap();
            let mut wanted = false;
            for line in text.lines().map(str::trim_start).filter(|line| !line.starts_with("//")) {
                wanted |= ["@compute", "@vertex", "@fragment", "@task", "@mesh"].iter().any(|stage| line.starts_with(stage));
                if let Some((_, name)) = line.split_once("fn ").filter(|_| wanted) {
                    found.insert(name.split('(').next().unwrap().to_string());
                    wanted = false;
                }
            }
        }
    }
}

fn every_pass() -> Vec<&'static PassDesc> {
    pass_table().into_iter()
        .chain(crate::renderer::OWN_PASSES)
        .chain(crate::post::NATIVE_PASSES.iter().copied())
        .chain(crate::rays::NATIVE_PASSES.iter().copied())
        .chain(crate::probe::NATIVE_PASSES.iter().copied())
        .chain([&crate::light::RAY_LAMPS])
        .collect()
}

/// A pass that isn't in the table would be left out by every test that goes through it.
#[test]
fn every_entry_point_belongs_to_a_pass() {
    let mut there = BTreeSet::new();
    entries_below(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut there);
    assert!(there.len() > 150, "{}", there.len());
    for pass in every_pass() {
        for name in std::iter::once(&pass.entry).chain(pass.also) {
            there.remove(*name);
        }
    }
    assert!(there.is_empty(), "no pass has {there:?}");
}

/// Metal's compiler refuses a constant that is a struct with a `vec3` in it, as that needs a constructor there.
#[test]
fn no_constant_is_a_struct() {
    for pass in every_pass() {
        let module = naga::front::wgsl::parse_str(&pass.source()).unwrap();
        for (_, constant) in module.constants.iter() {
            let is_struct = matches!(module.types[constant.ty].inner, TypeInner::Struct { .. });
            assert!(!is_struct, "{}: {:?} is a struct, a function can return it", pass.entry, constant.name);
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn every_shader_compiles_on_the_device() {
    Rig::portable(module_path!(), "every_shader_compiles_on_the_device", |rig| {
        let begun = std::time::Instant::now();
        let mut seen = BTreeSet::new();
        let jobs: Vec<Job> = every_pass().into_iter()
            .filter(|pass| rig.gpu.caps.ray_queries || !pass.shader.contains(&"enable wgpu_ray_query;\n"))
            .flat_map(jobs_of)
            .filter(|job| rig.gpu.caps.mesh_shaders || !job.entries.iter().any(|e| e.0 == ShaderStage::Mesh))
            .filter(|job| seen.insert((job.name(), job.pass.source()))).collect();
        let (next, refused) = (AtomicUsize::new(0), Mutex::new(vec![]));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Relaxed)) {
                        for own in [true, false] {
                            if let Some(error) = job.refused(&rig.gpu, own) {
                                refused.lock().unwrap().push(format!("{} (own {own}): {error}", job.name()));
                            }
                        }
                    }
                });
            }
        });
        let refused = refused.into_inner().unwrap();
        println!("{}: {} pipelines in {:.1} s, {} refused", rig.name, jobs.len() * 2, begun.elapsed().as_secs_f32(), refused.len());
        assert!(refused.is_empty(), "{}", refused.join("\n"));
    });
}
