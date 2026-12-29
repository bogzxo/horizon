//! Streaming static geometry. The source owns the world index. Only the worker expands it into placements.
//! A tile retains its parent until one change can replace it with all four children.
use crate::render3d::vegetation::Vegetation;
use glam::{Affine3, Mat3, Vec2, Vec3};
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

pub mod authored;
mod canopy;
mod drainage;
pub mod ground;
pub mod landscape;
mod plants;
pub(crate) mod visibility;
mod water;
mod world;
pub use world::{Site, World};
#[cfg(test)]
mod tests;
pub use plants::{Biome, CrownProfile, Habitat, Member, PlantGroup, Shrub};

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
    pub(super) fn distance(self, eye: Vec2) -> f32 {
        eye.distance(eye.clamp(self.min(), self.min() + Vec2::splat(self.size())))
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

fn plan(source: &dyn CellSource, roots: &[Node], view: View, active: &Cut) -> Vec<Plan> {
    let mut next = Cut::new();
    for &root in roots {
        select_source(source, root, view, active, &mut next);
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

/// The worker sees only the latest request. A bounded result queue caps memory when rendering stalls.
pub(super) struct Loader<T> {
    request: Arc<Mutex<Option<View>>>,
    wake: mpsc::SyncSender<()>,
    pub ready: Mutex<mpsc::Receiver<Vec<Change<T>>>>,
}

impl<T: Send + 'static> Loader<T> {
    pub fn start(source: Arc<dyn CellSource>, prepare: impl Fn(Cell) -> T + Send + Sync + 'static) -> Self {
        let (wake, requests) = mpsc::sync_channel(1);
        let request = Arc::new(Mutex::new(None));
        let latest = Arc::clone(&request);
        let (send, ready) = mpsc::sync_channel(8);
        std::thread::Builder::new()
            .name("world streaming".into())
            .spawn(move || {
                let workers = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(2).clamp(1, 4));
                let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).thread_name(|i| format!("world cell {i}")).build().ok();
                let roots = source.roots();
                let mut active = Cut::new();
                while requests.recv().is_ok() {
                    let Some(view) = latest.lock().unwrap().take() else { continue };
                    let first = active.is_empty();
                    let changes = plan(&*source, &roots, view, &active);
                    // Indexed parallel collection preserves request order. No locks or channel sends
                    // occur inside worker jobs, even while a new camera request is pending.
                    for group in changes.chunks(workers * 2) {
                        let make = |change: &Plan| Change {
                            remove: change.remove.clone(),
                            add: change.add.iter().map(|&(key, detail)| (key, detail, prepare(source.load_with_understory(key, detail, view.vegetation.understory)))).collect(),
                        };
                        let batch: Vec<_> = match &pool {
                            Some(pool) => pool.install(|| group.par_iter().map(make).collect()),
                            None => group.iter().map(make).collect(),
                        };
                        for change in &batch {
                            for key in &change.remove {
                                active.remove(key);
                            }
                            for (key, detail, _) in &change.add {
                                active.insert(*key, *detail);
                            }
                        }
                        if send.send(batch).is_err() {
                            return;
                        }
                        if !first && latest.lock().unwrap().is_some() {
                            break;
                        }
                    }
                }
            })
            .expect("world streaming thread");
        Self { request, wake, ready: Mutex::new(ready) }
    }
    pub fn update(&self, view: View) {
        *self.request.lock().unwrap() = Some(view);
        let _ = self.wake.try_send(());
    }
}
