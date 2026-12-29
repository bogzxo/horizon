//! Sparse landscape changes. A stroke contains only the records it replaces.
//! The viewport and the save worker hold snapshots of immutable cells.
use super::Node;
use crate::content::{ContentSource, ContentStore};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

mod files;
#[cfg(test)]
mod tests;

pub type CellKey = [i32; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    OtherSeed,
    StandChanged,
    Density,
    MissingModel,
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gone {
    pub id: PlantId,
    pub seed: Option<u32>,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub enum Layer {
    Tree,
    Bush,
    Floor,
    Rock,
    Flower,
    Fern,
    Grass,
    Scrub,
    Sapling,
    Litter,
    Gravel,
    Reed,
    Cattail,
    Sedge,
    Deadwood,
}

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Hash)]
pub struct PlantId {
    pub layer: Layer,
    pub x: i32,
    pub z: i32,
    pub number: u64,
    pub member: u32,
    /// Added numbers are assigned by the editor, independent of any seed.
    pub added: bool,
}

impl PlantId {
    pub(super) fn generated(node: Node, layer: Layer, number: u64, member: u32) -> Self {
        Self { layer, x: node.x, z: node.z, number, member, added: false }
    }
    pub fn cell(self) -> CellKey {
        [self.x, self.z]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Addition {
    pub model: String,
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
}

/// One vertex on the global two metre lattice. Painting leaves unspecified
/// channels procedural. The fourth material gets the weight left over.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Paint {
    pub height: f32,
    pub grass: Option<u8>,
    pub layers: Option<[u8; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Remove { id: PlantId, seed: u32, original: Option<[f32; 3]> },
    Add { id: PlantId, plant: Option<Addition> },
    Paint { vertex: [i32; 2], value: Paint },
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Stroke(pub Vec<Record>);

impl Stroke {
    /// Chain in execution order. For undo, put the newest inverse first.
    pub fn then(mut self, next: Self) -> Self {
        self.0.extend(next.0);
        self
    }
}

const SIDE: i32 = 64;
fn vertex_key(vertex: CellKey) -> (CellKey, u16) {
    let [x, z] = vertex.map(|n| n.rem_euclid(SIDE));
    (vertex.map(|n| n.div_euclid(SIDE)), (z * SIDE + x) as u16)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid landscape edit")
}

impl Record {
    fn cell(&self) -> CellKey {
        match self {
            Self::Remove { id, .. } | Self::Add { id, .. } => id.cell(),
            Self::Paint { vertex, .. } => vertex_key(*vertex).0,
        }
    }
    fn valid(&self) -> bool {
        let valid_id = |id: &PlantId| id.layer == Layer::Tree || id.member == 0;
        self.cell().iter().all(|v| v.unsigned_abs() <= 1_000_000)
            && match self {
                Self::Remove { id, original, .. } => {
                    !id.added && valid_id(id) && original.is_none_or(|v| v.into_iter().all(f32::is_finite))
                }
                Self::Add { id, plant } => {
                    id.added
                        && id.member == 0
                        && plant.as_ref().is_none_or(|p| {
                            !p.model.is_empty()
                                && p.model.len() <= 4096
                                && p.scale > 0.0
                                && p.scale.is_finite()
                                && p.yaw.is_finite()
                                && p.position.into_iter().all(f32::is_finite)
                                && [p.position[0], p.position[2]].map(|v| (v / super::CELL).floor() as i32) == id.cell()
                        })
                }
                Self::Paint { value, .. } => {
                    value.height.is_finite() && value.layers.is_none_or(|rgb| rgb.map(u16::from).iter().sum::<u16>() <= 255)
                }
            }
    }
}

#[derive(Default, Clone, PartialEq)]
pub(super) struct Delta {
    pub removed: BTreeMap<(u32, PlantId), [f32; 3]>,
    pub added: BTreeMap<PlantId, Addition>,
    paint: BTreeMap<u16, Paint>,
}

fn swap<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) -> Option<V> {
    match value {
        Some(v) => map.insert(key, v),
        None => map.remove(&key),
    }
}

impl Delta {
    fn replace(&mut self, record: Record) -> Record {
        match record {
            Record::Remove { id, seed, original } => {
                Record::Remove { id, seed, original: swap(&mut self.removed, (seed, id), original) }
            }
            Record::Add { id, plant } => Record::Add { id, plant: swap(&mut self.added, id, plant) },
            Record::Paint { vertex, value } => Record::Paint {
                vertex,
                value: swap(&mut self.paint, vertex_key(vertex).1, (value != Paint::default()).then_some(value))
                    .unwrap_or_default(),
            },
        }
    }
}

#[derive(Default)]
struct State {
    cells: BTreeMap<CellKey, Arc<Delta>>,
    saved: BTreeMap<CellKey, Arc<Delta>>,
    dirty: BTreeSet<CellKey>,
    revision: u64,
    changed: BTreeMap<CellKey, u64>,
}

impl State {
    fn dirty(&mut self, key: CellKey) {
        if self.cells.get(&key) == self.saved.get(&key) {
            self.dirty.remove(&key);
        } else {
            self.dirty.insert(key);
        }
    }

    fn publish(&mut self, key: CellKey, cell: Delta) {
        let old = self.cells.get(&key).cloned().unwrap_or_default();
        if *old == cell {
            return;
        }
        self.revision += 1;
        self.changed.insert(key, self.revision);
        // Neighbours sample crowns up to 32 m across a shared edge. A
        // changed vertex can affect normals and roots on either side too.
        let mut touch = |p: [f32; 3], margin: f32| {
            for z in -1..=1 {
                for x in -1..=1 {
                    let node = Node { x: key[0] + x, z: key[1] + z, level: 0 };
                    if node.distance(glam::Vec2::new(p[0], p[2])) <= margin {
                        self.changed.insert([node.x, node.z], self.revision);
                    }
                }
            }
        };
        for (a, b) in [(&*old, &cell), (&cell, &*old)] {
            for (id, p) in &a.removed {
                if id.1.layer == Layer::Tree && b.removed.get(id) != Some(p) {
                    touch(*p, 32.0);
                }
            }
            for (id, p) in &a.added {
                if id.layer == Layer::Tree && b.added.get(id) != Some(p) {
                    touch(p.position, 32.0);
                }
            }
            for (&i, p) in &a.paint {
                if b.paint.get(&i) != Some(p) {
                    let x = key[0] * SIDE + i32::from(i) % SIDE;
                    let z = key[1] * SIDE + i32::from(i) / SIDE;
                    touch([(2 * x) as f32, 0.0, (2 * z) as f32], if p.height != 0.0 { 17.0 } else { 0.0 });
                }
            }
        }
        swap(&mut self.cells, key, (cell != Delta::default()).then(|| Arc::new(cell)));
        self.dirty(key);
    }
}

struct Shared {
    source: Arc<dyn ContentSource>,
    directory: String,
    state: RwLock<State>,
    disk: Mutex<()>,
}

#[derive(Clone)]
pub struct Edits(Arc<Shared>);

impl Edits {
    pub(super) fn plants(&self) -> Vec<(CellKey, Arc<Delta>)> {
        self.0
            .state
            .read()
            .unwrap()
            .cells
            .iter()
            .filter(|(_, d)| !d.added.is_empty() || !d.removed.is_empty())
            .map(|(&k, d)| (k, d.clone()))
            .collect()
    }
    pub fn open(store: &ContentStore, directory: &str) -> io::Result<Self> {
        let source = store.source();
        let directory = directory.trim_end_matches(['/', '\\']).replace('\\', "/");
        let mut state = State::default();
        if !directory.is_empty() {
            for key in files::keys(&*source, &directory) {
                let cell = files::load(&*source, &directory, key)?;
                if cell != Delta::default() {
                    state.cells.insert(key, Arc::new(cell));
                }
            }
            state.saved = state.cells.clone();
        }
        Ok(Self(Arc::new(Shared { source, directory, state: RwLock::new(state), disk: Mutex::new(()) })))
    }

    pub fn apply(&self, stroke: Stroke) -> io::Result<Stroke> {
        if !stroke.0.iter().all(Record::valid) {
            return Err(invalid());
        }
        let mut state = self.0.state.write().unwrap();
        let mut next = BTreeMap::new();
        let mut inverse = Vec::with_capacity(stroke.0.len());
        for record in stroke.0 {
            let key = record.cell();
            let cell = next.entry(key).or_insert_with(|| state.cells.get(&key).map_or_else(Delta::default, |d| (**d).clone()));
            inverse.push(cell.replace(record));
        }
        for (key, cell) in next {
            state.publish(key, cell);
        }
        inverse.reverse();
        Ok(Stroke(inverse))
    }

    pub fn paint(&self, vertex: CellKey) -> Paint {
        let (key, i) = vertex_key(vertex);
        self.0.state.read().unwrap().cells.get(&key).and_then(|c| c.paint.get(&i)).copied().unwrap_or_default()
    }

    pub fn unsaved_cells(&self) -> Vec<CellKey> {
        self.0.state.read().unwrap().dirty.iter().copied().collect()
    }

    pub fn save(&self) -> io::Result<Vec<PathBuf>> {
        let _guard = self.0.disk.lock().unwrap();
        let snapshot: Vec<_> = {
            let state = self.0.state.read().unwrap();
            state.dirty.iter().map(|&k| (k, state.saved.get(&k).cloned(), state.cells.get(&k).cloned())).collect()
        };
        let mut paths = Vec::new();
        for (key, old, new) in snapshot {
            files::save(&*self.0, key, old.as_deref(), new.as_deref(), &mut paths)?;
            let mut state = self.0.state.write().unwrap();
            swap(&mut state.saved, key, new);
            state.dirty(key);
        }
        Ok(paths)
    }

    pub fn reload(&self, cells: &[CellKey]) -> io::Result<()> {
        let _guard = self.0.disk.lock().unwrap();
        let mut next = BTreeMap::new();
        for &key in cells {
            next.insert(key, files::load(&*self.0.source, &self.0.directory, key)?);
        }
        let mut state = self.0.state.write().unwrap();
        if cells.iter().any(|k| state.dirty.contains(k)) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "unsaved landscape changes"));
        }
        for (key, cell) in next {
            state.publish(key, cell);
            let current = state.cells.get(&key).cloned();
            swap(&mut state.saved, key, current);
            state.dirty.remove(&key);
        }
        Ok(())
    }

    pub(super) fn revision(&self) -> u64 {
        self.0.state.read().unwrap().revision
    }

    pub(super) fn crowns(&self) -> BTreeSet<CellKey> {
        let state = self.0.state.read().unwrap();
        let mut out = BTreeSet::new();
        for (&[x, z], cell) in &state.cells {
            if cell.removed.keys().any(|(_, id)| id.layer == Layer::Tree) || cell.added.keys().any(|id| id.layer == Layer::Tree) {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        out.insert([x + dx, z + dz]);
                    }
                }
            }
        }
        out
    }

    pub(super) fn changed_since(&self, revision: u64) -> (u64, Vec<CellKey>) {
        let state = self.0.state.read().unwrap();
        (state.revision, state.changed.iter().filter_map(|(&k, &r)| (r > revision).then_some(k)).collect())
    }
    pub(super) fn snapshot(&self, node: Node) -> Snapshot {
        let state = self.0.state.read().unwrap();
        let end = 1 << node.level;
        Snapshot(
            state
                .cells
                .range([node.x - 1, i32::MIN]..=[node.x + end, i32::MAX])
                .filter(|(k, _)| (node.z - 1..=node.z + end).contains(&k[1]))
                .map(|(&k, d)| (k, d.clone()))
                .collect(),
        )
    }
}

#[derive(Default)]
pub(super) struct Snapshot(BTreeMap<CellKey, Arc<Delta>>);

impl Snapshot {
    pub fn has_paint(&self) -> bool {
        self.0.values().any(|d| !d.paint.is_empty())
    }
    pub fn raised(&self) -> bool {
        self.0.values().any(|d| d.paint.values().any(|p| p.height != 0.0))
    }

    // The usual eight metre edge omits three vertices between samples.
    // Both owners must keep a finer edge when one of those vertices moves.
    pub fn fine_edge(&self, node: Node) -> bool {
        if node.level != 0 {
            return false;
        }
        let side = SIDE as u16;
        self.0.iter().any(|(&[x, z], d)| {
            d.paint.iter().any(|(&i, p)| {
                if p.height == 0.0 {
                    return false;
                }
                let u = (x - node.x) * SIDE + i32::from(i % side);
                let v = (z - node.z) * SIDE + i32::from(i / side);
                let fine = |n| (0..SIDE).contains(&n) && n % 4 != 0;
                (matches!(u, 0 | SIDE) && fine(v)) || (matches!(v, 0 | SIDE) && fine(u))
            })
        })
    }
    pub fn neighbours(&self) -> impl Iterator<Item = &Delta> {
        self.0.values().map(Arc::as_ref)
    }
    pub fn slope(&self, p: glam::Vec2) -> glam::Vec2 {
        let diff = |axis| (self.sample(p + axis).height - self.sample(p - axis).height) * 0.25;
        glam::Vec2::new(diff(glam::Vec2::X * 2.0), diff(glam::Vec2::Y * 2.0))
    }
    pub fn cell(&self, node: Node) -> Option<&Delta> {
        self.0.get(&[node.x, node.z]).map(Arc::as_ref)
    }
    pub fn sample(&self, p: glam::Vec2) -> Paint {
        if self.0.is_empty() {
            return Paint::default();
        }
        let (key, i) = vertex_key((p * 0.5).round().as_ivec2().to_array());
        self.0.get(&key).and_then(|c| c.paint.get(&i)).copied().unwrap_or_default()
    }
}
