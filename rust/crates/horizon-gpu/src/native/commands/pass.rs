//! Compute dispatches can depend on the previous dispatch in the same pass.
//! Re-evaluate usage at each dispatch but only rebind changed tables. Render
//! passes use the same table state and aggregate usages before rasterization.
use super::*;
use std::marker::PhantomData;

#[derive(Debug, Default, Clone)]
pub struct ComputePassDescriptor<'a> {
    pub label: Label<'a>,
    pub timestamp_writes: Option<ComputePassTimestampWrites<'a>>,
}

pub struct ComputePass<'encoder> {
    stream: Stream,
    pass: Option<Box<Compute>>,
    borrow: PhantomData<&'encoder mut CommandEncoder>,
}
pub(in crate::native) struct Compute {
    label: Option<Box<str>>,
    times: Option<Times>,
    ops: Vec<Op>,
}
enum Op {
    Pipeline(ComputePipeline),
    Bind(Bind),
    Dispatch([u32; 3]),
    Indirect(Buffer, u64),
}

pub(super) struct Bind {
    pub index: usize,
    pub group: Option<BindGroup>,
    pub offsets: SmallVec<[DynamicOffset; 2]>,
}
impl Bind {
    pub fn new(ctx: &Context, index: u32, group: Option<&BindGroup>, offsets: &[DynamicOffset]) -> Self {
        assert!(index < ctx.limits.max_bind_groups && index < driver::MAX_BIND_GROUPS as u32);
        if let Some(g) = group {
            ctx.check(&g.0.raw.ctx);
            g.0.check(offsets);
        } else {
            assert!(offsets.is_empty());
        }
        Self { index: index as usize, group: group.cloned(), offsets: SmallVec::from_slice(offsets) }
    }
}

pub(super) fn indirect(ctx: &Context, buffer: &Buffer, offset: u64, bytes: u64) {
    ctx.check(&buffer.0.raw.ctx);
    assert!(buffer.usage().contains(BufferUsages::INDIRECT));
    assert!(offset.is_multiple_of(4) && offset.checked_add(bytes).is_some_and(|end| end <= buffer.size()));
}

impl CommandEncoder {
    pub fn begin_compute_pass<'e>(&'e mut self, desc: &ComputePassDescriptor<'_>) -> ComputePass<'e> {
        assert_eq!(Arc::strong_count(&self.stream.list), 1, "finish the current pass");
        let times = desc.timestamp_writes.as_ref().map(|t| Times::new(&self.stream.ctx, t));
        let pass = Compute { label: desc.label.map(Into::into), times, ops: Vec::new() };
        ComputePass { stream: self.stream.clone(), pass: Some(Box::new(pass)), borrow: PhantomData }
    }
}
impl ComputePass<'_> {
    pub fn forget_lifetime(mut self) -> ComputePass<'static> {
        ComputePass { stream: self.stream.clone(), pass: self.pass.take(), borrow: PhantomData }
    }
    fn op(&mut self, op: Op) {
        self.pass.as_mut().unwrap().ops.push(op);
    }
    pub fn set_pipeline(&mut self, pipeline: &ComputePipeline) {
        self.stream.ctx.check(&pipeline.0.layout.0.raw.ctx);
        assert!(pipeline.0.raw.is_some(), "invalid compute pipeline");
        self.op(Op::Pipeline(pipeline.clone()));
    }
    pub fn set_bind_group<'a>(
        &mut self,
        index: u32,
        group: impl Into<Option<&'a BindGroup>>,
        offsets: &[DynamicOffset],
    ) {
        self.op(Op::Bind(Bind::new(&self.stream.ctx, index, group.into(), offsets)));
    }
    pub fn dispatch_workgroups(&mut self, x: u32, y: u32, z: u32) {
        assert!(x.max(y).max(z) <= self.stream.ctx.limits.max_compute_workgroups_per_dimension);
        if x != 0 && y != 0 && z != 0 {
            self.op(Op::Dispatch([x, y, z]));
        }
    }
    pub fn dispatch_workgroups_indirect(&mut self, buffer: &Buffer, offset: u64) {
        indirect(&self.stream.ctx, buffer, offset, 12);
        self.op(Op::Indirect(buffer.clone(), offset));
    }
}
impl Drop for ComputePass<'_> {
    fn drop(&mut self) {
        if let Some(pass) = self.pass.take() {
            self.stream.list.lock().push(Command::Compute(pass));
        }
    }
}

#[derive(Default)]
pub(super) struct Tables<'a> {
    layout: Option<&'a PipelineLayout>,
    bound: [Option<&'a Bind>; driver::MAX_BIND_GROUPS],
    dirty: u32,
    used: u32,
}
impl<'a> Tables<'a> {
    pub fn pipeline(&mut self, layout: &'a PipelineLayout, used: u32) {
        // Groups can outlive a pipeline switch within one pass. A program
        // that skips a slot must ignore whatever was bound there previously.
        if self.layout != Some(layout) || self.used != used {
            self.used = used;
            self.dirty = used;
            self.layout = Some(layout);
        }
    }
    pub fn set(&mut self, b: &'a Bind) {
        let slot = &mut self.bound[b.index];
        if slot.is_some_and(|old| old.group == b.group && old.offsets == b.offsets) {
            return;
        }
        *slot = Some(b);
        self.dirty |= 1 << b.index;
    }
    pub fn apply(&mut self, batch: &mut Batch<'a>, mut uses: Option<&mut Uses<'a>>) {
        let layout = &self.layout.expect("a pipeline is required before a draw or dispatch").0;
        if self.dirty == 0 && uses.is_none() {
            return;
        }
        for (i, spec) in layout.groups.iter().enumerate() {
            if self.used & (1 << i) == 0 {
                continue;
            }
            let spec = spec.as_ref().expect("shader requires a binding table");
            let b = self.bound[i].filter(|b| b.group.is_some()).unwrap_or_else(|| panic!("missing binding table {i}"));
            let group = b.group.as_ref().unwrap();
            if self.dirty & (1 << i) != 0 {
                assert!(
                    spec.compatible(&group.0.layout),
                    "incompatible binding table {i}, expected {:?}, got {:?}",
                    spec.0.entries,
                    group.0.layout.0.entries
                );
                // SAFETY: same-device group, matching layout, checked offsets.
                unsafe {
                    batch.raw.set_bind_group(&*layout.raw, i as u32, &*group.0.raw, &b.offsets);
                }
            }
            #[cfg(target_vendor = "apple")]
            if self.dirty & (1 << i) != 0 {
                for scene in &group.0.scenes {
                    batch.require_ray_meshes(scene);
                }
            }
            if let Some(ref mut uses) = uses {
                uses.group(&group.0);
            }
        }
        self.dirty = 0;
    }
}

#[derive(Default)]
pub(super) struct Uses<'a> {
    buffers: SmallVec<[(&'a Buffer, Bu); 16]>,
    views: SmallVec<[(&'a TextureView, Tu, bool); 16]>,
}
impl<'a> Uses<'a> {
    pub fn buffer(&mut self, buffer: &'a Buffer, usage: Bu) {
        if let Some((_, current)) = self.buffers.iter_mut().find(|(b, _)| *b == buffer) {
            assert!(*current == usage || Bu::INCLUSIVE.contains(*current | usage), "buffer read/write conflict");
            *current |= usage;
        } else {
            self.buffers.push((buffer, usage));
        }
    }
    pub fn view(&mut self, view: &'a TextureView, usage: Tu, overwrites: bool) {
        let a = &view.0;
        for (previous, current, full) in &mut self.views {
            let b = &previous.0;
            if a.texture != b.texture {
                continue;
            }
            if a.range == b.range {
                assert!(*current == usage || Tu::INCLUSIVE.contains(*current | usage), "texture read/write conflict");
                *current |= usage;
                *full &= overwrites;
                return;
            }
            if *current == usage && Tu::INCLUSIVE.contains(usage) {
                continue;
            }
            let (a, b) = (a.range, b.range);
            assert!(
                a.base_mip_level >= b.base_mip_level + b.mip_level_count.unwrap()
                    || b.base_mip_level >= a.base_mip_level + a.mip_level_count.unwrap()
                    || a.base_array_layer >= b.base_array_layer + b.array_layer_count.unwrap()
                    || b.base_array_layer >= a.base_array_layer + a.array_layer_count.unwrap(),
                "overlapping texture bindings"
            );
        }
        self.views.push((view, usage, overwrites));
    }
    pub fn group(&mut self, group: &'a Table) {
        for (buffer, usage) in &group.buffers {
            self.buffer(buffer, *usage);
        }
        for (view, usage) in &group.views {
            self.view(view, *usage, false);
        }
    }
    pub fn transition(&mut self, batch: &mut Batch<'a>) {
        for (buffer, usage) in self.buffers.drain(..) {
            batch.buffer(buffer, usage, false);
        }
        for (view, usage, full) in self.views.drain(..) {
            batch.use_image(&view.0.texture, view.0.range, usage, full);
        }
        batch.flush();
    }
}

impl<'a> Batch<'a> {
    fn initialize(&mut self, buffer: &'a Buffer) {
        if buffer.0.state.load(Ordering::Relaxed) == 0 {
            self.buffer(buffer, Bu::COPY_DST, false);
        }
    }

    pub(super) fn compute(&mut self, pass: &'a Compute) {
        // Metal fills use a blit encoder. Never open one in a compute pass.
        for op in &pass.ops {
            match op {
                Op::Bind(Bind { group: Some(group), .. }) => {
                    for (buffer, _) in &group.0.buffers {
                        self.initialize(buffer);
                    }
                    // A first read may need a blit encoder on Metal, or a
                    // render pass for multisampled and depth allocations.
                    // Neither can be nested inside an open compute encoder.
                    for (view, usage) in &group.0.views {
                        let image = &view.0.texture.0;
                        if cfg!(target_vendor = "apple") || image.samples > 1 || image.format.is_depth_stencil_format()
                        {
                            let r = view.0.range;
                            let new =
                                (r.base_array_layer..r.base_array_layer + r.array_layer_count.unwrap()).any(|layer| {
                                    (r.base_mip_level..r.base_mip_level + r.mip_level_count.unwrap()).any(|level| {
                                        image.state(level, layer).load(Ordering::Relaxed) == Tu::UNINITIALIZED.bits()
                                    })
                                });
                            if new {
                                self.texture(&view.0.texture, r, *usage);
                            }
                        }
                    }
                }
                Op::Indirect(buffer, _) => self.initialize(buffer),
                _ => {}
            }
        }
        self.flush();
        let mut state = Tables::default();
        let mut uses = Uses::default();
        let desc = driver::ComputePassDescriptor {
            label: pass.label.as_deref(),
            timestamp_writes: pass.times.as_ref().map(|t| t.prepare(self)),
        };
        // SAFETY: the pass and all its inputs live through completion. Every
        // dispatch checks its signature and applies transitions in queue order.
        unsafe {
            self.raw.begin_compute_pass(&desc);
            for op in &pass.ops {
                match op {
                    Op::Pipeline(p) => {
                        state.pipeline(&p.0.layout, p.0.used);
                        self.raw.set_compute_pipeline(&**p.0.raw.as_ref().unwrap());
                    }
                    Op::Bind(b) => state.set(b),
                    Op::Dispatch(count) => {
                        state.apply(self, Some(&mut uses));
                        uses.transition(self);
                        self.raw.dispatch_workgroups(*count);
                    }
                    Op::Indirect(buffer, offset) => {
                        state.apply(self, Some(&mut uses));
                        uses.buffer(buffer, Bu::INDIRECT);
                        uses.transition(self);
                        self.raw.dispatch_workgroups_indirect(&*buffer.0.raw, *offset);
                    }
                }
            }
            self.raw.end_compute_pass();
        }
    }
}
