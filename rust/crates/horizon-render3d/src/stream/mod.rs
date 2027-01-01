//! Which meshes and pages are in GPU memory (plan section 4.7).
//!
//! A mesh is registered as soon as the world names it: its headers and hierarchy go into the shared
//! buffers. Its `GpuMesh` record is written only when its coarsest level is in the heap, and from then on
//! the level stays. So a mesh appears whole or not at all, and a slow disk makes it coarser than it should
//! be, but never leaves a hole.
//!
//! A plant is another matter. Its coarsest level is a few cubes as large as an eighth of it, made to be seen from far away, and before
//! the camera it would be nothing but cubes. So a new one asks for its pages first and is drawn when it has them, see [`Coming`].
//!
//! That level is a kilobyte for most meshes, so many of them share a page of the heap, see [`shared`]. The
//! page of the file it was cut out of is one like any other then, and is read when something finer is
//! wanted. Only a level that is spread over several pages keeps those in the heap as they are.
//!
//! Every frame the shaders say which pages they would have liked. [`residency`] decides, [`reader`] reads
//! on the workers, and [`Stream::upload`] writes a page and then its table entry, in the order the queue
//! keeps.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, mpsc};

use bytemuck::Zeroable;
use horizon_core::log_warning;
use horizon_nanite::format::{check_tables, coarsest_is_sound};
use horizon_nanite::gpu::*;
use horizon_nanite::page::{is_root, root_pages};
use horizon_nanite::{MeshAsset, bvh_levels, gpu_mesh, rooms};

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::{Gpu, SceneResources, storage_buffer};
use crate::{PageJobs, RenderWorld3D};

mod ahead;
mod ranges;
mod motion;
mod parents;
pub(crate) mod parts;
mod readback;
mod reader;
mod residency;
mod shared;
mod table;

use ranges::RangePool;
use readback::ReadBack;
use reader::{Arrival, Block, Reader};
use residency::{Change, EIGHTHS, Fault, Residency, Shrunk};
use shared::{Place, SharedPages};
use table::Table;

/// Streaming records copies only.
pub const PASSES: &[PassDesc] = &[];

/// The geometry heap grows by a multiple of these pages, 8 MiB.
const HEAP_STEP: u32 = 64;

/// Pages the heap has for detail at least, 16 MiB, however little the preset allows and however many meshes there are.
const RESERVE: u32 = 128;

/// Frames in which no new mesh came before what the scene before left behind goes, and how many meshes go in a frame then.
const LEFT_FOR: u32 = 600;
const LEAVING: usize = 64;

/// Pages of a mesh that breaks which are always there, 512 KiB, the coarser ones. At its coarsest level most of the chunks are gone.
const AT_HAND: u32 = 4;

/// Pages of a mesh that is whole before it takes the place of another one, 4 MiB, and how many frames it waits for them at most.
const WHOLE: u32 = 32;
const PATIENCE: u32 = 60;

/// Frames that a new plant waits at most for the pages it needs, from the first one on in which somebody sees its place.
const PLANT_PATIENCE: u32 = 120;
/// How many times coarser than it should be something may still be when it comes. Cubes count four times, see `urgency` in cull.wgsl.
const GOOD_ENOUGH: f32 = 8.0;
/// Of [`MESH_COMING`] instances so many more are there in each frame, so all of them within a quarter of a second.
const SPROUTS: u32 = 2;

/// Pages that go to the GPU in one frame, 4 MiB, and 16 MiB while something covers the picture.
const UPLOADS: usize = 32;
const UPLOADS_COVERED: usize = 128;

/// Of the last frames, for `Stats3D`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub pages_resident: u32,
    /// Pages the last frame that reported asked for and that aren't there yet.
    pub pages_missing: u32,
    /// Subset of missing pages whose first request was in the shadow pass.
    pub shadow_geometry_missing: u32,
    /// Slots for pages beyond those in use and on their way: empty ones, those with pages nobody has looked at for some
    /// frames, and those the heap may still grow by. As of the last [`Streamer::count_free`].
    pub pages_free: u32,
    /// How many of those that the last frame asked for had been thrown out just before, see [`Residency::again`].
    pub pages_again: u32,
}

fn missing_by_pass(requests: &[[u32; 2]], camera: u32, resident: impl Fn(u32) -> bool) -> (u32, u32) {
    let (camera, shadow) = requests.split_at((camera as usize).min(requests.len()));
    let missing = |pages: &[[u32; 2]]| {
        pages.iter().filter(|[page, _]| *page < REQUEST_AHEAD && !resident(*page)).count() as u32
    };
    let shaded = missing(shadow);
    (missing(camera) + shaded, shaded)
}

struct Mesh {
    handle: u32,
    asset: Arc<dyn MeshAsset>,
    /// Of its clusters, and behind them the table of [`rooms`].
    headers: Range<u32>,
    nodes: Range<u32>,
    parents: Option<parents::Parents>,
    /// Whether [`parts`] stand below its nodes.
    in_parts: bool,
    /// Virtual numbers of its pages. A coarsest level that shares a page has the number behind the last one.
    pages: Range<u32>,
    coarsest: Coarsest,
    levels: u32,
    /// Pages that come before it takes the place of another mesh, and the frame since when it waits. Ground that was sculpted
    /// would else fall back to its coarsest level in the middle of the picture, and so would its shadows.
    whole: Range<u32>,
    since: u32,
    /// Of [`ahead::errors`], for something that breaks. Empty for all others.
    errors: Vec<f32>,
}

impl Mesh {
    /// The virtual numbers of its pages and of its coarsest level.
    fn numbers(&self) -> Range<u32> {
        self.pages.start..self.pages.end + u32::from(matches!(self.coarsest, Coarsest::Shared { .. }))
    }

    /// Whether it is a plant that turns into cubes far away, and its first page is of those.
    fn begins_with_cubes(&self) -> bool {
        self.asset.clusters().iter().find(|cluster| is_root(cluster)).is_some_and(|root| root.layout_bits & CLUSTER_BRICKS != 0)
    }

    /// What the shaders know of it while so many of [`MESH_COMING`] instances aren't drawn.
    fn record(&self, left: u32) -> GpuMesh {
        let record = gpu_mesh(self.asset.header(), self.headers.start, self.nodes.end - self.asset.bvh().len() as u32);
        let extra = if self.parents.is_some() { parents::PRESENT } else { 0 } | if self.in_parts { parts::PRESENT } else { 0 };
        GpuMesh { flags: record.flags | extra | left << MESH_COMING_SHIFT, ..record }
    }
}

/// What has to be in the heap before a mesh is drawn, and stays there as long as the mesh.
enum Coarsest {
    /// So many words of a page that other meshes use too, and where they are once they have a place.
    Shared { words: u32, place: Option<Place> },
    /// These virtual pages.
    Pages(Vec<u32>),
}

impl Coarsest {
    fn pages(&self) -> &[u32] {
        if let Self::Pages(pages) = self { pages } else { &[] }
    }
    fn words(&self) -> u64 {
        match self {
            Self::Shared { words, .. } => (*words).into(),
            Self::Pages(pages) => pages.len() as u64 * u64::from(PAGE_WORDS),
        }
    }
    /// Words that still need a place in a shared page.
    fn waiting(&self) -> u32 {
        if let Self::Shared { words, place: None } = self { *words } else { 0 }
    }
}

/// The meshes that share a handle: the one that is drawn, and one that replaces it when it is ready.
#[derive(Default)]
struct Entry {
    shown: Option<u32>,
    next: Option<u32>,
}

/// A plant whose instances ask for pages, but aren't all drawn yet.
struct Coming {
    id: u32,
    /// The frame from which on its instances could ask.
    since: u32,
    /// The first one in which a camera, a shadow or a light probe had one in view. That may take as long as it likes: a biome that was
    /// chosen has kinds that stand nowhere yet.
    seen: Option<u32>,
    /// Whether what it had in the last report was good enough for that place.
    is_good: bool,
    /// How many of [`MESH_COMING`] instances still aren't drawn.
    left: u32,
}

pub struct Stream {
    meshes: Vec<Option<Mesh>>,
    pub(crate) drawn_revision: u64,
    entries: HashMap<u32, Entry>,
    coming: Vec<Coming>,
    /// Meshes that wait for their coarsest level.
    pending: Vec<u32>,
    /// Meshes of the scene before, by [`address`]. They have no handle until this scene names them too.
    left: HashMap<usize, u32>,
    /// Frames since one of them was named, or any other new mesh.
    left_for: u32,
    headers: RangePool,
    nodes: RangePool,
    pages: RangePool,
    /// Coarsest levels of many meshes.
    shared: SharedPages,
    /// Words of the heap that the coarsest levels of all meshes take.
    pinned: u64,
    /// Pages of the heap that the preset allows.
    preset: u32,
    /// [`RESERVE`], and less in tests of a heap that is too small.
    pub(crate) reserve: u32,
    /// The larger geometry heap that another thread makes, and its pages.
    larger: Option<(u32, mpsc::Receiver<horizon_gpu::Buffer>)>,
    /// Pages that may go to the GPU in this frame.
    uploads: usize,
    /// Made with the first frame, when the size of the heap is known.
    residency: Option<Residency<Block>>,
    reader: Reader,
    readback: ReadBack,
    table: Table,
    arrivals: Vec<Arrival>,
    requests: Vec<[u32; 2]>,
    ahead_of_view: ahead::Ahead,
    /// What [`want`](Self::want) was given since.
    wanted: Vec<[u32; 2]>,
    counters: Vec<[u32; COUNTER_WORDS as usize]>,
    stats: StreamStats,
    levels: u32,
    /// Counts the meshes that came to be drawn.
    loaded: u32,
    /// Optional reporting from the existing readback, with no extra GPU synchronization.
    trace_pages_from: Option<u32>,
    /// The last frame that was encoded.
    frame: u32,
}

impl Stream {
    /// Only expose a replacement to ray tracing once the raster view switched to it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn drawn_mesh(&self, handle: u32) -> Option<&Arc<dyn MeshAsset>> {
        let id = self.entries.get(&handle)?.shown?;
        Some(&self.meshes.get(id as usize)?.as_ref()?.asset)
    }
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            trace_pages_from: std::env::var("HORIZON_TRACE_PAGES_FROM").ok().and_then(|s| s.parse().ok()),
            meshes: vec![],
            drawn_revision: 0,
            entries: HashMap::new(),
            coming: vec![],
            pending: vec![],
            left: HashMap::new(),
            left_for: 0,
            headers: RangePool::default(),
            nodes: RangePool::default(),
            pages: RangePool::default(),
            shared: SharedPages::default(),
            pinned: 0,
            preset: 0,
            reserve: RESERVE,
            larger: None,
            uploads: UPLOADS,
            residency: None,
            reader: Reader::default(),
            readback: ReadBack::default(),
            table: Table::default(),
            arrivals: vec![],
            requests: vec![],
            ahead_of_view: ahead::Ahead::default(),
            wanted: vec![],
            counters: vec![],
            stats: StreamStats::default(),
            levels: 0,
            loaded: 0,
            frame: 0,
        }
    }

    /// What it holds in main memory, by kind and in bytes.
    pub fn held(&self) -> Vec<(&'static str, u64)> {
        let tables = self.meshes.iter().flatten().map(|mesh| {
            let asset = &mesh.asset;
            size_of_val(asset.clusters()) + size_of_val(asset.bvh()) + size_of_val(asset.pages()) + size_of_val(asset.page_parents())
        });
        let pages = self.residency.as_ref().map_or(0, Residency::held);
        vec![("tables of the meshes", tables.sum::<usize>() as u64 + pages), ("pages of meshes on their way", self.reader.held())]
    }

    /// Registers the meshes that are new in `world`, answers the page requests of an earlier frame and
    /// starts reads through `jobs`. Never waits.
    pub fn prepare(&mut self, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, jobs: &Arc<dyn PageJobs>) {
        if self.residency.is_none() {
            let mut residency = Residency::new(scene.capacity.heap_pages);
            residency.shares = world.views.iter().any(|v| v.settings.vegetation.is_some()) || crate::trial::SMALL_PAGES.on();
            self.residency = Some(residency);
            self.preset = scene.most_heap_pages;
            // An instance whose mesh has no record yet has a record of zeros, which leads to node 0. That
            // node is nobody's and has no children.
            self.nodes.take(1, 1);
            let empty = GpuBvhNode { children: [GpuBvhChild { child: NONE, ..Zeroable::zeroed() }; 8] };
            gpu.queue.write_buffer(&scene.bvh_nodes, 0, bytemuck::bytes_of(&empty));
        }
        let covered = !world.views.is_empty() && world.views.iter().all(|view| view.covered);
        if let Some(residency) = &mut self.residency {
            residency.most_reads = if covered { residency::MAX_READS_COVERED } else { residency::MAX_READS };
        }
        self.uploads = if covered { UPLOADS_COVERED } else { UPLOADS };
        self.left_for = if world.meshes.is_empty() { self.left_for.saturating_add(1) } else { 0 };
        for (handle, asset) in &world.meshes {
            self.register(gpu, scene, handle.0, asset);
        }
        if self.left_for > LEFT_FOR {
            self.let_go(gpu, scene, LEAVING);
        }
        self.receive();
        self.look_ahead(scene, world);
        self.read_reports(gpu);
        self.make_room(gpu, scene, (!covered).then_some(jobs));
        self.give_room_back(gpu, scene);
        self.table.write(gpu, &scene.page_table);
        // What it has too many of is not for new pages.
        let over = scene.capacity.heap_pages.saturating_sub(scene.most_heap_pages);
        self.ask(jobs, over);
    }

    /// Counts how many pages the geometry heap could still take. That takes a moment, so only who needs the number asks.
    pub fn count_free(&mut self, scene: &SceneResources) {
        let over = scene.capacity.heap_pages.saturating_sub(scene.most_heap_pages);
        self.stats.pages_free = scene.most_heap_pages.saturating_sub(scene.capacity.heap_pages);
        // As long as the heap can grow, nobody has to know more.
        if let Some(residency) = self.residency.as_mut().filter(|_| self.stats.pages_free == 0) {
            self.stats.pages_free = (residency.room(self.frame).slots as u32).saturating_sub(over);
        }
    }

    /// The scene goes and another one comes, with handles of its own. What was drawn stays without a handle for a while, in
    /// case the next scene names it too.
    pub fn leave(&mut self, gpu: &Gpu, scene: &SceneResources) {
        // Among them is every mesh that would have replaced another one.
        for id in std::mem::take(&mut self.pending) {
            self.unregister(gpu, scene, id);
        }
        self.coming.clear();
        let entries = std::mem::take(&mut self.entries);
        // A mesh without a record draws nothing.
        let end = entries.keys().max().map_or(0, |last| *last as usize + 1);
        write_items(gpu, &scene.meshes, 0, &vec![GpuMesh::zeroed(); end]);
        for id in entries.into_values().filter_map(|entry| entry.shown) {
            let Some(mesh) = &self.meshes[id as usize] else { continue };
            // The same one under two handles is needed once.
            if let Some(other) = self.left.insert(address(&mesh.asset), id) {
                self.unregister(gpu, scene, other);
            }
        }
        self.left_for = 0;
        self.requests.clear();
        self.wanted.clear();
        self.counters.clear();
        self.stats = StreamStats::default();
    }

    /// Lets go of so many meshes that the scene before left behind. Returns whether there were any.
    fn let_go(&mut self, gpu: &Gpu, scene: &SceneResources, most: usize) -> bool {
        let gone: Vec<usize> = self.left.keys().copied().take(most).collect();
        for address in &gone {
            if let Some(id) = self.left.remove(address) {
                self.unregister(gpu, scene, id);
            }
        }
        !gone.is_empty()
    }

    /// How many pages the geometry heap may have from now on. It gets smaller over some frames if it has more, and larger
    /// when the scene needs it. What has to stay always has room, and some detail beside it.
    pub fn allow(&mut self, gpu: &Gpu, scene: &mut SceneResources, pages: u32) {
        if self.residency.is_none() || self.preset == pages {
            return;
        }
        self.preset = pages;
        scene.most_heap_pages = self.preset.max(self.least_pages(gpu));
    }

    /// Pages for all coarsest levels and [`RESERVE`], if a heap can have as many.
    fn least_pages(&self, gpu: &Gpu) -> u32 {
        let limits = gpu.device.limits();
        let binding = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let needed = self.pinned.div_ceil(u64::from(PAGE_WORDS));
        (binding / PAGE_BYTES as u64).min(needed + u64::from(self.reserve)) as u32
    }

    /// Makes the geometry heap smaller when it may no longer be as large as it is.
    fn give_room_back(&mut self, gpu: &Gpu, scene: &mut SceneResources) {
        let Self { residency: Some(residency), reader, table, frame, .. } = self else { return };
        if scene.capacity.heap_pages <= scene.most_heap_pages {
            return;
        }
        let clear = |change| apply(gpu, scene, reader, table, change);
        let Some(Shrunk { slots, moved, pages }) = residency.shrink(scene.most_heap_pages, *frame, clear) else { return };
        let smaller = storage_buffer(gpu, "geometry heap", u64::from(slots) * PAGE_BYTES as u64);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let at = |page: u32| u64::from(page) * PAGE_BYTES as u64;
        encoder.copy_buffer_to_buffer(&scene.geometry_heap, 0, &smaller, 0, at(slots));
        for [old, new] in &moved {
            encoder.copy_buffer_to_buffer(&scene.geometry_heap, at(*old), &smaller, at(*new), at(1));
        }
        gpu.queue.submit([encoder.finish()]);
        for [page, at] in &pages {
            table.set(*page, at * (PAGE_WORDS / EIGHTHS));
        }
        scene.geometry_heap = smaller;
        scene.capacity.heap_pages = slots;
        scene.changed();
    }

    /// Makes the geometry heap larger, by a quarter at least, when what is in use and what is asked for doesn't fit.
    ///
    /// The driver may take several milliseconds to make so large a buffer. With `jobs` and
    /// [`HEAP_AHEAD`](crate::trial::HEAP_AHEAD) a worker starts before the last batch of reads consumes the free slots. In a
    /// browser nothing of the card can go to another thread, so it is always made here.
    fn make_room(&mut self, gpu: &Gpu, scene: &mut SceneResources, jobs: Option<&Arc<dyn PageJobs>>) {
        let Some(residency) = &mut self.residency else { return };
        let (now, most) = (scene.capacity.heap_pages, scene.most_heap_pages);
        if let Some((pages, made)) = &self.larger {
            let pages = *pages;
            match made.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                // The preset may have become a lower one in the meantime.
                Ok(larger) if pages > now && pages <= most => {
                    exchange(gpu, &mut scene.geometry_heap, larger, u64::from(now) * PAGE_BYTES as u64);
                    scene.capacity.heap_pages = pages;
                    scene.changed();
                    residency.grow(pages);
                    self.larger = None;
                    return;
                }
                _ => self.larger = None,
            }
        }
        let jobs = jobs.filter(|_| cfg!(not(target_arch = "wasm32")) && crate::trial::HEAP_AHEAD.on());
        if now >= most || self.pending.is_empty() && self.requests.is_empty() {
            return;
        }
        // Coarsest levels that aren't there yet count too, because they all have to come.
        let (mut absent, mut waiting) = (0, 0);
        for mesh in self.pending.iter().filter_map(|id| self.meshes[*id as usize].as_ref()) {
            absent += mesh.coarsest.pages().iter().filter(|page| !residency.is_resident(**page)).count();
            waiting += mesh.coarsest.waiting() as usize;
        }
        absent += waiting.div_ceil(PAGE_WORDS as usize);
        let needed = {
            // One extra batch buys the allocator time without reserving a growing fraction of
            // unified memory. During the loading screen we can allocate synchronously.
            let spare = if jobs.is_some() { (now as usize / 8).min(residency::MAX_READS) } else { 0 };
            let others = absent + residency::MAX_READS + spare;
            residency.needed(self.frame, (now as usize).saturating_sub(others)) + others
        };
        if needed <= now as usize {
            return;
        }
        let wanted = (needed as u32).max(now + now / 4).next_multiple_of(HEAP_STEP).min(most);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(jobs) = jobs {
            let (send, made) = mpsc::channel();
            let gpu = gpu.clone();
            jobs.start(Box::new(move || {
                // Nobody waits for it any more if the renderer is gone.
                let _ = send.send(storage_buffer(&gpu, "geometry heap", u64::from(wanted) * PAGE_BYTES as u64));
            }));
            self.larger = Some((wanted, made));
            return;
        }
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
        if let Some(id) = self.left.remove(&address(asset)) {
            if let Some(mesh) = &mut self.meshes[id as usize] {
                mesh.handle = handle;
            }
            return self.wait_for(gpu, scene, handle, id);
        }
        let counts = [asset.clusters().len(), asset.bvh().len(), asset.pages().len()];
        if counts.contains(&0) {
            return refuse("it is empty");
        }
        if let Err(error) = check_tables(&**asset) {
            return refuse(&error.to_string());
        }
        // The chunks of something that breaks show up from one frame to the next, all of them and right before the camera.
        let kept = if asset.rig().is_some_and(|rig| !rig.beside.is_empty()) { AT_HAND } else { 0 };
        let coarsest = asset.coarsest().filter(|_| kept == 0);
        if coarsest.is_some_and(|coarsest| !coarsest_is_sound(&**asset, coarsest)) {
            return refuse("its coarsest level is damaged");
        }
        // A mesh whose table is damaged is judged as a whole, as one without a table is.
        let boxes = asset.rig().map(|rig| (rig.rooms.as_slice(), rig.bones.len()));
        let boxes = boxes.filter(|(table, bones)| rooms::is_sound(table, counts[0], *bones)).map_or(&[][..], |(table, _)| table);
        let counts = [counts[0] + rooms::headers_of(boxes), counts[1], counts[2]];
        let [clusters, nodes, pages] = counts.map(|count| u32::try_from(count).unwrap_or(u32::MAX));
        let limits = gpu.device.limits();
        let binding = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let most = |size: usize| (binding / size as u64).min(u64::from(u32::MAX)) as u32;
        let Some(headers) = self.headers.take(clusters, most(size_of::<GpuClusterHeader>())) else {
            if self.let_go(gpu, scene, usize::MAX) {
                return self.register(gpu, scene, handle, asset);
            }
            return refuse("the cluster headers of all meshes exceed the buffer size");
        };
        let limit = most(size_of::<GpuBvhNode>());
        let scales = (31 << SWAY_SHIFT) | (31 << ROOM_SHIFT);
        let flags = asset.header().flags;
        let moving = nodes != 0 && flags & CLUSTER_SWAYS != 0 && asset.clusters().iter().all(|c| {
            c.layout_bits & CLUSTER_SWAYS == 0 || (flags ^ c.layout_bits) & scales == 0
        });
        let parts = parts::of(flags, asset.clusters());
        let extra = if moving {
            self.nodes.take(nodes.saturating_mul(2).saturating_add(1), limit)
        } else if parts.is_some() {
            self.nodes.take(nodes.saturating_add(1), limit)
        } else {
            None
        };
        let extended = moving && extra.is_some();
        // Without room for them the mesh does without.
        let parts = parts.filter(|_| extra.is_some());
        let Some(nodes) = extra.or_else(|| self.nodes.take(nodes, limit)) else {
            self.headers.give_back(headers);
            if self.let_go(gpu, scene, usize::MAX) {
                return self.register(gpu, scene, handle, asset);
            }
            return refuse("the hierarchies of all meshes exceed the buffer size");
        };
        let own = u32::from(coarsest.is_some());
        let Some(numbers) = self.pages.take(pages.saturating_add(own), scene.capacity.virtual_pages) else {
            self.headers.give_back(headers);
            self.nodes.give_back(nodes);
            if self.let_go(gpu, scene, usize::MAX) {
                return self.register(gpu, scene, handle, asset);
            }
            return refuse("the meshes exceed the limit of pages in total");
        };

        let pages = numbers.start..numbers.end - own;

        let rebase = |page: u32| if page == NONE { NONE } else { pages.start + page };
        let mut rebased: Vec<GpuClusterHeader> = asset
            .clusters()
            .iter()
            .map(|c| GpuClusterHeader { page: rebase(c.page), child_page: rebase(c.child_page), ..*c })
            .collect();
        if let Some(coarsest) = coarsest {
            for root in rebased.iter_mut().filter(|c| is_root(c)) {
                root.page = pages.end;
                root.data_offset -= coarsest.start;
                motion::pack(root, coarsest.words);
            }
        }
        rooms::append(&mut rebased, headers.start, boxes);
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
        let mut parents = extended.then(|| {
            parents::Parents::new(&rebased, pages.end, asset.pages().len(), asset.bvh().len())
        });
        if let Some(p) = &mut parents {
            p.refresh(gpu, scene, asset.as_ref(), nodes.start);
        }
        if let Some(parts) = &parts {
            write_items(gpu, &scene.bvh_nodes, nodes.start, std::slice::from_ref(parts));
        }
        write_items(gpu, &scene.bvh_nodes, nodes.end - asset.bvh().len() as u32, asset.bvh());

        let id = self.meshes.iter().position(Option::is_none).unwrap_or(self.meshes.len());
        if id == self.meshes.len() {
            self.meshes.push(None);
        }
        let mut roots = if coarsest.is_some() { vec![] } else { root_pages(&**asset) };
        // What a page needs comes before it, so the first ones are whole levels.
        roots.extend(0..kept.min(asset.pages().len() as u32));
        roots.sort_unstable();
        roots.dedup();
        if let Some(residency) = &mut self.residency {
            residency.register(id as u32, pages.start, asset.pages(), asset.page_parents(), &roots);
        }
        roots.iter_mut().for_each(|page| *page += pages.start);
        let coarsest = match coarsest {
            Some(coarsest) => Coarsest::Shared { words: coarsest.words.len() as u32, place: None },
            None => Coarsest::Pages(roots),
        };
        self.pinned += coarsest.words();
        scene.most_heap_pages = self.preset.max(self.least_pages(gpu));
        if self.pinned.div_ceil(u64::from(PAGE_WORDS)) > u64::from(scene.most_heap_pages) {
            self.let_go(gpu, scene, usize::MAX);
        }
        let needed = self.pinned.div_ceil(u64::from(PAGE_WORDS));
        if needed > u64::from(scene.most_heap_pages) {
            log_warning!(
                "The geometry heap has {} pages, but the coarsest levels of all meshes require {}. Some meshes aren't rendered.",
                scene.most_heap_pages,
                needed
            );
        }
        let levels = bvh_levels(asset.bvh());
        let replaces = self.entries.get(&handle).is_some_and(|entry| entry.shown.is_some());
        let whole = if replaces && pages.len() <= WHOLE as usize { pages.clone() } else { 0..0 };
        let since = self.frame;
        let errors = if kept > 0 { ahead::errors(&**asset) } else { vec![] };
        self.meshes[id] =
            Some(Mesh { handle, asset: asset.clone(), headers, nodes, parents, in_parts: parts.is_some(), pages, coarsest, levels, whole, since, errors });
        // Counts from now on, though the mesh isn't drawn yet: the frame that first draws it is told the
        // number of levels before its pages arrive.
        self.levels = self.levels.max(levels);
        self.wait_for(gpu, scene, handle, id as u32);
    }

    /// The mesh is drawn for the handle as soon as its coarsest level is there, and takes the place of any other then.
    fn wait_for(&mut self, gpu: &Gpu, scene: &SceneResources, handle: u32, id: u32) {
        self.pending.push(id);
        if let Some(unused) = self.entries.entry(handle).or_default().next.replace(id) {
            self.pending.retain(|pending| *pending != unused);
            self.unregister(gpu, scene, unused);
        }
    }

    fn unregister(&mut self, gpu: &Gpu, scene: &SceneResources, id: u32) {
        let Some(mesh) = self.meshes[id as usize].take() else { return };
        self.coming.retain(|coming| coming.id != id);
        self.pinned -= mesh.coarsest.words();
        let (reader, table) = (&mut self.reader, &mut self.table);
        if let Some(residency) = &mut self.residency {
            residency.unregister(mesh.pages.clone(), self.frame, |change| apply(gpu, scene, reader, table, change));
        }
        let mut numbers = mesh.pages;
        if let Coarsest::Shared { place, .. } = mesh.coarsest {
            self.table.set(numbers.end, NONE);
            numbers.end += 1;
            if let Some(place) = place {
                self.shared.give_back(place, self.frame);
            }
        }
        self.headers.give_back(mesh.headers);
        self.nodes.give_back(mesh.nodes);
        self.pages.give_back(numbers);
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
                let effect =
                    if mesh.coarsest.pages().contains(&page) { "is not drawn" } else { "stays at a coarser level" };
                let local = page - mesh.pages.start;
                log_warning!("Page {local} of mesh {} {what}. The mesh {effect}.", mesh.handle);
            }
        }
    }

    /// Takes in what earlier frames had to say.
    fn read_reports(&mut self, gpu: &Gpu) {
        let Some(residency) = &mut self.residency else { return };
        let (requests, counters, stats, coming) = (&mut self.requests, &mut self.counters, &mut self.stats, &mut self.coming);
        let numbers = |id: u32| self.meshes[id as usize].as_ref().map_or(0..0, Mesh::numbers);
        let (mut has_stamps, mut has_all) = (false, true);
        requests.clear();
        self.readback.take(gpu, |report| {
            if counters.len() <= report.view {
                counters.resize(report.view + 1, [0; COUNTER_WORDS as usize]);
            }
            counters[report.view].copy_from_slice(report.counters);
            for (page, stamp) in (0..).zip(report.stamps) {
                residency.stamp(page, *stamp);
            }
            has_stamps |= !report.stamps.is_empty();
            for new in coming.iter_mut().filter(|new| new.seen.is_none()) {
                let numbers = numbers(new.id);
                let stamps = report.stamps.get(numbers.start as usize..numbers.end as usize).unwrap_or_default();
                new.seen = stamps.iter().copied().filter(|stamp| *stamp >= new.since).min();
            }
            has_all &= report.counters[C_REQUESTS as usize] <= REQUEST_CAP;
            let asked = report.counters[C_REQUESTS as usize].min(REQUEST_CAP) as usize;
            requests.extend_from_slice(&report.requests[..asked]);
            (stats.pages_missing, stats.shadow_geometry_missing) = missing_by_pass(
                &report.requests[..asked], report.counters[C_CAMERA_REQUESTS as usize], |page| residency.is_resident(page),
            );
            if stats.pages_missing > stats.shadow_geometry_missing && self.trace_pages_from.is_some_and(|start| self.frame >= start) {
                let camera = asked.min(report.counters[C_CAMERA_REQUESTS as usize] as usize);
                for &[page, _] in &report.requests[..camera] {
                    if page >= REQUEST_AHEAD || residency.is_resident(page) {
                        continue;
                    }
                    if let Some(mesh) = self.meshes.iter().flatten().find(|m| m.pages.contains(&page)) {
                        let local = page - mesh.pages.start;
                        let level = mesh.asset.pages()[local as usize].lod_level;
                        eprintln!("Camera miss frame {} mesh {} page {local} level {level} last eviction {:?}",
                            self.frame, mesh.handle, residency.last_eviction(page));
                    }
                }
            }
        });
        for new in coming.iter_mut().filter(|new| new.seen.is_some() && !new.is_good && has_stamps && has_all) {
            let numbers = numbers(new.id);
            let lacks = |page: &u32| numbers.contains(page) && !residency.is_resident(*page);
            let worst = requests.iter().filter(|[page, _]| lacks(page)).map(|[_, much]| f32::from_bits(*much)).fold(0.0, f32::max);
            new.is_good = worst < GOOD_ENOUGH;
        }
        requests.append(&mut self.wanted);
        let next = self.pending.iter().filter_map(|id| self.meshes[*id as usize].as_ref()).flat_map(|mesh| mesh.whole.clone());
        requests.extend(next.map(|page| [page, f32::MAX.to_bits()]));
        // What is missing now, and after it what a moving camera will miss soon. The most urgent of each first, see `urgency` in
        // cull.wgsl. All of these numbers are positive, so their bits are in the same order.
        requests.sort_unstable_by_key(|[page, error]| (*page >= REQUEST_AHEAD, std::cmp::Reverse(*error), *page));
        requests.iter_mut().for_each(|[page, _]| *page &= !REQUEST_AHEAD);
    }

    /// Starts reads: coarsest levels first, then what the shaders asked for.
    /// `over` is how many pages the heap has too many.
    fn ask(&mut self, jobs: &Arc<dyn PageJobs>, over: u32) {
        let Self { residency: Some(residency), meshes, reader, .. } = self else { return };
        self.stats.pages_again = 0;
        if self.pending.is_empty() && self.requests.is_empty() {
            return;
        }
        let plenty = residency.has_plenty().filter(|_| over == 0);
        let mut room = plenty.unwrap_or_else(|| residency.room(self.frame).without(over as usize));
        let mut read = |read: residency::Read| {
            if let Some(mesh) = &meshes[read.mesh as usize] {
                reader.start(&**jobs, &mesh.asset, read);
            }
        };
        for mesh in self.pending.iter().filter_map(|id| meshes[*id as usize].as_ref()) {
            for page in mesh.coarsest.pages() {
                residency.request(*page, self.frame, &mut room, &mut read);
            }
        }
        for [page, _] in &self.requests {
            residency.request(*page, self.frame, &mut room, &mut read);
        }
        self.stats.pages_again = residency.again();
    }

    /// Puts coarsest levels that share pages into the heap, and after them their entries in the page table.
    fn place(&mut self, gpu: &Gpu, scene: &SceneResources) {
        let Self { residency: Some(residency), meshes, pending, shared, reader, table, frame, .. } = self else { return };
        shared.cool(*frame, |slot| residency.release(slot, *frame));
        for id in &*pending {
            let Some(Mesh { asset, pages, coarsest: Coarsest::Shared { words, place: place @ None }, .. }) =
                &mut meshes[*id as usize]
            else {
                continue;
            };
            let found = shared.take(*words, || residency.claim(*frame, |change| apply(gpu, scene, reader, table, change)));
            if let (Some(found), Some(coarsest)) = (found, asset.coarsest()) {
                write_items(gpu, &scene.geometry_heap, found.address(), coarsest.words);
                table.set(pages.end, found.address());
                *place = Some(found);
            }
        }
    }

    /// Pages that arrived go into the heap, and after them their entries in the page table.
    pub fn upload(&mut self, ctx: &mut FrameContext<'_>) {
        self.frame = ctx.frame;
        // All of it goes through the queue, which is in front of the whole frame, so one view does it.
        if ctx.view_index != 0 {
            return;
        }
        // First, so that no page takes the slot that was cleared for them.
        self.place(ctx.gpu, ctx.scene);
        let Some(residency) = &mut self.residency else { return };
        let (reader, table, scene) = (&mut self.reader, &mut self.table, &*ctx.scene);
        let mut scratch = Vec::new();
        residency.upload(ctx.frame, self.uploads, |change| {
            if let Change::Fill { mesh, page, ref block, .. } = change {
                if let Some(mesh) = &mut self.meshes[mesh as usize] {
                    motion::upload(ctx.gpu, scene, mesh, page, block, &mut scratch);
                }
            }
            apply(ctx.gpu, scene, reader, table, change);
        });
        if !scratch.is_empty() {
            for mesh in self.meshes.iter_mut().flatten() {
                if let Some(p) = &mut mesh.parents {
                    p.refresh(ctx.gpu, scene, mesh.asset.as_ref(), mesh.nodes.start);
                }
            }
        }
        self.stats.pages_resident = residency.resident_pages() + self.shared.count();

        let mut at = 0;
        while let Some(id) = self.pending.get(at).copied() {
            let (Some(mesh), Some(residency)) = (&self.meshes[id as usize], &self.residency) else { break };
            if mesh.coarsest.pages().iter().any(|page| residency.is_broken(*page)) {
                // It never will be complete. What it replaces stays.
                let handle = mesh.handle;
                self.pending.swap_remove(at);
                self.unregister(ctx.gpu, ctx.scene, id);
                self.entries.entry(handle).or_default().next = None;
                continue;
            }
            let has_all = mesh.coarsest.pages().iter().all(|page| residency.is_resident(*page));
            let is_whole = |mut pages: Range<u32>| pages.all(|page| residency.is_resident(page) || residency.is_broken(page));
            let waits = ctx.frame.wrapping_sub(mesh.since) < PATIENCE && !is_whole(mesh.whole.clone());
            if !has_all || waits || mesh.coarsest.waiting() > 0 {
                at += 1;
                continue;
            }
            let entry = self.entries.entry(mesh.handle).or_default();
            let left = if entry.shown.is_none() && mesh.begins_with_cubes() { MESH_COMING } else { 0 };
            if left > 0 {
                self.coming.push(Coming { id, since: ctx.frame, seen: None, is_good: false, left });
            }
            write_items(ctx.gpu, &ctx.scene.meshes, mesh.handle, &[mesh.record(left)]);
            entry.next = None;
            self.loaded = self.loaded.wrapping_add(1);
            let replaced = entry.shown.replace(id);
            self.drawn_revision = self.drawn_revision.wrapping_add(1);
            self.pending.swap_remove(at);
            if let Some(replaced) = replaced {
                self.unregister(ctx.gpu, ctx.scene, replaced);
            }
        }
        let (meshes, loaded, covered) = (&self.meshes, &mut self.loaded, self.uploads > UPLOADS);
        self.coming.retain_mut(|new| {
            let Some(mesh) = &meshes[new.id as usize] else { return false };
            if !new.is_good && new.seen.is_none_or(|seen| ctx.frame.wrapping_sub(seen) < PLANT_PATIENCE) {
                return true;
            }
            new.left = if covered { 0 } else { new.left.saturating_sub(SPROUTS) };
            write_items(ctx.gpu, &ctx.scene.meshes, mesh.handle, &[mesh.record(new.left)]);
            *loaded = loaded.wrapping_add(1);
            new.left > 0
        });
        self.table.write(ctx.gpu, &ctx.scene.page_table);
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

    /// A mesh is on its way that isn't drawn yet, or not all of its instances are though somebody sees where they stand.
    pub fn is_waiting(&self) -> bool {
        !self.pending.is_empty() || self.coming.iter().any(|new| new.seen.is_some())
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

/// Tells two meshes apart that are both alive.
fn address(asset: &Arc<dyn MeshAsset>) -> usize {
    Arc::as_ptr(asset).cast::<()>() as usize
}

/// Carries out a change. The queue keeps the order, and all of it happens before the frame's commands.
fn apply(gpu: &Gpu, scene: &SceneResources, reader: &mut Reader, table: &mut Table, change: Change<Block>) {
    match change {
        Change::Clear { page } => table.set(page, NONE),
        Change::Fill { page, at, bytes, block, .. } => {
            // The rest of the block is zeros that no cluster names.
            let used = &block[..(bytes as usize).next_multiple_of(4).min(block.len())];
            gpu.queue.write_buffer(&scene.geometry_heap, u64::from(at) * (PAGE_BYTES as u64 / u64::from(EIGHTHS)), used);
            table.set(page, at * (PAGE_WORDS / EIGHTHS));
            reader.recycle(block);
        }
        Change::Drop { block } => reader.recycle(block),
    }
}

fn write_items<T: bytemuck::NoUninit>(gpu: &Gpu, buffer: &horizon_gpu::Buffer, first: u32, items: &[T]) {
    gpu.queue.write_buffer(buffer, u64::from(first) * size_of::<T>() as u64, bytemuck::cast_slice(items));
}

/// Doubles a buffer until it has room for `needed` items, and keeps what is in it. Returns whether the
/// buffer is another one now.
fn grow(gpu: &Gpu, buffer: &mut horizon_gpu::Buffer, label: &str, size: usize, capacity: &mut u32, needed: u32) -> bool {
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
fn resize(gpu: &Gpu, buffer: &mut horizon_gpu::Buffer, label: &str, size: usize, old: u32, new: u32) {
    let larger = storage_buffer(gpu, label, u64::from(new) * size as u64);
    exchange(gpu, buffer, larger, u64::from(old) * size as u64);
}

/// Puts a larger buffer in the place of one, with the first `bytes` of it.
fn exchange(gpu: &Gpu, buffer: &mut horizon_gpu::Buffer, larger: horizon_gpu::Buffer, bytes: u64) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &larger, 0, bytes);
    // Writes to the old buffer that are still in the queue go before this.
    gpu.queue.submit([encoder.finish()]);
    *buffer = larger;
}

/// Feed the shadow fixture the same packed weights and reverse hierarchy
/// as a fully resident plant. Leave other fixtures on the unpacked path.
#[cfg(test)]
pub(crate) fn plant_bounds(mesh: &horizon_nanite::NaniteMesh, headers: &mut [GpuClusterHeader], nodes: &mut Vec<GpuBvhNode>) {
    let mut parents = parents::Parents::new(headers, NONE, mesh.pages.len(), mesh.bvh.len());
    for (n, page) in mesh.pages.iter().enumerate() {
        let first = page.first_cluster as usize;
        let part = &mut headers[first..first + page.cluster_count as usize];
        for c in &mut *part {
            motion::pack(c, &mesh.page_data[n * PAGE_WORDS as usize..]);
        }
        parents.add(n, first, part);
    }
    parents.build(&mesh.bvh, headers);
    for i in (0..=mesh.bvh.len()).rev() {
        nodes.push(GpuBvhNode { children: std::array::from_fn(|k| parents.at(i, k)) });
    }
}

#[cfg(test)]
mod tests;
