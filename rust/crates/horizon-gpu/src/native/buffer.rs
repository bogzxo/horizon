use super::*;
use parking_lot::{MappedMutexGuard, MutexGuard};
use std::{
    ops::{Bound, Range, RangeBounds},
    sync::atomic::{AtomicU16, AtomicU64, Ordering},
};

handle!(Buffer, Allocation);
pub(super) struct Allocation {
    pub raw: Owned<dyn driver::DynBuffer>,
    pub usage: BufferUsages,
    pub size: u64,
    pub capacity: u64,
    pub state: AtomicU16,
    pub last_use: AtomicU64,
    runtime: Weak<Runtime>,
    map: Mutex<Mapping>,
}

#[derive(Debug, thiserror::Error)]
#[error("GPU buffer is unavailable for mapping")]
pub struct BufferAsyncError;

enum Mapping {
    Idle,
    Pending(Arc<()>),
    Ready { pointer: std::ptr::NonNull<u8>, range: Range<u64>, mode: MapMode, coherent: bool },
}
// SAFETY: only the owner of the map lock can dereference the pointer. It is
// live until unmap under the same lock. No command can use a mapped buffer.
unsafe impl Send for Mapping {}

pub(super) struct MapRequest {
    pub after: u64,
    buffer: Buffer,
    token: Arc<()>,
    range: Range<u64>,
    mode: MapMode,
    callback: Box<dyn FnOnce(Result<(), BufferAsyncError>) + Send>,
}

impl MapRequest {
    pub fn complete(self, available: bool) {
        let allocation = &self.buffer.0;
        let mut map = allocation.map.lock();
        let ours = matches!(&*map, Mapping::Pending(token) if Arc::ptr_eq(token, &self.token));
        let result = if ours && available {
            allocation.begin_map(&mut map, self.range, self.mode, false)
        } else {
            Err(BufferAsyncError)
        };
        if ours && result.is_err() {
            *map = Mapping::Idle;
        }
        drop(map);
        (self.callback)(result);
    }
}

impl Allocation {
    fn begin_map(
        &self,
        map: &mut Mapping,
        range: Range<u64>,
        mode: MapMode,
        initialize: bool,
    ) -> Result<(), BufferAsyncError> {
        let device = &self.raw.ctx.device;
        // SAFETY: the queue completed the last use. The map lock guards both
        // the pointer and cancellation. Map the allocation from zero so the
        // range alignment of a caller never leaks through to the driver.
        let mapped = unsafe { device.map_buffer(&*self.raw, 0..self.capacity) }.map_err(|_| BufferAsyncError)?;
        if initialize {
            // SAFETY: an exclusive first mapping covers the entire allocation.
            unsafe {
                mapped.ptr.as_ptr().write_bytes(0, self.capacity as usize);
            }
        } else if mode == MapMode::Read && !mapped.is_coherent {
            // SAFETY: the CPU is about to read only the completed, mapped range.
            unsafe {
                device.invalidate_mapped_ranges(&*self.raw, std::slice::from_ref(&range));
            }
        }
        *map = Mapping::Ready { pointer: mapped.ptr, range, mode, coherent: mapped.is_coherent };
        Ok(())
    }

    fn finish_map(&self, map: &mut Mapping) {
        if let Mapping::Ready { range, mode, coherent, .. } = std::mem::replace(map, Mapping::Idle) {
            // SAFETY: all views released their map guard before we acquired it.
            unsafe {
                if mode == MapMode::Write && !coherent {
                    self.raw.ctx.device.flush_mapped_ranges(&*self.raw, &[range]);
                }
                self.raw.ctx.device.unmap_buffer(&*self.raw);
            }
            self.state
                .store(if mode == MapMode::Write { Bu::MAP_WRITE } else { Bu::MAP_READ }.bits(), Ordering::Relaxed);
        }
    }
    pub fn available(&self) -> bool {
        self.map.try_lock().is_some_and(|m| matches!(*m, Mapping::Idle))
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        self.finish_map(&mut self.map.lock());
    }
}

fn buffer_flags(usage: BufferUsages) -> Bu {
    use BufferUsages as U;
    let mut flags = Bu::empty();
    for (intent, use_as) in [
        (U::MAP_WRITE, Bu::MAP_WRITE),
        (U::MAP_READ, Bu::MAP_READ),
        (U::COPY_SRC, Bu::COPY_SRC),
        (U::COPY_DST, Bu::COPY_DST),
        (U::VERTEX, Bu::VERTEX),
        (U::INDEX, Bu::INDEX),
        (U::INDIRECT, Bu::INDIRECT),
        (U::UNIFORM, Bu::UNIFORM),
        (U::STORAGE, Bu::STORAGE_READ_ONLY | Bu::STORAGE_READ_WRITE),
        (U::QUERY_RESOLVE, Bu::QUERY_RESOLVE | Bu::COPY_DST),
        (U::BLAS_INPUT, Bu::BOTTOM_LEVEL_ACCELERATION_STRUCTURE_INPUT),
        (U::TLAS_INPUT, Bu::TOP_LEVEL_ACCELERATION_STRUCTURE_INPUT),
    ] {
        if usage.contains(intent) {
            flags |= use_as;
        }
    }
    flags
}

impl Device {
    pub fn create_buffer(&self, desc: &BufferDescriptor<'_>) -> Buffer {
        self.allocate(desc, Bu::empty())
    }
    pub(super) fn allocate(&self, desc: &BufferDescriptor<'_>, internal: Bu) -> Buffer {
        let size = desc.size;
        let usage = desc.usage;
        let ctx = &self.0.ctx;
        assert!(size <= ctx.limits.max_buffer_size && size <= isize::MAX as u64, "buffer exceeds device limit");
        let upload = usage.contains(BufferUsages::MAP_WRITE) || desc.mapped_at_creation;
        assert!(
            !upload || (usage - BufferUsages::COPY_SRC - BufferUsages::MAP_WRITE).is_empty(),
            "only upload buffers support a write mapping"
        );
        assert!(
            !usage.contains(BufferUsages::MAP_READ)
                || (usage - BufferUsages::COPY_DST - BufferUsages::MAP_READ).is_empty(),
            "only readback buffers support a read mapping"
        );
        let flags = if upload { Bu::MAP_WRITE | Bu::COPY_SRC } else { buffer_flags(usage) | Bu::COPY_DST | internal };
        let capacity = size.max(4).next_multiple_of(4);
        let native = driver::BufferDescriptor {
            label: desc.label,
            size: capacity,
            usage: flags,
            memory_flags: driver::MemoryFlags::empty(),
        };
        // SAFETY: the size and mapping class have been checked. Access in
        // commands is restricted to the original logical range.
        let (object, _) = unsafe { ctx.device.create_buffer(&native) }
            .unwrap_or_else(|e| panic!("Cannot create {:?} ({size} bytes): {e}", desc.label));
        let allocation = Allocation {
            raw: owned!(ctx, object, destroy_buffer),
            usage,
            size,
            capacity,
            state: AtomicU16::new(0),
            last_use: AtomicU64::new(0),
            runtime: Arc::downgrade(&self.0),
            map: Mutex::new(Mapping::Idle),
        };
        if desc.mapped_at_creation && !ctx.errors.gone() {
            allocation
                .begin_map(&mut allocation.map.lock(), 0..size, MapMode::Write, true)
                .expect("map new upload buffer");
        }
        Buffer(Arc::new(allocation))
    }
}

#[derive(Debug)]
pub struct BufferView<'a>(MappedMutexGuard<'a, [u8]>);
impl Deref for BufferView<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl AsRef<[u8]> for BufferView<'_> {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
pub type BufferViewMut<'a> = MappedMutexGuard<'a, [u8]>;

#[derive(Clone, Copy, Debug)]
pub struct BufferSlice<'a> {
    buffer: &'a Buffer,
    offset: u64,
    size: u64,
}

fn bounded(range: impl RangeBounds<u64>, limit: u64) -> Range<u64> {
    let start = match range.start_bound() {
        Bound::Unbounded => 0,
        Bound::Included(&n) => n,
        Bound::Excluded(&n) => n.checked_add(1).expect("range start overflow"),
    };
    let end = match range.end_bound() {
        Bound::Unbounded => limit,
        Bound::Excluded(&n) => n,
        Bound::Included(&n) => n.checked_add(1).expect("range end overflow"),
    };
    assert!(start <= end && end <= limit, "buffer range {start}..{end} exceeds {limit}");
    start..end
}

impl Buffer {
    pub(super) fn remap_upload(&self) {
        let mut map = self.0.map.lock();
        assert!(self.usage().contains(BufferUsages::MAP_WRITE) && matches!(*map, Mapping::Idle));
        self.0.begin_map(&mut map, 0..self.size(), MapMode::Write, false).expect("recycle upload page");
    }
    pub fn size(&self) -> u64 {
        self.0.size
    }
    pub fn usage(&self) -> BufferUsages {
        self.0.usage
    }
    pub fn slice(&self, range: impl RangeBounds<u64>) -> BufferSlice<'_> {
        let r = bounded(range, self.size());
        BufferSlice { buffer: self, offset: r.start, size: r.end - r.start }
    }
    pub fn map_async(
        &self,
        mode: MapMode,
        range: impl RangeBounds<u64>,
        callback: impl FnOnce(Result<(), BufferAsyncError>) + Send + 'static,
    ) {
        self.slice(range).map_async(mode, callback);
    }
    pub fn get_mapped_range(&self, range: impl RangeBounds<u64>) -> Result<BufferView<'_>, BufferAsyncError> {
        self.slice(range).get_mapped_range()
    }
    pub fn get_mapped_range_mut(&self, range: impl RangeBounds<u64>) -> Result<BufferViewMut<'_>, BufferAsyncError> {
        self.slice(range).get_mapped_range_mut()
    }
    pub fn unmap(&self) {
        self.0.finish_map(&mut self.0.map.try_lock().expect("a mapped view still exists"));
    }
    pub(super) fn check(&self, ctx: &Context, usage: BufferUsages, offset: u64, bytes: u64) {
        ctx.check(&self.0.raw.ctx);
        assert!(self.usage().contains(usage), "missing buffer usage {usage:?}");
        assert!(offset <= self.size() && bytes <= self.size() - offset, "buffer access out of range");
    }
}

impl<'a> BufferSlice<'a> {
    pub fn buffer(&self) -> &'a Buffer {
        self.buffer
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn map_async(&self, mode: MapMode, callback: impl FnOnce(Result<(), BufferAsyncError>) + Send + 'static) {
        let a = &self.buffer.0;
        let usage = match mode {
            MapMode::Read => BufferUsages::MAP_READ,
            MapMode::Write => BufferUsages::MAP_WRITE,
        };
        let Some(runtime) = a.runtime.upgrade() else {
            return callback(Err(BufferAsyncError));
        };
        let mut state = runtime.state.lock();
        let mut map = a.map.try_lock();
        if !a.usage.contains(usage) || !matches!(map.as_deref(), Some(Mapping::Idle)) || a.raw.ctx.errors.gone() {
            drop(map);
            drop(state);
            return callback(Err(BufferAsyncError));
        }
        let token = Arc::new(());
        **map.as_mut().unwrap() = Mapping::Pending(token.clone());
        state.maps.push(MapRequest {
            after: a.last_use.load(Ordering::Relaxed),
            buffer: self.buffer.clone(),
            token,
            range: self.offset..self.offset + self.size,
            mode,
            callback: Box::new(callback),
        });
    }

    fn view(&self, write: bool) -> Result<MappedMutexGuard<'a, [u8]>, BufferAsyncError> {
        let guard = self.buffer.0.map.try_lock().ok_or(BufferAsyncError)?;
        MutexGuard::try_map(guard, |map| {
            let Mapping::Ready { range, mode, pointer, .. } = map else { return None };
            if (write && *mode != MapMode::Write) || self.offset < range.start || self.offset + self.size > range.end {
                return None;
            }
            // SAFETY: the checked subrange belongs to the live mapping. The
            // returned guard grants exclusive access and prevents unmapping.
            Some(unsafe {
                std::slice::from_raw_parts_mut(pointer.as_ptr().add(self.offset as usize), self.size as usize)
            })
        })
        .map_err(|_| BufferAsyncError)
    }
    pub fn get_mapped_range(&self) -> Result<BufferView<'a>, BufferAsyncError> {
        self.view(false).map(BufferView)
    }
    pub fn get_mapped_range_mut(&self) -> Result<BufferViewMut<'a>, BufferAsyncError> {
        self.view(true)
    }
}
