use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use horizon_atlas::{AsepriteFile, SpriteSheetDefinition};
use horizon_content::source::ListenerId;
use horizon_content::{
    AssetCache, AssetScope, ContentError, ContentStore, FoundContent, ReloadWatcher,
};
use horizon_graphics::{Filter, FloatImage, Font, Image};
use horizon_hidl::documents::is_left_out;
use horizon_ui::layout_script::LayoutDocument;

use super::catalog::{CatalogError, GameSceneCatalog};
use super::documents::{EntitySpec, PrefabSpec, SceneSpec};
use super::error::{AssetError, AssetKind};
use super::sheets::SpriteSheet2D;

/// The largest single asset read into memory (256 MiB).
pub const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

/// The widest and tallest image an Aseprite strip may become (a common GPU texture limit).
pub const MAX_STRIP_SIZE: u32 = 16384;

enum StoreRef {
    Global,
    Shared(Arc<ContentStore>),
}

struct Inner {
    store: StoreRef,
    #[cfg(feature = "effects")]
    tile_cache: Mutex<crate::components2d::tilemap::lighting::TileCache>,
    images: AssetCache<Image>,
    /// The normal, ORM and emissive maps of a picture, packed for the lighting.
    surfaces: AssetCache<Option<Image>>,
    float_images: AssetCache<FloatImage>,
    strips: AssetCache<Image>,
    #[cfg(feature = "audio")]
    sounds: AssetCache<horizon_audio::Sound>,
    fonts: AssetCache<Font>,
    definitions: AssetCache<SpriteSheetDefinition>,
    scenes: AssetCache<SceneSpec>,
    prefabs: AssetCache<PrefabSpec>,
    /// The file of each prefab by its name, as of the last look through the project.
    prefab_files: Mutex<HashMap<String, String>>,
    /// Also those with a mistake, which is said once and not looked for in every tick.
    layouts: AssetCache<Result<Arc<LayoutDocument>, String>>,
    /// How often something was taken out because its file changed.
    changes: AtomicU64,
    /// Files an editor has changed, by their path in the source, with the number of the last change and the text that
    /// isn't written yet.
    edited: Mutex<HashMap<String, (u64, Option<Arc<str>>)>>,
    /// The number of the last change of any file.
    edits: AtomicU64,
    /// Included file (canonical path) to the documents that read it.
    dependents: Mutex<HashMap<String, HashSet<String>>>,
    watcher: Mutex<Option<ReloadWatcher>>,
    listener: Mutex<Option<ListenerId>>,
}

impl Inner {
    fn store(&self) -> &ContentStore {
        match &self.store {
            StoreRef::Global => ContentStore::global(),
            StoreRef::Shared(store) => store,
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops every cached asset made from `path`, and from documents that included it.
    fn invalidate(&self, path: &str) -> usize {
        #[cfg(feature = "effects")]
        Inner::lock(&self.tile_cache).invalidate();
        let start = self.store().resolve_path(path);
        let mut seen: HashSet<String> = HashSet::new();
        let mut queue = vec![start];
        {
            let dependents = Self::lock(&self.dependents);
            while let Some(next) = queue.pop() {
                if !seen.insert(next.clone()) {
                    continue;
                }
                if let Some(parents) = dependents.get(&next) {
                    queue.extend(parents.iter().cloned());
                }
            }
        }
        let mut dropped = 0;
        for path in &seen {
            #[cfg(feature = "audio")]
            {
                dropped += self.sounds.invalidate_path(path);
            }
            dropped += self.images.invalidate_path(path)
                + self.surfaces.invalidate_path(path)
                + self.float_images.invalidate_path(path)
                + self.strips.invalidate_path(path)
                + self.fonts.invalidate_path(path)
                + self.definitions.invalidate_path(path)
                + self.scenes.invalidate_path(path)
                + self.prefabs.invalidate_path(path)
                + self.layouts.invalidate_path(path);
        }
        self.changes.fetch_add(1, Ordering::Relaxed);
        dropped
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(id) = Self::lock(&self.listener).take() {
            self.store().off_reloaded(id);
        }
    }
}

/// What releasing a scene's scope did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReleaseReport {
    /// Cached assets nobody else uses that were dropped.
    pub freed: usize,
    /// Finalizers that ran (see [`AssetScope::on_release`]).
    pub finalizers: usize,
}

/// The 2D asset loaders and their caches, over a [`ContentStore`].
///
/// Cheap to clone: clones are the same caches. Put one in `GameEngine::resources` and give each
/// scene a [`super::SceneAssets`] made from it, so what a scene loads is released with the scene.
/// Every loader takes the scope to charge the asset to; `None` uses the scope entered on this
/// thread ([`AssetScope::enter`]) and with none entered the asset stays until it is invalidated.
///
/// A cache key is the source's identity for the file (see [`ContentStore::find`]), so installing
/// a different source, or the same path in another overlay layer, never serves stale bytes.
/// When the store reports a path as reloaded ([`ContentStore::notify_reloaded`], which
/// [`Assets2D::pump`] does for changed files and a [`horizon_content::FetchSource`] built with
/// `notify_store` does for refetched ones), everything cached from it, and from documents that
/// included it, is dropped and the next request reads the new bytes.
#[derive(Clone)]
pub struct Assets2D {
    inner: Arc<Inner>,
}

impl Default for Assets2D {
    /// Assets from the process-wide [`ContentStore::global`].
    fn default() -> Self {
        Self::build(StoreRef::Global)
    }
}

impl Assets2D {
    #[cfg(feature = "effects")]
    pub(crate) fn tile_cache(
        &self,
    ) -> MutexGuard<'_, crate::components2d::tilemap::lighting::TileCache> {
        Inner::lock(&self.inner.tile_cache)
    }
    /// Assets from `store`. Hot reload polling is on natively and off in a browser.
    pub fn new(store: Arc<ContentStore>) -> Self {
        Self::build(StoreRef::Shared(store))
    }

    fn build(store: StoreRef) -> Self {
        let inner = Arc::new(Inner {
            store,
            #[cfg(feature = "effects")]
            tile_cache: Mutex::default(),
            images: AssetCache::new(),
            surfaces: AssetCache::new(),
            float_images: AssetCache::new(),
            strips: AssetCache::new(),
            #[cfg(feature = "audio")]
            sounds: AssetCache::new(),
            fonts: AssetCache::new(),
            definitions: AssetCache::new(),
            scenes: AssetCache::new(),
            prefabs: AssetCache::new(),
            prefab_files: Mutex::default(),
            layouts: AssetCache::new(),
            changes: AtomicU64::new(0),
            edited: Mutex::default(),
            edits: AtomicU64::new(0),
            dependents: Mutex::new(HashMap::new()),
            watcher: Mutex::new(cfg!(not(target_arch = "wasm32")).then(ReloadWatcher::new)),
            listener: Mutex::new(None),
        });
        let weak = Arc::downgrade(&inner);
        let id = inner.store().on_reloaded(Arc::new(move |path| {
            if let Some(inner) = weak.upgrade() {
                inner.invalidate(path);
            }
        }));
        *Inner::lock(&inner.listener) = Some(id);
        Self { inner }
    }

    pub fn store(&self) -> &ContentStore {
        self.inner.store()
    }

    /// Turns polling for changed files on (every `interval_seconds`) or off with `None`.
    /// Only sources that know write times (disk, overlays of disk) ever report a change.
    pub fn set_hot_reload(&self, interval_seconds: Option<f32>) {
        *Inner::lock(&self.inner.watcher) =
            interval_seconds.map(|seconds| ReloadWatcher::new().with_interval(seconds));
    }

    /// Call once per frame with the frame time: notices changed files and refreshes the caches.
    /// Returns how many files changed. This is the engine's hook for content (see the report).
    pub fn pump(&self, dt: f32) -> usize {
        let changed = match Inner::lock(&self.inner.watcher).as_mut() {
            Some(watcher) => watcher.poll(self.store(), dt),
            None => return 0,
        };
        // The lock is released: listeners may load and so watch again.
        for path in &changed {
            self.store().notify_reloaded(path);
        }
        changed.len()
    }

    /// Takes a text in place of what a file says, until [`written`](Self::written) is called for it. Only painted maps
    /// look for one.
    pub fn edited(&self, path: &str, text: &str) {
        let path = self.store().resolve_path(path);
        let number = self.inner.edits.fetch_add(1, Ordering::AcqRel) + 1;
        Inner::lock(&self.inner.edited).insert(path.clone(), (number, Some(text.into())));
        self.reload(&path);
    }

    /// The file says it itself again. Whoever calls this tells of the change as well, with [`reload`](Self::reload).
    pub fn written(&self, path: &str) {
        if let Some((number, text)) = Inner::lock(&self.inner.edited).get_mut(&self.store().resolve_path(path)) {
            *number = self.inner.edits.fetch_add(1, Ordering::AcqRel) + 1;
            *text = None;
        }
    }

    /// The text that stands for a file, by its path in the source.
    pub(crate) fn unwritten(&self, resolved: &str) -> Option<Arc<str>> {
        Inner::lock(&self.inner.edited).get(resolved)?.1.clone()
    }

    /// The number of the last change of a file in an editor, 0 if there was none.
    pub(crate) fn edit_of(&self, path: &str) -> u64 {
        Inner::lock(&self.inner.edited).get(&self.store().resolve_path(path)).map_or(0, |(number, _)| *number)
    }

    /// The number of the last change of any file in an editor.
    pub(crate) fn edits(&self) -> u64 {
        self.inner.edits.load(Ordering::Acquire)
    }

    /// Tells the caches `path` changed (an editor saved it, a refetch brought new bytes).
    pub fn reload(&self, path: &str) {
        self.store().notify_reloaded(path);
    }

    /// Drops everything cached from `path` (and what included it) without telling listeners.
    pub fn invalidate(&self, path: &str) -> usize {
        self.inner.invalidate(path)
    }

    /// How many assets are cached, by every loader.
    pub fn cached_count(&self) -> usize {
        let i = &self.inner;
        #[cfg(feature = "audio")]
        let sounds = i.sounds.len();
        #[cfg(not(feature = "audio"))]
        let sounds = 0;
        sounds
            + i.images.len()
            + i.surfaces.len()
            + i.float_images.len()
            + i.strips.len()
            + i.fonts.len()
            + i.definitions.len()
            + i.scenes.len()
            + i.prefabs.len()
            + i.layouts.len()
    }

    /// Releases everything only `scope` used and runs its finalizers. Idempotent.
    pub fn release_scope(&self, scope: &AssetScope) -> ReleaseReport {
        let i = &self.inner;
        #[cfg(feature = "audio")]
        let sounds = i.sounds.release_scope(scope);
        #[cfg(not(feature = "audio"))]
        let sounds = 0;
        let freed = sounds
            + i.images.release_scope(scope)
            + i.surfaces.release_scope(scope)
            + i.float_images.release_scope(scope)
            + i.strips.release_scope(scope)
            + i.fonts.release_scope(scope)
            + i.definitions.release_scope(scope)
            + i.scenes.release_scope(scope)
            + i.prefabs.release_scope(scope)
            + i.layouts.release_scope(scope);
        ReleaseReport {
            freed,
            finalizers: scope.finalize(),
        }
    }

    pub(crate) fn watch(&self, path: &str) {
        if let Some(watcher) = Inner::lock(&self.inner.watcher).as_mut() {
            watcher.watch(self.store(), path);
        }
    }

    fn depend(&self, document: &str, includes: &[String]) {
        if includes.is_empty() {
            return;
        }
        let mut dependents = Inner::lock(&self.inner.dependents);
        for include in includes {
            dependents
                .entry(include.clone())
                .or_default()
                .insert(document.to_owned());
        }
        drop(dependents);
        for include in includes {
            self.watch(include);
        }
    }

    /// The common path of every loader: one `find` gives the source, canonical path and cache
    /// key together, so the bytes always come from the source the key names.
    fn cached<T>(
        &self,
        cache: &AssetCache<T>,
        variant: &str,
        path: &str,
        scope: Option<&AssetScope>,
        load: impl FnOnce(&FoundContent) -> Result<T, AssetError>,
    ) -> Result<Arc<T>, AssetError> {
        if scope.is_some_and(AssetScope::is_released) {
            return Err(AssetError::Released {
                scope: scope.map(|s| s.name().to_owned()).unwrap_or_default(),
            });
        }
        let found = self.store().find(path);
        let key = format!("{variant}|{}", found.key);
        let handle = cache.get_or_load(key, scope, |_| load(&found))?;
        self.watch(&found.path);
        Ok(handle.value)
    }

    /// Decode and cache float pixels separately from filtered 8-bit handles.
    /// HDR and EXR retain extended values. PNG and JPEG normalize without
    /// transfer conversion. Scope release and reload follow the source path.
    pub fn float_image(
        &self,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Arc<FloatImage>, AssetError> {
        self.cached(&self.inner.float_images, "float", path, scope, |found| {
            let bytes = self.read_limited(found)?;
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            Image::decode_float(&bytes, ext)
                .map_err(|e| AssetError::decode(&found.path, AssetKind::Image, e))
        })
    }

    /// The sounds that are decoded now.
    #[cfg(feature = "audio")]
    pub(crate) fn decoded_sounds(&self) -> Vec<Arc<horizon_audio::Sound>> {
        self.inner.sounds.values()
    }

    /// A sound, decoded once for everybody who plays it.
    #[cfg(feature = "audio")]
    pub fn sound(&self, path: &str, scope: Option<&AssetScope>) -> Result<horizon_audio::Sound, AssetError> {
        let sound = self.cached(&self.inner.sounds, "sound", path, scope, |found| {
            horizon_audio::Sound::from_bytes(&self.read_limited(found)?, found.path.clone())
                .map_err(|error| AssetError::decode(&found.path, AssetKind::Sound, error))
        })?;
        Ok(horizon_audio::Sound::clone(&sound))
    }

    /// A decoded image (PNG, JPEG, or tone-mapped HDR and EXR).
    pub fn image(
        &self,
        path: &str,
        filter: Filter,
        scope: Option<&AssetScope>,
    ) -> Result<Image, AssetError> {
        let variant = match filter {
            Filter::Nearest => "nearest",
            Filter::Linear => "linear",
        };
        let image = self.cached(&self.inner.images, variant, path, scope, |found| {
            let bytes = self.read_limited(found)?;
            Image::decode(&bytes, filter)
                .map_err(|e| AssetError::decode(&found.path, AssetKind::Image, e))
        })?;
        Ok(Image::clone(&image))
    }

    /// The maps of a physically based material packed with the coverage of `picture`, which was
    /// loaded from `path` (`part` tells apart the pictures of one file). `maps` are the paths of
    /// the normal, the ORM and the emissive map, empty for one there is not. See
    /// [`Image::pbr_surface`]. Sprites that name the same files share one image, and so batch.
    pub fn pbr_surface(
        &self,
        path: &str,
        part: &str,
        picture: &Image,
        maps: [&str; 3],
        scope: Option<&AssetScope>,
    ) -> Result<Option<Image>, AssetError> {
        if maps.iter().all(|map| map.is_empty()) {
            return Ok(None);
        }
        let filter = picture.filter();
        let [normal, orm, emissive] = maps;
        let variant = format!("pbr|{filter:?}|{part}|{normal}|{orm}|{emissive}");
        let packed = self.cached(&self.inner.surfaces, &variant, path, scope, |found| {
            let load = |map: &str| match map {
                "" => Ok(None),
                map => self.image(map, filter, scope).map(Some),
            };
            let [normal, orm, emissive] = [load(normal)?, load(orm)?, load(emissive)?];
            // A map that is saved again takes the packed one with it.
            let files: Vec<String> = maps
                .iter()
                .filter(|map| !map.is_empty())
                .map(|map| self.store().resolve_path(map))
                .collect();
            self.depend(&found.path, &files);
            picture
                .pbr_surface(normal.as_ref(), orm.as_ref(), emissive.as_ref())
                .map_err(|e| AssetError::decode(&found.path, AssetKind::Image, e))
        })?;
        Ok(Option::clone(&packed))
    }

    /// A font from a TrueType/OpenType file.
    pub fn font(&self, path: &str, scope: Option<&AssetScope>) -> Result<Font, AssetError> {
        let font = self.cached(&self.inner.fonts, "font", path, scope, |found| {
            let bytes = self.read_limited(found)?;
            Font::from_bytes(bytes).map_err(|e| AssetError::decode(&found.path, AssetKind::Font, e))
        })?;
        Ok(Font::clone(&font))
    }

    /// An Aseprite file's frames side by side (frame `n` at `x = n * width`), the layout the
    /// definitions made from `.aseprite` files address. `layer` renders one top-level layer.
    pub fn aseprite_strip(
        &self,
        path: &str,
        layer: Option<&str>,
        scope: Option<&AssetScope>,
    ) -> Result<Image, AssetError> {
        let variant = format!("strip:{}", layer.unwrap_or(""));
        let image = self.cached(&self.inner.strips, &variant, path, scope, |found| {
            let fail = |e: &dyn std::fmt::Display| {
                AssetError::decode(&found.path, AssetKind::Aseprite, e.to_string())
            };
            let doc = AsepriteFile::parse(self.read_limited(found)?).map_err(|e| fail(&e))?;
            let (w, h, n) = (doc.width(), doc.height(), doc.frame_count() as u32);
            let width = w.checked_mul(n).filter(|w| *w <= MAX_STRIP_SIZE);
            let Some(width) = width.filter(|_| h <= MAX_STRIP_SIZE && w > 0 && h > 0) else {
                return Err(AssetError::limit(
                    &found.path,
                    format!("{n} frames of {w}x{h} don't fit into a strip of {MAX_STRIP_SIZE} pixels"),
                ));
            };
            let mut pixels = vec![0u8; width as usize * h as usize * 4];
            for frame in 0..n as usize {
                let rendered = match layer {
                    Some(layer) => doc.render_frame_layer(frame, layer),
                    None => doc.render_frame(frame),
                }
                .map_err(|e| fail(&e))?;
                let row = w as usize * 4;
                for y in 0..h as usize {
                    let from = y * row;
                    let to = (y * width as usize + frame * w as usize) * 4;
                    pixels[to..to + row].copy_from_slice(&rendered.pixels[from..from + row]);
                }
            }
            Image::from_rgba(width, h, pixels, Filter::Nearest).map_err(|e| fail(&e))
        })?;
        Ok(Image::clone(&image))
    }

    /// A sprite sheet definition: a `.hor` sheet script (with its includes) or an `.aseprite`
    /// file. Image paths in it are made canonical content paths.
    pub fn sprite_definition(
        &self,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Arc<SpriteSheetDefinition>, AssetError> {
        let loaded = self.cached(&self.inner.definitions, "sheet", path, scope, |found| {
            // Includes, inherited sheets and layered `.aseprite` themes are all read through
            // the content store (and bounded by `MAX_ASSET_BYTES`), never the file system.
            let mut includes: Vec<String> = Vec::new();
            let mut failed: Option<AssetError> = None;
            let result = SpriteSheetDefinition::open_with_bytes(&found.path, |wanted| {
                let file = self.store().find(wanted);
                match self.read_limited(&file) {
                    Ok(bytes) => {
                        if file.path != found.path && !includes.contains(&file.path) {
                            includes.push(file.path.clone());
                        }
                        Ok(bytes)
                    }
                    Err(error) => {
                        let message = error.to_string();
                        failed.get_or_insert(error);
                        Err(message)
                    }
                }
            });
            let mut definition = match result {
                Ok(definition) => definition,
                Err(error) => {
                    return Err(match failed {
                        Some(pending) if pending.is_pending() => pending,
                        _ => {
                            let kind = if is_aseprite(&found.path) {
                                AssetKind::Aseprite
                            } else {
                                AssetKind::SpriteSheet
                            };
                            AssetError::decode(&found.path, kind, error)
                        }
                    });
                }
            };
            for sprite in definition.sprites.values_mut() {
                sprite.image_path = sprite.image_path.replace('\\', "/");
            }
            self.depend(&found.path, &includes);
            Ok(definition)
        })?;
        Ok(loaded)
    }

    /// A sprite sheet ready to draw from: its definition now, its images when a sprite is asked
    /// for (each into `scope`).
    pub fn sprite_sheet(
        &self,
        path: &str,
        filter: Filter,
        scope: Option<&AssetScope>,
    ) -> Result<SpriteSheet2D, AssetError> {
        let definition = self.sprite_definition(path, scope)?;
        Ok(SpriteSheet2D::new(
            self.clone(),
            scope.cloned(),
            definition,
            filter,
        ))
    }

    /// A parsed `.scene.hor` (one that starts with `scene 2d` or `scene 3d`). Spawn it with [`SceneSpec::apply`].
    pub fn scene_spec(
        &self,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Arc<SceneSpec>, AssetError> {
        self.cached(&self.inner.scenes, "scene", path, scope, |found| {
            let text = self.read_text(found)?;
            self.read_v2(found, &text, AssetKind::Scene, |document, path, load| document.scene(path, load))
        })
    }

    /// A parsed `.prefab.hor` (one that starts with `prefab 2d` or `prefab 3d`). Spawn it with [`PrefabSpec::instantiate`].
    pub fn prefab_spec(
        &self,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Arc<PrefabSpec>, AssetError> {
        self.cached(&self.inner.prefabs, "prefab", path, scope, |found| {
            let text = self.read_text(found)?;
            self.read_v2(found, &text, AssetKind::Prefab, |document, path, load| document.prefab(path, load))
        })
    }

    /// A scene out of `text` that stands in no file, with its prefabs looked for as from the scene at `path`. For an
    /// editor that puts something into a running game.
    pub(crate) fn scene_from_text(&self, path: &str, text: &str) -> Result<SceneSpec, AssetError> {
        let found = self.store().find(path);
        self.expand_v2(&found, text, AssetKind::Scene, |document, path, load| document.scene(path, load)).0
    }

    /// A layout, `*.layout.hor`. The error says what is wrong with it and where.
    pub fn layout(&self, path: &str, scope: Option<&AssetScope>) -> Result<Arc<LayoutDocument>, String> {
        let layout = self.cached(&self.inner.layouts, "layout", path, scope, |found| {
            let text = self.read_text(found)?;
            Ok(LayoutDocument::parse(&text).map(Arc::new).map_err(|error| error.to_string()))
        });
        let layout = layout.map_err(|error| error.to_string())?;
        (*layout).clone().map_err(|error| format!("{path}:{error}"))
    }

    /// Another number whenever something that was loaded has to be loaded again.
    pub(crate) fn changes(&self) -> u64 {
        self.inner.changes.load(Ordering::Relaxed)
    }

    /// The entities of a scene or prefab, with everything that can be read of it. A prefab in it that is broken or missing
    /// is only left out, and the second list says why. An editor shows the rest, while a game refuses to start.
    pub fn entities_there_are(&self, path: &str) -> Result<(Vec<EntitySpec>, Vec<String>), AssetError> {
        let found = self.store().find(path);
        let text = self.read_text(&found)?;
        let mut without = Some(Vec::new());
        let entities = self.read_v2(&found, &text, AssetKind::Scene, |document, path, load| document.entities(path, load, &mut without));
        Ok((entities?, without.unwrap_or_default()))
    }

    /// Includes reached when the document was expanded, including nested prefabs and areas.
    pub fn document_dependencies(&self, path: &str) -> Vec<String> {
        let document = self.store().resolve_path(path);
        Inner::lock(&self.inner.dependents)
            .iter()
            .filter(|(_, documents)| documents.contains(&document))
            .map(|(include, _)| include.clone())
            .collect()
    }

    fn read_v2<T>(
        &self,
        found: &FoundContent,
        text: &str,
        kind: AssetKind,
        expand: impl FnOnce(
            super::DocumentV2,
            &str,
            &mut dyn FnMut(&str, &str) -> Result<(String, super::DocumentV2), String>,
        ) -> Result<T, String>,
    ) -> Result<T, AssetError> {
        let (output, dependencies) = self.expand_v2(found, text, kind, expand);
        self.depend(&found.path, &dependencies);
        output
    }

    /// The document in `text`, and the files of the prefabs and areas in it.
    fn expand_v2<T>(
        &self,
        found: &FoundContent,
        text: &str,
        kind: AssetKind,
        expand: impl FnOnce(
            super::DocumentV2,
            &str,
            &mut dyn FnMut(&str, &str) -> Result<(String, super::DocumentV2), String>,
        ) -> Result<T, String>,
    ) -> (Result<T, AssetError>, Vec<String>) {
        let mut dependencies = Vec::new();
        let mut load = |owner: &str, name: &str| {
            let found = self.find_prefab(owner, name)?;
            let kind = if name.ends_with(".scene.hor") { "scene" } else { "prefab" };
            // A broken or missing include can be repaired while the document is open.
            dependencies.push(found.path.clone());
            let text = self.read_text(&found).map_err(|error| format!("its {kind} can't be read: {error}"))?;
            let doc = super::DocumentV2::parse(&text);
            let doc = doc.map_err(|error| format!("can't read {kind} '{}': {error}", found.path))?;
            Ok((found.path, doc))
        };
        let output = super::DocumentV2::parse(text)
            .and_then(|document| expand(document, &found.path, &mut load))
            .map_err(|error| AssetError::decode(&found.path, kind, error));
        (output, dependencies)
    }

    /// The file of the prefab `name` as the document `owner` writes it, `prefabs.coin` or a file of its own.
    fn find_prefab(&self, owner: &str, name: &str) -> Result<FoundContent, String> {
        let own = name.strip_prefix("prefabs.").filter(|own| !own.contains('.'));
        let relative = match own {
            _ if name.ends_with(".hor") => name.to_owned(),
            Some(own) => format!("prefabs/{own}.prefab.hor"),
            None => {
                let last = name.rsplit('.').next().unwrap_or(name);
                return Err(format!("Refer to a prefab by its file name only: `prefabs.{last}`"));
            }
        };
        let beside = owner.rsplit_once('/').map(|(folder, _)| self.store().find(&format!("{folder}/{relative}")));
        if let Some(beside) = beside.filter(FoundContent::exists) {
            return Ok(beside);
        }
        let found = self.store().find(&relative);
        let Some(own) = own.filter(|_| !name.ends_with(".hor") && !found.exists()) else { return Ok(found) };
        // It can lie anywhere in the project, as one that a script asks for.
        let mut known = Inner::lock(&self.inner.prefab_files);
        let there = |known: &HashMap<String, String>| known.get(own).map(|path| self.store().find(path)).filter(FoundContent::exists);
        if let Some(found) = there(&known) {
            return Ok(found);
        }
        let named = |path: String| Some((path.rsplit('/').next()?.strip_suffix(".prefab.hor")?.to_owned(), path));
        // The first file of a name counts.
        *known = hor_files(self.store()).into_iter().rev().filter_map(named).collect();
        Ok(there(&known).unwrap_or(found))
    }

    /// The project's [`GameSceneCatalog`]: the `scenes.hor` in `directory` (empty for the root of
    /// the content source). A project without one has an empty catalog.
    pub fn scene_catalog(&self, directory: &str) -> Result<GameSceneCatalog, CatalogError> {
        GameSceneCatalog::try_load_from(self.store(), directory)
    }

    /// A text file, uncached.
    pub fn text(&self, path: &str) -> Result<String, AssetError> {
        self.read_text(&self.store().find(path))
    }

    /// The bytes of a file, uncached.
    pub(crate) fn bytes(&self, path: &str) -> Result<Vec<u8>, AssetError> {
        self.read_limited(&self.store().find(path))
    }

    fn read_text(&self, found: &FoundContent) -> Result<String, AssetError> {
        let bytes = self.read_limited(found)?;
        horizon_content::source::decode_text(bytes)
            .map_err(|e| AssetError::Content(ContentError::from_io(&found.path, &e)))
    }

    /// The bytes of a file, refusing more than [`MAX_ASSET_BYTES`], and saying "still loading"
    /// or why a fetch failed instead of a bare "not found".
    pub fn read_limited(&self, found: &FoundContent) -> Result<Vec<u8>, AssetError> {
        let explain = |error: ContentError| self.store().explain_missing(&found.path, error);
        let reader = found
            .open_read()
            .map_err(|e| explain(ContentError::from_io(&found.path, &e)))?;
        let mut bytes = Vec::new();
        reader
            .take(MAX_ASSET_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| explain(ContentError::from_io(&found.path, &e)))?;
        if bytes.len() as u64 > MAX_ASSET_BYTES {
            return Err(AssetError::limit(
                &found.path,
                format!("exceeds {MAX_ASSET_BYTES} bytes"),
            ));
        }
        Ok(bytes)
    }
}

/// Every `.hor` file of the project, sorted, without the folders that no project looks into.
pub(crate) fn hor_files(store: &ContentStore) -> Vec<String> {
    let (mut files, mut folders) = (Vec::new(), vec![String::new()]);
    while let Some(folder) = folders.pop() {
        files.extend(store.enumerate_files(&folder, "*.hor", false).into_iter().map(|path| path.replace('\\', "/")));
        let inner = store.enumerate_dirs(&folder).into_iter().map(|path| path.replace('\\', "/"));
        folders.extend(inner.filter(|path| !is_left_out(path.rsplit('/').next().unwrap_or(path))));
    }
    files.sort();
    files
}

pub(crate) fn is_aseprite(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".aseprite") || lower.ends_with(".ase")
}

#[cfg(test)]
mod includes {
    use super::*;
    use horizon_content::DiskSource;

    #[test]
    fn a_missing_prefab_is_a_dependency_and_can_be_restored_to_an_open_scene() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let root = std::env::temp_dir().join(format!("horizon-missing-prefab-{}-{}", std::process::id(), now.as_nanos()));
        std::fs::create_dir_all(root.join("prefabs")).unwrap();
        let scene = "Room.scene.hor";
        let lamp = "prefabs/lamp.prefab.hor";
        std::fs::write(root.join(scene), "scene 3d entity Light : prefabs.lamp {}").unwrap();
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(&root)))));
        let (entities, without) = assets.entities_there_are(scene).unwrap();
        assert_eq!(without.len(), 1);
        assert!(entities[0].components.is_empty());
        assert_eq!(assets.document_dependencies(scene), [assets.store().resolve_path(lamp)]);

        std::fs::write(root.join(lamp), "prefab 3d entity Lamp { OmniLight3D light {} }").unwrap();
        assets.invalidate(lamp);
        let (entities, without) = assets.entities_there_are(scene).unwrap();
        assert!(without.is_empty());
        assert_eq!(entities[0].components[0].type_name, "OmniLight3D");
        std::fs::remove_file(root.join(scene)).unwrap();
        std::fs::remove_file(root.join(lamp)).unwrap();
        std::fs::remove_dir(root.join("prefabs")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
mod float_assets {
    use super::*;
    use crate::assets2d::SceneAssets;
    use horizon_content::MemorySource;
    #[test]
    fn float_images_and_tone_mapped_images_have_independent_scoped_entries() {
        let bytes: &[u8] = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x83";
        let source = MemorySource::from_embedded(&[("sun.hdr", bytes)]).unwrap();
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(source))));
        let scope = SceneAssets::new(&assets, "daylight");
        let float = scope.float_image("sun.hdr").unwrap();
        assert!(float.rgba()[0] > 1.);
        assert!(Arc::ptr_eq(&float, &scope.float_image("sun.hdr").unwrap()));
        let mapped = scope.image("sun.hdr", Filter::Linear).unwrap();
        assert_eq!(
            mapped.rgba(),
            float.tone_map(1., Filter::Linear).unwrap().rgba()
        );
        assert_eq!(assets.cached_count(), 2);
        assert_eq!(assets.invalidate("sun.hdr"), 2);
        assert!(!Arc::ptr_eq(&float, &scope.float_image("sun.hdr").unwrap()));
        assert_eq!(scope.release().freed, 1);
        assert!(scope.float_image("sun.hdr").is_err());
    }
}
