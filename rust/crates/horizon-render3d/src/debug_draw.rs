//! World-space diagnostics drawn over the finished 3D image.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_core::Color;
use horizon_core::diagnostics::SlowRender;

use crate::frame::FrameContext;
use crate::pass::{PassDesc, PassKind, texture_depth, uniform};
use crate::resources::{Gpu, LAYER_FORMAT, ViewResources};

/// A corner of a line or triangle, in world metres and display color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugVertex3D {
    pub position: Vec3,
    pub color: Color,
}

/// How to show the parts that the scene hides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugOcclusion3D {
    #[default]
    Hidden,
    Faint,
    /// Show hidden lines as faint dashes. The scene still hides filled triangles.
    Dashed,
}

#[derive(Clone, PartialEq)]
struct Stroke {
    ends: [DebugVertex3D; 2],
    width: f32,
}

/// Triangles and lines to keep on the card until changed or removed.
#[derive(Clone, Default, PartialEq)]
pub struct DebugGeometry3D {
    triangles: Vec<DebugVertex3D>,
    lines: Vec<DebugVertex3D>,
    strokes: Vec<Stroke>,
}

impl DebugGeometry3D {
    pub fn triangle(&mut self, vertices: [DebugVertex3D; 3]) {
        self.triangles.extend(vertices);
    }

    pub fn line(&mut self, vertices: [DebugVertex3D; 2]) {
        self.lines.extend(vertices);
    }

    /// Adds a line with a width in viewport pixels.
    pub fn stroke(&mut self, ends: [DebugVertex3D; 2], width: f32) {
        self.strokes.push(Stroke { ends, width });
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty() && self.lines.is_empty() && self.strokes.is_empty()
    }

    /// Packs the vertices for upload. It needs no graphics device and can run on a worker.
    pub fn prepare(self, occlusion: DebugOcclusion3D) -> PreparedDebugGeometry3D {
        PreparedDebugGeometry3D(Arc::new(Geometry::from(self, occlusion)))
    }
}

/// An upload-ready drawing that can be passed between threads without copying the vertices.
#[derive(Clone)]
pub struct PreparedDebugGeometry3D(Arc<Geometry>);

/// The handle of a drawing kept in a [`DebugDraw3D`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DebugDrawing3D(u64);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    color: [u8; 4],
    hidden_alpha: f32,
    direction: [i8; 4],
    across: f32,
}

impl Vertex {
    fn from(vertex: DebugVertex3D, occlusion: DebugOcclusion3D) -> Self {
        Self {
            position: vertex.position.to_array(),
            color: vertex.color.to_rgba8(),
            hidden_alpha: if occlusion == DebugOcclusion3D::Faint { 0.22 } else { 0.0 },
            direction: [0; 4],
            across: 0.0,
        }
    }

    fn line(vertices: [DebugVertex3D; 2], occlusion: DebugOcclusion3D) -> [Self; 2] {
        let direction = (vertices[1].position - vertices[0].position).normalize_or_zero();
        let [x, y, z] = direction.to_array().map(|axis| (axis * 127.0).round() as i8);
        vertices.map(|vertex| {
            let mut out = Self::from(vertex, occlusion);
            out.direction = [x, y, z, 0];
            if occlusion == DebugOcclusion3D::Dashed {
                out.hidden_alpha = -0.22;
            }
            out
        })
    }
}

struct Geometry {
    vertices: Vec<Vertex>,
    lines_at: u32,
}

impl Geometry {
    fn from(geometry: DebugGeometry3D, occlusion: DebugOcclusion3D) -> Self {
        let lines_at = (geometry.triangles.len() + geometry.strokes.len() * 6) as u32;
        let mut vertices = Vec::with_capacity(lines_at as usize + geometry.lines.len());
        vertices.extend(geometry.triangles.into_iter().map(|vertex| Vertex::from(vertex, occlusion)));
        for Stroke { ends, width } in geometry.strokes {
            let [from, to] = Vertex::line(ends, occlusion);
            let half = width * 0.5;
            let a = Vertex { across: -half, ..from };
            let b = Vertex { across: half, ..from };
            let c = Vertex { across: -half, ..to };
            let d = Vertex { across: half, ..to };
            vertices.extend([a, b, c, c, b, d]);
        }
        for ends in geometry.lines.chunks_exact(2) {
            vertices.extend(Vertex::line([ends[0], ends[1]], occlusion));
        }
        Self { vertices, lines_at }
    }
}

fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// World resource for colored lines and triangles. It casts no shadow and does not affect picking.
/// Call [`clear_lines`](Self::clear_lines) before supplying the next frame's transient lines.
#[derive(Clone, Default)]
pub struct DebugDraw3D {
    kept: Vec<(DebugDrawing3D, Arc<Geometry>)>,
    lines: Option<Arc<Vec<Vertex>>>,
    revision: u64,
    prewarm: bool,
}

impl DebugDraw3D {
    /// A viewport can prepare its guide pipelines before it has any lines to draw.
    pub fn prepare_pipelines(&mut self) {
        self.prewarm = true;
    }

    pub fn keep(&mut self, geometry: DebugGeometry3D, occlusion: DebugOcclusion3D) -> DebugDrawing3D {
        self.keep_prepared(geometry.prepare(occlusion))
    }

    /// Registers geometry previously packed by [`DebugGeometry3D::prepare`].
    pub fn keep_prepared(&mut self, geometry: PreparedDebugGeometry3D) -> DebugDrawing3D {
        let handle = DebugDrawing3D(next());
        self.kept.push((handle, geometry.0));
        self.revision = handle.0;
        handle
    }

    /// Replaces the contents of `handle`, uploading them when next rendered.
    pub fn replace(&mut self, handle: DebugDrawing3D, geometry: DebugGeometry3D, occlusion: DebugOcclusion3D) -> bool {
        let Some((_, current)) = self.kept.iter_mut().find(|(id, _)| *id == handle) else { return false };
        *current = geometry.prepare(occlusion).0;
        self.revision = next();
        true
    }

    pub fn remove(&mut self, handle: DebugDrawing3D) -> bool {
        let Some(index) = self.kept.iter().position(|(id, _)| *id == handle) else { return false };
        self.kept.remove(index);
        self.revision = next();
        true
    }

    pub fn line(&mut self, vertices: [DebugVertex3D; 2], occlusion: DebugOcclusion3D) {
        Arc::make_mut(self.lines.get_or_insert_with(Arc::default)).extend(Vertex::line(vertices, occlusion));
        self.revision = next();
    }

    pub fn clear_lines(&mut self) {
        if self.lines.take().is_some() {
            self.revision = next();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_none() && self.kept.iter().all(|(_, geometry)| geometry.vertices.is_empty())
    }

    /// Changes when a visible drawing changes, including when the last one is removed.
    pub fn revision(&self) -> u64 {
        if self.is_empty() { 0 } else { self.revision }
    }
}

const SHADER: &str = r#"
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct Point {
    @builtin(position) at: vec4<f32>,
    @location(0) color: vec4<f32>,
    @interpolate(flat) @location(1) hidden_alpha: f32,
    @interpolate(flat) @location(2) tangent: vec2<f32>,
}

@vertex
fn vs_draw(
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) hidden_alpha: f32,
    @location(3) direction: vec4<f32>,
    @location(4) across: f32,
) -> Point {
    let jittered = view.view_proj * vec4<f32>(world - view.camera_pos, 1.0);
    var xy = jittered.xy - view.jitter.xy * jittered.w;
    var tangent = vec2<f32>(0.0);
    if hidden_alpha < 0.0 || across != 0.0 {
        let change = view.view_proj * vec4<f32>(direction.xyz, 0.0);
        // Differentiate the perspective divide without dividing by w at a clipped endpoint.
        let along = (change.xy * jittered.w - jittered.xy * change.w) * view.viewport.xy;
        tangent = along * inverseSqrt(max(dot(along, along), 1e-20));
        let normal = vec2<f32>(-tangent.y, tangent.x);
        xy += normal * (2.0 * across * jittered.w) / view.viewport.xy;
    }
    return Point(vec4<f32>(xy, jittered.zw), color, hidden_alpha, tangent);
}

@fragment
fn fs_draw(point: Point) -> @location(0) vec4<f32> {
    // The post-processed layer is stable. The depth still belongs to the current jittered frame.
    let jitter_px = view.jitter.xy * view.viewport.xy * vec2<f32>(0.5, -0.5);
    let last = vec2<i32>(textureDimensions(scene_depth)) - vec2<i32>(1);
    let pixel = clamp(vec2<i32>(floor(point.at.xy + jitter_px)), vec2<i32>(0), last);
    let front = textureLoad(scene_depth, pixel, 0);
    // A slightly larger reverse-Z value is in front. Use a relative bias to keep distant layers distinct.
    let visible = point.at.z + max(1e-9, abs(point.at.z) * 2e-5) >= front;
    if !visible && point.hidden_alpha < 0.0 {
        let along = dot(point.at.xy, point.tangent * vec2<f32>(1.0, -1.0));
        let position = along - floor(along / 10.0) * 10.0;
        if position >= 5.0 { discard; }
    }
    let alpha = point.color.a * select(abs(point.hidden_alpha), 1.0, visible);
    if alpha <= 0.0 { discard; }
    return vec4<f32>(point.color.rgb, alpha);
}
"#;

const LABEL: &str = "3D debug drawings";
const DRAW: PassDesc = PassDesc {
    entry: "vs_draw",
    also: &["fs_draw"],
    kind: PassKind::Draw,
    max_storage: 0,
    shader: &[crate::shaders::COMMON, SHADER],
    groups: &[&[
        uniform::<horizon_nanite::gpu::GpuView>(0, horizon_gpu::ShaderStages::VERTEX_FRAGMENT),
        texture_depth(1, horizon_gpu::ShaderStages::FRAGMENT),
    ]],
};
pub(crate) const PASSES: &[PassDesc] = &[DRAW];
pub(crate) const VERTICES: &[Option<horizon_gpu::VertexBufferLayout<'static>>] = &[Some(horizon_gpu::VertexBufferLayout {
    array_stride: size_of::<Vertex>() as u64,
    step_mode: horizon_gpu::VertexStepMode::Vertex,
    attributes: &horizon_gpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4, 2 => Float32, 3 => Snorm8x4, 4 => Float32],
})];

struct Pipelines {
    layout: horizon_gpu::BindGroupLayout,
    triangles: horizon_gpu::RenderPipeline,
    lines: horizon_gpu::RenderPipeline,
}

impl Pipelines {
    fn new(gpu: &Gpu) -> Self {
        let _slow = SlowRender::scope("world guide pipelines", "prepare");
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some(LABEL),
            entries: DRAW.groups[0],
        });
        let pipeline_layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some(LABEL), bind_group_layouts: &[Some(&layout)], immediate_size: 0,
        });
        let module = device.create_shader_module(DRAW.module());
        let pipeline = |topology| device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(LABEL),
            layout: Some(&pipeline_layout),
            primitive: horizon_gpu::PrimitiveState { topology, ..Default::default() },
            vertex: horizon_gpu::VertexState {
                module: &module, entry_point: Some(DRAW.entry), compilation_options: Default::default(),
                buffers: VERTICES,
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module, entry_point: Some(DRAW.also[0]), compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format: LAYER_FORMAT, blend: Some(horizon_gpu::BlendState::ALPHA_BLENDING), write_mask: horizon_gpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(device).cache(),
        });
        let triangles = pipeline(horizon_gpu::PrimitiveTopology::TriangleList);
        let lines = pipeline(horizon_gpu::PrimitiveTopology::LineList);
        Self { layout, triangles, lines }
    }
}

struct Mesh {
    buffer: horizon_gpu::Buffer,
    count: u32,
}

impl Mesh {
    fn upload(gpu: &Gpu, current: &mut Option<Self>, vertices: &[Vertex]) {
        if vertices.is_empty() {
            *current = None;
            return;
        }
        let bytes = bytemuck::cast_slice(vertices);
        let size = bytes.len() as u64;
        let began = SlowRender::start();
        if current.as_ref().is_none_or(|mesh| mesh.buffer.size() < size) {
            let buffer = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some(LABEL), size, mapped_at_creation: false,
                usage: horizon_gpu::BufferUsages::VERTEX | horizon_gpu::BufferUsages::COPY_DST,
            });
            *current = Some(Self { buffer, count: 0 });
        }
        if let Some(mesh) = current {
            gpu.queue.write_buffer(&mesh.buffer, 0, bytes);
            mesh.count = vertices.len() as u32;
        }
        SlowRender::stop(began, format_args!("{size} bytes of world guides"), "upload");
    }
}

struct Cached {
    geometry: Arc<Geometry>,
    mesh: Option<Mesh>,
}

/// Kept on the renderer. It has no GPU resources until a frame has a drawing.
#[derive(Default)]
pub(crate) struct Pass {
    pipelines: Option<Pipelines>,
    groups: Vec<Option<(u64, horizon_gpu::BindGroup)>>,
    kept: HashMap<DebugDrawing3D, Cached>,
    lines: Option<(Arc<Vec<Vertex>>, Mesh)>,
    revision: u64,
    #[cfg(test)]
    uploads: usize,
    #[cfg(test)]
    times: Option<(horizon_gpu::QuerySet, u32)>,
}

impl Pass {
    fn sync(&mut self, gpu: &Gpu, draw: &DebugDraw3D) {
        self.kept.retain(|handle, _| draw.kept.iter().any(|(wanted, _)| wanted == handle));
        for (handle, geometry) in &draw.kept {
            let cached = self.kept.entry(*handle).or_insert_with(|| Cached { geometry: Arc::clone(geometry), mesh: None });
            if (!geometry.vertices.is_empty() && cached.mesh.is_none()) || !Arc::ptr_eq(&cached.geometry, geometry) {
                Mesh::upload(gpu, &mut cached.mesh, &geometry.vertices);
                cached.geometry = Arc::clone(geometry);
                #[cfg(test)]
                { self.uploads += 1; }
            }
        }
        if let Some(wanted) = &draw.lines && self.lines.as_ref().is_none_or(|(lines, _)| !Arc::ptr_eq(lines, wanted)) {
            let mut mesh = self.lines.take().map(|(_, mesh)| mesh);
            Mesh::upload(gpu, &mut mesh, wanted);
            self.lines = mesh.map(|mesh| (Arc::clone(wanted), mesh));
        } else if draw.lines.is_none() {
            self.lines = None;
        }
    }

    pub(crate) fn record(&mut self, ctx: &mut FrameContext<'_>) {
        if !ctx.targets.capture {
            self.render(ctx.gpu, &mut ctx.encoder, ctx.targets, ctx.view_index, &ctx.world.debug_draw);
        }
    }

    fn render(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, targets: &ViewResources, view: usize, draw: &DebugDraw3D) {
        if draw.prewarm {
            self.pipelines.get_or_insert_with(|| Pipelines::new(gpu));
        }
        if draw.is_empty() {
            self.kept.clear();
            self.lines = None;
            self.groups.clear();
            self.revision = 0;
            return;
        }
        if self.revision != draw.revision() {
            self.sync(gpu, draw);
            self.revision = draw.revision();
        }
        let pipelines = self.pipelines.get_or_insert_with(|| Pipelines::new(gpu));
        if view >= self.groups.len() {
            self.groups.resize_with(view + 1, || None);
        }
        let group = &mut self.groups[view];
        let generation = targets.generation();
        if group.as_ref().is_none_or(|(made_for, _)| *made_for != generation) {
            let bind = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some(LABEL), layout: &pipelines.layout,
                entries: &[
                    horizon_gpu::BindGroupEntry { binding: 0, resource: targets.uniform.as_entire_binding() },
                    horizon_gpu::BindGroupEntry { binding: 1, resource: horizon_gpu::BindingResource::TextureView(&targets.depth.view) },
                ],
            });
            *group = Some((generation, bind));
        }
        let Some((_, group)) = group else { return };
        #[cfg(test)]
        let timestamp_writes = self.times.as_ref().map(|(query_set, start)| horizon_gpu::RenderPassTimestampWrites {
            query_set, beginning_of_pass_write_index: Some(*start), end_of_pass_write_index: Some(*start + 1),
        });
        #[cfg(not(test))]
        let timestamp_writes = None;
        let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some(LABEL),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &targets.layer.view, depth_slice: None, resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
            })],
            timestamp_writes,
            ..Default::default()
        });
        pass.set_bind_group(0, &*group, &[]);
        let meshes = || draw.kept.iter().filter_map(|(handle, _)| {
            let cached = self.kept.get(handle)?;
            Some((cached.mesh.as_ref()?, cached.geometry.lines_at))
        });
        pass.set_pipeline(&pipelines.triangles);
        for (mesh, lines_at) in meshes().filter(|(_, lines_at)| *lines_at != 0) {
            pass.set_vertex_buffer(0, mesh.buffer.slice(..));
            pass.draw(0..lines_at, 0..1);
        }
        pass.set_pipeline(&pipelines.lines);
        for (mesh, lines_at) in meshes().filter(|(mesh, lines_at)| *lines_at < mesh.count) {
            pass.set_vertex_buffer(0, mesh.buffer.slice(..));
            pass.draw(lines_at..mesh.count, 0..1);
        }
        if let Some((_, mesh)) = &self.lines {
            pass.set_vertex_buffer(0, mesh.buffer.slice(..));
            pass.draw(0..mesh.count, 0..1);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::cull::tests::rig::{devices, wait_for};
    use crate::resources::DEPTH_FORMAT;
    use glam::Vec2;
    use horizon_nanite::gpu::GpuView;

    const SIZE: [u32; 2] = [64, 64];

    fn wall(gpu: &Gpu) -> horizon_gpu::RenderPipeline {
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("depth-only test wall"),
            source: horizon_gpu::ShaderSource::Wgsl(r#"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corners = array(vec2(-1.0,-1.0), vec2(0.0,-1.0), vec2(-1.0,1.0), vec2(0.0,1.0));
    let order = array(0u, 1u, 2u, 2u, 1u, 3u);
    return vec4(corners[order[i]], 0.25, 1.0);
}
"#.into()),
        });
        gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("depth-only test wall"), layout: None,
            vertex: horizon_gpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(), multisample: Default::default(), fragment: None,
            depth_stencil: Some(horizon_gpu::DepthStencilState {
                format: DEPTH_FORMAT, depth_write_enabled: Some(true), depth_compare: Some(horizon_gpu::CompareFunction::Always),
                stencil: Default::default(), bias: Default::default(),
            }),
            multiview_mask: None, cache: None,
        })
    }

    fn sheet(color: Color) -> DebugGeometry3D {
        let mut geometry = DebugGeometry3D::default();
        let vertices = [(-0.7, -0.5), (0.7, -0.5), (-0.7, 0.12), (0.7, 0.12)]
            .map(|(x, y)| DebugVertex3D { position: Vec3::new(x, y, -1.0), color });
        for indices in [[0, 1, 2], [2, 1, 3]] {
            geometry.triangle(indices.map(|index| vertices[index]));
        }
        geometry
    }

    fn targets(gpu: &Gpu, jitter: Vec2) -> ViewResources {
        let targets = ViewResources::new(gpu, SIZE, 1);
        let camera = crate::Camera { projection: crate::Projection3D::Perspective { fov: 90.0 }, ..Default::default() };
        let gpu_view = GpuView {
            view_proj: crate::view::view_projection(&camera, 1.0, jitter).to_cols_array_2d(),
            viewport: [64.0, 64.0, 1.0 / 64.0, 1.0 / 64.0],
            jitter: [jitter.x, jitter.y, 0.0, 0.0],
            ..GpuView::zeroed()
        };
        gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&gpu_view));
        targets
    }

    fn clear(encoder: &mut horizon_gpu::CommandEncoder, targets: &ViewResources, wall: &horizon_gpu::RenderPipeline) {
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("scene depth"),
                depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth.view,
                    depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(0.0), store: horizon_gpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(wall);
            pass.draw(0..6, 0..1);
        }
        drop(encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("scene color"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &targets.layer.view, depth_slice: None, resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::BLACK), store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        }));
    }

    #[test]
    #[ignore = "requires HORIZON_GPU_TEST=1 and a graphics adapter"]
    fn drawings_clip_blend_respect_scene_depth_and_only_upload_changes() {
        for device in devices(horizon_gpu::Features::empty()) {
            let gpu = &device.gpu;
            let mut pass = Pass::default();
            let targets = targets(gpu, Vec2::new(0.007, -0.008));
            let wall = wall(gpu);
            let frame = |pass: &mut Pass, draw: &DebugDraw3D| {
                let mut encoder = gpu.device.create_command_encoder(&Default::default());
                clear(&mut encoder, &targets, &wall);
                pass.render(gpu, &mut encoder, &targets, 0, draw);
                gpu.queue.submit([encoder.finish()]);
                gpu.read_texture::<u32>(&targets.layer.texture, 0)
            };
            let mut draw = DebugDraw3D::default();
            frame(&mut pass, &draw);
            assert!(pass.pipelines.is_none());
            let red = draw.keep(sheet(Color { a: 0.5, ..Color::RED }), DebugOcclusion3D::Hidden);
            let mut clipped = DebugGeometry3D::default();
            clipped.triangle([Vec3::new(0.22, 0.25, -1.0), Vec3::new(0.8, 0.25, -1.0), Vec3::new(0.5, 0.78, 0.1)]
                .map(|position| DebugVertex3D { position, color: Color::BLUE }));
            draw.keep(clipped, DebugOcclusion3D::Hidden);
            let mut faint = DebugGeometry3D::default();
            faint.triangle([Vec3::new(-0.8, 0.25, -1.0), Vec3::new(-0.15, 0.25, -1.0), Vec3::new(-0.5, 0.8, -1.0)]
                .map(|position| DebugVertex3D { position, color: Color::GREEN }));
            draw.keep(faint, DebugOcclusion3D::Faint);
            draw.line([Vec3::new(-0.12, 0.02, -0.15), Vec3::new(-0.02, 0.02, -0.15)]
                .map(|position| DebugVertex3D { position, color: Color::WHITE }), DebugOcclusion3D::Hidden);
            let picture = frame(&mut pass, &draw);
            let red_at = |x: usize| picture[38 * 64 + x] & 1023;
            assert_eq!(red_at(21), 0, "the wall hides the sheet");
            assert!((505..=520).contains(&red_at(45)), "half-opacity red is over black");
            assert!(picture.iter().any(|pixel| (pixel >> 20) & 1023 > 900), "the triangle that crosses the near plane is clipped and drawn");
            assert!(picture.iter().any(|pixel| (210..240).contains(&((pixel >> 10) & 1023))), "hidden geometry is faint");
            assert!(picture.iter().any(|pixel| pixel & 0x3fff_ffff == 0x3fff_ffff), "a transient line in front of the wall is visible");
            assert_eq!(pass.uploads, 3);
            assert_eq!(frame(&mut pass, &draw), picture);
            assert_eq!(pass.uploads, 3);
            assert!(draw.replace(red, sheet(Color::RED), DebugOcclusion3D::Hidden));
            frame(&mut pass, &draw);
            assert_eq!(pass.uploads, 4);
        }
    }

    #[test]
    #[ignore = "requires HORIZON_GPU_TEST=1 and a graphics adapter"]
    fn only_the_parts_of_tool_strokes_behind_geometry_are_dashed() {
        for device in devices(horizon_gpu::Features::empty()) {
            let gpu = &device.gpu;
            let targets = targets(gpu, Vec2::new(0.007, -0.008));
            let wall = wall(gpu);
            let mut drawing = DebugGeometry3D::default();
            let ends = |y: f32, z: f32| [-0.85, 0.85].map(|x| DebugVertex3D {
                position: Vec3::new(x * -z, y * -z, z),
                color: Color::WHITE,
            });
            drawing.stroke(ends(0.0, -1.0), 3.0);
            drawing.stroke(ends(0.55, -0.2), 3.0);
            let mut draw = DebugDraw3D::default();
            let mut pass = Pass::default();
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            clear(&mut encoder, &targets, &wall);
            draw.prepare_pipelines();
            pass.render(gpu, &mut encoder, &targets, 0, &draw);
            assert!(pass.pipelines.is_some() && pass.kept.is_empty());
            draw.keep(drawing, DebugOcclusion3D::Dashed);
            pass.render(gpu, &mut encoder, &targets, 0, &draw);
            gpu.queue.submit([encoder.finish()]);
            let pixels = gpu.read_texture::<u32>(&targets.layer.texture, 0);
            let red = |x: usize, y: usize| pixels[y * 64 + x] & 1023;
            let crossing = |x| (30..34).map(|y| red(x, y)).max().unwrap_or_default();
            let covered: Vec<_> = (8..28).map(crossing).collect();
            assert!(covered.iter().any(|value| (210..240).contains(value)), "the wall leaves faint parts of the route");
            assert!(covered.contains(&0), "the route has gaps behind the wall");
            assert!((36..57).all(|x| crossing(x) > 900), "the route is solid where the wall ends");
            assert!((8..57).all(|x| (12..17).any(|y| red(x, y) > 900)), "the line in front is solid from end to end");
        }
    }

    #[test]
    #[ignore = "requires HORIZON_GPU_TEST=1 and timestamp queries"]
    fn time_a_hundred_thousand_kept_triangles_at_1080p() {
        const SIZE: [u32; 2] = [1920, 1080];
        const RUNS: u32 = 32;
        let aspect = SIZE[0] as f32 / SIZE[1] as f32;
        for device in devices(horizon_gpu::Features::TIMESTAMP_QUERY) {
            let gpu = &device.gpu;
            assert!(gpu.device.features().contains(horizon_gpu::Features::TIMESTAMP_QUERY), "{} needs timestamp queries", device.name);
            let camera = crate::Camera { projection: crate::Projection3D::Orthographic { height: 2.0 }, ..Default::default() };
            let targets = ViewResources::new(gpu, SIZE, 1);
            let gpu_view = GpuView {
                view_proj: crate::view::view_projection(&camera, aspect, Vec2::ZERO).to_cols_array_2d(),
                viewport: [SIZE[0] as f32, SIZE[1] as f32, 1.0 / SIZE[0] as f32, 1.0 / SIZE[1] as f32],
                ..GpuView::zeroed()
            };
            gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&gpu_view));
            let mut geometry = DebugGeometry3D::default();
            let vertex = |x, y| DebugVertex3D { position: Vec3::new(x, y, -0.12), color: Color { a: 0.5, ..Color::CYAN } };
            let (wide, high) = (250, 200);
            for row in 0..high {
                let y = |row| (row as f32 / high as f32).mul_add(2.0, -1.0);
                for column in 0..wide {
                    let x = |column| (column as f32 / wide as f32).mul_add(2.0, -1.0) * aspect;
                    let [a, b, c, d] = [vertex(x(column), y(row)), vertex(x(column + 1), y(row)),
                        vertex(x(column), y(row + 1)), vertex(x(column + 1), y(row + 1))];
                    geometry.triangle([a, b, c]);
                    geometry.triangle([c, b, d]);
                    geometry.line([a, b]);
                    geometry.line([a, c]);
                    geometry.line([b, c]);
                    if row + 1 == high {
                        geometry.line([c, d]);
                    }
                    if column + 1 == wide {
                        geometry.line([b, d]);
                    }
                }
            }
            let mut draw = DebugDraw3D::default();
            draw.keep(geometry, DebugOcclusion3D::Hidden);
            let adjacent = wall(gpu);
            let mut pass = Pass::default();
            let mut warm = gpu.device.create_command_encoder(&Default::default());
            clear(&mut warm, &targets, &adjacent);
            pass.render(gpu, &mut warm, &targets, 0, &draw);
            gpu.queue.submit([warm.finish()]);
            wait_for(&gpu.device);
            let queries = gpu.device.create_query_set(&horizon_gpu::QuerySetDescriptor { label: Some(LABEL), ty: horizon_gpu::QueryType::Timestamp, count: RUNS * 2 });
            let times = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some(LABEL), size: u64::from(RUNS) * 16, mapped_at_creation: false,
                usage: horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC,
            });
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            for run in 0..RUNS {
                clear(&mut encoder, &targets, &adjacent);
                pass.times = Some((queries.clone(), run * 2));
                pass.render(gpu, &mut encoder, &targets, 0, &draw);
            }
            encoder.resolve_query_set(&queries, 0..RUNS * 2, &times, 0);
            gpu.queue.submit([encoder.finish()]);
            let period = f64::from(gpu.queue.get_timestamp_period());
            let samples = gpu.read::<u64>(&times, 0, u64::from(RUNS) * 2);
            let mut ms: Vec<_> = samples.chunks_exact(2).map(|pair| (pair[1] - pair[0]) as f64 * period / 1e6).collect();
            ms.sort_by(f64::total_cmp);
            println!("{} 100,000 triangles and 150,450 edges at 1920x1080: median {:.3} ms, p95 {:.3} ms, max {:.3} ms",
                device.name, ms[ms.len() / 2], ms[(ms.len() * 95).div_ceil(100) - 1], ms.last().unwrap());
            assert_eq!(pass.uploads, 1, "the kept geometry is uploaded just once");
        }
    }
}
