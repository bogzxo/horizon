//! What a job does: read the source, look into the cache, and cook what is not there.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use glam::{Affine3, Vec2};
use serde::{Deserialize, Serialize};

use super::cache::{self, Digests, PICTURE, RECORD, digest, file_failure, mark_used, remove_unused, sealed};
use super::clips;
use super::flatten::{MOST_TRIANGLES, flatten, unshaped};
use super::ground;
use super::key::{BC5, BC7, Key, opened, shipped_look, shipped_mask, shipped_tile};
use super::light::LightCache;
use super::packed::{PackedIndex, PackedTexture, tell_of_wind};
use super::bake;
use super::pieces::{self, PIECES_VERSION, PiecesOf, Whole};
use super::service::{CookStats, CoverProgress, CoverRequest, Lanes, Live, locked};
use super::spent::{self, Work};
use super::texture::{self, Lost, TextureFile, TextureKind, TextureSource};
use super::shipped::{self, open_mesh};
use super::{AssetPath, CACHE_DIRECTORY, CookFailure, CookId, CookedMesh, Keep, Mender, MeshSource, SHARED_CACHE};
use crate::blockout3d::csg::BlockTree;
use crate::blockout3d::pieces::PiecesError;
use crate::blockout3d::shape;
use crate::components3d::{Anatomy, ClipEvent3D, GarmentCoverage, GroundPaint, LookFile, LookKind, SOFTENED, soften};
use crate::desktop::PlatformPaths;
use crate::physics3d::ShapeStore;
use crate::render3d::LightStore;
use crate::render3d::nanite::brick::{Holes, brick_version};
use crate::render3d::nanite::mesh3d::import::{
    self, FolderFiles, ImportError, ImportFiles, ImportedImage, ImportedMaterial, ModelOutline, OpenModel,
    PackedMaterial,
};
use crate::render3d::nanite::mesh3d::rig::MAX_BONES;
use crate::rig3d::{self, RigFile};
use crate::render3d::nanite::mesh3d::{MaterialSlot, RasterClass, TriMesh};
use crate::render3d::nanite::outline::{OUTLINE_VERSION, Picture};
use crate::render3d::nanite::page::StreamedMesh;
use crate::render3d::nanite::{self, CookOptions, HMeshError, Jobs, MeshAsset};
use crate::terrain::{Heights, read_tile, tile_of_name};

/// Goes up when the same parts of a prefab give another mesh than before.
const JOINED_VERSION: u32 = 1;
/// Goes up when the clusters of a mesh with bones get other boxes, see `horizon_nanite::rooms`. Only those meshes are cooked again.
const ROOMS_VERSION: u32 = 2;

/// Shares of the progress. Clusters take by far the longest.
const IMPORTED: f32 = 0.05;
const TEXTURES: f32 = 0.25;

#[derive(Default)]
struct Counts {
    imported: AtomicUsize,
    meshes: AtomicUsize,
    textures: AtomicUsize,
    hits: AtomicUsize,
}

fn count(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::Relaxed);
}

type Bring = dyn Fn(&Path) -> bool + Send + Sync;

/// What a job gives. In a browser it promises that.
pub(super) type Answer<T> = Result<T, CookFailure>;

/// The project's folder and the caches.
pub(super) struct Kitchen {
    root: PathBuf,
    /// The one that all projects of the user share comes first, and everything new goes there. The project's own is
    /// still looked into, for what was cooked before there was a shared one or came along with the project.
    caches: Vec<PathBuf>,
    /// The folder the shared cache lies in, and its place there.
    shared: Option<(PathBuf, &'static str)>,
    counts: Counts,
    /// Held while a file is marked as used, or looked at and removed.
    cleaning: Mutex<()>,
    /// Files that somebody couldn't read. They count as missing until they are written again.
    damaged: Mutex<HashSet<PathBuf>>,
    /// Those that were made again, or couldn't be. Held while one is.
    mended: Mutex<HashSet<PathBuf>>,
    /// The warnings that are in the log already, with their file. Every part of a model has those of the whole file.
    told: Mutex<HashSet<String>>,
    /// See [`bringing`](Self::bringing).
    bring: Option<Box<Bring>>,
    digests: Digests,
    /// How often a source file has changed.
    changes: AtomicU64,
    /// What a finished game brings instead of its models. Empty for a project.
    packed: PackedIndex,
    /// By file: the models that somebody wants parts of.
    shelves: Mutex<HashMap<String, Weak<Shelf>>>,
}

/// The shapes of large colliders lie beside the cooked meshes. A cliff takes seconds to work out and a moment to read.
struct Shapes(Arc<Kitchen>);

impl Shapes {
    fn file(&self, name: &str) -> PathBuf {
        self.0.cache_file(&format!("{}.shape", Key::new("collision shape").part(name.as_bytes()).finish()))
    }
}

impl ShapeStore for Shapes {
    fn has(&self, name: &str) -> bool {
        self.0.has(&self.file(name))
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let file = self.file(name);
        if !self.0.has(&file) {
            return None;
        }
        let bytes = shipped::read(&file).ok().and_then(opened);
        if bytes.is_none() {
            // The next one who makes it writes it again.
            locked(&self.0.damaged).insert(file);
        }
        bytes
    }

    fn write(&self, name: &str, bytes: Vec<u8>) {
        let (file, bytes) = (self.file(name), sealed(bytes));
        _ = self.0.save(&file, &Live::default(), |out| out.write_all(&bytes).map_err(|why| file_failure(&file, why)));
    }
}

/// Holds one model open while parts of it are cooked. A street is one file of 200 MB with 500 parts, and without this
/// each of them reads all of it.
#[derive(Default)]
pub(super) struct Shelf {
    /// Jobs that have not ended.
    users: AtomicUsize,
    open: Mutex<Option<Arc<Opened>>>,
}

#[cfg(test)]
impl Shelf {
    /// How many jobs use it, and whether the model is open.
    pub fn state(&self) -> (usize, bool) {
        (self.users.load(Ordering::Acquire), locked(&self.open).is_some())
    }
}

/// What a job has from when it is asked for until it ends. The last one closes the model.
pub(super) struct ShelfUse(Arc<Shelf>);

impl ShelfUse {
    pub fn new(shelf: &Arc<Shelf>) -> Self {
        shelf.users.fetch_add(1, Ordering::AcqRel);
        Self(shelf.clone())
    }
}

impl Drop for ShelfUse {
    fn drop(&mut self) {
        if self.0.users.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut open = locked(&self.0.open);
            // Somebody may have come in the meantime.
            if self.0.users.load(Ordering::Acquire) == 0 {
                *open = None;
            }
        }
    }
}

/// Files that were read, and their content. Without content a file was missing.
type Files = Vec<(String, Option<CookId>)>;

struct Opened {
    content: CookId,
    /// [`Kitchen::changes`] before anything was read.
    changes: u64,
    model: OpenModel,
    files: Files,
    /// By number. A material is made by the first part that needs it, and the others wait for that.
    materials: Mutex<HashMap<usize, Arc<Mutex<Option<Arc<CookedMaterial>>>>>>,
}

/// A material whose maps are places in `textures`. The pictures themselves are gone.
struct CookedMaterial {
    packed: PackedMaterial,
    textures: Vec<RecordedTexture>,
    files: Files,
}

/// What was read of a model, with a material for each slot of its mesh. The maps of the materials are places in `textures`.
struct ReadModel {
    content: CookId,
    files: Files,
    mesh: TriMesh,
    materials: Vec<Option<ImportedMaterial>>,
    textures: Vec<RecordedTexture>,
    warnings: Vec<String>,
    rig_file: RigFile,
    events: Vec<ClipEvent3D>,
}

/// What a model gave the last time, so that a model that didn't change is not read again.
#[derive(Serialize, Deserialize)]
struct Record {
    /// Every other file the model names.
    files: Files,
    mesh: CookId,
    materials: Vec<Option<ImportedMaterial>>,
    textures: Vec<RecordedTexture>,
    warnings: Vec<String>,
    /// The text of the file beside the model with what somebody changed about its rig.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rig: Option<String>,
    /// The named moments of its clips. Records from before there were any have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    events: Vec<ClipEvent3D>,
    /// How the soft parts of a body were found. Records from before there were any have 0.
    #[serde(default)]
    softened: u32,
}

impl Record {
    /// Whether it was written by a version that couldn't read the shape keys of the model yet. That one always said so.
    fn lacks_shapes(&self) -> bool {
        self.warnings.iter().any(|warning| warning.contains("morph targets") && warning.contains("aren't supported"))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct RecordedTexture {
    id: CookId,
    name: String,
    size: u32,
    kind: TextureKind,
}

/// Reads the files of the project for one job, and remembers which.
struct Reader<'a> {
    files: FolderFiles,
    live: &'a Live,
    digests: &'a Digests,
    read: RefCell<Files>,
}

impl Reader<'_> {
    /// What a file holds now, or nothing if it is missing. This doesn't count as reading it.
    fn content(&self, path: &str) -> Option<CookId> {
        if self.live.is_cancelled() {
            return None;
        }
        self.live.uses(path);
        self.digests.of(&self.files.resolve(path).ok()?).ok()
    }
}

impl ImportFiles for Reader<'_> {
    fn folder(&self) -> &str {
        self.files.folder()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if self.live.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        self.live.uses(path);
        let bytes = self.files.read(path);
        self.read.borrow_mut().push((path.into(), bytes.as_deref().ok().map(digest)));
        bytes
    }
}

fn import_failure(error: ImportError) -> CookFailure {
    CookFailure::Import(Arc::new(error))
}

impl Kitchen {
    pub fn new(root: PathBuf) -> Self {
        Self::with_shared(root, shared_cache())
    }

    pub fn with_shared(root: PathBuf, shared: Option<(PathBuf, &'static str)>) -> Self {
        let own = root.join(CACHE_DIRECTORY);
        let caches: Vec<_> = shared.iter().map(|(folder, place)| folder.join(place)).chain([own]).collect();
        let place = root.canonicalize().unwrap_or_else(|_| root.clone());
        let seen = Key::new("seen").part(place.as_os_str().as_encoded_bytes()).finish();
        Self {
            digests: Digests::kept_in(caches[0].join(format!("{seen}.seen"))),
            caches,
            shared,
            packed: PackedIndex::read(&root),
            root,
            counts: Counts::default(),
            cleaning: Mutex::new(()),
            told: Mutex::default(),
            damaged: Mutex::default(),
            mended: Mutex::default(),
            bring: None,
            changes: AtomicU64::new(0),
            shelves: Mutex::default(),
        }
    }

    /// `bring` writes a cooked file again that came with a finished game.
    pub fn bringing(mut self, bring: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.bring = Some(Box::new(bring));
        self
    }

    /// Where the parts of a file find it open. The same one for all of them.
    pub fn shelf(&self, file: &str) -> Arc<Shelf> {
        let mut shelves = locked(&self.shelves);
        if let Some(shelf) = shelves.get(file).and_then(Weak::upgrade) {
            return shelf;
        }
        shelves.retain(|_, shelf| shelf.strong_count() > 0);
        let shelf = Arc::<Shelf>::default();
        shelves.insert(file.into(), Arc::downgrade(&shelf));
        shelf
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A source file changed, or something in a folder, and its time may not tell.
    pub fn changed(&self, path: &AssetPath) {
        self.changes.fetch_add(1, Ordering::AcqRel);
        self.digests.forget(&self.root, path);
    }

    /// Keeps the shapes of colliders for the next start.
    pub fn shapes(self: &Arc<Self>) -> Option<Arc<dyn ShapeStore>> {
        Some(Arc::new(Shapes(self.clone())))
    }

    pub fn light(&self) -> Option<Arc<dyn LightStore>> {
        Some(Arc::new(LightCache::with(self.root(), self.packed.light().to_vec())))
    }

    /// Removes what nobody has used for a long time. Returns how many files that were.
    pub fn clean(&self) -> usize {
        let shared = self.shared.iter().map(|(folder, place)| remove_unused(folder, place, &self.cleaning));
        shared.sum::<usize>() + remove_unused(&self.root, CACHE_DIRECTORY, &self.cleaning)
    }

    /// Where a cooked file is, or where it has to go if no cache has it.
    fn cache_file(&self, name: &str) -> PathBuf {
        let mut places = self.caches.iter().map(|cache| cache.join(name));
        places.find(|file| self.is_there(file)).unwrap_or_else(|| self.caches[0].join(name))
    }

    fn is_there(&self, file: &Path) -> bool {
        shipped::is_there(file) && !locked(&self.damaged).contains(file)
    }

    /// Writes a cooked file. If it was damaged it isn't any more.
    fn save(
        &self,
        file: &Path,
        live: &Live,
        write: impl FnOnce(&mut dyn io::Write) -> Result<(), CookFailure>,
    ) -> Result<(), CookFailure> {
        cache::save(file, live, write)?;
        locked(&self.damaged).remove(file);
        Ok(())
    }

    /// Gets a file that can't be read from another cache or from the game, or else calls `cook`, which has to do again
    /// what the file came from. That happens once for a file. Returns where it is now.
    ///
    /// `cook` must not come back here.
    fn mend(&self, file: &Path, cook: impl FnOnce()) -> Option<PathBuf> {
        let name = file.file_name()?.to_str()?;
        let now = || Some(self.cache_file(name)).filter(|file| self.is_there(file));
        let mut mended = locked(&self.mended);
        if mended.insert(file.into()) {
            crate::core::log_warning!("{} is damaged or missing. Rebuilding it.", file.display());
            locked(&self.damaged).insert(file.into());
            if now().is_none() {
                if self.bring.as_ref().is_some_and(|bring| bring(file)) {
                    locked(&self.damaged).remove(file);
                } else {
                    cook();
                }
            }
        }
        now()
    }

    /// Mends files by doing the job again that they came from. It finds in the cache what is still whole.
    fn mender(self: &Arc<Self>, again: impl Fn(&Arc<Self>, &Arc<Live>) + Send + Sync + 'static) -> Mender {
        let kitchen = self.clone();
        Mender::new(move |file| kitchen.mend(file, || again(&kitchen, &Arc::default())))
    }

    /// Whether a cached file is there. If so it is safe from [`clean`](Self::clean) from now on.
    fn has(&self, file: &Path) -> bool {
        let _cleaning = locked(&self.cleaning);
        self.is_there(file) && mark_used(file)
    }

    pub fn stats(&self) -> CookStats {
        let of = |counter: &AtomicUsize| counter.load(Ordering::Relaxed);
        let Counts { imported, meshes, textures, hits } = &self.counts;
        CookStats { imported: of(imported), meshes_cooked: of(meshes), textures_cooked: of(textures), hits: of(hits) }
    }

    pub fn mesh(
        self: &Arc<Self>,
        source: &MeshSource,
        options: &CookOptions,
        keep: Keep,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<CookedMesh, CookFailure> {
        // If something is wrong with what the game has brought the model may still be there.
        if keep != Keep::Passing
            && let Some(packed) = self.packed_mesh(source, options)
        {
            return Ok(packed);
        }
        self.cook(source, options, keep, live, jobs)
    }

    fn cook(
        self: &Arc<Self>,
        source: &MeshSource,
        options: &CookOptions,
        keep: Keep,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<CookedMesh, CookFailure> {
        let (from, with, lanes) = (source.clone(), options.clone(), jobs.later());
        let mender = self.mender(move |kitchen, live| {
            if let Some(jobs) = lanes(live)
                && let Err(why) = kitchen.cook(&from, &with, Keep::Final, live, &jobs)
            {
                crate::core::log_warning!("Rebuild failed: {why}");
            }
        });
        match source {
            MeshSource::Block(spec) => {
                shape::check(spec)?;
                self.block(shape::canonical_spec(spec).mesh(), options, keep, live, jobs, &mender)
            }
            MeshSource::Cut(tree) => {
                let mesh = tree.mesh()?;
                live.check()?;
                self.block(mesh, options, keep, live, jobs, &mender)
            }
            MeshSource::File(path) if is_cooked(path.file()) => self.cooked_file(path, live),
            MeshSource::File(path) if path.is_in_prefab() => self.joined(path, options, live, jobs, &mender),
            MeshSource::File(path) => {
                let cooked = self.model(path, None, options, live, jobs, &mender)?;
                // A model that lacks a clip or a picture looks whole at first, so the log says what is missing.
                for warning in cooked.warnings.iter() {
                    let line = format!("{}: {warning}", path.file());
                    if locked(&self.told).insert(line.clone()) {
                        crate::core::log_warning!("{line}");
                    }
                }
                Ok(cooked)
            }
            MeshSource::Pieces(pieces) => match &pieces.of {
                Whole::Model(path) if is_cooked(path.file()) => Err(PiecesError::Cooked.into()),
                Whole::Model(path) => self.model(path, Some(pieces), options, live, jobs, &mender),
                Whole::Block(tree) => self.broken_block(tree, pieces, options, live, jobs, &mender),
                Whole::Made(recipe) => {
                    let (mesh, _) = super::building::mesh(recipe, true, |path| {
                        let (_, _, bytes) = self.main_file(path, live)?;
                        Ok(bytes.to_vec())
                    })?;
                    let reader = self.reader(&pieces.baked, live)?;
                    let broken = self.pieces_of(&mesh, pieces, &reader, live, jobs)?;
                    self.block(broken, options, Keep::Final, live, jobs, &mender)
                }
            },
            MeshSource::Terrain(part) => self.block(ground::mesh_of(part), options, keep, live, jobs, &mender),
            MeshSource::Made(recipe) => {
                let mesh = match recipe.as_ref() {
                    super::MadeMesh::CutDraft(of) => {
                        let run = |count, work: Arc<dyn Fn(usize) + Send + Sync>| {
                            let live = live.clone();
                            jobs.each(count, move |at| {
                                if !live.is_cancelled() {
                                    work(at);
                                }
                            });
                        };
                        let (mesh, mut materials, images) = super::CutModel::with_run(self.root(), of, &run)?.into_draft();
                        live.check()?;
                        let textures = self.material_textures(materials.iter_mut().collect(), images, live, jobs)?;
                        let mut cooked = self.passing(&mesh, options, live, jobs, &mender)?;
                        cooked.materials = materials.into_iter().map(Some).collect::<Vec<_>>().into();
                        cooked.textures = textures.into_iter().map(|texture| self.texture_file(texture, &mender)).collect();
                        return Ok(cooked);
                    }
                    super::MadeMesh::RuinDraft(draft) => {
                        let (of, ruin) = draft.as_ref();
                        let run = |count, work: Arc<dyn Fn(usize) + Send + Sync>| {
                            let live = live.clone();
                            jobs.each(count, move |at| {
                                if !live.is_cancelled() {
                                    work(at);
                                }
                            });
                        };
                        let (mesh, mut materials, images) = super::CutModel::with_ruin_run(self.root(), of, ruin, true, &run)?.into_draft();
                        live.check()?;
                        let textures = self.material_textures(materials.iter_mut().collect(), images, live, jobs)?;
                        let mut cooked = self.passing(&mesh, options, live, jobs, &mender)?;
                        cooked.materials = materials.into_iter().map(Some).collect::<Vec<_>>().into();
                        cooked.textures = textures.into_iter().map(|texture| self.texture_file(texture, &mender)).collect();
                        return Ok(cooked);
                    }

                    super::MadeMesh::Building(_) | super::MadeMesh::Polygon { .. } | super::MadeMesh::BlockDraft(_) => {
                        let (mesh, warnings) = super::building::mesh(recipe, false, |path| {
                            let (_, _, bytes) = self.main_file(path, live)?;
                            Ok(bytes.to_vec())
                        })?;
                        live.check()?;
                        let mut cooked = self.block(mesh, options, keep, live, jobs, &mender)?;
                        for warning in &warnings {
                            if locked(&self.told).insert(warning.clone()) {
                                crate::core::log_warning!("{warning}");
                            }
                        }
                        cooked.warnings = warnings.into();
                        return Ok(cooked);
                    }
                    super::MadeMesh::Road { edges, surface_length } => horizon_paths::road_strip(edges, *surface_length),
                    super::MadeMesh::Tube { frames, tube } => horizon_paths::sweep(frames, *tube),
                    super::MadeMesh::Junction { shapes, surface_length } => horizon_paths::junction_mesh(shapes, *surface_length),
                    super::MadeMesh::Bent { model, frames, length, triangle_budget } => {
                        let file = AssetPath::new(model.file());
                        let reader = self.reader(&file, live)?;
                        let name = reader.folder_path(file.as_str().rsplit('/').next().unwrap_or_default());
                        let ReadModel { mesh, materials, textures, warnings, .. } = self.read_model(model, &name, [&None, &None], live, jobs)?;
                        let mesh = horizon_paths::bend_repeated(&mesh, frames, *length, *triangle_budget)
                            .map_err(|why| CookFailure::Made { what: recipe.title(), reason: why.to_string() })?;
                        live.check()?;
                        if keep == Keep::Passing {
                            let mut cooked = self.passing(&mesh, options, live, jobs, &mender)?;
                            cooked.textures = textures.into_iter().map(|texture| self.texture_file(texture, &mender)).collect();
                            cooked.materials = materials.into();
                            cooked.warnings = warnings.into();
                            return Ok(cooked);
                        }
                        let seen = SeenThrough::of(&materials, &textures);
                        let (id, mesh) = self.geometry(mesh, &name, options, &seen, live, jobs)?;
                        let textures = textures.into_iter().map(|texture| self.texture_file(texture, &mender)).collect();
                        return Ok(self.serve(id, self.mesh_file(id), mesh, materials, textures, warnings, &mender));
                    }
                }
                .map_err(|why| CookFailure::Made { what: recipe.title(), reason: why.to_string() })?;
                live.check()?;
                self.block(mesh, options, keep, live, jobs, &mender)
            }
        }
    }

    /// The pieces of a block. To cut it takes longer than to read what came of it, so there is a record of that.
    fn broken_block(
        &self,
        tree: &BlockTree,
        pieces: &PiecesOf,
        options: &CookOptions,
        live: &Live,
        jobs: &Lanes,
        mender: &Mender,
    ) -> Result<CookedMesh, CookFailure> {
        let what = Key::new("pieces of a block").cooker(options).number(ROOMS_VERSION).part(format!("{tree:?}").as_bytes());
        let reader = self.reader(&if pieces.baked.is_empty() { AssetPath::new("block") } else { pieces.baked.clone() }, live)?;
        let baked = (!pieces.baked.is_empty()).then(|| reader.content(pieces.baked.as_str()));
        let what = baked.iter().flatten().fold(what, |key, content| key.part(&content.0));
        let record_file = self.cache_file(&format!("{}.json", of_pieces(what, pieces).finish()));
        let recorded = || -> Option<(Record, StreamedMesh)> {
            let record: Record = serde_json::from_slice(&opened(shipped::read(&record_file).ok()?)?).ok()?;
            let mesh = self.cached_geometry(record.mesh)?;
            Some((record, mesh))
        };
        if let Some((record, mesh)) = self.has(&record_file).then(recorded).flatten() {
            return Ok(self.serve_record(record, mesh, mender));
        }
        let mesh = self.pieces_of(&tree.mesh()?, pieces, &reader, live, jobs)?;
        let (id, mesh) = self.geometry(mesh, "", options, &SeenThrough::default(), live, jobs)?;
        let materials = vec![None; mesh.slots().len()];
        let record = Record { files: vec![], mesh: id, materials, textures: vec![], warnings: vec![], rig: None, events: vec![], softened: SOFTENED };
        let json = sealed(serde_json::to_vec(&record).map_err(|e| file_failure(&record_file, e))?);
        self.save(&record_file, live, |out| out.write_all(&json).map_err(|e| file_failure(&record_file, e)))?;
        Ok(self.serve_record(record, mesh, mender))
    }

    /// The mesh of all pieces of `mesh`, cut now or read from the file that somebody has baked.
    fn pieces_of(&self, mesh: &TriMesh, pieces: &PiecesOf, reader: &Reader<'_>, live: &Live, jobs: &Lanes) -> Result<TriMesh, CookFailure> {
        let done = if pieces.baked.is_empty() {
            pieces::broken_up(mesh, &pieces.cutting, &|count, job| jobs.run(count, job))
        } else {
            bake::read_chunks(&pieces.baked, reader, &mesh.slots).and_then(|(pieces, scale)| pieces::laid_apart(pieces, scale))
        };
        // Somebody who has given up isn't told that the model can't be cut.
        live.check()?;
        done
    }

    fn block(
        &self,
        mesh: TriMesh,
        options: &CookOptions,
        keep: Keep,
        live: &Live,
        jobs: &Lanes,
        mender: &Mender,
    ) -> Result<CookedMesh, CookFailure> {
        if keep == Keep::Passing {
            return self.passing(&mesh, options, live, jobs, mender);
        }
        let (id, mesh) = self.geometry(mesh, "", options, &SeenThrough::default(), live, jobs)?;
        let slots = mesh.slots().len();
        Ok(self.serve(id, self.mesh_file(id), mesh, vec![None; slots], vec![], vec![], mender))
    }

    /// A mesh the game has brought.
    fn packed_mesh(self: &Arc<Self>, source: &MeshSource, options: &CookOptions) -> Option<CookedMesh> {
        let packed = self.packed.mesh(source, options)?.clone();
        tell_of_wind(source, &packed, options.plant);
        let file = self.mesh_file(packed.mesh);
        let open = |file: PathBuf| Some((open_mesh(&file).ok()?, file));
        let (mesh, file) = open(file.clone()).or_else(|| open(self.mend(&file, || {})?))?;
        count(&self.counts.hits);
        let mender = self.mender(|_, _| {});
        let (rig_file, events) = (packed.rig_file(), packed.events.clone().into());
        let textures = packed.textures.into_iter().map(|texture| self.packed_texture(texture, &mender)).collect();
        let served = self.serve(packed.mesh, file, mesh, packed.materials, textures, vec![], &mender);
        Some(CookedMesh { rig_file, events, ..served })
    }

    fn packed_texture(&self, texture: PackedTexture, mender: &Mender) -> TextureFile {
        let PackedTexture { id, name, size, kind } = texture;
        // The picture itself needn't be there, only what is made from it. If that is gone too, it was in the game's own.
        let own = |cache: &PathBuf| cache.join(format!("{id}.png"));
        let there = |file: &PathBuf| ["png", BC7, BC5].iter().any(|kind| shipped::is_there(&file.with_extension(kind)));
        let file = self.caches.iter().map(own).find(there);
        let file = file.unwrap_or_else(|| self.root.join(CACHE_DIRECTORY).join(format!("{id}.png")));
        TextureFile { id, name: name.into(), file, size, kind, mender: mender.clone() }
    }

    pub fn outline(&self, path: &AssetPath) -> Result<ModelOutline, CookFailure> {
        if let Some(outline) = self.packed.outline(path) {
            return Ok(outline);
        }
        let (_, name, bytes) = self.main_file(&AssetPath::new(path.file()), &Live::default())?;
        import::outline(&name, &bytes).map_err(import_failure)
    }

    /// A whole model as it was made, with the zones of its body. It is neither cooked nor kept.
    fn as_made(&self, path: &AssetPath) -> Result<TriMesh, CookFailure> {
        let live = Live::default();
        let (reader, name, bytes) = self.main_file(&AssetPath::new(path.file()), &live)?;
        let mut model = import::import(&name, &bytes, &reader).map_err(import_failure)?;
        let rig = rig3d::read_beside(&rig3d::file_of(&name), &reader).unwrap_or_default();
        horizon_motion::hang_together(&mut model, &rig.bones);
        let refuse = |message| import_failure(ImportError::Damaged { name: name.as_str().into(), message });
        let (mut mesh, _) = flatten(&model).map_err(refuse)?;
        soften(&mut mesh, &rig);
        Ok(mesh)
    }

    /// The meshes are shared by every comparison in this outfit.
    pub fn outfit_coverage(
        &self, body: &AssetPath, requests: &[CoverRequest], progress: &CoverProgress,
    ) -> Result<Vec<Result<GarmentCoverage, String>>, String> {
        use rayon::prelude::*;

        let mut meshes = HashMap::new();
        let paths = std::iter::once(body).chain(requests.iter().flat_map(|one| std::iter::once(&one.garment).chain(&one.under)));
        for path in paths {
            if progress.is_cancelled() {
                return Err("Coverage detection canceled".into());
            }
            meshes.entry(path).or_insert_with(|| self.as_made(path).map_err(|why| why.to_string()));
        }
        let read = |path: &AssetPath| meshes[path].as_ref().map_err(String::clone);
        let body = read(body)?;
        Ok(requests.par_iter().map(|one| {
            if !one.opaque_fabric {
                progress.advance(1 + one.under.len());
                return Ok(GarmentCoverage {
                    garments: one.under.iter().cloned().map(|path| (path, Default::default())).collect(),
                    ..Default::default()
                });
            }
            let measure = || {
                let clothes = read(&one.garment)?;
                let under = one.under.iter().map(|path| Ok((path.clone(), read(path)?))).collect::<Result<Vec<_>, String>>()?;
                super::covers::covered(body, clothes, &under, progress).map_err(|why| format!("{}: {why}", one.garment.as_str()))
            };
            let found = measure();
            if found.is_err() {
                progress.advance(1 + one.under.len());
            }
            found
        }).collect())
    }

    /// See [`CookService::effort`](super::CookService::effort). What a game was published with is only read, and all of it is
    /// about as quick.
    pub fn effort(&self, path: &AssetPath) -> f32 {
        /// Bytes that are as much work as a block.
        const ONE: f32 = 100_000.0;
        /// The file doesn't tell how large its models are.
        const PREFAB: f32 = 300.0;
        if path.is_in_prefab() {
            return PREFAB;
        }
        let size = |file: &Path| std::fs::metadata(file).map_or(0, |file| file.len());
        let file = self.root.join(path.file());
        // The geometry of a `.gltf` lies beside it.
        let beside = if file.extension().is_some_and(|kind| kind == "gltf") { size(&file.with_extension("bin")) } else { 0 };
        1.0 + (size(&file) + beside) as f32 / ONE
    }

    pub fn texture(
        self: &Arc<Self>,
        source: &TextureSource,
        kind: TextureKind,
        live: &Arc<Live>,
    ) -> Result<TextureFile, CookFailure> {
        if let Some(texture) = self.packed.texture(source, kind) {
            count(&self.counts.hits);
            return Ok(self.packed_texture(texture.clone(), &self.mender(|_, _| {})));
        }
        self.cook_picture(source, kind, live)
    }

    /// A mask of ground, as it is in its file.
    pub fn mask(&self, path: &AssetPath, live: &Live) -> Answer<Arc<GroundPaint>> {
        let (name, bytes, _) = self.as_it_is(path, shipped_mask(path), live)?;
        let paint = GroundPaint::read(&bytes, glam::Vec2::ONE);
        paint.map(Arc::new).map_err(|why| cache::file_failure(Path::new(&name), why))
    }

    /// The heights of a terrain, from the files in its folder. One that isn't there is flat ground, and so is a tile that can't
    /// be read, which the log tells.
    pub fn heights(&self, folder: &AssetPath, live: &Live) -> Answer<Arc<Heights>> {
        live.uses(folder.as_str());
        let mut heights = Heights::default();
        let mut take = |tile, name: &str, bytes: io::Result<Vec<u8>>| {
            let read = bytes.map_err(|why| why.to_string()).and_then(|bytes| read_tile(&bytes).map_err(|why| why.to_string()));
            match read {
                Ok(read) => heights.put_tile(tile, read),
                Err(why) => {
                    let line = format!("{}/{name} is left flat: {why}", folder.as_str());
                    if locked(&self.told).insert(line.clone()) {
                        crate::core::log_warning!("{line}.");
                    }
                }
            }
        };
        for tile in self.packed.tiles(folder) {
            let name = shipped_tile(folder, tile);
            take(tile, &name, shipped::read(&self.root.join(CACHE_DIRECTORY).join(&name)));
        }
        let files = std::fs::read_dir(self.root.join(folder.as_str())).into_iter().flatten().flatten();
        for file in files {
            live.check()?;
            let name = file.file_name();
            if let Some((tile, name)) = name.to_str().and_then(|name| Some((tile_of_name(name)?, name))) {
                take(tile, name, std::fs::read(file.path()));
            }
        }
        Ok(Arc::new(heights))
    }

    /// A table of colours, or a mask with the dirt on a lens.
    pub fn look(&self, path: &AssetPath, kind: LookKind, live: &Live) -> Answer<LookFile> {
        // Record what was on disk before reading. If a writer intervenes, the editor waits for another read.
        let on_disk = (kind == LookKind::Growth).then(|| self.root.join(path.as_str()).metadata().ok()).flatten()
            .map(|file| (file.modified().ok(), file.len()));
        let (name, bytes, source) = self.as_it_is(path, shipped_look(path), live)?;
        let mut look = LookFile::read(&bytes, kind).map_err(|why| cache::file_failure(Path::new(&name), why))?;
        if source && let LookFile::Growth { stamp, .. } = &mut look {
            *stamp = on_disk;
        }
        Ok(look)
    }

    /// The name and bytes of an asset, and whether they came from its source. A finished game has it as `shipped`.
    fn as_it_is(&self, path: &AssetPath, shipped: String, live: &Live) -> Result<(String, Vec<u8>, bool), CookFailure> {
        match self.main_file(path, live) {
            Ok((_, name, bytes)) => Ok((name, bytes, true)),
            Err(why) => {
                let bytes = shipped::read(&self.root.join(CACHE_DIRECTORY).join(shipped));
                Ok((path.as_str().to_owned(), bytes.map_err(|_| why)?, false))
            }
        }
    }

    fn cook_picture(
        self: &Arc<Self>,
        source: &TextureSource,
        kind: TextureKind,
        live: &Arc<Live>,
    ) -> Result<TextureFile, CookFailure> {
        let from = source.clone();
        let mender = self.mender(move |kitchen, live| {
            if let Err(why) = kitchen.cook_picture(&from, kind, live) {
                crate::core::log_warning!("Rebuild failed: {why}");
            }
        });
        // To take a large picture apart only to see that it is in the cache would take longer than all else.
        let now: Option<Vec<_>> = source.files().iter().map(|path| self.content_of(path, live)).collect();
        let recorded = now.and_then(|contents| self.recorded_picture(&self.picture_record(source, kind, &contents)));
        if let Some(texture) = recorded {
            count(&self.counts.hits);
            return Ok(self.texture_file(texture, &mender));
        }
        live.check()?;
        let contents = RefCell::new(HashMap::new());
        let read = |path: &AssetPath| -> Result<ImportedImage, CookFailure> {
            let (_, name, bytes) = self.main_file(path, live)?;
            contents.borrow_mut().insert(path.clone(), digest(&bytes));
            let image = spent::on(Work::Sources, || import::read_image(&name, &bytes)).map_err(import_failure)?;
            let (width, height) = (image.width, image.height);
            if matches!(source, TextureSource::Variants(_)) && (width % 2 != 0 || height % 2 != 0) {
                let message = format!("{width} x {height} pixels can't be divided into 2 x 2 variants. Use an even width and height, or `variants: 1`");
                return Err(import_failure(ImportError::Damaged { name, message }));
            }
            Ok(image)
        };
        let image = match source.whole() {
            TextureSource::File(path) => read(path)?,
            TextureSource::Slopes(path) => texture::slopes(read(path)?),
            TextureSource::Orm { occlusion, roughness, metallic, .. } => {
                let maps = [occlusion, roughness, metallic];
                let mut read = maps.map(|map| (!map.is_empty()).then(|| read(map)));
                let maps = [read[0].take().transpose()?, read[1].take().transpose()?, read[2].take().transpose()?];
                let packed = import::pack_orm(&source.title(), maps).map_err(import_failure)?;
                packed.unwrap_or_else(|| ImportedImage {
                    name: source.title(),
                    width: 1,
                    height: 1,
                    pixels: vec![255; 4],
                })
            }
            TextureSource::Heights { orm, height, .. } => {
                let of = |path: &AssetPath| (!path.is_empty()).then(|| read(path)).transpose();
                texture::with_heights(source.title(), of(orm)?, of(height)?)?
            }
            TextureSource::Wear { recipe, part } => {
                let masks = recipe.masks().map(|mask| (!mask.is_empty()).then(|| read(mask)).transpose());
                super::wear::bake(source.title(), recipe, *part, &masks.collect::<Result<Vec<_>, _>>()?)
            }
            TextureSource::Variants(_) => unreachable!("`whole` takes it off"),
        };
        let normals = match source.whole() {
            TextureSource::Heights { normal, .. } | TextureSource::Orm { normal, .. } if !normal.is_empty() => Some(read(normal)?),
            _ => None,
        };
        live.report(0.3);
        let made = self.cook_texture(&image, kind, normals.as_ref().zip(source.lost()), live)?;
        // What was read, which may be something else by now than it was when the cache was asked.
        let contents: Vec<_> = source.files().iter().map(|path| contents.borrow().get(*path).copied()).collect();
        let record = self.picture_record(source, kind, &contents);
        if let Ok(json) = serde_json::to_vec(&made).map(sealed) {
            // The texture is good without it, only the next start has to read the picture again.
            _ = self.save(&record, live, |out| out.write_all(&json).map_err(|e| file_failure(&record, e)));
        }
        Ok(self.texture_file(made, &mender))
    }

    /// What a picture holds now: nothing if there is no picture, and `None` if it can't be read.
    fn content_of(&self, path: &AssetPath, live: &Live) -> Option<Option<CookId>> {
        if path.is_empty() {
            return Some(None);
        }
        let reader = self.reader(path, live).ok()?;
        let name = reader.folder_path(path.as_str().rsplit('/').next().unwrap_or_default());
        reader.content(&name).map(Some)
    }

    /// Where the record of a picture is, by what its files hold.
    fn picture_record(&self, source: &TextureSource, kind: TextureKind, contents: &[Option<CookId>]) -> PathBuf {
        let what = match source.whole() {
            TextureSource::File(_) => 0,
            TextureSource::Orm { .. } => 1,
            TextureSource::Heights { .. } => 2,
            TextureSource::Slopes(_) => 3,
            TextureSource::Wear { .. } => 4,
            TextureSource::Variants(_) => unreachable!("`whole` takes it off"),
        };
        let key = Key::new(PICTURE).number(what).number(kind as u32);
        // One that was cooked whole says nothing about whether it can be cut.
        let key = if matches!(source, TextureSource::Variants(_)) { key.part(b"2 x 2") } else { key };
        let key = if kind == TextureKind::Holes { key.part(texture::COVERAGE) } else { key };
        let key = match source {
            TextureSource::Wear { recipe, part } => {
                recipe.words().fold(key.number(super::wear::VERSION).number(*part as u32), Key::number)
            }
            _ => key,
        };
        let key = source.files().into_iter().zip(contents).fold(key, |key, (path, content)| {
            key.part(path.as_str().as_bytes()).part(content.as_ref().map_or(&[], |content| &content.0[..]))
        });
        self.cache_file(&format!("{}.json", key.finish()))
    }

    fn recorded_picture(&self, file: &Path) -> Option<RecordedTexture> {
        if !self.has(file) {
            return None;
        }
        let texture = serde_json::from_slice(&opened(shipped::read(file).ok()?)?).ok()?;
        self.is_whole(&texture).then_some(texture)
    }

    /// Whether a texture is still in the cache.
    fn is_whole(&self, texture: &RecordedTexture) -> bool {
        let file = self.texture_path(texture.id);
        self.has(&file) && texture::is_whole(&file, texture.size)
    }

    /// Opens a file that came from somewhere else. It is not copied into the cache.
    fn cooked_file(&self, path: &AssetPath, live: &Live) -> Result<CookedMesh, CookFailure> {
        let reader = self.reader(path, live)?;
        let name = reader.folder_path(path.as_str().rsplit('/').next().unwrap_or_default());
        live.uses(&name);
        let failure = |source: io::Error| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) };
        let file = reader.files.resolve(&name).map_err(failure)?;
        let mesh = open_mesh(&file)
            .map_err(|source| CookFailure::HMesh { path: path.as_str().into(), source: Arc::new(source) })?;
        // The hashes of the pages stand for the pages.
        let id = Key::new("file")
            .part(bytemuck::bytes_of(mesh.header()))
            .part(bytemuck::cast_slice(mesh.pages()))
            .part(bytemuck::cast_slice(mesh.clusters()))
            .part(bytemuck::cast_slice(mesh.bvh()))
            .part(bytemuck::cast_slice(&mesh.collision().positions))
            .part(bytemuck::cast_slice(&mesh.collision().indices))
            .part(bytemuck::cast_slice(&mesh.sdf().distances));
        let id = mesh.slots().iter().fold(id, |id, slot| id.part(slot.name.as_bytes())).finish();
        let slots = mesh.slots().len();
        Ok(self.serve(id, file, mesh, vec![None; slots], vec![], vec![], &Mender::default()))
    }

    fn reader<'a>(&'a self, path: &AssetPath, live: &'a Live) -> Result<Reader<'a>, CookFailure> {
        let files = FolderFiles::in_project(&self.root, path.as_str())
            .map_err(|source| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) })?;
        Ok(Reader { files, live, digests: &self.digests, read: RefCell::default() })
    }

    /// The file a request names: a reader for what lies around it, its clean path and its bytes.
    fn main_file<'a>(&'a self, path: &AssetPath, live: &'a Live) -> Result<(Reader<'a>, String, Vec<u8>), CookFailure> {
        let reader = self.reader(path, live)?;
        let name = reader.folder_path(path.as_str().rsplit('/').next().unwrap_or_default());
        let bytes = reader
            .read(&name)
            .map_err(|source| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) })?;
        reader.read.borrow_mut().clear();
        Ok((reader, name, bytes))
    }

    /// A model, or with `cut` the pieces that it breaks into.
    fn model(
        self: &Arc<Self>,
        path: &AssetPath,
        cut: Option<&PiecesOf>,
        options: &CookOptions,
        live: &Arc<Live>,
        jobs: &Lanes,
        mender: &Mender,
    ) -> Result<CookedMesh, CookFailure> {
        let (file, part) = path.split();
        let file = AssetPath::new(file);
        let reader = self.reader(&file, live)?;
        let name = reader.folder_path(file.as_str().rsplit('/').next().unwrap_or_default());
        // The clips that it takes from other files. A part doesn't move.
        let list = part.is_none().then(|| clips::list_of(&name)).filter(|list| reader.content(list).is_some());
        // What somebody changed about its rig.
        let rig = part.is_none().then(|| rig3d::file_of(&name)).filter(|file| reader.content(file).is_some());
        let plant_sky = options.plant_sky;
        let record_file_of = |content: CookId, shapes: bool| {
            let key = Key::new(RECORD).cooker(options).number(brick_version(options)).part(name.as_bytes()).part(&content.0);
            let key = if plant_sky { key.part(b"plant sky 1") } else { key };
            let key = if list.is_some() { key.number(clips::CARRIED) } else { key };
            let key = if rig.is_some() { key.part(b"rig").number(rig3d::RIGGED) } else { key };
            let key = if shapes { key.part(b"shape keys 1") } else { key };
            let key = part.iter().fold(key, |key, part| key.part(part.as_bytes()));
            let key = cut.into_iter().fold(key, of_pieces).finish();
            self.cache_file(&format!("{key}.json"))
        };
        // Models with shape keys have records of their own. All others keep those that they had before there were any, or the first start
        // of a new version would cook every model of a project anew.
        let recorded = reader.content(&name).and_then(|content| {
            let plain = self.recorded(&record_file_of(content, false), &reader).filter(|(record, _)| !record.lacks_shapes());
            plain.or_else(|| self.recorded(&record_file_of(content, true), &reader))
        });
        // A list or a rig that was written after the model was cooked.
        let recorded = recorded.filter(|(record, _)| {
            [&list, &rig].into_iter().flatten().all(|wanted| record.files.iter().any(|(file, _)| file == wanted))
        });
        // Only what has bones is made anew for soft parts.
        let recorded = recorded.filter(|(record, mesh)| {
            // The same goes for the boxes of its clusters that follow the bones.
            mesh.rig().is_none_or(|rig| rig.bones.is_empty() || (record.softened == SOFTENED || cut.is_some()) && !rig.rooms.is_empty())
        });
        if let Some((record, mesh)) = recorded {
            count(&self.counts.hits);
            return Ok(self.serve_record(record, mesh, mender));
        }
        live.check()?;
        let read = self.read_model(path, &name, [&list, &rig], live, jobs)?;
        let ReadModel { content, mut files, mesh, mut materials, textures, mut warnings, rig_file, events } = read;
        let mut mesh = match cut {
            None => {
                let mut mesh = mesh;
                soften(&mut mesh, &rig_file);
                mesh
            }
            Some(cut) => {
                let pieces = self.pieces_of(&mesh, cut, &reader, live, jobs)?;
                if !cut.baked.is_empty() {
                    let baked = cut.baked.as_str();
                    files.push((baked.into(), reader.content(baked)));
                }
                // Slots that were equal are one now, and that of the cracks has no material of its own.
                let of = |slot| materials.get(mesh.slots.iter().position(|old| old == slot)?)?.clone();
                materials = pieces.slots.iter().map(of).collect();
                pieces
            }
        };
        // The file may be another one by now.
        let record_file = record_file_of(content, !mesh.morphs.is_empty());
        live.report(TEXTURES);

        let source = name.rsplit('/').next().unwrap_or_default();
        let seen_through = SeenThrough::of(&materials, &textures);
        if plant_sky && (has_bricks(&mesh, options, &seen_through)
            || (mesh.colors.is_some() && mesh.rig.is_none() && !seen_through.glass))
        {
            crate::scene3d::streaming::visibility::bake(&mut mesh);
        }
        let (id, cooked) = self.geometry(mesh, source, options, &seen_through, live, jobs)?;
        // How large its bones are is only known now, and one without a size has no collider.
        if let (Some(file), Some(rig)) = (&rig, cooked.rig()) {
            warnings.extend(rig_file.check(rig, &Anatomy::with(rig, &rig_file)).into_iter().map(|said| format!("{file}: {said}")));
        }
        let rig = (!rig_file.is_empty()).then(|| rig_file.write().ok()).flatten();
        let record = Record { files, mesh: id, materials, textures, warnings, rig, events, softened: SOFTENED };
        let json = sealed(serde_json::to_vec(&record).map_err(|e| file_failure(&record_file, e))?);
        self.save(&record_file, live, |out| out.write_all(&json).map_err(|e| file_failure(&record_file, e)))?;
        Ok(self.serve_record(record, cooked, mender))
    }

    /// A model as it is before it is cooked. `name` is its clean path, and `beside` are the list of its clips and the file with its
    /// rig, if they are there.
    fn read_model(
        self: &Arc<Self>,
        path: &AssetPath,
        name: &str,
        [list, rig]: [&Option<String>; 2],
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<ReadModel, CookFailure> {
        let (file, part) = path.split();
        let file = AssetPath::new(file);
        let refuse = |message| import_failure(ImportError::Damaged { name: name.into(), message });
        let (content, files, mut model, mesh, slots, textures);
        let mut rig_file = RigFile::default();
        let mut events = vec![];
        if let Some(part) = part {
            let (opened, cooked) = self.open_part(&file, name, part, live, jobs)?;
            count(&self.counts.imported);
            content = opened.content;
            let packed: Vec<_> = cooked.iter().map(|(number, material)| (*number, &material.packed)).collect();
            model = spent::on(Work::Sources, || opened.model.part(part, &packed)).map_err(import_failure)?;
            live.check()?;
            (mesh, slots) = flatten(&model).map_err(refuse)?;
            let mut all: Vec<RecordedTexture> = vec![];
            for (number, material) in cooked.iter().filter(|(number, _)| slots.contains(&Some(*number))) {
                for map in maps(&mut model.materials[*number]).into_iter().filter_map(|(map, _)| map.as_mut()) {
                    let texture = &material.textures[*map];
                    *map = all.iter().position(|known| known.id == texture.id).unwrap_or_else(|| {
                        all.push(texture.clone());
                        all.len() - 1
                    });
                }
            }
            textures = all;
            let mut read = opened.files.clone();
            for file in cooked.iter().flat_map(|(_, material)| &material.files) {
                if !read.contains(file) {
                    read.push(file.clone());
                }
            }
            files = read;
        } else {
            let (reader, _, bytes) = self.main_file(&file, live)?;
            content = digest(&bytes);
            count(&self.counts.imported);
            model = spent::on(Work::Sources, || import::import(name, &bytes, &reader)).map_err(import_failure)?;
            drop(bytes);
            if let Some(file) = rig {
                match rig3d::read_beside(file, &reader) {
                    Ok(read) => rig_file = read,
                    Err(message) => model.warnings.push(format!("{file}: {message}. Using automatic settings for the model.")),
                }
            }
            let hung = horizon_motion::hang_together(&mut model, &rig_file.bones);
            model.warnings.extend(hung);
            model.warnings.extend(horizon_motion::known_by_place(&model, &rig_file.bones));
            if let Some(list) = list {
                events = clips::add_clips(&mut model, &rig_file, list, &reader);
            }
            live.check()?;
            live.report(IMPORTED);
            (mesh, slots) = flatten(&model).map_err(refuse)?;
            let used = model.materials.iter_mut().enumerate().filter(|(number, _)| slots.contains(&Some(*number)));
            let used = used.map(|(_, material)| material).collect();
            textures = self.material_textures(used, std::mem::take(&mut model.images), live, jobs)?;
            files = reader.read.take();
        }
        let mut materials: Vec<_> =
            slots.iter().map(|slot| slot.and_then(|slot| model.materials.get(slot).cloned())).collect();
        for (material, share) in materials.iter_mut().zip(shares(&mesh)) {
            if let Some(material) = material {
                material.share = share;
            }
        }
        let mut warnings = std::mem::take(&mut model.warnings);
        warnings.extend(unshaped(&model, &mesh));
        if mesh.rig.is_none() && !model.clips.is_empty() {
            warnings.push(format!("The model requires more than {MAX_BONES} bones. It isn't animated."));
        }
        // The parts are not needed any more, and the cook wants the memory.
        drop(model);
        Ok(ReadModel { content, files, mesh, materials, textures, warnings, rig_file, events })
    }

    /// The meshes below an entity of a prefab as one, or of all of the prefab without a part. For what stands together and is seen from
    /// far away, such as a group of trees.
    fn joined(
        self: &Arc<Self>,
        path: &AssetPath,
        options: &CookOptions,
        live: &Arc<Live>,
        jobs: &Lanes,
        mender: &Mender,
    ) -> Result<CookedMesh, CookFailure> {
        let refuse = |message| import_failure(ImportError::Damaged { name: path.as_str().into(), message });
        let (file, part) = path.split();
        live.uses(file);
        let parts = crate::scene3d::parts_of_prefab(&self.root, file, part).map_err(refuse)?;
        let mut models: Vec<&AssetPath> = vec![];
        for (model, _) in &parts {
            if is_cooked(model.file()) {
                return Err(refuse(format!("`{}` is cooked already and can't be merged", model.as_str())));
            }
            if !models.contains(&model) {
                models.push(model);
            }
        }
        // Where each part stands and what its file holds now. The files a model names are in the record.
        let mut key = Key::new(RECORD).cooker(options).number(brick_version(options)).part(b"joined").number(JOINED_VERSION);
        for (model, place) in &parts {
            key = key.part(model.as_str().as_bytes()).part(bytemuck::cast_slice(&place.to_cols_array()));
        }
        let mut files: Files = vec![];
        for model in &models {
            let reader = self.reader(&AssetPath::new(model.file()), live)?;
            let name = reader.folder_path(model.file().rsplit('/').next().unwrap_or_default());
            let content = reader.content(&name);
            key = content.iter().fold(key, |key, content| key.part(&content.0));
            files.push((name, content));
        }
        let plant_sky = options.plant_sky;
        let key = if plant_sky { key.part(b"plant sky 1") } else { key };
        let record_file = self.cache_file(&format!("{}.json", key.finish()));
        if let Some((record, mesh)) = self.recorded(&record_file, &self.reader(&AssetPath::new(file), live)?) {
            count(&self.counts.hits);
            return Ok(self.serve_record(record, mesh, mender));
        }
        let mut read = vec![];
        for (model, (name, content)) in models.iter().zip(files.clone()) {
            let one = self.read_model(model, &name, [&None, &None], live, jobs)?;
            if Some(one.content) != content {
                // Somebody writes it right now. The change starts this again.
                return Err(refuse(format!("`{name}` has changed while it was read")));
            }
            files.extend(one.files.iter().filter(|(file, _)| !files.iter().any(|(known, _)| known == file)).cloned().collect::<Vec<_>>());
            read.push(one);
        }
        let mut warnings: Vec<String> = vec![];
        read.iter_mut().for_each(|one| warnings.append(&mut one.warnings));
        let of = |wanted: &AssetPath| models.iter().position(|model| *model == wanted).expect("every model is in the list");
        let placed: Vec<_> = parts.iter().map(|(model, place)| (&read[of(model)], *place)).collect();
        let (mut mesh, mut materials, textures) = join(&placed).map_err(refuse)?;
        drop(placed);
        drop(read);
        for (material, share) in materials.iter_mut().zip(shares(&mesh)) {
            if let Some(material) = material {
                material.share = share;
            }
        }
        live.check()?;
        live.report(TEXTURES);
        let seen_through = SeenThrough::of(&materials, &textures);
        if plant_sky && has_bricks(&mesh, options, &seen_through) {
            crate::scene3d::streaming::visibility::bake(&mut mesh);
        }
        let source = path.as_str().rsplit('/').next().unwrap_or_default();
        let (id, cooked) = self.geometry(mesh, source, options, &seen_through, live, jobs)?;
        let record = Record { files, mesh: id, materials, textures, warnings, rig: None, events: vec![], softened: SOFTENED };
        let json = sealed(serde_json::to_vec(&record).map_err(|e| file_failure(&record_file, e))?);
        self.save(&record_file, live, |out| out.write_all(&json).map_err(|e| file_failure(&record_file, e)))?;
        Ok(self.serve_record(record, cooked, mender))
    }

    /// The record of a model, if all it stands on is still the same and in the cache.
    fn recorded(&self, file: &Path, reader: &Reader) -> Option<(Record, StreamedMesh)> {
        if !self.has(file) {
            return None;
        }
        let record: Record = serde_json::from_slice(&opened(shipped::read(file).ok()?)?).ok()?;
        if record.files.iter().any(|(path, content)| reader.content(path) != *content) {
            return None;
        }
        let mesh = self.mesh_file(record.mesh);
        if !record.textures.iter().all(|texture| self.is_whole(texture)) || !self.has(&mesh) {
            return None;
        }
        let mesh = open_mesh(&mesh).ok()?;
        Some((record, mesh))
    }

    /// The model that a part is in, and the materials of that part. All jobs that want parts of one file share them.
    fn open_part(
        self: &Arc<Self>,
        file: &AssetPath,
        name: &str,
        part: &str,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<(Arc<Opened>, Vec<(usize, Arc<CookedMaterial>)>), CookFailure> {
        let shelf = self.shelf(file.as_str());
        loop {
            live.check()?;
            let opened = self.open(&shelf, file, name, live, jobs)?;
            live.report(IMPORTED);
            let numbers = opened.model.materials_of(part).map_err(import_failure)?;
            let cook = |number| Ok((number, self.open_material(&opened, number, file, live, jobs)?));
            let materials = numbers.into_iter().map(cook).collect::<Result<Vec<_>, CookFailure>>()?;
            // This job depends on what others have read for it. A change from now on starts it again, and one that
            // came before is seen here.
            let files = opened.files.iter().chain(materials.iter().flat_map(|(_, material)| &material.files));
            files.for_each(|(file, _)| live.uses(file));
            if self.changes.load(Ordering::Acquire) == opened.changes {
                return Ok((opened, materials));
            }
        }
    }

    fn open(
        &self,
        shelf: &Shelf,
        file: &AssetPath,
        name: &str,
        live: &Live,
        jobs: &Lanes,
    ) -> Result<Arc<Opened>, CookFailure> {
        let mut open = jobs.lock(&shelf.open);
        let changes = self.changes.load(Ordering::Acquire);
        let content = self.reader(file, live)?.content(name);
        if let Some(open) = open.as_ref().filter(|open| open.changes == changes && Some(open.content) == content) {
            return Ok(open.clone());
        }
        *open = None;
        let (reader, _, bytes) = self.main_file(file, live)?;
        let model = spent::on(Work::Sources, || OpenModel::open(name, &bytes, &reader)).map_err(import_failure)?;
        let (content, files) = (digest(&bytes), reader.read.take());
        let opened = Arc::new(Opened { content, changes, model, files, materials: Mutex::default() });
        *open = Some(opened.clone());
        Ok(opened)
    }

    fn open_material(
        self: &Arc<Self>,
        opened: &Opened,
        number: usize,
        file: &AssetPath,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<Arc<CookedMaterial>, CookFailure> {
        let place = locked(&opened.materials).entry(number).or_default().clone();
        let mut place = jobs.lock(&place);
        if let Some(material) = &*place {
            return Ok(material.clone());
        }
        live.check()?;
        let reader = self.reader(file, live)?;
        let mut packed = spent::on(Work::Sources, || opened.model.material(number, &reader)).map_err(import_failure)?;
        let images = std::mem::take(&mut packed.images);
        // If this job is cancelled the next one that needs the material makes it.
        let textures = self.material_textures(vec![&mut packed.material], images, live, jobs)?;
        let material = Arc::new(CookedMaterial { packed, textures, files: reader.read.take() });
        *place = Some(material.clone());
        Ok(material)
    }

    /// Cooks the maps of some materials, and makes the materials' maps places in the list it returns.
    fn material_textures(
        self: &Arc<Self>,
        materials: Vec<&mut ImportedMaterial>,
        images: Vec<ImportedImage>,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<Vec<RecordedTexture>, CookFailure> {
        // The picture, what it is, and the normal map whose bumps go into its roughness.
        type Wanted = (Option<usize>, TextureKind, Option<usize>);
        let mut wanted: Vec<Wanted> = vec![];
        // One picture can be the colour of one material and the data of another, which are two textures.
        let mut places: HashMap<Wanted, usize> = HashMap::new();
        for material in materials {
            let normal = material.normal_map.filter(|image| *image < images.len());
            // Nobody sees on a dull surface what its bumps would add.
            let shines = material.roughness < DULL;
            for (map, kind) in maps(material) {
                let image = map.filter(|image| *image < images.len());
                let normal = normal.filter(|_| kind == TextureKind::Data);
                *map = (image.is_some() || normal.is_some() && shines).then(|| {
                    *places.entry((image, kind, normal)).or_insert_with(|| {
                        wanted.push((image, kind, normal));
                        wanted.len() - 1
                    })
                });
            }
        }
        // A room has a hundred of them and each takes seconds, so all lanes work on them.
        let count = wanted.len();
        let cooked: Arc<Vec<OnceLock<Result<RecordedTexture, CookFailure>>>> =
            Arc::new((0..count).map(|_| OnceLock::new()).collect());
        let (kitchen, images, live) = (self.clone(), Arc::new(images), live.clone());
        let (into, done) = (cooked.clone(), AtomicUsize::new(0));
        jobs.each(count, move |at| {
            let (image, kind, normal) = wanted[at];
            let normals = normal.map(|image| (&images[image], Lost::Alpha));
            let white = image.is_none().then(|| ImportedImage {
                name: normals.map_or_else(String::new, |(normals, _)| format!("{} (surface)", normals.name)),
                width: 1,
                height: 1,
                pixels: vec![255; 4],
            });
            let picture = white.as_ref().unwrap_or_else(|| &images[image.unwrap_or_default()]);
            _ = into[at].set(kitchen.cook_texture(picture, kind, normals, &live));
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            live.report(IMPORTED + (TEXTURES - IMPORTED) * done as f32 / count as f32);
        });
        cooked.iter().map(|texture| texture.get().cloned().unwrap_or(Err(CookFailure::Stopped))).collect()
    }

    fn cook_texture(
        &self,
        image: &ImportedImage,
        kind: TextureKind,
        normals: Option<(&ImportedImage, Lost)>,
        live: &Live,
    ) -> Result<RecordedTexture, CookFailure> {
        live.check()?;
        let mut id = Key::new("texture").number(kind as u32).number(image.width).number(image.height).part(&image.pixels);
        if kind == TextureKind::Holes {
            id = id.part(texture::COVERAGE);
        }
        let mut size = texture::size_for(image.width, image.height);
        if let Some((normals, lost)) = normals {
            id = id.part(b"lost 1").number(lost as u32).number(normals.width).number(normals.height).part(&normals.pixels);
            if (image.width, image.height) == (1, 1) {
                // It has nothing of its own to show, and one step less than the normal map is enough.
                size = size.max(texture::size_for(normals.width, normals.height) / 2);
            }
        }
        let id = id.finish();
        let file = self.texture_path(id);
        if self.has(&file) && texture::is_whole(&file, size) {
            count(&self.counts.hits);
        } else {
            let mips = spent::on(Work::Levels, || {
                let mut mips = texture::mips(image, size, kind, &|| live.check())?;
                if let Some((normals, lost)) = normals {
                    texture::keep_lost(&mut mips, size, normals, lost, &|| live.check())?;
                }
                Ok::<_, CookFailure>(mips)
            })?;
            spent::on(Work::WritePng, || {
                self.save(&file, live, |out| texture::write(size, &mips, out).map_err(|e| file_failure(&file, e)))
            })?;
            count(&self.counts.textures);
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if size > texture::SIZES[0] {
                let name = image.name.as_str().into();
                let texture = TextureFile { id, name, file, size, kind, mender: Mender::default() };
                spent::on(Work::Blocks, || super::blocks::begin(&texture, &mips))?;
            }
        }
        Ok(RecordedTexture { id, name: image.name.clone(), size, kind })
    }

    /// Takes the clusters of a triangle mesh from the cache, or makes them.
    fn geometry(
        &self,
        mesh: TriMesh,
        source: &str,
        options: &CookOptions,
        seen_through: &SeenThrough,
        live: &Live,
        jobs: &Lanes,
    ) -> Result<(CookId, StreamedMesh), CookFailure> {
        let id = geometry_id(&mesh, source, options, seen_through);
        if let Some(cooked) = self.cached_geometry(id) {
            return Ok((id, cooked));
        }
        live.check()?;
        let started = Instant::now();
        // The outlines have corners that no shape key knows.
        let outlined = if options.cut_leaves && mesh.morphs.is_empty() { self.cut_leaves(&mesh, &seen_through.holes)? } else { None };
        let mesh = Arc::new(outlined.unwrap_or(mesh));
        let leaves = started.elapsed();
        live.check()?;
        let mut cooked = nanite::cook(&mesh, options, jobs)?;
        let clusters = started.elapsed();
        live.check()?;
        if has_bricks(&mesh, options, seen_through) {
            let mut filled = Holes::default();
            for slot in &seen_through.empty {
                filled.cut(*slot, &[0; 4], [1; 2], 1.0, Vec2::ONE);
            }
            for HolesOf { slot, texture, cutout, uv_scale } in &seen_through.holes {
                // A small level has every hole that can be seen from where there are bricks.
                let leaf = self.texture_file(texture.clone(), &Mender::default()).load_from(HOLES_SIZE)?;
                filled.cut(*slot, &leaf.mips[0], [leaf.size; 2], *cutout, *uv_scale);
            }
            let covers = Arc::new(move |slot, uv| filled.covers(slot, uv));
            cooked = nanite::brick::far(&mesh, cooked, covers, options, jobs)?;
            live.check()?;
        }
        let bricks = started.elapsed();
        cooked.source = source.into();
        let file = self.mesh_file(id);
        self.save(&file, live, |mut out| cooked.write(&mut out).map_err(|e| file_failure(&file, e)))?;
        let all = started.elapsed();
        if all > SLOW {
            let [leaves, clusters, bricks, file] =
                [leaves, clusters - leaves, bricks - clusters, all - bricks].map(|t| t.as_secs_f32());
            crate::core::log_info!(
                "Cooked the mesh of {source} ({} triangles) in {:.1} s: leaves {leaves:.1} s, clusters {clusters:.1} s, bricks {bricks:.1} s, file {file:.1} s.",
                mesh.indices.len(),
                all.as_secs_f32(),
            );
        }
        count(&self.counts.meshes);
        drop(cooked);
        let failure = |source: HMeshError| CookFailure::HMesh { path: file.clone(), source: Arc::new(source) };
        Ok((id, open_mesh(&file).map_err(failure)?))
    }

    /// The mesh with its leaves cut out, if that is worth it.
    fn cut_leaves(&self, mesh: &TriMesh, holes: &[HolesOf]) -> Result<Option<TriMesh>, CookFailure> {
        let load = |hole: &HolesOf| self.texture_file(hole.texture.clone(), &Mender::default()).load_from(OUTLINE_SIZE);
        let leaves = holes.iter().map(load).collect::<Result<Vec<_>, _>>()?;
        let pictures: Vec<_> = holes
            .iter()
            .zip(&leaves)
            .map(|(hole, leaf)| Picture {
                slot: hole.slot,
                rgba: &leaf.mips[0],
                size: [leaf.size; 2],
                cutout: hole.cutout,
                uv_scale: hole.uv_scale,
            })
            .collect();
        Ok(nanite::outline::cut(mesh, &pictures))
    }

    /// Anything wrong with a cached file is a reason to make it again.
    fn cached_geometry(&self, id: CookId) -> Option<StreamedMesh> {
        let file = self.mesh_file(id);
        let cooked = self.has(&file).then(|| open_mesh(&file).ok()).flatten()?;
        count(&self.counts.hits);
        Some(cooked)
    }

    /// One step of a drag. The cache may have it, but doesn't get it.
    fn passing(
        &self,
        mesh: &TriMesh,
        options: &CookOptions,
        live: &Live,
        jobs: &Lanes,
        mender: &Mender,
    ) -> Result<CookedMesh, CookFailure> {
        let id = geometry_id(mesh, "", options, &SeenThrough::default());
        if let Some(cooked) = self.cached_geometry(id) {
            let slots = cooked.slots().len();
            return Ok(self.serve(id, self.mesh_file(id), cooked, vec![None; slots], vec![], vec![], mender));
        }
        live.check()?;
        let cooked = nanite::cook(mesh, options, jobs)?;
        live.check()?;
        count(&self.counts.meshes);
        Ok(CookedMesh {
            id,
            file: PathBuf::new(),
            collision: Arc::new(cooked.collision.clone()),
            sdf: Arc::new(cooked.sdf.clone()),
            slots: cooked.slots.iter().map(|slot| slot.name.clone()).collect(),
            texture_metres: cooked.slots.iter().map(|slot| slot.texture_metres).collect(),
            outlined: cooked.slots.iter().map(|slot| slot.raster == RasterClass::Outlined).collect(),
            materials: vec![None; cooked.slots.len()].into(),
            mesh: Arc::new(cooked),
            textures: [].into(),
            warnings: [].into(),
            rig_file: None,
            events: [].into(),
            fragments: None,
        })
    }

    fn mesh_file(&self, id: CookId) -> PathBuf {
        self.cache_file(&format!("{id}.hmesh"))
    }

    fn texture_path(&self, id: CookId) -> PathBuf {
        self.cache_file(&format!("{id}.png"))
    }

    fn texture_file(&self, texture: RecordedTexture, mender: &Mender) -> TextureFile {
        let RecordedTexture { id, name, size, kind } = texture;
        TextureFile { id, name: name.into(), file: self.texture_path(id), size, kind, mender: mender.clone() }
    }

    fn serve_record(&self, record: Record, mesh: StreamedMesh, mender: &Mender) -> CookedMesh {
        let textures = record.textures.into_iter().map(|texture| self.texture_file(texture, mender)).collect();
        let rig_file = record.rig.and_then(|text| RigFile::read(&text).ok()).map(Arc::new);
        let served = self.serve(record.mesh, self.mesh_file(record.mesh), mesh, record.materials, textures, record.warnings, mender);
        CookedMesh { rig_file, events: record.events.into(), ..served }
    }

    #[expect(clippy::too_many_arguments, reason = "they are the fields of what it returns")]
    fn serve(
        &self,
        id: CookId,
        file: PathBuf,
        mesh: StreamedMesh,
        materials: Vec<Option<ImportedMaterial>>,
        textures: Vec<TextureFile>,
        warnings: Vec<String>,
        mender: &Mender,
    ) -> CookedMesh {
        let (at, mender) = (file.clone(), mender.clone());
        let mesh = mesh.with_mender(move || {
            shipped::open(&mender.mend(&at)?).ok()
        });
        CookedMesh::new(id, file, mesh, materials, textures, warnings)
    }
}

impl Reader<'_> {
    /// The clean path of a file next to the one the request names.
    fn folder_path(&self, name: &str) -> String {
        match self.folder() {
            "" => name.into(),
            folder => format!("{folder}/{name}"),
        }
    }
}

/// Puts models into one mesh, each as often and where `parts` says. Equal materials share a slot. Bones stay behind, so everything
/// is in its rest pose.
#[expect(clippy::type_complexity, reason = "the three go into one record")]
fn join(parts: &[(&ReadModel, Affine3)]) -> Result<(TriMesh, Vec<Option<ImportedMaterial>>, Vec<RecordedTexture>), String> {
    let total = |count: fn(&TriMesh) -> usize| parts.iter().map(|(model, _)| count(&model.mesh)).sum::<usize>();
    let (vertices, triangles) = (total(|mesh| mesh.positions.len()), total(|mesh| mesh.indices.len()));
    if triangles.max(vertices / 3) > MOST_TRIANGLES {
        return Err(format!("the meshes have {triangles} triangles in total. The maximum is {MOST_TRIANGLES}"));
    }
    let colored = parts.iter().any(|(model, _)| model.mesh.colors.is_some());
    let mut all = TriMesh {
        positions: Vec::with_capacity(vertices),
        normals: Vec::with_capacity(vertices),
        uvs: Vec::with_capacity(vertices),
        colors: colored.then(|| Vec::with_capacity(vertices)),
        indices: Vec::with_capacity(triangles),
        triangle_slots: Vec::with_capacity(triangles),
        ..TriMesh::default()
    };
    let (mut materials, mut textures): (Vec<Option<ImportedMaterial>>, Vec<RecordedTexture>) = (vec![], vec![]);
    for (model, place) in parts {
        let mesh = &model.mesh;
        let turn = place.matrix3.inverse().transpose();
        if !place.is_finite() || !turn.is_finite() {
            return Err("a mesh has no size or no finite position".into());
        }
        let mut slots = vec![];
        for (at, slot) in mesh.slots.iter().enumerate() {
            let mut material = model.materials.get(at).cloned().flatten();
            if let Some(material) = &mut material {
                // Its share of the model says nothing about that of the whole.
                material.share = 0.0;
                for map in maps(material).into_iter().filter_map(|(map, _)| map.as_mut()) {
                    let texture = &model.textures[*map];
                    *map = textures.iter().position(|known| known.id == texture.id && known.kind == texture.kind).unwrap_or_else(|| {
                        textures.push(texture.clone());
                        textures.len() - 1
                    });
                }
            }
            let same = |(known, other): (&MaterialSlot, &Option<ImportedMaterial>)| known == slot && *other == material;
            let place = all.slots.iter().zip(&materials).position(same).unwrap_or_else(|| {
                all.slots.push(slot.clone());
                materials.push(material);
                all.slots.len() - 1
            });
            slots.push(u8::try_from(place).map_err(|_| "the meshes have more than 256 materials".to_owned())?);
        }
        let first = all.positions.len() as u32;
        all.positions.extend(mesh.positions.iter().map(|at| place.transform_point3(*at)));
        all.normals.extend(mesh.normals.iter().map(|normal| (turn * *normal).normalize_or_zero()));
        all.uvs.extend(&mesh.uvs);
        if let Some(colors) = &mut all.colors {
            match &mesh.colors {
                Some(own) => colors.extend(own),
                None => colors.resize(all.positions.len(), [255; 4]),
            }
        }
        // A mirrored one would show its back.
        let mirrored = place.matrix3.determinant() < 0.0;
        all.indices.extend(mesh.indices.iter().map(|&[a, b, c]| {
            let [b, c] = if mirrored { [c, b] } else { [b, c] };
            [a + first, b + first, c + first]
        }));
        all.triangle_slots.extend(mesh.triangle_slots.iter().map(|slot| slots[usize::from(*slot)]));
    }
    Ok((all, materials, textures))
}

/// Which part of the surface of a mesh each of its slots has. The triangles say little, as a trunk can have many and its crown a few
/// large cards.
fn shares(mesh: &TriMesh) -> Vec<f32> {
    let mut areas = vec![0.0_f64; mesh.slots.len()];
    for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
        let [a, b, c] = corners.map(|corner| mesh.positions[corner as usize].as_dvec3());
        areas[usize::from(*slot)] += (b - a).cross(c - a).length();
    }
    let all = areas.iter().sum::<f64>().max(f64::MIN_POSITIVE);
    areas.iter().map(|area| (area / all) as f32).collect()
}

/// The cache that all projects of the user share, so that a copy of a project, another program or a test finds what
/// was cooked already. The names of the files say what they were made from and how, so they can't be mixed up.
/// [`SHARED_CACHE`] gives another folder, or none if it is empty. The unit tests count what is cooked and have none.
pub(super) fn shared_cache() -> Option<(PathBuf, &'static str)> {
    if cfg!(test) {
        return None;
    }
    match std::env::var_os(SHARED_CACHE) {
        Some(folder) if folder.is_empty() => None,
        Some(folder) => {
            let folder = PathBuf::from(folder);
            std::fs::create_dir_all(&folder).ok()?;
            Some((folder, ""))
        }
        None => Some((PlatformPaths::cache("Horizon").ok()?, "nanite")),
    }
}

/// A mesh that takes longer says in the log what it spent the time on.
const SLOW: Duration = Duration::from_secs(2);

/// Pixels along a side of the level of a texture that says where its holes are.
const HOLES_SIZE: u32 = 512;
/// The same for the level whose outlines leaves are cut out along.
const OUTLINE_SIZE: u32 = 1024;

/// A slot whose texture has holes.
struct HolesOf {
    slot: u8,
    texture: RecordedTexture,
    /// Below this alpha there is a hole.
    cutout: f32,
    uv_scale: Vec2,
}

/// Where what is behind a mesh shows through it, by its materials.
#[derive(Default)]
struct SeenThrough {
    holes: Vec<HolesOf>,
    /// Slots that nothing is seen of. Their colour alone is more transparent than their cutout allows, and no picture is needed
    /// for that.
    empty: Vec<u8>,
    /// Whether any of it is glass.
    glass: bool,
}

impl SeenThrough {
    fn of(materials: &[Option<ImportedMaterial>], textures: &[RecordedTexture]) -> Self {
        let mut all = Self::default();
        for (slot, material) in (0..=u8::MAX).zip(materials) {
            let Some(material) = material else { continue };
            all.glass |= material.opacity < 1.0 && !material.unlit;
            if material.alpha_cutout <= 0.0 {
                continue;
            }
            if material.base_color.w < material.alpha_cutout {
                all.empty.push(slot);
            } else if let Some(texture) = material.base_color_map.and_then(|map| textures.get(map)) {
                // The colour of the material makes the whole leaf more transparent.
                let cutout = material.alpha_cutout / material.base_color.w;
                all.holes.push(HolesOf { slot, texture: texture.clone(), cutout, uv_scale: material.uv_scale });
            }
        }
        all
    }
}

fn of_pieces(key: Key, pieces: &PiecesOf) -> Key {
    let key = key.number(PIECES_VERSION).part(format!("{:?}", pieces.cutting).as_bytes());
    if pieces.baked.is_empty() { key } else { key.part(pieces.baked.as_str().as_bytes()) }
}

/// Whether bricks stand for the mesh from far away. Triangles can't be made fewer where every leaf is one of its own.
/// Never for one with glass: bricks go to the compute rasteriser, and what is glass in them would be black.
fn has_bricks(mesh: &TriMesh, options: &CookOptions, seen_through: &SeenThrough) -> bool {
    let leaves = options.plant.is_some() || mesh.slots.iter().any(|slot| slot.raster != RasterClass::Opaque);
    leaves && mesh.rig.is_none() && !seen_through.glass
}

/// All that is cooked of the shape keys of a mesh. Without any it keeps the name it had.
fn shapes_in(key: Key, mesh: &TriMesh) -> Key {
    let key = mesh.morphs.iter().fold(key, |key, target| {
        let words: Vec<u32> = target.vertices.iter().flat_map(|(vertex, delta)| {
            let [[a, b, c], [d, e, f], [g, h, i]] = [delta.position, delta.normal, delta.tangent].map(|by| by.to_array().map(f32::to_bits));
            [*vertex, a, b, c, d, e, f, g, h, i]
        }).collect();
        key.part(b"shape key 1").part(target.name.as_bytes()).number(target.weight.to_bits()).part(bytemuck::cast_slice(&words))
    });
    let bindings = mesh.rig.iter().flat_map(|rig| &rig.morphs);
    bindings.fold(key, |key, binding| {
        key.number(binding.node).part(binding.source.as_bytes()).part(binding.name.as_bytes()).number(binding.weight.to_bits())
    })
}

/// What a mesh is called when it is cooked with these options.
fn geometry_id(mesh: &TriMesh, source: &str, options: &CookOptions, seen_through: &SeenThrough) -> CookId {
    let key = Key::new("mesh")
        .cooker(options)
        .part(source.as_bytes())
        .part(bytemuck::cast_slice(&mesh.positions))
        .part(bytemuck::cast_slice(&mesh.normals))
        .part(bytemuck::cast_slice(&mesh.uvs))
        .part(bytemuck::cast_slice(mesh.colors.as_deref().unwrap_or_default()))
        .number(mesh.colors.is_some().into())
        .part(bytemuck::cast_slice(&mesh.indices))
        .part(&mesh.triangle_slots);
    let key = match &mesh.rig {
        // Meshes without bones keep the names they had.
        None => key,
        Some(rig) => {
            let influences: Vec<u8> = mesh.influences.iter().flat_map(|i| [i.bones, i.weights].concat()).collect();
            let key = key.part(&influences).part(&serde_json::to_vec(rig.as_ref()).unwrap_or_default()).number(ROOMS_VERSION);
            let key = if rig.beside.is_empty() { key } else { key.part(&rig.beside) };
            let key = if rig.soft.regions.is_empty() { key } else { key.part(&serde_json::to_vec(&rig.soft).unwrap_or_default()) };
            if rig.zones.is_empty() { key } else { key.part(&serde_json::to_vec(&rig.zones).unwrap_or_default()) }
        }
    };
    let key = shapes_in(key, mesh);
    let key = if has_bricks(mesh, options, seen_through) {
        let SeenThrough { holes, empty, glass: _ } = seen_through;
        let key = holes.iter().fold(key.number(brick_version(options)), |key, HolesOf { slot, texture, cutout, uv_scale }| {
            let numbers = [*cutout, uv_scale.x, uv_scale.y].map(f32::to_bits);
            numbers.into_iter().fold(key.number((*slot).into()).part(&texture.id.0), Key::number)
        });
        // Most meshes have none, and keep the names they had.
        if empty.is_empty() { key } else { key.part(empty) }
    } else {
        key
    };
    let key = if options.cut_leaves { key.number(OUTLINE_VERSION).number(OUTLINE_SIZE) } else { key };
    let slots = mesh.slots.iter();
    slots.fold(key, |key, slot| key.part(slot.name.as_bytes()).number(slot.raster as u32)).finish()
}

/// From this roughness on a material without a picture of it gets none for its bumps.
const DULL: f32 = 0.9;

fn maps(material: &mut ImportedMaterial) -> [(&mut Option<usize>, TextureKind); 4] {
    [
        (&mut material.base_color_map, if material.alpha_cutout > 0.0 { TextureKind::Holes } else { TextureKind::Color }),
        (&mut material.normal_map, TextureKind::Normal),
        (&mut material.orm_map, TextureKind::Data),
        (&mut material.emissive_map, TextureKind::Color),
    ]
}

pub(super) fn is_cooked(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("hmesh"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render3d::nanite::mesh3d::MaterialSlot;

    /// The bottles on the tables of the Bistro have a label whose colour is fully transparent and that has no picture. From far away
    /// they were black bricks.
    #[test]
    fn a_bottle_never_becomes_bricks_and_a_label_that_nobody_sees_is_empty() {
        let label = ImportedMaterial { base_color: glam::Vec4::ZERO, alpha_cutout: 0.5, ..Default::default() };
        let glass = ImportedMaterial { opacity: 0.05, ..Default::default() };
        let paper = ImportedMaterial { alpha_cutout: 0.5, ..Default::default() };
        let of = |materials: &[&ImportedMaterial]| {
            let materials: Vec<_> = materials.iter().map(|material| Some((*material).clone())).collect();
            SeenThrough::of(&materials, &[])
        };
        let slot = |raster| MaterialSlot { name: "Slot".into(), raster };
        let mesh = TriMesh { slots: vec![slot(RasterClass::Opaque), slot(RasterClass::Masked)], ..Default::default() };
        let bricks = |materials: &[&ImportedMaterial]| has_bricks(&mesh, &CookOptions::default(), &of(materials));
        assert!(!bricks(&[&glass, &label]));
        assert!(bricks(&[&paper, &label]));
        assert!(bricks(&[&ImportedMaterial { unlit: true, ..glass.clone() }, &label]), "what glows is no glass");
        assert_eq!(of(&[&paper, &label]).empty, [1]);
        assert!(of(&[&paper, &label]).holes.is_empty());
    }

    #[test]
    fn a_crown_of_few_large_cards_counts_for_more_than_a_trunk_of_many_triangles() {
        let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("Bark"), MaterialSlot::opaque("Leaves")], ..Default::default() };
        let mut add = |slot: u8, size: f32| {
            let first = mesh.positions.len() as u32;
            mesh.positions.extend([glam::Vec3::ZERO, glam::Vec3::X * size, glam::Vec3::Y * size]);
            mesh.indices.push([first, first + 1, first + 2]);
            mesh.triangle_slots.push(slot);
        };
        (0..100).for_each(|_| add(0, 0.1));
        (0..3).for_each(|_| add(1, 1.0));
        let [bark, leaves] = shares(&mesh)[..] else { panic!("a share for each slot") };
        assert!((bark - 0.25).abs() < 1e-4 && (leaves - 0.75).abs() < 1e-4, "{bark} of bark and {leaves} of leaves");
        assert_eq!(shares(&TriMesh { slots: mesh.slots.clone(), ..Default::default() }), [0.0; 2], "nothing has no surface");
    }
}
