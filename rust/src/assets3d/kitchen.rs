//! What a job does: read the source, look into the cache, and cook what is not there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::cache::{Digests, Key, digest, file_failure, mark_used, remove_unused, save};
use super::flatten::flatten;
use super::service::{CookStats, Lanes, Live, locked};
use super::texture::{self, TextureFile, TextureKind, TextureSource};
use super::{AssetPath, CACHE_DIRECTORY, CookFailure, CookId, CookedMesh, Keep, MeshSource, SHARED_CACHE};
use crate::blockout3d::shape;
use crate::desktop::PlatformPaths;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::import::{
    self, FolderFiles, ImportError, ImportFiles, ImportedImage, ImportedMaterial, ImportedModel, ModelOutline,
};
use crate::render3d::nanite::page::StreamedMesh;
use crate::render3d::nanite::{self, CookOptions, HMeshError, MeshAsset};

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
    digests: Digests,
}

/// What a model gave the last time, so that a model that didn't change is not read again.
#[derive(Serialize, Deserialize)]
struct Record {
    /// Every other file the model names, and its content. Without content it was missing.
    files: Vec<(String, Option<CookId>)>,
    mesh: CookId,
    materials: Vec<Option<ImportedMaterial>>,
    textures: Vec<RecordedTexture>,
    warnings: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct RecordedTexture {
    id: CookId,
    name: String,
    size: u32,
    linear: bool,
}

/// Reads the files of the project for one job, and remembers which.
struct Reader<'a> {
    files: FolderFiles,
    live: &'a Live,
    digests: &'a Digests,
    read: RefCell<Vec<(String, Option<CookId>)>>,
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
        Self {
            caches: shared.iter().map(|(folder, place)| folder.join(place)).chain([own]).collect(),
            shared,
            root,
            counts: Counts::default(),
            cleaning: Mutex::new(()),
            digests: Digests::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A source file changed, and its time may not tell.
    pub fn changed(&self) {
        self.digests.forget();
    }

    /// Removes what nobody has used for a long time. Returns how many files that were.
    pub fn clean(&self) -> usize {
        let shared = self.shared.iter().map(|(folder, place)| remove_unused(folder, place, &self.cleaning));
        shared.sum::<usize>() + remove_unused(&self.root, CACHE_DIRECTORY, &self.cleaning)
    }

    /// Where a cooked file is, or where it has to go if no cache has it.
    fn cache_file(&self, name: &str) -> PathBuf {
        let mut places = self.caches.iter().map(|cache| cache.join(name));
        places.find(|file| file.exists()).unwrap_or_else(|| self.caches[0].join(name))
    }

    /// Whether a cached file is there. If so it is safe from [`clean`](Self::clean) from now on.
    fn has(&self, file: &Path) -> bool {
        let _cleaning = locked(&self.cleaning);
        mark_used(file)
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
        match source {
            MeshSource::Block(spec) => {
                shape::check(spec)?;
                self.block(&shape::canonical_spec(spec).mesh(), options, keep, live, jobs)
            }
            MeshSource::Cut(tree) => {
                let mesh = tree.mesh()?;
                live.check()?;
                self.block(&mesh, options, keep, live, jobs)
            }
            MeshSource::File(path) if is_cooked(path.file()) => self.cooked_file(path, live),
            MeshSource::File(path) => self.model(path, options, live, jobs),
        }
    }

    fn block(
        &self,
        mesh: &TriMesh,
        options: &CookOptions,
        keep: Keep,
        live: &Live,
        jobs: &Lanes,
    ) -> Result<CookedMesh, CookFailure> {
        if keep == Keep::Passing {
            return self.passing(mesh, options, live, jobs);
        }
        let (id, mesh) = self.geometry(mesh, "", options, live, jobs)?;
        let slots = mesh.slots().len();
        Ok(self.serve(id, self.mesh_file(id), mesh, vec![None; slots], vec![], vec![]))
    }

    pub fn outline(&self, path: &AssetPath) -> Result<ModelOutline, CookFailure> {
        let (_, name, bytes) = self.main_file(&AssetPath::new(path.file()), &Live::default())?;
        import::outline(&name, &bytes).map_err(import_failure)
    }

    pub fn texture(
        &self,
        source: &TextureSource,
        kind: TextureKind,
        live: &Arc<Live>,
    ) -> Result<TextureFile, CookFailure> {
        let read = |path: &AssetPath| -> Result<ImportedImage, CookFailure> {
            let (_, name, bytes) = self.main_file(path, live)?;
            import::read_image(&name, &bytes).map_err(import_failure)
        };
        let image = match source {
            TextureSource::File(path) => read(path)?,
            TextureSource::Orm { occlusion, roughness, metallic } => {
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
        };
        live.report(0.3);
        let made = self.cook_texture(&image, kind, live)?;
        Ok(self.texture_file(made))
    }

    /// Opens a file that came from somewhere else. It is not copied into the cache.
    fn cooked_file(&self, path: &AssetPath, live: &Live) -> Result<CookedMesh, CookFailure> {
        let reader = self.reader(path, live)?;
        let name = reader.folder_path(path.as_str().rsplit('/').next().unwrap_or_default());
        live.uses(&name);
        let failure = |source: io::Error| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) };
        let file = reader.files.resolve(&name).map_err(failure)?;
        let mesh = StreamedMesh::open(&file)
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
        Ok(self.serve(id, file, mesh, vec![None; slots], vec![], vec![]))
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

    fn model(
        self: &Arc<Self>,
        path: &AssetPath,
        options: &CookOptions,
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<CookedMesh, CookFailure> {
        let (file, part) = path.split();
        let file = AssetPath::new(file);
        let reader = self.reader(&file, live)?;
        let name = reader.folder_path(file.as_str().rsplit('/').next().unwrap_or_default());
        let record_file = |content: CookId| {
            let key = Key::new("record").cooker(options).part(name.as_bytes()).part(&content.0);
            let key = part.iter().fold(key, |key, part| key.part(part.as_bytes())).finish();
            self.cache_file(&format!("{key}.json"))
        };
        let recorded = reader.content(&name).and_then(|content| self.recorded(&record_file(content), &reader));
        if let Some((record, mesh)) = recorded {
            count(&self.counts.hits);
            return Ok(self.serve_record(record, mesh));
        }
        live.check()?;
        let (reader, _, bytes) = self.main_file(&file, live)?;
        // The file may be another one by now.
        let record_file = record_file(digest(&bytes));

        count(&self.counts.imported);
        let model = match part {
            Some(part) => import::import_part(&name, &bytes, &reader, part),
            None => import::import(&name, &bytes, &reader),
        };
        let mut model = model.map_err(import_failure)?;
        drop(bytes);
        live.check()?;
        live.report(IMPORTED);
        let refuse = |message| import_failure(ImportError::Damaged { name: name.clone(), message });
        let (mesh, slots) = flatten(&model).map_err(refuse)?;
        let textures = self.model_textures(&mut model, &slots, live, jobs)?;
        let materials = slots.iter().map(|slot| slot.and_then(|slot| model.materials.get(slot).cloned())).collect();
        let warnings = std::mem::take(&mut model.warnings);
        // The pictures and the parts are not needed any more, and the cook wants the memory.
        drop(model);
        live.report(TEXTURES);

        let source = name.rsplit('/').next().unwrap_or_default();
        let (id, cooked) = self.geometry(&mesh, source, options, live, jobs)?;
        let record = Record { files: reader.read.take(), mesh: id, materials, textures, warnings };
        let json = serde_json::to_vec(&record).map_err(|e| file_failure(&record_file, e))?;
        save(&record_file, live, |out| out.write_all(&json).map_err(|e| file_failure(&record_file, e)))?;
        Ok(self.serve_record(record, cooked))
    }

    /// The record of a model, if all it stands on is still the same and in the cache.
    fn recorded(&self, file: &Path, reader: &Reader) -> Option<(Record, StreamedMesh)> {
        if !self.has(file) {
            return None;
        }
        let record: Record = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        if record.files.iter().any(|(path, content)| reader.content(path) != *content) {
            return None;
        }
        let whole = |t: &RecordedTexture| {
            let file = self.texture_path(t.id);
            self.has(&file) && texture::is_whole(&file, t.size)
        };
        let mesh = self.mesh_file(record.mesh);
        if !record.textures.iter().all(whole) || !self.has(&mesh) {
            return None;
        }
        let mesh = StreamedMesh::open(&mesh).ok()?;
        Some((record, mesh))
    }

    /// Cooks the maps of the materials in use, and makes the materials' maps places in the list it returns.
    fn model_textures(
        self: &Arc<Self>,
        model: &mut ImportedModel,
        slots: &[Option<usize>],
        live: &Arc<Live>,
        jobs: &Lanes,
    ) -> Result<Vec<RecordedTexture>, CookFailure> {
        let ImportedModel { materials, images, .. } = model;
        let mut wanted: Vec<(usize, TextureKind)> = vec![];
        // One picture can be the colour of one material and the data of another, which are two textures.
        let mut places: HashMap<(usize, TextureKind), usize> = HashMap::new();
        for (number, material) in materials.iter_mut().enumerate() {
            let used = slots.contains(&Some(number));
            let maps = [
                (&mut material.base_color_map, TextureKind::Color),
                (&mut material.normal_map, TextureKind::Normal),
                (&mut material.orm_map, TextureKind::Data),
                (&mut material.emissive_map, TextureKind::Color),
            ];
            for (map, kind) in maps {
                *map = map.filter(|image| used && *image < images.len()).map(|image| {
                    *places.entry((image, kind)).or_insert_with(|| {
                        wanted.push((image, kind));
                        wanted.len() - 1
                    })
                });
            }
        }
        // A room has a hundred of them and each takes seconds, so all lanes work on them.
        let count = wanted.len();
        let cooked: Arc<Vec<OnceLock<Result<RecordedTexture, CookFailure>>>> =
            Arc::new((0..count).map(|_| OnceLock::new()).collect());
        let (kitchen, images, live) = (self.clone(), Arc::new(std::mem::take(images)), live.clone());
        let (into, done) = (cooked.clone(), AtomicUsize::new(0));
        jobs.each(count, move |at| {
            let (image, kind) = wanted[at];
            _ = into[at].set(kitchen.cook_texture(&images[image], kind, &live));
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            live.report(IMPORTED + (TEXTURES - IMPORTED) * done as f32 / count as f32);
        });
        cooked.iter().map(|texture| texture.get().cloned().unwrap_or(Err(CookFailure::Stopped))).collect()
    }

    fn cook_texture(
        &self,
        image: &ImportedImage,
        kind: TextureKind,
        live: &Live,
    ) -> Result<RecordedTexture, CookFailure> {
        live.check()?;
        let id = Key::new("texture")
            .number(kind as u32)
            .number(image.width)
            .number(image.height)
            .part(&image.pixels)
            .finish();
        let size = texture::size_for(image.width, image.height);
        let file = self.texture_path(id);
        if self.has(&file) && texture::is_whole(&file, size) {
            count(&self.counts.hits);
        } else {
            let mips = texture::mips(image, size, kind, &|| live.check())?;
            save(&file, live, |out| texture::write(size, &mips, out).map_err(|e| file_failure(&file, e)))?;
            count(&self.counts.textures);
        }
        Ok(RecordedTexture { id, name: image.name.clone(), size, linear: kind != TextureKind::Color })
    }

    /// Takes the clusters of a triangle mesh from the cache, or makes them.
    fn geometry(
        &self,
        mesh: &TriMesh,
        source: &str,
        options: &CookOptions,
        live: &Live,
        jobs: &Lanes,
    ) -> Result<(CookId, StreamedMesh), CookFailure> {
        let id = geometry_id(mesh, source, options);
        if let Some(cooked) = self.cached_geometry(id) {
            return Ok((id, cooked));
        }
        live.check()?;
        let mut cooked = nanite::cook(mesh, options, jobs)?;
        live.check()?;
        cooked.source = source.into();
        let file = self.mesh_file(id);
        save(&file, live, |mut out| cooked.write(&mut out).map_err(|e| file_failure(&file, e)))?;
        count(&self.counts.meshes);
        drop(cooked);
        let failure = |source: HMeshError| CookFailure::HMesh { path: file.clone(), source: Arc::new(source) };
        Ok((id, StreamedMesh::open(&file).map_err(failure)?))
    }

    /// Anything wrong with a cached file is a reason to make it again.
    fn cached_geometry(&self, id: CookId) -> Option<StreamedMesh> {
        let file = self.mesh_file(id);
        let cooked = self.has(&file).then(|| StreamedMesh::open(&file).ok()).flatten()?;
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
    ) -> Result<CookedMesh, CookFailure> {
        let id = geometry_id(mesh, "", options);
        if let Some(cooked) = self.cached_geometry(id) {
            let slots = cooked.slots().len();
            return Ok(self.serve(id, self.mesh_file(id), cooked, vec![None; slots], vec![], vec![]));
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
            materials: vec![None; cooked.slots.len()].into(),
            mesh: Arc::new(cooked),
            textures: [].into(),
            warnings: [].into(),
        })
    }

    fn mesh_file(&self, id: CookId) -> PathBuf {
        self.cache_file(&format!("{id}.hmesh"))
    }

    fn texture_path(&self, id: CookId) -> PathBuf {
        self.cache_file(&format!("{id}.png"))
    }

    fn texture_file(&self, texture: RecordedTexture) -> TextureFile {
        let RecordedTexture { id, name, size, linear } = texture;
        TextureFile { id, name: name.into(), file: self.texture_path(id), size, linear }
    }

    fn serve_record(&self, record: Record, mesh: StreamedMesh) -> CookedMesh {
        let textures = record.textures.into_iter().map(|texture| self.texture_file(texture)).collect();
        self.serve(record.mesh, self.mesh_file(record.mesh), mesh, record.materials, textures, record.warnings)
    }

    fn serve(
        &self,
        id: CookId,
        file: PathBuf,
        mesh: StreamedMesh,
        materials: Vec<Option<ImportedMaterial>>,
        textures: Vec<TextureFile>,
        warnings: Vec<String>,
    ) -> CookedMesh {
        CookedMesh {
            id,
            file,
            collision: Arc::new(mesh.collision().clone()),
            sdf: Arc::new(mesh.sdf().clone()),
            slots: mesh.slots().iter().map(|slot| slot.name.clone()).collect(),
            mesh: Arc::new(mesh),
            materials: materials.into(),
            textures: textures.into(),
            warnings: warnings.into(),
        }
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

/// The cache that all projects of the user share, so that a copy of a project, another program or a test finds what
/// was cooked already. The names of the files say what they were made from and how, so they can't be mixed up.
/// [`SHARED_CACHE`] gives another folder, or none if it is empty. The unit tests count what is cooked and have none.
fn shared_cache() -> Option<(PathBuf, &'static str)> {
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

/// What a mesh is called when it is cooked with these options.
fn geometry_id(mesh: &TriMesh, source: &str, options: &CookOptions) -> CookId {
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
    let slots = mesh.slots.iter();
    slots.fold(key, |key, slot| key.part(slot.name.as_bytes()).number(slot.raster as u32)).finish()
}

fn is_cooked(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("hmesh"))
}
