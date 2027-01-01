use super::*;
use smallvec::SmallVec;
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

mod upload;
use upload::Uploads;

/// A position on a particular queue. Waiting on another device is an error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SubmissionIndex {
    timeline: u64,
    serial: u64,
}

/// Cumulative counters. Read two snapshots to measure a region without enabling a profiler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueStats {
    pub submissions: u64,
    pub completed: u64,
    pub upload_bytes: u64,
    pub upload_pages: u64,
    pub encoders: u64,
    pub buffer_barriers: u64,
    pub texture_barriers: u64,
    pub ray_mesh_builds: u64,
    pub ray_scene_builds: u64,
    pub ray_scene_updates: u64,
}

static NEXT_TIMELINE: AtomicU64 = AtomicU64::new(1);
type Encoder = Box<dyn driver::DynCommandEncoder>;

struct Flight {
    serial: u64,
    native: Box<dyn driver::DynCommandBuffer>,
    encoder: Encoder,
    _clears: Vec<Owned<dyn driver::DynTextureView>>,
    _work: SmallVec<[CommandBuffer; 2]>,
    pages: Vec<Buffer>,
}

pub(super) struct Timeline {
    id: u64,
    stats: QueueStats,
    flights: VecDeque<Flight>,
    encoders: Vec<Encoder>,
    uploads: Uploads,
    pub maps: Vec<MapRequest>,
    pub until_present: PresentationInputs,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            id: NEXT_TIMELINE.fetch_add(1, Ordering::Relaxed),
            stats: QueueStats::default(),
            flights: VecDeque::new(),
            encoders: Vec::new(),
            uploads: Uploads::default(),
            maps: Vec::new(),
            until_present: PresentationInputs::default(),
        }
    }
}

impl Timeline {
    fn complete(&mut self, ctx: &Context) -> Result<Vec<MapRequest>, driver::DeviceError> {
        // SAFETY: the device owns this fence and only this queue advances it.
        let completed = unsafe { ctx.device.get_fence_value(ctx.fence()) }?;
        self.retire(completed);
        let mut ready = Vec::new();
        if !self.maps.is_empty() {
            let mut i = 0;
            while i < self.maps.len() {
                if self.maps[i].after <= completed || ctx.errors.gone() {
                    ready.push(self.maps.swap_remove(i));
                } else {
                    i += 1;
                }
            }
        }
        Ok(ready)
    }

    fn retire(&mut self, completed: u64) {
        self.stats.completed = completed.min(self.stats.submissions);
        while self.flights.front().is_some_and(|flight| flight.serial <= completed) {
            let mut flight = self.flights.pop_front().unwrap();
            // SAFETY: every command from this encoder has retired. Hand the
            // entire set back together before reusing the native allocator.
            unsafe {
                flight.encoder.reset_all(vec![flight.native]);
            }
            if self.encoders.len() < 24 {
                self.encoders.push(flight.encoder);
            }
            self.uploads.recycle(flight.pages);
        }
    }

    fn fire(
        &mut self,
        ctx: &Context,
        commands: impl IntoIterator<Item = CommandBuffer>,
    ) -> Result<SubmissionIndex, driver::DeviceError> {
        let serial = self.stats.submissions + 1;
        let mut work = SmallVec::<[CommandBuffer; 2]>::new();
        let pages = self.uploads.seal(&mut work, &mut self.stats);
        work.extend(commands);
        for list in &work {
            ctx.check(&list.ctx);
        }
        let mut encoder = if let Some(recycled) = self.encoders.pop() {
            recycled
        } else {
            self.stats.encoders += 1;
            // SAFETY: the encoder and queue come from this device.
            unsafe {
                ctx.device.create_command_encoder(&driver::CommandEncoderDescriptor {
                    label: Some("Horizon"),
                    queue: &*ctx.queue,
                })
            }?
        };
        // SAFETY: this is a fresh encoder or one reset after completion.
        unsafe {
            encoder.begin_encoding(Some("Horizon"))?;
        }
        #[cfg(target_vendor = "apple")]
        let ray_dependencies;
        let clears;
        let leases = {
            let mut batch = Batch {
                ctx,
                raw: &mut *encoder,
                serial,
                until_present: &mut self.until_present,
                frames: SmallVec::new(),
                clears: Vec::new(),
                buffers: SmallVec::new(),
                stats: &mut self.stats,
                #[cfg(target_vendor = "apple")]
                ray_dependencies: Vec::new(),
            };
            for list in &work {
                if let Err(error) = batch.execute(&list.commands) {
                    // SAFETY: recording began above, and nothing has been submitted.
                    unsafe {
                        batch.raw.discard_encoding();
                    }
                    return Err(error);
                }
            }
            batch.flush();
            batch.present();
            clears = batch.clears;
            #[cfg(target_vendor = "apple")]
            {
                ray_dependencies = batch.ray_dependencies;
            }
            batch
                .frames
                .into_iter()
                .filter_map(|frame| match &frame.0.storage {
                    Storage::Surface(lease) => Some(lease.clone()),
                    _ => None,
                })
                .collect::<SmallVec<[_; 2]>>()
        };
        // SAFETY: recording is complete and every used drawable is held until
        // submit returns. Flight retains all commands and resources to the fence.
        let native = unsafe { encoder.end_encoding()? };
        #[cfg(target_vendor = "apple")]
        if !ray_dependencies.is_empty() {
            let meshes = ray_dependencies.iter().flat_map(RayScene::dependencies).collect::<Vec<_>>();
            // SAFETY: the recorder and completed command buffer belong to this
            // device. Every referenced mesh stays alive in the same Flight.
            unsafe {
                encoder.set_acceleration_structure_dependencies(std::slice::from_ref(&native), &meshes);
            }
        }
        let guards = leases.iter().map(|lease| lease.raw.read()).collect::<SmallVec<[_; 2]>>();
        let frames = guards.iter().map(|g| g.as_deref().unwrap()).collect::<SmallVec<[_; 2]>>();
        // SAFETY: every command, presentable image and fence belongs to this
        // queue. Guards cover submission and Flight retains the work to retirement.
        unsafe {
            ctx.queue.submit(&[&*native], &frames, (ctx.fence(), serial))?;
        }
        self.stats.submissions = serial;
        self.flights.push_back(Flight { serial, native, encoder, _clears: clears, _work: work, pages });
        Ok(SubmissionIndex { timeline: self.id, serial })
    }
}

impl Queue {
    pub fn stats(&self) -> QueueStats {
        self.0.state.lock().stats
    }
    pub fn submit(&self, commands: impl IntoIterator<Item = CommandBuffer>) -> Option<SubmissionIndex> {
        let ctx = &self.0.ctx;
        if ctx.errors.gone() {
            return None;
        }
        let mut state = self.0.state.lock();
        let ready = state.complete(ctx);
        let result = state.fire(ctx, commands);
        drop(state);
        self.0.dispatch(ready);
        match result {
            Ok(index) => Some(index),
            Err(error) => {
                // The failed recording may have advanced resource states. The
                // device must be replaced before accepting another submission.
                ctx.errors.lost(DeviceLostReason::Unknown, error.to_string());
                None
            }
        }
    }
}

impl Runtime {
    fn dispatch(&self, ready: Result<Vec<MapRequest>, driver::DeviceError>) {
        match ready {
            Ok(maps) => {
                for map in maps {
                    map.complete(!self.ctx.errors.gone());
                }
            }
            Err(e) => self.ctx.errors.driver(e),
        }
    }

    pub(super) fn poll(&self, how: PollType) -> Result<PollStatus, PollError> {
        let mut state = self.state.lock();
        let latest = state.stats.submissions;
        let mut status = PollStatus::Poll;
        if let PollType::Wait { submission_index, timeout } = how {
            let index = submission_index.unwrap_or(SubmissionIndex { timeline: state.id, serial: latest });
            if index.timeline != state.id || index.serial > latest {
                return Err(PollError::WrongSubmissionIndex(index.serial, latest));
            }
            if index.serial > state.stats.completed {
                // SAFETY: a serial is published only after the queue has
                // successfully signalled the corresponding timeline value.
                match unsafe { self.ctx.device.wait(self.ctx.fence(), index.serial, timeout) } {
                    Ok(true) => (),
                    Ok(false) => return Err(PollError::Timeout),
                    Err(e) => {
                        drop(state);
                        self.ctx.errors.driver(e);
                        return Err(PollError::CantWait);
                    }
                }
            }
            status = PollStatus::WaitSucceeded;
        }
        let ready = state.complete(&self.ctx);
        if state.flights.is_empty() {
            status = PollStatus::QueueEmpty;
        }
        drop(state);
        self.dispatch(ready);
        Ok(status)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        // SAFETY: the last queue handle is gone. No other thread can submit.
        let ok = unsafe { self.ctx.queue.wait_for_idle() }.is_ok();
        state.retire(u64::MAX);
        for map in state.maps.drain(..) {
            map.complete(ok && !self.ctx.errors.gone());
        }
    }
}
