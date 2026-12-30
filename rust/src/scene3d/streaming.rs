//! Streaming static geometry. The source owns the world index. Only the worker expands it into placements.
//! A tile retains its parent until one change can replace it with all four children.
use crate::render3d::vegetation::Vegetation;
use glam::{Affine3, Mat3, Vec2, Vec3};
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub mod authored;
mod canopy;
mod drainage;
pub mod edits;
pub mod ground;
pub mod landscape;
pub mod obstacles;
mod plants;
pub(crate) mod visibility;
mod water;
mod world;
pub use world::{Site, World};
#[cfg(test)]
mod tests;
pub use plants::{Biome, CrownProfile, Habitat, Member, PlantGroup, Shrub};

/// Lets what the cells of a world need come in from `meshes`. Called in every frame and before every tick.
pub(crate) fn provide(world: &mut crate::scene::World, meshes: &crate::scene3d::Meshes3D) {
    {
        let _slow = crate::core::diagnostics::SlowRender::scope("streamed cells of a scene", "bring up to date");
        authored::provide(world, meshes);
    }
    let _slow = crate::core::diagnostics::SlowRender::scope("a landscape", "bring up to date");
    landscape::provide(world, meshes);
}

/// How much is still to come before a game can start.
pub(crate) fn remaining(world: &crate::scene::World) -> usize {
    authored::remaining(world) + landscape::remaining(world)
}

/// Whether bodies have to wait, as the ground isn't there yet.
pub(crate) fn waiting_for_ground(world: &crate::scene::World) -> bool {
    authored::waiting_for_ground(world) || landscape::waits(world)
}

pub(super) const CELL: f32 = 128.0;
const _: () = assert!(CELL == crate::render3d::water::RIVER_CELL);
const MARGIN: f32 = 32.0;

/// Optional world resource. Mesh names refer to the scene's static mesh templates.
/// A source can read cooked sections from disk instead of generating them.
pub struct Streaming3D {
    pub active: ground::ActiveGround,
    pub names: Vec<String>,
    pub source: Arc<dyn CellSource>,
}

/// Coordinates of a node's first cell and the exponent of its side in cells.
#[derive(Debug, Copy, Clone, Eq, Hash, PartialEq, Ord, PartialOrd)]
pub struct Node {
    pub x: i32,
    pub z: i32,
    pub level: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Trees,
    Groups,
    Canopy,
    /// No undergrowth. The index gives the fraction of stands in the sampled surface in quarters.
    Crowns(u8),
}

impl Detail {
    pub(super) fn ring(self) -> usize {
        match self {
            Self::Trees => 0,
            Self::Groups | Self::Crowns(_) => 1,
            Self::Canopy => 2,
        }
    }

    pub(super) fn undergrowth(self) -> bool {
        matches!(self, Self::Trees | Self::Groups)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub template: usize,
    pub transform: Affine3,
    pub tint: u32,
}

#[derive(Debug, Default)]
pub struct Cell {
    pub authored: Option<crate::assets2d::SceneSpec>,
    pub surfaces: authored::Surfaces,
    pub proxy: Option<(Placement, Arc<crate::render3d::nanite::NaniteMesh>)>,
    pub tile: Option<Arc<ground::Tile>>,
    /// Canopy reflectance and height on the habitat grid, only until preparation.
    pub sun_columns: Vec<glam::Vec4>,
    pub waters: Vec<Arc<crate::render3d::water::Water>>,
    pub terrain: Vec<Placement>,
    pub plants: Vec<Placement>,
    pub trees: u64,
    /// In a mixed cell only, how many trees belong to the surface instead of the groups.
    pub surface_trees: u64,
    pub bushes: u64,
}

pub trait CellSource: Send + Sync {
    fn distant_trunk(&self, _active: &ground::ActiveGround, _from: Vec3, _dir: Vec3, _limit: f32) -> Option<(f32, Vec3)> {
        None
    }
    fn edits(&self) -> Option<&edits::Edits> {
        None
    }
    /// Editor inspection. Evaluates only cells that have plant changes.
    fn gone(&self) -> Vec<edits::Gone> {
        Vec::new()
    }
    fn roots(&self) -> Vec<Node>;
    /// Authored objects already have a fixed owner on the quadtree. Their
    /// bounds, including parts beyond the owner, decide when to expand.
    /// On an inner node Trees descends to its four children. None uses
    /// the vegetation distances of the active preset.
    fn fixed_detail(&self, _key: Node, _eye: Vec2, _ahead: Vec2, _active: Option<Detail>) -> Option<Detail> {
        None
    }
    fn count(&self) -> u64;
    /// Whether to prepare water pipelines before the first cells arrive. This must not load a cell.
    fn has_water(&self) -> bool {
        false
    }
    fn bushes(&self) -> u64 {
        0
    }
    /// Model-space crown profiles for the individual and grouped meshes.
    /// Available during template binding, before any cells are loaded.
    fn plant_groups(&self) -> &[PlantGroup] {
        &[]
    }
    /// Boulders on exposed faces share the colour of the rock underneath.
    fn rock_templates(&self) -> &[usize] {
        &[]
    }
    /// Open rock faces keep their solid mesh cut across vegetation rings.
    fn cliff_templates(&self) -> Vec<usize> {
        Vec::new()
    }
    /// Seed and indices for loose material resting on nearby terrain.
    fn floor_pieces(&self) -> (u32, &[usize]) {
        (0, &[])
    }
    fn load(&self, key: Node, detail: Detail) -> Cell;
    /// The seed and tree population stay fixed across all foliage settings.
    fn load_with_understory(&self, key: Node, detail: Detail, _fraction: f32) -> Cell {
        self.load(key, detail)
    }
    fn population(&self, key: Node) -> (u64, u64) {
        let cell = self.load(key, Detail::Canopy);
        (cell.trees, cell.bushes)
    }
}

impl Node {
    fn children(self) -> [Self; 4] {
        let level = self.level - 1;
        let step = 1 << level;
        [(0, 0), (step, 0), (0, step), (step, step)].map(|(x, z)| Self { x: self.x + x, z: self.z + z, level })
    }
    fn min(self) -> Vec2 {
        Vec2::new(self.x as f32, self.z as f32) * CELL
    }
    fn size(self) -> f32 {
        CELL * (1 << self.level) as f32
    }
    pub(crate) fn distance(self, eye: Vec2) -> f32 {
        eye.distance(eye.clamp(self.min(), self.min() + Vec2::splat(self.size())))
    }
}

impl crate::physics3d::LandscapeRay for Streaming3D {
    fn cast(&self, from: Vec3, dir: Vec3, limit: f32) -> Option<(f32, Vec3)> {
        if !from.is_finite() || !dir.is_finite() || limit.is_nan() || limit < 0.0 {
            return None;
        }
        let near = self.active.solids(from, dir, limit);
        self.source.distant_trunk(&self.active, from, dir, near.map_or(limit, |h| h.0)).or(near)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    pub eye: Vec2,
    pub ahead: Vec2,
    pub vegetation: Vegetation,
}

type Cut = HashMap<Node, Detail>;

fn select(node: Node, view: View, active: &Cut, next: &mut Cut) {
    let d = node.distance(view.eye).min(node.distance(view.ahead));
    if node.level > 0 {
        let margin = if active.contains_key(&node) { 0.0 } else { MARGIN };
        if d < (node.size() * 8.0).max(view.vegetation.canopy) + margin {
            for child in node.children() {
                select(child, view, active, next);
            }
            return;
        }
    }
    let was = active.get(&node);
    let detail = if node.level != 0 {
        Detail::Canopy
    } else if d < view.vegetation.individual + if was == Some(&Detail::Trees) { MARGIN } else { 0.0 } {
        Detail::Trees
    } else if d < view.vegetation.groups + if was.is_some_and(|d| d.undergrowth()) { MARGIN } else { 0.0 } {
        Detail::Groups
    } else if view.vegetation.crowns > view.vegetation.groups
        && d < view.vegetation.crowns + if was.is_some_and(|d| *d != Detail::Canopy) { MARGIN } else { 0.0 }
    {
        // Stagger the last change over one cell. Keep the previous step at its
        // boundary to prevent small camera movements from reloading a strip.
        let step = (4.0 + (d - view.vegetation.crowns) / (CELL / 4.0)).clamp(0.0, 3.0);
        match was {
            Some(Detail::Crowns(old)) if (step - *old as f32).abs() <= 0.65 => Detail::Crowns(*old),
            _ => Detail::Crowns(step.round() as u8),
        }
    } else {
        Detail::Canopy
    };
    next.insert(node, detail);
}

pub(super) struct Change<T> {
    pub remove: Vec<Node>,
    pub add: Vec<(Node, Detail, T)>,
}

#[derive(Default)]
struct Plan {
    remove: Vec<Node>,
    add: Vec<(Node, Detail)>,
}

fn leaves(node: Node, cut: &Cut, out: &mut Vec<(Node, Detail)>) {
    if let Some(&kind) = cut.get(&node) {
        out.push((node, kind));
    } else if node.level > 0 {
        for child in node.children() {
            leaves(child, cut, out);
        }
    }
}

fn changes(node: Node, active: &Cut, next: &Cut, plans: &mut Vec<Plan>) {
    if active.is_empty() {
        plans.push(Plan { remove: vec![], add: vec![(node, next[&node])] });
    } else if active.contains_key(&node) || next.contains_key(&node) {
        if active.get(&node) == next.get(&node) {
            return;
        }
        let mut add = vec![];
        let mut old = vec![];
        leaves(node, next, &mut add);
        leaves(node, active, &mut old);
        plans.push(Plan { remove: old.into_iter().map(|(node, _)| node).collect(), add });
    } else {
        for child in node.children() {
            changes(child, active, next, plans);
        }
    }
}

fn select_source(source: &dyn CellSource, root: Node, view: View, active: &Cut, next: &mut Cut) {
    match source.fixed_detail(root, view.eye, view.ahead, active.get(&root).copied()) {
        Some(Detail::Trees) if root.level != 0 => {
            for child in root.children() {
                select_source(source, child, view, active, next);
            }
        }
        Some(detail) => { next.insert(root, detail); }
        None => select(root, view, active, next),
    }
}

#[cfg(test)]
fn plan(source: &dyn CellSource, roots: &[Node], view: View, active: &Cut) -> Vec<Plan> {
    plan_at(source, roots, view, active, &[])
}

fn plan_at(source: &dyn CellSource, roots: &[Node], view: View, active: &Cut, contacts: &[Node]) -> Vec<Plan> {
    let mut next = Cut::new();
    for &root in roots {
        select_source(source, root, view, active, &mut next);
    }
    // Only the finest canopy knows individual stands. Descend just the
    // paths to edited stands and the neighbours sharing their crowns.
    if let Some(edits) = source.edits() {
        for [x, z] in edits.crowns() {
            for level in (1..=6).rev() {
                let node = covering(x, z, level);
                if next.remove(&node).is_some() {
                    next.extend(node.children().map(|n| (n, Detail::Canopy)));
                }
            }
        }
    }
    for &node in contacts {
        for level in (1..=6).rev() {
            let parent = covering(node.x, node.z, level);
            if next.remove(&parent).is_some() {
                next.extend(parent.children().map(|n| (n, Detail::Canopy)));
            }
        }
        if let Some(detail) = next.get_mut(&node) {
            *detail = Detail::Trees;
        }
    }
    let mut plans = vec![];
    if active.is_empty() {
        for &node in next.keys() {
            changes(node, active, &next, &mut plans);
        }
    } else {
        for &root in roots {
            changes(root, active, &next, &mut plans);
        }
    }
    plans.sort_unstable_by_key(|p| {
        let n = p.add[0].0;
        ((n.distance(view.eye).min(n.distance(view.ahead) + 64.0) * 16.0) as u32, n)
    });
    plans
}

/// How much a [`Loader`] still has to do.
#[derive(Default)]
struct Work {
    asked: AtomicU64,
    answered: AtomicU64,
    batches: AtomicUsize,
}

/// The worker sees only the latest request. A bounded result queue caps memory when rendering stalls.
pub(super) struct Loader<T> {
    active_ground: ground::ActiveGround,
    requested_focus: std::sync::atomic::AtomicU64,
    edits: Option<edits::Edits>,
    requested: std::sync::atomic::AtomicU64,
    request: Arc<Mutex<Option<View>>>,
    /// Requests that were made and that are answered, and batches of the answers that nobody has taken yet.
    work: Arc<Work>,
    wake: mpsc::SyncSender<()>,
    ready: Mutex<mpsc::Receiver<Vec<Change<T>>>>,
}

impl<T: Send + 'static> Loader<T> {
    pub fn edited(&self) -> bool {
        self.active_ground.focus_version() != self.requested_focus.load(std::sync::atomic::Ordering::Relaxed)
            || self
                .edits
                .as_ref()
                .is_some_and(|edits| edits.revision() != self.requested.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub fn start(source: Arc<dyn CellSource>, prepare: impl Fn(Cell) -> T + Send + Sync + 'static) -> Self {
        Self::for_ground(source, Default::default(), prepare)
    }
    pub fn for_ground(
        source: Arc<dyn CellSource>,
        active_ground: ground::ActiveGround,
        prepare: impl Fn(Cell) -> T + Send + Sync + 'static,
    ) -> Self {
        let ground = active_ground.clone();
        let edits = source.edits().cloned();
        let (wake, requests) = mpsc::sync_channel(1);
        let request = Arc::new(Mutex::new(None));
        let latest = Arc::clone(&request);
        let work = Arc::<Work>::default();
        let own = Arc::clone(&work);
        let (send, ready) = mpsc::sync_channel(8);
        std::thread::Builder::new()
            .name("world streaming".into())
            .spawn(move || {
                let workers = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(2).clamp(1, 4));
                let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).thread_name(|i| format!("world cell {i}")).build().ok();
                let roots = source.roots();
                let mut active = Cut::new();
                let mut revision = 0;
                let mut pending = std::collections::BTreeSet::new();
                while requests.recv().is_ok() {
                    // Counted under the same lock as in `update`, so that none is taken for answered that is still to come.
                    let (view, number) = {
                        let mut latest = latest.lock().unwrap();
                        (latest.take(), own.asked.load(Ordering::Acquire))
                    };
                    let Some(view) = view else {
                        own.answered.store(number, Ordering::Release);
                        continue;
                    };
                    let first = active.is_empty();
                    let mut changes = plan_at(&*source, &roots, view, &active, &ground.focus_nodes());
                    if let Some(edits) = source.edits() {
                        let (current, touched) = edits.changed_since(revision);
                        revision = current;
                        for [x, z] in touched {
                            if let Some(node) = (0..=6).map(|level| covering(x, z, level)).find(|k| active.contains_key(k)) {
                                pending.insert(node);
                            }
                        }
                        let mut refresh = pending.clone();
                        for node in changes.iter().flat_map(|p| &p.remove) {
                            refresh.remove(node);
                        }
                        changes.splice(
                            ..0,
                            refresh.into_iter().map(|node| Plan { remove: vec![node], add: vec![(node, active[&node])] }),
                        );
                    }
                    // Indexed parallel collection preserves request order. No locks or channel sends
                    // occur inside worker jobs, even while a new camera request is pending.
                    for group in changes.chunks(workers * 2) {
                        let make_cell = |key, detail| {
                            let cell = {
                                let _slow = crate::core::diagnostics::SlowRender::scope("a streamed cell", "work out");
                                source.load_with_understory(key, detail, view.vegetation.understory)
                            };
                            let _slow = crate::core::diagnostics::SlowRender::scope("a streamed cell", "make ready for drawing");
                            prepare(cell)
                        };
                        let make = |change: &Plan| Change {
                            remove: change.remove.clone(),
                            add: change.add.iter().map(|&(key, detail)| (key, detail, make_cell(key, detail))).collect(),
                        };
                        let batch: Vec<_> = match &pool {
                            Some(pool) => pool.install(|| group.par_iter().map(make).collect()),
                            None => group.iter().map(make).collect(),
                        };
                        for change in &batch {
                            for key in &change.remove {
                                active.remove(key);
                                pending.remove(key);
                            }
                            for (key, detail, _) in &change.add {
                                active.insert(*key, *detail);
                            }
                        }
                        own.batches.fetch_add(1, Ordering::AcqRel);
                        if send.send(batch).is_err() {
                            return;
                        }
                        if !first && latest.lock().unwrap().is_some() {
                            break;
                        }
                    }
                    own.answered.store(number, Ordering::Release);
                }
            })
            .expect("world streaming thread");
        Self {
            request,
            work,
            wake,
            ready: Mutex::new(ready),
            edits,
            requested: Default::default(),
            active_ground,
            requested_focus: Default::default(),
        }
    }
    pub fn update(&self, view: View) {
        self.requested_focus.store(self.active_ground.focus_version(), std::sync::atomic::Ordering::Relaxed);
        if let Some(edits) = &self.edits {
            self.requested.store(edits.revision(), std::sync::atomic::Ordering::Relaxed);
        }
        {
            let mut request = self.request.lock().unwrap();
            self.work.asked.fetch_add(1, Ordering::AcqRel);
            *request = Some(view);
        }
        let _ = self.wake.try_send(());
    }

    /// Whether cells are still made, or are ready and nobody has [taken](Self::take) them.
    pub fn is_at_work(&self) -> bool {
        let work = &self.work;
        work.answered.load(Ordering::Acquire) != work.asked.load(Ordering::Acquire) || work.batches.load(Ordering::Acquire) > 0
    }

    /// The next batch of cells, if one is ready.
    pub fn take(&mut self) -> Option<Vec<Change<T>>> {
        let batch = self.ready.get_mut().unwrap().try_recv().ok()?;
        self.work.batches.fetch_sub(1, Ordering::AcqRel);
        Some(batch)
    }
}

fn covering(x: i32, z: i32, level: u8) -> Node {
    let span = 1 << level;
    Node { x: x.div_euclid(span) * span, z: z.div_euclid(span) * span, level }
}
