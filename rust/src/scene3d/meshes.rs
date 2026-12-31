//! Where the extraction gets its meshes from, and which handle each of them has.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use glam::{IVec2, Vec3};

use crate::assets3d::{
    AssetPath, CookId, CookService, CookState, CookTicket, CookedMesh, Keep, MadeMesh, MeshSource, PiecesOf, TextureFile, TextureKind,
    TextureSource,
};
use crate::blockout3d::csg::BlockTree;
use crate::blockout3d::{BlockKey, BlockSpec};
use crate::components3d::Mesh3D;
use crate::core::threading::WorkScheduler;
use crate::physics3d::pose::world_pose;
use crate::render3d::nanite::mesh3d::import::{ImportedMaterial, ModelOutline};
use crate::render3d::nanite::{CookOptions, MeshAsset, PlantSway};
use crate::render3d::{LightStore, MeshHandle};
use crate::scene::{ComponentId, World};

/// A mesh that can be drawn.
#[derive(Clone)]
pub struct ReadyMesh3D {
    pub mesh: Arc<dyn MeshAsset>,
    /// Names of the material slots.
    pub slots: Arc<[String]>,
    /// By slot: metres that a texture covers with one repeat.
    pub texture_metres: Arc<[f32]>,
    /// By slot: whether its triangles end where the holes of its own material begin.
    pub outlined: Arc<[bool]>,
    /// What each slot looks like unless a `Material3D` replaces it. A slot without one is plain white.
    pub materials: Arc<[Option<ImportedMaterial>]>,
    /// What the maps of `materials` count in.
    pub textures: Arc<[TextureFile]>,
}

impl From<CookedMesh> for ReadyMesh3D {
    fn from(cooked: CookedMesh) -> Self {
        Self {
            mesh: cooked.mesh,
            slots: cooked.slots,
            texture_metres: cooked.texture_metres,
            outlined: cooked.outlined,
            materials: cooked.materials,
            textures: cooked.textures,
        }
    }
}

pub enum MeshState3D {
    Waiting,
    Ready(ReadyMesh3D),
    /// Why, for the log.
    Failed(String),
}

/// Finds meshes for the extraction. [`CookService`] is one.
pub trait MeshLibrary3D: Send {
    /// `plant` says how the wind moves the mesh, if it does.
    fn request(&mut self, source: MeshSource, plant: Option<PlantSway>) -> CookTicket;
    /// Lets the ticket stand for something else. [`state`](Self::state) gives the old mesh until the new one is
    /// ready, and for good if it fails. `false`, with nothing changed, while the last change isn't done.
    fn replace(&mut self, ticket: CookTicket, source: MeshSource, keep: Keep) -> bool;
    /// Whether a mesh from [`replace`](Self::replace) is still to come.
    fn is_replacing(&self, ticket: CookTicket) -> bool;
    /// Asked in every frame while it is `Waiting`, so that must not allocate.
    fn state(&self, ticket: CookTicket) -> MeshState3D;
    /// How much work a mesh is against others, for the bar of a loading screen.
    fn effort(&self, _source: &MeshSource) -> f32 {
        1.0
    }
    /// How much of a mesh that is still `Waiting` is done, from 0 to 1.
    fn progress(&self, _ticket: CookTicket) -> f32 {
        0.0
    }
    /// Another number when the state of a mesh that had been ready or had failed may be another one.
    fn version(&self) -> u64;
    /// Nobody needs the mesh or texture any more.
    fn release(&mut self, ticket: CookTicket);
    /// Where the finished light of light probes is kept. Without one it is worked out in every run.
    fn light(&self) -> Option<Arc<dyn LightStore>> {
        None
    }
    /// Whether everybody waits for it now, so that it may take all threads of the machine. Told in every frame.
    fn hurry(&self, _on: bool) {}
    /// Lets the models that wait be made in the order of their distance, see [`CookService::nearest_first`].
    fn nearest_first(&self, _distance: &dyn Fn(&AssetPath) -> Option<f32>) {}
    /// Whether a worker is busy with a mesh or texture right now.
    fn is_at_work(&self) -> bool {
        false
    }
    /// Textures are loaded on it. Without one nothing has any.
    fn work(&self) -> Option<Arc<WorkScheduler>> {
        None
    }
    /// For a picture that a component names.
    fn request_texture(&mut self, _source: TextureSource, _kind: TextureKind) -> Option<CookTicket> {
        None
    }
    fn texture_state(&self, _ticket: CookTicket) -> Option<CookState<TextureFile>> {
        None
    }
    /// The nodes of a model and the names of its meshes, for models that are drawn in parts. Read at once.
    fn outline(&self, _model: &AssetPath) -> Option<ModelOutline> {
        None
    }
    /// A file of the project was written, came or went, so what is made of it is made again.
    fn changed(&mut self, _file: &AssetPath) {}
    /// Whether one that was changed is still being read, while what came from it before stands in for it.
    fn is_renewing(&self) -> bool {
        false
    }
    /// Reads the color tables, the masks for lenses and the grooms that a world names. Called before each frame, as a scene is only
    /// whole with them, and a game that is held or paused makes no tick.
    fn provide_looks(&mut self, _world: &mut World) {}
    /// Gives the colliders of a world the shapes of the meshes they stand beside. Called before every tick.
    fn provide_collisions(&mut self, _world: &mut World) {}
    /// Lets workers make what [`provide_collisions`](Self::provide_collisions) will need for a world, and says how many
    /// models they are still at. For as long as the game is held and nothing can fall through what isn't there yet. `starts`
    /// is for the first time that it asks.
    fn prepare_collisions(&mut self, _world: &World, _starts: bool) -> usize {
        0
    }
    /// Has what can break in a world cut, and says how many things aren't yet. Nothing breaks before that.
    fn provide_pieces(&mut self, _world: &mut World) -> usize {
        0
    }
}

impl MeshLibrary3D for CookService {
    fn request(&mut self, source: MeshSource, plant: Option<PlantSway>) -> CookTicket {
        CookService::request(self, source, CookOptions { plant, ..CookOptions::default() })
    }

    fn replace(&mut self, ticket: CookTicket, source: MeshSource, keep: Keep) -> bool {
        CookService::replace(self, ticket, source, CookOptions::default(), keep)
    }

    fn is_replacing(&self, ticket: CookTicket) -> bool {
        matches!(self.update(ticket), Some(CookState::Waiting | CookState::Cooking { .. }))
    }

    fn state(&self, ticket: CookTicket) -> MeshState3D {
        match CookService::state(self, ticket) {
            Some(CookState::Ready(cooked)) => MeshState3D::Ready(cooked.into()),
            Some(CookState::Failed(failure)) => MeshState3D::Failed(failure.to_string()),
            Some(CookState::Waiting | CookState::Cooking { .. }) => MeshState3D::Waiting,
            None => MeshState3D::Failed("unknown ticket".into()),
        }
    }

    fn effort(&self, source: &MeshSource) -> f32 {
        CookService::effort(self, source)
    }

    fn progress(&self, ticket: CookTicket) -> f32 {
        match CookService::update(self, ticket) {
            Some(CookState::Cooking { progress }) => progress,
            _ => 0.0,
        }
    }

    /// A mesh changes when some job has ended.
    fn version(&self) -> u64 {
        let stats = CookService::work(self).stats();
        stats.completed + stats.failed + stats.cancelled
    }

    fn release(&mut self, ticket: CookTicket) {
        CookService::release(self, ticket);
    }

    fn light(&self) -> Option<Arc<dyn LightStore>> {
        CookService::light(self)
    }

    fn hurry(&self, on: bool) {
        CookService::hurry(self, on);
    }

    fn nearest_first(&self, distance: &dyn Fn(&AssetPath) -> Option<f32>) {
        CookService::nearest_first(self, distance);
    }

    fn is_at_work(&self) -> bool {
        CookService::is_at_work(self)
    }

    fn work(&self) -> Option<Arc<WorkScheduler>> {
        Some(CookService::work(self).clone())
    }

    fn request_texture(&mut self, source: TextureSource, kind: TextureKind) -> Option<CookTicket> {
        Some(CookService::request_texture(self, source, kind))
    }

    fn texture_state(&self, ticket: CookTicket) -> Option<CookState<TextureFile>> {
        CookService::texture_state(self, ticket)
    }

    fn outline(&self, model: &AssetPath) -> Option<ModelOutline> {
        CookService::outline(self, model).ok()
    }

    fn changed(&mut self, file: &AssetPath) {
        CookService::changed(self, file);
    }

    fn is_renewing(&self) -> bool {
        CookService::is_renewing(self)
    }

    fn provide_looks(&mut self, world: &mut World) {
        CookService::provide_looks(self, world);
    }

    fn provide_collisions(&mut self, world: &mut World) {
        CookService::provide_collisions(self, world);
    }

    fn prepare_collisions(&mut self, world: &World, starts: bool) -> usize {
        CookService::prepare_collisions(self, world, starts)
    }

    fn provide_pieces(&mut self, world: &mut World) -> usize {
        CookService::provide_pieces(self, world)
    }
}

/// The library all scenes of an engine share. Put it into `GameEngine::resources`, and every world with an
/// active `Camera3D` is drawn in 3D.
#[derive(Clone)]
pub struct Meshes3D(Arc<Mutex<dyn MeshLibrary3D>>);

impl Meshes3D {
    pub fn new(library: impl MeshLibrary3D + 'static) -> Self {
        Self(Arc::new(Mutex::new(library)))
    }
    /// For a library that something else holds too.
    pub fn shared(library: Arc<Mutex<dyn MeshLibrary3D>>) -> Self {
        Self(library)
    }
    pub(super) fn is_same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.0, &b.0),
            (None, None) => true,
            _ => false,
        }
    }
    /// See [`MeshLibrary3D::provide_looks`].
    pub fn provide_looks(&self, world: &mut World) {
        self.lock().provide_looks(world);
    }
    /// See [`MeshLibrary3D::provide_collisions`].
    pub fn provide_collisions(&self, world: &mut World) {
        self.lock().provide_collisions(world);
    }
    /// See [`MeshLibrary3D::prepare_collisions`].
    pub fn prepare_collisions(&self, world: &World, starts: bool) -> usize {
        self.lock().prepare_collisions(world, starts)
    }
    /// See [`MeshLibrary3D::provide_pieces`].
    pub fn provide_pieces(&self, world: &mut World) -> usize {
        self.lock().provide_pieces(world)
    }
    /// Lets the models that `world` waits for be cooked in the order of their distance from `eye`. Looks at every entity, so a few
    /// times a second is enough, and only while something is being cooked.
    pub fn nearest_first(&self, world: &World, eye: Vec3) {
        let mut nearest = HashMap::<AssetPath, f32>::new();
        for (id, entity) in world.iter() {
            let mut meshes = entity.components::<Mesh3D>().filter(|mesh| !mesh.asset.is_empty()).peekable();
            if meshes.peek().is_none() {
                continue;
            }
            let Some(place) = world_pose(world, id) else { continue };
            let distance = place.position.distance(eye);
            for mesh in meshes {
                nearest.entry(mesh.asset.clone()).and_modify(|known| *known = known.min(distance)).or_insert(distance);
            }
        }
        self.lock().nearest_first(&|path| nearest.get(path).copied());
    }
    /// See [`MeshLibrary3D::changed`].
    pub fn changed(&self, file: &AssetPath) {
        self.lock().changed(file);
    }
    pub(crate) fn is_renewing(&self) -> bool {
        self.lock().is_renewing()
    }
    pub(super) fn light(&self) -> Option<Arc<dyn LightStore>> {
        self.lock().light()
    }
    pub(super) fn lock(&self) -> MutexGuard<'_, dyn MeshLibrary3D + 'static> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Handles go up to here, which is `Capacity::meshes`.
const MOST: usize = 16_384;

/// How much of what has become ready one frame takes in, counted as in [`Entry::work`]. A second start finds all of a
/// street cooked, and taking it in at once is a pause everybody sees.
const MOST_NEW: usize = 512;
/// The same while something covers the picture.
const MOST_NEW_COVERED: usize = 8 * MOST_NEW;

/// Reserve space before announcing a mesh. Never separate the renderer's
/// handle from its data, even when a cached model is ready on first use.
#[derive(Default)]
struct Arrivals {
    limited: bool,
    writes: usize,
    bytes: usize,
}

impl Arrivals {
    fn admit(&mut self, writes: usize, bytes: usize) -> bool {
        if self.limited {
            // One indivisible large mesh must still make progress.
            if self.writes > 0 && (self.writes + writes > 64 || self.bytes + bytes > 4 * 1024 * 1024) {
                return false;
            }
            self.writes += writes;
            self.bytes += bytes;
        }
        true
    }

    fn mesh(&mut self, mesh: &dyn MeshAsset) -> bool {
        if !self.limited {
            return true;
        }
        // Tables, initial page and handle. Finer pages have their own queue.
        use std::mem::size_of_val;
        let tables = size_of_val(mesh.clusters()) + size_of_val(mesh.bvh()) + size_of_val(mesh.pages());
        let first = mesh.coarsest().map_or(128 * 1024, |page| size_of_val(page.words));
        self.admit(5, tables + first)
    }
}

#[test]
fn arriving_meshes_share_one_frame_allowance_and_large_ones_make_progress() {
    let mut work = Arrivals { limited: true, ..Default::default() };
    assert!(work.admit(64, 1));
    assert!(!work.admit(1, 1));
    let mut work = Arrivals { limited: true, ..Default::default() };
    assert!(work.admit(1, 4 * 1024 * 1024));
    assert!(!work.admit(1, 1));
    let mut work = Arrivals { limited: true, ..Default::default() };
    assert!(work.admit(1, 8 * 1024 * 1024));
    assert!(!work.admit(1, 0));
    assert!(Arrivals::default().admit(900, 100 * 1024 * 1024));
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    File(AssetPath, Option<PlantSway>),
    Block(BlockKey),
    /// Each cut block has a mesh of its own, so that it can change in place.
    Cut(ComponentId),
    /// By what is broken and how, see [`PiecesOf::id`].
    Pieces(CookId),
    /// Each piece of a terrain changes in place too.
    Terrain(ComponentId, IVec2),
    Made(ComponentId),
}

impl Key {
    fn plant(&self) -> Option<PlantSway> {
        match self {
            Key::File(_, plant) => *plant,
            Key::Block(_) | Key::Cut(_) | Key::Pieces(_) | Key::Terrain(..) | Key::Made(_) => None,
        }
    }
}

struct Entry {
    key: Key,
    source: MeshSource,
    ticket: Option<CookTicket>,
    ready: Option<ReadyMesh3D>,
    /// Instances with it.
    users: u32,
    /// Goes up when `ready` changes.
    version: u32,
    /// The epoch in which the mesh was first sent.
    announced: u64,
    failed: Option<String>,
    /// Its mesh is being replaced.
    replacing: bool,
    /// What it has is from another library, and this one hasn't answered yet.
    outdated: bool,
    /// See [`MeshLibrary3D::effort`]. Only the loading screen asks for it.
    effort: Option<f32>,
}

impl Entry {
    /// It has to be asked for in every frame until there is an answer.
    fn waits(&self) -> bool {
        (self.ready.is_none() || self.outdated) && self.failed.is_none()
    }

    /// Whether an instance has no mesh yet, or still the old one.
    fn is_awaited(&self) -> bool {
        self.users > 0 && (self.replacing || self.waits())
    }

    /// What it costs to draw a mesh for the first time: the instances are written, and the renderer gets its tables.
    fn work(&self) -> usize {
        let clusters = self.ready.as_ref().map_or(0, |ready| ready.mesh.clusters().len());
        4 + self.users as usize + clusters / 32
    }

    /// Asks for the mesh and takes it in if it is there. Returns whether `ready` is another one.
    fn poll(&mut self, library: &mut (dyn MeshLibrary3D + 'static), epoch: u64, arrivals: &mut Arrivals) -> bool {
        let ticket = *self.ticket.get_or_insert_with(|| library.request(self.source.clone(), self.key.plant()));
        match library.state(ticket) {
            MeshState3D::Ready(ready) => {
                let same_mesh = self.ready.as_ref().is_some_and(|old| Arc::ptr_eq(&old.mesh, &ready.mesh));
                if !same_mesh && self.waits() && !arrivals.mesh(&*ready.mesh) {
                    return false;
                }
                (self.failed, self.outdated) = (None, false);
                let same = self.ready.as_ref().is_some_and(|old| {
                    same_mesh && Arc::ptr_eq(&old.slots, &ready.slots)
                        && old.materials == ready.materials
                        && old.textures == ready.textures
                });
                if !same_mesh {
                    self.announced = epoch;
                }
                if !same {
                    self.version += 1;
                    self.ready = Some(ready);
                }
                return !same;
            }
            // What is drawn stays until there is something better.
            MeshState3D::Waiting => {}
            MeshState3D::Failed(why) => {
                self.outdated = false;
                if self.failed.replace(why.clone()).is_none() {
                    match &self.key {
                        Key::File(path, _) => crate::core::log_warning!("{} is not drawn: {why}.", path.as_str()),
                        Key::Block(_) | Key::Cut(_) => crate::core::log_warning!("A block is not drawn: {why}."),
                        Key::Terrain(..) => crate::core::log_warning!("A piece of a terrain is not drawn: {why}."),
                        Key::Made(_) => crate::core::log_warning!("Generated mesh is unavailable: {why}"),
                        // Physics gets them from the same place and says so.
                        Key::Pieces(_) => {}
                    }
                }
            }
        }
        false
    }
}

/// The meshes of one scene. An entry's place is its [`MeshHandle`].
#[derive(Default)]
pub(super) struct MeshTable {
    arrivals: Arrivals,
    library: Option<Meshes3D>,
    entries: Vec<Entry>,
    // Worker meshes use handles from the top down. Retire only after the last fade.
    streamed: Vec<Option<(u64, Arc<dyn MeshAsset>)>>,
    spare: Vec<usize>,
    by_key: HashMap<Key, u32>,
    seen: Option<u64>,
    /// Of the frame being made.
    epoch: u64,
    /// Goes up when a mesh that somebody may have already is another one.
    pub version: u32,
}

impl MeshTable {
    /// Another library starts from nothing. Returns whether it is another one.
    pub fn set_library(&mut self, library: Option<&Meshes3D>) -> bool {
        if Meshes3D::is_same(self.library.as_ref(), library) {
            return false;
        }
        self.release_all();
        self.library = library.cloned();
        for entry in &mut self.entries {
            (entry.failed, entry.outdated) = (None, entry.ready.is_some());
        }
        true
    }

    pub fn file(&mut self, path: &AssetPath, plant: Option<PlantSway>) -> Option<MeshHandle> {
        if path.is_empty() {
            return None;
        }
        self.acquire(Key::File(path.clone(), plant), || MeshSource::File(path.clone()))
    }

    /// The mesh of a block and the scale that gives it its size. `None` for a block nobody can build.
    pub fn block(&mut self, spec: &BlockSpec) -> Option<(MeshHandle, Vec3)> {
        let (key, scale) = spec.canonical();
        if key == BlockKey::default() {
            return None;
        }
        Some((self.acquire(Key::Block(key), || MeshSource::Block(spec.clone()))?, scale))
    }

    /// The mesh of a block and what acts on it, in its real size.
    pub fn cut(&mut self, block: ComponentId, tree: &BlockTree) -> Option<MeshHandle> {
        self.own(Key::Cut(block), || MeshSource::Cut(tree.clone()))
    }

    /// The mesh of a piece of a terrain.
    pub fn terrain(&mut self, terrain: ComponentId, piece: IVec2, source: impl FnMut() -> MeshSource) -> Option<MeshHandle> {
        self.own(Key::Terrain(terrain, piece), source)
    }

    pub fn made(&mut self, section: ComponentId, recipe: &Arc<MadeMesh>) -> Option<MeshHandle> {
        self.own(Key::Made(section), || MeshSource::Made(recipe.clone()))
    }

    /// A mesh that nobody shares and that changes in place.
    fn own(&mut self, key: Key, mut source: impl FnMut() -> MeshSource) -> Option<MeshHandle> {
        if let Some(at) = self.by_key.get(&key).copied() {
            // What it was when somebody last wanted it.
            self.entries[at as usize].source = source();
        }
        self.acquire(key, source)
    }

    /// What something breaks into.
    pub fn pieces(&mut self, pieces: &Arc<PiecesOf>) -> Option<MeshHandle> {
        self.acquire(Key::Pieces(pieces.id()), || MeshSource::Pieces(pieces.clone()))
    }

    /// Gives a cut block or a piece of a terrain another shape. The old one is drawn until the new one is ready. `false`, with nothing
    /// changed, while the last change isn't done: then ask again in the next frame.
    pub fn recut(&mut self, handle: MeshHandle, source: MeshSource, keep: Keep) -> bool {
        let entry = &mut self.entries[handle.0 as usize];
        if let (Some(ticket), Some(library)) = (entry.ticket, &self.library) {
            if !library.lock().replace(ticket, source.clone(), keep) {
                return false;
            }
            entry.replacing = true;
            entry.failed = None;
        }
        entry.source = source;
        true
    }

    fn acquire(&mut self, key: Key, source: impl FnOnce() -> MeshSource) -> Option<MeshHandle> {
        if let Some(at) = self.by_key.get(&key).copied() {
            self.entries[at as usize].users += 1;
            self.poll_first(at as usize);
            return Some(MeshHandle(at));
        }
        let fresh = |version| Entry {
            key: key.clone(),
            source: source(),
            ticket: None,
            ready: None,
            users: 1,
            version,
            announced: 0,
            failed: None,
            replacing: false,
            outdated: false,
            effort: None,
        };
        let at = if self.entries.len() + self.streamed.len() < MOST {
            self.entries.push(fresh(1));
            self.entries.len() - 1
        } else {
            // Until the new mesh is on the GPU the old one would be drawn in its place, so an old handle is
            // the last resort.
            let at = self.entries.iter().position(|entry| entry.users == 0)?;
            let entry = fresh(self.entries[at].version + 1);
            let old = std::mem::replace(&mut self.entries[at], entry);
            self.by_key.remove(&old.key);
            at
        };
        self.by_key.insert(key, at as u32);
        self.poll_first(at);
        Some(MeshHandle(at as u32))
    }

    /// A mesh that is there already is drawn in the frame that first wants it. When others have the handle it waits for
    /// [`update`](Self::update), or some of them would be drawn with another mesh in the same frame.
    fn poll_first(&mut self, at: usize) {
        let entry = &mut self.entries[at];
        if let (1, None, Some(library)) = (entry.users, entry.ticket, &self.library) {
            let changed = entry.poll(&mut *library.lock(), self.epoch, &mut self.arrivals);
            self.version = self.version.wrapping_add(u32::from(changed));
        }
    }

    /// Register a worker-cooked mesh in the same frame as its instances.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn streamed(&mut self, mesh: Arc<dyn MeshAsset>) -> Option<MeshHandle> {
        let record = Some((self.epoch, mesh));
        let at = if let Some(at) = self.spare.pop() {
            self.streamed[at] = record;
            at
        } else {
            if self.entries.len() + self.streamed.len() >= MOST {
                return None;
            }
            self.streamed.push(record);
            self.streamed.len() - 1
        };
        Some(MeshHandle((MOST - 1 - at) as u32))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn release_streamed(&mut self, handle: MeshHandle) {
        let at = MOST - 1 - handle.0 as usize;
        if self.streamed[at].take().is_some() {
            self.spare.push(at);
        }
    }

    /// Keeps the handle, in case the mesh is wanted again, but not the mesh.
    pub fn release(&mut self, handle: MeshHandle) {
        let entry = &mut self.entries[handle.0 as usize];
        entry.users -= 1;
        if entry.users == 0 {
            entry.ready = None;
            (entry.failed, entry.replacing, entry.outdated) = (None, false, false);
            entry.version += 1;
            if let (Some(ticket), Some(library)) = (entry.ticket.take(), &self.library) {
                library.lock().release(ticket);
            }
        }
    }

    pub fn get(&self, handle: MeshHandle) -> (u32, Option<&ReadyMesh3D>) {
        let entry = &self.entries[handle.0 as usize];
        (entry.version, entry.ready.as_ref())
    }

    pub(super) fn waits_for(&self, handle: MeshHandle) -> bool {
        self.library.is_some() && self.entries[handle.0 as usize].is_awaited()
    }

    /// Takes in what has become ready since the last frame, or at least a part of it. `epoch` is that of the frame being
    /// made, and `covered` whether something covers its picture.
    pub fn update(&mut self, epoch: u64, covered: bool) {
        self.arrivals = Arrivals::default();
        self.take_ready(epoch, covered);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn update_cells(&mut self, epoch: u64) {
        self.arrivals = Arrivals { limited: true, ..Default::default() };
        self.take_ready(epoch, false);
    }

    fn take_ready(&mut self, epoch: u64, covered: bool) {
        self.epoch = epoch;
        let Some(library) = &self.library else { return };
        let mut library = library.lock();
        library.hurry(covered);
        let version = library.version();
        let changed = self.seen.replace(version) != Some(version);
        let mut left = if covered { MOST_NEW_COVERED } else { MOST_NEW };
        for entry in self.entries.iter_mut().filter(|entry| entry.users > 0) {
            let replaced = entry.replacing && entry.ticket.is_none_or(|ticket| !library.is_replacing(ticket));
            entry.replacing &= !replaced;
            let waits = entry.waits();
            // The next frame asks again for whatever waits. One that failed is asked only after a change.
            if waits && left == 0 {
                continue;
            }
            if changed || replaced || waits {
                let is_new = entry.ready.is_none() || entry.outdated;
                let changed = entry.poll(&mut *library, epoch, &mut self.arrivals);
                self.version = self.version.wrapping_add(u32::from(changed));
                if changed && is_new {
                    left = left.saturating_sub(entry.work());
                }
            }
        }
    }

    /// See [`MeshLibrary3D::outline`].
    pub fn outline(&self, model: &AssetPath) -> Option<ModelOutline> {
        self.library.as_ref()?.lock().outline(model)
    }

    pub fn has_library(&self) -> bool {
        self.library.is_some()
    }

    /// Model files currently used by the scene that failed to load, with their error message.
    pub fn failed_files(&self) -> impl Iterator<Item = (&AssetPath, &str)> {
        self.entries.iter().filter(|entry| entry.users > 0).filter_map(|entry| {
            let Key::File(path, _) = &entry.key else { return None };
            let why = entry.failed.as_deref()?;
            Some((path, why))
        })
    }

    /// Whether an instance waits for its mesh.
    pub fn is_loading(&self) -> bool {
        self.library.is_some() && self.entries.iter().any(Entry::is_awaited)
    }

    /// How many meshes an instance waits for.
    pub fn loading(&self) -> usize {
        self.library.as_ref().map_or(0, |_| self.entries.iter().filter(|entry| entry.is_awaited()).count())
    }

    /// See [`MeshLibrary3D::is_at_work`].
    pub fn is_at_work(&self) -> bool {
        self.library.as_ref().is_some_and(|library| library.lock().is_at_work())
    }

    /// How much work the meshes of the scene are that aren't there yet, and all of them.
    pub fn work(&mut self) -> ([f32; 2], bool) {
        let Some(library) = &self.library else { return ([0.0; 2], false) };
        let mut building = false;
        let library = library.lock();
        // Whoever draws a model in parts asks for each of them, and all come from the same file.
        let mut parts: HashMap<String, f32> = HashMap::new();
        for entry in self.entries.iter_mut().filter(|entry| entry.users > 0) {
            entry.effort.get_or_insert_with(|| library.effort(&entry.source));
            if let Key::File(path, _) = &entry.key {
                *parts.entry(path.file().to_owned()).or_default() += 1.0;
            }
        }
        let (mut left, mut all) = (0.0, 0.0);
        for entry in self.entries.iter().filter(|entry| entry.users > 0) {
            let shared = if let Key::File(path, _) = &entry.key { parts[path.file()] } else { 1.0 };
            let effort = entry.effort.unwrap_or(1.0) / shared;
            all += effort;
            if entry.is_awaited() {
                let progress = entry.ticket.map_or(0.0, |ticket| library.progress(ticket));
                // A record served straight from the cache never reports an import.
                building |= matches!(&entry.key, Key::File(..)) && progress > 0.0;
                left += effort * (1.0 - progress);
            }
        }
        ([left, all], building)
    }

    /// Every mesh the renderer doesn't have yet when it has all up to `taken`.
    pub fn send(&self, taken: u64, into: &mut Vec<(MeshHandle, Arc<dyn MeshAsset>)>) {
        for (at, entry) in self.streamed.iter().enumerate() {
            if let Some((epoch, mesh)) = entry && *epoch > taken {
                into.push((MeshHandle((MOST - 1 - at) as u32), mesh.clone()));
            }
        }
        for (at, entry) in self.entries.iter().enumerate() {
            if let Some(ready) = entry.ready.as_ref().filter(|_| entry.announced > taken) {
                into.push((MeshHandle(at as u32), ready.mesh.clone()));
            }
        }
    }

    fn release_all(&mut self) {
        let Some(library) = self.library.take() else { return };
        let mut library = library.lock();
        for entry in &mut self.entries {
            if let Some(ticket) = entry.ticket.take() {
                library.release(ticket);
            }
        }
    }
}

impl Drop for MeshTable {
    fn drop(&mut self) {
        self.release_all();
    }
}
