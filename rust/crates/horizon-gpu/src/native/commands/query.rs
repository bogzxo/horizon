//! Timestamp recording. Reset only the slots about to be overwritten. A
//! resolve never waits on an unwritten Vulkan query, even in a sparse range.
use super::*;
use std::{ops::Range, sync::atomic::AtomicBool};
handle!(QuerySet, Queries);

pub(crate) struct Queries {
    raw: Owned<dyn driver::DynQuerySet>,
    written: Box<[AtomicBool]>,
}

#[derive(Clone, Debug)]
pub struct PassTimestampWrites<'a> {
    pub query_set: &'a QuerySet,
    pub beginning_of_pass_write_index: Option<u32>,
    pub end_of_pass_write_index: Option<u32>,
}
pub type ComputePassTimestampWrites<'a> = PassTimestampWrites<'a>;
pub type RenderPassTimestampWrites<'a> = PassTimestampWrites<'a>;

pub(super) struct Times {
    set: QuerySet,
    start: Option<u32>,
    end: Option<u32>,
}
impl Times {
    pub fn new(ctx: &Context, desc: &PassTimestampWrites<'_>) -> Self {
        let set = desc.query_set;
        ctx.check(&set.0.raw.ctx);
        let start = desc.beginning_of_pass_write_index;
        let end = desc.end_of_pass_write_index;
        assert_ne!(start, end);
        assert!(start.into_iter().chain(end).all(|i| i < set.count()));
        Self { set: set.clone(), start, end }
    }
    pub fn prepare(&self, batch: &mut Batch<'_>) -> driver::PassTimestampWrites<'_, dyn driver::DynQuerySet> {
        for i in self.start.into_iter().chain(self.end) {
            batch.reset(&self.set, i);
        }
        driver::PassTimestampWrites {
            query_set: &*self.set.0.raw,
            beginning_of_pass_write_index: self.start,
            end_of_pass_write_index: self.end,
        }
    }
}
impl Device {
    pub fn create_query_set(&self, desc: &QuerySetDescriptor<'_>) -> QuerySet {
        let ctx = &self.0.ctx;
        assert!(ctx.features.contains(Features::TIMESTAMP_QUERY));
        assert!(matches!(desc.ty, QueryType::Timestamp));
        assert!((1..=types::QUERY_SET_MAX_QUERIES).contains(&desc.count));
        // SAFETY: timestamp support is enabled and the count is in range.
        let raw = unsafe { ctx.device.create_query_set(desc) }.expect("create GPU timestamps");
        QuerySet(Arc::new(Queries {
            raw: owned!(ctx, raw, destroy_query_set),
            written: (0..desc.count).map(|_| AtomicBool::new(false)).collect(),
        }))
    }
}
impl QuerySet {
    pub fn count(&self) -> u32 {
        self.0.written.len() as u32
    }
    pub fn ty(&self) -> QueryType {
        QueryType::Timestamp
    }
}

impl CommandEncoder {
    pub fn write_timestamp(&mut self, set: &QuerySet, index: u32) {
        self.stream.ctx.check(&set.0.raw.ctx);
        assert!(self.stream.ctx.features.contains(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS));
        assert!(index < set.count());
        self.push(Command::Time(set.clone(), index));
    }
    pub fn resolve_query_set(&mut self, set: &QuerySet, range: Range<u32>, dst: &Buffer, offset: u64) {
        self.stream.ctx.check(&set.0.raw.ctx);
        self.stream.ctx.check(&dst.0.raw.ctx);
        assert!(!range.is_empty() && range.end <= set.count());
        assert!(dst.usage().contains(BufferUsages::QUERY_RESOLVE));
        assert!(
            offset.is_multiple_of(QUERY_RESOLVE_BUFFER_ALIGNMENT)
                && offset.checked_add(8 * range.len() as u64).is_some_and(|end| end <= dst.size())
        );
        self.push(Command::Resolve(set.clone(), range, dst.clone(), offset));
    }
}
impl<'a> Batch<'a> {
    fn reset(&mut self, set: &QuerySet, index: u32) {
        set.0.written[index as usize].store(true, Ordering::Relaxed);
        // SAFETY: only the submission thread updates these slots. This call
        // is made before the pass begins or between passes.
        unsafe {
            self.raw.reset_queries(&*set.0.raw, index..index + 1);
        }
    }
    pub(super) fn timestamp(&mut self, set: &QuerySet, index: u32) {
        self.reset(set, index);
        // SAFETY: this slot was just reset and lies in the set.
        unsafe {
            self.raw.write_timestamp(&*set.0.raw, index);
        }
    }
    pub(super) fn resolve(&mut self, set: &QuerySet, range: Range<u32>, dst: &'a Buffer, offset: u64) {
        self.buffer(dst, Bu::COPY_DST, range.len() as u64 * 8 == dst.size());
        self.flush();
        let mut i = range.start;
        while i < range.end {
            let valid = set.0.written[i as usize].load(Ordering::Relaxed);
            let start = i;
            i += 1;
            while i < range.end && set.0.written[i as usize].load(Ordering::Relaxed) == valid {
                i += 1;
            }
            let pos = offset + 8 * u64::from(start - range.start);
            // SAFETY: all bytes are in the checked destination range. Only
            // slots written earlier on this timeline are copied.
            unsafe {
                if valid {
                    self.raw.copy_query_results(&*set.0.raw, start..i, &*dst.0.raw, pos, BufferSize::new(8).unwrap());
                } else {
                    self.raw.clear_buffer(&*dst.0.raw, pos..pos + 8 * u64::from(i - start));
                }
            }
        }
    }
}
