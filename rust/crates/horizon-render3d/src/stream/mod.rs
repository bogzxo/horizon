//! Which meshes and pages are in GPU memory (plan section 4.7).
//!
//! A mesh is registered as soon as the world names it: its headers and hierarchy go into the shared
//! buffers, and its coarsest level is read. Its `GpuMesh` record is written only when that level is in the
//! heap, and from then on the level stays. So a mesh appears whole or not at all, and a slow disk makes it
//! coarser than it should be, but never leaves a hole.
//!
//! Every frame the shaders say which pages they would have liked. [`residency`] decides, [`reader`] reads
//! on the workers, and [`Stream::upload`] writes a page and then its table entry, in the order the queue
//! keeps.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use bytemuck::Zeroable;
use horizon_core::log_warning;
use horizon_nanite::format::check_tables;
use horizon_nanite::gpu::*;
use horizon_nanite::page::root_pages;
use horizon_nanite::{MeshAsset, bvh_levels, gpu_mesh};

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::{Gpu, SceneResources, storage_buffer};
use crate::{PageJobs, RenderWorld3D};

mod ranges;
mod readback;
mod reader;
mod residency;

use ranges::RangePool;
use readback::ReadBack;
use reader::{Arrival, Block, Reader};
use residency::{Change, Fault, Residency};

/// Streaming records copies only.
pub const PASSES: &[PassDesc] = &[];

/// The geometry heap grows by a multiple of these pages, 8 MiB.
const HEAP_STEP: u32 = 64;

/// Pages that go to the GPU in one frame, 4 MiB.
const UPLOADS: usize = 32;

/// Of the last frames, for `Stats3D`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub pages_resident: u32,
    /// Pages the last frame that reported asked for and that aren't there yet.
    pub pages_missing: u32,
}

struct Mesh {
    handle: u32,
    asset: Arc<dyn MeshAsset>,
    headers: Range<u32>,
    nodes: Range<u32>,
    pages: Range<u32>,
    /// Virtual numbers of the pages that have to be there before it is drawn.
    roots: Vec<u32>,
    levels: u32,
}

/// The meshes that share a handle: the one that is drawn, and one that replaces it when it is ready.
#[derive(Default)]
struct Entry {
    shown: Option<u32>,
    next: Option<u32>,
}

pub struct Stream {
    meshes: Vec<Option<Mesh>>,
    entries: HashMap<u32, Entry>,
    /// Meshes that wait for their coarsest level.
    pending: Vec<u32>,
    headers: RangePool,
    nodes: RangePool,
    pages: RangePool,
    pinned: usize,
    /// Made with the first frame, when the size of the heap is known.
    residency: Option<Residency<Block>>,
    reader: Reader,
    readback: ReadBack,
    arrivals: Vec<Arrival>,
    requests: Vec<[u32; 2]>,
    /// What [`want`](Self::want) was given since.
    wanted: Vec<[u32; 2]>,
    counters: Vec<[u32; COUNTER_WORDS as usize]>,
    stats: StreamStats,
    levels: u32,
    /// Counts the meshes that came to be drawn.
    loaded: u32,
    /// The last frame that was encoded.
    frame: u32,
}

impl Stream {
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            meshes: vec![],
            entries: HashMap::new(),
            pending: vec![],
            headers: RangePool::default(),
            nodes: RangePool::default(),
            pages: RangePool::default(),
            pinned: 0,
            residency: None,
            reader: Reader::default(),
            readback: ReadBack::default(),
            arrivals: vec![],
            requests: vec![],
            wanted: vec![],
            counters: vec![],
            stats: StreamStats::default(),
            levels: 0,
            loaded: 0,
            frame: 0,
        }
    }

    /// Registers the meshes that are new in `world`, answers the page requests of an earlier frame and
    /// starts reads through `jobs`. Never waits.
    pub fn prepare(&mut self, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, jobs: &Arc<dyn PageJobs>) {
        if self.residency.is_none() {
            self.residency = Some(Residency::new(scene.capacity.heap_pages));
            // An instance whose mesh has no record yet has a record of zeros, which leads to node 0. That
            // node is nobody's and has no children.
            self.nodes.take(1, 1);
            let empty = GpuBvhNode { children: [GpuBvhChild { child: NONE, ..Zeroable::zeroed() }; 8] };
            gpu.queue.write_buffer(&scene.bvh_nodes, 0, bytemuck::bytes_of(&empty));
        }
        for (handle, asset) in &world.meshes {
            self.register(gpu, scene, handle.0, asset);
        }
        self.receive();
        self.read_reports(gpu);
        self.make_room(gpu, scene);
        self.ask(jobs);
    }

    /// Makes the geometry heap larger, by a quarter at least, when what is in use and what is asked for doesn't fit.
    fn make_room(&mut self, gpu: &Gpu, scene: &mut SceneResources) {
        let Some(residency) = &mut self.residency else { return };
        let (now, most) = (scene.capacity.heap_pages, scene.most_heap_pages);
        if now >= most || self.pending.is_empty() && self.requests.is_empty() {
            return;
        }
        // Coarsest levels that aren't there yet count too, because they all have to come.
        let absent = self.pending.iter().filter_map(|id| self.meshes[*id as usize].as_ref());
        let absent = absent.flat_map(|mesh| &mesh.roots).filter(|page| !residency.is_resident(**page)).count();
        let needed = residency.needed(self.frame) + absent + residency::MAX_READS;
        if needed <= now as usize {
            return;
        }
        let wanted = (needed as u32).max(now + now / 4).next_multiple_of(HEAP_STEP).min(most);
        resize(gpu, &mut scene.geometry_heap, "geometry heap", PAGE_BYTES, now, wanted);
        scene.capacity.heap_pages = wanted;
        scene.changed();
        residency.grow(wanted);
    }

    fn register(&mut self, gpu: &Gpu, scene: &mut SceneResources, handle: u32, asset: &Arc<dyn MeshAsset>) {
        let known = |id: &u32| self.meshes[*id as usize].as_ref().is_some_and(|m| Arc::ptr_eq(&m.asset, asset));
        // A world that is drawn twice names its new meshes twice.
        if self.entries.get(&handle).is_some_and(|e| e.next.or(e.shown).as_ref().is_some_and(known)) {
            return;
        }
        let refuse = |what: &str| log_warning!("Mesh {handle} is not drawn: {what}.");
        if handle >= scene.capacity.meshes {
            return refuse("there are too many meshes");
        }
        let counts = [asset.clusters().len(), asset.bvh().len(), asset.pages().len()];
        if counts.contains(&0) {
            return refuse("it is empty");
        }
        if let Err(error) = check_tables(&**asset) {
            return refuse(&error.to_string());
        }
        let [clusters, nodes, pages] = counts.map(|count| u32::try_from(count).unwrap_or(u32::MAX));
        let limits = gpu.device.limits();
        let binding = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let most = |size: usize| (binding / size as u64).min(u64::from(u32::MAX)) as u32;
        let Some(headers) = self.headers.take(clusters, most(size_of::<GpuClusterHeader>())) else {
            return refuse("the cluster headers of all meshes do not fit into one buffer");
        };
        let Some(nodes) = self.nodes.take(nodes, most(size_of::<GpuBvhNode>())) else {
            self.headers.give_back(headers);
            return refuse("the hierarchies of all meshes do not fit into one buffer");
        };
        let Some(pages) = self.pages.take(pages, scene.capacity.virtual_pages) else {
            self.headers.give_back(headers);
            self.nodes.give_back(nodes);
            return refuse("all meshes together have too many pages");
        };

        let rebase = |page: u32| if page == NONE { NONE } else { pages.start + page };
        let rebased: Vec<GpuClusterHeader> = asset
            .clusters()
            .iter()
            .map(|c| GpuClusterHeader { page: rebase(c.page), child_page: rebase(c.child_page), ..*c })
            .collect();
        if grow(
            gpu,
            &mut scene.headers,
            "cluster headers",
            size_of::<GpuClusterHeader>(),
            &mut scene.capacity.headers,
            headers.end,
        ) | grow(
            gpu,
            &mut scene.bvh_nodes,
            "BVH nodes",
            size_of::<GpuBvhNode>(),
            &mut scene.capacity.bvh_nodes,
            nodes.end,
        ) {
            scene.changed();
        }
        write_items(gpu, &scene.headers, headers.start, &rebased);
        write_items(gpu, &scene.bvh_nodes, nodes.start, asset.bvh());

        let id = self.meshes.iter().position(Option::is_none).unwrap_or(self.meshes.len());
        if id == self.meshes.len() {
            self.meshes.push(None);
        }
        let mut roots = root_pages(&**asset);
        if let Some(residency) = &mut self.residency {
            residency.register(id as u32, pages.start, asset.pages(), asset.page_parents(), &roots);
        }
        self.pinned += roots.len();
        if self.pinned > scene.most_heap_pages as usize {
            log_warning!(
                "The geometry heap has {} pages, and the coarsest levels of all meshes need {}. Some will not be drawn.",
                scene.most_heap_pages,
                self.pinned
            );
        }
        roots.iter_mut().for_each(|page| *page += pages.start);
        let levels = bvh_levels(asset.bvh());
        self.meshes[id] = Some(Mesh { handle, asset: asset.clone(), headers, nodes, pages, roots, levels });
        // Counts from now on, though the mesh isn't drawn yet: the frame that first draws it is told the
        // number of levels before its pages arrive.
        self.levels = self.levels.max(levels);
        self.pending.push(id as u32);
        if let Some(unused) = self.entries.entry(handle).or_default().next.replace(id as u32) {
            self.pending.retain(|pending| *pending != unused);
            self.unregister(gpu, scene, unused);
        }
    }

    fn unregister(&mut self, gpu: &Gpu, scene: &SceneResources, id: u32) {
        let Some(mesh) = self.meshes[id as usize].take() else { return };
        self.pinned -= mesh.roots.len();
        let reader = &mut self.reader;
        if let Some(residency) = &mut self.residency {
            residency.unregister(mesh.pages.clone(), self.frame, |change| apply(gpu, scene, reader, change));
        }
        self.headers.give_back(mesh.headers);
        self.nodes.give_back(mesh.nodes);
        self.pages.give_back(mesh.pages);
        self.levels = self.meshes.iter().flatten().map(|m| m.levels).max().unwrap_or(0);
    }

    /// Takes in the reads that have ended.
    fn receive(&mut self) {
        let Some(residency) = &mut self.residency else { return };
        self.reader.arrived(&mut self.arrivals);
        for Arrival { page, ticket, block, fault } in self.arrivals.drain(..) {
            let (unused, first) = residency.finish(page, ticket, block, fault, self.frame);
            if let Some(block) = unused {
                self.reader.recycle(block);
            }
            let mesh = self.meshes.iter().flatten().find(|m| first && m.pages.contains(&page));
            if let (Some(mesh), Some(fault)) = (mesh, fault) {
                let what = match fault {
                    Fault::Unreadable => "cannot be read for now",
                    Fault::Damaged => "is damaged",
                };
                let effect = if mesh.roots.contains(&page) { "is not drawn" } else { "stays at a coarser level" };
                let local = page - mesh.pages.start;
                log_warning!("Page {local} of mesh {} {what}. The mesh {effect}.", mesh.handle);
            }
        }
    }

    /// Takes in what earlier frames had to say.
    fn read_reports(&mut self, gpu: &Gpu) {
        let Some(residency) = &mut self.residency else { return };
        let (requests, counters, stats) = (&mut self.requests, &mut self.counters, &mut self.stats);
        requests.clear();
        self.readback.take(gpu, |report| {
            if counters.len() <= report.view {
                counters.resize(report.view + 1, [0; COUNTER_WORDS as usize]);
            }
            counters[report.view].copy_from_slice(report.counters);
            for (page, stamp) in (0..).zip(report.stamps) {
                residency.stamp(page, *stamp);
            }
            let asked = report.counters[C_REQUESTS as usize].min(REQUEST_CAP) as usize;
            requests.extend_from_slice(&report.requests[..asked]);
            stats.pages_missing =
                report.requests[..asked].iter().filter(|[page, _]| !residency.is_resident(*page)).count() as u32;
        });
        requests.append(&mut self.wanted);
        // The largest error first. All errors are positive, so their bits are in the same order.
        requests.sort_unstable_by_key(|[page, error]| (std::cmp::Reverse(*error), *page));
    }

    /// Starts reads: coarsest levels first, then what the shaders asked for.
    fn ask(&mut self, jobs: &Arc<dyn PageJobs>) {
        let Self { residency: Some(residency), meshes, reader, .. } = self else { return };
        if self.pending.is_empty() && self.requests.is_empty() {
            return;
        }
        let mut room = residency.room(self.frame);
        let mut read = |read: residency::Read| {
            if let Some(mesh) = &meshes[read.mesh as usize] {
                reader.start(&**jobs, &mesh.asset, read);
            }
        };
        for mesh in self.pending.iter().filter_map(|id| meshes[*id as usize].as_ref()) {
            for page in &mesh.roots {
                residency.request(*page, self.frame, &mut room, &mut read);
            }
        }
        for [page, _] in &self.requests {
            residency.request(*page, self.frame, &mut room, &mut read);
        }
    }

    /// Pages that arrived go into the heap, and after them their entries in the page table.
    pub fn upload(&mut self, ctx: &mut FrameContext<'_>) {
        self.frame = ctx.frame;
        // All of it goes through the queue, which is in front of the whole frame, so one view does it.
        if ctx.view_index != 0 {
            return;
        }
        let Some(residency) = &mut self.residency else { return };
        let (reader, scene) = (&mut self.reader, &*ctx.scene);
        residency.upload(ctx.frame, UPLOADS, |change| apply(ctx.gpu, scene, reader, change));
        self.stats.pages_resident = residency.resident_pages();

        let mut at = 0;
        while let Some(id) = self.pending.get(at).copied() {
            let (Some(mesh), Some(residency)) = (&self.meshes[id as usize], &self.residency) else { break };
            if mesh.roots.iter().any(|page| residency.is_broken(*page)) {
                // It never will be complete. What it replaces stays.
                let handle = mesh.handle;
                self.pending.swap_remove(at);
                self.unregister(ctx.gpu, ctx.scene, id);
                self.entries.entry(handle).or_default().next = None;
                continue;
            }
            if !mesh.roots.iter().all(|page| residency.is_resident(*page)) {
                at += 1;
                continue;
            }
            let record = gpu_mesh(mesh.asset.header(), mesh.headers.start, mesh.nodes.start);
            write_items(ctx.gpu, &ctx.scene.meshes, mesh.handle, &[record]);
            let entry = self.entries.entry(mesh.handle).or_default();
            entry.next = None;
            self.loaded = self.loaded.wrapping_add(1);
            let replaced = entry.shown.replace(id);
            self.pending.swap_remove(at);
            if let Some(replaced) = replaced {
                self.unregister(ctx.gpu, ctx.scene, replaced);
            }
        }
    }

    /// Copies the requests, stamps and counters to buffers that are mapped later.
    pub fn read_back(&mut self, ctx: &mut FrameContext<'_>) {
        self.readback.record(ctx, self.pages.end());
    }

    /// Asks for pages that something else than a view of this world misses, with the bits of their errors.
    pub fn want(&mut self, pages: &[[u32; 2]]) {
        self.wanted.extend_from_slice(pages);
    }

    /// Whether any page is on its way.
    pub fn is_reading(&self) -> bool {
        !self.wanted.is_empty() || self.residency.as_ref().is_some_and(Residency::is_reading)
    }

    /// Pages that ever came. If it is the same as before, nothing looks finer than it did.
    pub fn came(&self) -> u64 {
        self.residency.as_ref().map_or(0, Residency::came)
    }

    /// Levels of the deepest hierarchy that is registered.
    pub fn bvh_levels(&self) -> u32 {
        self.levels
    }

    /// A mesh is on its way that isn't drawn yet.
    pub fn is_waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Changes with every mesh that comes to be drawn, or takes the place of another one.
    pub fn loaded(&self) -> u32 {
        self.loaded
    }

    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    /// The `C_…` counters of a view, two or three frames old.
    pub fn counters(&self, view: usize) -> Option<&[u32; COUNTER_WORDS as usize]> {
        self.counters.get(view)
    }
}

/// Carries out a change. The queue keeps the order, and all of it happens before the frame's commands.
fn apply(gpu: &Gpu, scene: &SceneResources, reader: &mut Reader, change: Change<Block>) {
    match change {
        Change::Clear { page } => write_items(gpu, &scene.page_table, page, &[NONE]),
        Change::Fill { page, slot, block } => {
            gpu.queue.write_buffer(&scene.geometry_heap, u64::from(slot) * PAGE_BYTES as u64, &block);
            write_items(gpu, &scene.page_table, page, &[slot]);
            reader.recycle(block);
        }
        Change::Drop { block } => reader.recycle(block),
    }
}

fn write_items<T: bytemuck::NoUninit>(gpu: &Gpu, buffer: &wgpu::Buffer, first: u32, items: &[T]) {
    gpu.queue.write_buffer(buffer, u64::from(first) * size_of::<T>() as u64, bytemuck::cast_slice(items));
}

/// Doubles a buffer until it has room for `needed` items, and keeps what is in it. Returns whether the
/// buffer is another one now.
fn grow(gpu: &Gpu, buffer: &mut wgpu::Buffer, label: &str, size: usize, capacity: &mut u32, needed: u32) -> bool {
    if needed <= *capacity {
        return false;
    }
    let limits = gpu.device.limits();
    let most = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / size as u64;
    let mut wanted = u64::from(*capacity).max(1);
    while wanted < u64::from(needed) {
        wanted *= 2;
    }
    let wanted = wanted.min(most) as u32;
    resize(gpu, buffer, label, size, *capacity, wanted);
    *capacity = wanted;
    true
}

/// Replaces a buffer by a larger one and keeps what is in it.
fn resize(gpu: &Gpu, buffer: &mut wgpu::Buffer, label: &str, size: usize, old: u32, new: u32) {
    let larger = storage_buffer(gpu, label, u64::from(new) * size as u64);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &larger, 0, u64::from(old) * size as u64);
    // Writes to the old buffer that are still in the queue go before this.
    gpu.queue.submit([encoder.finish()]);
    *buffer = larger;
}

#[cfg(test)]
mod tests;
