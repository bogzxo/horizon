//! Requests, and the jobs that answer them. What a job does is in [`kitchen`](super::kitchen).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::TryLockError;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use glam::Vec3;
use web_time::Instant;

use super::key::part_key;
use super::kitchen::{Answer, Kitchen, Shelf, ShelfUse};
#[cfg(not(target_arch = "wasm32"))]
use super::spent;
use super::{AssetPath, CookFailure, CookId, CookState, CookTicket, CookedMesh, Keep, MadeMesh, MeshSource, PiecesOf, Whole};
use super::{TextureFile, TextureKind, TextureSource};
use crate::components3d::{
    GarmentCoverage, GroundMasks3D, GroundPaint, GrowthFile3D, GrowthMaterials, LookFile, LookFiles3D, LookKind, MeshShapes3D, Pieces3D, Rigs3D,
    TerrainHeights3D, provide_rig_with, provide_shape,
};
use crate::components3d::{ClipEvent3D, Collider3D, ColliderShape3D, forget_unused, lay_path_meshes, provide_events, shape_of_mesh, show_path_geometry, wanted_of_meshes};
use crate::components3d::sections::{MadeSection3D, SectionFamily};
use crate::core::threading::{WorkContext, WorkError, WorkScheduler};
use crate::physics3d::{Physics3D, ShapeKey, ShapeStore, SharedData};
use crate::render3d::LightStore;
use crate::render3d::nanite::mesh3d::import::ModelOutline;
use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::rig3d::RigFile;
use crate::render3d::nanite::{BrickOptions, CollisionMesh, CookOptions, Jobs, PlantKind, PlantSway};
use crate::render3d::trial::KEEP_SCENE;
use crate::scene::{EntityId, World};
use crate::terrain::Heights;

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a service has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CookStats {
    /// Models read from their source files.
    pub imported: usize,
    pub meshes_cooked: usize,
    pub textures_cooked: usize,
    /// Meshes and textures that were in the cache already.
    pub hits: usize,
}

/// Counts body and garment comparisons, including pairs that can be skipped.
#[derive(Default)]
pub struct CoverProgress {
    cancelled: AtomicBool,
    completed: AtomicUsize,
}

impl CoverProgress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn completed(&self) -> usize {
        self.completed.load(Ordering::Relaxed)
    }

    pub(super) fn advance(&self, count: usize) {
        self.completed.fetch_add(count, Ordering::Relaxed);
    }
}

/// An outer model and the lower models to check separately against it.
pub struct CoverRequest {
    pub garment: AssetPath,
    pub under: Vec<AssetPath>,
    pub opaque_fabric: bool,
}

/// Cooks on the workers and never makes the caller wait.
///
/// Requests for the same thing share one cook. When a source file changes ([`changed`](Self::changed)), the
/// finished mesh stays in use until the new one is ready, and for good if the new one fails.
pub struct CookService {
    tickets: u64,
    /// The model of each ticket that has one, oldest first.
    models: BTreeMap<u64, AssetPath>,
    collisions: BTreeMap<AssetPath, Collision>,
    /// Models whose cook failed without another live ticket, so growth stops waiting for them.
    failed_models: BTreeMap<AssetPath, String>,
    /// How many jobs had ended when `collisions` was put together. `None` if tickets have changed since.
    collected: Option<u64>,
    meshes: Desk<CookedMesh>,
    textures: Desk<TextureFile>,
    /// Masks of ground as the game asks about them, by the file. They stay as long as the service.
    masks: Desk<Arc<GroundPaint>>,
    mask_tickets: BTreeMap<AssetPath, CookTicket>,
    /// The heights of terrains, by their folder.
    heights: Desk<Arc<Heights>>,
    height_tickets: BTreeMap<AssetPath, CookTicket>,
    /// Tables of colours and masks for the lens, in the same way.
    looks: Desk<LookFile>,
    look_tickets: BTreeMap<(LookKind, AssetPath), CookTicket>,
    /// What the worlds have that can break, by where it lies in memory. It goes when no world has it any more.
    pieces: HashMap<usize, (Weak<PiecesOf>, CookTicket)>,
    made: HashMap<usize, MadeCollision>,
    queue: Arc<Queue>,
    kitchen: Arc<Kitchen>,
    /// Keeps the shapes of large colliders. `None` in a browser.
    shapes: Option<Arc<dyn ShapeStore>>,
    ahead: Ahead,
    /// The most threads of a [hurry](Self::hurry).
    #[cfg(not(target_arch = "wasm32"))]
    most: usize,
    /// The workers it was given.
    #[cfg(not(target_arch = "wasm32"))]
    workers: usize,
    hurries: AtomicBool,
}

/// Something that is cooked before anybody asks for it, see [`CookService::cook_ahead`].
#[derive(Clone, Debug)]
pub enum CookAhead {
    Mesh {
        source: MeshSource,
        plant: Option<PlantSway>,
        /// [`CookOptions::plant_sky`].
        plant_sky: bool,
        /// The scales at which something collides with it, `true` for its hull.
        colliders: Vec<(Vec3, bool)>,
    },
    Texture(TextureSource, TextureKind),
}

impl CookAhead {
    fn key(&self) -> String {
        match self {
            Self::Mesh { source, plant, plant_sky, colliders } => format!("{source:?} {plant:?} {plant_sky} {colliders:?}"),
            Self::Texture(source, kind) => format!("{source:?} {kind:?}"),
        }
    }
}

/// How far [`CookService::cook_ahead`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AheadLeft {
    pub left: usize,
    /// How many there were since the last time that nothing was left.
    pub all: usize,
}

#[derive(Default)]
struct Ahead {
    /// The next one is at the end.
    waiting: Vec<CookAhead>,
    running: Vec<(CookTicket, CookAhead)>,
    /// What has ended, and the files it was made of.
    done: HashMap<String, (CookAhead, Vec<String>)>,
    /// Shapes of colliders that are still made.
    shapes: Arc<AtomicUsize>,
    all: usize,
}

/// So many of them have a ticket at the same time.
const RUNNING_AHEAD: usize = 16;

/// What a model collides with.
struct Collision {
    id: CookId,
    mesh: Arc<CollisionMesh>,
    growth_materials: GrowthMaterials,
    /// Its name in the worlds that have it.
    shape: Option<ShapeKey>,
    solid: Arc<Solid>,
    /// The scales that workers were asked for since the last start, `true` for a hull.
    asked: Option<Vec<(Vec3, bool)>>,
    rig: Option<Arc<Rig>>,
    rig_file: Option<Arc<RigFile>>,
    events: Arc<[ClipEvent3D]>,
}

struct MadeCollision {
    life: Weak<()>,
    ticket: CookTicket,
    geometry: Option<(CookId, Arc<Solid>)>,
}

/// What physics gets of a model. A worker or the first world makes it, and all worlds share it.
#[derive(Default)]
struct Solid {
    shape: OnceLock<(ShapeKey, SharedData)>,
    /// How many workers are at it, see [`Making`].
    workers: AtomicUsize,
}

/// The work on a [`Solid`]. It ends with this, also when the worker panics or never gets to it, so that no game waits for ever.
struct Making(Arc<Solid>);

impl Making {
    fn new(solid: &Arc<Solid>) -> Self {
        solid.workers.fetch_add(1, Ordering::Relaxed);
        Self(solid.clone())
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        self.0.workers.fetch_sub(1, Ordering::Release);
    }
}

impl Solid {
    /// Small ones are made faster than they are read.
    fn shape(&self, mesh: &CollisionMesh, store: &Option<Arc<dyn ShapeStore>>) -> &(ShapeKey, SharedData) {
        self.shape.get_or_init(|| shape_of_mesh(mesh, store.clone().filter(|_| mesh.indices.len() > SMALL)))
    }
}

/// The shape of a model with fewer triangles is made in less than a millisecond or two.
const SMALL: usize = 2_048;

impl CookService {
    /// `root` is the project's folder. A model may name files anywhere in it, and none outside.
    ///
    /// Also starts to remove cached files that no request has used for 30 days.
    pub fn new(root: impl Into<PathBuf>, work: Arc<WorkScheduler>) -> Self {
        Self::with_kitchen(Kitchen::new(root.into()), work)
    }

    /// For a finished game, whose cooked files came with it and can't be cooked again: `bring` writes the one of this
    /// path again and says whether it could. It is called on a worker for a file that is damaged or gone.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn of_game(
        root: impl Into<PathBuf>,
        work: Arc<WorkScheduler>,
        bring: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::with_kitchen(Kitchen::new(root.into()).bringing(bring), work)
    }

    /// For a finished game in a browser. `root` is the address of the folder with its cooked files and the
    /// [list](super::PACKED_INDEX) of them, relative to the page. [`new`](Self::new) has nothing to give there.
    #[cfg(target_arch = "wasm32")]
    pub async fn of_page(root: impl Into<PathBuf>, work: Arc<WorkScheduler>) -> Result<Self, CookFailure> {
        Ok(Self::with_kitchen(Kitchen::fetch(root.into()).await?, work))
    }

    pub(super) fn with_kitchen(kitchen: Kitchen, work: Arc<WorkScheduler>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        work.set_thread_start(step_back);
        let kitchen = Arc::new(kitchen);
        let cleaned = kitchen.clone();
        let clean = move |context: WorkContext| {
            let removed = cleaned.clean();
            if removed > 0 {
                context.say(&format!("Removed {removed} unused files"));
            }
            Ok(())
        };
        work.start(job_key(), "Cleaning the mesh cache", clean, None, false);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            workers: work.most_at_once(),
            hurries: AtomicBool::new(false),
            tickets: 0,
            models: BTreeMap::new(),
            collisions: BTreeMap::new(),
            failed_models: BTreeMap::new(),
            collected: None,
            meshes: Desk::default(),
            textures: Desk::default(),
            masks: Desk::default(),
            mask_tickets: BTreeMap::new(),
            heights: Desk::default(),
            height_tickets: BTreeMap::new(),
            looks: Desk::default(),
            look_tickets: BTreeMap::new(),
            pieces: HashMap::new(),
            made: HashMap::new(),
            queue: Arc::new(Queue::new(work)),
            shapes: kitchen.shapes(),
            ahead: Ahead::default(),
            #[cfg(not(target_arch = "wasm32"))]
            most: MOST_WORKERS,
            kitchen,
        }
    }

    /// Never takes more threads than it was given, not in a [hurry](Self::hurry) either. For an editor, beside which somebody
    /// works on something else.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn never_more(mut self) -> Self {
        self.most = self.workers;
        self
    }

    pub fn root(&self) -> &Path {
        self.kitchen.root()
    }

    /// With `on` the workers are as many as the machine has threads, and otherwise as many as they were at the start. For
    /// the time in which everybody waits for them, and nothing else on the screen has to be smooth.
    pub fn hurry(&self, on: bool) {
        if self.hurries.swap(on, Ordering::Relaxed) == on {
            return;
        }
        // In a browser nothing works at the same time as something else.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let all = || std::thread::available_parallelism().map_or(0, |count| count.get().min(self.most));
            self.queue.work.set_most_at_once(if on { self.workers.max(all()) } else { self.workers });
            self.queue.start_next();
            if on {
                spent::begin();
            } else if let Some(told) = spent::told() {
                crate::core::log_info!("{told}");
            }
        }
    }

    pub fn work(&self) -> &Arc<WorkScheduler> {
        &self.queue.work
    }

    /// Whether a worker is busy with a mesh or texture right now.
    pub fn is_at_work(&self) -> bool {
        locked(&self.queue.jobs).running > 0
    }

    /// Keeps the finished light of light probes beside the cooked meshes. In a browser it only has what the game was
    /// published with.
    pub fn light(&self) -> Option<Arc<dyn LightStore>> {
        self.kitchen.light()
    }

    pub fn stats(&self) -> CookStats {
        self.kitchen.stats()
    }

    /// Takes the mesh from the cache, or starts to cook it. Ask [`state`](Self::state) how it is going.
    /// A `.hmesh` file is used as it is, whatever the options say.
    pub fn request(&mut self, source: MeshSource, options: CookOptions) -> CookTicket {
        self.tickets += 1;
        let options = as_tried(&source, options);
        self.start(self.tickets, source, options, Keep::Final, SOON);
        CookTicket(self.tickets)
    }

    /// The nodes of a model and the names of its meshes, so that each can be an entity of its own with a
    /// [part](AssetPath::with_part) for its asset. Reads the model's own file at once and none of those it names. An
    /// `.obj` has no nodes.
    pub fn outline(&self, path: &AssetPath) -> Result<ModelOutline, CookFailure> {
        self.kitchen.outline(path)
    }

    /// Measures the outfit on the available cook lanes. The returned work belongs on a background thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn outfit_coverage(&self, body: &AssetPath, requests: Vec<CoverRequest>, progress: Arc<CoverProgress>)
        -> impl FnOnce() -> Result<Vec<Result<GarmentCoverage, String>>, String> + Send + use<>
    {
        let (kitchen, queue, body) = (self.kitchen.clone(), self.queue.clone(), body.clone());
        move || {
            let pairs = requests.iter().map(|outer| 1 + outer.under.len()).sum::<usize>();
            let workers = queue.lanes().min(pairs).max(1);
            let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).thread_name(|at| format!("cover-{at}"))
                .build().map_err(|why| why.to_string())?;
            pool.install(|| kitchen.outfit_coverage(&body, &requests, &progress))
        }
    }

    /// Lets a ticket stand for something else, such as a block that is being dragged. Until that is ready, and for
    /// good if it fails, [`state`](Self::state) gives the mesh there was before. [`update`](Self::update) tells how
    /// the new one is going.
    ///
    /// Call it in every frame with what is wanted now. While the ticket still has a cook running it changes nothing
    /// and returns `false`, so that a drag shows one finished step after the other and not only the last one.
    /// `true` means that the ticket stands for `source`. When the drag has ended, call it with [`Keep::Final`] until
    /// it says so. Only that shape is written to the disk.
    pub fn replace(&mut self, ticket: CookTicket, source: MeshSource, options: CookOptions, keep: Keep) -> bool {
        let Some(key) = self.meshes.tickets.get(&ticket.0).map(|holder| &holder.key) else { return false };
        // Ground under a brush is another one in the next frame, and its coarser levels take five times as long as the finest.
        let finest_only = keep == Keep::Passing && matches!(source, MeshSource::Terrain(_) | MeshSource::Made(_));
        let options = as_tried(&source, CookOptions { finest_only, ..options });
        // What is kept already is as good as a passing step.
        if *key == request_key(&source, &options, Keep::Final) || *key == request_key(&source, &options, keep) {
            return true;
        }
        if matches!(self.meshes.update(ticket), Some(CookState::Waiting | CookState::Cooking { .. })) {
            return false;
        }
        let before = match self.meshes.state(ticket) {
            Some(CookState::Ready(before)) => Some(before),
            _ => None,
        };
        // The new request comes first, so that what both need is not made twice.
        let old = self.meshes.tickets.remove(&ticket.0);
        self.models.remove(&ticket.0);
        self.start(ticket.0, source, options, keep, SOON);
        if let Some(holder) = self.meshes.tickets.get_mut(&ticket.0) {
            holder.before = before;
        }
        if let Some(old) = old {
            self.meshes.forget(&old.key);
        }
        true
    }

    fn start(&mut self, ticket: u64, source: MeshSource, options: CookOptions, keep: Keep, rank: u32) {
        let key = request_key(&source, &options, keep);
        let title = match &source {
            MeshSource::File(path) => path.as_str().to_owned(),
            MeshSource::Block(_) => "block".into(),
            MeshSource::Cut(_) => "cut block".into(),
            MeshSource::Pieces(pieces) => pieces.title(),
            MeshSource::Terrain(_) => "terrain section".into(),
            MeshSource::Made(recipe) => recipe.title().into(),
        };
        let source_file = match &source {
            MeshSource::File(asset) => Some(asset.clone()),
            _ => None,
        };
        // Nothing collides with what is only cooked ahead.
        if rank != AHEAD {
            self.collected = None;
            if let Some(asset) = &source_file {
                self.models.insert(ticket, asset.clone());
            }
        }
        let kitchen = self.kitchen.clone();
        let run = move |live: &Arc<Live>, queue: &Arc<Queue>| {
            let cooked = kitchen.mesh(&source, &options, keep, live, &Lanes::new(queue.clone(), live.clone()));
            // In a browser it is a future, and pieces aren't prepared for breaking there.
            #[cfg(not(target_arch = "wasm32"))]
            let cooked = cooked.map(|mut cooked| {
                if let MeshSource::Pieces(pieces) = &source {
                    cooked.fragments = crate::components3d::CookedFragments::prepared(cooked.mesh.rig(), pieces.cutting.scale);
                }
                cooked
            });
            cooked
        };
        let shelf = match &source_file {
            // A model is opened once for all of its parts. A prefab opens many.
            Some(file) if file.split().1.is_some() && !file.is_in_prefab() => Some(self.kitchen.shelf(file.file())),
            _ => None,
        };
        let whole = source_file.is_some() && shelf.is_none();
        self.meshes.request(ticket, key, title, Order { run: Arc::new(run), shelf, whole }, rank, &self.queue);
    }

    /// The same for a texture that a material names itself, rather than one that came with a model.
    /// Ask [`texture_state`](Self::texture_state) how it is going.
    pub fn request_texture(&mut self, source: TextureSource, kind: TextureKind) -> CookTicket {
        self.start_texture(source, kind, SOON)
    }

    fn start_texture(&mut self, source: TextureSource, kind: TextureKind, rank: u32) -> CookTicket {
        let kitchen = self.kitchen.clone();
        let (key, title) = (format!("{source:?} {kind:?}"), source.title());
        let run = move |live: &Arc<Live>, _: &Arc<Queue>| kitchen.texture(&source, kind, live);
        self.tickets += 1;
        self.textures.request(
            self.tickets,
            key,
            title,
            Order { run: Arc::new(run), shelf: None, whole: false },
            rank,
            &self.queue,
        )
    }

    /// Cooks all of this while nobody asks for anything else, the first ones first, and lets nobody have it. Whoever asks for
    /// one of them finds it in the cache. It takes the place of what is left of an earlier list. What has been cooked ahead
    /// already is only cooked again after one of its files has [changed](Self::changed).
    ///
    /// It only goes on while [`tend_ahead`](Self::tend_ahead) is called.
    pub fn cook_ahead(&mut self, list: impl IntoIterator<Item = CookAhead>) {
        let running: Vec<_> = self.ahead.running.iter().map(|(_, one)| one.key()).collect();
        let mut known = std::collections::HashSet::new();
        let before = self.ahead.waiting.len();
        self.ahead.waiting = list
            .into_iter()
            .filter(|one| {
                let key = one.key();
                !self.ahead.done.contains_key(&key) && !running.contains(&key) && known.insert(key)
            })
            .collect();
        self.ahead.waiting.reverse();
        self.ahead.all = (self.ahead.all + self.ahead.waiting.len()).saturating_sub(before);
        self.tend_ahead();
    }

    /// Goes on with what is [cooked ahead](Self::cook_ahead), and says how much of it is left. Costs next to nothing, so call it
    /// in every frame or a few times a second.
    pub fn tend_ahead(&mut self) -> AheadLeft {
        for at in (0..self.ahead.running.len()).rev() {
            let (ticket, one) = &self.ahead.running[at];
            let ticket = *ticket;
            // Those that failed are told to whoever asks for them.
            let (files, collision) = match one {
                CookAhead::Mesh { colliders, .. } => match self.meshes.update(ticket) {
                    Some(CookState::Waiting | CookState::Cooking { .. }) => continue,
                    Some(CookState::Ready(cooked)) if !colliders.is_empty() => (self.meshes.files(ticket), Some(cooked.collision)),
                    _ => (self.meshes.files(ticket), None),
                },
                CookAhead::Texture(..) => match self.textures.update(ticket) {
                    Some(CookState::Waiting | CookState::Cooking { .. }) => continue,
                    _ => (self.textures.files(ticket), None),
                },
            };
            let (_, one) = self.ahead.running.swap_remove(at);
            if let (Some(mesh), CookAhead::Mesh { source, colliders, .. }) = (collision, &one) {
                self.keep_shapes(source, mesh, colliders.clone());
            }
            // Nobody has asked for it, so it doesn't stay in memory.
            self.meshes.drop_ticket(ticket);
            self.textures.drop_ticket(ticket);
            self.ahead.done.insert(one.key(), (one, files));
        }
        while self.ahead.running.len() < RUNNING_AHEAD
            && let Some(one) = self.ahead.waiting.pop()
        {
            let ticket = match &one {
                CookAhead::Mesh { source, plant, plant_sky, .. } => {
                    self.tickets += 1;
                    let options = as_tried(source, CookOptions { plant: *plant, plant_sky: *plant_sky, ..CookOptions::default() });
                    self.start(self.tickets, source.clone(), options, Keep::Final, AHEAD);
                    CookTicket(self.tickets)
                }
                CookAhead::Texture(source, kind) => self.start_texture(source.clone(), *kind, AHEAD),
            };
            self.ahead.running.push((ticket, one));
        }
        let left = self.ahead.waiting.len() + self.ahead.running.len() + self.ahead.shapes.load(Ordering::Acquire);
        if left == 0 {
            self.ahead.all = 0;
        }
        AheadLeft { left, all: self.ahead.all.max(left) }
    }

    /// Has the shapes of a large model made and kept on the disk.
    fn keep_shapes(&self, source: &MeshSource, mesh: Arc<CollisionMesh>, sizes: Vec<(Vec3, bool)>) {
        let Some(store) = self.shapes.clone().filter(|_| mesh.indices.len() > SMALL) else { return };
        /// Counts also when the worker panics or never gets to it.
        struct Counted(Arc<AtomicUsize>);
        impl Drop for Counted {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Release);
            }
        }
        self.ahead.shapes.fetch_add(1, Ordering::Relaxed);
        let counted = Counted(self.ahead.shapes.clone());
        let title = match source {
            MeshSource::File(path) => format!("Collision of {}", path.as_str()),
            _ => "Collision of a block".into(),
        };
        let make = move |_: WorkContext| {
            shape_of_mesh(&mesh, Some(store)).1.keep(&sizes);
            drop(counted);
            Ok(())
        };
        self.queue.work.start(job_key(), title, make, None, false);
    }

    /// Lets the models that wait be cooked in the order of their distance. `distance` says how far a model is from whoever
    /// looks at the scene, and `None` for one that isn't in it. Those keep their place in front. Call it now and then while the
    /// camera moves.
    pub fn nearest_first(&self, distance: &dyn Fn(&AssetPath) -> Option<f32>) {
        let mut ranks = HashMap::<*const Live, u32>::new();
        for (ticket, path) in &self.models {
            let Some((_, entry)) = self.meshes.find(CookTicket(*ticket)) else { continue };
            if !matches!(entry.job.state(), CookState::Waiting) {
                continue;
            }
            let rank = distance(path).map_or(SOON, rank_at);
            let nearest = ranks.entry(Arc::as_ptr(&entry.job.live)).and_modify(|known| *known = rank.min(*known)).or_insert(rank);
            entry.job.live.rank.store(*nearest, Ordering::Relaxed);
        }
    }

    /// `None` for a ticket this service never gave out, or that was released. A mesh that is being cooked again
    /// stays [`Ready`](CookState::Ready). Its [`id`](CookedMesh::id), materials and textures tell what changed.
    pub fn state(&self, ticket: CookTicket) -> Option<CookState> {
        self.meshes.state(ticket)
    }

    pub fn texture_state(&self, ticket: CookTicket) -> Option<CookState<TextureFile>> {
        self.textures.state(ticket)
    }

    /// How the newest cook is going, even while [`state`](Self::state) still gives the mesh before it. This is
    /// where to look for the reason when an edited file no longer cooks.
    pub fn update(&self, ticket: CookTicket) -> Option<CookState> {
        self.meshes.update(ticket)
    }

    /// Requests all enabled path sections, including ones without collision. Returns whether any still need cooking.
    pub fn prepare_path_cooks(&mut self, world: &World) -> bool {
        let mut waiting = false;
        for (_, section) in world.query::<MadeSection3D>().filter(|(id, section)| {
            section.family == SectionFamily::Path && world.hierarchy_enabled(*id)
        }) {
            let ticket = self.made_collision(&section.life, &section.recipe).ticket;
            waiting |= matches!(self.update(ticket), Some(CookState::Waiting | CookState::Cooking { .. }));
        }
        waiting
    }

    /// Why sections of this path could not be cooked. Does not start a new cook.
    pub fn path_cook_issues(&self, world: &World, path: EntityId) -> Vec<String> {
        let mut faults = Vec::new();
        for &child in world.children_of(path).unwrap_or_default() {
            let Some(section) = world.get::<MadeSection3D>(child).filter(|section| section.family == SectionFamily::Path) else {
                continue;
            };
            let source = MeshSource::Made(section.recipe.clone());
            let options = as_tried(&source, CookOptions::default());
            let passing = CookOptions { finest_only: true, ..options.clone() };
            let failed = |options, keep| {
                let entry = self.meshes.entries.get(&request_key(&source, options, keep))?;
                match entry.job.state() {
                    CookState::Failed(CookFailure::Cancelled) => None,
                    CookState::Failed(why) => Some(why.to_string()),
                    _ => None,
                }
            };
            if let Some(mut why) = failed(&options, Keep::Final).or_else(|| failed(&passing, Keep::Passing)) {
                if matches!(section.recipe.as_ref(), MadeMesh::Bent { .. }) {
                    why.push_str(". Try Repeat for this model");
                }
                if !faults.contains(&why) {
                    faults.push(why);
                }
            }
        }
        faults
    }

    /// How much work a mesh is against others. A model goes by the size of its file, so it is known before anybody reads it.
    pub fn effort(&self, source: &MeshSource) -> f32 {
        match source {
            MeshSource::File(path) => self.kitchen.effort(path),
            MeshSource::Block(_) | MeshSource::Cut(_) | MeshSource::Terrain(_) | MeshSource::Made(_) => 1.0,
            MeshSource::Pieces(pieces) => match &pieces.of {
                Whole::Model(path) => self.kitchen.effort(path),
                Whole::Block(_) | Whole::Made(_) => 1.0,
            },
        }
    }

    pub fn texture_update(&self, ticket: CookTicket) -> Option<CookState<TextureFile>> {
        self.textures.update(ticket)
    }

    /// Leaves no half-written file behind. Does nothing to a request that has ended, and the cook goes on while
    /// another ticket waits for it.
    pub fn cancel(&mut self, ticket: CookTicket) {
        self.collected = None;
        self.meshes.cancel(ticket);
        self.textures.cancel(ticket);
    }

    /// Cancels the request if it is not finished and forgets the ticket. Cooked files stay in the cache.
    pub fn release(&mut self, ticket: CookTicket) {
        self.collected = None;
        self.models.remove(&ticket.0);
        self.meshes.release(ticket);
        self.textures.release(ticket);
    }

    /// The project's watcher saw this file change, appear or go, so whatever came from it is cooked again. For a
    /// folder that means everything in it, and an empty path stands for the whole project.
    pub fn changed(&mut self, path: &AssetPath) {
        self.kitchen.changed(path);
        self.meshes.changed(path, &self.queue);
        self.textures.changed(path, &self.queue);
        self.masks.changed(path, &self.queue);
        self.heights.changed(path, &self.queue);
        // A tile that is new is nobody's file yet, but its folder is.
        for folder in self.height_tickets.keys().filter(|folder| *folder != path && is_under(path.as_str(), folder.as_str())) {
            self.heights.changed(folder, &self.queue);
        }
        self.looks.changed(path, &self.queue);
        let is_of = |files: &[String]| files.iter().any(|file| is_under(file, path.as_str()));
        let again: Vec<_> = self.ahead.done.extract_if(|_, (_, files)| is_of(files)).map(|(_, (one, _))| one).collect();
        self.ahead.all += again.len();
        self.ahead.waiting.extend(again);
    }

    /// Whether a file that was changed is still being read or cooked anew. What came from it before stands in for it meanwhile.
    pub fn is_renewing(&self) -> bool {
        self.meshes.is_renewing() || self.textures.is_renewing() || self.masks.is_renewing() || self.heights.is_renewing() || self.looks.is_renewing()
    }

    /// The newest read of a requested growth file, without the last good result a viewport may still be drawing.
    pub fn growth_update(&self, path: &AssetPath) -> Option<CookState<Arc<GrowthFile3D>>> {
        let ticket = *self.look_tickets.get(&(LookKind::Growth, path.clone()))?;
        match self.looks.update(ticket)? {
            CookState::Ready(LookFile::Growth { paint, .. }) => Some(CookState::Ready(paint)),
            CookState::Ready(_) => None,
            CookState::Waiting => Some(CookState::Waiting),
            CookState::Cooking { progress } => Some(CookState::Cooking { progress }),
            CookState::Failed(failure) => Some(CookState::Failed(failure)),
        }
    }

    /// The file time and size taken before the newest successful read of this growth source.
    pub fn growth_stamp(&self, path: &AssetPath) -> Option<(Option<std::time::SystemTime>, u64)> {
        let ticket = *self.look_tickets.get(&(LookKind::Growth, path.clone()))?;
        match self.looks.update(ticket)? {
            CookState::Ready(LookFile::Growth { stamp, .. }) => stamp,
            _ => None,
        }
    }

    /// Reads the masks of the ground in `world`, so that [`Terrain3D::under`](crate::components3d::Terrain3D::under) knows
    /// them, also after a file has changed.
    fn provide_masks(&mut self, world: &mut World) {
        let mut masks = std::mem::take(world.resources.get_or_default::<GroundMasks3D>());
        let mut is_new = false;
        for (path, file) in masks.wanted(world) {
            let ticket = match self.mask_tickets.get(path) {
                Some(ticket) => *ticket,
                None => {
                    let (kitchen, from) = (self.kitchen.clone(), path.clone());
                    let run = move |live: &Arc<Live>, _: &Arc<Queue>| kitchen.mask(&from, live);
                    let order = Order { run: Arc::new(run), shelf: None, whole: false };
                    self.tickets += 1;
                    let (key, title) = (path.as_str().to_owned(), path.as_str().to_owned());
                    let ticket = self.masks.request(self.tickets, key, title, order, SOON, &self.queue);
                    self.mask_tickets.insert(path.clone(), ticket);
                    ticket
                }
            };
            if let Some(CookState::Ready(paint)) = self.masks.state(ticket)
                && file.as_ref().is_none_or(|file| !Arc::ptr_eq(file, &paint))
            {
                *file = Some(paint);
                is_new = true;
            }
        }
        if is_new {
            masks.follow_files();
        }
        world.resources.insert(masks);
        if is_new {
            world.note_given();
        }
    }

    /// Reads the heights of the terrains in `world`, also after a file has changed.
    fn provide_heights(&mut self, world: &mut World) {
        let mut heights = std::mem::take(world.resources.get_or_default::<TerrainHeights3D>());
        let mut is_new = false;
        for folder in heights.wanted(world) {
            let ticket = match self.height_tickets.get(&folder) {
                Some(ticket) => *ticket,
                None => {
                    let (kitchen, from) = (self.kitchen.clone(), folder.clone());
                    let run = move |live: &Arc<Live>, _: &Arc<Queue>| kitchen.heights(&from, live);
                    let order = Order { run: Arc::new(run), shelf: None, whole: false };
                    self.tickets += 1;
                    let (key, title) = (folder.as_str().to_owned(), folder.as_str().to_owned());
                    let ticket = self.heights.request(self.tickets, key, title, order, SOON, &self.queue);
                    self.height_tickets.insert(folder.clone(), ticket);
                    ticket
                }
            };
            if let Some(CookState::Ready(file)) = self.heights.state(ticket) {
                is_new |= heights.bring(&folder, &file);
            }
        }
        is_new |= heights.dig(world);
        heights.paint_roads(world);
        *world.resources.get_or_default() = heights;
        if is_new {
            world.note_given();
        }
    }

    /// Reads the color tables, the masks for lenses and the grooms that `world` names, also after a file has changed.
    /// [`provide_collisions`](Self::provide_collisions) does it too.
    pub fn provide_looks(&mut self, world: &mut World) {
        let mut files = std::mem::take(world.resources.get_or_default::<LookFiles3D>());
        let (mut is_new, mut grooms_to_come, mut growth_to_come, mut read_grooms) = (false, 0, false, vec![]);
        for (key, file) in files.wanted(world) {
            let ticket = match self.look_tickets.get(key) {
                Some(ticket) => *ticket,
                None => {
                    let (kitchen, (kind, from)) = (self.kitchen.clone(), key.clone());
                    let title = from.as_str().to_owned();
                    let run = move |live: &Arc<Live>, _: &Arc<Queue>| kitchen.look(&from, kind, live);
                    let order = Order { run: Arc::new(run), shelf: None, whole: false };
                    self.tickets += 1;
                    let ticket = self.looks.request(self.tickets, format!("{key:?}"), title, order, SOON, &self.queue);
                    self.look_tickets.insert(key.clone(), ticket);
                    ticket
                }
            };
            let state = self.looks.state(ticket);
            match &state {
                Some(CookState::Ready(_)) if key.0 == LookKind::Groom => read_grooms.push((key.1.clone(), None)),
                Some(CookState::Failed(why)) if key.0 == LookKind::Groom && !matches!(why, CookFailure::Cancelled) => {
                    read_grooms.push((key.1.clone(), Some(why.to_string())));
                }
                _ => {}
            }
            match state {
                Some(CookState::Ready(read)) if file.as_ref().is_none_or(|file| !file.is(&read)) => {
                    *file = Some(read);
                    is_new = true;
                }
                Some(CookState::Waiting | CookState::Cooking { .. }) if file.is_none() && key.0 == LookKind::Groom => grooms_to_come += 1,
                Some(CookState::Waiting | CookState::Cooking { .. }) if key.0 == LookKind::Growth => growth_to_come = true,
                _ => {}
            }
        }
        files.grooms_to_come = grooms_to_come;
        files.growth_to_come = growth_to_come;
        for (path, fault) in read_grooms {
            files.note_groom(&path, fault);
        }
        world.resources.insert(files);
        if is_new {
            world.note_given();
        }
    }

    /// Has everything in `world` cut that can break, lets physics know the pieces, and says how many things aren't cut yet.
    /// [`provide_collisions`](Self::provide_collisions) does it too.
    pub fn provide_pieces(&mut self, world: &mut World) -> usize {
        let Some(all) = world.resources.get_mut::<Pieces3D>() else { return 0 };
        let mut all = std::mem::take(all);
        // Read first, so that a job that ends in the meantime is seen the next time.
        let ended = self.queue.ended.load(Ordering::Acquire);
        for made in all.wanted(world) {
            if made.asked == Some(ended) {
                continue;
            }
            let place = Arc::as_ptr(&made.pieces) as usize;
            let ticket = match self.pieces.get(&place) {
                Some((_, ticket)) => *ticket,
                None => {
                    let ticket = self.request(MeshSource::Pieces(made.pieces.clone()), CookOptions::default());
                    self.pieces.insert(place, (Arc::downgrade(&made.pieces), ticket));
                    ticket
                }
            };
            match self.state(ticket) {
                Some(CookState::Ready(cooked)) => match &cooked.fragments {
                    Some(prepared) => made.answer_prepared(prepared),
                    None => made.answer(Ok(cooked.mesh.rig())),
                },
                Some(CookState::Failed(why)) => made.answer(Err(why.to_string())),
                _ => {}
            }
            made.asked = Some(ended);
        }
        let mut gone = vec![];
        self.pieces.retain(|_, (pieces, ticket)| {
            let stays = pieces.strong_count() > 0;
            if !stays {
                gone.push(*ticket);
            }
            stays
        });
        gone.into_iter().for_each(|ticket| self.release(ticket));
        for (pieces, scale) in all.tell(world) {
            // The first blow would have to wait for them otherwise.
            let make = move |_: WorkContext| {
                pieces.work_out(scale);
                Ok(())
            };
            self.queue.work.start(job_key(), "Building shapes of breakable objects", make, None, false);
        }
        let uncut = all.uncut();
        world.resources.insert(all);
        uncut
    }

    /// Lets the colliders in `world` that take their shape from a [`Mesh3D`](crate::components3d::Mesh3D)
    /// use what is cooked, also after a recook, and lets the animators know how long their clips are. Call it before
    /// each tick, for every world. It allocates nothing while there is nothing new. If a model was requested with
    /// several options, the oldest request counts.
    pub fn provide_collisions(&mut self, world: &mut World) {
        self.provide_masks(world);
        self.provide_heights(world);
        self.provide_looks(world);
        self.provide_pieces(world);
        self.collect();
        let store = &self.shapes;
        if !self.failed_models.is_empty() {
            let shapes = world.resources.get_or_default::<MeshShapes3D>();
            for (asset, why) in &self.failed_models {
                shapes.fail_mesh(asset, why.clone());
            }
        }
        for (asset, collision) in &mut self.collisions {
            let shape = |world: &World| world.resources.get::<MeshShapes3D>().and_then(|shapes| shapes.get(asset));
            if collision.shape.is_none() || shape(world) != collision.shape {
                let (key, solid) = collision.solid.shape(&collision.mesh, store);
                provide_shape(world, asset, &collision.mesh, *key, solid.clone());
                world.resources.get_or_default::<MeshShapes3D>().give_growth_materials(asset, &collision.growth_materials);
                collision.shape = shape(world);
            }
            let rig = world.resources.get::<Rigs3D>().and_then(|rigs| rigs.get(asset));
            if rig.map(Arc::as_ptr) != collision.rig.as_ref().map(Arc::as_ptr) {
                provide_rig_with(world, asset, collision.rig.as_ref(), collision.rig_file.as_deref());
                provide_events(world, asset, &collision.events);
            }
        }
        let generated = show_path_geometry(world) | crate::components3d::show_buildings(world);
        let repeated = lay_path_meshes(world);
        if repeated || generated {
            world.note_given();
        }
        self.provide_made_collisions(world);
    }

    fn cooked_building(&mut self, world: &World, id: crate::scene::EntityId) -> Option<CookedMesh> {
        let section = world.entity(id)?.enabled_components::<MadeSection3D>()
            .find(|section| section.family == SectionFamily::Building)?;
        let ticket = self.made_collision(&section.life, &section.recipe).ticket;
        let CookState::Ready(mesh) = self.meshes.state(ticket)? else { return None };
        Some(mesh)
    }

    /// The cooked triangles used by placement and measurement for an active building.
    pub fn building_mesh(&mut self, world: &World, id: crate::scene::EntityId) -> Option<Arc<CollisionMesh>> {
        Some(self.cooked_building(world, id)?.collision)
    }

    /// Bounds in the building's own space, stored in the cooked mesh header.
    pub fn building_bounds(&mut self, world: &World, id: crate::scene::EntityId) -> Option<[Vec3; 2]> {
        let mesh = self.cooked_building(world, id)?;
        let header = mesh.mesh.header();
        Some([Vec3::from(header.bounds_min), Vec3::from(header.bounds_max)])
    }

    /// Whether any visible building is still waiting for the triangles used by the editor tools.
    pub fn building_meshes_pending(&mut self, world: &World) -> bool {
        let mut pending = false;
        for (id, entity) in world.iter() {
            if !world.hierarchy_enabled(id) {
                continue;
            }
            let Some(section) = entity.enabled_components::<MadeSection3D>()
                .find(|section| section.family == SectionFamily::Building) else { continue };
            let ticket = self.made_collision(&section.life, &section.recipe).ticket;
            pending |= matches!(self.meshes.state(ticket), Some(CookState::Waiting | CookState::Cooking { .. }));
        }
        pending
    }

    fn made_collision(&mut self, life: &Arc<()>, recipe: &Arc<MadeMesh>) -> &mut MadeCollision {
        let address = Arc::as_ptr(life) as usize;
        if !self.made.contains_key(&address) {
            let ticket = self.request(MeshSource::Made(recipe.clone()), CookOptions::default());
            self.made.insert(address, MadeCollision { life: Arc::downgrade(life), ticket, geometry: None });
        }
        self.made.get_mut(&address).unwrap()
    }

    fn provide_made_collisions(&mut self, world: &mut World) {
        let mut ready = Vec::new();
        for (id, section) in world.query::<MadeSection3D>().filter(|(id, section)| needs_made_collider(world, *id, section)) {
            let building = section.family == SectionFamily::Building;
            let address = Arc::as_ptr(&section.life) as usize;
            let ticket = self.made_collision(&section.life, &section.recipe).ticket;
            let Some(CookState::Ready(mesh)) = self.meshes.state(ticket) else { continue };
            if mesh.collision.indices.is_empty() {
                continue;
            }
            let entry = self.made.get_mut(&address).unwrap();
            let (cooked, solid) = entry.geometry.get_or_insert_with(|| (mesh.id, Arc::new(Solid::default())));
            if *cooked != mesh.id {
                *solid = Arc::new(Solid::default());
                *cooked = mesh.id;
            }
            let large = mesh.collision.indices.len() > SMALL;
            if large && solid.shape.get().is_none() {
                if solid.workers.load(Ordering::Acquire) == 0 {
                    let scale = crate::physics3d::pose::world_pose(world, id).map_or(Vec3::ONE, |pose| pose.scale);
                    let (collision, making, store) = (mesh.collision.clone(), Making::new(solid), self.shapes.clone());
                    let make = move |_: WorkContext| {
                        making.0.shape(&collision, &store).1.work_out(&[(scale.abs(), false)]);
                        Ok(())
                    };
                    self.queue.work.start(job_key(), format!("Collision of {}", section.recipe.title()), make, None, false);
                    #[cfg(target_arch = "wasm32")]
                    self.queue.work.pump();
                }
                continue;
            }
            if large && solid.workers.load(Ordering::Acquire) > 0 {
                continue;
            }
            let (key, shape) = solid.shape(&mesh.collision, &self.shapes);
            let collider = world.get::<Collider3D>(id);
            let old = collider.and_then(|collider| collider.geometry);
            let inserted = world.resources.get::<Physics3D>().is_some_and(|physics| physics.shapes().get(*key).is_some());
            if old != Some(*key) || !inserted {
                ready.push((id, old, *key, shape.clone(), building));
            }
        }

        let mut retired = Vec::new();
        for (id, old, key, shape, building) in ready {
            let shapes = world.resources.get_or_default::<Physics3D>().shapes_mut();
            if shapes.get(key).is_none() {
                shapes.insert_shared(key, shape);
            }
            if let Some(collider) = world.get_mut::<Collider3D>(id) {
                collider.geometry = Some(key);
            } else {
                world.add(id, Collider3D { shape: ColliderShape3D::Mesh, geometry: Some(key), ..Collider3D::default() });
                if building && world.get::<crate::components3d::BuildingCollider3D>(id).is_none() {
                    world.add(id, crate::components3d::BuildingCollider3D);
                }
            }
            retired.extend(old.filter(|old| *old != key));
            world.note_given();
        }
        forget_unused(world, &retired);

        let mut gone = Vec::new();
        self.made.retain(|_, collision| {
            let live = collision.life.strong_count() > 0;
            if !live {
                gone.push(collision.ticket);
            }
            live
        });
        for ticket in gone {
            self.release(ticket);
        }
    }

    /// Lets workers make the shapes of large models at the sizes that colliders in `world` have, and says how many models
    /// they are still at. [`provide_collisions`](Self::provide_collisions) makes at once what isn't there. `starts` is for the
    /// first time that a game asks at a start.
    pub fn prepare_collisions(&mut self, world: &World, starts: bool) -> usize {
        self.collect();
        let mut busy = 0;
        for (_, section) in world.query::<MadeSection3D>().filter(|(id, section)| needs_made_collider(world, *id, section)) {
            let ticket = self.made_collision(&section.life, &section.recipe).ticket;
            let waiting = match self.meshes.state(ticket) {
                Some(CookState::Waiting | CookState::Cooking { .. }) => true,
                Some(CookState::Ready(mesh)) if mesh.collision.indices.len() > SMALL => self.made
                    .get(&(Arc::as_ptr(&section.life) as usize)).and_then(|part| part.geometry.as_ref())
                    .is_none_or(|(id, solid)| *id != mesh.id || solid.shape.get().is_none() || solid.workers.load(Ordering::Acquire) > 0),
                _ => false,
            };
            busy += usize::from(waiting);
        }
        let large = |collision: &Collision| collision.mesh.indices.len() > SMALL;
        if !self.collisions.values().any(large) {
            return busy;
        }
        let mut wanted = wanted_of_meshes(world);
        for (asset, Collision { mesh, solid, asked, .. }) in self.collisions.iter_mut().filter(|(_, collision)| large(collision)) {
            if starts {
                // The world before this one has taken what was made for it.
                *asked = None;
            }
            let mut sizes = wanted.remove(asset).unwrap_or_default();
            sizes.retain(|size| !asked.as_ref().is_some_and(|asked| asked.contains(size)));
            if asked.is_none() || !sizes.is_empty() {
                asked.get_or_insert_default().extend(&sizes);
                let (mesh, making, store) = (mesh.clone(), Making::new(solid), self.shapes.clone());
                let make = move |_: WorkContext| {
                    making.0.shape(&mesh, &store).1.work_out(&sizes);
                    drop(making);
                    Ok(())
                };
                self.queue.work.start(job_key(), format!("Collision of {}", asset.as_str()), make, None, false);
                // Work has no thread there. Files that arrive run it, but this may come after the last of them.
                #[cfg(target_arch = "wasm32")]
                self.queue.work.pump();
            }
            busy += usize::from(solid.workers.load(Ordering::Acquire) > 0);
        }
        busy
    }

    /// Finds what the models that are ready collide with.
    fn collect(&mut self) {
        self.meshes.clear();
        self.textures.clear();
        // Read first, so that a job that ends in the meantime is seen the next time.
        let ended = self.queue.ended.load(Ordering::Acquire);
        if self.collected != Some(ended) {
            self.collected = Some(ended);
            let mut before = std::mem::take(&mut self.collisions);
            self.failed_models.clear();
            let mut active = std::collections::BTreeSet::new();
            for (ticket, asset) in &self.models {
                match self.meshes.state(CookTicket(*ticket)) {
                    Some(CookState::Ready(cooked)) => {
                        active.insert(asset.clone());
                        if self.collisions.contains_key(asset) {
                            continue;
                        }
                        let old = before.remove(asset).filter(|old| old.id == cooked.id);
                        let (shape, solid, asked) = old.map_or_else(Default::default, |old| {
                            let same = Arc::ptr_eq(&old.growth_materials.0, &cooked.slots) && Arc::ptr_eq(&old.growth_materials.1, &cooked.materials);
                            (old.shape.filter(|_| same), old.solid, old.asked)
                        });
                        let rig = cooked.mesh.rig().cloned();
                        let (rig_file, events) = (cooked.rig_file.clone(), cooked.events.clone());
                        let growth_materials = (cooked.slots, cooked.materials);
                        let collision = Collision { id: cooked.id, mesh: cooked.collision, growth_materials, shape, solid, asked, rig, rig_file, events };
                        self.collisions.insert(asset.clone(), collision);
                    }
                    Some(CookState::Waiting | CookState::Cooking { .. }) => {
                        active.insert(asset.clone());
                    }
                    Some(CookState::Failed(why)) if !matches!(why, CookFailure::Cancelled) => {
                        self.failed_models.entry(asset.clone()).or_insert_with(|| why.to_string());
                    }
                    _ => {}
                }
            }
            self.failed_models.retain(|asset, _| !active.contains(asset));
        }
    }
}

fn needs_made_collider(world: &World, id: EntityId, section: &MadeSection3D) -> bool {
    if !section.collision || !world.hierarchy_enabled(id) {
        return false;
    }
    if section.family != SectionFamily::Building {
        return true;
    }
    let uses_authored_shape = world.get::<Collider3D>(id).is_some()
        && world.get::<crate::components3d::BuildingCollider3D>(id).is_none();
    !uses_authored_shape && !crate::components3d::previews_building(world, id)
}

/// HORIZON_BRICK_MODELS lists project paths and the gaps and millimetres to try on each.
/// For example, "models/oak.gltf=1/36;models/stand.gltf=6/0". Every part uses its file's entry.
fn brick_choices(list: &str, file: &str) -> Option<(u8, u16)> {
    list.split(';').find_map(|entry| {
        let (path, sizes) = entry.trim().split_once('=')?;
        if path != file {
            return None;
        }
        let (gaps, mm) = sizes.split_once('/')?;
        Some((gaps.parse().ok()?, mm.parse().ok()?))
    })
}

/// The bricks of a tree have one more size between the two finest, where its crown would change visibly at once. Several trees in
/// one mesh are only seen from where the coarser ones are in use. Grouping the octants takes a moment and saves bricks at the same
/// look. HORIZON_BRICK_MODELS has the last word on a model.
fn bricks_of(source: &MeshSource, plant: Option<PlantSway>, mut bricks: BrickOptions) -> BrickOptions {
    use crate::render3d::trial::{BRICK_FINE, BRICK_OFFSETS, BRICK_STEPS};
    static MODELS: OnceLock<String> = OnceLock::new();
    let MeshSource::File(path) = source else { return bricks };
    if !BRICK_FINE.on() && !BRICK_OFFSETS.on() && !BRICK_STEPS.on() {
        return bricks;
    }
    let list = MODELS.get_or_init(|| std::env::var("HORIZON_BRICK_MODELS").unwrap_or_default());
    let is_tree = plant.is_some_and(|plant| plant.kind == PlantKind::Tree);
    let usual = is_tree.then_some((u8::from(!path.is_in_prefab()), 0));
    if let Some((gaps, mm)) = brick_choices(list, path.split().0).or(usual) {
        if BRICK_STEPS.on() {
            bricks.gaps |= gaps;
        }
        if BRICK_FINE.on() && mm != 0 {
            bricks.fine_mm = mm;
        }
        bricks.offsets |= BRICK_OFFSETS.on();
    }
    bricks
}

/// The options with what a trial changes in them.
fn as_tried(source: &MeshSource, options: CookOptions) -> CookOptions {
    use crate::render3d::trial::{CUT_LEAVES, LAST_BRICKS, LAST_TRIANGLES, MIXED_BRICKS, PACKED_MESHES, PLANT_SKY};
    crate::render3d::trial::begin();
    let mixed_bricks = options.mixed_bricks || MIXED_BRICKS.on();
    let cut_leaves = options.cut_leaves || CUT_LEAVES.on();
    let last_bricks = options.last_bricks || LAST_BRICKS.on();
    let last_triangles = options.last_triangles || LAST_TRIANGLES.on();
    CookOptions {
        collision_error: if matches!(source, MeshSource::Made(recipe) if recipe.exact_collision()) { 0.0 } else { options.collision_error },
        packed: options.packed || PACKED_MESHES.on(),
        bricks: bricks_of(source, options.plant, options.bricks),
        whole_shells: options.whole_shells || matches!(source, MeshSource::Pieces(_)),
        plant_sky: options.plant_sky || (matches!(source, MeshSource::File(_)) && PLANT_SKY.on()),
        mixed_bricks,
        cut_leaves,
        last_bricks,
        last_triangles,
        ..options
    }
}

/// Equal requests have equal keys.
fn request_key(source: &MeshSource, options: &CookOptions, keep: Keep) -> String {
    let CookOptions { collision_error, sdf_resolution: _, min_grid_step, plant, packed, mixed_bricks, bricks, cut_leaves, last_bricks, last_triangles, whole_shells, finest_only, plant_sky } = options;
    let tried = (packed, mixed_bricks, bricks, cut_leaves, last_bricks, last_triangles, whole_shells, finest_only, plant_sky);
    let options = (collision_error.to_bits(), min_grid_step.to_bits(), plant, tried);
    let source = match source {
        MeshSource::File(path) => format!("{path:?}"),
        MeshSource::Block(spec) => match spec.canonical().0 {
            // All blocks that cannot be built have the same key, but not the same reason.
            key if key == Default::default() => format!("{spec:?}"),
            key => format!("{key:?}"),
        },
        MeshSource::Cut(tree) => format!("{tree:?}"),
        MeshSource::Pieces(pieces) => format!("{pieces:?}"),
        MeshSource::Terrain(part) => part_key(part).to_string(),
        MeshSource::Made(recipe) => recipe.key().to_string(),
    };
    format!("{source} {options:?} {keep:?}")
}

/// What the service and a running job tell each other.
#[derive(Default)]
pub(super) struct Live {
    cancelled: AtomicBool,
    /// Those with the lowest one are begun first. [`SOON`] unless somebody says something else.
    rank: AtomicU32,
    /// The bits of an `f32`.
    progress: AtomicU32,
    /// Every file the job has looked at, also those that are missing.
    files: Mutex<Vec<String>>,
    context: OnceLock<WorkContext>,
}

impl Live {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || self.context.get().is_some_and(WorkContext::is_cancelled)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<(), CookFailure> {
        if self.is_cancelled() { Err(CookFailure::Cancelled) } else { Ok(()) }
    }

    /// Call it before the file is read. A change after that starts the job again.
    pub fn uses(&self, path: &str) {
        let mut files = locked(&self.files);
        if !files.iter().any(|known| known == path) {
            files.push(path.into());
        }
    }

    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }

    /// Never goes back.
    pub fn report(&self, progress: f32) {
        // Positive floats are in the same order as their bits.
        let progress = progress.clamp(0.0, 1.0);
        let before = self.progress.fetch_max(progress.to_bits(), Ordering::Relaxed);
        // The work list redraws for every report, so only whole percents count.
        if let Some(context) = self.context.get()
            && (f32::from_bits(before) * 100.0) as u32 != (progress * 100.0) as u32
            && f32::from_bits(before) < progress
        {
            context.report(progress, None);
        }
    }

    /// Whether a changed file or folder is one the job has looked at. Some file systems ignore case, and one cook
    /// too many costs only a look into the cache.
    fn depends_on(&self, path: &str) -> bool {
        locked(&self.files).iter().any(|file| is_under(file, path))
    }
}

/// Whether `file` is the one at `path`, or in the folder there. An empty path stands for the whole project.
pub(super) fn is_under(file: &str, path: &str) -> bool {
    let (file, path) = (file.as_bytes(), path.trim_matches('/').as_bytes());
    path.is_empty()
        || file.get(..path.len()).is_some_and(|start| start.eq_ignore_ascii_case(path))
            && matches!(file.get(path.len()), None | Some(b'/'))
}

/// What somebody asked for without saying where it is.
const SOON: u32 = 0;
/// What nobody has asked for yet.
const AHEAD: u32 = u32::MAX;

/// Positive floats are in the same order as their bits.
fn rank_at(distance: f32) -> u32 {
    distance.clamp(0.0, f32::MAX).to_bits()
}

struct Job<T> {
    live: Arc<Live>,
    state: Mutex<CookState<T>>,
    ended: AtomicBool,
    whole: bool,
    /// Whether nobody had asked for it when it began.
    ahead: Arc<AtomicBool>,
    /// Keeps the model open that this is a part of. Gone when the job has ended.
    shelf: Mutex<Option<ShelfUse>>,
}

impl<T: Clone> Job<T> {
    fn state(&self) -> CookState<T> {
        match &*locked(&self.state) {
            CookState::Cooking { .. } => CookState::Cooking { progress: self.live.progress() },
            state => state.clone(),
        }
    }

    fn is_cancelled(&self) -> bool {
        let state = locked(&self.state);
        matches!(*state, CookState::Failed(CookFailure::Cancelled))
            || self.live.is_cancelled() && matches!(*state, CookState::Waiting | CookState::Cooking { .. })
    }
}

type Run<T> = Arc<dyn Fn(&Arc<Live>, &Arc<Queue>) -> Answer<T> + Send + Sync>;

/// What a job does, and where it finds the model that it takes a part of.
struct Order<T> {
    run: Run<T>,
    shelf: Option<Arc<Shelf>>,
    /// It is a model with everything in it, which can take gigabytes.
    whole: bool,
}

struct Entry<T> {
    title: String,
    order: Order<T>,
    /// The last good result, while a newer one is made or after that failed.
    kept: Option<T>,
    job: Arc<Job<T>>,
    /// Since when it is finished and nobody has a ticket for it.
    left: Option<Instant>,
}

/// For how long a result stays after the last ticket for it is gone. The next scene may want the same one, and only if it
/// gets the very same one does the renderer know that it has it already.
const LEFT_FOR: Duration = Duration::from_secs(20);

impl<T: Clone> Entry<T> {
    fn state(&self) -> CookState<T> {
        match (self.job.state(), &self.kept) {
            (ready @ CookState::Ready(_), _) => ready,
            (_, Some(kept)) => CookState::Ready(kept.clone()),
            (state, None) => state,
        }
    }
}

struct Holder<T> {
    key: String,
    cancelled: bool,
    /// What the ticket had when it stood for something else.
    before: Option<T>,
}

/// The requests for one kind of result.
struct Desk<T> {
    entries: HashMap<String, Entry<T>>,
    tickets: HashMap<u64, Holder<T>>,
    /// Keys of entries nobody has a ticket for, those first that were left first. Some may have a ticket again.
    left: VecDeque<(Instant, String)>,
}

impl<T> Default for Desk<T> {
    fn default() -> Self {
        Self { entries: HashMap::new(), tickets: HashMap::new(), left: VecDeque::new() }
    }
}

impl<T: Clone + Send + 'static> Desk<T> {
    fn request(&mut self, ticket: u64, key: String, title: String, order: Order<T>, rank: u32, queue: &Arc<Queue>) -> CookTicket {
        self.clear();
        match self.entries.get_mut(&key) {
            Some(entry) if entry.job.is_cancelled() => entry.job = start(&entry.title, &entry.order, rank, queue),
            Some(entry) => {
                entry.left = None;
                if entry.job.live.rank.fetch_min(rank, Ordering::Relaxed) > rank {
                    // It may have waited for the places of those that are cooked ahead.
                    queue.start_next();
                }
            }
            None => {
                let job = start(&title, &order, rank, queue);
                self.entries.insert(key.clone(), Entry { title, order, kept: None, job, left: None });
            }
        }
        self.tickets.insert(ticket, Holder { key, cancelled: false, before: None });
        CookTicket(ticket)
    }

    fn find(&self, ticket: CookTicket) -> Option<(&Holder<T>, &Entry<T>)> {
        let holder = self.tickets.get(&ticket.0)?;
        Some((holder, self.entries.get(&holder.key)?))
    }

    fn state(&self, ticket: CookTicket) -> Option<CookState<T>> {
        let (holder, entry) = self.find(ticket)?;
        let state = if holder.cancelled { CookState::Failed(CookFailure::Cancelled) } else { entry.state() };
        Some(match (state, &holder.before) {
            (ready @ CookState::Ready(_), _) => ready,
            (_, Some(before)) => CookState::Ready(before.clone()),
            (state, None) => state,
        })
    }

    fn update(&self, ticket: CookTicket) -> Option<CookState<T>> {
        let (holder, entry) = self.find(ticket)?;
        Some(if holder.cancelled { CookState::Failed(CookFailure::Cancelled) } else { entry.job.state() })
    }

    /// Cancels the job of `key` if nobody waits for it any more.
    fn abandon(&self, key: &str) {
        if !self.tickets.values().any(|holder| holder.key == key && !holder.cancelled)
            && let Some(entry) = self.entries.get(key)
        {
            entry.job.live.cancel();
        }
    }

    fn cancel(&mut self, ticket: CookTicket) {
        let Some((_, entry)) = self.find(ticket) else { return };
        if !matches!(entry.job.state(), CookState::Waiting | CookState::Cooking { .. }) {
            return;
        }
        if entry.kept.is_some() {
            // Only the newer version is given up, and it is everybody's.
            let others = |holder: &&Holder<T>| holder.key == self.tickets[&ticket.0].key;
            if self.tickets.values().filter(others).count() == 1 {
                entry.job.live.cancel();
            }
            return;
        }
        if let Some(holder) = self.tickets.get_mut(&ticket.0) {
            holder.cancelled = true;
            let key = holder.key.clone();
            self.abandon(&key);
        }
    }

    fn release(&mut self, ticket: CookTicket) {
        self.clear();
        let Some(holder) = self.tickets.remove(&ticket.0) else { return };
        let is_ready = |entry: &&mut Entry<T>| matches!(entry.job.state(), CookState::Ready(_)) && KEEP_SCENE.on();
        if let Some(entry) = self.entries.get_mut(&holder.key).filter(is_ready) {
            if !self.tickets.values().any(|other| other.key == holder.key) {
                let now = Instant::now();
                entry.left = Some(now);
                self.left.push_back((now, holder.key));
            }
            return;
        }
        self.forget(&holder.key);
    }

    /// The files that the newest job of a ticket has looked at.
    fn files(&self, ticket: CookTicket) -> Vec<String> {
        self.find(ticket).map_or_else(Vec::new, |(_, entry)| locked(&entry.job.live.files).clone())
    }

    /// The same as [`release`](Self::release) for what nobody will ask for soon.
    fn drop_ticket(&mut self, ticket: CookTicket) {
        if let Some(holder) = self.tickets.remove(&ticket.0) {
            self.forget(&holder.key);
        }
    }

    /// Lets go of what nobody has asked for in a while.
    fn clear(&mut self) {
        while let Some((since, key)) = self.left.pop_front_if(|(since, _)| since.elapsed() > LEFT_FOR) {
            if self.entries.get(&key).is_some_and(|entry| entry.left == Some(since)) {
                self.entries.remove(&key);
            }
        }
    }

    /// A ticket for `key` is gone.
    fn forget(&mut self, key: &str) {
        self.abandon(key);
        if !self.tickets.values().any(|holder| holder.key == key) {
            self.entries.remove(key);
        }
    }

    fn is_renewing(&self) -> bool {
        let is_new = |job: &Job<T>| matches!(job.state(), CookState::Waiting | CookState::Cooking { .. });
        self.entries.values().any(|entry| entry.kept.is_some() && entry.left.is_none() && !entry.job.is_cancelled() && is_new(&entry.job))
    }

    fn changed(&mut self, path: &AssetPath, queue: &Arc<Queue>) {
        // Whoever wants it again gets it from the new file.
        self.entries.retain(|_, entry| entry.left.is_none() || !entry.job.live.depends_on(path.as_str()));
        for entry in self.entries.values_mut() {
            let given_up = entry.kept.is_none() && entry.job.is_cancelled();
            if given_up || !entry.job.live.depends_on(path.as_str()) {
                continue;
            }
            entry.job.live.cancel();
            if let CookState::Ready(ready) = entry.job.state() {
                entry.kept = Some(ready);
            }
            let files = locked(&entry.job.live.files).clone();
            let rank = entry.job.live.rank.load(Ordering::Relaxed);
            entry.job = start(&entry.title, &entry.order, rank, queue);
            // The new job may be cancelled or fail before it has looked at all of them.
            files.iter().for_each(|file| entry.job.live.uses(file));
        }
    }
}

/// Without its service nobody can ask for a result.
impl<T> Drop for Desk<T> {
    fn drop(&mut self) {
        self.entries.values().for_each(|entry| entry.job.live.cancel());
    }
}

/// Lets the threads that draw, play sound and answer the user go first, for a thread that cooks. It works as fast as before
/// where a core has nothing else to do. Only on Windows, the others stay as they are until somebody has measured it there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn step_back() {
    #[cfg(windows)]
    {
        use thread_priority::{ThreadPriority, WinAPIThreadPriority, set_current_thread_priority};
        _ = set_current_thread_priority(ThreadPriority::Os(WinAPIThreadPriority::BelowNormal.into()));
    }
}

/// Workers in a [hurry](CookService::hurry). Each has a picture or a mesh in memory.
#[cfg(not(target_arch = "wasm32"))]
const MOST_WORKERS: usize = 16;

/// Whole models that are cooked at the same time, because of the memory they take.
const MOST_WHOLE: usize = 2;

/// Meshes that are on their way at once in a browser.
const DOWNLOADS: usize = 8;

/// Keeps cooks from taking all workers and all memory at once.
pub(super) struct Queue {
    work: Arc<WorkScheduler>,
    jobs: Mutex<Line>,
    /// Told when one of those in [`Line::back`] may go on.
    free: Condvar,
    ended: AtomicU64,
}

#[derive(Default)]
struct Line {
    running: usize,
    /// Those of them that are whole models.
    whole: usize,
    /// Those of them that nobody had asked for when they began.
    ahead: usize,
    /// Those that wait for another one and aren't in `running` meanwhile.
    aside: usize,
    /// Those of them whose waiting is over and that want a place again. They go before all that haven't begun.
    back: usize,
    /// In the order of the requests.
    waiting: Vec<Waits>,
}

struct Waits {
    whole: bool,
    live: Arc<Live>,
    /// See [`Job::ahead`].
    ahead: Arc<AtomicBool>,
    launch: Launch,
}

type Launch = Box<dyn FnOnce() + Send>;

impl Queue {
    fn new(work: Arc<WorkScheduler>) -> Self {
        Self { work, jobs: Mutex::default(), free: Condvar::new(), ended: AtomicU64::new(0) }
    }

    /// Workers for cooks. One is left for the textures of what is on the screen.
    fn workers(&self) -> usize {
        // There it is how many files are on their way, and nobody works on them.
        if cfg!(target_arch = "wasm32") {
            return DOWNLOADS;
        }
        (self.work.most_at_once() - 1).max(1)
    }

    /// How many cooks may run of what nobody has asked for yet. The others are for whoever comes in the meantime.
    fn workers_ahead(&self) -> usize {
        (self.workers() / 2).max(1)
    }

    /// Threads one cook may use now. A scene is hundreds of small meshes and a few large ones, so each has one while
    /// there are many, and the last ones share all.
    fn lanes(&self) -> usize {
        (self.workers() / locked(&self.jobs).running.max(1)).max(1)
    }

    /// Locks what several cooks need and one of them makes. Whoever has to wait for it lets another cook go on meanwhile, and goes
    /// on when a place is free. A street has many meshes with one material, and all at once they would take more memory than
    /// [`workers`](Self::workers) allows. Nobody holds what others wait for while it waits for a place, so one always gets free.
    #[cfg(not(target_arch = "wasm32"))]
    fn lock<'a, T>(&self, shared: &'a Mutex<T>) -> MutexGuard<'a, T> {
        loop {
            match shared.try_lock() {
                Ok(there) => return there,
                Err(TryLockError::Poisoned(there)) => return there.into_inner(),
                Err(TryLockError::WouldBlock) => {}
            }
            {
                let mut jobs = locked(&self.jobs);
                // Those that take their place may have to wait for the same.
                if jobs.aside >= self.workers() {
                    drop(jobs);
                    return locked(shared);
                }
                jobs.running -= 1;
                jobs.aside += 1;
            }
            self.start_next();
            self.work.step_aside(|| {
                drop(locked(shared));
                let mut jobs = locked(&self.jobs);
                jobs.back += 1;
                while jobs.running >= self.workers() {
                    jobs = self.free.wait(jobs).unwrap_or_else(PoisonError::into_inner);
                }
                jobs.back -= 1;
                jobs.aside -= 1;
                jobs.running += 1;
            });
        }
    }

    fn start_next(&self) {
        loop {
            let launch = {
                let mut jobs = locked(&self.jobs);
                let free = self.workers().saturating_sub(jobs.running);
                if free > 0 && jobs.back > 0 {
                    self.free.notify_all();
                }
                if free <= jobs.back {
                    return;
                }
                let most_ahead = self.workers_ahead();
                let may = |rank: u32, whole: bool| {
                    let ahead = rank == AHEAD;
                    !(whole && jobs.whole + usize::from(ahead) >= MOST_WHOLE) && !(ahead && jobs.ahead >= most_ahead)
                };
                let ranks = jobs.waiting.iter().enumerate().map(|(at, waits)| (waits.live.rank.load(Ordering::Relaxed), at));
                // Of the same rank the first one.
                let Some((rank, next)) = ranks.filter(|(rank, at)| may(*rank, jobs.waiting[*at].whole)).min() else { return };
                let Waits { whole, ahead, launch, .. } = jobs.waiting.remove(next);
                ahead.store(rank == AHEAD, Ordering::Relaxed);
                jobs.running += 1;
                jobs.whole += usize::from(whole);
                jobs.ahead += usize::from(rank == AHEAD);
                launch
            };
            launch();
        }
    }

    /// Ends a job once, whoever gets here first.
    fn end<T>(&self, job: &Job<T>, otherwise: CookFailure) {
        if job.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        {
            let mut state = locked(&job.state);
            if matches!(*state, CookState::Waiting | CookState::Cooking { .. }) {
                *state = CookState::Failed(otherwise);
            }
        }
        *locked(&job.shelf) = None;
        self.ended.fetch_add(1, Ordering::Release);
        {
            let mut jobs = locked(&self.jobs);
            jobs.running -= 1;
            jobs.whole -= usize::from(job.whole);
            jobs.ahead -= usize::from(job.ahead.load(Ordering::Relaxed));
        }
        self.start_next();
    }
}

/// Ends the job however its worker leaves it, also by a panic.
struct Running<T>(Arc<Queue>, Arc<Job<T>>);

impl<T> Drop for Running<T> {
    fn drop(&mut self) {
        self.0.end(&self.1, CookFailure::Stopped);
    }
}

/// No two jobs of a scheduler may have the same.
fn job_key() -> String {
    static JOBS: AtomicU64 = AtomicU64::new(0);
    format!("cook-{}", JOBS.fetch_add(1, Ordering::Relaxed))
}

fn start<T: Clone + Send + 'static>(title: &str, order: &Order<T>, rank: u32, queue: &Arc<Queue>) -> Arc<Job<T>> {
    let job = Arc::new(Job {
        live: Arc::new(Live { rank: AtomicU32::new(rank), ..Live::default() }),
        ahead: Arc::default(),
        state: Mutex::new(CookState::Waiting),
        ended: AtomicBool::new(false),
        whole: order.whole,
        shelf: Mutex::new(order.shelf.as_ref().map(ShelfUse::new)),
    });
    let (key, title) = (job_key(), format!("Cooking {title}"));
    let (run, cooked) = (order.run.clone(), job.clone());
    // The queue holds the launches, so a launch must not hold the queue.
    let queue_of_job = Arc::downgrade(queue);
    let launch = move || {
        let Some(queue) = queue_of_job.upgrade() else { return };
        if cooked.live.is_cancelled() {
            return queue.end(&cooked, CookFailure::Cancelled);
        }
        #[cfg(not(target_arch = "wasm32"))]
        work(&queue, cooked, key, title, move |live, queue| run(live, queue));
        // Nobody can wait for the network, so the worker begins when everything is here.
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            let result = run(&cooked.live, &queue).await;
            work(&queue, cooked, key, title, move |_, _| result);
            queue.work.pump();
        });
    };
    let waits = Waits { whole: order.whole, live: job.live.clone(), ahead: job.ahead.clone(), launch: Box::new(launch) };
    locked(&queue.jobs).waiting.push(waits);
    queue.start_next();
    job
}

/// Lets a worker do what a job has to do, and ends the job.
fn work<T: Clone + Send + 'static>(
    queue: &Arc<Queue>,
    cooked: Arc<Job<T>>,
    key: String,
    title: String,
    run: impl FnOnce(&Arc<Live>, &Arc<Queue>) -> Result<T, CookFailure> + Send + 'static,
) {
    let (queue, scheduler) = (queue.clone(), queue.work.clone());
    let in_worker = (queue.clone(), cooked.clone());
    let worker = move |context: WorkContext| {
        // Made here and not outside: a scheduler that drops work it never ran holds its own lock, and ending
        // the job starts the next. `done` ends a job that never ran.
        let running = Running(in_worker.0, in_worker.1);
        let Running(queue, job) = &running;
        _ = job.live.context.set(context);
        *locked(&job.state) = CookState::Cooking { progress: 0.0 };
        let result = job.live.check().and_then(|()| run(&job.live, queue));
        let (state, answer) = match result {
            Ok(ready) => (CookState::Ready(ready), Ok(())),
            // A cancelled job can fail for any reason, and none of them matters.
            Err(_) if job.live.is_cancelled() => {
                (CookState::Failed(CookFailure::Cancelled), Err(WorkError::Cancelled))
            }
            Err(failure) => {
                let message = failure.to_string();
                (CookState::Failed(failure), Err(WorkError::Message(message)))
            }
        };
        *locked(&job.state) = state;
        drop(running);
        answer
    };
    let done = move |_| queue.end(&cooked, CookFailure::Cancelled);
    scheduler.start(key, title, worker, Some(Box::new(done)), true);
}

/// Runs the cooker's jobs on a few of the workers, and passes on what it says about its progress.
pub(super) struct Lanes {
    queue: Arc<Queue>,
    live: Arc<Live>,
    /// The progress at which the cooker began.
    from: OnceLock<f32>,
    /// How much of its work is done, and up to where the next jobs take it, 0 if it didn't say.
    share: AtomicU32,
    next: AtomicU32,
    /// Whether this is for a cook in the line, and not for a thread that found a file damaged.
    #[cfg(not(target_arch = "wasm32"))]
    in_line: bool,
}

impl Lanes {
    pub fn new(queue: Arc<Queue>, live: Arc<Live>) -> Self {
        Self {
            queue,
            live,
            from: OnceLock::new(),
            share: AtomicU32::new(0),
            next: AtomicU32::new(0),
            #[cfg(not(target_arch = "wasm32"))]
            in_line: true,
        }
    }

    /// Threads this cook may use now.
    fn most(queue: &Queue, live: &Live) -> usize {
        let lanes = queue.lanes();
        if live.rank.load(Ordering::Relaxed) == AHEAD { lanes.min(queue.workers_ahead()) } else { lanes }
    }

    /// Calls `lane` on as many threads as this cook may have now, the caller's among them.
    fn spread(&self, count: usize, lane: impl Fn(usize) + Send + Sync + 'static) {
        match Self::most(&self.queue, &self.live).min(count) {
            0 => {}
            1 => lane(0),
            lanes => self.queue.work.run(lanes, Arc::new(lane)),
        }
    }
}

// Only the kitchen asks for it, and there is none on the web.
#[cfg(not(target_arch = "wasm32"))]
impl Lanes {
    /// Lanes for the same cook at another time, `None` if the service is gone by then.
    pub fn later(&self) -> impl Fn(&Arc<Live>) -> Option<Lanes> + Send + Sync + 'static {
        let queue = Arc::downgrade(&self.queue);
        move |live| Some(Lanes { in_line: false, ..Lanes::new(queue.upgrade()?, live.clone()) })
    }

    /// Locks what several cooks need and one of them makes, see [`Queue::lock`].
    pub fn lock<'a, T>(&self, shared: &'a Mutex<T>) -> MutexGuard<'a, T> {
        if self.in_line { self.queue.lock(shared) } else { locked(shared) }
    }

    /// Calls `job` once with each number below `count`, on all lanes, and returns when all are done.
    pub fn each(&self, count: usize, job: impl Fn(usize) + Send + Sync + 'static) {
        let (next, job) = (Arc::new(AtomicUsize::new(0)), Arc::new(job));
        loop {
            let left = count.saturating_sub(next.load(Ordering::Relaxed));
            if left == 0 {
                return;
            }
            // Other cooks may end while this one goes on. Then all lanes stop, to go on as twice as many. The same if there
            // are fewer workers than lanes by now.
            let lanes = Self::most(&self.queue, &self.live).min(left);
            let (queue, live, next, job) = (self.queue.clone(), self.live.clone(), next.clone(), job.clone());
            self.spread(lanes, move |_| {
                while lanes <= queue.workers() && (Self::most(&queue, &live) < lanes * 2 || left < lanes * 2) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        return;
                    }
                    job(index);
                }
            });
        }
    }
}

impl Jobs for Lanes {
    fn run(&self, count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
        let (live, next) = (self.live.clone(), AtomicUsize::new(0));
        let (share, to) = (f32::from_bits(self.share.load(Ordering::Relaxed)), f32::from_bits(self.next.swap(0, Ordering::Relaxed)));
        let (from, done) = (*self.from.get_or_init(|| self.live.progress()), AtomicUsize::new(0));
        let work = move || {
            // What is skipped here makes the cooker stop as well.
            while !live.is_cancelled() {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count {
                    return;
                }
                job(index);
                if to > share {
                    let part = (done.fetch_add(1, Ordering::Relaxed) + 1) as f32 / count as f32;
                    live.report(from + (1.0 - from) * (share + (to - share) * part));
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let lane = move |_| spent::on(spent::Work::Meshes, &work);
        #[cfg(target_arch = "wasm32")]
        let lane = move |_| work();
        self.spread(count, lane);
    }

    fn reached(&self, share: f32) {
        let from = *self.from.get_or_init(|| self.live.progress());
        self.share.store(share.to_bits(), Ordering::Relaxed);
        self.live.report(from + (1.0 - from) * share);
    }

    fn reaches(&self, share: f32) {
        self.next.store(share.to_bits(), Ordering::Relaxed);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_tree_has_one_more_size_of_bricks_and_a_stand_of_trees_has_not() {
        let tree = Some(PlantKind::Tree.into());
        let of = |path: &str, plant| bricks_of(&MeshSource::File(AssetPath::new(path)), plant, BrickOptions::default());
        let usual = |gaps| BrickOptions { gaps, offsets: true, ..Default::default() };
        assert_eq!(of("models/oak.glb", tree), usual(1));
        assert_eq!(of("prefabs/forest.prefab.hor#Oaks", tree), usual(0));
        assert_eq!(of("models/rock.glb", None), Default::default());
        assert_eq!(of("models/fern.glb", Some(PlantKind::Grass.into())), Default::default());
    }

    #[test]
    fn brick_sizes_belong_to_the_requested_file_and_cache_entry() {
        let list = "other/tree.gltf=6/0;models/tree.gltf=1/36";
        let file = AssetPath::new("models/tree.gltf#Oak");
        assert_eq!(brick_choices(list, file.split().0), Some((1, 36)));
        assert_eq!(brick_choices(list, "other/tree.gltf"), Some((6, 0)));
        assert_eq!(brick_choices(list, "tree.gltf"), None);
        let key = |bricks| super::super::key::Key::new("mesh").cooker(&CookOptions { bricks, ..Default::default() }).finish();
        let basic = BrickOptions::default();
        let ids = [
            key(basic), key(BrickOptions { offsets: true, ..basic }),
            key(BrickOptions { gaps: 1, ..basic }), key(BrickOptions { fine_mm: 36, ..basic }),
        ];
        for (index, id) in ids.iter().enumerate() {
            assert!(!ids[..index].contains(id));
        }
    }

    #[test]
    fn each_job_of_a_cook_counts_for_its_progress() {
        let live = Arc::<Live>::default();
        live.report(0.2);
        let lanes = Lanes::new(Arc::new(Queue::new(WorkScheduler::new(1))), live.clone());
        let seen = Arc::new(Mutex::new(vec![]));
        let run = |count: usize| {
            let (seen, live) = (seen.clone(), live.clone());
            lanes.run(count, Arc::new(move |_| locked(&seen).push((live.progress() * 100.0).round() as u32)));
        };
        lanes.reaches(0.5);
        run(4);
        assert_eq!(*locked(&seen), [20, 30, 40, 50]);
        // Nobody said how far these go.
        lanes.reached(0.5);
        run(2);
        assert_eq!((locked(&seen)[4..].to_vec(), live.progress()), (vec![60, 60], 0.6));
        lanes.reached(1.0);
        assert_eq!(live.progress(), 1.0);
    }

    #[test]
    fn a_cook_that_panics_ends_and_the_next_one_starts() {
        let queue = Arc::new(Queue::new(WorkScheduler::new(1)));
        let mut desk = Desk::<u32>::default();
        let panics: Run<u32> = Arc::new(|_, _| panic!("a bug"));
        let works: Run<u32> = Arc::new(|live, _| {
            live.report(0.5);
            live.report(0.2);
            Ok((live.progress() * 10.0) as u32)
        });
        let first = desk.request(1, "a".into(), "a".into(), Order { run: panics, shelf: None, whole: false }, SOON, &queue);
        let second = desk.request(2, "b".into(), "b".into(), Order { run: works, shelf: None, whole: false }, SOON, &queue);
        let start = std::time::Instant::now();
        while !matches!(desk.state(second), Some(CookState::Ready(5))) {
            assert!(start.elapsed().as_secs() < 60, "the second cook never ran");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(matches!(desk.state(first), Some(CookState::Failed(CookFailure::Stopped))));
        // The answer is there a moment before the worker leaves the line.
        while locked(&queue.jobs).running > 0 {
            assert!(start.elapsed().as_secs() < 60, "a cook never leaves the line");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn small_cooks_run_side_by_side_and_only_two_whole_models() {
        let queue = Arc::new(Queue::new(WorkScheduler::new(5)));
        let mut desk = Desk::<usize>::default();
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        // Each says how many threads it may have, once all that can run do.
        let run: Run<usize> = Arc::new(move |_, queue| {
            let lanes = queue.lanes();
            _ = locked(&gate).recv();
            Ok(lanes)
        });
        let order = |whole| Order { run: run.clone(), shelf: None, whole };
        for ticket in 0..8 {
            desk.request(ticket, ticket.to_string(), "a".into(), order(ticket < 4), SOON, &queue);
        }
        let line = || {
            let line = locked(&queue.jobs);
            (line.running, line.whole, line.waiting.len())
        };
        assert_eq!(line(), (4, 2, 4), "one worker is left");
        assert_eq!(queue.lanes(), 1);
        drop(open);
        let start = std::time::Instant::now();
        while line() != (0, 0, 0) {
            assert!(start.elapsed().as_secs() < 60, "a cook never ran");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(queue.lanes(), 4, "the last one has all of them");
    }

    /// Until `line` says so, for at most a minute.
    fn wait_until(mut is_so: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(60), "it never came to that");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_nearest_is_cooked_first_and_what_nobody_asked_for_last() {
        // One place for all cooks.
        let queue = Arc::new(Queue::new(WorkScheduler::new(2)));
        let mut desk = Desk::<u32>::default();
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let (gate, order) = (Arc::new(Mutex::new(gate)), Arc::new(Mutex::new(vec![])));
        let run = |name: u32| -> Order<u32> {
            let (gate, order) = (gate.clone(), order.clone());
            let run = move |_: &Arc<Live>, _: &Arc<Queue>| {
                _ = locked(&gate).recv();
                locked(&order).push(name);
                Ok(name)
            };
            Order { run: Arc::new(run), shelf: None, whole: false }
        };
        let ranks = [SOON, AHEAD, rank_at(90.0), AHEAD, rank_at(7.5), rank_at(1000.0), SOON];
        for (at, rank) in (0..).zip(ranks) {
            desk.request(u64::from(at), at.to_string(), "a".into(), run(at), rank, &queue);
        }
        // Somebody asks for one of those after all.
        desk.request(9, "3".into(), "a".into(), run(3), rank_at(50.0), &queue);
        drop(open);
        wait_until(|| locked(&order).len() == ranks.len());
        assert_eq!(*locked(&order), [0, 6, 4, 3, 2, 5, 1]);
    }

    #[test]
    fn what_nobody_asked_for_leaves_places_free() {
        let queue = Arc::new(Queue::new(WorkScheduler::new(5)));
        let mut desk = Desk::<u32>::default();
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let run: Run<u32> = Arc::new(move |_, _| {
            _ = locked(&gate).recv();
            Ok(0)
        });
        let order = |whole| Order { run: run.clone(), shelf: None, whole };
        let running = || {
            let line = locked(&queue.jobs);
            (line.running, line.ahead, line.whole)
        };
        for ticket in 0..6 {
            desk.request(ticket, ticket.to_string(), "a".into(), order(ticket < 3), AHEAD, &queue);
        }
        assert_eq!(running(), (2, 2, 1), "two of four places, and one whole model");
        desk.request(7, "7".into(), "a".into(), order(true), SOON, &queue);
        assert_eq!(running(), (3, 2, 2));
        // It has waited for a place of those until somebody asked for it.
        desk.request(8, "5".into(), "a".into(), order(false), SOON, &queue);
        assert_eq!(running(), (4, 2, 2));
        drop(open);
        wait_until(|| running() == (0, 0, 0));
    }

    /// A model of so many triangles, in a project of its own whose cache nobody shares.
    fn project(name: &str, rows: u32) -> (PathBuf, impl Fn() -> CookService) {
        let root = std::env::temp_dir().join(format!("horizon-ahead-{}-{name}", std::process::id()));
        std::fs::create_dir_all(root.join("models")).unwrap();
        let mut model = String::new();
        for (x, z) in (0..=rows).flat_map(|z| (0..=rows).map(move |x| (x, z))) {
            model += &format!("v {x} {} {z}\n", (x * 7 + z * 3) % 5);
        }
        for (x, z) in (0..rows).flat_map(|z| (0..rows).map(move |x| (x, z))) {
            let at = z * (rows + 1) + x + 1;
            model += &format!("f {} {} {} {}\n", at, at + rows + 1, at + rows + 2, at + 1);
        }
        std::fs::write(root.join("models/hill.obj"), model).unwrap();
        let of = root.clone();
        (root, move || CookService::with_kitchen(Kitchen::with_shared(of.clone(), None), WorkScheduler::new(4)))
    }

    #[test]
    fn what_was_cooked_ahead_is_there_with_its_colliders_when_somebody_asks() {
        let (root, service) = project("colliders", 40);
        let hill = MeshSource::File(AssetPath::new("models/hill.obj"));
        let colliders = vec![(Vec3::ONE, false), (Vec3::splat(2.0), false), (Vec3::ONE, true)];
        let list = [CookAhead::Mesh { source: hill.clone(), plant: None, plant_sky: false, colliders }];
        let mut first = service();
        first.cook_ahead(list.clone());
        assert_eq!(first.tend_ahead(), AheadLeft { left: 1, all: 1 });
        wait_until(|| first.tend_ahead().left == 0);
        assert_eq!(first.stats().meshes_cooked, 1);
        assert!(first.meshes.entries.is_empty(), "nothing of it stays in memory");
        let kept = || {
            let files = std::fs::read_dir(root.join(crate::assets3d::CACHE_DIRECTORY)).unwrap().flatten();
            files.filter(|file| file.path().extension().is_some_and(|kind| kind == "shape")).count()
        };
        assert_eq!(kept(), 2, "one mesh for both sizes, and a hull");
        // The same list again is nothing to do, until the file changes.
        first.cook_ahead(list.clone());
        assert_eq!(first.tend_ahead().left, 0);
        let text = std::fs::read_to_string(root.join("models/hill.obj")).unwrap();
        std::fs::write(root.join("models/hill.obj"), text.replacen("v 0 0 0", "v 0 1 0", 1)).unwrap();
        first.changed(&AssetPath::new("models/hill.obj"));
        assert_eq!(first.tend_ahead().left, 1);
        wait_until(|| first.tend_ahead().left == 0);
        assert_eq!((first.stats().meshes_cooked, kept()), (2, 4));
        // The next start.
        let mut next = service();
        let ticket = next.request(hill, CookOptions::default());
        wait_until(|| matches!(next.state(ticket), Some(CookState::Ready(_))));
        assert_eq!((next.stats().meshes_cooked, next.stats().hits), (0, 1));
        drop((first, next));
        _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_editor_never_takes_more_threads_than_it_was_given() {
        let work = WorkScheduler::new(2);
        let service = CookService::new(std::env::temp_dir().join("horizon-limited"), work.clone()).never_more();
        service.hurry(true);
        assert_eq!(work.most_at_once(), 2);
    }

    #[test]
    fn in_a_hurry_it_has_all_threads_and_gives_them_back() {
        let work = WorkScheduler::new(1);
        let service = CookService::new(std::env::temp_dir().join("horizon-hurry"), work.clone());
        assert_eq!(service.queue.lanes(), 1);
        service.hurry(true);
        let threads = std::thread::available_parallelism().unwrap().get();
        assert_eq!(work.most_at_once(), threads.min(MOST_WORKERS));
        assert_eq!(service.queue.lanes(), (threads.min(MOST_WORKERS) - 1).max(1));
        // Lanes that began with all of them end, and what is left is done all the same.
        let (own, done) = (work.clone(), Arc::new(AtomicUsize::new(0)));
        let count = done.clone();
        Lanes::new(service.queue.clone(), Arc::default()).each(100, move |_| {
            own.set_most_at_once(1);
            count.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(done.load(Ordering::Relaxed), 100);
        assert_eq!((work.most_at_once(), service.queue.lanes()), (1, 1));
    }

    #[cfg(windows)]
    #[test]
    fn its_threads_come_after_those_that_draw() {
        use thread_priority::{ThreadPriority, WinAPIThreadPriority, get_current_thread_priority};
        let work = WorkScheduler::new(2);
        let service = CookService::new(std::env::temp_dir().join("horizon-behind"), work.clone());
        service.hurry(true);
        let (said, hears) = std::sync::mpsc::channel();
        let ask = move |_| {
            said.send(get_current_thread_priority().unwrap()).unwrap();
            Ok(())
        };
        work.start("ask", "ask", ask, None, false);
        let wanted = ThreadPriority::Os(WinAPIThreadPriority::BelowNormal.into());
        assert_eq!(hears.recv_timeout(Duration::from_secs(60)).unwrap(), wanted);
        assert_ne!(get_current_thread_priority().unwrap(), wanted);
    }

    #[test]
    fn a_cook_that_waits_for_another_one_lets_a_third_go_on() {
        let queue = Arc::new(Queue::new(WorkScheduler::new(3)));
        let mut desk = Desk::<u32>::default();
        let shared = Arc::new(Mutex::new(0));
        let (made, waits) = std::sync::mpsc::channel::<()>();
        let (holds, held) = std::sync::mpsc::channel::<()>();
        let (made, waits) = (Mutex::new(made), Mutex::new(waits));
        let of = shared.clone();
        let maker: Run<u32> = Arc::new(move |_, _| {
            let mut made = locked(&of);
            holds.send(()).unwrap();
            // Only the third one lets it go on, and there are two places.
            locked(&waits).recv_timeout(Duration::from_secs(60)).unwrap();
            *made = 5;
            Ok(0)
        });
        let of = shared.clone();
        let user: Run<u32> = Arc::new(move |_, queue| Ok(*queue.lock(&of)));
        let third: Run<u32> = Arc::new(move |_, _| {
            locked(&made).send(()).unwrap();
            Ok(1)
        });
        let order = |run: Run<u32>| Order { run, shelf: None, whole: false };
        desk.request(1, "maker".into(), "a".into(), order(maker), SOON, &queue);
        held.recv_timeout(Duration::from_secs(60)).unwrap();
        let second = desk.request(2, "user".into(), "b".into(), order(user), SOON, &queue);
        desk.request(3, "third".into(), "c".into(), order(third), SOON, &queue);
        let start = std::time::Instant::now();
        while !matches!(desk.state(second), Some(CookState::Ready(5))) {
            assert!(start.elapsed().as_secs() < 60, "the one that waits never went on");
            std::thread::sleep(Duration::from_millis(1));
        }
        while locked(&queue.jobs).running > 0 {
            assert!(start.elapsed().as_secs() < 60, "a cook never leaves the line");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(locked(&queue.jobs).aside, 0);
    }

    #[test]
    fn cooks_that_waited_for_the_same_go_on_as_places_get_free() {
        #[derive(Default)]
        struct Count(AtomicUsize, AtomicUsize);
        impl Count {
            fn enter(&self) {
                self.1.fetch_max(self.0.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            }
            fn leave(&self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        // Three places. While the maker has one, three cooks wait for it, and two that need nothing take the others.
        let queue = Arc::new(Queue::new(WorkScheduler::new(4)));
        let mut desk = Desk::<u32>::default();
        let (shared, count) = (Arc::new(Mutex::new(0)), Arc::new(Count::default()));
        let (holds, held) = std::sync::mpsc::channel::<()>();
        let (come, came) = std::sync::mpsc::channel::<()>();
        let (go, goes) = std::sync::mpsc::channel::<()>();
        let (came, goes) = (Mutex::new(came), Mutex::new(goes));
        let limit = Duration::from_secs(60);
        let (of, at) = (shared.clone(), count.clone());
        let maker: Run<u32> = Arc::new(move |_, _| {
            at.enter();
            let mut made = locked(&of);
            holds.send(()).unwrap();
            (0..2).for_each(|_| locked(&came).recv_timeout(limit).unwrap());
            *made = 5;
            at.leave();
            Ok(0)
        });
        let (of, at) = (shared.clone(), count.clone());
        let user: Run<u32> = Arc::new(move |_, queue| {
            let made = *queue.lock(&of);
            at.enter();
            std::thread::sleep(Duration::from_millis(20));
            at.leave();
            Ok(made)
        });
        let at = count.clone();
        let other: Run<u32> = Arc::new(move |_, _| {
            at.enter();
            come.send(()).unwrap();
            locked(&goes).recv_timeout(limit).unwrap();
            at.leave();
            Ok(1)
        });
        let order = |run: &Run<u32>| Order { run: run.clone(), shelf: None, whole: false };
        desk.request(1, "maker".into(), "maker".into(), order(&maker), SOON, &queue);
        held.recv_timeout(limit).unwrap();
        let mut ask = |entity, name: &str, run| desk.request(entity, name.into(), name.into(), order(run), SOON, &queue);
        let users = [ask(2, "a", &user), ask(3, "b", &user), ask(4, "c", &user)];
        let others = [ask(5, "d", &other), ask(6, "e", &other)];
        let start = std::time::Instant::now();
        let wait_for = |jobs: &[_], made| {
            while !jobs.iter().all(|job| matches!(desk.state(*job), Some(CookState::Ready(ready)) if ready == made)) {
                assert!(start.elapsed() < limit, "a cook never went on");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        // The two others keep their places until all three are done.
        wait_for(&users, 5);
        (0..2).for_each(|_| go.send(()).unwrap());
        wait_for(&others, 1);
        assert_eq!(count.1.load(Ordering::SeqCst), 3, "more at work than places");
        let jobs = locked(&queue.jobs);
        assert_eq!((jobs.aside, jobs.back), (0, 0));
    }

    #[test]
    fn a_job_depends_on_its_files_and_their_folders() {
        let live = Live::default();
        live.uses("art/Models/a.obj");
        for path in ["art/Models/a.obj", "art/models/A.OBJ", "art", "art/", "art/Models", ""] {
            assert!(live.depends_on(path), "{path}");
        }
        for path in ["art/Models/a.objx", "ar", "art/Models/a", "a.obj", "art/Models/a.obj/b"] {
            assert!(!live.depends_on(path), "{path}");
        }
    }
}
