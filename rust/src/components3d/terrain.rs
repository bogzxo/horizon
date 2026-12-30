//! The heights of a [`Terrain3D`]: they come from the files in a folder, an editor changes them while somebody sculpts, and
//! bodies stand on them.

use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use blake3::Hasher;
use glam::{Affine3, IVec2, Vec2, Vec3};

use super::beds::{Beds, Digger, ground};
use super::holes::{Opening, TerrainHole3D};
use super::roads::{Grader, Road3D, Strip};
use super::{AssetPath, GroundMasks3D, MAX_TERRAIN_EDIT_LAYERS, Terrain3D, TerrainEditLayer3D};
use crate::nature::{Path3D, River3D, Water3D, Waters};
use crate::physics3d::{Physics3D, ShapeData, ShapeKey, TerrainCollider3D};
use crate::scene::{ComponentId, Entity, EntityId, SeenChanges, World};
use crate::terrain::{Area, Heights, PIECE};

/// Changes that a terrain remembers. Who has missed more looks at all of it.
const CHANGES: usize = 64;
/// So many shapes of ground that nobody stands on any more stay for a while. Taking one out makes everybody look whether
/// theirs is still there, so many go at once.
const LEFT: usize = 512;

/// The heights of every terrain of a world, by the folder that a [`Terrain3D`] names.
#[derive(Default)]
pub struct TerrainHeights3D {
    all: BTreeMap<AssetPath, Known>,
    identity: Arc<()>,
    prepared: Option<PreparedHeightLayer>,
    layered_entities: BTreeMap<usize, TerrainLook>,
    layered_seen: SeenChanges,
    mixes: BTreeMap<AssetPath, Mix>,
    /// Up to where the changes of the world are read, for the files and for the colliders.
    looked: SeenChanges,
    seen: SeenChanges,
    /// Goes up with every change of any of them.
    version: u64,
    /// The version that the colliders are made for, and [`losses`](crate::physics3d::ShapeRegistry::losses) then.
    done: (u64, u64),
    bodies: BTreeMap<EntityId, Body>,
    /// Terrains whose files aren't read yet. Nothing changes about their entities when they are, so somebody has to remember them.
    waiting: BTreeSet<EntityId>,
    left: VecDeque<ShapeKey>,
    rivers: Rivers,
    #[cfg(not(target_arch = "wasm32"))]
    streamed: Option<StreamedBody>,
    #[cfg(not(target_arch = "wasm32"))]
    characters: crate::scene::Holders<crate::physics3d::CharacterBody3D>,
    #[cfg(not(target_arch = "wasm32"))]
    moving: crate::scene::Holders<crate::physics3d::RigidBody3D>,
}

/// The current files of a terrain, for preparing the sum of an imported layer on a worker.
pub struct HeightLayerInputs {
    identity: Arc<()>,
    stack: TerrainStack,
    sources: BTreeMap<AssetPath, (u64, Heights)>,
}

/// A sum that the terrain may take up when the matching layer is attached and its source files still agree.
pub struct PreparedHeightLayer {
    identity: Arc<()>,
    path: AssetPath,
    added: AssetPath,
    stamps: BTreeMap<AssetPath, u64>,
    sum: Heights,
}

impl HeightLayerInputs {
    /// Adds an imported layer at full strength in the same order used by the renderer and the player.
    pub fn prepare(self, added: AssetPath, delta: &Heights) -> Option<PreparedHeightLayer> {
        let Self { identity, stack, sources } = self;
        let layers = stack.layers.into_iter().chain([(added.clone(), 1.0)]).collect();
        let stack = TerrainStack::new(stack.base, layers);
        let sum = stack.compose(delta.cell(), |path| {
            if *path == added { Some(delta) } else { sources.get(path).map(|(_, grid)| grid) }
        })?;
        let stamps = sources.into_iter().map(|(path, (stamp, _))| (path, stamp)).collect();
        Some(PreparedHeightLayer { identity, path: stack.key(), added, stamps, sum })
    }
}

struct Mix {
    stack: Arc<TerrainStack>,
    sources: Vec<(u64, u64)>,
}

/// The rivers and roads of a world, and where they dig.
#[derive(Default)]
struct Rivers {
    seen: SeenChanges,
    rivers: Vec<EntityId>,
    roads: Vec<EntityId>,
    holes: Vec<EntityId>,
    /// Where there are roads, which end at a lake.
    lakes: Vec<EntityId>,
    terrains: Vec<EntityId>,
    /// The slots of all of them and of what they hang on, whose changes may move a bed.
    slots: Vec<usize>,
    sites: BTreeMap<AssetPath, Site>,
    /// What the roads paint, by the mask of the terrain, if it may be something else than before.
    strips: Option<BTreeMap<AssetPath, Vec<Strip>>>,
}

/// The terrains with the heights of one folder, each with its place, and what digs in them.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Site {
    terrains: Vec<(TerrainLook, Affine3)>,
    rivers: Vec<Digger>,
    roads: Vec<Grader>,
    holes: Vec<Opening>,
}

impl Site {
    /// What they do to the heights that somebody has sculpted.
    pub fn beds(&self, base: &Heights) -> Beds {
        Beds::of(&self.terrains, (&self.rivers, &self.roads, &self.holes), base)
    }
}

#[derive(Default)]
struct Known {
    /// As the files or an editor have them.
    base: Heights,
    /// Goes up whenever `base` is another, and the one that the beds are made for.
    stamps: [u64; 2],
    beds: Beds,
    /// The same with the beds of the rivers in them. This is what everybody sees and stands on.
    heights: Heights,
    /// Whether the files were read, or an editor has given heights before that.
    is_there: bool,
    /// What the files said last.
    file: Option<Arc<Heights>>,
    /// An editor goes before the files.
    by_hand: bool,
    version: u64,
    /// All changes after this version are in `changes`.
    complete: u64,
    /// The last changes with the version they made, the oldest first.
    changes: VecDeque<(u64, Area)>,
}

/// The heights of a terrain, and what is new about them.
pub(crate) struct TerrainNow<'a> {
    pub heights: &'a Heights,
    pub version: u64,
    /// The corners that may be others since the version somebody has seen. `None` for all.
    pub changed: Option<Area>,
}

impl Known {
    fn note(&mut self, version: u64, changed: Option<Area>) {
        self.version = version;
        let Some(changed) = changed else {
            self.changes.clear();
            self.complete = version;
            return;
        };
        if self.changes.len() == CHANGES
            && let Some((version, _)) = self.changes.pop_front()
        {
            self.complete = version;
        }
        self.changes.push_back((version, changed));
    }

    /// Takes heights from the files or an editor. `changed` are the corners where they are others than those before.
    fn take(&mut self, version: u64, base: &Heights, changed: Option<Area>) {
        self.base = base.clone();
        self.stamps[0] += 1;
        self.lay();
        self.is_there = true;
        self.note(version, changed);
    }

    fn lay(&mut self) {
        self.heights = self.base.clone();
        self.beds.dig(&mut self.heights);
    }

    fn since(&self, seen: Option<u64>) -> Option<Area> {
        let seen = seen.filter(|seen| *seen >= self.complete)?;
        let missed = self.changes.iter().filter(|(version, _)| *version > seen);
        Some(missed.fold(Area::EMPTY, |all, (_, area)| all.join(area)))
    }
}

impl TerrainHeights3D {
    /// Offers a precomputed sum for the next refresh, after attaching the layer and supplying its heights.
    pub fn offer_edit_layer(&mut self, mut layer: PreparedHeightLayer) {
        if !Arc::ptr_eq(&self.identity, &layer.identity) { return; }
        let Some(added) = self.all.get(&layer.added).filter(|known| known.is_there && known.by_hand) else { return };
        layer.stamps.insert(layer.added.clone(), added.stamps[0]);
        self.prepared = Some(layer);
    }

    /// Recomputes edited terrain after an authoring tool has supplied its grids.
    pub fn refresh(world: &mut World) {
        let Some(mut heights) = world.resources.get_mut::<Self>().map(std::mem::take) else { return };
        let changed = heights.dig(world);
        heights.paint_roads(world);
        world.resources.insert(heights);
        if changed { world.note_given(); }
    }

    /// Shows these heights in place of the files in `path`, which needn't be there yet. `changed` is what is different since the
    /// last call for this path, and with `None` it is looked for. The heights share their tiles, so this costs next to nothing.
    pub fn sculpt(&mut self, path: &AssetPath, heights: &Heights, changed: Option<Area>) {
        self.version += 1;
        let known = self.all.entry(path.clone()).or_default();
        let changed = known.is_there.then(|| changed.unwrap_or_else(|| known.base.differs(heights)));
        known.take(self.version, heights, changed);
        known.by_hand = true;
    }

    /// Goes by the files again, as soon as they say something else than before. Call it when they are written. Until then the
    /// heights stay as they are.
    pub fn let_go(&mut self, path: &AssetPath) {
        if let Some(known) = self.all.get_mut(path) {
            known.by_hand = false;
        }
    }

    /// Goes back to what the files said last, for changes that nobody wants to keep.
    pub fn put_back(&mut self, path: &AssetPath) {
        if let Some(file) = self.all.get(path).and_then(|known| known.file.clone()) {
            self.let_go(path);
            self.show(path, &file);
        }
    }

    /// The heights of a folder. `None` until its files are read.
    pub fn get(&self, path: &AssetPath) -> Option<&Heights> {
        self.all.get(path).filter(|known| known.is_there).map(|known| &known.heights)
    }

    /// Heights before rivers, roads and openings are laid over them.
    pub fn sculpted_grid(&self, path: &AssetPath) -> Option<&Heights> {
        self.all.get(path).filter(|known| known.is_there).map(|known| &known.base)
    }

    /// Whether the world has no terrain with heights.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Another number whenever a terrain has changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub(crate) fn since(&self, path: &AssetPath, seen: Option<u64>) -> Option<TerrainNow<'_>> {
        let known = self.all.get(path).filter(|known| known.is_there)?;
        Some(TerrainNow { heights: &known.heights, version: known.version, changed: known.since(seen) })
    }

    /// Looks through what has changed in the world for terrains that are new, and gives the folders of all.
    pub(crate) fn wanted(&mut self, world: &World) -> Vec<AssetPath> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(paths) = world.resources.get::<crate::scene3d::streaming::authored::Folders>() {
            for path in &paths.0 {
                self.all.entry(path.clone()).or_default();
            }
        }
        let mut look = |entity: &crate::scene::Entity| {
            for terrain in entity.components::<Terrain3D>().filter(|terrain| !terrain.heights.is_empty()) {
                self.all.entry(terrain.heights.clone()).or_default();
            }
            for layer in entity.enabled_components::<TerrainEditLayer3D>().take(MAX_TERRAIN_EDIT_LAYERS) {
                if !layer.heights.is_empty() {
                    self.all.entry(layer.heights.clone()).or_default();
                }
            }
        };
        match world.changes_since(&mut self.looked) {
            Some(changes) => changes.filter_map(|slot| world.entity_in(slot)).for_each(|(_, entity)| look(entity)),
            None => world.iter().for_each(|(_, entity)| look(entity)),
        }
        self.all.keys().filter(|path| !self.mixes.contains_key(*path)).cloned().collect()
    }

    /// Takes in what the files say. Returns whether that is new.
    pub(crate) fn bring(&mut self, path: &AssetPath, file: &Arc<Heights>) -> bool {
        let Some(known) = self.all.get_mut(path) else { return false };
        if known.file.as_ref().is_some_and(|old| Arc::ptr_eq(old, file)) {
            return false;
        }
        known.file = Some(file.clone());
        if known.by_hand {
            return false;
        }
        self.show(path, file)
    }

    /// Nobody has to look at what is the same, such as a file that was written from what is shown.
    fn show(&mut self, path: &AssetPath, heights: &Heights) -> bool {
        let Some(known) = self.all.get_mut(path) else { return false };
        let changed = known.is_there.then(|| known.base.differs(heights));
        if changed.is_some_and(|changed| changed.is_empty()) {
            return false;
        }
        self.version += 1;
        known.take(self.version, heights, changed);
        true
    }

    /// Lets the rivers of the world dig their beds. Until one of them or a terrain has changed this only looks through what
    /// has. Returns whether any heights are new.
    pub(crate) fn dig(&mut self, world: &World) -> bool {
        let mut is_new = self.mix_layers(world);
        let digging = &mut self.rivers;
        // A road is as high as the ground, so it changes with that.
        let is_stale = |path: &AssetPath, site: &Site| !site.roads.is_empty() && self.all.get(path).is_some_and(|known| known.stamps[0] != known.stamps[1]);
        let stale: Vec<AssetPath> = digging.sites.iter().filter(|(path, site)| is_stale(path, site)).map(|(path, _)| path.clone()).collect();
        let sites = if digging.look(world) {
            digging.sites(world)
        } else if stale.is_empty() {
            return is_new;
        } else {
            digging.sites.clone()
        };
        for path in digging.sites.keys().chain(sites.keys()).collect::<BTreeSet<_>>() {
            let (old, new) = (digging.sites.get(path), sites.get(path));
            if (old == new && !stale.contains(path)) || (new.is_none() && !self.all.contains_key(path)) {
                continue;
            }
            let known = self.all.entry(path.clone()).or_default();
            let beds = new.map_or_else(Beds::default, |site| site.beds(&known.base));
            known.stamps[1] = known.stamps[0];
            let changed = known.beds.area().join(&beds.area());
            known.beds = beds;
            if known.is_there && !changed.is_empty() {
                known.lay();
                self.version += 1;
                known.note(self.version, Some(changed));
                is_new = true;
            }
        }
        digging.strips = Some(digging.paint(world, &sites, &self.all));
        digging.sites = sites;
        is_new
    }

    fn mix_layers(&mut self, world: &World) -> bool {
        let layer_at = |entity: &Entity| entity.enabled_components::<Terrain3D>().next()
            .and_then(|terrain| terrain.look_for(entity)).filter(|look| look.stack.is_some());
        let mut changed = false;
        match world.changes_since(&mut self.layered_seen) {
            Some(slots) => {
                for slot in slots {
                    let look = world.entity_in(slot).and_then(|(_, entity)| layer_at(entity));
                    if self.layered_entities.get(&slot) != look.as_ref() {
                        changed = true;
                        if let Some(look) = look {
                            self.layered_entities.insert(slot, look);
                        } else {
                            self.layered_entities.remove(&slot);
                        }
                    }
                }
            }
            None => {
                self.layered_entities = world.iter().filter_map(|(id, entity)| Some((id.index(), layer_at(entity)?))).collect();
                changed = true;
            }
        }
        let mut is_new = false;
        if changed {
            let paths: BTreeSet<_> = self.layered_entities.values().map(|look| &look.path).collect();
            self.mixes.retain(|path, _| {
                if paths.contains(path) { return true; }
                is_new |= self.all.remove(path).is_some();
                false
            });
            for look in self.layered_entities.values() {
                self.mixes.entry(look.path.clone()).or_insert_with(|| Mix {
                    stack: look.stack.as_ref().unwrap().clone(),
                    sources: Vec::new(),
                });
            }
        }
        let mut prepared = self.prepared.take();
        for (path, mix) in &mut self.mixes {
            let sources: Option<Vec<_>> = mix.stack.paths().map(|path| self.all.get(path).filter(|known| known.is_there)).collect();
            let Some(sources) = sources else { continue };
            if mix.sources.len() == sources.len() && sources.iter().zip(&mix.sources).all(|(known, seen)| known.stamps[0] == seen.0) {
                continue;
            }
            let changed = (mix.sources.len() == sources.len()).then(|| {
                sources.iter().zip(&mix.sources).try_fold(Area::EMPTY, |area, (known, &(stamp, version))| {
                    if known.stamps[0] == stamp { Some(area) }
                    else { known.since(Some(version)).map(|latest| area.join(&latest)) }
                })
            }).flatten();
            let layers: Vec<_> = sources[1..].iter().zip(&mix.stack.layers).map(|(known, (_, strength))| (&known.base, *strength)).collect();
            let offered = prepared.take_if(|ready| &ready.path == path);
            let mut sum;
            if let Some(ready) = offered.filter(|ready| mix.stack.paths().zip(&sources).all(|(path, known)| ready.stamps.get(path) == Some(&known.stamps[0]))) {
                sum = ready.sum;
            } else {
                sum = self.all.get(path).map(|known| known.base.clone()).unwrap_or_default();
                sum.blend_layers(&sources[0].base, &layers, changed);
            }
            mix.sources = sources.iter().map(|known| (known.stamps[0], known.version)).collect();
            self.version += 1;
            self.all.entry(path.clone()).or_default().take(self.version, &sum, changed);
            is_new = true;
        }
        is_new
    }
}

impl TerrainHeights3D {
    /// Lets the roads that [`dig`](Self::dig) has laid paint the masks of the terrains.
    pub(crate) fn paint_roads(&mut self, world: &mut World) {
        let Some(strips) = self.rivers.strips.take() else { return };
        let is_needed = !strips.is_empty() || world.resources.contains::<GroundMasks3D>();
        if is_needed && world.resources.get_or_default::<GroundMasks3D>().lay_roads(strips) {
            world.note_given();
        }
    }
}

/// The terrains of a world as everybody sees them, to ask for the height of the ground.
pub(super) struct Grounds(Vec<(Heights, TerrainLook, Affine3, Affine3)>);

impl Grounds {
    pub fn of(world: &World) -> Self {
        Self::with_beds(world, true)
    }

    pub fn sculpted(world: &World) -> Self {
        Self::with_beds(world, false)
    }

    fn with_beds(world: &World, include_beds: bool) -> Self {
        let Some(heights) = world.resources.get::<TerrainHeights3D>() else { return Self(vec![]) };
        let mut all: Vec<(Heights, TerrainLook, Affine3, Affine3)> = vec![];
        for (id, _) in world.query::<Terrain3D>().filter(|(id, _)| world.hierarchy_enabled(*id)) {
            let Some((look, place)) = whole_terrain(world, id).zip(world.world_matrix(id)) else { continue };
            let back = place.inverse();
            // The parts of a terrain that is loaded in pieces have the same heights.
            let is_known = all.iter().any(|(_, known, at, _)| *known == look && *at == place);
            let there = if include_beds {
                heights.get(&look.path)
            } else {
                heights.all.get(&look.path).filter(|known| known.is_there).map(|known| &known.base)
            };
            if let Some(there) = there.filter(|_| back.is_finite() && !is_known) {
                all.push((there.clone().with_cell(look.cell), look, place, back));
            }
        }
        Self(all)
    }

    /// The height of the ground at a place of the world. `None` beside all terrains and over a hole.
    pub fn height_at(&self, at: Vec3) -> Option<f32> {
        self.0.iter().filter_map(|(heights, look, place, back)| {
            let own = back.transform_point3(at);
            ground(heights, look, (place, back), at).filter(|_| !heights.is_hole_at(Vec2::new(own.x, own.z)))
        }).reduce(f32::max)
    }
}

/// The rivers and roads of a scene that dig when it runs, by the folder of the terrain they lie in, for who cooks its ground ahead.
pub(crate) fn sites_in(world: &World) -> BTreeMap<AssetPath, Site> {
    let mut rivers = Rivers::default();
    if !rivers.look(world) {
        return BTreeMap::new();
    }
    rivers.sites(world)
}

impl Rivers {
    /// Whether a bed may lie somewhere else than before.
    fn look(&mut self, world: &World) -> bool {
        let is_river = |entity: &Entity| entity.components::<River3D>().next().is_some();
        let is_road = |entity: &Entity| entity.components::<Road3D>().next().is_some();
        let is_hole = |entity: &Entity| entity.components::<TerrainHole3D>().next().is_some();
        let is_lake = |entity: &Entity| entity.components::<Water3D>().next().is_some();
        let is_terrain = |entity: &Entity| entity.components::<Terrain3D>().next().is_some();
        let Some(changes) = world.changes_since(&mut self.seen) else {
            let all = |is_one: &dyn Fn(&Entity) -> bool| world.iter().filter(|(_, entity)| is_one(entity)).map(|(id, _)| id).collect();
            (self.rivers, self.roads, self.lakes, self.terrains) = (all(&is_river), all(&is_road), all(&is_lake), all(&is_terrain));
            self.holes = all(&is_hole);
            return self.digs();
        };
        let mut is_new = false;
        for slot in changes {
            is_new |= self.slots.contains(&slot);
            let Some((id, entity)) = world.entity_in(slot) else { continue };
            let kinds = [
                (is_river(entity), &mut self.rivers),
                (is_road(entity), &mut self.roads),
                (is_hole(entity), &mut self.holes),
                (is_lake(entity), &mut self.lakes),
                (is_terrain(entity), &mut self.terrains),
            ];
            for (is_one, all) in kinds {
                if is_one && !all.contains(&id) {
                    all.push(id);
                    is_new = true;
                }
            }
        }
        is_new && self.digs()
    }

    fn digs(&self) -> bool {
        !self.rivers.is_empty() || !self.roads.is_empty() || !self.holes.is_empty() || !self.sites.is_empty()
    }

    /// Every folder with heights that a river digs into.
    fn sites(&mut self, world: &World) -> BTreeMap<AssetPath, Site> {
        self.slots.clear();
        for all in [&mut self.rivers, &mut self.roads, &mut self.holes, &mut self.lakes, &mut self.terrains] {
            all.retain(|id| world.contains(*id));
            all.sort_unstable();
            for id in all.iter() {
                let above = std::iter::successors(Some(*id), |id| world.parent_of(*id).flatten());
                self.slots.extend(above.map(EntityId::index));
            }
        }
        self.slots.sort_unstable();
        self.slots.dedup();
        let digs = |id: &EntityId| {
            let river = world.entity(*id)?.enabled_components::<River3D>().next().filter(|river| river.carves_terrain)?;
            let line = Path3D::line(world, *id).filter(|line| world.hierarchy_enabled(*id) && !line.is_closed())?;
            let metres = [river.depth, river.rise, river.bank_width].map(|metres| if metres.is_finite() { metres.max(0.0) } else { 0.0 });
            Some(Digger { line, depth: metres[0], rise: metres[1], banks: metres[2] })
        };
        let rivers: Vec<Digger> = self.rivers.iter().filter_map(digs).collect();
        let roads = self.graders(world);
        let mut sites: BTreeMap<AssetPath, Site> = BTreeMap::new();
        let opening = |id: &EntityId| {
            let hole = world.entity(*id)?.enabled_components::<TerrainHole3D>().next()?.clone();
            Some(Opening { hole, place: world.world_matrix(*id).filter(|_| world.hierarchy_enabled(*id))? })
        };
        let holes: Vec<Opening> = self.holes.iter().filter_map(opening).collect();
        if rivers.is_empty() && roads.is_empty() && holes.is_empty() {
            return sites;
        }
        for id in &self.terrains {
            if let Some((look, place)) = whole_terrain(world, *id).zip(world.world_matrix(*id)) {
                // The bed belongs to the height file. Streaming another piece
                // of the same terrain must not dig the river again or move its
                // banks underneath a distant proxy.
                let terrains = &mut sites.entry(look.path.clone()).or_default().terrains;
                let terrain = (look, place);
                if !terrains.contains(&terrain) {
                    terrains.push(terrain);
                }
            }
        }
        for site in sites.values_mut() {
            site.rivers.clone_from(&rivers);
            site.roads.clone_from(&roads);
            site.holes.clone_from(&holes);
        }
        sites
    }

    /// The roads over the mask of each terrain that they are painted on.
    fn paint(&self, world: &World, sites: &BTreeMap<AssetPath, Site>, heights: &BTreeMap<AssetPath, Known>) -> BTreeMap<AssetPath, Vec<Strip>> {
        let mut all: BTreeMap<AssetPath, Vec<Strip>> = BTreeMap::new();
        for id in &self.terrains {
            let Some(terrain) = world.entity(*id).and_then(|entity| entity.enabled_components::<Terrain3D>().next()) else { continue };
            let Some((look, place)) = whole_terrain(world, *id).zip(world.world_matrix(*id)) else { continue };
            let Some(site) = sites.get(&look.path).filter(|_| !terrain.mask.is_empty() && !terrain.vertex_colors) else { continue };
            let base = heights.get(&look.path).map(|known| known.base.clone().with_cell(look.cell)).unwrap_or_default();
            let (frame, size, back) = (terrain.frame(&place), terrain.size.abs().max(Vec2::splat(1e-3)), place.inverse());
            for road in site.roads.iter().filter(|road| !road.road.terrain_layer.is_empty()) {
                let Some(layer) = Terrain3D::part_named(world, *id, &road.road.terrain_layer) else { continue };
                let strip = Strip::new(road, layer, frame, size, |at| ground(&base, &look, (&place, &back), at));
                let strips = all.entry(terrain.mask.clone()).or_default();
                // The parts of a terrain that is loaded in pieces share one mask.
                if !strips.contains(&strip) {
                    strips.push(strip);
                }
            }
        }
        all
    }

    fn graders(&self, world: &World) -> Vec<Grader> {
        if self.roads.is_empty() {
            return vec![];
        }
        let mut waters = Waters::default();
        let wet: Vec<EntityId> = self.lakes.iter().chain(&self.rivers).copied().filter(|id| world.hierarchy_enabled(*id)).collect();
        waters.settle(world, &wet, None);
        let grader = |id: &EntityId| {
            let road = world.entity(*id)?.enabled_components::<Road3D>().next()?.clone();
            let line = Path3D::line(world, *id).filter(|_| world.hierarchy_enabled(*id))?;
            Some(Grader::new(line, road, &waters))
        };
        self.roads.iter().filter_map(grader).collect()
    }
}

/// What a terrain looks like from outside: its folder, the size of its cells and how many there are.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TerrainLook {
    pub path: AssetPath,
    pub cell: f32,
    pub area: Area,
    pub stack: Option<Arc<TerrainStack>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TerrainStack {
    pub base: AssetPath,
    pub layers: Vec<(AssetPath, f32)>,
}

impl TerrainStack {
    pub fn new(base: AssetPath, mut layers: Vec<(AssetPath, f32)>) -> Self {
        layers.sort_unstable_by(|(left, a), (right, b)| left.cmp(right).then(a.total_cmp(b)));
        Self { base, layers }
    }

    pub fn paths(&self) -> impl Iterator<Item = &AssetPath> {
        std::iter::once(&self.base).chain(self.layers.iter().map(|(path, _)| path))
    }

    pub fn key(&self) -> AssetPath {
        let mut digest = Hasher::new();
        let mut add = |path: &AssetPath, strength: f32| {
            digest.update(&(path.as_str().len() as u64).to_le_bytes());
            digest.update(path.as_str().as_bytes());
            digest.update(&strength.to_bits().to_le_bytes());
        };
        add(&self.base, 1.0);
        for (path, strength) in &self.layers { add(path, *strength); }
        AssetPath::new(&format!("\0terrain-mix/{}", digest.finalize().to_hex()))
    }

    pub fn compose<'a>(&self, cell: f32, get: impl Fn(&AssetPath) -> Option<&'a Heights>) -> Option<Heights> {
        let base = get(&self.base)?;
        let layers: Option<Vec<_>> = self.layers.iter().map(|(path, strength)| Some((get(path)?, *strength))).collect();
        let mut sum = Heights::new(cell);
        sum.blend_layers(base, &layers?, None);
        Some(sum)
    }
}

impl TerrainLook {
    pub fn pieces(&self) -> impl Iterator<Item = IVec2> + use<> {
        Area { max: self.area.max - 1, ..self.area }.squares(PIECE)
    }

    /// Those of its pieces that are others when some corners are. `None` stands for all corners.
    pub fn changed(&self, corners: Option<Area>) -> Vec<IVec2> {
        match corners {
            None => self.pieces().collect(),
            Some(corners) => {
                let own = Area { max: self.area.max - 1, ..self.area }.squares_around(PIECE);
                corners.pieces().filter(|piece| own.contains(*piece)).collect()
            }
        }
    }
}

impl Terrain3D {
    /// `None` for one that only lies on the mesh beside it.
    pub(crate) fn look(&self) -> Option<TerrainLook> {
        let cell = Heights::new(self.cell).cell();
        let is_there = !self.heights.is_empty() && self.size.is_finite();
        is_there.then(|| TerrainLook { path: self.heights.clone(), cell, area: Area::of_size(self.size.abs(), cell), stack: None })
    }

    pub(crate) fn look_for(&self, entity: &Entity) -> Option<TerrainLook> {
        let mut look = self.look()?;
        let layers: Vec<_> = entity.enabled_components::<TerrainEditLayer3D>().take(MAX_TERRAIN_EDIT_LAYERS)
            .filter(|layer| !layer.heights.is_empty() && layer.strength.is_finite() && layer.strength > 0.0)
            .map(|layer| (layer.heights.clone(), layer.strength.min(1.0))).collect();
        if !layers.is_empty() {
            let stack = TerrainStack::new(self.heights.clone(), layers);
            look.path = stack.key();
            look.stack = Some(Arc::new(stack));
        }
        Some(look)
    }

    /// The composed heights for this entity, in the grid of its terrain.
    pub fn heights_of(world: &World, id: EntityId) -> Option<Heights> {
        let look = whole_terrain(world, id)?;
        let grid = world.resources.get::<TerrainHeights3D>()?.get(&look.path)?;
        Some(grid.clone().with_cell(look.cell))
    }

    /// Whether the height files for this entity's terrain are ready.
    pub fn has_heights_of(world: &World, id: EntityId) -> bool {
        whole_terrain(world, id).is_some_and(|look| world.resources.get::<TerrainHeights3D>()
            .is_some_and(|heights| heights.get(&look.path).is_some()))
    }

    /// The composed heights before roads, rivers and openings, for sculpting.
    pub fn sculpted_of(world: &World, id: EntityId) -> Option<Heights> {
        let look = whole_terrain(world, id)?;
        let grid = world.resources.get::<TerrainHeights3D>()?.sculpted_grid(&look.path)?;
        Some(grid.clone().with_cell(look.cell))
    }

    /// Captures the file versions that would contribute to a new edit layer on this terrain.
    pub fn edit_layer_inputs(world: &World, id: EntityId) -> Option<HeightLayerInputs> {
        let look = whole_terrain(world, id)?;
        let files = world.resources.get::<TerrainHeights3D>()?;
        let stack = look.stack.map_or_else(|| TerrainStack::new(look.path, vec![]), |stack| (*stack).clone());
        let sources = stack.paths().map(|path| {
            let known = files.all.get(path).filter(|known| known.is_there)?;
            Some((path.clone(), (known.stamps[0], known.base.clone())))
        }).collect::<Option<_>>()?;
        Some(HeightLayerInputs { identity: files.identity.clone(), stack, sources })
    }

    /// The corners that its heights have, `None` for one that only lies on the mesh beside it. It is made of whole pieces of 64
    /// cells, as many on either side of its middle, so it may be a little larger than [`size`](Self::size).
    pub fn area(&self) -> Option<Area> {
        self.look().map(|look| look.area)
    }

}

/// The colliders of a terrain.
struct Body {
    look: TerrainLook,
    version: u64,
    keys: BTreeMap<(i32, i32), ShapeKey>,
}

/// The first terrain of an entity that is switched on, if it has heights.
fn whole_terrain(world: &World, id: EntityId) -> Option<TerrainLook> {
    let entity = world.entity(id)?;
    entity.enabled_components::<Terrain3D>().next()?.look_for(entity)
}

fn terrain_of(world: &World, id: EntityId) -> Option<TerrainLook> {
    let look = whole_terrain(world, id)?;
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(area) = crate::scene3d::streaming::authored::section(world, id) {
        return Some(TerrainLook { area, ..look });
    }
    Some(look)
}

/// Gives every terrain with heights a collider for each of its pieces, and changes those whose heights have. It costs what has
/// changed.
pub(super) fn update(world: &mut World) {
    #[cfg(not(target_arch = "wasm32"))]
    if world.resources.get::<crate::scene3d::streaming::Streaming3D>().is_some() {
        world.resources.get_or_default::<TerrainHeights3D>();
    }
    let Some(mut all) = world.resources.get_mut::<TerrainHeights3D>().map(std::mem::take) else { return };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _slow = crate::core::diagnostics::SlowRender::scope("streamed ground", "take in for physics");
        all.update_streamed(world);
    }
    {
        let _slow = crate::core::diagnostics::SlowRender::scope("beds of rivers and roads", "dig");
        all.dig(world);
    }
    {
        let _slow = crate::core::diagnostics::SlowRender::scope("roads on the ground", "paint");
        all.paint_roads(world);
    }
    let _slow = crate::core::diagnostics::SlowRender::scope("terrains in physics", "bring up to date");
    let ids = all.to_look_at(world);
    for id in ids {
        all.follow(world, id);
    }
    all.done.0 = all.version;
    all.forget(world);
    if let Some(place) = world.resources.get_mut::<TerrainHeights3D>() {
        *place = all;
    }
}

impl TerrainHeights3D {
    /// Entities whose colliders may be wrong, each once.
    fn to_look_at(&mut self, world: &World) -> Vec<EntityId> {
        let losses = world.resources.get::<Physics3D>().map_or(0, |physics| physics.shapes().losses());
        let everybody = self.done != (self.version, losses);
        self.done.1 = losses;
        let bodies = &self.bodies;
        let is_one = |id: EntityId| bodies.contains_key(&id) || terrain_of(world, id).is_some();
        let mut ids: Vec<EntityId> = match world.changes_since(&mut self.seen) {
            Some(changes) => {
                changes.filter_map(|slot| world.entity_in(slot)).map(|(id, _)| id).filter(|id| is_one(*id)).collect()
            }
            None => world.iter().map(|(id, _)| id).filter(|id| is_one(*id)).collect(),
        };
        if everybody {
            ids.extend(self.bodies.keys().chain(&self.waiting));
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Brings the colliders of one entity up to date.
    fn follow(&mut self, world: &mut World, id: EntityId) {
        let look = terrain_of(world, id);
        let has_files = look.is_some();
        let now = look.and_then(|look| Some((self.since(&look.path, None)?.version, look)));
        if has_files && now.is_none() {
            self.waiting.insert(id);
        } else {
            self.waiting.remove(&id);
        }
        let old = self.bodies.remove(&id);
        let Some((version, look)) = now else {
            // Its files may still be on their way, or it has none any more.
            self.left.extend(old.into_iter().flat_map(|body| body.keys.into_values()));
            return set(world, id, &BTreeMap::new(), 1.0);
        };
        let mut body = match old {
            Some(body) if body.look == look => body,
            old => {
                self.left.extend(old.into_iter().flat_map(|body| body.keys.into_values()));
                Body { look, version: 0, keys: BTreeMap::new() }
            }
        };
        let seen = (!body.keys.is_empty()).then_some(body.version);
        let Some(TerrainNow { heights, changed, .. }) = self.since(&body.look.path, seen) else { return };
        let heights = heights.clone().with_cell(body.look.cell);
        let mut wanted = body.look.changed(changed);
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { return };
        // A registry that has lost some, or another one than before.
        wanted.extend(body.keys.iter().filter(|(_, key)| physics.shapes().get(**key).is_none()).map(|(&(x, z), _)| IVec2::new(x, z)));
        for piece in wanted {
            let part = heights.part(Area::of_piece(piece));
            let mut hash = Hasher::new();
            hash.update(b"horizon terrain");
            hash.update(&part.cell().to_le_bytes());
            hash.update(bytemuck::cast_slice(part.numbers()));
            let key = ShapeKey(hash.finalize().into());
            if physics.shapes().get(key).is_none() {
                physics.shapes_mut().insert(key, ShapeData::Heights(part));
            }
            self.left.extend(body.keys.insert((piece.x, piece.y), key).filter(|old| *old != key));
        }
        body.version = version;
        set(world, id, &body.keys, body.look.cell);
        self.bodies.insert(id, body);
    }

    /// Gives back what entities that are gone had, and shapes that nobody has any more, once there are many.
    fn forget(&mut self, world: &mut World) {
        self.waiting.retain(|id| world.contains(*id));
        let left = &mut self.left;
        self.bodies.retain(|id, body| {
            let stays = world.contains(*id);
            if !stays {
                left.extend(body.keys.values().copied());
            }
            stays
        });
        if left.len() <= 2 * LEFT {
            return;
        }
        let used: HashSet<ShapeKey> = self.bodies.values().flat_map(|body| body.keys.values().copied()).collect();
        #[cfg(not(target_arch = "wasm32"))]
        let used = used.into_iter().chain(self.streamed.iter().flat_map(|body| body.keys.values().copied())).collect::<HashSet<_>>();
        let gone = left.len() - LEFT;
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { return };
        for key in left.drain(..gone).filter(|key| !used.contains(key)) {
            physics.shapes_mut().remove(key);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct StreamedBody {
    spots: Vec<[i32; 2]>,
    owner: EntityId,
    version: u64,
    keys: BTreeMap<(i32, i32), ShapeKey>,
}

#[cfg(not(target_arch = "wasm32"))]
impl TerrainHeights3D {
    /// The next physics tick consumes only fully published cells. No rays or
    /// height resampling are needed, even after a teleport.
    fn update_streamed(&mut self, world: &mut World) {
        let Some(stream) = world.resources.get::<crate::scene3d::streaming::Streaming3D>() else {
            if let Some(old) = self.streamed.take() {
                set(world, old.owner, &BTreeMap::new(), 1.0);
                if let Some(physics) = world.resources.get_mut::<Physics3D>() {
                    physics.landscape(None);
                }
                self.left.extend(old.keys.into_values());
            }
            return;
        };
        let Some(physics) = world.resources.get::<Physics3D>() else { return };
        let mut spots = Vec::new();
        let mut add = |id, body| {
            if !world.hierarchy_enabled(id) {
                return;
            }
            let Some(matrix) = world.world_matrix(id) else { return };
            let p = matrix.translation;
            if !p.is_finite() || (body && !physics.awake(id, p)) {
                return;
            }
            spots.push([(p.x / 4.0).round() as i32, (p.z / 4.0).round() as i32]);
        };
        for (id, e) in self.characters.find(world) {
            if e.enabled_components::<crate::physics3d::CharacterBody3D>().next().is_some() {
                add(id, false);
            }
        }
        for (id, e) in self.moving.find(world) {
            if e.enabled_components::<crate::physics3d::RigidBody3D>().next().is_some() {
                add(id, true);
            }
        }
        spots.sort_unstable();
        spots.dedup();
        let same = self.streamed.as_ref().is_some_and(|old| old.spots == spots);
        if !same {
            stream.active.focus(&spots);
        }
        let seen =
            self.streamed.as_ref().filter(|_| same && self.done.1 == physics.shapes().losses()).map(|old| (old.owner, old.version));
        let Some((owner, version, tiles)) = stream.active.collision(seen) else { return };
        let Some(matrix) = world.world_matrix(owner) else { return };
        if matrix.matrix3 != glam::Mat3::IDENTITY { return; }
        let mut keys = BTreeMap::new();
        let cell = tiles.first().map_or(1.0, |tile| tile.part.cell());
        let ray = crate::scene3d::streaming::Streaming3D {
            active: stream.active.clone(),
            names: Vec::new(),
            source: stream.source.clone(),
        };
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { return };
        physics.landscape(Some((owner, Arc::new(ray))));
        let mut near = Vec::new();
        for tile in &tiles {
            for &[x, z] in &spots {
                let p = glam::Vec2::new(x as f32, z as f32) * 4.0;
                if tile.key.distance(p) > 36.0 {
                    continue;
                }
                for group in tile.batches() {
                    let d = p.distance_squared(glam::Vec2::new(group.center.x, group.center.z));
                    if d <= 20.0 * 20.0 {
                        near.push((d, group));
                    }
                }
            }
            if physics.shapes().get(tile.shape).is_none() {
                physics.shapes_mut().insert(tile.shape, tile.collider());
            }
            keys.insert((tile.key.x, tile.key.z), tile.shape);
        }
        // Positions of batches are independent of the height grid. Give them
        // a disjoint range of piece numbers and keep the closest groups first.
        near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        let mut offsets = BTreeMap::new();
        let mut count = 0;
        for (_, group) in near {
            if offsets.contains_key(&group.key) {
                continue;
            }
            if count + group.count > 512 {
                break;
            }
            count += group.count;
            if physics.shapes().get(group.key).is_none() {
                physics.shapes_mut().insert_shared(group.key, group.shape.clone());
            }
            offsets.insert(group.key, group.center);
        }
        for (i, &key) in offsets.keys().enumerate() {
            keys.insert((i32::MAX, i as i32), key);
        }
        if let Some(old) = self.streamed.take() {
            if old.owner != owner { set(world, old.owner, &BTreeMap::new(), 1.0); }
            for (position, key) in old.keys {
                if keys.get(&position) != Some(&key) { self.left.push_back(key); }
            }
        }
        set_at(world, owner, &keys, cell, -matrix.translation, &offsets);
        self.streamed = Some(StreamedBody { owner, version, keys, spots });
    }
}

/// Makes the colliders of an entity these ones.
fn set(world: &mut World, id: EntityId, keys: &BTreeMap<(i32, i32), ShapeKey>, cell: f32) {
    set_at(world, id, keys, cell, Vec3::ZERO, &BTreeMap::new());
}

fn set_at(
    world: &mut World,
    id: EntityId,
    keys: &BTreeMap<(i32, i32), ShapeKey>,
    cell: f32,
    origin: Vec3,
    offsets: &BTreeMap<ShapeKey, Vec3>,
) {
    let Some(entity) = world.entity(id) else { return };
    let kind = TypeId::of::<TerrainCollider3D>();
    let mut there: BTreeMap<(i32, i32), (ComponentId, TerrainCollider3D)> = BTreeMap::new();
    let mut wrong = vec![];
    for info in entity.component_infos().filter(|info| info.type_id == kind) {
        let Some(collider) = world.component::<TerrainCollider3D>(info.id) else { continue };
        if there.insert((collider.piece.x, collider.piece.y), (info.id, collider.clone())).is_some() {
            wrong.push(info.id);
        }
    }
    let collider = |(x, z): (i32, i32), geometry| {
        let center = offsets.get(&geometry).copied().unwrap_or_else(|| {
            let middle = (IVec2::new(x, z) * PIECE).as_vec2() + PIECE as f32 * 0.5;
            Vec3::new(middle.x, 0.0, middle.y) * cell
        });
        TerrainCollider3D { geometry, offset: origin + center, piece: IVec2::new(x, z), layer: 1 }
    };
    for (piece, key) in keys {
        let new = collider(*piece, *key);
        match there.remove(piece) {
            Some((_, old)) if old == new => {}
            Some((id, _)) => {
                if let Some(old) = world.component_mut::<TerrainCollider3D>(id) {
                    *old = new;
                }
            }
            None => _ = world.add(id, new),
        }
    }
    wrong.extend(there.into_values().map(|(id, _)| id));
    wrong.into_iter().for_each(|id| _ = world.remove(id));
}

#[cfg(test)]
mod tests {
    use glam::{Affine3A, Vec2};

    use super::*;
    use crate::physics3d::{Collider3D, ColliderShape3D, Filter, RigidBody3D};
    use crate::terrain::{Brush, Stroke};

    fn folder() -> AssetPath {
        AssetPath::new("terrain/Test")
    }

    fn terrain() -> Terrain3D {
        Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() }
    }

    /// Hills in a corner of which nobody stands level.
    fn hills(area: Area) -> Heights {
        let mut heights = Heights::new(0.5);
        let corners = (area.min.y..area.max.y).flat_map(|z| (area.min.x..area.max.x).map(move |x| (x as f32, z as f32)));
        heights.write(area, &corners.map(|(x, z)| (x * 0.05).sin() * 3.0 + (z * 0.04).cos() * 2.0).collect::<Vec<_>>());
        heights
    }

    fn colliders(world: &World, id: EntityId) -> usize {
        world.entity(id).unwrap().components::<TerrainCollider3D>().count()
    }

    fn tick(world: &mut World) {
        world.fixed_update(1.0 / 60.0);
    }

    fn down(world: &World, at: Vec2) -> Option<crate::physics3d::Hit3D> {
        let physics = world.resources.get::<Physics3D>()?;
        physics.raycast(Vec3::new(at.x, 50.0, at.y), Vec3::NEG_Y, 100.0, Filter::default())
    }

    #[test]
    fn a_ray_of_physics_finds_the_height_that_is_drawn_and_a_stroke_changes_it() {
        let mut world = World::new();
        let id = world.spawn("Island");
        let terrain = terrain();
        let area = terrain.area().unwrap();
        world.add(id, terrain.clone());
        tick(&mut world);
        assert_eq!(colliders(&world, id), 0, "nobody knows its heights yet");

        let mut heights = hills(area);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, None);
        tick(&mut world);
        assert_eq!(colliders(&world, id), 16);
        let places = [Vec2::new(0.0, 0.0), Vec2::new(12.3, -7.7), Vec2::new(-31.9, 40.1), Vec2::new(63.7, 63.7), Vec2::new(-32.0, 32.0)];
        let compare = |world: &World, heights: &Heights| {
            for place in places.into_iter().chain((0..200).map(|n| Vec2::from_angle(n as f32 * 2.4) * n as f32 * 0.31)) {
                let hit = down(world, place).unwrap_or_else(|| panic!("a hole at {place}"));
                assert!((hit.point.y - heights.height_at(place)).abs() < 1e-3, "{place}: {} {}", hit.point.y, heights.height_at(place));
            }
        };
        compare(&world, &heights);

        let mut stroke = Stroke::begin(&heights, Brush { strength: 1.0, ..Brush::default() }, area, Vec2::ZERO, 1);
        for step in 0..20 {
            let changed = stroke.go(&mut heights, Vec2::new(step as f32 * 0.5, 0.0), 0.05);
            world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, Some(changed));
            tick(&mut world);
        }
        compare(&world, &heights);
        assert_eq!(colliders(&world, id), 16);

        world.get_mut::<Terrain3D>(id).unwrap().size = Vec2::splat(64.0);
        tick(&mut world);
        assert_eq!(colliders(&world, id), 4, "a smaller one has fewer");
        assert!(down(&world, Vec2::splat(50.0)).is_none());
    }

    #[test]
    fn only_what_a_stroke_has_changed_gets_another_shape() {
        let mut world = World::new();
        let id = world.spawn("Island");
        world.add(id, terrain());
        let area = terrain().area().unwrap();
        let mut heights = hills(area);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, None);
        tick(&mut world);
        let keys = |world: &World| -> BTreeMap<(i32, i32), ShapeKey> {
            let all = world.entity(id).unwrap().components::<TerrainCollider3D>();
            all.map(|collider| ((collider.piece.x, collider.piece.y), collider.geometry)).collect()
        };
        let before = keys(&world);
        // In the middle of the piece 0, 0.
        let changed = Area::new(IVec2::splat(30), IVec2::splat(34));
        heights.write(changed, &[9.0; 16]);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, Some(changed));
        tick(&mut world);
        let after = keys(&world);
        let other: Vec<_> = before.iter().filter(|(piece, key)| after[piece] != **key).map(|(piece, _)| *piece).collect();
        assert_eq!(other, [(0, 0)]);
    }

    #[test]
    fn a_ball_rolls_over_the_edges_of_pieces_and_stays_on_the_ground() {
        let mut world = World::new();
        let id = world.spawn("Island");
        world.add(id, terrain());
        let area = terrain().area().unwrap();
        // Down along x and level along z.
        let mut heights = Heights::new(0.5);
        let corners = (area.min.y..area.max.y).flat_map(|_| area.min.x..area.max.x);
        heights.write(area, &corners.map(|x| x as f32 * -0.1).collect::<Vec<_>>());
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, None);
        let ball = world.spawn("Ball");
        world.add(ball, RigidBody3D::default());
        world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.4, ..Collider3D::default() });
        world.set_spatial(ball, crate::scene::Spatial::D3(crate::scene::Transform3D::at(Vec3::new(-40.0, 40.0 * 0.2 + 0.5, 3.0))));
        let mut last = f32::NEG_INFINITY;
        let mut highest = 0.0f32;
        // Without losing anything it takes eleven seconds.
        for step in 0..900 {
            tick(&mut world);
            let at = world.world_matrix(ball).map(|matrix| Affine3A::from(matrix).translation).unwrap();
            if step > 30 {
                highest = highest.max(at.y + at.x * 0.2 - 0.4 * 1.02);
                assert!(at.x >= last, "it went back at {at}");
            }
            last = at.x;
            if at.x > 40.0 {
                break;
            }
        }
        assert!(last > 40.0, "it only came to {last}");
        assert!(highest < 0.02, "it jumped {highest} m");
    }

    #[test]
    fn a_file_that_says_what_is_shown_changes_nothing_and_another_one_only_where_it_differs() {
        let mut world = World::new();
        let id = world.spawn("Island");
        world.add(id, terrain());
        let area = terrain().area().unwrap();
        let mut all = TerrainHeights3D::default();
        assert_eq!(all.wanted(&world), [folder()]);
        let first = hills(area);
        assert!(all.bring(&folder(), &Arc::new(first.clone())));
        let mut heights = first.clone();
        heights.write(Area::new(IVec2::ZERO, IVec2::ONE), &[7.0]);
        all.sculpt(&folder(), &heights, Some(Area::new(IVec2::ZERO, IVec2::ONE)));
        let version = all.version();
        assert!(!all.bring(&folder(), &Arc::new(first.clone())), "what somebody sculpts goes before the files");
        all.let_go(&folder());
        assert!(!all.bring(&folder(), &Arc::new(heights.clone())));
        assert_eq!(all.version(), version, "it was written from what is shown");
        assert!(all.bring(&folder(), &Arc::new(first)));
        let changed = all.since(&folder(), Some(version)).unwrap().changed.unwrap();
        assert!(changed.contains(IVec2::ZERO) && changed.size().max_element() <= 256, "{changed:?}");
        // Somebody who has seen nothing gets all of it.
        assert!(all.since(&folder(), None).unwrap().changed.is_none());
    }

    /// A game and an editor look at the ground from the first frame on, and the files may take a second. Nothing else has to
    /// happen before somebody can stand on it.
    #[test]
    fn heights_that_come_late_have_colliders_at_once() {
        let mut world = World::new();
        let [id, gone] = ["Island", "Rock"].map(|name| world.spawn(name));
        world.add(id, terrain());
        world.add(gone, terrain());
        assert_eq!(world.resources.get_or_default::<TerrainHeights3D>().all.len(), 0);
        let wanted = |world: &mut World| {
            let mut all = std::mem::take(world.resources.get_or_default::<TerrainHeights3D>());
            let folders = all.wanted(world);
            *world.resources.get_or_default() = all;
            folders
        };
        assert_eq!(wanted(&mut world), [folder()]);
        for _ in 0..3 {
            tick(&mut world);
        }
        assert_eq!(colliders(&world, id), 0, "its files are still on their way");
        world.destroy(gone);
        tick(&mut world);

        let heights = hills(terrain().area().unwrap());
        assert!(world.resources.get_or_default::<TerrainHeights3D>().bring(&folder(), &Arc::new(heights.clone())));
        tick(&mut world);
        assert_eq!(colliders(&world, id), 16);
        let at = Vec2::new(12.3, -7.7);
        assert!((down(&world, at).unwrap().point.y - heights.height_at(at)).abs() < 1e-3);
        assert!(world.resources.get::<TerrainHeights3D>().unwrap().waiting.is_empty());
    }

    #[test]
    fn a_terrain_without_heights_has_no_colliders() {
        let mut world = World::new();
        let id = world.spawn("Yard");
        world.add(id, Terrain3D::default());
        world.resources.get_or_default::<TerrainHeights3D>();
        tick(&mut world);
        assert_eq!(colliders(&world, id), 0);
    }

    #[test]
    fn an_edit_layer_changes_only_its_terrain_and_the_tiles_it_touches() {
        let mut world = World::new();
        let yard = world.spawn("Yard");
        let second = world.spawn("Second yard");
        world.add(yard, terrain());
        world.add(second, terrain());
        let layer_path = AssetPath::new("terrain/Crater");
        let layer = world.add(yard, TerrainEditLayer3D { heights: layer_path.clone(), strength: 0.5, ..Default::default() }).unwrap();

        let hit = Area::new(IVec2::ZERO, IVec2::ONE);
        let other = IVec2::new(-1, -1);
        let mut base = Heights::default();
        base.write(hit, &[10.0]);
        base.write(Area::new(other, other + 1), &[4.0]);
        let mut delta = Heights::default();
        delta.write(hit, &[-6.0]);
        let mut files = TerrainHeights3D::default();
        assert_eq!(files.wanted(&world), [layer_path.clone(), folder()]);
        files.sculpt(&folder(), &base, None);
        files.sculpt(&layer_path, &delta, None);
        assert!(files.dig(&world));
        let path = whole_terrain(&world, yard).unwrap().path;
        let sum = files.get(&path).unwrap();
        assert_eq!(sum.height_at(Vec2::ZERO), 7.0);
        assert_eq!(files.get(&whole_terrain(&world, second).unwrap().path).unwrap().height_at(Vec2::ZERO), 10.0);
        let version = files.version();
        assert!(!files.dig(&world));
        assert_eq!(files.version(), version);

        delta.write(hit, &[-4.0]);
        files.sculpt(&layer_path, &delta, Some(hit));
        assert!(files.dig(&world));
        let now = files.since(&path, Some(version)).unwrap();
        assert_eq!(now.changed, Some(hit));
        assert_eq!(now.heights.height_at(Vec2::ZERO), 8.0);
        assert!(Arc::ptr_eq(now.heights.tile(other).unwrap(), base.tile(other).unwrap()));

        world.set_enabled(layer, false);
        files.dig(&world);
        assert_eq!(whole_terrain(&world, yard).unwrap().path, folder());
        assert!(files.get(&path).is_none());
    }

    #[test]
    fn an_imported_height_layer_uses_the_prepared_grid_only_if_its_inputs_still_match() {
        use crate::terrain::Area;

        for changed in [false, true] {
            let mut world = World::new();
            let land = world.spawn("Land");
            world.add(land, terrain());
            let path = AssetPath::new("terrain/Imported");
            let corner = Area::new(IVec2::ZERO, IVec2::ONE);
            let (mut base, mut delta) = (Heights::default(), Heights::default());
            base.write(corner, &[4.0]);
            delta.write(corner, &[2.0]);
            world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &base, None);
            let inputs = Terrain3D::edit_layer_inputs(&world, land).unwrap();
            let prepared = inputs.prepare(path.clone(), &delta).unwrap();
            let prepared_tile = prepared.sum.tile(IVec2::ZERO).unwrap().clone();
            world.add(land, TerrainEditLayer3D { heights: path.clone(), ..Default::default() });

            let mut files = std::mem::take(world.resources.get_or_default::<TerrainHeights3D>());
            files.sculpt(&path, &delta, None);
            files.offer_edit_layer(prepared);
            if changed {
                base.write(corner, &[9.0]);
                files.sculpt(&folder(), &base, Some(corner));
            }
            assert!(files.dig(&world));
            let look = whole_terrain(&world, land).unwrap();
            let composed = files.sculpted_grid(&look.path).unwrap();
            assert_eq!(composed.at(IVec2::ZERO), if changed { 11.0 } else { 6.0 });
            assert_eq!(Arc::ptr_eq(composed.tile(IVec2::ZERO).unwrap(), &prepared_tile), !changed);
        }
    }

    #[test]
    fn the_next_refresh_drops_an_imported_grid_that_has_no_attached_layer() {
        let mut world = World::new();
        let land = world.spawn("Land");
        world.add(land, terrain());
        let raw = Heights::default();
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &raw, None);
        let path = AssetPath::new("terrain/Unattached");
        let inputs = Terrain3D::edit_layer_inputs(&world, land).unwrap();
        let prepared = inputs.prepare(path.clone(), &raw).unwrap();
        let mut files = std::mem::take(world.resources.get_or_default::<TerrainHeights3D>());
        files.sculpt(&path, &raw, None);
        files.offer_edit_layer(prepared);
        assert!(files.prepared.is_some());
        files.dig(&world);
        assert!(files.prepared.is_none());
    }

    #[test]
    fn changing_layer_strength_rebuilds_the_dense_sum() {
        use crate::terrain::TILE;

        let mut world = World::new();
        let land = world.spawn("Land");
        world.add(land, Terrain3D { size: Vec2::splat(1024.0), ..terrain() });
        let layers = [AssetPath::new("terrain/First"), AssetPath::new("terrain/Second")];
        let ids = layers.each_ref().map(|heights| world.add(land, TerrainEditLayer3D { heights: heights.clone(), ..Default::default() }).unwrap());
        let mut heights = Heights::default();
        let tile = vec![1.0; (TILE * TILE) as usize];
        for at in Area::new(IVec2::splat(-1024), IVec2::splat(1024)).squares(TILE) {
            heights.put_tile(at, tile.clone());
        }
        let mut files = TerrainHeights3D::default();
        for path in [folder(), layers[0].clone(), layers[1].clone()] {
            files.sculpt(&path, &heights, None);
        }
        assert!(files.dig(&world));
        world.component_mut::<TerrainEditLayer3D>(ids[0]).unwrap().strength = 0.5;
        let start = std::time::Instant::now();
        assert!(files.dig(&world));
        eprintln!("2048 × 2048 terrain, two dense layers: strength change took {:?} in dig", start.elapsed());
        let path = whole_terrain(&world, land).unwrap().path;
        assert_eq!(files.get(&path).unwrap().height_at(Vec2::ZERO), 2.5);
    }
}
