//! Collect the whole raster pass before starting the native render encoder.
//! This keeps image transitions outside Vulkan subpasses and allows Metal to
//! keep attachments resident in tile memory across draws.
use super::*;
use std::{marker::PhantomData, num::NonZeroU32, ops::Range};

#[derive(Clone, Debug)]
pub struct RenderPassColorAttachment<'a> {
    pub view: &'a TextureView,
    pub depth_slice: Option<u32>,
    pub resolve_target: Option<&'a TextureView>,
    pub ops: Operations<Color>,
}
#[derive(Clone, Debug)]
pub struct RenderPassDepthStencilAttachment<'a> {
    pub view: &'a TextureView,
    pub depth_ops: Option<Operations<f32>>,
    pub stencil_ops: Option<Operations<u32>>,
}
#[derive(Clone, Debug, Default)]
pub struct RenderPassDescriptor<'a> {
    pub label: Label<'a>,
    pub color_attachments: &'a [Option<RenderPassColorAttachment<'a>>],
    pub depth_stencil_attachment: Option<RenderPassDepthStencilAttachment<'a>>,
    pub timestamp_writes: Option<RenderPassTimestampWrites<'a>>,
    pub occlusion_query_set: Option<&'a QuerySet>,
    pub multiview_mask: Option<NonZeroU32>,
}

pub struct RenderPass<'encoder> {
    stream: Stream,
    pass: Option<Box<Render>>,
    borrow: PhantomData<&'encoder mut CommandEncoder>,
}
pub(in crate::native) struct Render {
    label: Option<Box<str>>,
    extent: Extent3d,
    samples: u32,
    colors: SmallVec<[Option<ColorTarget>; 2]>,
    depth: Option<Depth>,
    times: Option<Times>,
    multiview: Option<NonZeroU32>,
    ops: Vec<Draw>,
}
struct ColorTarget {
    view: TextureView,
    resolve: Option<TextureView>,
    slice: Option<u32>,
    ops: Operations<Color>,
}
struct Depth {
    view: TextureView,
    depth: Option<Operations<f32>>,
    stencil: Option<Operations<u32>>,
}
struct Binding {
    buffer: Buffer,
    offset: u64,
    size: u64,
}
impl Binding {
    fn new(ctx: &Context, slice: BufferSlice<'_>, usage: BufferUsages) -> Self {
        let buffer = slice.buffer();
        ctx.check(&buffer.0.raw.ctx);
        assert!(buffer.usage().contains(usage) && slice.size() > 0);
        Self { buffer: buffer.clone(), offset: slice.offset(), size: slice.size() }
    }
    fn native(&self) -> driver::BufferBinding<'_, dyn driver::DynBuffer, BufferAddress> {
        driver::BufferBinding::new_unchecked(&*self.buffer.0.raw, self.offset, self.size)
    }
}
enum Draw {
    Pipeline(RenderPipeline),
    Bind(Bind),
    Vertex(u32, Binding),
    Index(Binding, IndexFormat),
    Scissor(driver::Rect<u32>),
    Viewport(driver::Rect<f32>, Range<f32>),
    Blend([f32; 4]),
    Stencil(u32),
    Rate(ShadingRate),
    Direct(Range<u32>, Range<u32>),
    Indexed(Range<u32>, i32, Range<u32>),
    Mesh([u32; 3]),
    Indirect(Buffer, u64, Kind),
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Direct,
    Indexed,
    Mesh,
}

fn transient_ops<V>(ops: &Operations<V>) {
    assert!(!matches!(ops.load, LoadOp::Load), "transient attachment has no prior contents");
    assert_eq!(ops.store, StoreOp::Discard, "transient attachment cannot be stored");
}

impl CommandEncoder {
    pub fn begin_render_pass<'e>(&'e mut self, desc: &RenderPassDescriptor<'_>) -> RenderPass<'e> {
        assert_eq!(Arc::strong_count(&self.stream.list), 1, "finish the current pass");
        let ctx = &self.stream.ctx;
        assert!(desc.occlusion_query_set.is_none(), "only timestamp queries are enabled");
        assert!(desc.color_attachments.len() <= ctx.limits.max_color_attachments as usize);
        let base = desc
            .color_attachments
            .iter()
            .flatten()
            .map(|a| a.view)
            .next()
            .or_else(|| desc.depth_stencil_attachment.as_ref().map(|a| a.view))
            .expect("empty render pass");
        let mut extent = base.extent();
        extent.depth_or_array_layers = base.0.range.array_layer_count.unwrap();
        let samples = base.texture().sample_count();
        let check = |v: &TextureView, resolve: bool| {
            ctx.check(&v.0.raw.ctx);
            assert!(v.0.usage.contains(TextureUsages::RENDER_ATTACHMENT));
            assert_eq!(v.0.range.mip_level_count, Some(1));
            assert_eq!(v.0.range.array_layer_count, Some(extent.depth_or_array_layers));
            assert_eq!(v.texture().sample_count(), if resolve { 1 } else { samples });
            let size = v.extent();
            assert_eq!((size.width, size.height), (extent.width, extent.height));
        };
        let colors = desc
            .color_attachments
            .iter()
            .map(|c| {
                c.as_ref().map(|a| {
                    check(a.view, false);
                    assert!(!a.view.0.format.is_depth_stencil_format());
                    if a.view.texture().usage().contains(TextureUsages::TRANSIENT_ATTACHMENT) {
                        transient_ops(&a.ops);
                    }
                    if let Some(target) = a.resolve_target {
                        check(target, true);
                        assert!(!target.texture().usage().contains(TextureUsages::TRANSIENT_ATTACHMENT));
                        assert!(samples > 1 && a.view.0.format == target.0.format);
                    }
                    if a.view.0.dimension == TextureViewDimension::D3 {
                        assert!(a.depth_slice.is_some_and(|s| s < a.view.extent().depth_or_array_layers));
                    } else {
                        assert!(a.depth_slice.is_none());
                    }
                    ColorTarget {
                        view: a.view.clone(),
                        resolve: a.resolve_target.cloned(),
                        slice: a.depth_slice,
                        ops: a.ops,
                    }
                })
            })
            .collect();
        let depth = desc.depth_stencil_attachment.as_ref().map(|d| {
            check(d.view, false);
            assert!(d.view.0.format.is_depth_stencil_format());
            if d.view.texture().usage().contains(TextureUsages::TRANSIENT_ATTACHMENT) {
                if d.view.0.format.has_depth_aspect() {
                    transient_ops(d.depth_ops.as_ref().expect("transient depth must be cleared"));
                }
                if d.view.0.format.has_stencil_aspect() {
                    transient_ops(d.stencil_ops.as_ref().expect("transient stencil must be cleared"));
                }
            }
            assert!(d.depth_ops.is_none() || d.view.0.format.has_depth_aspect());
            assert!(d.stencil_ops.is_none() || d.view.0.format.has_stencil_aspect());
            Depth { view: d.view.clone(), depth: d.depth_ops, stencil: d.stencil_ops }
        });
        let times = desc.timestamp_writes.as_ref().map(|t| Times::new(ctx, t));
        let pass = Render {
            label: desc.label.map(Into::into),
            extent,
            samples,
            colors,
            depth,
            times,
            multiview: desc.multiview_mask,
            ops: Vec::new(),
        };
        RenderPass { stream: self.stream.clone(), pass: Some(Box::new(pass)), borrow: PhantomData }
    }
}

impl RenderPass<'_> {
    pub fn forget_lifetime(mut self) -> RenderPass<'static> {
        RenderPass { stream: self.stream.clone(), pass: self.pass.take(), borrow: PhantomData }
    }
    fn op(&mut self, op: Draw) {
        self.pass.as_mut().unwrap().ops.push(op);
    }
    pub fn set_bind_group<'a>(
        &mut self,
        index: u32,
        group: impl Into<Option<&'a BindGroup>>,
        offsets: &[DynamicOffset],
    ) {
        self.op(Draw::Bind(Bind::new(&self.stream.ctx, index, group.into(), offsets)));
    }
    pub fn set_pipeline(&mut self, pipeline: &RenderPipeline) {
        let p = &pipeline.0;
        self.stream.ctx.check(&p.layout.0.raw.ctx);
        assert!(p.raw.is_some(), "invalid render pipeline");
        let pass = self.pass.as_ref().unwrap();
        assert_eq!(pass.samples, p.samples);
        assert!(
            pass.colors.iter().map(|a| a.as_ref().map(|v| v.view.0.format)).eq(p.colors.iter().copied()),
            "incompatible color targets"
        );
        assert_eq!(pass.depth.as_ref().map(|d| d.view.0.format), p.depth, "incompatible depth target");
        self.op(Draw::Pipeline(pipeline.clone()));
    }
    pub fn set_vertex_buffer(&mut self, index: u32, slice: BufferSlice<'_>) {
        assert!(index < self.stream.ctx.limits.max_vertex_buffers.min(32) && slice.offset().is_multiple_of(4));
        self.op(Draw::Vertex(index, Binding::new(&self.stream.ctx, slice, BufferUsages::VERTEX)));
    }
    pub fn set_index_buffer(&mut self, slice: BufferSlice<'_>, format: IndexFormat) {
        assert!(slice.offset().is_multiple_of(format.byte_size() as u64));
        self.op(Draw::Index(Binding::new(&self.stream.ctx, slice, BufferUsages::INDEX), format));
    }
    pub fn set_scissor_rect(&mut self, x: u32, y: u32, w: u32, h: u32) {
        let e = self.pass.as_ref().unwrap().extent;
        assert!(x.checked_add(w).is_some_and(|v| v <= e.width) && y.checked_add(h).is_some_and(|v| v <= e.height));
        self.op(Draw::Scissor(driver::Rect { x, y, w, h }));
    }
    pub fn set_viewport(&mut self, x: f32, y: f32, w: f32, h: f32, min: f32, max: f32) {
        assert!(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0. && h > 0.);
        assert!((0.0..=1.0).contains(&min) && (0.0..=1.0).contains(&max));
        self.op(Draw::Viewport(driver::Rect { x, y, w, h }, min..max));
    }
    pub fn set_blend_constant(&mut self, c: Color) {
        self.op(Draw::Blend([c.r as f32, c.g as f32, c.b as f32, c.a as f32]));
    }
    /// Sets the rate for subsequent draws in this pass. Returns false and
    /// leaves the pass at full rate if the device or attachments do not qualify.
    pub fn set_shading_rate(&mut self, rate: ShadingRate) -> bool {
        let pass = self.pass.as_ref().unwrap();
        if self.stream.ctx.rates.is_none() || pass.samples != 1 || pass.multiview.is_some() {
            return rate == ShadingRate::Full;
        }
        self.op(Draw::Rate(rate));
        true
    }

    pub fn set_stencil_reference(&mut self, v: u32) {
        self.op(Draw::Stencil(v));
    }
    pub fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        if !vertices.is_empty() && !instances.is_empty() {
            self.op(Draw::Direct(vertices, instances));
        }
    }
    pub fn draw_indexed(&mut self, indices: Range<u32>, base: i32, instances: Range<u32>) {
        if !indices.is_empty() && !instances.is_empty() {
            self.op(Draw::Indexed(indices, base, instances));
        }
    }
    pub fn draw_mesh_tasks(&mut self, x: u32, y: u32, z: u32) {
        self.op(Draw::Mesh([x, y, z]));
    }
    pub fn draw_indirect(&mut self, b: &Buffer, offset: u64) {
        self.indirect(b, offset, Kind::Direct, 16);
    }
    pub fn draw_indexed_indirect(&mut self, b: &Buffer, offset: u64) {
        self.indirect(b, offset, Kind::Indexed, 20);
    }
    pub fn draw_mesh_tasks_indirect(&mut self, b: &Buffer, offset: u64) {
        self.indirect(b, offset, Kind::Mesh, 12);
    }
    fn indirect(&mut self, b: &Buffer, offset: u64, kind: Kind, bytes: u64) {
        indirect(&self.stream.ctx, b, offset, bytes);
        self.op(Draw::Indirect(b.clone(), offset, kind));
    }
}
impl Drop for RenderPass<'_> {
    fn drop(&mut self) {
        if let Some(pass) = self.pass.take() {
            self.stream.list.lock().push(Command::Render(pass));
        }
    }
}

fn attachment(view: &TextureView, usage: Tu) -> driver::Attachment<'_, dyn driver::DynTextureView> {
    driver::Attachment { view: &*view.0.raw, usage }
}
fn ops<V: Copy + Default>(op: Option<Operations<V>>, present: bool) -> (driver::AttachmentOps, V) {
    use driver::AttachmentOps as A;
    let mut clear = V::default();
    let Some(op) = op else {
        let keep = if present { A::LOAD | A::STORE } else { A::LOAD_DONT_CARE | A::STORE_DISCARD };
        return (keep, clear);
    };
    let load = match op.load {
        LoadOp::Clear(value) => {
            clear = value;
            A::LOAD_CLEAR
        }
        LoadOp::Load => A::LOAD,
        LoadOp::DontCare(_) => A::LOAD_DONT_CARE,
    };
    let store = if op.store == StoreOp::Store { A::STORE } else { A::STORE_DISCARD };
    (load | store, clear)
}

impl<'a> Batch<'a> {
    pub(super) fn render(&mut self, pass: &'a Render) -> Result<(), driver::DeviceError> {
        let mut uses = Uses::default();
        for op in &pass.ops {
            match op {
                Draw::Bind(Bind { group: Some(g), .. }) => uses.group(&g.0),
                Draw::Vertex(_, b) => uses.buffer(&b.buffer, Bu::VERTEX),
                Draw::Index(b, _) => uses.buffer(&b.buffer, Bu::INDEX),
                Draw::Indirect(buffer, ..) => uses.buffer(buffer, Bu::INDIRECT),
                _ => {}
            }
        }
        let colors = pass
            .colors
            .iter()
            .map(|c| {
                c.as_ref().map(|c| {
                    uses.view(&c.view, Tu::COLOR_TARGET, c.slice.is_none() && !matches!(c.ops.load, LoadOp::Load));
                    let resolve_target = c.resolve.as_ref().map(|v| {
                        uses.view(v, Tu::COLOR_TARGET, true);
                        attachment(v, Tu::COLOR_TARGET)
                    });
                    let (ops, clear_value) = ops(Some(c.ops), true);
                    driver::ColorAttachment {
                        target: attachment(&c.view, Tu::COLOR_TARGET),
                        depth_slice: c.slice,
                        resolve_target,
                        ops,
                        clear_value,
                    }
                })
            })
            .collect::<SmallVec<[_; 4]>>();
        let depth_stencil_attachment = pass.depth.as_ref().map(|d| {
            let format = d.view.0.format;
            let mut usage = Tu::empty();
            if format.has_depth_aspect() {
                usage |= if d.depth.is_some() { Tu::DEPTH_WRITE } else { Tu::DEPTH_READ };
            }
            if format.has_stencil_aspect() {
                usage |= if d.stencil.is_some() { Tu::STENCIL_WRITE } else { Tu::STENCIL_READ };
            }
            let full = (!format.has_depth_aspect() || d.depth.is_some_and(|op| !matches!(op.load, LoadOp::Load)))
                && (!format.has_stencil_aspect() || d.stencil.is_some_and(|op| !matches!(op.load, LoadOp::Load)));
            uses.view(&d.view, usage, full || d.view.texture().usage().contains(TextureUsages::TRANSIENT_ATTACHMENT));
            let (depth_ops, depth_clear) = ops(d.depth, format.has_depth_aspect());
            let (stencil_ops, stencil_clear) = ops(d.stencil, format.has_stencil_aspect());
            driver::DepthStencilAttachment {
                target: attachment(&d.view, usage),
                depth_ops,
                stencil_ops,
                depth_read_only: d.depth.is_none(),
                stencil_read_only: d.stencil.is_none(),
                clear_value: (depth_clear, stencil_clear),
            }
        });
        uses.transition(self);
        let desc = driver::RenderPassDescriptor {
            label: pass.label.as_deref(),
            extent: pass.extent,
            sample_count: pass.samples,
            color_attachments: &colors,
            depth_stencil_attachment,
            multiview_mask: pass.multiview,
            timestamp_writes: pass.times.as_ref().map(|t| t.prepare(self)),
            occlusion_query_set: None,
        };
        let mut state = Tables::default();
        let mut program = None;
        let mut vertices = 0u32;
        let mut indices = None;
        let mut rate = ShadingRate::Full;
        let set_rate = |raw: &dyn driver::DynCommandEncoder, rate: ShadingRate| -> () {
            #[cfg(windows)]
            if let Some(dx) = raw.as_any().downcast_ref::<driver::dx12::CommandEncoder>() {
                // SAFETY: set_shading_rate validated the sample count and support.
                // Only the open render pass below calls this closure.
                unsafe { dx.set_fragment_size(rate.pixels()) };
                return;
            }
            let _ = (raw, rate);
            unreachable!("driver advertised unsupported shading rates");
        };
        // SAFETY: the pass owns the validated attachments, referenced
        // resources and compiled programs. All transitions precede the pass.
        unsafe {
            self.raw.begin_render_pass(&desc)?;
            for op in &pass.ops {
                match op {
                    Draw::Pipeline(p) => {
                        state.pipeline(&p.0.layout, p.0.used);
                        program = Some(&p.0);
                        self.raw.set_render_pipeline(&**p.0.raw.as_ref().unwrap());
                    }
                    Draw::Bind(b) => state.set(b),
                    Draw::Vertex(slot, b) => {
                        vertices |= 1u32 << slot;
                        self.raw.set_vertex_buffer(*slot, b.native());
                    }
                    Draw::Index(b, format) => {
                        indices = Some(b.size / u64::from(format.byte_size()));
                        self.raw.set_index_buffer(b.native(), *format);
                    }
                    Draw::Scissor(r) => self.raw.set_scissor_rect(r),
                    Draw::Viewport(r, range) => self.raw.set_viewport(r, range.clone()),
                    Draw::Blend(c) => self.raw.set_blend_constants(c),
                    Draw::Stencil(n) => self.raw.set_stencil_reference(*n),
                    Draw::Rate(next) => {
                        if *next != rate {
                            set_rate(&*self.raw, *next);
                            rate = *next;
                        }
                    }
                    _ => {
                        let p = program.expect("a render pipeline is required");
                        assert_eq!(vertices & p.vertices, p.vertices, "missing vertex buffer");
                        assert_eq!(p.mesh, matches!(op, Draw::Mesh(_) | Draw::Indirect(_, _, Kind::Mesh)));
                        state.apply(self, None);
                        match op {
                            Draw::Direct(v, i) => self.raw.draw(v.start, v.end - v.start, i.start, i.end - i.start),
                            Draw::Indexed(v, base, i) => {
                                assert!(indices.is_some_and(|limit| u64::from(v.end) <= limit), "index buffer overrun");
                                self.raw.draw_indexed(v.start, v.end - v.start, *base, i.start, i.end - i.start);
                            }
                            Draw::Mesh([x, y, z]) => self.raw.draw_mesh_tasks(*x, *y, *z),
                            Draw::Indirect(b, offset, Kind::Direct) => self.raw.draw_indirect(&*b.0.raw, *offset, 1),
                            Draw::Indirect(b, offset, Kind::Mesh) => {
                                self.raw.draw_mesh_tasks_indirect(&*b.0.raw, *offset, 1)
                            }
                            Draw::Indirect(b, offset, Kind::Indexed) => {
                                assert!(indices.is_some(), "missing index buffer");
                                self.raw.draw_indexed_indirect(&*b.0.raw, *offset, 1);
                            }
                            _ => unreachable!(),
                        }
                    }
                }
            }
            if rate != ShadingRate::Full {
                set_rate(&*self.raw, ShadingRate::Full);
            }
            self.raw.end_render_pass();
            self.raw.encode_deferred_multi_draws();
        }
        Ok(())
    }
}
