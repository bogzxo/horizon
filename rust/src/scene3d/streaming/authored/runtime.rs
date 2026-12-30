use super::proxy::{Display, HeightsByPath};
use super::*;
use crate::components3d::{Camera3D, CharacterBody3D, TerrainHeights3D};
use crate::render3d::vegetation::Vegetation;
use std::collections::VecDeque;
use std::sync::{
    RwLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

mod arrival;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Unloaded,
    Waiting,
    Loaded,
    Failed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Proxy {
    Missing,
    OutOfDate,
    Ready,
}

#[derive(Clone, Copy, Debug)]
pub struct CellStatus {
    pub key: Key,
    pub grid: u32,
    pub state: State,
    pub bytes: u64,
    pub proxy: Proxy,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub loaded: usize,
    pub waiting: usize,
    pub failed: usize,
    pub main_bytes: u64,
    pub gpu_bytes: u64,
    pub main_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LoadId(u64);

use rstar::{
    RTree,
    primitives::{GeomWithData, Rectangle},
};

struct Source {
    branches: branches::Branches,
    index: RTree<GeomWithData<Rectangle<[f32; 2]>, Key>>,
    scene: Arc<SceneSpec>,
    entries: BTreeMap<Key, Vec<Entry>>,
    bounds: BTreeMap<Key, Bounds>,
    distance: f32,
    heights: HeightsByPath,
    models: models::Models,
    pinned: RwLock<HashSet<Key>>,
}

impl CellSource for Source {
    fn roots(&self) -> Vec<Key> {
        self.branches.roots.clone()
    }
    fn count(&self) -> u64 {
        self.entries.len() as u64
    }

    fn fixed_detail(
        &self,
        key: Key,
        eye: Vec2,
        ahead: Vec2,
        active: Option<Detail>,
    ) -> Option<Detail> {
        let b = if key.level == 0 {
            self.bounds[&key]
        } else {
            self.branches.bounds[&key]
        };
        let distance = |p: Vec2| p.distance(p.clamp(b.min, b.max));
        let margin = if active == Some(Detail::Trees) || (key.level != 0 && active.is_none()) {
            super::super::MARGIN
        } else {
            0.
        };
        Some(
            if distance(eye).min(distance(ahead))
                <= self
                    .distance
                    .max(if key.level == 0 { 0. } else { key.size() * 2.5 })
                    + margin
                || {
                    let pin = self.pinned.read().unwrap();
                    branches::leaves(key).any(|leaf| pin.contains(&leaf))
                }
            {
                Detail::Trees
            } else {
                Detail::Canopy
            },
        )
    }

    fn load(&self, key: Key, detail: Detail) -> Cell {
        let mut cell = Cell::default();
        let grouped;
        let entries = if key.level == 0 {
            &self.entries[&key]
        } else {
            grouped = branches::joined(&self.entries, key);
            &grouped
        };
        if detail == Detail::Trees {
            cell.authored = Some(batch(&self.scene, entries));
        } else {
            cell.surfaces =
                proxy::merge_at(&self.scene, entries, &self.heights, &self.models, key.level);
        }
        cell
    }
}

fn batch(scene: &SceneSpec, entries: &[Entry]) -> SceneSpec {
    SceneSpec {
        name: String::new(),
        scene_type: scene.scene_type.clone(),
        properties: vec![],
        entities: entries
            .iter()
            .map(|entry| entry.group.entity(scene).clone())
            .collect(),
    }
}

pub(crate) struct Folders(pub HashSet<crate::assets3d::AssetPath>);

#[derive(Default)]
pub(crate) struct Sections(HashMap<EntityId, Area>);

pub(crate) fn section(world: &World, owner: EntityId) -> Option<Area> {
    world.resources.get::<Sections>()?.0.get(&owner).copied()
}

#[derive(Default)]
pub(crate) struct VisibleSections(HashMap<EntityId, Vec<Area>>);

/// Limit the pieces drawn for one editable terrain without splitting its
/// heights or collision data. An empty selection hides it. None restores it.
pub fn show_sections(world: &mut World, owner: EntityId, sections: Option<Vec<Area>>) {
    if visible_sections(world, owner) == sections.as_deref() {
        return;
    }
    // A changed owner is revisited even if the heights stayed the same.
    if world.entity_mut(owner).is_some()
        && let Some(areas) = sections
    {
        world
            .resources
            .get_or_default::<VisibleSections>()
            .0
            .insert(owner, areas);
    } else if let Some(current) = world.resources.get_mut::<VisibleSections>() {
        current.0.remove(&owner);
    }
}

pub(crate) fn visible_sections(world: &World, owner: EntityId) -> Option<&[Area]> {
    world
        .resources
        .get::<VisibleSections>()?
        .0
        .get(&owner)
        .map(Vec::as_slice)
}

pub(crate) fn path_cells_version(world: &World) -> Option<u64> {
    world.resources.get::<Runtime>().map(|active| active.path_cells_version)
}

pub(crate) fn path_cells_cover(world: &World, [low, high]: [Vec2; 2]) -> bool {
    let Some(active) = world.resources.get::<Runtime>() else { return true };
    let bounds = rstar::AABB::from_corners(low.to_array(), high.to_array());
    let mut cells = active.source.index.locate_in_envelope_intersecting(bounds).peekable();
    cells.peek().is_none() || cells.any(|cell| active.loaded.get(&cell.data).is_some_and(|loaded| !loaded.failed))
}

struct Loaded {
    roots: Vec<EntityId>,
    failed: bool,
    bytes: u64,
}

pub(crate) struct Runtime {
    pub(crate) tree_models: BTreeMap<String, EntityId>,
    source: Arc<Source>,
    loader: Option<Loader<Cell>>,
    requests_3d: Option<models::Requests>,
    pending: VecDeque<super::super::Change<Cell>>,
    arrivals: HashMap<Key, arrival::Arrival>,
    loaded: HashMap<Key, Loaded>,
    path_cells_version: u64,
    areas: HashMap<usize, EntityId>,
    cameras: Vec<EntityId>,
    players: Vec<EntityId>,
    seen: HashSet<Key>,
    last: Option<(Vec2, Vec2)>,
    requests: VecDeque<(LoadId, Vec2)>,
    answers: HashMap<LoadId, bool>,
    held: Vec<(Vec2, Instant)>,
    emergency: HashMap<Key, Cell>,
    bounds: Bounds,
    micros: u64,
    log: Option<std::io::BufWriter<std::fs::File>>,
}

/// Use the normal registry and asset scope for every arrival. Keep all
/// script owners in the initial level so no script can observe a duplicate.
pub fn apply(
    world: &mut World,
    scene: &Arc<SceneSpec>,
    registry: &Registry,
    assets: Option<&SceneAssets>,
    uses: &ScriptUses,
) -> SpawnReport {
    if !scene.is_3d() || world.resources.contains::<super::super::Streaming3D>() {
        return scene.apply_with(world, registry, assets);
    }
    let p = plan(scene, uses);
    if !p.streamed || p.entries.is_empty() {
        return scene.apply_with(world, registry, assets);
    }
    let always = SceneSpec {
        name: scene.name.clone(),
        scene_type: scene.scene_type.clone(),
        properties: scene.properties.clone(),
        entities: scene
            .entities
            .iter()
            .enumerate()
            .filter(|(i, _)| p.decision(&[*i]).unwrap().loading == Loading::Always)
            .map(|(i, e)| {
                let mut root = e.clone();
                if p.opens(i) {
                    let mut child = 0;
                    root.children.retain(|_| {
                        let keep = p.decision(&[i, child]).unwrap().loading == Loading::Always;
                        child += 1;
                        keep
                    });
                }
                root
            })
            .collect(),
    };
    let mut report = always.apply_with(world, registry, assets);
    // apply_with matches siblings of the same name in file order.
    let mut by_name = HashMap::<&str, Vec<EntityId>>::new();
    for &id in world.roots().iter().rev() {
        if let Some(e) = world.entity(id) {
            by_name.entry(&e.name).or_default().push(id);
        }
    }
    let mut areas = HashMap::new();
    for (i, e) in scene.entities.iter().enumerate() {
        if p.decision(&[i]).unwrap().loading == Loading::Always
            && let Some(id) = by_name.get_mut(e.name.as_str()).and_then(Vec::pop)
            && p.opens(i)
        {
            areas.insert(i, id);
        }
    }
    let cameras = world
        .iter()
        .filter(|(_, e)| e.components::<Camera3D>().next().is_some())
        .map(|(id, _)| id)
        .collect();
    let players = world
        .iter()
        .filter(|(_, e)| e.components::<CharacterBody3D>().next().is_some())
        .map(|(id, _)| id)
        .collect();
    let paths = groups(scene, |root| p.opens(root))
        .map(|group| group.entity(scene))
        .flat_map(|e| &e.components)
        .filter(|c| matches!(c.type_name.as_str(), "Terrain3D" | "TerrainEditLayer3D"))
        .filter(|c| !matches!(field(c, "enabled"), Some(Value::Bool(false))))
        .filter_map(|c| field(c, "heights").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(crate::assets3d::AssetPath::new)
        .collect::<HashSet<_>>();
    world.resources.insert(Folders(paths));
    let index = RTree::bulk_load(
        p.cells
            .iter()
            .map(|c| {
                GeomWithData::new(
                    Rectangle::from_corners(c.min.to_array(), c.max.to_array()),
                    c.key,
                )
            })
            .collect(),
    );
    let bounds = p
        .cells
        .iter()
        .map(|c| {
            (
                c.key,
                Bounds {
                    min: c.min,
                    max: c.max,
                },
            )
        })
        .collect();
    // Own one hidden model per kind as long as distant cells can refer to it.
    // It uses the usual mesh and material services even when no nearby field
    // happens to contain the same plant. It never draws at the origin.
    let mut tree_models = BTreeMap::new();
    fn templates(e: &EntitySpec, world: &mut World, models: &mut BTreeMap<String, EntityId>) {
        use crate::components3d::{AssetPath, Mesh3D, WindKind3D};
        for c in e.components.iter().filter(|c| c.type_name == "PlantKind3D") {
            let Some(path) = field(c, "asset")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if models.contains_key(path) {
                continue;
            }
            let wind = match field(c, "wind").and_then(Value::as_str) {
                Some("tree") => WindKind3D::Tree,
                Some("bush") => WindKind3D::Bush,
                Some("grass") => continue,
                _ => WindKind3D::None,
            };
            let id = world.spawn("");
            world.set_spatial(id, crate::scene::Spatial::D3(Transform3D::default()));
            world.add(
                id,
                Mesh3D {
                    asset: AssetPath::new(path),
                    wind,
                    visible: false,
                    ..Default::default()
                },
            );
            models.insert(path.to_owned(), id);
        }
        for child in &e.children {
            templates(child, world, models);
        }
    }
    for entry in p.entries.values().flatten() {
        templates(entry.group.entity(scene), world, &mut tree_models);
    }
    let source = Arc::new(Source {
        branches: branches::Branches::new(&bounds),
        index,
        scene: scene.clone(),
        entries: p.entries,
        pinned: RwLock::default(),
        distance: p.distance,
        heights: HeightsByPath::default(),
        models: models::Models::default(),
        bounds,
    });
    use std::io::Write;
    let log = std::env::var_os("HORIZON_STREAM_LOG").and_then(|file| {
        let mut out = std::io::BufWriter::new(std::fs::File::create(file).ok()?);
        writeln!(
            out,
            "x,z,loaded,waiting,failed,main_bytes,gpu_bytes,main_us,missing64,entities"
        )
        .ok()?;
        Some(out)
    });
    let mut live = Runtime {
        tree_models,
        source,
        cameras,
        areas,
        players,
        bounds: p.bounds,
        loader: None,
        requests_3d: None,
        loaded: HashMap::new(),
        path_cells_version: 0,
        pending: VecDeque::new(),
        arrivals: HashMap::new(),
        last: None,
        requests: VecDeque::new(),
        answers: HashMap::new(),
        held: vec![],
        emergency: HashMap::new(),
        micros: 0,
        seen: HashSet::new(),
        log,
    };
    let eye = live.eye(world);
    // The very first physics step can run before the first extraction.
    // Materialise its starting neighbourhood while the scene is covered.
    let mut first: Vec<_> = live.source.entries.keys().copied().collect();
    let protected = live.protect(world, eye);
    first.retain(|&k| {
        protected.contains(&k) || live.source.fixed_detail(k, eye, eye, None) == Some(Detail::Trees)
    });
    first.sort_by_key(|key| key.distance(eye) as u32);
    for key in first {
        let cell = live.source.load(key, Detail::Trees);
        let mut r = live.publish(world, registry, assets, key, cell);
        report.spawned += r.spawned;
        report.failures.append(&mut r.failures);
        report.unknown_components.append(&mut r.unknown_components);
        report.unknown_properties.append(&mut r.unknown_properties);
    }
    world.resources.insert(live);
    report
}

pub(crate) fn waiting_for_ground(world: &World) -> bool {
    let Some(paths) = world.resources.get::<Folders>() else {
        return false;
    };
    let heights = world.resources.get::<TerrainHeights3D>();
    paths
        .0
        .iter()
        .any(|path| heights.is_none_or(|files| files.get(path).is_none()))
}

pub(crate) fn provide(world: &mut World, library: &crate::scene3d::Meshes3D) {
    if let Some(live) = world.resources.get_mut::<Runtime>()
        && live.loader.is_none()
        && live.requests_3d.is_none()
    {
        live.requests_3d = Some(models::Requests::new(
            &live.source.scene,
            &live.source.entries,
            library,
        ));
    }
}

/// The player can draw a loading screen before the simulation advances.
/// Wait for a model provider before starting the worker in that interval.
pub fn preparing(world: &World) -> bool {
    world.resources.get::<Runtime>().is_some_and(|live| {
        (live.requests_3d.is_some() || live.loader.is_some())
            && live.seen.len() < live.source.entries.len()
    })
}

pub(crate) fn remaining(world: &World) -> usize {
    world.resources.get::<Runtime>().map_or(0, |live| {
        live.source.entries.len().saturating_sub(live.seen.len())
    })
}

impl Runtime {
    fn eye(&self, world: &World) -> Vec2 {
        self.cameras
            .iter()
            .find_map(|&id| {
                let active = world.hierarchy_enabled(id)
                    && world
                        .entity(id)?
                        .enabled_components::<Camera3D>()
                        .any(|c| c.active);
                active.then_some(world.world_matrix(id)?.translation.xz())
            })
            .unwrap_or(Vec2::ZERO)
    }

    fn publish(
        &mut self,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
        key: Key,
        cell: Cell,
    ) -> SpawnReport {
        self.seen.extend(branches::leaves(key));
        if let Some(scene) = cell.authored {
            if self.loaded.contains_key(&key) {
                return SpawnReport::default();
            }
            let (roots, report) = match self.arrivals.remove(&key) {
                Some(arrival) => arrival.finish(scene, world, registry, assets),
                None => scene.add_under(world, None, registry, assets),
            };
            for (entry, &id) in self.source.entries[&key].iter().zip(&roots) {
                if entry.group.child.is_some()
                    && let Some(&owner) = self.areas.get(&entry.group.root)
                {
                    let _ = world.set_parent(id, Some(owner));
                }
            }
            let sections = world.resources.get_or_default::<Sections>();
            for (entry, &id) in self.source.entries[&key].iter().zip(&roots) {
                if let Some(area) = entry.section {
                    sections.0.insert(id, area);
                }
            }
            let bytes = roots
                .iter()
                .flat_map(|&id| world.subtree(id, true))
                .filter_map(|id| world.entity(id))
                .map(|e| {
                    std::mem::size_of_val(e)
                        + e.name.capacity()
                        + e.component_infos().count()
                            * std::mem::size_of::<crate::scene::ComponentId>()
                })
                .sum::<usize>() as u64;
            self.loaded.insert(
                key,
                Loaded {
                    roots,
                    failed: !report.is_clean(),
                    bytes,
                },
            );
            self.path_cells_version += 1;
            world
                .resources
                .get_or_default::<Display>()
                .set(key, Default::default());
            report
        } else {
            world
                .resources
                .get_or_default::<Display>()
                .set(key, cell.surfaces);
            if let Some(old) = self.loaded.remove(&key) {
                self.path_cells_version += 1;
                for id in old.roots {
                    world.resources.get_or_default::<Sections>().0.remove(&id);
                    world.destroy(id);
                }
            }
            SpawnReport::default()
        }
    }

    fn around(&self, p: Vec2, radius: f32) -> impl Iterator<Item = Key> + '_ {
        self.source
            .index
            .locate_within_distance(p.to_array(), radius * radius)
            .map(|entry| entry.data)
    }

    fn protect(&self, world: &World, eye: Vec2) -> HashSet<Key> {
        std::iter::once(eye)
            .chain(
                self.players
                    .iter()
                    .filter_map(|&id| world.world_matrix(id).map(|m| m.translation.xz())),
            )
            .flat_map(|p| self.around(p, 64.))
            .collect()
    }

    fn ensure_ground(
        &mut self,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
        protected: HashSet<Key>,
        pinned: &HashSet<Key>,
    ) {
        // A sudden teleport must not expose a physics tick over absent
        // ground. Use the same source synchronously only for the safety ring.
        let release: Vec<_> = self
            .emergency
            .keys()
            .copied()
            .filter(|k| !pinned.contains(k))
            .collect();
        for key in release {
            let cell = self.emergency.remove(&key).unwrap();
            self.publish(world, registry, assets, key, cell);
        }
        for key in protected {
            if self.loaded.contains_key(&key) {
                continue;
            }
            let mut old = Cell::default();
            if let Some(mesh) = world
                .resources
                .get::<Display>()
                .and_then(|d| d.meshes.get(&key))
            {
                old.surfaces = mesh.clone();
            }
            self.emergency.insert(key, old);
            self.publish(
                world,
                registry,
                assets,
                key,
                self.source.load(key, Detail::Trees),
            );
        }
    }

    fn tick(&mut self, world: &mut World, registry: &Registry, assets: Option<&SceneAssets>) {
        use std::io::Write;
        let start = Instant::now();
        let eye = self.eye(world);
        if self.loader.is_none() {
            let heights = world.resources.get::<TerrainHeights3D>();
            if world.resources.get::<Folders>().is_some_and(|paths| {
                paths
                    .0
                    .iter()
                    .any(|p| heights.is_none_or(|h| h.get(p).is_none()))
            }) {
                return;
            }
            let source = Arc::get_mut(&mut self.source).expect("source before starting the worker");
            if self
                .requests_3d
                .as_mut()
                .is_some_and(|pending| !pending.poll(&mut source.models))
            {
                // Model cooking can take longer than travelling through the
                // starting area. Physics must not wait for distant outlines.
                let ring = self.protect(world, eye);
                self.ensure_ground(world, registry, assets, ring.clone(), &ring);
                self.micros = start.elapsed().as_micros() as u64;
                return;
            }
            self.requests_3d = None;
            source.heights = proxy::heights(&source.scene, heights);
            self.loader = Some(Loader::start(self.source.clone(), |cell| cell));
        }
        let protected = self.protect(world, eye);
        self.held
            .retain(|(p, until)| *until > start && p.distance(eye) > 8.);
        let mut pinned = protected.clone();
        for &(p, _) in &self.held {
            pinned.extend(self.around(p, self.source.distance));
        }
        {
            let mut current = self.source.pinned.write().unwrap();
            if *current != pinned {
                current.clone_from(&pinned);
                self.last = None;
            }
        }
        let previous = self.last.map_or(eye, |v| v.0);
        let delta = eye - previous;
        let ahead = self
            .requests
            .front()
            .map_or_else(|| eye + (delta * 4.).clamp_length_max(128.), |(_, p)| *p);
        if self
            .last
            .is_none_or(|(p, q)| p.distance(eye) >= 8. || q.distance(ahead) >= 32.)
        {
            self.loader.as_ref().unwrap().update(View {
                eye,
                ahead,
                vegetation: Vegetation::for_foliage(1.),
            });
            self.last = Some((eye, ahead));
        }
        let limit = crate::render3d::trial::CELL_BUDGET.on();
        let parts = crate::render3d::trial::CELL_PARTS.on();
        let mut budget = arrival::Budget::default();
        let deadline = if limit { 400 } else { 900 };
        while start.elapsed().as_micros() < deadline {
            if self.pending.is_empty() {
                let Some(items) = self.loader.as_mut().and_then(Loader::take) else {
                    break;
                };
                self.pending = items.into();
                // The worker delivers independent cuts in distance order. A
                // previous request may have been made before a teleport.
                if limit {
                    self.pending.make_contiguous().sort_by_key(|change| {
                        change
                            .add
                            .iter()
                            .map(|(key, _, _)| {
                                (
                                    !protected.contains(key),
                                    key.distance(eye).min(key.distance(ahead) + 64.) as u32,
                                )
                            })
                            .min()
                    });
                }
            }
            if limit
                && self
                    .pending
                    .front()
                    .is_some_and(|change| !budget.admit(change))
            {
                break;
            }
            if parts && self.prepare_parts(world, registry, assets, &protected) {
                break;
            }
            let Some(change) = self.pending.pop_front() else {
                break;
            };
            // Replace the complete cut together. A coarse parent trades
            // its one slot for all descendants, or the other way around.
            for old in change.remove {
                if change.add.iter().any(|(key, _, _)| *key == old) {
                    continue;
                }
                if pinned.contains(&old) && self.loaded.contains_key(&old) {
                    self.emergency.insert(old, Cell::default());
                } else {
                    self.emergency.remove(&old);
                    self.publish(world, registry, assets, old, Cell::default());
                }
            }
            for (key, _, cell) in change.add {
                if cell.authored.is_none()
                    && pinned.contains(&key)
                    && self.loaded.contains_key(&key)
                {
                    self.emergency.insert(key, cell);
                    continue;
                }
                self.emergency.remove(&key);
                let report = self.publish(world, registry, assets, key, cell);
                if !report.is_clean() {
                    eprintln!("Unable to load cell {key:?} {report:?}");
                }
            }
        }
        self.ensure_ground(world, registry, assets, protected, &pinned);
        if let Some(&(id, p)) = self.requests.front()
            && self
                .around(p, self.source.distance)
                .all(|k| self.loaded.contains_key(&k))
        {
            let clean = self
                .around(p, self.source.distance)
                .all(|k| !self.loaded[&k].failed);
            self.answers.insert(id, clean);
            if clean {
                self.held.push((p, start + Duration::from_secs(5)));
            }
            self.requests.pop_front();
            self.last = None;
        }
        self.micros = start.elapsed().as_micros() as u64;
        if self.log.is_some() {
            let stats = self.stats(world);
            let missing = self
                .around(eye, 64.)
                .filter(|k| self.loaded.get(k).is_none_or(|v| v.failed))
                .count();
            let _ = writeln!(
                self.log.as_mut().unwrap(),
                "{},{},{},{},{},{},{},{},{},{}",
                eye.x,
                eye.y,
                stats.loaded,
                stats.waiting,
                stats.failed,
                stats.main_bytes,
                stats.gpu_bytes,
                stats.main_us,
                missing,
                world.roots().len()
            );
        }
    }

    fn stats(&self, world: &World) -> Stats {
        let gpu_bytes = world.resources.get::<Display>().map_or(0, |d| d.bytes);
        Stats {
            loaded: self.loaded.len(),
            waiting: self.source.bounds.len() - self.seen.len(),
            failed: self.loaded.values().filter(|v| v.failed).count(),
            main_bytes: self.loaded.values().map(|v| v.bytes).sum::<u64>() + gpu_bytes,
            gpu_bytes,
            main_us: self.micros,
        }
    }
}

pub fn update(world: &mut World, registry: &Registry, assets: Option<&SceneAssets>) {
    if let Some(mut live) = world.resources.remove::<Runtime>() {
        let revision = world.resources.get::<Display>().map(|d| d.revision);
        live.tick(world, registry, assets);
        if revision != world.resources.get::<Display>().map(|d| d.revision) {
            world.note_given();
        }
        world.resources.insert(live);
    }
}

pub fn stats(world: &World) -> Stats {
    world
        .resources
        .get::<Runtime>()
        .map_or_else(Stats::default, |live| live.stats(world))
}

pub fn cells(world: &World) -> Vec<CellStatus> {
    let Some(live) = world.resources.get::<Runtime>() else {
        return vec![];
    };
    let display = world.resources.get::<Display>();
    live.source
        .bounds
        .keys()
        .map(|&key| {
            let p = display.and_then(|d| {
                let mut owner = key;
                loop {
                    if let Some(mesh) = d.meshes.get(&owner) {
                        break Some((owner, mesh));
                    }
                    if owner.level == 3 {
                        break None;
                    }
                    owner = branches::parent(owner);
                }
            });
            let (state, bytes) = match live.loaded.get(&key) {
                Some(entry) => (
                    if entry.failed {
                        State::Failed
                    } else {
                        State::Loaded
                    },
                    entry.bytes,
                ),
                None => (
                    if live.seen.contains(&key) {
                        State::Unloaded
                    } else {
                        State::Waiting
                    },
                    p.map_or(0, |(owner, m)| m.bytes() / (1 << (owner.level * 2))),
                ),
            };
            CellStatus {
                key,
                grid: key.size() as u32,
                state,
                bytes,
                proxy: if p.is_some() {
                    Proxy::Ready
                } else {
                    Proxy::Missing
                },
            }
        })
        .collect()
}

pub fn load_around(world: &mut World, place: Vec3) -> LoadId {
    let Some(live) = world.resources.get_mut::<Runtime>() else {
        return LoadId(0);
    };
    if !place.is_finite()
        || !place.xz().cmpge(live.bounds.min).all()
        || !place.xz().cmple(live.bounds.max).all()
    {
        return LoadId(u64::MAX);
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = LoadId(NEXT.fetch_add(1, Ordering::Relaxed));
    live.requests.push_back((id, place.xz()));
    live.last = None;
    id
}

pub fn ready(world: &World, id: LoadId) -> Option<bool> {
    if id.0 == 0 {
        return Some(true);
    }
    if id.0 == u64::MAX {
        return Some(false);
    }
    let Some(live) = world.resources.get::<Runtime>() else {
        return Some(false);
    };
    if live.requests.iter().any(|(ticket, _)| *ticket == id) {
        return None;
    }
    Some(live.answers.get(&id).copied().unwrap_or(false))
}
