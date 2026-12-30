//! Sparse landscape changes. A stroke contains only the records it replaces.
//! The viewport and the save worker hold snapshots of immutable cells.
use super::Node;
use crate::content::{ContentSource, ContentStore};
use crate::core::diagnostics::SlowRender;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock, RwLockWriteGuard, Weak};

mod files;
#[cfg(test)]
mod tests;

pub type CellKey = [i32; 2];
pub const MAX_PREPARED_TILES: usize = 128;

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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub height: f32,
    pub grass: Option<u8>,
    pub layers: Option<[u8; 3]>,
    /// Coverage of the premultiplied brush values, with the rest supplied by the procedural terrain.
    pub grass_mix: u8,
    pub layer_mix: u8,
}

impl Default for Paint {
    fn default() -> Self {
        Self { height: 0.0, grass: None, layers: None, grass_mix: 255, layer_mix: 255 }
    }
}

impl Paint {
    pub fn on(self, mut generated: [u8; 4]) -> [u8; 4] {
        let blend = |base: u8, paint: u8, mix: u8| {
            let natural = (u16::from(base) * u16::from(255 - mix) + 127) / 255;
            (natural as u8).saturating_add(paint)
        };
        if let Some(rgb) = self.layers {
            let mut left = 255;
            for (base, paint) in generated[..3].iter_mut().zip(rgb) {
                *base = blend(*base, paint, self.layer_mix).min(left);
                left -= *base;
            }
        }
        if let Some(grass) = self.grass {
            generated[3] = blend(generated[3], grass, self.grass_mix);
        }
        generated
    }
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

    /// The tiles written by this stroke.
    pub fn cells(&self) -> BTreeSet<CellKey> {
        self.0.iter().map(Record::cell).collect()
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
                    value.height.is_finite()
                        && value.layers.map_or(value.layer_mix == 255, |rgb| rgb.map(u16::from).iter().sum::<u16>() <= u16::from(value.layer_mix))
                        && value.grass.map_or(value.grass_mix == 255, |grass| grass <= value.grass_mix)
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
    fn history_bytes(&self) -> usize {
        self.paint.len() * std::mem::size_of::<(u16, Paint)>()
            + self.removed.len() * std::mem::size_of::<((u32, PlantId), [f32; 3])>()
            + self.added.values().map(|plant| std::mem::size_of::<(PlantId, Addition)>() + plant.model.len()).sum::<usize>()
    }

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

#[derive(Clone, Default)]
struct State {
    index: BTreeMap<CellKey, files::Contents>,
    recent: VecDeque<CellKey>,
    cells: BTreeMap<CellKey, Arc<Delta>>,
    saved: BTreeMap<CellKey, Arc<Delta>>,
    dirty: BTreeSet<CellKey>,
    writing: BTreeMap<CellKey, usize>,
    revision: u64,
    saved_version: u64,
    changed: BTreeMap<CellKey, u64>,
    owner: Option<PathBuf>,
    painting: usize,
    writers: BTreeMap<CellKey, [(Option<PathBuf>, u64); 2]>,
}

impl State {
    fn owner(&self) -> Option<&std::path::Path> {
        (self.painting > 0 || !self.dirty.is_empty() || !self.writing.is_empty()).then_some(self.owner.as_deref()).flatten()
    }

    fn admit(&self, scene: &std::path::Path) -> io::Result<()> {
        if let Some(owner) = self.owner().filter(|owner| *owner != scene) {
            return Err(io::Error::other(OwnedBy(owner.to_path_buf())));
        }
        Ok(())
    }

    fn written_by(&mut self, key: CellKey, scene: Option<&std::path::Path>) {
        let writers = self.writers.entry(key).or_default();
        if writers[0].0.as_deref() != scene {
            writers.swap(0, 1);
        }
        writers[0] = (scene.map(std::path::Path::to_path_buf), self.revision);
    }

    fn edited_elsewhere(&self, keys: &BTreeSet<CellKey>, scene: &std::path::Path, since: u64) -> bool {
        keys.iter().filter_map(|key| self.writers.get(key)).flatten()
            .any(|(author, revision)| *revision > since && author.as_deref() != Some(scene))
    }

    fn remember(&mut self, key: CellKey) {
        self.recent.retain(|old| *old != key);
        self.recent.push_back(key);
    }

    fn trim(&mut self) {
        // A near cell and its neighbours share these records. Changes that have not been saved stay resident.
        const CACHED: usize = 128;
        let kept = |key: &CellKey| self.dirty.contains(key) || self.writing.contains_key(key);
        let clean = self.recent.iter().filter(|key| !kept(key)).count();
        let mut excess = clean.saturating_sub(CACHED);
        self.recent.retain(|key| {
            if excess == 0 || kept(key) {
                return true;
            }
            excess -= 1;
            self.cells.remove(key);
            self.saved.remove(key);
            false
        });
    }

    fn is_cold(&self, key: &CellKey) -> bool {
        self.index.contains_key(key) && !self.recent.contains(key) && !self.dirty.contains(key) && !self.writing.contains_key(key)
    }

    fn recorded(&mut self, key: CellKey, value: Option<Arc<Delta>>) {
        self.saved_version = self.saved_version.wrapping_add(1);
        swap(&mut self.index, key, value.as_deref().map(files::Contents::of));
        swap(&mut self.saved, key, value);
        self.remember(key);
        self.dirty(key);
    }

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
        let neighbours = changed_neighbours(key, &old, &cell);
        self.publish_cell(key, (cell != Delta::default()).then(|| Arc::new(cell)), neighbours);
        self.dirty(key);
    }

    fn publish_cell(&mut self, key: CellKey, cell: Option<Arc<Delta>>, neighbours: [bool; 9]) {
        self.revision += 1;
        self.changed.insert(key, self.revision);
        for (at, changed) in neighbours.into_iter().enumerate() {
            if changed {
                let near = [key[0] + at as i32 % 3 - 1, key[1] + at as i32 / 3 - 1];
                self.changed.insert(near, self.revision);
            }
        }
        swap(&mut self.cells, key, cell);
    }
}

fn changed_neighbours(key: CellKey, old: &Delta, cell: &Delta) -> [bool; 9] {
    // Neighbours sample crowns up to 32 m across a shared edge. A
    // changed vertex can affect normals and roots on either side too.
    let mut neighbours = [false; 9];
    let mut touch = |p: [f32; 3], margin: f32| {
        for z in -1..=1 {
            for x in -1..=1 {
                let node = Node { x: key[0] + x, z: key[1] + z, level: 0 };
                if node.distance(glam::Vec2::new(p[0], p[2])) <= margin {
                    neighbours[((z + 1) * 3 + x + 1) as usize] = true;
                }
            }
        }
    };
    for (a, b) in [(old, cell), (cell, old)] {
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
    neighbours
}

struct Shared {
    source: Arc<dyn ContentSource>,
    directory: String,
    old_files: Vec<String>,
    state: RwLock<State>,
    disk: Mutex<()>,
    saving: Mutex<()>,
    watched: Mutex<Option<files::Stamps>>,
    unread: Mutex<BTreeMap<CellKey, Option<files::Stamp>>>,
}

static OPEN: OnceLock<Mutex<BTreeMap<PathBuf, Weak<Shared>>>> = OnceLock::new();

#[derive(Clone)]
struct SavingCell {
    key: CellKey,
    before: Option<Arc<Delta>>,
    after: Option<Arc<Delta>>,
}

struct TurnedTile {
    key: CellKey,
    before: Option<Arc<Delta>>,
    after: Option<Arc<Delta>>,
    neighbours: [bool; 9],
}

/// The two sides of a prepared stroke, kept as tile snapshots for fast Undo and Redo.
#[derive(Clone)]
pub struct TileHistory {
    tiles: Arc<[TurnedTile]>,
    bytes: usize,
    back: bool,
}

impl TileHistory {
    pub fn bytes(&self) -> usize { self.bytes }
}

fn same_tile(a: Option<&Arc<Delta>>, b: Option<&Arc<Delta>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || **a == **b,
        (None, None) => true,
        _ => false,
    }
}

struct PreparedCell {
    saved: Option<Arc<Delta>>,
    dirty: bool,
}

/// Complete replacement tiles and their Undo records, built on a worker.
pub struct PreparedStroke {
    edits: Edits,
    scene: PathBuf,
    revision: u64,
    saved_version: u64,
    cells: Vec<PreparedCell>,
    history: TileHistory,
    records: usize,
}

impl PreparedStroke {
    pub fn tile_count(&self) -> usize {
        self.cells.len()
    }

    pub fn record_count(&self) -> usize {
        self.records
    }

    /// Publishes every prepared tile together. Readers see either side of the stroke.
    pub fn apply(self) -> io::Result<(TileHistory, u64)> {
        let _time = SlowRender::scope("landscape edits", "commit prepared stroke");
        let mut state = self.edits.0.state.write().unwrap();
        state.admit(&self.scene)?;
        if state.painting != 0 {
            return Err(io::Error::new(io::ErrorKind::ResourceBusy, "The landscape is being painted right now. Try again."));
        }
        if state.revision != self.revision || state.saved_version != self.saved_version {
            return Err(changed_while_preparing());
        }
        if self.history.tiles.iter().zip(&self.cells).any(|(turn, cell)| {
            let key = turn.key;
            !state.is_cold(&key) && !same_tile(state.saved.get(&key), cell.saved.as_ref())
        }) {
            return Err(changed_while_preparing());
        }
        state.owner = Some(self.scene.clone());
        for (turn, cell) in self.history.tiles.iter().zip(self.cells) {
            let key = turn.key;
            if let Some(saved) = cell.saved {
                state.saved.entry(key).or_insert(saved);
            }
            state.publish_cell(key, turn.after.clone(), turn.neighbours);
            state.written_by(key, Some(&self.scene));
            if cell.dirty {
                state.dirty.insert(key);
            } else {
                state.dirty.remove(&key);
                state.remember(key);
            }
        }
        state.trim();
        Ok((self.history, state.revision))
    }
}

fn changed_while_preparing() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "The landscape changed while the stroke was being prepared.")
}

fn stopped_editing() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Stopped. Nothing was changed.")
}

/// The disk and the editor both changed these tiles since they were last read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveConflict {
    pub directory: String,
    pub cells: Vec<CellKey>,
}

impl std::fmt::Display for SaveConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Landscape tiles in {} changed on disk while they had unsaved edits.", self.directory)
    }
}

impl std::error::Error for SaveConflict {}

#[derive(Default)]
pub struct Refreshed {
    pub changed: bool,
    pub conflict: Option<SaveConflict>,
    pub recovered: Option<String>,
    pub unread: Vec<String>,
}

#[derive(Debug)]
pub struct OwnedBy(pub PathBuf);

impl std::fmt::Display for OwnedBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "This landscape has unsaved edits in {}. Save or discard them there first.", self.0.display())
    }
}

impl std::error::Error for OwnedBy {}

/// Holds the folder while a viewport brush is down, including before the first dab.
pub struct BrushLease(Edits);

impl Drop for BrushLease {
    fn drop(&mut self) {
        self.0.0.state.write().unwrap().painting -= 1;
    }
}

#[derive(Clone)]
pub struct Edits(Arc<Shared>);

/// A recovery copy holds the changed tiles and their expected versions on disk.
#[derive(Clone)]
pub struct LandscapeBackup(Arc<[SavingCell]>);

impl LandscapeBackup {
    pub fn write(&self, copy: &std::path::Path) -> io::Result<()> {
        files::write_backup(copy, &self.0)
    }
}

/// The tile values at the moment a save is requested. Painting can continue while the request waits or writes.
pub struct TileSave {
    edits: Edits,
    tiles: Vec<(CellKey, Option<Arc<Delta>>)>,
}

impl TileSave {
    pub fn write(self, overwrite: &[CellKey]) -> io::Result<Vec<PathBuf>> {
        let _time = SlowRender::scope("landscape edits", "save cells");
        let store = &self.edits.0;
        let _saving = store.saving.lock().unwrap();
        let snapshot: Vec<_> = {
            let state = store.state.read().unwrap();
            self.tiles.iter().filter_map(|(key, after)| {
                let before = state.saved.get(key).cloned();
                (before != *after).then(|| SavingCell { key: *key, before, after: after.clone() })
            }).collect()
        };
        let committed = files::save(store, &snapshot, overwrite)?;
        if let Some(watched) = store.watched.lock().unwrap().as_mut() {
            for (key, stamp) in committed.stamps {
                swap(watched, key, stamp);
            }
        }
        let mut state = store.state.write().unwrap();
        for cell in snapshot {
            state.recorded(cell.key, cell.after);
        }
        Ok(committed.paths)
    }
}

impl Drop for TileSave {
    fn drop(&mut self) {
        let mut state = self.edits.0.state.write().unwrap();
        for (key, _) in &self.tiles {
            let count = state.writing.get_mut(key).expect("a pending tile");
            *count -= 1;
            if *count == 0 {
                state.writing.remove(key);
            }
        }
        state.trim();
    }
}

impl Edits {
    /// Whether two references see the same live changes.
    pub fn same_store(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn directory(&self) -> &str {
        &self.0.directory
    }

    pub fn disk_directory(&self) -> Option<PathBuf> {
        self.0.source.disk_path(&self.0.directory)
    }

    pub fn owner(&self) -> Option<PathBuf> {
        self.0.state.read().unwrap().owner().map(std::path::Path::to_path_buf)
    }

    pub fn backup(&self) -> LandscapeBackup {
        let state = self.0.state.read().unwrap();
        LandscapeBackup(state.dirty.iter().map(|&key| SavingCell {
            key, before: state.saved.get(&key).cloned(), after: state.cells.get(&key).cloned(),
        }).collect::<Vec<_>>().into())
    }

    pub fn recover_unsaved(&self, copy: &std::path::Path, scene: &std::path::Path) -> io::Result<()> {
        let saved = files::read_backup(copy)?;
        let _saving = self.0.saving.lock().unwrap();
        let _disk = self.0.disk.lock().unwrap();
        let pending = files::pending(&*self.0.source, &self.0.directory)?;
        let mut recovered = Vec::new();
        for cell in saved {
            let on_disk = files::load(&*self.0.source, &self.0.directory, cell.key, &pending)?;
            let matches = cell.after.as_deref().map_or_else(|| on_disk == Delta::default(), |after| *after == on_disk);
            if !matches { recovered.push(cell); }
        }
        let mut state = self.0.state.write().unwrap();
        state.admit(scene)?;
        for cell in recovered {
            let value = cell.after.map_or_else(Delta::default, Arc::unwrap_or_clone);
            state.recorded(cell.key, cell.before);
            state.publish(cell.key, value);
            state.written_by(cell.key, Some(scene));
        }
        state.owner = Some(scene.to_owned());
        state.trim();
        Ok(())
    }

    pub fn hold_brush(&self, scene: &std::path::Path) -> io::Result<BrushLease> {
        let mut state = self.0.state.write().unwrap();
        state.admit(scene)?;
        state.owner = Some(scene.to_owned());
        state.painting += 1;
        Ok(BrushLease(self.clone()))
    }

    /// Drops the owner's unsaved values. Other documents still see this store with its saved values.
    pub fn discard_from(&self, scene: &std::path::Path) {
        let mut state = self.0.state.write().unwrap();
        if state.owner() != Some(scene) || !state.writing.is_empty() { return; }
        let dirty: Vec<_> = state.dirty.iter().copied().collect();
        for key in dirty {
            let saved = state.saved.get(&key).map_or_else(Delta::default, |tile| (**tile).clone());
            state.publish(key, saved);
            state.written_by(key, Some(scene));
        }
        state.trim();
    }

    /// Renames the scene that owns or previously wrote strokes in this landscape.
    pub fn rename_scene(&self, old: &std::path::Path, new: &std::path::Path) {
        let mut state = self.0.state.write().unwrap();
        if state.owner.as_deref() == Some(old) {
            state.owner = Some(new.to_owned());
        }
        for (scene, _) in state.writers.values_mut().flatten() {
            if scene.as_deref() == Some(old) {
                *scene = Some(new.to_owned());
            }
        }
    }

    /// Takes on another path after the directory itself was moved.
    pub fn after_move(&self, directory: &str) -> Self {
        let _saving = self.0.saving.lock().unwrap();
        let _disk = self.0.disk.lock().unwrap();
        let mut state = self.0.state.read().unwrap().clone();
        state.writing.clear();
        let watched = self.0.watched.lock().unwrap().clone();
        let unread = self.0.unread.lock().unwrap().clone();
        let moved = Self(Arc::new(Shared { source: self.0.source.clone(), directory: directory.into(), old_files: self.0.old_files.clone(), state: RwLock::new(state), disk: Mutex::new(()), saving: Mutex::new(()), watched: Mutex::new(watched), unread: Mutex::new(unread) }));
        moved.register();
        moved
    }

    /// Prepares a copy of both saved and unsaved cells under another path. The copy is unwritten until it is saved.
    pub fn fork(&self, directory: &str, owner: &std::path::Path) -> io::Result<Self> {
        let _disk = self.0.disk.lock().unwrap();
        let current = self.0.state.read().unwrap();
        let keys: BTreeSet<_> = current.index.keys().chain(&current.dirty).copied().collect();
        let pending = files::pending(&*self.0.source, &self.0.directory)?;
        let mut state = State { owner: Some(owner.to_owned()), ..State::default() };
        for key in keys {
            let cell = if current.dirty.contains(&key) || current.recent.contains(&key) {
                current.cells.get(&key).cloned()
            } else {
                let cell = files::load(&*self.0.source, &self.0.directory, key, &pending)?;
                (cell != Delta::default()).then(|| Arc::new(cell))
            };
            if let Some(cell) = cell {
                state.cells.insert(key, cell);
                state.dirty.insert(key);
            }
        }
        let copy = Self(Arc::new(Shared { source: self.0.source.clone(), directory: directory.into(), old_files: vec![], state: RwLock::new(state), disk: Mutex::new(()), saving: Mutex::new(()), watched: Mutex::new(Some(files::Stamps::new())), unread: Mutex::default() }));
        copy.register();
        Ok(copy)
    }

    fn register(&self) {
        if let Some(path) = self.disk_directory() {
            OPEN.get_or_init(Mutex::default).lock().unwrap().insert(physical_path(&path), Arc::downgrade(&self.0));
        }
    }

    pub(super) fn plants(&self) -> Vec<(CellKey, Arc<Delta>)> {
        let keys: Vec<_> = self.0.state.read().unwrap().index.iter().filter_map(|(&key, flags)| flags.plants().then_some(key)).collect();
        let mut state = self.hold_or_report(&keys);
        let plants = state.cells.iter().filter(|(_, delta)| !delta.added.is_empty() || !delta.removed.is_empty())
            .map(|(&key, delta)| (key, delta.clone())).collect();
        state.trim();
        plants
    }
    pub fn open(store: &ContentStore, directory: &str) -> io::Result<Self> {
        let _time = SlowRender::scope("landscape edits", "index cells");
        let source = store.source();
        let directory = directory.trim_end_matches(['/', '\\']).replace('\\', "/");
        let (index, old_files) = if directory.is_empty() { Default::default() } else { files::index(&*source, &directory)? };
        let state = State { index, ..State::default() };
        Ok(Self(Arc::new(Shared { source, directory, old_files, state: RwLock::new(state), disk: Mutex::new(()), saving: Mutex::new(()), watched: Mutex::default(), unread: Mutex::default() })))
    }

    /// Editor documents share a live store when they refer to the same folder on disk.
    pub fn open_shared(store: &ContentStore, directory: &str) -> io::Result<Self> {
        if directory.is_empty() { return Self::open(store, directory); }
        let source = store.source();
        let Some(path) = source.disk_path(directory) else { return Self::open(store, directory) };
        let key = physical_path(&path);
        if let Some(root) = source.disk_path("") && !key.starts_with(physical_path(&root)) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "landscape edits must stay in the project"));
        }
        let registry = OPEN.get_or_init(Mutex::default);
        if let Some(shared) = registry.lock().unwrap().get(&key).and_then(Weak::upgrade) {
            return Ok(Self(shared));
        }
        let stamps = files::stamps(&key)?;
        let loaded = Self::open(store, directory)?;
        *loaded.0.watched.lock().unwrap() = stamps;
        let mut open = registry.lock().unwrap();
        if let Some(shared) = open.get(&key).and_then(Weak::upgrade) {
            return Ok(Self(shared));
        }
        open.retain(|_, shared| shared.strong_count() > 0);
        open.insert(key, Arc::downgrade(&loaded.0));
        Ok(loaded)
    }

    /// A diagnostic for old files whose contents are left alone.
    pub fn old_file_warning(&self) -> Option<String> {
        let (first, others) = self.0.old_files.split_first()?;
        let path = format!("{}/{}", self.0.directory, first);
        Some(match others.len() {
            0 => format!("Landscape edits in {path} use an older format and are not loaded."),
            1 => format!("Landscape edits in {path} and 1 more file use an older format and are not loaded."),
            count => format!("Landscape edits in {path} and {count} more files use an older format and are not loaded."),
        })
    }

    /// Rolls back an unfinished save before a project is published.
    pub fn recover_directory(directory: &std::path::Path) -> io::Result<bool> {
        files::recover(directory, true)
    }

    fn remember_unread(&self, key: CellKey) -> bool {
        let stamp = files::stamp(&*self.0.source, &self.0.directory, key);
        self.0.unread.lock().unwrap().insert(key, stamp) != Some(stamp)
    }

    fn report_unread(&self, key: CellKey, error: &io::Error) {
        if self.remember_unread(key) {
            crate::core::log_warning!("{error}");
        }
    }

    /// Serializes loads into the brush cache. Tiles being saved are pinned and never cold.
    fn cache(&self, keys: &[CellKey], goes_on: &dyn Fn() -> bool) -> io::Result<()> {
        let cold: Vec<_> = {
            let state = self.0.state.read().unwrap();
            keys.iter().copied().filter(|key| state.is_cold(key)).collect()
        };
        let mut read = Vec::with_capacity(cold.len());
        let mut failed = BTreeSet::new();
        let mut error = None;
        let pending = if cold.is_empty() { files::Pending::new() } else { files::pending(&*self.0.source, &self.0.directory)? };
        for key in cold {
            if !goes_on() {
                return Err(stopped_editing());
            }
            match files::load(&*self.0.source, &self.0.directory, key, &pending) {
                Ok(cell) if cell == Delta::default() => {}
                Ok(cell) => read.push((key, Arc::new(cell))),
                Err(why) => {
                    failed.insert(key);
                    self.report_unread(key, &why);
                    error.get_or_insert(why);
                }
            }
        }
        let mut state = self.0.state.write().unwrap();
        for (key, cell) in read {
            state.cells.insert(key, cell.clone());
            state.saved.insert(key, cell);
        }
        for &key in keys {
            if state.index.contains_key(&key) && !failed.contains(&key) {
                state.remember(key);
            }
        }
        error.map_or(Ok(()), Err)
    }

    fn hold_cells(&self, keys: &[CellKey]) -> io::Result<RwLockWriteGuard<'_, State>> {
        self.hold_cells_until(keys, &|| true)
    }

    fn hold_cells_until(&self, keys: &[CellKey], goes_on: &dyn Fn() -> bool) -> io::Result<RwLockWriteGuard<'_, State>> {
        let state = self.0.state.write().unwrap();
        if !keys.iter().any(|key| state.is_cold(key)) {
            return Ok(state);
        }
        drop(state);
        let _disk = self.0.disk.lock().unwrap();
        loop {
            self.cache(keys, goes_on)?;
            let state = self.0.state.write().unwrap();
            if !keys.iter().any(|key| state.is_cold(key)) {
                return Ok(state);
            }
        }
    }

    fn hold_or_report(&self, keys: &[CellKey]) -> RwLockWriteGuard<'_, State> {
        self.hold_cells(keys).unwrap_or_else(|_| self.0.state.write().unwrap())
    }

    pub fn apply(&self, stroke: Stroke) -> io::Result<Stroke> {
        self.apply_as(stroke, None, None).map(|(inverse, _)| inverse)
    }

    pub fn apply_from(&self, scene: &std::path::Path, stroke: Stroke, history_since: Option<u64>) -> io::Result<(Stroke, u64)> {
        self.apply_as(stroke, Some(scene), history_since)
    }

    /// Checks who may paint and gets the version to use when committing a prepared stroke.
    pub fn revision_for(&self, scene: &std::path::Path) -> io::Result<u64> {
        let state = self.0.state.read().unwrap();
        state.admit(scene)?;
        if state.painting != 0 {
            return Err(io::Error::new(io::ErrorKind::ResourceBusy, "The landscape is being painted right now. Try again."));
        }
        Ok(state.revision)
    }

    /// Reads the starting tiles and reduces a stroke to complete replacements, without publishing them.
    pub fn prepare_at_revision(&self, scene: &std::path::Path, stroke: Stroke, revision: u64, goes_on: &dyn Fn() -> bool) -> io::Result<PreparedStroke> {
        let keys: Vec<_> = stroke.cells().into_iter().collect();
        if keys.len() > MAX_PREPARED_TILES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!(
                "This stroke needs {} tiles. Paint in shorter sections of at most {MAX_PREPARED_TILES} tiles.",
                keys.len()
            )));
        }
        let (mut tiles, saved_version) = {
            let state = self.hold_cells_until(&keys, goes_on)?;
            state.admit(scene)?;
            if state.revision != revision {
                return Err(changed_while_preparing());
            }
            let tiles = keys.into_iter().map(|key| (key, (state.cells.get(&key).cloned(), state.saved.get(&key).cloned()))).collect::<BTreeMap<_, _>>();
            (tiles, state.saved_version)
        };
        let mut next = BTreeMap::new();
        let mut records = 0;
        for record in stroke.0 {
            if !goes_on() {
                return Err(stopped_editing());
            }
            if !record.valid() {
                return Err(invalid());
            }
            let key = record.cell();
            let cell = next.entry(key).or_insert_with(|| tiles[&key].0.as_deref().cloned().unwrap_or_default());
            let back = cell.replace(record.clone());
            if back != record {
                records += 1;
            }
        }
        let mut cells = Vec::with_capacity(next.len());
        let mut turns = Vec::with_capacity(next.len());
        let mut bytes = 0;
        for (key, after) in next {
            if !goes_on() {
                return Err(stopped_editing());
            }
            let (before, saved) = tiles.remove(&key).expect("a prepared tile");
            let empty = Delta::default();
            let old = before.as_deref().unwrap_or(&empty);
            if *old != after {
                let neighbours = changed_neighbours(key, old, &after);
                bytes += old.history_bytes() + after.history_bytes();
                let after = (after != Delta::default()).then(|| Arc::new(after));
                let dirty = !same_tile(saved.as_ref(), after.as_ref());
                turns.push(TurnedTile { key, before, after, neighbours });
                cells.push(PreparedCell { saved, dirty });
            }
        }
        let history = TileHistory { tiles: turns.into(), bytes, back: true };
        Ok(PreparedStroke { edits: self.clone(), scene: scene.to_owned(), revision, saved_version, cells, history, records })
    }

    /// Publishes the other half of a prepared stroke without rereading any evicted tiles.
    pub fn apply_tile_history(&self, scene: &std::path::Path, mut history: TileHistory, since: u64) -> io::Result<(TileHistory, u64)> {
        let _time = SlowRender::scope("landscape edits", "turn prepared stroke");
        let mut state = self.0.state.write().unwrap();
        let keys = history.tiles.iter().map(|tile| tile.key).collect();
        if state.edited_elsewhere(&keys, scene, since) {
            return Err(io::Error::other("Another scene or program has edited a tile in this stroke since it was made."));
        }
        state.admit(scene)?;
        let sides = |tile: &TurnedTile| if history.back {
            (tile.after.clone(), tile.before.clone())
        } else {
            (tile.before.clone(), tile.after.clone())
        };
        // A tile that left the cache was clean. Its expected value comes from the history, so the
        // next save can still compare it with the file and refuse an external change.
        if history.tiles.iter().any(|tile| {
            let (here, _) = sides(tile);
            !state.is_cold(&tile.key) && !same_tile(state.cells.get(&tile.key), here.as_ref())
        }) {
            return Err(io::Error::other("A tile in this stroke no longer has the expected paint."));
        }
        state.owner = Some(scene.to_owned());
        for tile in history.tiles.iter() {
            let key = tile.key;
            let (here, next) = sides(tile);
            if state.is_cold(&key) {
                swap(&mut state.saved, key, here);
            }
            let dirty = !same_tile(state.saved.get(&key), next.as_ref());
            state.publish_cell(key, next, tile.neighbours);
            state.written_by(key, Some(scene));
            if dirty {
                state.dirty.insert(key);
            } else {
                state.dirty.remove(&key);
                state.remember(key);
            }
        }
        state.trim();
        history.back = !history.back;
        Ok((history, state.revision))
    }

    fn apply_as(&self, stroke: Stroke, scene: Option<&std::path::Path>, history_since: Option<u64>) -> io::Result<(Stroke, u64)> {
        if !stroke.0.iter().all(Record::valid) {
            return Err(invalid());
        }
        let keys = stroke.cells();
        let mut state = self.hold_cells(&keys.iter().copied().collect::<Vec<_>>())?;
        if let Some(scene) = scene {
            if history_since.is_some_and(|since| state.edited_elsewhere(&keys, scene, since)) {
                return Err(io::Error::other("Another scene or program has edited a tile in this stroke since it was made."));
            }
            state.admit(scene)?;
            state.owner = Some(scene.to_owned());
        }
        let mut next = BTreeMap::new();
        let mut inverse = Vec::with_capacity(stroke.0.len());
        for record in stroke.0 {
            let key = record.cell();
            let cell = next.entry(key).or_insert_with(|| state.cells.get(&key).map_or_else(Delta::default, |d| (**d).clone()));
            inverse.push(cell.replace(record));
        }
        for (key, cell) in next {
            let revision = state.revision;
            state.publish(key, cell);
            if state.revision != revision {
                state.written_by(key, scene);
            }
        }
        state.trim();
        inverse.reverse();
        Ok((Stroke(inverse), state.revision))
    }

    pub fn paint(&self, vertex: CellKey) -> Paint {
        let (key, i) = vertex_key(vertex);
        let mut state = self.hold_or_report(&[key]);
        let paint = state.cells.get(&key).and_then(|c| c.paint.get(&i)).copied().unwrap_or_default();
        state.trim();
        paint
    }

    /// Reads brush samples together so a dab does not reopen the same cell for each vertex.
    pub fn paint_values(&self, vertices: &[CellKey]) -> io::Result<Vec<Paint>> {
        self.paint_values_until(vertices, &|| true)
    }

    /// Like paint_values, with cancellation between reads of cold tiles.
    pub fn paint_values_until(&self, vertices: &[CellKey], goes_on: &dyn Fn() -> bool) -> io::Result<Vec<Paint>> {
        let keys: Vec<_> = vertices.iter().map(|vertex| vertex_key(*vertex).0).collect::<BTreeSet<_>>().into_iter().collect();
        let tiles: BTreeMap<_, _> = {
            let mut state = self.hold_cells_until(&keys, goes_on)?;
            let tiles = keys.iter().filter_map(|key| Some((*key, state.cells.get(key)?.clone()))).collect();
            state.trim();
            tiles
        };
        vertices.iter().enumerate().map(|(at, vertex)| {
            if at % 1024 == 0 && !goes_on() {
                return Err(stopped_editing());
            }
            let (key, index) = vertex_key(*vertex);
            Ok(tiles.get(&key).and_then(|cell| cell.paint.get(&index)).copied().unwrap_or_default())
        }).collect()
    }

    /// Whether at least one cell differs from what is saved.
    pub fn is_dirty(&self) -> bool {
        let state = self.0.state.read().unwrap();
        !state.dirty.is_empty() || !state.writing.is_empty()
    }

    pub fn unsaved_cells(&self) -> Vec<CellKey> {
        self.0.state.read().unwrap().dirty.iter().copied().collect()
    }

    pub fn save(&self) -> io::Result<Vec<PathBuf>> {
        self.save_replacing(&[])
    }

    /// Writes changed tiles, replacing only the specific conflicts the person chose to overwrite.
    pub fn save_replacing(&self, overwrite: &[CellKey]) -> io::Result<Vec<PathBuf>> {
        self.prepare_save().write(overwrite)
    }

    pub fn prepare_save(&self) -> TileSave {
        let mut state = self.0.state.write().unwrap();
        let keys: BTreeSet<_> = state.dirty.iter().chain(state.writing.keys()).copied().collect();
        let tiles = keys.into_iter().map(|key| (key, state.cells.get(&key).cloned())).collect::<Vec<_>>();
        for (key, _) in &tiles {
            *state.writing.entry(*key).or_default() += 1;
        }
        TileSave { edits: self.clone(), tiles }
    }

    pub fn reload(&self, cells: &[CellKey]) -> io::Result<()> {
        self.reload_cells(cells, false)
    }

    /// Takes the disk's version of the conflicting tiles after the person chooses Reload.
    pub fn reload_replacing(&self, cells: &[CellKey]) -> io::Result<()> {
        self.reload_cells(cells, true)
    }

    /// Picks up replaced, added and removed tiles on a worker. A journal may still need to be resolved by its writer.
    pub fn refresh(&self) -> io::Result<Refreshed> {
        let mut report = Refreshed::default();
        let Ok(_saving) = self.0.saving.try_lock() else { return Ok(report) };
        let Some(path) = self.disk_directory() else { return Ok(report) };
        if files::recover(&path, false)? {
            report.recovered = Some(format!("Restored the last complete landscape save in {}.", self.directory()));
        }
        let Some(current) = files::stamps(&path)? else { return Ok(report) };
        let _disk = self.0.disk.lock().unwrap();
        let mut watched = self.0.watched.lock().unwrap();
        let previous = watched.as_ref();
        let mut keys: BTreeSet<_> = current.keys().copied().collect();
        if let Some(previous) = previous {
            keys.extend(previous.keys().copied());
            keys.retain(|key| previous.get(key) != current.get(key));
        } else {
            keys.extend(self.0.state.read().unwrap().index.keys().copied());
        }
        let none = files::Pending::new();
        let read = keys.iter().map(|&key| (key, files::load(&*self.0.source, &self.0.directory, key, &none))).collect::<Vec<_>>();
        // If a writer arrived during the reads, wait for a stable listing before applying them.
        if !keys.is_empty() && files::stamps(&path)?.as_ref() != Some(&current) {
            return Ok(report);
        }
        let next = read.into_iter().filter_map(|(key, read)| {
            match read {
                Ok(tile) => Some((key, tile)),
                Err(why) => {
                    if self.remember_unread(key) { report.unread.push(why.to_string()); }
                    None
                }
            }
        }).collect::<Vec<_>>();
        let mut state = self.0.state.write().unwrap();
        let mut conflicts = Vec::new();
        let before = state.revision;
        for (key, on_disk) in next {
            let same_base = state.saved.get(&key).map_or_else(|| on_disk == Delta::default(), |saved| **saved == on_disk);
            if state.dirty.contains(&key) || state.writing.contains_key(&key) {
                if !same_base {
                    conflicts.push(key);
                }
                continue;
            }
            let was_indexed = state.index.contains_key(&key);
            let had_value = state.cells.contains_key(&key);
            let revision = state.revision;
            if was_indexed && !had_value && on_disk == Delta::default() {
                state.revision += 1;
                let revision = state.revision;
                state.changed.insert(key, revision);
            }
            state.publish(key, on_disk);
            if state.revision != revision {
                state.written_by(key, None);
            }
            let current = state.cells.get(&key).cloned();
            state.recorded(key, current);
        }
        state.trim();
        *watched = Some(current);
        report.changed = state.revision != before;
        report.conflict = (!conflicts.is_empty()).then(|| SaveConflict { directory: self.0.directory.clone(), cells: conflicts });
        Ok(report)
    }

    fn reload_cells(&self, cells: &[CellKey], discard: bool) -> io::Result<()> {
        let _saving = self.0.saving.lock().unwrap();
        let _guard = self.0.disk.lock().unwrap();
        let mut next = BTreeMap::new();
        let pending = files::pending(&*self.0.source, &self.0.directory)?;
        for &key in cells {
            next.insert(key, files::load(&*self.0.source, &self.0.directory, key, &pending)?);
        }
        let mut state = self.0.state.write().unwrap();
        if !discard && cells.iter().any(|k| state.dirty.contains(k)) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "unsaved landscape changes"));
        }
        for (key, cell) in next {
            let revision = state.revision;
            state.publish(key, cell);
            if state.revision != revision {
                state.written_by(key, None);
            }
            let current = state.cells.get(&key).cloned();
            state.recorded(key, current);
        }
        state.trim();
        Ok(())
    }

    pub(super) fn revision(&self) -> u64 {
        self.0.state.read().unwrap().revision
    }

    pub(super) fn crowns(&self) -> BTreeSet<CellKey> {
        let state = self.0.state.read().unwrap();
        let mut out = BTreeSet::new();
        let saved = state.index.iter().filter_map(|(key, flags)| (flags.trees() && !state.dirty.contains(key)).then_some(*key));
        let unsaved = state.dirty.iter().filter_map(|key| {
            state.cells.get(key).is_some_and(|cell| files::Contents::of(cell).trees()).then_some(*key)
        });
        for [x, z] in saved.chain(unsaved) {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    out.insert([x + dx, z + dz]);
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
        let end = 1 << node.level;
        let columns = [node.x - 1, i32::MIN]..=[node.x + end, i32::MAX];
        let in_rows = |key: &CellKey| (node.z - 1..=node.z + end).contains(&key[1]);
        if node.level != 0 {
            let state = self.0.state.read().unwrap();
            let mut cells: BTreeMap<_, _> = state.cells.range(columns.clone())
                .filter(|(key, cell)| in_rows(key) && files::Contents::of(cell).height())
                .map(|(&key, cell)| (key, cell.clone())).collect();
            let cold: Vec<_> = state.index.range(columns)
                .filter_map(|(&key, flags)| (in_rows(&key) && flags.height() && state.is_cold(&key)).then_some(key))
                .collect();
            drop(state);
            // Far meshes have their own short-lived samples. They cannot fill or lock the brush's cache.
            if !cold.is_empty() {
                let source = &*self.0.source;
                let directory = &self.0.directory;
                let pending = files::pending(source, directory);
                if let Ok(pending) = pending {
                    for key in cold {
                        match files::load(source, directory, key, &pending) {
                            Ok(cell) if files::Contents::of(&cell).height() => { cells.insert(key, Arc::new(cell)); }
                            Ok(_) => {}
                            Err(error) => self.report_unread(key, &error),
                        }
                    }
                }
            }
            return Snapshot(cells);
        }
        let keys: Vec<_> = self.0.state.read().unwrap().index.range(columns.clone())
            .filter_map(|(key, _)| in_rows(key).then_some(*key)).collect();
        let mut state = self.hold_or_report(&keys);
        let cells = state.cells.range(columns)
            .filter(|(key, _)| in_rows(key))
            .map(|(&key, cell)| (key, cell.clone())).collect();
        state.trim();
        Snapshot(cells)
    }
}

fn physical_path(path: &std::path::Path) -> PathBuf {
    path.ancestors().find_map(|ancestor| {
        let absolute = ancestor.canonicalize().ok()?;
        Some(absolute.join(path.strip_prefix(ancestor).ok()?))
    }).unwrap_or_else(|| path.to_path_buf())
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
