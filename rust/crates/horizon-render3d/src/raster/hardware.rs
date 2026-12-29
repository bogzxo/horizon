//! Draws the opaque and the masked bin, through [`mesh`](super::mesh) or [`vertex`](super::vertex)
//! as `FrameContext::hardware` says. Both read the same lists and give the same pixels, and a view can
//! change from one to the other in any frame.

use std::mem::offset_of;

use horizon_graphics::own_shader;
use horizon_nanite::gpu::{BIN_MASKED, BIN_OPAQUE, GpuFrameArgs, GpuRasterParams};
use wgpu::{BindGroupLayoutEntry, ShaderStages};

use super::{mesh, vertex};
use crate::HardwareRaster;
use crate::at_once::array_at_once;
use crate::capture::{both_sides, view_slots};
use crate::frame::{FrameContext, Occlusion};
use crate::late::Late;
use crate::material::textures::map_bindings;
use crate::pass::{PassDesc, storage};
use crate::resources::{DEPTH_FORMAT, Gpu, SceneResources, ViewResources, uniform_buffer};

/// Those of the two paths are in their own files.
pub const PASSES: &[PassDesc] = &[];

const BINS: [u32; 2] = [BIN_OPAQUE, BIN_MASKED];

/// Groups 2 and 3 of the masked bin, for the alpha test: materials and their maps, as `resolve.wgsl` declares them.
pub const MASKED_MATERIALS: &[BindGroupLayoutEntry] = &[storage(0, ShaderStages::FRAGMENT), storage(1, ShaderStages::FRAGMENT)];
pub const MASKED_MAPS: &[BindGroupLayoutEntry] = &map_bindings(ShaderStages::FRAGMENT);

/// Where the arguments of a draw are in `SceneResources::frame_args`.
pub const fn draw_offset(pass: Occlusion, bin: u32) -> u64 {
    offset_of!(GpuFrameArgs, draws) as u64 + (pass as u64 * 2 + bin as u64) * size_of::<[u32; 4]>() as u64
}

/// The nearer surface wins, and of two equally near ones the first in the list.
pub fn depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// The masked bin draws both sides, and its shaders throw away the backs of materials that aren't two-sided. The
/// shaders of both bins turn the triangles of mirrored instances round.
fn primitive_state(bin: u32) -> wgpu::PrimitiveState {
    let cull_mode = (bin == BIN_OPAQUE).then_some(wgpu::Face::Back);
    wgpu::PrimitiveState { cull_mode, ..Default::default() }
}

type MakePipeline =
    fn(&Gpu, &PassDesc, &wgpu::PipelineLayout, &wgpu::ShaderModule, wgpu::PrimitiveState) -> wgpu::RenderPipeline;

/// One of the two ways to draw, with its layouts, because the stages that read a buffer differ.
struct Path {
    /// Of the masked bin. The opaque bin has the first two of them.
    layouts: Vec<wgpu::BindGroupLayout>,
    /// By bin.
    pipelines: [wgpu::RenderPipeline; 2],
    /// Geometry and materials, with the generation of the scene they were made for.
    scene: Option<(u64, [wgpu::BindGroup; 2])>,
    /// Four words per visible cluster only for the two-pass masked mesh trial.
    later: Option<wgpu::Buffer>,
    /// With the generation of the maps.
    maps: Option<(u64, wgpu::BindGroup)>,
    /// By view, with the generation of the view.
    views: Vec<Option<(u64, wgpu::BindGroup)>>,
}

impl Path {
    fn new(gpu: &Gpu, hardware: HardwareRaster) -> Self {
        let source = |passes: &[PassDesc]| passes[0].source();
        match hardware {
            HardwareRaster::MeshShaders => Self::with(gpu, mesh::PASSES, source(mesh::PASSES), primitive_state, mesh::pipeline),
            HardwareRaster::VertexPulling => {
                Self::with(gpu, vertex::PASSES, source(vertex::PASSES), primitive_state, vertex::pipeline)
            }
        }
    }

    /// Draws the backs of all surfaces too.
    fn both_sides(gpu: &Gpu) -> Self {
        let source = both_sides(&vertex::PASSES[0].source());
        Self::with(gpu, vertex::PASSES, source, |_| Default::default(), vertex::pipeline)
    }

    /// `passes` is by bin, and `source` holds the shaders of both.
    fn with(
        gpu: &Gpu,
        passes: &[PassDesc],
        source: String,
        state: fn(u32) -> wgpu::PrimitiveState,
        pipeline: MakePipeline,
    ) -> Self {
        let layouts = passes[BIN_MASKED as usize].bind_group_layouts(&gpu.device);
        let source = wgpu::ShaderSource::Wgsl(source.into());
        let module = own_shader(&gpu.device, wgpu::ShaderModuleDescriptor { label: Some(passes[0].entry), source });
        let pipelines = array_at_once(|at| {
            let bin = BINS[at];
            let desc = &passes[bin as usize];
            let layout = desc.pipeline_layout(&gpu.device, &layouts[..desc.groups.len()]);
            pipeline(gpu, desc, &layout, &module, state(bin))
        });
        let later = (passes[0].kind == crate::pass::PassKind::IndirectMeshTasks).then(|| {
            let slots = if crate::trial::LEAF_RETRY.on() { horizon_nanite::gpu::VISIBLE_CAP } else { 1 };
            crate::resources::storage_buffer(gpu, "deferred masked triangles", u64::from(slots) * 16)
        });
        Self { layouts, pipelines, later, scene: None, maps: None, views: vec![] }
    }

    /// Makes the bind groups again whose buffers were replaced, and lets go of those of closed views.
    fn update(
        &mut self,
        gpu: &Gpu,
        params: &wgpu::Buffer,
        scene: &SceneResources,
        targets: &ViewResources,
        view_index: usize,
        view_count: usize,
    ) {
        if self.scene.as_ref().is_none_or(|(made_for, _)| *made_for != scene.generation()) {
            let group = |label, layout: usize, buffers: &[&wgpu::Buffer]| {
                let entries = (0..).zip(buffers).map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() });
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.layouts[layout],
                    entries: &entries.collect::<Vec<_>>(),
                })
            };
            let geometry = [
                &scene.instances,
                &scene.headers,
                &scene.page_table,
                &scene.geometry_heap,
                &scene.visible_clusters,
                &scene.raster_list,
                &scene.counters,
            ];
            let materials = [&scene.materials, &scene.instance_materials];
            let groups = [group("visibility geometry", 1, &geometry), group("visibility materials", 2, &materials)];
            self.scene = Some((scene.generation(), groups));
        }
        let maps = &scene.material_maps;
        if self.maps.as_ref().is_none_or(|(made_for, _)| *made_for != maps.generation()) {
            self.maps = Some((maps.generation(), maps.bind_group(gpu, &self.layouts[3])));
        }

        self.views.resize_with(view_count.max(view_index + 1), || None);
        let view = &mut self.views[view_index];
        if view.as_ref().is_none_or(|(made_for, _)| *made_for != targets.generation()) {
            let one = wgpu::BufferBinding {
                buffer: params,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<GpuRasterParams>() as u64),
            };
            let mut entries = vec![
                wgpu::BindGroupEntry { binding: 0, resource: targets.uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Buffer(one) },
            ];
            if let Some(later) = &self.later {
                entries.push(wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&targets.hzb.view) });
                entries.push(wgpu::BindGroupEntry { binding: 3, resource: later.as_entire_binding() });
            }
            let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("visibility view"),
                layout: &self.layouts[0],
                entries: &entries,
            });
            *view = Some((targets.generation(), group));
        }
    }
}

pub struct Hardware {
    /// A [`GpuRasterParams`] for each pass and bin, `stride` bytes apart.
    params: wgpu::Buffer,
    stride: u32,
    /// Made when a view first asks for them.
    mesh: Option<Path>,
    vertex: Option<Path>,
    /// For the faces of a cube.
    both_sides: Late<Path>,
}

impl Hardware {
    pub fn new(gpu: &Gpu) -> Self {
        let size = size_of::<GpuRasterParams>();
        let stride = size.next_multiple_of(gpu.device.limits().min_uniform_buffer_offset_alignment as usize);
        let mut bytes = vec![0; stride * 6];
        for (slot, bytes) in bytes.chunks_exact_mut(stride).enumerate() {
            let slot = slot as u32;
            let params = match slot {
                4 | 5 => GpuRasterParams { bin: BIN_MASKED, second_pass: 0, phase: slot - 3, pad: 0 },
                _ => GpuRasterParams { bin: slot % 2, second_pass: slot / 2, phase: 0, pad: 0 },
            };
            bytes[..size].copy_from_slice(bytemuck::bytes_of(&params));
        }
        let params = uniform_buffer(gpu, "raster parameters", bytes.len() as u64);
        gpu.queue.write_buffer(&params, 0, &bytes);
        Self { params, stride: stride as u32, mesh: None, vertex: None, both_sides: Late::default() }
    }

    /// The path of a camera's view, ahead of its first frame.
    pub fn make(&mut self, gpu: &Gpu, hardware: HardwareRaster) {
        let path = match hardware {
            HardwareRaster::MeshShaders => &mut self.mesh,
            HardwareRaster::VertexPulling => &mut self.vertex,
        };
        path.get_or_insert_with(|| Path::new(gpu, hardware));
    }

    /// The path of the faces of a cube, ahead of the first of them if the scene begins with some.
    pub fn make_captures(&mut self, gpu: &Gpu, needed: bool) {
        self.both_sides.prepare(needed, || Path::both_sides(gpu));
    }

    /// Whether the faces of a cube can be drawn. If not, what they need is made beside the picture.
    pub fn draws_faces(&mut self, gpu: &Gpu) -> bool {
        self.both_sides.get(gpu, Path::both_sides).is_some()
    }

    pub fn is_making(&self) -> bool {
        self.both_sides.is_making()
    }

    /// The first pass clears the visibility buffer to 0 and the depth to 0.0.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, pass: Occlusion) {
        // A path that nothing is drawn with now, as that of the faces most of the time, would keep replaced buffers in memory.
        for path in [self.mesh.as_mut(), self.vertex.as_mut(), self.both_sides.made_mut()].into_iter().flatten() {
            path.scene.take_if(|(made_for, _)| *made_for != ctx.scene.generation());
        }
        let own = || Path::new(ctx.gpu, ctx.hardware);
        let path = match ctx.hardware {
            _ if ctx.targets.capture => match self.both_sides.get(ctx.gpu, Path::both_sides) {
                Some(path) => path,
                None => return,
            },
            HardwareRaster::MeshShaders => self.mesh.get_or_insert_with(own),
            HardwareRaster::VertexPulling => self.vertex.get_or_insert_with(own),
        };
        path.update(ctx.gpu, &self.params, ctx.scene, ctx.targets, ctx.view_index, view_slots(ctx));
        let (Some((_, [geometry, materials])), Some((_, maps)), Some((_, view))) =
            (&path.scene, &path.maps, &path.views[ctx.view_index])
        else {
            return;
        };

        let first = pass == Occlusion::First;
        let retry = crate::trial::LEAF_RETRY.on() && path.later.as_ref().is_some_and(|m| m.size() > 16)
            && ctx.view.settings.occlusion_culling
            && ctx.view.settings.vegetation.is_some() && !ctx.targets.capture && !ctx.view.freeze_culling;
        let draw = |ctx: &mut FrameContext<'_>, half: bool| {
            let mut render = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("visibility"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &ctx.targets.visibility.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if first { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &ctx.targets.depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: if first { wgpu::LoadOp::Clear(0.0) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if half {
                let [width, height] = ctx.targets.size.map(|side| (side / 2).max(1) as f32);
                render.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
            }
            render.set_bind_group(1, geometry, &[]);
            for bin in BINS {
                render.set_pipeline(&path.pipelines[bin as usize]);
                if bin == BIN_MASKED {
                    render.set_bind_group(2, materials, &[]);
                    render.set_bind_group(3, maps, &[]);
                }
                let slot = if retry && first && bin == BIN_MASKED { 4 } else { pass as u32 * 2 + bin };
                render.set_bind_group(0, view, &[slot * self.stride]);
                let at = draw_offset(pass, bin);
                match ctx.hardware {
                    HardwareRaster::MeshShaders => render.draw_mesh_tasks_indirect(&ctx.scene.frame_args, at),
                    HardwareRaster::VertexPulling => render.draw_indirect(&ctx.scene.frame_args, at),
                }
            }
            if retry && !first {
                // The masked pipeline is still bound. Revisit the original
                // list and only the triangles it set aside, with current depth.
                render.set_bind_group(0, view, &[5 * self.stride]);
                render.draw_mesh_tasks_indirect(&ctx.scene.frame_args, draw_offset(Occlusion::First, BIN_MASKED));
            }
        };
        // Replay exactly the same indirect lists, including their order and wind.
        // Each first pass clears both attachments, so only the real draw reaches
        // depth reduction. Warm the lists before comparing the two viewports.
        let replay = first && ctx.targets.parts.is_some() && !ctx.targets.capture
            && ctx.view.settings.vegetation.is_some() && crate::trial::LEAF_REPLAY.on();
        if replay {
            draw(ctx, false);
            ctx.part("hardware raster 1: warm");
            draw(ctx, true);
            ctx.part("hardware raster 1: half");
        }
        draw(ctx, false);
        if replay { ctx.part("hardware raster 1: full"); }
    }
}

/// What the raster tests share: scenes whose lists the CPU fills in the layout of `gpu.rs`,
/// and a rig that draws them with either path and reads the image back.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod rig {
    use bytemuck::Zeroable;
    use glam::{Quat, Vec2, Vec3};
    use horizon_graphics::GraphicsDevice;
    use horizon_nanite::gpu::*;
    use horizon_nanite::payload::{ClusterReader, PayloadTriangle, PayloadVertex, vertex_layout, write_cluster};

    use super::*;
    use crate::material::Material;
    use crate::resources::Capacity;
    use crate::view::{ViewInputs, gpu_view, instance_rows};
    use crate::{Caps3D, RenderWorld3D, SoftwareRaster, View3D};

    pub const PATHS: [HardwareRaster; 2] = [HardwareRaster::VertexPulling, HardwareRaster::MeshShaders];

    /// Numbers that are the same on every run.
    pub struct Random(pub u64);

    impl Random {
        /// From 0 up to 1.
        pub fn unit(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f32 / (1u32 << 24) as f32
        }
        pub fn between(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * self.unit()
        }
        pub fn below(&mut self, end: usize) -> usize {
            (self.unit() * end as f32) as usize
        }
        pub fn point(&mut self, half: Vec3) -> Vec3 {
            Vec3::new(self.between(-half.x, half.x), self.between(-half.y, half.y), self.between(-half.z, half.z))
        }
        pub fn rotation(&mut self) -> Quat {
            let q = [(); 4].map(|_| self.between(-1.0, 1.0));
            Quat::from_array(q).normalize()
        }
    }

    /// One cluster's worth of triangles, counter-clockwise seen from outside. What is left empty is +Z, 0 and
    /// slot 0.
    #[derive(Default)]
    pub struct Shape {
        pub vertices: Vec<Vec3>,
        pub triangles: Vec<[u8; 3]>,
        pub normals: Vec<Vec3>,
        pub uvs: Vec<Vec2>,
        pub colors: Vec<[u8; 4]>,
        /// Material slots, by triangle.
        pub slots: Vec<u8>,
    }

    impl Shape {
        /// A square of 2 m that faces +Z.
        pub fn square() -> Self {
            let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
            Self {
                vertices: corners.map(|(x, y)| Vec3::new(x, y, 0.0)).into(),
                triangles: vec![[0, 1, 2], [0, 2, 3]],
                ..Self::default()
            }
        }

        /// 49 squares in 98 triangles, bent towards +Z. Open, so its back is seen too.
        pub fn sheet() -> Self {
            let at = |i: u8| f32::from(i) / 3.5 - 1.0;
            let vertices = (0..64).map(|i| {
                let (x, y) = (at(i % 8), at(i / 8));
                Vec3::new(x, y, 0.35 * (1.0 - x * x - y * y))
            });
            let squares = (0..49).map(|i| i / 7 * 8 + i % 7);
            Self {
                vertices: vertices.collect(),
                triangles: squares.flat_map(|i| [[i, i + 1, i + 9], [i, i + 9, i + 8]]).collect(),
                ..Self::default()
            }
        }

        /// A closed ball of 80 triangles.
        pub fn ball() -> Self {
            let t = (1.0 + 5f32.sqrt()) * 0.5;
            let mut vertices = vec![];
            for (a, b) in [(-1.0, t), (1.0, t), (-1.0, -t), (1.0, -t)] {
                vertices.push(Vec3::new(a, b, 0.0).normalize());
            }
            for (a, b) in [(-1.0, t), (1.0, t), (-1.0, -t), (1.0, -t)] {
                vertices.push(Vec3::new(0.0, a, b).normalize());
            }
            for (a, b) in [(t, -1.0), (t, 1.0), (-t, -1.0), (-t, 1.0)] {
                vertices.push(Vec3::new(a, 0.0, b).normalize());
            }
            let coarse: [[u8; 3]; 20] = [
                [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4],
                [11, 10, 2], [10, 7, 6], [7, 1, 8], [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8],
                [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
            ];
            let mut middle = |a: u8, b: u8| {
                let point = (vertices[a as usize] + vertices[b as usize]).normalize();
                let known = vertices.iter().position(|v| v.distance(point) < 1e-4);
                known.unwrap_or_else(|| {
                    vertices.push(point);
                    vertices.len() - 1
                }) as u8
            };
            let triangles = coarse.into_iter().flat_map(|[a, b, c]| {
                let (ab, bc, ca) = (middle(a, b), middle(b, c), middle(c, a));
                [[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]
            });
            let triangles = triangles.collect();
            Self { vertices, triangles, ..Self::default() }
        }

        /// The largest cluster there is: 64 vertices and 124 triangles, a ring with one square left open.
        pub fn ring() -> Self {
            let turn = |i: u8| f32::from(i) * std::f32::consts::TAU / 8.0;
            let vertices = (0..64).map(|i| {
                let ((s, c), (t, u)) = (turn(i / 8).sin_cos(), turn(i % 8).sin_cos());
                Vec3::new((1.0 + 0.4 * u) * c, (1.0 + 0.4 * u) * s, 0.4 * t)
            });
            let squares = (0..62).map(|i| {
                let (a, b) = (i / 8, i % 8);
                let (next_a, next_b) = ((a + 1) % 8 * 8, (b + 1) % 8);
                [a * 8 + b, next_a + b, next_a + next_b, a * 8 + next_b]
            });
            Self {
                vertices: vertices.collect(),
                triangles: squares.flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]]).collect(),
                ..Self::default()
            }
        }

        /// 32 needles, 2 m long and 2 mm wide at one end. Thinner than a pixel nearly always.
        pub fn slivers() -> Self {
            let rows = (0..16u8).flat_map(|i| {
                let y = f32::from(i) / 8.0 - 1.0;
                [(-1.0, y), (1.0, y), (1.0, y + 0.002), (-1.0, y + 0.002)]
            });
            Self {
                vertices: rows.map(|(x, y)| Vec3::new(x, y, 0.0)).collect(),
                triangles: (0..16).flat_map(|i| [[0, 1, 2], [0, 2, 3]].map(|t| t.map(|v| i * 4 + v))).collect(),
                ..Self::default()
            }
        }

        /// The clusters of [`Scene::crowd`], by number.
        pub fn all() -> [Self; 5] {
            [Self::square(), Self::sheet(), Self::ball(), Self::ring(), Self::slivers()]
        }
    }

    /// Everything the raster reads.
    #[derive(Default)]
    pub struct Scene {
        pub instances: Vec<GpuInstance>,
        pub headers: Vec<GpuClusterHeader>,
        pub visible: Vec<GpuVisibleCluster>,
        /// By bin.
        pub lists: [Vec<u32>; 2],
        /// How many of each list belong to the first pass. The rest belong to the second.
        pub first: [u32; 2],
        /// One that is two-sided, unless a test says otherwise.
        pub materials: Vec<GpuMaterial>,
        pub instance_materials: Vec<u32>,
        pages: Vec<Vec<u32>>,
    }

    impl Scene {
        /// Every shape in a page of its own, and every second one with vertex colours.
        pub fn new(shapes: &[Shape]) -> Self {
            const STEP: f32 = 1.0 / 16_384.0;
            const ORIGIN: f32 = -60.0;
            let two_sided = GpuMaterial { flags: MATERIAL_TWO_SIDED, ..Zeroable::zeroed() };
            let mut scene = Self { materials: vec![two_sided], instance_materials: vec![0; 32], ..Self::default() };
            for (number, shape) in shapes.iter().enumerate() {
                let vertices: Vec<_> = (shape.vertices.iter().enumerate())
                    .map(|(i, v)| PayloadVertex {
                        grid: ((*v - ORIGIN) / STEP).round().to_array().map(|v| v as u32),
                        normal: shape.normals.get(i).copied().unwrap_or(Vec3::Z),
                        uv: shape.uvs.get(i).copied().unwrap_or_default(),
                        color: shape.colors.get(i).copied().unwrap_or([255; 4]),
                    })
                    .collect();
                let triangles: Vec<_> = (shape.triangles.iter().enumerate())
                    .map(|(i, t)| PayloadTriangle { vertices: *t, material_slot: shape.slots.get(i).copied().unwrap_or(0) })
                    .collect();
                let colors = number % 2 == 1 || !shape.colors.is_empty();
                // Something in front of the cluster, so that `data_offset` counts.
                let mut words = vec![0xdead_beef; number * 3];
                write_cluster([ORIGIN; 3], STEP, &vertices, &triangles, vertex_layout(colors, false), &[], &mut words);
                scene.pages.push(words);
                scene.headers.push(GpuClusterHeader {
                    counts: [vertices.len() as u8, triangles.len() as u8, 0, 0],
                    page: number as u32,
                    data_offset: number as u32 * 3,
                    layout_bits: vertex_layout(colors, false),
                    ..Zeroable::zeroed()
                });
            }
            scene
        }

        /// The clusters and pages of a cooked mesh, none of them shown yet.
        pub fn of(mesh: &horizon_nanite::NaniteMesh) -> Self {
            Self {
                headers: mesh.clusters.clone(),
                pages: (0..mesh.pages.len()).map(|page| mesh.page_words(page as u32).to_vec()).collect(),
                ..Self::new(&[])
            }
        }

        /// Gives every cluster weights for the wind and lets every instance sway.
        pub fn sway(&mut self, power: u32) {
            for header in &mut self.headers {
                let page = &mut self.pages[header.page as usize];
                let made = crate::wind::tests::with_weights(&page[header.data_offset as usize..], header, power);
                page.truncate(header.data_offset as usize);
                page.extend(made);
            }
            for (i, instance) in (0u32..).zip(&mut self.instances) {
                instance.flags |= crate::wind::tests::swaying(i * 5, i * 3);
            }
        }

        /// Virtual pages lie in the heap in reverse order.
        fn slot(&self, page: usize) -> u32 {
            (self.pages.len() - 1 - page) as u32
        }

        pub fn cluster(&self, number: u32) -> ClusterReader<'_> {
            let header = &self.headers[number as usize];
            ClusterReader::new(&self.pages[header.page as usize][header.data_offset as usize..], header).unwrap()
        }

        /// Draws the clusters of another scene in place of its own.
        pub fn take_clusters(&mut self, other: Self) {
            assert_eq!(self.headers.len(), other.headers.len());
            (self.headers, self.pages) = (other.headers, other.pages);
        }

        pub fn place(&mut self, position: Vec3, rotation: Quat, scale: Vec3) -> u32 {
            let (world, max_scale) = instance_rows(position, rotation, scale);
            let mirrored = if scale.element_product() < 0.0 { INSTANCE_MIRRORED } else { 0 };
            self.instances.push(GpuInstance {
                world,
                prev_world: world,
                flags: INSTANCE_VISIBLE | mirrored,
                max_scale,
                pose: 0,
                ..Zeroable::zeroed()
            });
            self.instances.len() as u32 - 1
        }

        /// Puts a cluster at the end of a bin's list and gives its number in the visibility buffer.
        pub fn show(&mut self, bin: u32, instance: u32, cluster: u32) -> u32 {
            self.visible.push(GpuVisibleCluster { instance, cluster });
            let visible = self.visible.len() as u32;
            self.lists[bin as usize].push(visible - 1);
            visible
        }

        pub fn add(&mut self, bin: u32, cluster: u32, position: Vec3, rotation: Quat, scale: Vec3) -> u32 {
            let instance = self.place(position, rotation, scale);
            self.show(bin, instance, cluster)
        }

        /// The cases that make holes or flicker, all in one place and around a camera at the origin: a floor of
        /// 120 m that passes under the camera, clusters that cross the near plane, needles, and scales that
        /// differ by axis and mirror every way there is. A third is in the masked bin.
        pub fn crowd(count: usize, size: std::ops::Range<f32>, random: &mut Random) -> Self {
            let mut scene = Self::new(&Shape::all());
            let flat = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            scene.add(BIN_OPAQUE, 0, Vec3::new(0.0, -1.0, 0.0), flat, Vec3::splat(59.0));
            for i in 0..count {
                let near = i % 8 == 0;
                let position = random.point(if near { Vec3::splat(0.6) } else { Vec3::new(12.0, 5.0, 12.0) });
                let scale = [(); 3].map(|_| {
                    let size = random.between(size.start, size.end);
                    if random.unit() < 0.3 { -size } else { size }
                });
                let bin = if i % 3 == 0 { BIN_MASKED } else { BIN_OPAQUE };
                scene.add(bin, 1 + i as u32 % 4, position, random.rotation(), Vec3::from(scale));
            }
            scene
        }

        /// Mixes each list, and splits it between the passes at `share`.
        pub fn split(&mut self, share: f32, random: &mut Random) {
            for bin in 0..2 {
                let list = &mut self.lists[bin];
                for i in (1..list.len()).rev() {
                    list.swap(i, random.below(i + 1));
                }
                self.first[bin] = (list.len() as f32 * share) as u32;
            }
        }

        /// Moves everything into one bin.
        pub fn gather(&mut self, bin: u32) {
            let all: Vec<_> = self.lists.iter_mut().flat_map(std::mem::take).collect();
            self.first = [0; 2];
            self.first[bin as usize] = all.len() as u32;
            self.lists[bin as usize] = all;
        }

        /// As culling leaves them after the second pass.
        pub fn counters(&self) -> [u32; COUNTER_WORDS as usize] {
            let mut counters = [0; COUNTER_WORDS as usize];
            counters[C_VISIBLE as usize] = self.visible.len() as u32;
            for bin in 0..2 {
                counters[C_RASTER as usize + bin] = self.lists[bin].len() as u32;
                counters[C_RASTER_P1 as usize + bin] = self.first[bin];
            }
            counters
        }

        /// What `cs_make_args` writes for both passes (plan section 5.2).
        pub fn frame_args(&self, hardware: HardwareRaster) -> GpuFrameArgs {
            let mut args = GpuFrameArgs::zeroed();
            for bin in 0..2 {
                let first = self.first[bin];
                let counts = [first, self.lists[bin].len() as u32 - first];
                for (pass, count) in counts.into_iter().enumerate() {
                    args.draws[pass * 2 + bin] = match hardware {
                        HardwareRaster::MeshShaders => [count.div_ceil(32), 1, 1, 0],
                        HardwareRaster::VertexPulling => [MAX_TRIANGLES * 3, count, 0, 0],
                    };
                }
            }
            args
        }
    }

    /// What a view shows, down to the bits.
    pub struct Image {
        pub size: [u32; 2],
        /// `(visible cluster + 1, triangle)`.
        pub ids: Vec<[u32; 2]>,
        pub depth: Vec<f32>,
    }

    impl Image {
        pub fn covered(&self) -> usize {
            self.ids.iter().filter(|id| id[0] != 0).count()
        }
        /// Pixels whose id or whose depth bits differ.
        pub fn difference(&self, other: &Self) -> usize {
            assert_eq!(self.size, other.size);
            let ids = self.ids.iter().zip(&other.ids);
            let depth = self.depth.iter().zip(&other.depth);
            ids.zip(depth).filter(|((a, b), (c, d))| a != b || c.to_bits() != d.to_bits()).count()
        }
    }

    /// With a jitter of a part of a pixel, as TAA gives it.
    pub fn uniform_of(view: &View3D) -> GpuView {
        let size = view.extent;
        let jitter = Vec2::new(0.37, -0.21) * 2.0 / Vec2::new(size[0] as f32, size[1] as f32);
        gpu_view(view, &ViewInputs { size, jitter, ..Default::default() })
    }

    /// A scene on the GPU.
    pub struct Loaded {
        pub resources: SceneResources,
        counters: [u32; COUNTER_WORDS as usize],
        args: [GpuFrameArgs; 2],
    }

    impl Loaded {
        /// By path, in place of those the lists ask for.
        pub fn set_args(&mut self, args: [GpuFrameArgs; 2]) {
            self.args = args;
        }
    }

    /// Metal gives every mark of a pass without work the same time, and a test must not pass on that.
    pub fn assert_measured(ticks: &[u64]) {
        assert!(
            !cfg!(target_os = "macos") || ticks.iter().any(|tick| *tick != ticks[0]),
            "NOT POSSIBLE ON METAL: the timestamps of empty passes measure nothing"
        );
    }

    pub struct Rig {
        pub name: &'static str,
        pub device: GraphicsDevice,
        pub gpu: Gpu,
        pub hardware: Hardware,
        /// Made by the first test that shades.
        pub material: Option<Material>,
        /// Of the world of each frame.
        pub weather: Option<crate::Weather3D>,
        generations: u64,
        pub targets: Option<ViewResources>,
    }

    impl Rig {
        /// Runs a test on Vulkan, and on Windows on DX12 with DXC too, each in a process of its own. On macOS
        /// it runs on Metal alone.
        ///
        /// Beside a Vulkan device in the same process, NVIDIA's DX12 driver (621.14) refuses mesh pipelines that
        /// it takes otherwise. A program has only one of the two, but tests would share a process.
        pub fn each(module: &str, test: &str, run: impl FnOnce(Self)) {
            const BACKEND: &str = "HORIZON_RASTER_TEST_BACKEND";
            static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
            assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
            if std::env::var(BACKEND).as_deref() == Ok("DX12") {
                crate::trial::begins_on(wgpu::Backend::Dx12);
            }
            // Whoever looks for a cause runs a test with switches of trial.rs.
            crate::trial::look();
            match std::env::var(BACKEND).as_deref() {
                Ok("DX12") => return run(Self::new("DX12", GraphicsDevice::instance_3d(), wgpu::Backend::Dx12)),
                Ok("Metal") => {
                    let metal = GraphicsDevice::instance_3d_on(wgpu::Backends::METAL);
                    return run(Self::new("Metal", metal, wgpu::Backend::Metal));
                }
                Ok(_) => {
                    let vulkan = GraphicsDevice::instance_3d_on(wgpu::Backends::VULKAN);
                    return run(Self::new("Vulkan", vulkan, wgpu::Backend::Vulkan));
                }
                Err(_) => {}
            }
            let _turn = ONE_AT_A_TIME.lock();
            let path = format!("{}::{test}", module.split_once("::").unwrap().1);
            let mut failed = vec![];
            let backends: &[&str] = if cfg!(windows) {
                &["DX12", "Vulkan"]
            } else if cfg!(target_os = "macos") {
                &["Metal"]
            } else {
                &["Vulkan"]
            };
            for backend in backends {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([&path, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
                    .env(BACKEND, backend)
                    // Off otherwise, and these tests are about it.
                    .env("HORIZON_METAL_MESH", "1")
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&output.stdout);
                println!("{text}{}", String::from_utf8_lossy(&output.stderr));
                if !output.status.success() || !text.contains("1 passed") {
                    failed.push(backend);
                }
            }
            assert!(failed.is_empty(), "{test} failed on {failed:?}");
        }

        fn new(name: &'static str, instance: wgpu::Instance, backend: wgpu::Backend) -> Self {
            let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&instance, None)).unwrap();
            assert_eq!(device.adapter.get_info().backend, backend);
            assert!(caps.mesh_shaders, "{name} has no mesh shaders, on DX12 for want of dxcompiler.dll: {caps:?}");
            Self::on(name, device, caps)
        }

        pub fn on(name: &'static str, device: GraphicsDevice, caps: Caps3D) -> Self {
            let gpu = Gpu { device: device.device.clone(), queue: device.queue.clone(), caps, inputs: Default::default() };
            Self { name, hardware: Hardware::new(&gpu), material: None, weather: None, device, gpu, generations: 0, targets: None }
        }

        pub fn load(&mut self, scene: &Scene) -> Loaded {
            let capacity = Capacity {
                instances: scene.instances.len().max(1) as u32,
                meshes: 1,
                headers: scene.headers.len().max(1) as u32,
                bvh_nodes: 1,
                heap_pages: scene.pages.len().max(1) as u32,
                virtual_pages: scene.pages.len().max(1) as u32,
                instance_materials: scene.instance_materials.len().max(1) as u32,
                materials: scene.materials.len().max(1) as u32,
            };
            let mut resources = SceneResources::new(&self.gpu, capacity);
            // Bind groups are kept by generation, and this rig draws many scenes.
            self.generations += 1;
            for _ in 0..self.generations {
                resources.changed();
            }
            let write = |buffer: &wgpu::Buffer, at: u64, bytes: &[u8]| self.gpu.queue.write_buffer(buffer, at, bytes);
            write(&resources.instances, 0, bytemuck::cast_slice(&scene.instances));
            write(&resources.headers, 0, bytemuck::cast_slice(&scene.headers));
            write(&resources.visible_clusters, 0, bytemuck::cast_slice(&scene.visible));
            write(&resources.materials, 0, bytemuck::cast_slice(&scene.materials));
            write(&resources.instance_materials, 0, bytemuck::cast_slice(&scene.instance_materials));
            for (page, words) in scene.pages.iter().enumerate() {
                let slot = scene.slot(page);
                write(&resources.page_table, page as u64 * 4, bytemuck::bytes_of(&(slot * PAGE_WORDS)));
                write(&resources.geometry_heap, u64::from(slot) * PAGE_BYTES as u64, bytemuck::cast_slice(words));
            }
            for (bin, list) in scene.lists.iter().enumerate() {
                assert!(list.len() <= VISIBLE_CAP as usize);
                write(&resources.raster_list, bin as u64 * u64::from(VISIBLE_CAP) * 4, bytemuck::cast_slice(list));
            }
            Loaded { resources, counters: scene.counters(), args: PATHS.map(|path| scene.frame_args(path)) }
        }

        /// Draws with a changed mesh shader from now on. `None` brings the real one back.
        pub fn change_mesh_shader(&mut self, change: Option<(&str, &str)>, state: fn(u32) -> wgpu::PrimitiveState) {
            self.hardware.mesh = change.map(|(from, to)| {
                let source = mesh::PASSES[0].source();
                assert_eq!(source.matches(from).count(), 2, "{from} is in the shader of each bin");
                Path::with(&self.gpu, mesh::PASSES, source.replace(from, to), state, mesh::pipeline)
            });
        }

        /// Records the given passes, and calls `around` before and after each.
        pub fn record(
            &mut self,
            loaded: &mut Loaded,
            view: &View3D,
            hardware: HardwareRaster,
            passes: &[Occlusion],
            mut around: impl FnMut(&mut wgpu::CommandEncoder),
        ) -> wgpu::CommandEncoder {
            self.with_frame(loaded, view, &uniform_of(view), hardware, |rig, ctx| {
                for pass in passes {
                    around(&mut ctx.encoder);
                    rig.hardware.record(ctx, *pass);
                    around(&mut ctx.encoder);
                }
            })
        }

        /// Loads the lists and the view, and lets `record` record what it likes.
        pub fn with_frame(
            &mut self,
            loaded: &mut Loaded,
            view: &View3D,
            uniform: &GpuView,
            hardware: HardwareRaster,
            record: impl FnOnce(&mut Self, &mut FrameContext<'_>),
        ) -> wgpu::CommandEncoder {
            let kept = self.targets.take().filter(|t| t.size == view.extent);
            let mut targets = kept.unwrap_or_else(|| {
                self.generations += 1;
                ViewResources::new(&self.gpu, view.extent, self.generations << 32)
            });
            let resources = &mut loaded.resources;
            let (gpu, world) = (self.gpu.clone(), RenderWorld3D { weather: self.weather.clone(), ..Default::default() });
            let uniform = GpuView { weather: crate::weather::table(&gpu, resources, &world), ..*uniform };
            self.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&uniform));
            if let Some(material) = &self.material {
                resources.material_maps = material.maps().clone();
            }
            self.gpu.queue.write_buffer(&resources.counters, 0, bytemuck::cast_slice(&loaded.counters));
            let args = &loaded.args[PATHS.iter().position(|p| *p == hardware).unwrap()];
            self.gpu.queue.write_buffer(&resources.frame_args, 0, bytemuck::bytes_of(args));

            let mut encoder = self.device.encoder("raster test");
            let mut ctx = FrameContext {
                gpu: &gpu,
                encoder: crate::frame::Commands::new(&gpu, &mut encoder),
                scene: resources,
                targets: &mut targets,
                world: &world,
                view,
                view_index: 0,
                frame: 1,
                bvh_levels: 0,
                hardware,
                software: SoftwareRaster::Off,
            };
            record(self, &mut ctx);
            drop(ctx);
            self.targets = Some(targets);
            encoder
        }

        /// Submits, and gives the words of each texture, row by row and layer by layer. The last number is the words of a texel.
        pub fn read(&self, mut encoder: wgpu::CommandEncoder, textures: &[(&wgpu::Texture, wgpu::TextureAspect, u32)]) -> Vec<Vec<u32>> {
            let mut copies = vec![];
            for (texture, aspect, words) in textures {
                let size = texture.size();
                let used = size.width * words * 4;
                let row = used.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                let bytes = u64::from(row) * u64::from(size.height) * u64::from(size.depth_or_array_layers);
                let buffer = crate::resources::storage_buffer(&self.gpu, "read back", bytes);
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo { aspect: *aspect, ..texture.as_image_copy() },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(size.height) },
                    },
                    size,
                );
                copies.push((buffer, bytes as usize, row as usize, used as usize));
            }
            self.device.submit(encoder);
            let words = copies.into_iter().map(|(buffer, bytes, row, used)| {
                let data = pollster::block_on(self.device.read_buffer(&buffer, 0, bytes as _)).unwrap();
                let rows = data.chunks_exact(row).flat_map(|r| r[..used].as_chunks::<4>().0);
                rows.map(|w| u32::from_le_bytes(*w)).collect()
            });
            words.collect()
        }

        pub fn draw_passes(
            &mut self,
            loaded: &mut Loaded,
            view: &View3D,
            hardware: HardwareRaster,
            passes: &[Occlusion],
        ) -> Image {
            let encoder = self.record(loaded, view, hardware, passes, |_| ());
            let targets = self.targets.as_ref().unwrap();
            let textures = [
                (&targets.visibility.texture, wgpu::TextureAspect::All, 2),
                (&targets.depth.texture, wgpu::TextureAspect::DepthOnly, 1),
            ];
            let [ids, depth] = self.read(encoder, &textures).try_into().unwrap();
            Image {
                size: view.extent,
                ids: ids.as_chunks().0.to_vec(),
                depth: depth.into_iter().map(f32::from_bits).collect(),
            }
        }

        /// The median time both passes take on the GPU, in milliseconds.
        pub fn time(&mut self, loaded: &mut Loaded, view: &View3D, hardware: HardwareRaster, runs: usize) -> f64 {
            let device = self.gpu.device.clone();
            let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            });
            let usage = wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC;
            let answer =
                device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage, mapped_at_creation: false });
            let mut times: Vec<_> = (0..runs)
                .map(|_| {
                    // A compute pass with nothing in it writes the time at which the work before it is done.
                    let mut calls = 0;
                    let passes = [Occlusion::First, Occlusion::Second];
                    let mut encoder = self.record(loaded, view, hardware, &passes, |encoder| {
                        if calls == 0 || calls == 3 {
                            encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                                label: None,
                                timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                                    query_set: &queries,
                                    beginning_of_pass_write_index: Some(calls / 3),
                                    end_of_pass_write_index: None,
                                }),
                            });
                        }
                        calls += 1;
                    });
                    encoder.resolve_query_set(&queries, 0..2, &answer, 0);
                    self.device.submit(encoder);
                    let bytes = pollster::block_on(self.device.read_buffer(&answer, 0, 16)).unwrap();
                    let ticks = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
                    assert_measured(&[ticks(0), ticks(8)]);
                    ticks(8).saturating_sub(ticks(0)) as f64 * f64::from(self.gpu.queue.get_timestamp_period()) / 1e6
                })
                .collect();
            times.sort_by(f64::total_cmp);
            times[runs / 2]
        }

        /// Both passes, as in a frame.
        pub fn draw(&mut self, loaded: &mut Loaded, view: &View3D, hardware: HardwareRaster) -> Image {
            self.draw_passes(loaded, view, hardware, &[Occlusion::First, Occlusion::Second])
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use glam::{Quat, Vec3};
    use horizon_graphics::GraphicsDevice;
    use horizon_nanite::gpu::VISIBLE_CAP;

    use super::rig::*;
    use super::*;
    use crate::{Camera, Caps3D, Projection3D, View3D};

    const BOTH: [Occlusion; 2] = [Occlusion::First, Occlusion::Second];

    #[test]
    fn draws_are_where_the_arguments_are() {
        let offsets = BOTH.map(|pass| BINS.map(|bin| draw_offset(pass, bin)));
        assert_eq!(offsets, [[64, 80], [96, 112]]);
    }

    fn views() -> Vec<View3D> {
        let turned = Camera { rotation: Quat::from_rotation_y(2.0) * Quat::from_rotation_x(-0.5), ..Default::default() };
        let flat = Camera { projection: Projection3D::Orthographic { height: 14.0 }, ..turned };
        vec![
            View3D { extent: [1280, 720], ..Default::default() },
            View3D { extent: [2560, 1440], camera: turned, ..Default::default() },
            View3D { extent: [641, 359], camera: turned, ..Default::default() },
            View3D { extent: [641, 359], camera: flat, ..Default::default() },
        ]
    }

    /// Every id and every depth bit, over the scenes that make holes or flicker.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn mesh_equals_vertex_pulling() {
        Rig::each(module_path!(), "mesh_equals_vertex_pulling", |mut rig| {
            let mut random = Random(11);
            for (label, count, size, share) in [
                ("large", 600, 0.2..1.5, 0.6),
                ("small", 40_000, 0.01..0.06, 0.37),
                ("one pass", 3_000, 0.05..0.5, 1.0),
            ] {
                let mut scene = Scene::crowd(count, size, &mut random);
                scene.split(share, &mut random);
                let mut loaded = rig.load(&scene);
                for (number, view) in views().iter().enumerate() {
                    let [vertex, mesh] = PATHS.map(|path| rig.draw(&mut loaded, view, path));
                    let differ = vertex.difference(&mesh);
                    println!("{} {label}, view {number}: {} px covered, {differ} differ", rig.name, mesh.covered());
                    assert!(mesh.covered() > mesh.ids.len() / 10);
                    assert_eq!(differ, 0, "{} {label}, view {number}", rig.name);
                }
            }
        });
    }

    /// Two clusters in the same place are equally near in every pixel. The first in the list wins, with
    /// both paths and every time, or such surfaces would flicker.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn equal_depths_go_to_the_first_in_the_list() {
        Rig::each(module_path!(), "equal_depths_go_to_the_first_in_the_list", |mut rig| {
            let mut random = Random(5);
            let mut scene = Scene::new(&Shape::all());
            let mut first = vec![];
            for i in 0..2_000 {
                let place = Vec3::new(random.between(-6.0, 6.0), random.between(-4.0, 4.0), random.between(-9.0, -4.0));
                let instance = scene.place(place, random.rotation(), Vec3::splat(0.3));
                let one = scene.show(BIN_OPAQUE, instance, 1 + i % 4);
                scene.show(BIN_OPAQUE, instance, 1 + i % 4);
                first.push(one);
            }
            scene.split(1.0, &mut random);
            let mut place = vec![0; scene.visible.len()];
            for (at, visible) in scene.lists[0].iter().enumerate() {
                place[*visible as usize] = at;
            }
            let mut loaded = rig.load(&scene);
            for path in PATHS {
                for _ in 0..4 {
                    let image = rig.draw(&mut loaded, &View3D::default(), path);
                    let seen = image.ids.iter().filter(|id| id[0] != 0).map(|id| id[0] as usize - 1);
                    let wrong = seen.filter(|v| place[*v] > place[*v ^ 1]).count();
                    assert_eq!(wrong, 0, "{} {path:?}, of {} px", rig.name, image.covered());
                }
            }
        });
    }

    /// Each cluster has a pixel block of its own, so the image says which entries a pass has drawn.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn second_pass_starts_where_the_first_ended() {
        const COLUMNS: usize = 40;
        const COUNT: usize = 800;
        let camera = Camera { projection: Projection3D::Orthographic { height: 20.0 }, ..Default::default() };
        let view = View3D { extent: [640, 320], camera, ..Default::default() };
        Rig::each(module_path!(), "second_pass_starts_where_the_first_ended", |mut rig| {
            let name = rig.name;
            for bin in BINS {
                for first in [0, 1, 31, 32, 33, 415, COUNT - 1, COUNT] {
                    let mut scene = Scene::new(&Shape::all());
                    for i in 0..COUNT {
                        let (x, y) = ((i % COLUMNS) as f32 - 19.5, 9.5 - (i / COLUMNS) as f32);
                        scene.add(bin, 0, Vec3::new(x, y, -3.0), Quat::IDENTITY, Vec3::splat(0.3));
                    }
                    // Backwards, so that a place in the list and a cluster's number are different things.
                    scene.lists[bin as usize].reverse();
                    scene.first[bin as usize] = first as u32;
                    let mut loaded = rig.load(&scene);
                    for path in PATHS {
                        // The clusters in the middles of the blocks, by place in the list.
                        let mut drawn = |passes: &[Occlusion]| {
                            let image = rig.draw_passes(&mut loaded, &view, path, passes);
                            let block = |i: usize| (i / COLUMNS * 16 + 8) * 640 + i % COLUMNS * 16 + 8;
                            let seen = (0..COUNT).rev().map(|i| match image.ids[block(i)][0] as usize {
                                0 => false,
                                id => {
                                    assert_eq!(id, i + 1);
                                    true
                                }
                            });
                            seen.collect::<Vec<_>>()
                        };
                        let expected = |range: std::ops::Range<usize>| (0..COUNT).map(|i| range.contains(&i)).collect::<Vec<_>>();
                        let place = format!("{name} {path:?}, bin {bin}, split at {first}");
                        assert_eq!(drawn(&[Occlusion::First]), expected(0..first), "{place}, first pass");
                        assert_eq!(drawn(&BOTH), expected(0..COUNT), "{place}, both passes");
                    }

                    // The second pass alone, on targets an empty first pass has cleared.
                    let latched = scene.first;
                    let mut args = PATHS.map(|path| scene.frame_args(path));
                    args.iter_mut().for_each(|a| a.draws[bin as usize] = [0, 1, 1, 0]);
                    let mut loaded = rig.load(&scene);
                    loaded.set_args(args);
                    for path in PATHS {
                        let image = rig.draw(&mut loaded, &view, path);
                        let list = &scene.lists[bin as usize];
                        let mut seen: Vec<_> = image.ids.iter().map(|id| id[0]).filter(|id| *id != 0).collect();
                        seen.sort_unstable();
                        seen.dedup();
                        let mut expected: Vec<_> = list[latched[bin as usize] as usize..].iter().map(|v| v + 1).collect();
                        expected.sort_unstable();
                        assert_eq!(seen, expected, "{} {path:?}, bin {bin}, second pass from {first}", rig.name);
                    }
                }
            }
        });
    }

    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn empty_scene_draws_nothing() {
        Rig::each(module_path!(), "empty_scene_draws_nothing", |mut rig| {
            let view = View3D { extent: [320, 200], ..Default::default() };
            let mut full = Scene::crowd(50, 0.2..1.0, &mut Random(3));
            full.split(0.5, &mut Random(4));
            let mut full = rig.load(&full);
            let mut unused = rig.load(&Scene::new(&Shape::all()));
            let mut nothing = rig.load(&Scene::default());
            for path in PATHS {
                for empty in [&mut unused, &mut nothing] {
                    // Something is in the targets, and nothing of it may stay.
                    assert!(rig.draw(&mut full, &view, path).covered() > 0);
                    let image = rig.draw(empty, &view, path);
                    assert!(image.ids.iter().all(|id| *id == [0, 0]), "{} {path:?}", rig.name);
                    assert!(image.depth.iter().all(|d| d.to_bits() == 0), "{} {path:?}", rig.name);
                }
            }
        });
    }

    /// A device with core WebGPU and nothing else draws the same image.
    #[test]
    #[ignore = "needs a GPU"]
    fn vertex_pulling_needs_no_optional_feature() {
        Rig::each(module_path!(), "vertex_pulling_needs_no_optional_feature", |mut rig| {
            if !["DX12", "Metal"].contains(&rig.name) {
                return;
            }
            let instance = GraphicsDevice::instance_3d();
            let request = GraphicsDevice::request_3d_with(&instance, None, Caps3D::default());
            let (device, caps) = pollster::block_on(request).unwrap();
            assert_eq!(caps, Caps3D::default());
            let mut plain = Rig::on("core WebGPU", device, caps);
            let mut scene = Scene::crowd(600, 0.2..1.5, &mut Random(11));
            scene.split(0.5, &mut Random(12));
            let view = &views()[0];
            let path = HardwareRaster::VertexPulling;
            let (mut here, mut there) = (rig.load(&scene), plain.load(&scene));
            let (expected, image) = (rig.draw(&mut here, view, path), plain.draw(&mut there, view, path));
            assert!(expected.covered() > 0);
            assert_eq!(expected.difference(&image), 0);
        });
    }

    /// The scenes of the plan's trial, at 2560 x 1440 with both passes. It prints medians and asserts none:
    /// slot 5C chooses the path. Run it alone, with the GPU otherwise idle.
    #[test]
    #[ignore = "measures a GPU with mesh shaders"]
    fn raster_time_of_each_tier() {
        Rig::each(module_path!(), "raster_time_of_each_tier", |mut rig| {
            assert!(rig.gpu.caps.timestamps);
            let view = View3D { extent: [2560, 1440], ..Default::default() };
            let half = Vec3::new(1.244_8, 0.700_2, 0.0);
            for (label, count, pixels) in [
                ("3,000 large clusters", 3_000, None),
                ("60,000 clusters up to 40 px", 60_000, Some(40.0)),
                ("100,000 clusters up to 24 px", 100_000, Some(24.0)),
                ("300,000 clusters up to 12 px", 300_000, Some(12.0)),
            ] {
                assert!(count <= VISIBLE_CAP as usize);
                let mut random = Random(7);
                let mut scene = Scene::new(&[Shape::sheet()]);
                for i in 0..count {
                    let share = random.between(0.3, 1.0);
                    let (distance, size) = match pixels {
                        Some(pixels) => {
                            let distance = random.between(5.0, 65.0);
                            (distance, pixels * share * distance / (720.0 / half.y) / 2.4)
                        }
                        None => (12.0 * random.unit() * random.unit() - 0.4, share),
                    };
                    let mut place = random.point(half) * distance.abs().max(1.0);
                    place.z = -distance;
                    let turn = Quat::from_rotation_z(random.between(0.0, std::f32::consts::TAU))
                        * Quat::from_rotation_y(random.between(-1.2, 1.2));
                    let mirror = if i % 5 == 0 { -size } else { size };
                    scene.add(BIN_OPAQUE, 0, place, turn, Vec3::new(mirror, size, size));
                }
                scene.split(0.6, &mut random);
                let mut loaded = rig.load(&scene);
                let times = PATHS.map(|path| rig.time(&mut loaded, &view, path, 48));
                println!(
                    "{:6} {label:30} vertex pulling {:6.3} ms, task + mesh {:6.3} ms",
                    rig.name, times[0], times[1]
                );
            }
        });
    }
}
