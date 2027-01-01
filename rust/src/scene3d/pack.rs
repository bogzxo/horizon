//! Cooks everything the 3D scenes of a project show, for a finished game that starts without cooking and leaves its
//! models at home.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::cuts::{Role, role};
use super::extract::{Extractor3D, component};
use super::shine::FinishedLight;
use super::streaming::landscape::{is_biome, merged_stands};
use crate::assets2d::{Assets2D, PrefabOverrides, Registry, SceneAssets, project_layers};
use crate::assets3d::light::LightCache;
use crate::assets3d::packed::{PACKED_INDEX, PackedIndex, PackedLight};
use crate::assets3d::{
    AssetPath, CACHE_DIRECTORY, CookService, CookState, CookTicket, HAS_BC7, MeshSource, TextureFile, TextureKind,
    TextureSource,
};
use crate::components3d::{
    Breakable3D, FieldSet3D, Garments3D, Growth3D, LookFile, LookKind, Material3D, Materials3D, Mesh3D,
    ParticleEmitter3D, PathMesh3D, PlantKind3D, PrototypeBlock3D, Site, Terrain3D, TerrainHeights3D,
    TerrainEditLayer3D, TerrainLayer3D, TerrainLook, block_tree, has_path_geometry, look_files, pieces_of, show_path_geometry, sites_in,
};
use crate::content::{ContentStore, DiskSource};
use crate::hidl::{Value, documents::{PresetKind, read_preset}};
use crate::render3d::gi::light_names;
use crate::render3d::nanite::format::hash_matches;
use crate::render3d::nanite::gpu::PAGE_BYTES;
use crate::render3d::nanite::{CookOptions, MeshAsset, PlantSway};
use crate::scene::World;
use crate::terrain::{Area, Heights, read_tile, tile_name, tile_of_name};

/// What a finished game brings.
#[derive(Default)]
pub struct CookedGame {
    /// Cooked files, by their place in the game.
    pub files: BTreeMap<String, PathBuf>,
    /// The place of the list that says which of them stand for what, and the list itself.
    pub index: (String, Vec<u8>),
    /// The models and pictures of the project that these files stand for.
    pub replaced: BTreeSet<String>,
    /// What could not be cooked, and why. The game needs the sources of these.
    pub problems: Vec<String>,
}

/// What the scenes and prefabs of a project ask for.
#[derive(Default)]
pub(super) struct Wanted {
    /// With the wind, and whether it is for a landscape, whose plants know [how much of the sky they see](CookOptions::plant_sky).
    pub(super) models: BTreeSet<(AssetPath, Option<PlantSway>, bool)>,
    pub(super) blocks: Vec<MeshSource>,
    pub(super) textures: Vec<(TextureSource, TextureKind)>,
    /// Masks of ground, which the game also reads as they are, to know what somebody stands on.
    masks: BTreeSet<AssetPath>,
    /// Ground that somebody has sculpted.
    terrains: Vec<TerrainLook>,
    terrain_deltas: BTreeSet<AssetPath>,
    /// The rivers and roads of each scene that dig into it, by its folder.
    sites: BTreeMap<AssetPath, Vec<Site>>,
    /// Authoring worlds retained only when they need terrain to generate their mesh sections.
    paths: Vec<World>,
    /// Tables of colours and masks for the lens.
    looks: BTreeSet<(LookKind, AssetPath)>,
    /// The material files, for the materials that name one.
    materials: Materials3D,
    /// What the light of the scenes' light probes is kept under.
    light: Vec<[Vec<u8>; 2]>,
}

impl Wanted {
    fn want(&mut self, path: &AssetPath, kind: TextureKind) {
        if !path.is_empty() {
            self.want_source(TextureSource::File(path.clone()), kind);
        }
    }

    fn want_source(&mut self, source: TextureSource, kind: TextureKind) {
        let wanted = (source, kind);
        if !self.textures.contains(&wanted) {
            self.textures.push(wanted);
        }
    }

    /// What the material files and the garments of the project read. A script may give any of them to anything.
    fn read_files(&mut self, root: &Path, documents: &[String], problems: &mut Vec<String>) {
        let (files, wrong) = Materials3D::load(documents, |path| std::fs::read_to_string(root.join(path)).map_err(|why| why.to_string()));
        problems.extend(wrong);
        for material in files.all() {
            material.sources().into_iter().for_each(|(source, kind)| self.want_source(source, kind));
        }
        self.materials = files;
        // The clothes too: a scene names their files, and a script puts on what it likes.
        let (garments, wrong) = Garments3D::load(documents, |path| std::fs::read_to_string(root.join(path)).map_err(|why| why.to_string()));
        problems.extend(wrong);
        self.models.extend(garments.all().map(|(_, garment)| (garment.model.clone(), None, false)));
    }

    /// `path` is that of the document.
    pub(super) fn read(&mut self, path: &str, world: &World) {
        let sky = is_prefab(path) && is_biome(world);
        if sky {
            self.models.extend(merged_stands(path, world).into_iter().map(|mesh| (mesh.asset.clone(), mesh.plant(), sky)));
        }
        sites_in(world).into_iter().for_each(|(path, site)| self.sites.entry(path).or_default().push(site));
        for (id, entity) in world.iter() {
            for mesh in entity.components::<Mesh3D>().filter(|mesh| !mesh.asset.is_empty()) {
                self.models.insert((mesh.asset.clone(), mesh.plant(), sky));
            }
            for mesh in entity.components::<PathMesh3D>() {
                self.models.extend([&mesh.model, &mesh.start_model, &mesh.end_model, &mesh.at_points]
                    .into_iter().filter(|asset| !asset.is_empty()).map(|asset| (asset.clone(), None, false)));
            }
            for kind in entity.components::<PlantKind3D>().filter(|kind| !kind.asset.is_empty()) {
                self.models.insert((kind.asset.clone(), kind.mesh().plant(), sky));
            }
            if let Some((component, block)) = component::<PrototypeBlock3D>(world, entity) {
                let source = match role(world, entity, component, block) {
                    Role::Whole => Some(MeshSource::Block(block.spec())),
                    Role::Cut => block_tree(world, id).map(MeshSource::Cut),
                    Role::Part => None,
                };
                self.blocks.extend(source.filter(|source| !self.blocks.contains(source)));
            }
            if let Some((recipe, _)) = crate::components3d::building_recipe(world, id) {
                let source = MeshSource::Made(Arc::new(recipe));
                if !self.blocks.contains(&source) {
                    self.blocks.push(source);
                }
            }
            for material in crate::components3d::building_materials(entity) {
                let sources = Materials3D::resolved(Some(&self.materials), &material).sources();
                sources.into_iter().for_each(|(source, kind)| self.want_source(source, kind));
            }
            for opening in entity.components::<crate::components3d::Opening3D>().filter(|o| !o.model.is_empty()) {
                self.models.insert((opening.model.clone(), None, false));
            }
            let breaks = pieces_of(world, id).map(|pieces| MeshSource::Pieces(Arc::new(pieces)));
            self.blocks.extend(breaks.filter(|source| !self.blocks.contains(source)));
            for breaks in entity.components::<Breakable3D>() {
                self.want(&breaks.interior, TextureKind::Color);
            }
            for material in entity.components::<Material3D>() {
                let sources = Materials3D::resolved(Some(&self.materials), material).sources();
                sources.into_iter().for_each(|(source, kind)| self.want_source(source, kind));
            }
            for growth in entity.components::<Growth3D>() {
                let plants = (0..growth.plants.len()).filter_map(|number| growth.plant(number));
                self.models.extend(plants.map(|plant| (plant.asset.clone(), plant.mesh().plant(), false)));
                let from = Material3D { material: growth.material.clone(), ..Material3D::default() };
                let sources = Materials3D::resolved(Some(&self.materials), &from).sources();
                sources.into_iter().for_each(|(source, kind)| self.want_source(source, kind));
            }
            for emitter in entity.components::<ParticleEmitter3D>() {
                self.want(&emitter.asset, TextureKind::Color);
            }
            self.looks.extend(look_files(entity));
            for ground in entity.components::<Terrain3D>() {
                self.want(&ground.mask, TextureKind::Data);
                self.masks.insert(ground.mask.clone());
                if !ground.heights.is_empty() { self.terrain_deltas.insert(ground.heights.clone()); }
                self.terrains.extend(ground.look_for(entity).filter(|look| !self.terrains.contains(look)));
            }
            self.terrain_deltas.extend(entity.components::<TerrainEditLayer3D>()
                .filter(|layer| !layer.heights.is_empty()).map(|layer| layer.heights.clone()));
            for layer in entity.components::<TerrainLayer3D>() {
                let maps = [
                    (layer.map(&layer.base_color_map), TextureKind::Color),
                    (layer.map(&layer.normal_map), TextureKind::Normal),
                    (layer.surface_map(), TextureKind::Data),
                ];
                maps.into_iter().filter_map(|(source, kind)| Some((source?, kind))).for_each(|(source, kind)| self.want_source(source, kind));
            }
        }
    }
}

/// The files there are of light with these names, and what a game writes down about each.
pub(super) fn files_of_light(root: &Path, names: &[[Vec<u8>; 2]]) -> Vec<(PackedLight, PathBuf)> {
    let cache = LightCache::new(root);
    let files = names.iter().flatten().filter_map(|name| Some((name, cache.found(name)?)));
    files
        .map(|(name, path)| {
            let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let size = path.metadata().map_or(0, |about| about.len());
            (PackedLight { name: name.clone(), file, size }, path)
        })
        .collect()
}

impl CookedGame {
    /// Takes along what [`finish_light`](super::finish_light) has found.
    pub fn take_light(&mut self, light: &FinishedLight) {
        let mut index = PackedIndex::parse(&self.index.1);
        self.add_light(light.found.clone(), &mut index);
        self.index.1 = index.to_json();
    }

    fn add_light(&mut self, found: Vec<(PackedLight, PathBuf)>, index: &mut PackedIndex) {
        for (light, path) in found {
            self.files.insert(format!("{CACHE_DIRECTORY}/{}", light.file), path);
            index.add_light(light);
        }
    }
}

fn is_3d(text: &str) -> bool {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("//"));
    line.is_some_and(|line| matches!(line.split_whitespace().collect::<Vec<_>>()[..], ["scene" | "prefab", "3d", ..]))
}

/// Waits for one request. `None` if `go_on` says no.
fn wait<T>(
    ask: impl Fn() -> Option<CookState<T>>,
    go_on: &mut dyn FnMut() -> bool,
) -> Option<Result<T, String>> {
    loop {
        match ask() {
            Some(CookState::Ready(done)) => return Some(Ok(done)),
            Some(CookState::Failed(why)) => return Some(Err(why.to_string())),
            None => return Some(Err("unloaded".into())),
            Some(CookState::Waiting | CookState::Cooking { .. }) => {}
        }
        if !go_on() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Cooks what the 3D scenes and prefabs among `documents`, which are places in the project of `service`, show. Also
/// what is switched off in them, since a script may switch it on. What only a script names isn't found. A preset of the
/// environment among them brings its table of colors.
///
/// `progress` hears how many of how many are done, again and again, and stops everything with `false`. Then the
/// answer is `None`. Call it on a thread that may take its time.
pub fn cook_game(
    documents: &[String],
    service: &mut CookService,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Option<CookedGame> {
    let mut game = CookedGame::default();
    let root = service.root().to_owned();
    let mut wanted = read_documents(&root, documents, &mut game.problems);
    // Without it every player would wait some minutes for the light. A volume whose light nobody has seen yet has no file.
    let mut index = PackedIndex::new();
    game.add_light(files_of_light(&root, &wanted.light), &mut index);
    for (kind, path) in &wanted.looks {
        let file = root.join(path.as_str());
        match std::fs::read(&file).map_err(|why| why.to_string()).and_then(|bytes| LookFile::read(&bytes, *kind)) {
            Ok(_) => {
                game.files.insert(format!("{CACHE_DIRECTORY}/{}", crate::assets3d::shipped_look(path)), file);
                game.replaced.insert(path.as_str().to_owned());
            }
            Err(why) => game.problems.push(format!("{}: {why}", path.as_str())),
        }
    }
    let (ground, bases) = pack_terrains(&root, wanted.terrains, wanted.terrain_deltas, &wanted.sites, &mut game, &mut index);
    for mut world in wanted.paths {
        let mut heights = TerrainHeights3D::default();
        for folder in heights.wanted(&world) {
            if let Some(base) = bases.get(&folder) {
                heights.sculpt(&folder, base, None);
            }
        }
        heights.dig(&world);
        world.resources.insert(heights);
        show_path_geometry(&mut world);
        for (_, section) in world.query::<crate::components3d::sections::MadeSection3D>() {
            let mesh = MeshSource::Made(section.recipe.clone());
            if !wanted.blocks.contains(&mesh) {
                wanted.blocks.push(mesh);
            }
        }
    }
    let models = wanted.models.into_iter().map(|(path, plant, plant_sky)| {
        (MeshSource::File(path), CookOptions { plant, plant_sky, ..CookOptions::default() })
    });
    let meshes: Vec<(MeshSource, CookOptions, CookTicket)> = models
        .chain(wanted.blocks.into_iter().chain(ground).map(|block| (block, CookOptions::default())))
        .map(|(source, options)| {
            let ticket = service.request(source.clone(), options.clone());
            (source, options, ticket)
        })
        .collect();
    let named: Vec<_> = wanted
        .textures
        .into_iter()
        .map(|(source, kind)| (service.request_texture(source.clone(), kind), source, kind))
        .collect();

    let mut pictures: BTreeMap<String, TextureFile> = BTreeMap::new();
    let mut keep = |texture: &TextureFile| _ = pictures.insert(texture.id.to_string(), texture.clone());
    // The pictures get their last form at the end, which counts as one more for each step here.
    let all = meshes.len() + named.len();
    let mut done = 0;
    for (source, options, ticket) in meshes {
        let mut ticket = ticket;
        let mut answer = wait(|| service.state(ticket), &mut || progress(done, all))?;
        if let Ok(cooked) = &answer
            && !has_whole_pages(&*cooked.mesh)
        {
            // It is cooked again by now, or can't be. The new one may be in another cache.
            service.release(ticket);
            ticket = service.request(source.clone(), options.clone());
            answer = wait(|| service.state(ticket), &mut || progress(done, all))?;
        }
        match answer {
            Ok(cooked) => {
                let name = cooked.file.file_name().unwrap_or_default().to_string_lossy();
                game.files.insert(format!("{CACHE_DIRECTORY}/{name}"), cooked.file.clone());
                cooked.textures.iter().for_each(&mut keep);
                index.add_mesh(&source, &options, &cooked);
                if let MeshSource::File(path) = &source {
                    if path.split().1.is_none()
                        && let Ok(outline) = service.outline(path)
                    {
                        index.add_outline(path, &outline);
                    }
                    // The game still reads a prefab.
                    if !path.is_in_prefab() {
                        game.replaced.insert(path.file().to_owned());
                    }
                }
            }
            Err(why) => game.problems.push(why),
        }
        service.release(ticket);
        done += 1;
        if !progress(done, all) {
            return None;
        }
    }
    for (ticket, source, kind) in named {
        match wait(|| service.texture_state(ticket), &mut || progress(done, all))? {
            Ok(texture) => {
                keep(&texture);
                index.add_texture(&source, kind, &texture);
                if let TextureSource::File(path) = &source {
                    if wanted.masks.contains(path) {
                        let file = format!("{CACHE_DIRECTORY}/{}", crate::assets3d::shipped_mask(path));
                        game.files.insert(file, root.join(path.as_str()));
                    }
                    game.replaced.insert(path.as_str().to_owned());
                }
                if matches!(source, TextureSource::Heights { .. } | TextureSource::Orm { .. } | TextureSource::Slopes(_) | TextureSource::Wear { .. }) {
                    let used = source.files().into_iter().filter(|path| !path.is_empty());
                    game.replaced.extend(used.map(|path| path.as_str().to_owned()));
                }
            }
            Err(why) => game.problems.push(why),
        }
        service.release(ticket);
        done += 1;
        if !progress(done, all) {
            return None;
        }
    }
    // One part of a model may have failed, and then all of the model has to come along.
    let failed = std::mem::take(&mut game.replaced).into_iter().filter(|path| {
        !game.problems.iter().any(|problem| problem.contains(path.as_str()))
    });
    game.replaced = failed.collect();

    let pictures: Vec<TextureFile> = pictures.into_values().collect();
    finish_pictures(&pictures, service.work().most_at_once(), &mut || progress(all, all))?;
    for picture in &pictures {
        // Where the disk was full the picture itself does as well. Then the blocks may only have the small levels.
        let file = picture.finished_blocks().unwrap_or_else(|| picture.file.clone());
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        game.files.insert(format!("{CACHE_DIRECTORY}/{name}"), file.clone());
    }
    game.index = (format!("{CACHE_DIRECTORY}/{PACKED_INDEX}"), index.to_json());
    Some(game)
}

/// Takes along the heights of terrains, and gives all their pieces to be cooked: as they were sculpted, which is what a script sees
/// that takes a river away, and with the rivers and roads of each scene. A browser asks for them by their heights and can't cook any.
fn pack_terrains(
    root: &Path,
    terrains: Vec<TerrainLook>,
    mut folders: BTreeSet<AssetPath>,
    sites: &BTreeMap<AssetPath, Vec<Site>>,
    game: &mut CookedGame,
    index: &mut PackedIndex,
) -> (Vec<MeshSource>, BTreeMap<AssetPath, Heights>) {
    let mut pieces = vec![];
    let mut bases = BTreeMap::new();
    folders.extend(terrains.iter().filter(|look| look.stack.is_none()).map(|look| look.path.clone()));
    folders.extend(terrains.iter().filter_map(|look| look.stack.as_ref()).flat_map(|stack| stack.paths().cloned()));
    for path in folders {
        let mut heights = Heights::default();
        let files = std::fs::read_dir(root.join(path.as_str())).into_iter().flatten().flatten();
        let mut tiles = vec![];
        for (tile, file) in files.filter_map(|file| Some((tile_of_name(file.file_name().to_str()?)?, file.path()))) {
            let name = format!("{}/{}", path.as_str(), tile_name(tile));
            match std::fs::read(&file).map_err(|why| why.to_string()).and_then(|bytes| read_tile(&bytes).map_err(|why| why.to_string())) {
                Ok(read) => {
                    heights.put_tile(tile, read);
                    tiles.push(tile);
                    game.files.insert(format!("{CACHE_DIRECTORY}/{}", crate::assets3d::shipped_tile(&path, tile)), file);
                    game.replaced.insert(name);
                }
                Err(why) => game.problems.push(format!("{name}: {why}")),
            }
        }
        // In the same order wherever the disk had them, so that the same project is the same game.
        tiles.sort_unstable_by_key(|tile| tile.to_array());
        index.add_terrain(&path, tiles);
        bases.insert(path, heights);
    }
    for look in terrains {
        let heights = match &look.stack {
            Some(stack) => stack.compose(look.cell, |path| bases.get(path)),
            None => bases.get(&look.path).map(|base| base.clone().with_cell(look.cell)),
        };
        let Some(heights) = heights else { continue };
        pieces.extend(look.pieces().map(|piece| MeshSource::Terrain(heights.part(Area::of_piece(piece)))));
        for site in sites.get(&look.path).into_iter().flatten() {
            let beds = site.beds(&heights);
            let mut dug = heights.clone();
            beds.dig(&mut dug);
            for piece in look.changed(Some(beds.area())) {
                let piece = MeshSource::Terrain(dug.part(Area::of_piece(piece)));
                if !pieces.contains(&piece) {
                    pieces.push(piece);
                }
            }
        }
    }
    (pieces, bases)
}

/// Whether the file of a mesh is all right, so that no game gets a page that can't be drawn. Has it cooked again if not.
fn has_whole_pages(mesh: &dyn MeshAsset) -> bool {
    let mut block = vec![0; PAGE_BYTES];
    let mut whole = true;
    for (page, record) in (0..).zip(mesh.pages()) {
        if !mesh.read_page(page, &mut block).is_ok_and(|()| hash_matches(record, &block)) {
            whole = false;
            mesh.mend_page(page, &mut block);
        }
    }
    whole
}

/// Makes the blocks a graphics card reads for all pictures, on so many threads.
fn finish_pictures(pictures: &[TextureFile], threads: usize, go_on: &mut dyn FnMut() -> bool) -> Option<()> {
    if !HAS_BC7 {
        return Some(());
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let work = || {
            crate::assets3d::step_back();
            while let Some(picture) = pictures.get(next.fetch_add(1, Ordering::Relaxed)) {
                if let Err(why) = picture.load_bc7() {
                    crate::core::log_warning!("{} stays as it is: {why}", picture.name);
                }
            }
        };
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        while workers.iter().any(|worker| !worker.is_finished()) {
            if !go_on() {
                next.store(pictures.len(), Ordering::Relaxed);
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Some(())
    })
}

/// Hands over what stands in each 3D scene and prefab, or why it can't be read.
pub(super) fn each_document(root: &Path, documents: &[String], mut hears: impl FnMut(&str, Result<World, String>)) {
    let store = ContentStore::new(Arc::new(DiskSource::with_root(root)));
    let assets = Assets2D::new(Arc::new(store));
    let mut registry = Registry::standard();
    registry.set_layers(project_layers(&assets.text("project.hor").unwrap_or_default()));
    for path in documents {
        let Ok(text) = assets.text(path) else { continue };
        if !is_3d(&text) {
            continue;
        }
        let scope = SceneAssets::new(&assets, path);
        let mut world = World::new();
        // What the engine doesn't know in it, such as the scripts, shows nothing.
        let read = if is_prefab(path) {
            scope.prefab_spec(path).map(|prefab| {
                _ = prefab.instantiate_with(&mut world, None, &registry, &PrefabOverrides::default(), Some(&scope));
            })
        } else {
            scope.scene_spec(path).map(|scene| _ = scene.apply_with(&mut world, &registry, Some(&scope)))
        };
        hears(path, read.map(|()| world).map_err(|why| why.to_string()));
    }
}

pub(super) fn is_prefab(path: &str) -> bool {
    path.ends_with(".prefab.hor")
}

fn read_documents(root: &Path, documents: &[String], problems: &mut Vec<String>) -> Wanted {
    let (mut wanted, light) = (Wanted::default(), LightCache::new(root));
    for path in documents.iter().filter(|path| path.ends_with(".environment.hor")) {
        // One that builds on another has the table of that one too, which is a document of its own here.
        let read = std::fs::read_to_string(root.join(path)).map_err(|why| why.to_string());
        match read.and_then(|text| read_preset(PresetKind::Environment, &text).map_err(|why| why.to_string())) {
            Ok(preset) => {
                if let Some(Value::String(table)) = FieldSet3D::new(&preset.fields).get("grading.lut")
                    && !table.is_empty()
                {
                    wanted.looks.insert((LookKind::Table, AssetPath::new(table)));
                }
            }
            Err(why) => problems.push(format!("{path}: {why}")),
        }
    }
    wanted.read_files(root, documents, problems);
    each_document(root, documents, |path, world| match world {
        Ok(world) => {
            wanted.read(path, &world);
            for (id, _) in world.iter() {
                if let Some(why) = crate::components3d::cut_problem(root, &world, id) {
                    problems.push(format!("{path}: {why}"));
                }
            }
            if !is_prefab(path) {
                wanted.light.extend(light_names(&Extractor3D::default().extract(&world, 1.0, &[]), &light));
            }
            if has_path_geometry(&world) {
                wanted.paths.push(world);
            }
        }
        Err(why) => problems.push(why),
    });
    wanted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets3d::MeshSource;
    use crate::components3d::{Environment3D, EnvironmentGrading3D, EnvironmentPresets3D, GroundPart3D, LookFiles3D};
    use crate::core::threading::WorkScheduler;
    use crate::render3d::nanite::PlantKind;
    use crate::render3d::nanite::gpu::CLUSTER_SWAYS;
    use crate::render3d::{KeptLight, LightStore};
    use crate::terrain::{TILE, write_tile};
    use glam::IVec2;

    const SCENE: &str = r#"scene 3d
entity Hall {
  entity Floor { PrototypeBlock3D block { shape: box, size: (9, 1, 9) } },
  entity Wall {
    PrototypeBlock3D block { shape: box, size: (4, 3, 0.2) },
    entity Door { position: (0.5, -0.5, 0), PrototypeBlock3D block { size: (1, 2, 1), csg: subtract } }
  },
  entity Chair {
    enabled: false,
    Mesh3D mesh { asset: "models/chair.obj" },
    Material3D wood { maps: { base_color: "models/wood.png" } }
  },
  entity Bush { Mesh3D mesh { asset: "models/chair.obj", wind: bush, sway: 1.5 } },
  entity Lamp { position: (1, 2, 1), OmniLight3D light { range: 5 } },
  entity Yard {
    PrototypeBlock3D block { shape: box, size: (9, 1, 9) },
    Terrain3D ground { mask: "models/mask.png", size: (9, 9) },
    TerrainLayer3D earth { height_map: "models/wood.png" },
    TerrainLayer3D grass { paint: green, base_color_map: "models/wood.png" }
  },
  entity Sky { Environment3D sky { grading: { lut: "looks/warm.cube" } } },
  entity Light { LightProbeVolume3D probes { size: (9, 3, 9) } },
  entity Dark { position: (40, 0, 0), LightProbeVolume3D probes { size: (9, 3, 9) } }
}
"#;
    const CHAIR: &str = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1\n\
        f 4 3 2 1\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("horizon-pack3d-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn publishing_cooks_road_and_cable_sections_without_model_files() {
        let project = Folder::new("road-project");
        let documents = ["Road.scene.hor".to_owned()];
        std::fs::write(project.path().join(&documents[0]), r#"
scene 3d
entity TestRoad {
    Path3D path { points: [(0, 0, 0), (18, 0, 2), (40, 0, 0)] },
    Road3D road { surface: "asphalt.material.hor" },
    Tube3D cable { radius: 0.04, height: 4, sag: 0.05, collision: false },
}
"#.trim_start()).unwrap();
        let mut service = CookService::new(project.path(), WorkScheduler::new(2));
        let game = cook_game(&documents, &mut service, &mut |_, _| true).unwrap();
        assert!(game.problems.is_empty(), "{:?}", game.problems);
        let index: serde_json::Value = serde_json::from_slice(&game.index.1).unwrap();
        let generated = index["generated"].as_object().unwrap();
        assert_eq!(generated.len(), 2);
        for entry in generated.values() {
            let mesh = entry["mesh"].as_str().unwrap();
            assert!(game.files.contains_key(&format!("{CACHE_DIRECTORY}/{mesh}.hmesh")));
        }
    }

    /// In a program of its own, since other tests open files as well.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_game_that_is_cooked_leaves_no_file_open() {
        const CHILD: &str = "HORIZON_TEST_COOKED_FILES";
        const MODELS: usize = 60;
        if std::env::var_os(CHILD).is_none() {
            let name = "scene3d::pack::tests::a_game_that_is_cooked_leaves_no_file_open";
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            let run = child.args([name, "--exact", "--nocapture"]).env(CHILD, "1").output().unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&run.stderr));
            return;
        }
        let project = Folder::new("many-models");
        let mut scene = "scene 3d\n".to_owned();
        for at in 1..=MODELS {
            scene += &format!("entity Part{at} {{ Mesh3D mesh {{ asset: \"{at}.obj\" }} }}\n");
        }
        let documents = ["Many.scene.hor".to_owned()];
        std::fs::write(project.path().join(&documents[0]), scene).unwrap();
        let open = || std::fs::read_dir(if cfg!(target_os = "linux") { "/proc/self/fd" } else { "/dev/fd" }).unwrap().count();
        let before = open();
        for (round, is_stopped) in [false, false, true, true].into_iter().enumerate() {
            // Other models each time, so that the cache has none of them.
            for at in 1..=MODELS {
                let text = format!("v 0 0 0\nv {at} 0 0\nv 0 {} 0\nf 1 2 3\n", round + 2);
                std::fs::write(project.path().join(format!("{at}.obj")), text).unwrap();
            }
            let mut service = CookService::new(project.path(), WorkScheduler::new(3));
            // A stop finds some models done, some being cooked and the others waiting.
            match cook_game(&documents, &mut service, &mut |done, _| !is_stopped || done < MODELS / 4) {
                Some(game) => {
                    assert!(!is_stopped && game.problems.is_empty() && game.files.len() >= MODELS, "{:?}", game.problems);
                }
                None => assert!(is_stopped),
            }
            drop(service);
            // The last worker may still be on its way out.
            let began = std::time::Instant::now();
            while open() > before + MODELS / 10 {
                assert!(began.elapsed().as_secs() < 10, "round {round}: {} files are open, {before} were before", open());
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[test]
    fn publishing_cooks_only_the_referenced_block_shape() {
        let project = Folder::new("edited-block");
        let shapes = project.path().join("Blocks.scene.hor.shapes");
        std::fs::create_dir_all(&shapes).unwrap();
        let mesh = crate::blockout3d::BlockSpec::default().mesh();
        let polygon = horizon_build::PolygonMesh::from_triangles(&mesh).unwrap();
        std::fs::write(shapes.join("used.block.json"), serde_json::to_vec(&polygon).unwrap()).unwrap();
        std::fs::write(shapes.join("old.block.json"), "a shape that is no longer used").unwrap();
        let document = "Blocks.scene.hor";
        std::fs::write(project.path().join(document), r#"scene 3d
entity Block {
    BlockMesh3D shape { mesh: "Blocks.scene.hor.shapes/used.block.json" },
}
"#).unwrap();
        let mut service = CookService::new(project.path(), WorkScheduler::new(2));
        let game = cook_game(&[document.into()], &mut service, &mut |_, _| true).unwrap();
        assert!(game.problems.is_empty(), "{:?}", game.problems);
        let index: serde_json::Value = serde_json::from_slice(&game.index.1).unwrap();
        let generated = index["generated"].as_object().unwrap();
        assert_eq!(generated.len(), 1);
        let ready = generated.values().next().unwrap()["mesh"].as_str().unwrap();
        assert!(game.files.contains_key(&format!("{CACHE_DIRECTORY}/{ready}.hmesh")));
        assert!(!game.files.keys().any(|file| file.ends_with("old.block.json")));
    }

    #[test]
    fn publishing_reports_a_cut_that_has_not_been_applied() {
        let project = Folder::new("unapplied-cut");
        let document = "Wall.scene.hor";
        std::fs::write(project.path().join(document), r#"scene 3d
entity Wall {
    PrototypeBlock3D block { size: (4, 3, 0.3) },
    Cut3D corner { center: (1.9, 1.4, 0) },
}
"#).unwrap();
        let mut problems = Vec::new();
        read_documents(project.path(), &[document.to_owned()], &mut problems);
        assert_eq!(
            problems,
            ["Wall.scene.hor: the cuts of `Wall` aren't applied. Apply them, or remove the `Cut3D`"],
        );
    }

    #[test]
    fn a_finished_game_shows_its_models_without_having_them() {
        let project = Folder::new("project");
        let place = |path: &str| project.path().join(path);
        for folder in ["scenes", "models", "looks", "environments"] {
            std::fs::create_dir(place(folder)).unwrap();
        }
        std::fs::write(place("scenes/Hall.scene.hor"), SCENE).unwrap();
        std::fs::write(place("models/chair.obj"), CHAIR).unwrap();
        std::fs::write(place("looks/warm.cube"), "LUT_1D_SIZE 2\n0.1 0 0\n1 1 0.8\n").unwrap();
        // Only a preset names this one, for a volume or for a script.
        std::fs::write(place("looks/cold.cube"), "LUT_1D_SIZE 2\n0 0 0.1\n0.8 1 1\n").unwrap();
        let cellar = "environment Cellar { grading: { lut: \"looks/cold.cube\" } }\n";
        std::fs::write(place("environments/cellar.environment.hor"), cellar).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 90, 30, 255])).save(place("models/wood.png")).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 255, 0, 255])).save(place("models/mask.png")).unwrap();
        let mut service = CookService::new(project.path(), WorkScheduler::new(2));
        let documents = ["scenes/Hall.scene.hor".to_owned(), "environments/cellar.environment.hor".to_owned()];
        assert!(cook_game(&documents, &mut service, &mut |_, _| false).is_none(), "it can be stopped");
        // Somebody has seen the light of one volume, and nobody that of the other.
        let light = read_documents(project.path(), &documents, &mut vec![]).light;
        assert_eq!(light.len(), 2);
        service.light().unwrap().save(&light[0][0], vec![7]);
        let game = cook_game(&documents, &mut service, &mut |_, _| true).unwrap();
        assert_eq!(game.problems, Vec::<String>::new());
        assert_eq!(game.replaced.iter().collect::<Vec<_>>(), ["looks/cold.cube", "looks/warm.cube", "models/chair.obj", "models/mask.png", "models/wood.png"]);

        // The computer of a player has only what the game brought.
        let player = Folder::new("player");
        let (mut pack, mut places) = (b"all of it is one file".to_vec(), vec![]);
        let files = game.files.iter().map(|(place, file)| (place.as_str(), std::fs::read(file).unwrap()));
        for (place, bytes) in files.chain([(game.index.0.as_str(), game.index.1.clone())]) {
            places.push((place, pack.len() as u64, bytes.len() as u64));
            pack.extend(bytes);
        }
        let file = player.path().join("game.hpak");
        std::fs::write(&file, pack).unwrap();
        crate::assets3d::ship(player.path(), &file, places);
        let mut service = CookService::new(player.path(), WorkScheduler::new(2));
        let kept = service.light().unwrap();
        assert_eq!([0, 1].map(|at| kept.load(&light[at][0])), [KeptLight::There(vec![7]), KeptLight::Missing]);
        let list = PackedIndex::parse(&game.index.1);
        let [there] = list.light() else { panic!("one light, not {}", list.light().len()) };
        let path = &game.files[&format!("{CACHE_DIRECTORY}/{}", there.file)];
        assert_eq!((&there.name, there.size), (&light[0][0], path.metadata().unwrap().len()));

        // Light that is found after the models were cooked. A browser asks the list for it.
        LightCache::new(project.path()).save(&light[1][0], vec![8]);
        let mut game = game;
        game.take_light(&FinishedLight { found: files_of_light(project.path(), &light), unlit: vec![] });
        let list = PackedIndex::parse(&game.index.1);
        assert_eq!(list.light().iter().map(|light| &light.name).collect::<Vec<_>>(), [&light[0][0], &light[1][0]]);
        assert!(list.light().iter().all(|light| game.files.contains_key(&format!("{CACHE_DIRECTORY}/{}", light.file))));
        assert_eq!(game.index.1.len(), PackedIndex::to_json(&list).len());
        let chair = AssetPath::new("models/chair.obj");
        let mesh = service.request(MeshSource::File(chair.clone()), CookOptions::default());
        let mesh = wait(|| service.state(mesh), &mut || true).unwrap().unwrap();
        assert!(!mesh.collision.indices.is_empty());
        // The same model for the wind is another mesh, and a wind that no scene has gets what there is.
        let mut windy = |kind, sway| {
            let options = CookOptions { plant: PlantSway::new(kind, sway), ..CookOptions::default() };
            let ticket = service.request(MeshSource::File(chair.clone()), options);
            let cooked = wait(|| service.state(ticket), &mut || true).unwrap().unwrap();
            (cooked.id, cooked.mesh.header().flags & CLUSTER_SWAYS != 0)
        };
        let bush = windy(PlantKind::Bush, 1.5);
        assert!(bush.1 && bush.0 != mesh.id);
        assert_eq!(windy(PlantKind::Bush, 1.0), bush, "rather too far than not at all");
        assert_eq!(windy(PlantKind::Tree, 1.0), (mesh.id, false));
        let wood = TextureSource::File(AssetPath::new("models/wood.png"));
        let wood = service.request_texture(wood, TextureKind::Color);
        let wood = wait(|| service.texture_state(wood), &mut || true).unwrap().unwrap();
        assert!(!wood.load_bc7().unwrap().mips.is_empty());
        let heights = TerrainLayer3D { height_map: AssetPath::new("models/wood.png"), ..Default::default() }.surface_map();
        let heights = service.request_texture(heights.unwrap(), TextureKind::Data);
        assert!(wait(|| service.texture_state(heights), &mut || true).unwrap().is_ok());
        // Who stands on the ground learns on what, though the picture itself didn't come along.
        let mut world = World::new();
        let yard = world.spawn("Yard");
        world.add(yard, Terrain3D { mask: AssetPath::new("models/mask.png"), ..Default::default() });
        world.add(yard, TerrainLayer3D { paint: GroundPart3D::Green, ..Default::default() });
        let warm = AssetPath::new("looks/warm.cube");
        world.add(yard, Environment3D { grading: EnvironmentGrading3D { lut: warm.clone(), ..Default::default() }, ..Default::default() });
        let cold = AssetPath::new("looks/cold.cube");
        let cellar = FieldSet3D { fields: vec![("grading.lut".into(), Value::String(cold.as_str().into()))] };
        world.resources.insert(EnvironmentPresets3D::new([(AssetPath::new("environments/cellar.environment.hor"), cellar)]));
        let started = std::time::Instant::now();
        let under = loop {
            service.provide_collisions(&mut world);
            let tables = world.resources.get::<LookFiles3D>();
            let table = tables.filter(|files| files.table(&cold).is_some()).and_then(|files| files.table(&warm));
            if let (Some(under), Some(table)) = (Terrain3D::under(&world, yard, glam::Vec3::X), table) {
                let ends = [glam::Vec3::ZERO, glam::Vec3::ONE].map(|shown| table.at(shown).to_array());
                assert_eq!(ends, [[0.1, 0.0, 0.0], [1.0, 1.0, 0.8]]);
                break under;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "the mask or the table isn't there");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(under.part, GroundPart3D::Green);
        let mut floor = Wanted::default();
        let text = &documents[..];
        floor.blocks.extend(read_documents(project.path(), text, &mut vec![]).blocks);
        assert_eq!(floor.blocks.len(), 2);
        for mut block in floor.blocks {
            if let MeshSource::Cut(wall) = &mut block {
                // As another processor may work it out. It is another mesh, and only the list knows that it is as good.
                wall.parts[0].transform.translation.x += 5e-5;
            }
            let block = service.request(block, CookOptions::default());
            assert!(wait(|| service.state(block), &mut || true).unwrap().is_ok());
        }
        let stats = service.stats();
        assert_eq!((stats.imported, stats.meshes_cooked, stats.textures_cooked), (0, 0, 0), "nothing was cooked again");
        let there: Vec<_> = std::fs::read_dir(player.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(there, ["game.hpak"], "and nothing was copied out of it");
    }

    const VALE: &str = r#"scene 3d
entity Land {
  rotation: (0, 20, 0),
  Terrain3D ground { heights: "terrain/Vale", size: (128, 128), cell: 0.5 },
  TerrainEditLayer3D rise { heights: "terrain/Rise", strength: 0.5 },
  TerrainEditLayer3D off { heights: "terrain/Off", enabled: false },
  TerrainEditLayer3D zero { heights: "terrain/Zero", strength: 0 }
}
entity Valley {
  position: (3, 0, -2), rotation: (0, 37, 4),
  entity Brook {
    rotation: (0, -11, 0),
    Path3D way { points: [(-40, 1.9, 3), (-10, 1.8, -4), (12, 1.2, 5), (38, 1, 0)], width: 4 },
    River3D water { CARVES }
  }
}
"#;

    /// In a browser nobody can cook the ground, so all that a scene shows has to be there. The beds of its rivers are dug while it runs, and
    /// a game without them had holes where its rivers were.
    #[test]
    fn a_finished_game_has_the_ground_with_the_beds_of_its_rivers() {
        let project = Folder::new("vale");
        for folder in ["scenes", "terrain", "terrain/Vale", "terrain/Rise", "terrain/Off", "terrain/Zero"] {
            std::fs::create_dir(project.path().join(folder)).unwrap();
        }
        let hills: Vec<f32> = (0..TILE * TILE).map(|at| 2.0 + ((at % TILE) as f32 * 0.05).sin() * ((at / TILE) as f32 * 0.07).cos()).collect();
        let rise = write_tile(&vec![4.0; (TILE * TILE) as usize]).unwrap();
        for tile in [IVec2::NEG_ONE, IVec2::new(0, -1), IVec2::new(-1, 0), IVec2::ZERO] {
            std::fs::write(project.path().join("terrain/Vale").join(tile_name(tile)), write_tile(&hills).unwrap()).unwrap();
            std::fs::write(project.path().join("terrain/Rise").join(tile_name(tile)), &rise).unwrap();
        }
        std::fs::write(project.path().join("terrain/Off").join(tile_name(IVec2::ZERO)), &rise).unwrap();
        std::fs::write(project.path().join("terrain/Zero").join(tile_name(IVec2::ZERO)), &rise).unwrap();
        let documents = ["scenes/Dug.scene.hor", "scenes/Flat.scene.hor"].map(str::to_owned);
        for (path, carves) in documents.iter().zip(["", "carves_terrain: false"]) {
            std::fs::write(project.path().join(path), VALE.replace("CARVES", carves)).unwrap();
        }
        let game = cook_game(&documents, &mut CookService::new(project.path(), WorkScheduler::new(4)), &mut |_, _| true).unwrap();
        assert_eq!(game.problems, Vec::<String>::new());
        for path in ["terrain/Off", "terrain/Zero"] {
            assert!(game.replaced.contains(&format!("{path}/{}", tile_name(IVec2::ZERO))));
        }

        let player = Folder::new("walker");
        let (mut pack, mut places) = (vec![0; 8], vec![]);
        let files = game.files.iter().map(|(place, file)| (place.as_str(), std::fs::read(file).unwrap()));
        for (place, bytes) in files.chain([(game.index.0.as_str(), game.index.1.clone())]) {
            places.push((place, pack.len() as u64, bytes.len() as u64));
            pack.extend(bytes);
        }
        let file = player.path().join("game.hpak");
        std::fs::write(&file, pack).unwrap();
        crate::assets3d::ship(player.path(), &file, places);
        let mut service = CookService::new(player.path(), WorkScheduler::new(2));
        let mut shown: Vec<Vec<MeshSource>> = vec![];
        each_document(project.path(), &documents, |path, world| {
            let mut world = world.unwrap();
            world.fixed_update(1.0 / 60.0);
            let ground = world.find("Land").unwrap();
            let terrain = world.get::<Terrain3D>(ground).unwrap().clone();
            let started = std::time::Instant::now();
            let heights = loop {
                service.provide_collisions(&mut world);
                if let Some(heights) = Terrain3D::heights_of(&world, ground) {
                    break heights;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "the heights of {path} aren't there");
                std::thread::sleep(Duration::from_millis(2));
            };
            let authored = Terrain3D::sculpted_of(&world, ground).unwrap();
            assert_eq!(authored.height_at(glam::Vec2::ZERO), 4.0);
            // As another processor may work them out.
            let mut nearly = heights.clone();
            let (area, mut all) = (terrain.area().unwrap(), vec![]);
            heights.read(area, &mut all);
            all.iter_mut().for_each(|height| *height = height.next_up());
            nearly.write(area, &all);
            for heights in [heights, nearly] {
                let pieces: Vec<_> = terrain.look().unwrap().pieces().map(|piece| MeshSource::Terrain(heights.part(Area::of_piece(piece)))).collect();
                for piece in &pieces {
                    let ticket = service.request(piece.clone(), CookOptions::default());
                    assert!(wait(|| service.state(ticket), &mut || true).unwrap().is_ok());
                }
                assert_eq!(service.stats().meshes_cooked, 0, "a piece of {path} isn't in the game");
                shown.push(pieces);
            }
            let layer = |path: &str| world.entity(ground).unwrap().component_ids().find(|&id| {
                world.component::<TerrainEditLayer3D>(id).is_some_and(|layer| layer.heights.as_str() == path)
            }).unwrap();
            let (off, zero) = (layer("terrain/Off"), layer("terrain/Zero"));
            assert!(world.set_enabled(off, true));
            world.component_mut::<TerrainEditLayer3D>(zero).unwrap().strength = 0.5;
            let started = std::time::Instant::now();
            loop {
                world.fixed_update(1.0 / 60.0);
                service.provide_collisions(&mut world);
                if let Some(grid) = Terrain3D::sculpted_of(&world, ground) {
                    assert_eq!(grid.height_at(glam::Vec2::ZERO), 10.0);
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "the enabled heights of {path} aren't there");
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let [dug, _, flat, _] = &shown[..] else { panic!("{} times all pieces", shown.len()) };
        assert_eq!((dug.len(), flat.len()), (16, 16));
        assert!(dug.iter().zip(flat).filter(|(dug, flat)| dug != flat).count() > 3, "the river digs nothing, so this test says nothing");
    }
}
