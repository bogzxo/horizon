//! Deterministic, atomic snapshots for [`World`] at a tick boundary.
//!
//! Snapshots are opt-in and zero-overhead for worlds that never take one: only a single
//! re-entrancy counter lives on [`World`]. Callers register typed encoders and decoders in
//! [`SnapshotCodecs`] (plain functions or closures with captured context) and call
//! [`World::snapshot`] / [`World::restore`] outside any active callback pass and with no pending
//! deferred commands.
//!
//! Raw non-serializable types (such as opaque `Box<dyn Any>` resources or live `InputState`) are
//! intentionally rejected with [`SnapshotError::UnknownResource`] /
//! [`SnapshotError::UnknownComponent`] rather than replaced with non-deterministic tokens.
use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet, VecDeque},
    fmt,
};

use glam::{Quat, Vec2, Vec3};
use horizon_core::Origin;

use crate::{Binding, Component, ComponentId, Entity, EntityId, Resources, Slot, Transform2D, Transform3D, TransformSample, World};
use crate::history::{ENTITIES, Parts};
use crate::transform3d::{Pose, Pose3D};

const MAGIC: &[u8; 8] = b"HZWSNAP2";
/// What a world with no 3D entity is written as, so it keeps the bytes it always had.
const VERSION_2D: u32 = 1;
/// Adds [`POSE_3D`].
const VERSION_3D: u32 = 2;

// What the occupancy byte of a slot says. Zero is a free slot.
const POSE_2D: u8 = 1;
const POSE_NONE: u8 = 2;
/// One 3D pose of 40 bytes takes the place of the two 2D ones: position, rotation (x, y, z, w) and
/// scale. Captured poses are not kept, so the first frame after a restore blends from nothing.
const POSE_3D: u8 = 3;

const MIN_TRANSFORM_BYTES: usize = 8 + 4 + 8 + 8 + 1 + 4 + 1 + 4;
const MIN_SAMPLE_BYTES: usize = 1 + 4 + MIN_TRANSFORM_BYTES;
const MIN_SLOT_BYTES: usize = 4 + 4 + MIN_SAMPLE_BYTES + MIN_SAMPLE_BYTES + 1;
const MIN_ENTITY_ID_BYTES: usize = 8 + 4 + 4;
const MIN_COMPONENT_ID_BYTES: usize = MIN_ENTITY_ID_BYTES + 8;
const MIN_COMPONENT_BYTES: usize = MIN_COMPONENT_ID_BYTES + 3 + 4 + 1 + 4;
const MIN_RESOURCE_BYTES: usize = 4 + 1 + 4;
const MIN_FREE_BYTES: usize = 4;

/// Maximum length of a codec tag in UTF-8 bytes.
pub const MAX_TAG_BYTES: usize = 256;
/// Maximum number of slots, roots, children, components, waiting entries, or resources.
pub const MAX_COLLECTION_LEN: usize = 1_000_000;
/// Maximum encoded payload size for a single component or resource in bytes.
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total encoded snapshot size in bytes.
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024 * 1024;

type ComponentEncode = Box<dyn Fn(&dyn Component) -> Result<Vec<u8>, String>>;
type ComponentDecode = Box<dyn Fn(&[u8]) -> Result<Box<dyn Component>, String>>;
type ResourceEncode = Box<dyn Fn(&dyn Any, &mut Vec<u8>) -> Result<(), String>>;
type ResourceDecode = Box<dyn Fn(&[u8]) -> Result<Box<dyn Any>, String>>;

struct ComponentCodec {
    tag: String,
    type_id: TypeId,
    type_name: &'static str,
    encode: ComponentEncode,
    decode: ComponentDecode,
}

struct ResourceCodec {
    tag: String,
    type_id: TypeId,
    type_name: &'static str,
    encode: ResourceEncode,
    decode: ResourceDecode,
}

/// Errors returned by [`SnapshotCodecs`], [`World::snapshot`], [`WorldSnapshot::from_bytes`],
/// and [`World::restore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    ActivePass,
    PendingCommands {
        deferred: usize,
        after_fixed: usize,
    },
    InvalidCodecTag {
        kind: &'static str,
        tag: String,
    },
    DuplicateCodecTag {
        kind: &'static str,
        tag: String,
    },
    DuplicateCodecType {
        kind: &'static str,
        type_name: &'static str,
    },
    UnknownComponent {
        entity: EntityId,
        component: ComponentId,
        type_name: &'static str,
    },
    UnknownResource {
        type_name: &'static str,
    },
    MissingCodec {
        kind: &'static str,
        tag: String,
    },
    CodecEncode {
        kind: &'static str,
        tag: String,
        message: String,
    },
    CodecDecode {
        kind: &'static str,
        tag: String,
        message: String,
    },
    WorldMismatch {
        expected: u64,
        found: u64,
    },
    CorruptData(String),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ActivePass => f.write_str("cannot snapshot or restore during an active world pass"),
            Self::PendingCommands {
                deferred,
                after_fixed,
            } => write!(
                f,
                "cannot snapshot or restore with pending commands (deferred={deferred}, after_fixed={after_fixed})"
            ),
            Self::InvalidCodecTag { kind, tag } => {
                write!(f, "invalid {kind} codec tag '{tag}' (must be 1..={MAX_TAG_BYTES} bytes)")
            }
            Self::DuplicateCodecTag { kind, tag } => {
                write!(f, "duplicate {kind} codec tag '{tag}'")
            }
            Self::DuplicateCodecType { kind, type_name } => {
                write!(f, "duplicate {kind} codec registration for '{type_name}'")
            }
            Self::UnknownComponent {
                entity,
                component,
                type_name,
            } => write!(
                f,
                "no snapshot codec registered for component '{type_name}' ({component:?} on {entity:?})"
            ),
            Self::UnknownResource { type_name } => {
                write!(f, "no snapshot codec registered for resource '{type_name}'")
            }
            Self::MissingCodec { kind, tag } => {
                write!(f, "missing {kind} codec for tag '{tag}'")
            }
            Self::CodecEncode { kind, tag, message } => {
                write!(f, "{kind} codec '{tag}' failed to encode: {message}")
            }
            Self::CodecDecode { kind, tag, message } => {
                write!(f, "{kind} codec '{tag}' failed to decode: {message}")
            }
            Self::WorldMismatch { expected, found } => write!(
                f,
                "snapshot belongs to world {found}, cannot restore into world {expected}"
            ),
            Self::CorruptData(msg) => write!(f, "corrupt world snapshot: {msg}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

/// Opt-in registry of typed component and resource codecs for [`World::snapshot`] and
/// [`World::restore`]. Closures may capture external context (for example a scripting VM).
#[derive(Default)]
pub struct SnapshotCodecs {
    components: Vec<ComponentCodec>,
    component_by_type: HashMap<TypeId, usize>,
    component_by_tag: HashMap<String, usize>,
    resources: Vec<ResourceCodec>,
    resource_by_type: HashMap<TypeId, usize>,
    resource_by_tag: HashMap<String, usize>,
    /// With their names.
    host_resources: HashMap<TypeId, &'static str>,
}

impl SnapshotCodecs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Leaves resources of type `T` out of snapshots: they belong to the host, not to the
    /// simulation, as an audio device or an asset cache does. A restore keeps the one the world
    /// has at that moment.
    pub fn host_resource<T: Any>(&mut self) -> &mut Self {
        self.host_resources.insert(TypeId::of::<T>(), std::any::type_name::<T>());
        self
    }

    /// The names of all types of resources that a snapshot can be taken with, for a test that looks whether one was
    /// forgotten.
    pub fn resource_names(&self) -> impl Iterator<Item = &'static str> {
        self.resources.iter().map(|codec| codec.type_name).chain(self.host_resources.values().copied())
    }

    /// Registers a codec for concrete component type `T` under a stable unique `tag`.
    pub fn component<T: Component>(
        &mut self,
        tag: impl Into<String>,
        encode: impl Fn(&T) -> Result<Vec<u8>, String> + 'static,
        decode: impl Fn(&[u8]) -> Result<T, String> + 'static,
    ) -> Result<&mut Self, SnapshotError> {
        let tag = tag.into();
        if tag.is_empty() || tag.len() > MAX_TAG_BYTES {
            return Err(SnapshotError::InvalidCodecTag {
                kind: "component",
                tag,
            });
        }
        let type_id = TypeId::of::<T>();
        let type_name = std::any::type_name::<T>();
        if self.component_by_type.contains_key(&type_id) {
            return Err(SnapshotError::DuplicateCodecType {
                kind: "component",
                type_name,
            });
        }
        if self.component_by_tag.contains_key(&tag) {
            return Err(SnapshotError::DuplicateCodecTag {
                kind: "component",
                tag,
            });
        }
        let idx = self.components.len();
        self.components.push(ComponentCodec {
            tag: tag.clone(),
            type_id,
            type_name,
            encode: Box::new(move |component| {
                let value = (component as &dyn Any)
                    .downcast_ref::<T>()
                    .ok_or_else(|| "component type mismatch".to_owned())?;
                encode(value)
            }),
            decode: Box::new(move |bytes| Ok(Box::new(decode(bytes)?))),
        });
        self.component_by_type.insert(type_id, idx);
        self.component_by_tag.insert(tag, idx);
        Ok(self)
    }

    /// Registers a codec for concrete resource type `T` under a stable unique `tag`.
    pub fn resource<T: Any>(
        &mut self,
        tag: impl Into<String>,
        encode: impl Fn(&T) -> Result<Vec<u8>, String> + 'static,
        decode: impl Fn(&[u8]) -> Result<T, String> + 'static,
    ) -> Result<&mut Self, SnapshotError> {
        let encode = move |value: &T, out: &mut Vec<u8>| encode(value).map(|bytes| out.extend_from_slice(&bytes));
        self.resource_into(tag, encode, decode)
    }

    /// Like [`resource`](Self::resource) for a big one, whose codec writes behind what is in the snapshot already.
    pub fn resource_into<T: Any>(
        &mut self,
        tag: impl Into<String>,
        encode: impl Fn(&T, &mut Vec<u8>) -> Result<(), String> + 'static,
        decode: impl Fn(&[u8]) -> Result<T, String> + 'static,
    ) -> Result<&mut Self, SnapshotError> {
        let tag = tag.into();
        if tag.is_empty() || tag.len() > MAX_TAG_BYTES {
            return Err(SnapshotError::InvalidCodecTag {
                kind: "resource",
                tag,
            });
        }
        let type_id = TypeId::of::<T>();
        let type_name = std::any::type_name::<T>();
        if self.resource_by_type.contains_key(&type_id) {
            return Err(SnapshotError::DuplicateCodecType {
                kind: "resource",
                type_name,
            });
        }
        if self.resource_by_tag.contains_key(&tag) {
            return Err(SnapshotError::DuplicateCodecTag {
                kind: "resource",
                tag,
            });
        }
        let idx = self.resources.len();
        self.resources.push(ResourceCodec {
            tag: tag.clone(),
            type_id,
            type_name,
            encode: Box::new(move |resource, out| {
                let value = resource
                    .downcast_ref::<T>()
                    .ok_or_else(|| "resource type mismatch".to_owned())?;
                encode(value, out)
            }),
            decode: Box::new(move |bytes| Ok(Box::new(decode(bytes)?))),
        });
        self.resource_by_type.insert(type_id, idx);
        self.resource_by_tag.insert(tag, idx);
        Ok(self)
    }
}

/// Opaque, owned, deterministic binary snapshot of a [`World`] at a tick boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldSnapshot {
    bytes: Vec<u8>,
}

impl WorldSnapshot {
    /// Returns the deterministic canonical bytes of this snapshot.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes this snapshot and returns its underlying byte vector.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Wraps raw bytes after validating header magic, format version, and total size bound.
    /// Full structural and codec validation happens in [`World::restore`].
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, SnapshotError> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(SnapshotError::CorruptData(format!(
                "snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes"
            )));
        }
        let mut r = Reader::new(&bytes);
        r.expect_header()?;
        Ok(Self { bytes })
    }
}

impl World {
    /// Captures a deterministic snapshot of the entire world at a tick boundary.
    ///
    /// Rejects active passes, pending deferred or `after_fixed` commands, and any live component
    /// or resource without a registered codec. Does not mutate the world or invoke lifecycle
    /// callbacks.
    pub fn snapshot(&self, codecs: &SnapshotCodecs) -> Result<WorldSnapshot, SnapshotError> {
        let mut writer = Writer { out: Vec::new(), parts: None };
        self.write(codecs, &mut writer)?;
        Ok(WorldSnapshot { bytes: writer.out })
    }

    /// Writes the world for a snapshot, or for a [`KeptWorld`](crate::KeptWorld) if `w` asks for where its parts begin.
    pub(crate) fn write(&self, codecs: &SnapshotCodecs, w: &mut Writer) -> Result<(), SnapshotError> {
        self.ensure_quiescent()?;
        w.begin_part();
        w.bytes(MAGIC);
        let in_3d = self.iter().any(|(_, entity)| entity.transform3d().is_some());
        w.u32(if in_3d { VERSION_3D } else { VERSION_2D });
        w.u64(self.identity.0);
        w.u32(self.pass);
        w.u64(self.next);
        // Whether the order of the entities had to be worked out, which it has to be after every restore anyway. It says
        // nothing of the world, and two that are the same would differ by it.
        w.bool(false);

        // Slots in exact index order (preserving free-slot generations and samples).
        let slot_count = check_len(self.slots.len(), "slots")?;
        w.u32(slot_count);
        for (slot_idx, slot) in self.slots.iter().enumerate() {
            if slot_idx % ENTITIES == 0 {
                w.begin_part();
            }
            w.u32(slot.generation);
            // The pass that last came by says as little: it goes to those who have a turn, and after going back that is
            // everybody. A kept world leaves it out, it alone would make every entity another one in each tick.
            w.u32(if slot.entity.is_some() && w.parts.is_none() { self.pass } else { 0 });
            w.sample(&slot.prev);
            w.sample(&slot.curr);
            match &slot.entity {
                None => w.bool(false),
                Some(entity) => {
                    w.bytes(&[match &entity.spatial {
                        Pose::D2(_) => POSE_2D,
                        Pose::None => POSE_NONE,
                        Pose::D3(_) => POSE_3D,
                    }]);
                    let entity_id = EntityId {
                        world: self.identity.0,
                        slot: slot_idx as u32,
                        generation: slot.generation,
                    };
                    w.str(&entity.name)?;
                    w.u32(check_len(entity.tags.len(), "tags")?);
                    for tag in &entity.tags {
                        w.str(tag)?;
                    }
                    w.bool(entity.enabled);
                    w.bool(entity.visible);
                    w.bool(entity.active);
                    w.bool(entity.shown);
                    if let Some(pose) = entity.transform3d() {
                        w.transform3d(pose);
                    } else {
                        w.transform(entity.transform());
                        w.transform(&entity.resolved);
                    }
                    w.opt_entity_id(entity.parent);
                    let child_count = check_len(entity.children.len(), "children")?;
                    w.u32(child_count);
                    for &child in &entity.children {
                        w.entity_id(child);
                    }
                    let comp_count = check_len(entity.components.len(), "components")?;
                    w.u32(comp_count);
                    for b in &entity.components {
                        let Some(&codec_idx) = codecs.component_by_type.get(&b.type_id) else {
                            return Err(SnapshotError::UnknownComponent {
                                entity: entity_id,
                                component: b.id,
                                type_name: b.type_name,
                            });
                        };
                        let codec = &codecs.components[codec_idx];
                        let payload = (codec.encode)(&*b.value).map_err(|message| {
                            SnapshotError::CodecEncode {
                                kind: "component",
                                tag: codec.tag.clone(),
                                message,
                            }
                        })?;
                        if payload.len() > MAX_PAYLOAD_BYTES {
                            return Err(SnapshotError::CodecEncode {
                                kind: "component",
                                tag: codec.tag.clone(),
                                message: format!("payload exceeds {MAX_PAYLOAD_BYTES} bytes"),
                            });
                        }
                        w.component_id(b.id);
                        w.bool(b.enabled);
                        w.bool(b.initialized);
                        w.bool(b.active);
                        w.str(&codec.tag)?;
                        w.payload(&payload)?;
                    }
                }
            }
        }

        if let Some(parts) = &mut w.parts {
            parts.end_entities();
        }
        w.begin_part();
        // Free list in exact pop order.
        let free_count = check_len(self.free.len(), "free list")?;
        w.u32(free_count);
        for &idx in &self.free {
            w.u32(idx);
        }

        // Roots in exact order.
        let root_count = check_len(self.roots.len(), "roots")?;
        w.u32(root_count);
        for &root in &self.roots {
            w.entity_id(root);
        }

        // Filter stale entries left in `waiting` after earlier remove/move calls so only live
        // uninitialized components are stored, preserving their exact initialization order.
        let live_waiting: Vec<ComponentId> = self
            .waiting
            .iter()
            .copied()
            .filter(|id| {
                self.entity(id.owner).is_some_and(|e| {
                    e.components.iter().any(|b| b.id == *id && !b.initialized)
                })
            })
            .collect();
        let waiting_count = check_len(live_waiting.len(), "waiting queue")?;
        w.u32(waiting_count);
        for id in live_waiting {
            w.component_id(id);
        }

        // Resources sorted strictly by codec tag for deterministic bytes.
        let mut res_entries: Vec<(&ResourceCodec, &dyn Any)> =
            Vec::with_capacity(self.resources.0.len());
        for (&type_id, kept) in &self.resources.0 {
            if codecs.host_resources.contains_key(&type_id) {
                continue;
            }
            let Some(&codec_idx) = codecs.resource_by_type.get(&type_id) else {
                return Err(SnapshotError::UnknownResource {
                    type_name: kept.name,
                });
            };
            res_entries.push((&codecs.resources[codec_idx], &*kept.value));
        }
        res_entries.sort_by(|(a, _), (b, _)| a.tag.cmp(&b.tag));
        let res_count = check_len(res_entries.len(), "resources")?;
        w.u32(res_count);
        for (codec, value) in res_entries {
            w.begin_part();
            w.str(&codec.tag)?;
            w.u32(0);
            let start = w.out.len();
            (codec.encode)(value, &mut w.out).map_err(|message| SnapshotError::CodecEncode {
                kind: "resource",
                tag: codec.tag.clone(),
                message,
            })?;
            let size = w.out.len() - start;
            if size > MAX_PAYLOAD_BYTES {
                return Err(SnapshotError::CodecEncode {
                    kind: "resource",
                    tag: codec.tag.clone(),
                    message: format!("payload exceeds {MAX_PAYLOAD_BYTES} bytes"),
                });
            }
            w.out[start - 4..start].copy_from_slice(&(size as u32).to_le_bytes());
        }

        if w.out.len() > MAX_SNAPSHOT_BYTES {
            return Err(SnapshotError::CorruptData(format!(
                "snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes"
            )));
        }
        Ok(())
    }

    /// Atomically replaces this world's state from `snapshot`.
    ///
    /// Rejects snapshots from a different `World` early with [`SnapshotError::WorldMismatch`] so
    /// two simultaneously live worlds can never alias the same `EntityId` / `ComponentId`
    /// identities. Decodes and validates all slots, entities, components, hierarchy invariants,
    /// waiting queue, and resources into temporary owned state before committing. On any error,
    /// `self` is left completely unchanged. No `initialize`, `active_changed`, or `removed`
    /// callbacks run on either the replaced or restored state.
    pub fn restore(
        &mut self,
        snapshot: &WorldSnapshot,
        codecs: &SnapshotCodecs,
    ) -> Result<(), SnapshotError> {
        self.ensure_quiescent()?;
        let decoded = decode_and_validate(&snapshot.bytes, self.identity.0, codecs, false)?;
        self.replace_with(decoded, codecs);
        Ok(())
    }

    pub(crate) fn replace_with(&mut self, decoded: DecodedWorld, codecs: &SnapshotCodecs) {
        let old_slots = std::mem::replace(&mut self.slots, decoded.slots);
        self.changes += 1;
        self.changed.clear();
        self.changed.resize(self.slots.len(), self.changes);
        self.log.start_again(self.slots.len());
        self.rounds.start_again(self.slots.len());
        self.population += 1;
        let mut old_resources = std::mem::replace(&mut self.resources, decoded.resources);
        for type_id in codecs.host_resources.keys() {
            if let Some(value) = old_resources.0.remove(type_id) {
                self.resources.0.insert(*type_id, value);
            }
        }
        debug_assert_eq!(self.identity.0, decoded.identity);
        self.pass = decoded.pass;
        self.next = decoded.next;
        self.free = decoded.free;
        self.roots = decoded.roots;
        self.waiting = decoded.waiting;
        self.order.clear();
        self.order_dirty = true;
        self.captured = false;
        self.restructured = false;
        self.commands_flushed_in_advance = false;
        // Whoever wants something in every tick has its turns again and says so.
        self.commands.2.clear();
        // Drop replaced storage without invoking World::clear() lifecycle callbacks.
        drop(old_slots);
        drop(old_resources);
    }

    pub(crate) fn ensure_quiescent(&self) -> Result<(), SnapshotError> {
        if self.active_depth != 0 {
            return Err(SnapshotError::ActivePass);
        }
        let deferred = self.commands.0.len();
        let after_fixed = self.commands.1.len();
        if deferred != 0 || after_fixed != 0 {
            return Err(SnapshotError::PendingCommands {
                deferred,
                after_fixed,
            });
        }
        Ok(())
    }
}

pub(crate) struct DecodedWorld {
    identity: u64,
    pass: u32,
    next: u64,
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Vec<EntityId>,
    waiting: VecDeque<ComponentId>,
    resources: Resources,
}

/// `is_kept` for the bytes of a [`KeptWorld`](crate::KeptWorld), with its shelf open.
pub(crate) fn decode_and_validate(
    bytes: &[u8],
    expected_world: u64,
    codecs: &SnapshotCodecs,
    is_kept: bool,
) -> Result<DecodedWorld, SnapshotError> {
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(SnapshotError::CorruptData(format!(
            "snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes"
        )));
    }
    let mut r = Reader::new(bytes);
    let version = r.expect_header()?;
    let identity = r.u64()?;
    if identity == 0 {
        return Err(SnapshotError::CorruptData("world identity cannot be 0".into()));
    }
    if identity != expected_world {
        return Err(SnapshotError::WorldMismatch {
            expected: expected_world,
            found: identity,
        });
    }
    let pass = r.u32()?;
    let next = r.u64()?;
    let _order_dirty = r.bool()?;

    let slot_count = r.checked_len("slots", MIN_SLOT_BYTES)?;
    let mut slots = Vec::with_capacity(slot_count);
    let mut seen_sequences: HashSet<u64> = HashSet::new();
    let mut live_uninit: HashSet<ComponentId> = HashSet::new();

    for slot_idx in 0..slot_count {
        let generation = r.u32()?;
        let visited = r.u32()?;
        let prev = r.sample()?;
        let curr = r.sample()?;
        let occupied = r.u8()?;
        if occupied > if version == VERSION_2D { POSE_NONE } else { POSE_3D } {
            return Err(SnapshotError::CorruptData("invalid entity slot tag".into()));
        }
        let entity = if occupied == 0 {
            None
        } else {
            let self_id = EntityId {
                world: identity,
                slot: slot_idx as u32,
                generation,
            };
            let name = r.string()?;
            let tag_count = r.checked_len("tags", 4)?;
            let tags = (0..tag_count).map(|_| r.string()).collect::<Result<_, _>>()?;
            let enabled = r.bool()?;
            let visible = r.bool()?;
            let active = r.bool()?;
            let shown = r.bool()?;
            let (spatial, resolved) = if occupied == POSE_3D {
                let pose = Pose3D::new(r.transform3d()?);
                (Pose::D3(Box::new(pose)), Transform2D::default())
            } else {
                let transform = r.transform()?;
                let pose = if occupied == POSE_NONE { Pose::None } else { Pose::D2(transform) };
                (pose, r.transform()?)
            };
            let parent = r.opt_entity_id()?;
            let child_count = r.checked_len("children", MIN_ENTITY_ID_BYTES)?;
            let mut children = Vec::with_capacity(child_count);
            for _ in 0..child_count {
                children.push(r.entity_id()?);
            }
            let comp_count = r.checked_len("components", MIN_COMPONENT_BYTES)?;
            let mut components = Vec::with_capacity(comp_count);
            for _ in 0..comp_count {
                let id = r.component_id()?;
                if id.owner != self_id {
                    return Err(SnapshotError::CorruptData(format!(
                        "component owner {id:?} does not match owning entity {self_id:?}"
                    )));
                }
                if id.sequence >= next {
                    return Err(SnapshotError::CorruptData(format!(
                        "component sequence {} is >= next {next}",
                        id.sequence
                    )));
                }
                if !seen_sequences.insert(id.sequence) {
                    return Err(SnapshotError::CorruptData(format!(
                        "duplicate component sequence {}",
                        id.sequence
                    )));
                }
                let comp_enabled = r.bool()?;
                let initialized = r.bool()?;
                let comp_active = r.bool()?;
                let codec_tag = r.string()?;
                let payload = r.payload()?;
                let Some(&codec_idx) = codecs.component_by_tag.get(&codec_tag) else {
                    return Err(SnapshotError::MissingCodec {
                        kind: "component",
                        tag: codec_tag,
                    });
                };
                let codec = &codecs.components[codec_idx];
                let value = (codec.decode)(payload).map_err(|message| {
                    SnapshotError::CodecDecode {
                        kind: "component",
                        tag: codec_tag,
                        message,
                    }
                })?;
                if !initialized {
                    live_uninit.insert(id);
                }
                components.push(Binding {
                    active: comp_active,
                    id,
                    value,
                    type_id: codec.type_id,
                    type_name: codec.type_name,
                    enabled: comp_enabled,
                    initialized,
                });
            }
            Some(Entity {
                name,
                tags,
                enabled,
                visible,
                spatial,
                parent,
                children,
                components,
                resolved,
                active,
                shown,
            })
        };
        slots.push(Slot {
            generation,
            visited: if is_kept && entity.is_some() { pass } else { visited },
            entity,
            prev,
            curr,
        });
    }

    // Validate free list matches unoccupied slots exactly with no duplicates.
    let free_count = r.checked_len("free list", MIN_FREE_BYTES)?;
    let mut free = Vec::with_capacity(free_count);
    let mut free_set = HashSet::with_capacity(free_count);
    for _ in 0..free_count {
        let idx = r.u32()? as usize;
        if idx >= slots.len() {
            return Err(SnapshotError::CorruptData(format!(
                "free slot index {idx} out of range {}",
                slots.len()
            )));
        }
        if !free_set.insert(idx) {
            return Err(SnapshotError::CorruptData(format!(
                "duplicate free slot index {idx}"
            )));
        }
        if slots[idx].entity.is_some() {
            return Err(SnapshotError::CorruptData(format!(
                "free slot index {idx} is occupied"
            )));
        }
        free.push(idx as u32);
    }
    for (idx, slot) in slots.iter().enumerate() {
        if slot.entity.is_none() && !free_set.contains(&idx) {
            return Err(SnapshotError::CorruptData(format!(
                "unoccupied slot index {idx} missing from free list"
            )));
        }
    }

    // Validate roots and traverse full hierarchy for symmetry, uniqueness, and acyclicity.
    let root_count = r.checked_len("roots", MIN_ENTITY_ID_BYTES)?;
    let mut roots = Vec::with_capacity(root_count);
    let mut seen_entities: HashSet<usize> = HashSet::new();
    let mut stack: Vec<(Option<EntityId>, EntityId)> = Vec::new();
    for _ in 0..root_count {
        let root = r.entity_id()?;
        validate_live_id(&slots, identity, root)?;
        let e = slots[root.index()].entity.as_ref().unwrap();
        if e.parent.is_some() {
            return Err(SnapshotError::CorruptData(format!(
                "root entity {root:?} has parent {:?}",
                e.parent
            )));
        }
        if !seen_entities.insert(root.index()) {
            return Err(SnapshotError::CorruptData(format!(
                "duplicate root entity {root:?}"
            )));
        }
        roots.push(root);
        stack.push((None, root));
    }

    while let Some((expected_parent, id)) = stack.pop() {
        let e = slots[id.index()].entity.as_ref().unwrap();
        if e.parent != expected_parent {
            return Err(SnapshotError::CorruptData(format!(
                "entity {id:?} parent {:?} does not match expected {expected_parent:?}",
                e.parent
            )));
        }
        for &child in &e.children {
            validate_live_id(&slots, identity, child)?;
            if !seen_entities.insert(child.index()) {
                return Err(SnapshotError::CorruptData(format!(
                    "entity {child:?} appears more than once or forms a cycle"
                )));
            }
            stack.push((Some(id), child));
        }
    }

    let live_count = slots.len() - free.len();
    if seen_entities.len() != live_count {
        return Err(SnapshotError::CorruptData(format!(
            "hierarchy reaches {} live entities, expected {live_count}",
            seen_entities.len()
        )));
    }

    // Validate waiting queue references live, unique, uninitialized components.
    let waiting_count = r.checked_len("waiting queue", MIN_COMPONENT_ID_BYTES)?;
    let mut waiting = VecDeque::with_capacity(waiting_count);
    let mut seen_waiting: HashSet<ComponentId> = HashSet::new();
    for _ in 0..waiting_count {
        let id = r.component_id()?;
        validate_live_id(&slots, identity, id.owner)?;
        if !live_uninit.contains(&id) {
            return Err(SnapshotError::CorruptData(format!(
                "waiting component {id:?} is missing or already initialized"
            )));
        }
        if !seen_waiting.insert(id) {
            return Err(SnapshotError::CorruptData(format!(
                "duplicate waiting component {id:?}"
            )));
        }
        waiting.push_back(id);
    }

    // Validate resources sorted strictly ascending by tag (no duplicates or hash-order drift).
    let res_count = r.checked_len("resources", MIN_RESOURCE_BYTES)?;
    let mut resources = Resources::default();
    let mut prev_tag: Option<String> = None;
    for _ in 0..res_count {
        let tag = r.string()?;
        if let Some(prev) = &prev_tag
            && &tag <= prev
        {
            return Err(SnapshotError::CorruptData(format!(
                "resource tags are not strictly sorted/unique: '{prev}' then '{tag}'"
            )));
        }
        let payload = r.payload()?;
        let Some(&codec_idx) = codecs.resource_by_tag.get(&tag) else {
            return Err(SnapshotError::MissingCodec {
                kind: "resource",
                tag,
            });
        };
        let codec = &codecs.resources[codec_idx];
        let value = (codec.decode)(payload).map_err(|message| SnapshotError::CodecDecode {
            kind: "resource",
            tag: tag.clone(),
            message,
        })?;
        resources.0.insert(codec.type_id, crate::Kept { name: codec.type_name, value });
        prev_tag = Some(tag);
    }

    if r.pos != r.bytes.len() {
        return Err(SnapshotError::CorruptData(format!(
            "{} trailing bytes in snapshot",
            r.bytes.len() - r.pos
        )));
    }

    Ok(DecodedWorld {
        identity,
        pass,
        next,
        slots,
        free,
        roots,
        waiting,
        resources,
    })
}

fn validate_live_id(slots: &[Slot], world: u64, id: EntityId) -> Result<(), SnapshotError> {
    if id.world != world {
        return Err(SnapshotError::CorruptData(format!(
            "entity id {id:?} belongs to world {}, expected {world}",
            id.world
        )));
    }
    let Some(slot) = slots.get(id.index()) else {
        return Err(SnapshotError::CorruptData(format!(
            "entity slot {} out of range {}",
            id.index(),
            slots.len()
        )));
    };
    if slot.generation != id.generation || slot.entity.is_none() {
        return Err(SnapshotError::CorruptData(format!(
            "entity id {id:?} is stale or unoccupied"
        )));
    }
    Ok(())
}

fn check_len(len: usize, label: &str) -> Result<u32, SnapshotError> {
    if len > MAX_COLLECTION_LEN {
        return Err(SnapshotError::CorruptData(format!(
            "{label} count {len} exceeds limit {MAX_COLLECTION_LEN}"
        )));
    }
    Ok(len as u32)
}

fn origin_to_byte(origin: Origin) -> u8 {
    match origin {
        Origin::TopLeft => 0,
        Origin::Top => 1,
        Origin::TopRight => 2,
        Origin::Left => 3,
        Origin::Center => 4,
        Origin::Right => 5,
        Origin::BottomLeft => 6,
        Origin::Bottom => 7,
        Origin::BottomRight => 8,
    }
}

fn origin_from_byte(byte: u8) -> Result<Origin, SnapshotError> {
    Ok(match byte {
        0 => Origin::TopLeft,
        1 => Origin::Top,
        2 => Origin::TopRight,
        3 => Origin::Left,
        4 => Origin::Center,
        5 => Origin::Right,
        6 => Origin::BottomLeft,
        7 => Origin::Bottom,
        8 => Origin::BottomRight,
        other => {
            return Err(SnapshotError::CorruptData(format!(
                "invalid Origin byte {other}"
            )));
        }
    })
}

pub(crate) struct Writer {
    pub out: Vec<u8>,
    /// Of a kept world.
    pub parts: Option<Parts>,
}

impl Writer {
    fn begin_part(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.begin(self.out.len());
        }
    }
    fn bytes(&mut self, data: &[u8]) {
        self.out.extend_from_slice(data);
    }
    fn bool(&mut self, v: bool) {
        self.out.push(v as u8);
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.bytes(&v.to_bits().to_le_bytes());
    }
    fn vec2(&mut self, v: Vec2) {
        self.f32(v.x);
        self.f32(v.y);
    }
    fn vec3(&mut self, v: Vec3) {
        v.to_array().into_iter().for_each(|n| self.f32(n));
    }
    fn str(&mut self, s: &str) -> Result<(), SnapshotError> {
        let len = check_len(s.len(), "string bytes")?;
        self.u32(len);
        self.bytes(s.as_bytes());
        Ok(())
    }
    fn payload(&mut self, data: &[u8]) -> Result<(), SnapshotError> {
        if data.len() > MAX_PAYLOAD_BYTES {
            return Err(SnapshotError::CorruptData(format!(
                "payload exceeds {MAX_PAYLOAD_BYTES} bytes"
            )));
        }
        self.u32(data.len() as u32);
        self.bytes(data);
        Ok(())
    }
    fn entity_id(&mut self, id: EntityId) {
        self.u64(id.world);
        self.u32(id.slot);
        self.u32(id.generation);
    }
    fn opt_entity_id(&mut self, id: Option<EntityId>) {
        match id {
            None => self.bool(false),
            Some(id) => {
                self.bool(true);
                self.entity_id(id);
            }
        }
    }
    fn component_id(&mut self, id: ComponentId) {
        self.entity_id(id.owner);
        self.u64(id.sequence);
    }
    fn transform(&mut self, t: &Transform2D) {
        self.vec2(t.position);
        self.f32(t.rotation);
        self.vec2(t.scale);
        self.vec2(t.size);
        self.out.push(origin_to_byte(t.origin));
        self.f32(t.z_offset);
        self.bool(t.inherit_parent);
        self.u32(t.epoch);
    }
    fn transform3d(&mut self, t: &Transform3D) {
        self.vec3(t.position);
        t.rotation.to_array().into_iter().for_each(|n| self.f32(n));
        self.vec3(t.scale);
    }
    fn sample(&mut self, s: &TransformSample) {
        self.bool(s.valid);
        self.u32(s.epoch);
        self.transform(&s.value);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], SnapshotError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| SnapshotError::CorruptData("length overflow".into()))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| SnapshotError::CorruptData("unexpected end of snapshot".into()))?;
        self.pos = end;
        Ok(slice)
    }
    /// Returns the version.
    fn expect_header(&mut self) -> Result<u32, SnapshotError> {
        let magic = self.take(MAGIC.len())?;
        if magic != MAGIC {
            return Err(SnapshotError::CorruptData("invalid snapshot magic".into()));
        }
        let version = self.u32()?;
        if !(VERSION_2D..=VERSION_3D).contains(&version) {
            return Err(SnapshotError::CorruptData(format!(
                "unsupported snapshot version {version} (expected {VERSION_2D} to {VERSION_3D})"
            )));
        }
        Ok(version)
    }
    fn u8(&mut self) -> Result<u8, SnapshotError> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, SnapshotError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(SnapshotError::CorruptData(format!(
                "invalid bool byte {other}"
            ))),
        }
    }
    fn u32(&mut self) -> Result<u32, SnapshotError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, SnapshotError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, SnapshotError> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn vec2(&mut self) -> Result<Vec2, SnapshotError> {
        Ok(Vec2::new(self.f32()?, self.f32()?))
    }
    fn vec3(&mut self) -> Result<Vec3, SnapshotError> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn len(&mut self, label: &str) -> Result<usize, SnapshotError> {
        let n = self.u32()? as usize;
        if n > MAX_COLLECTION_LEN {
            return Err(SnapshotError::CorruptData(format!(
                "{label} count {n} exceeds limit {MAX_COLLECTION_LEN}"
            )));
        }
        Ok(n)
    }
    fn checked_len(&mut self, label: &str, min_entry_bytes: usize) -> Result<usize, SnapshotError> {
        let n = self.len(label)?;
        let remaining = self.bytes.len() - self.pos;
        let needed = n
            .checked_mul(min_entry_bytes)
            .ok_or_else(|| SnapshotError::CorruptData(format!("{label} byte length overflow")))?;
        if needed > remaining {
            return Err(SnapshotError::CorruptData(format!(
                "{label} count {n} requires at least {needed} bytes, only {remaining} remain"
            )));
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String, SnapshotError> {
        let len = self.len("string bytes")?;
        let raw = self.take(len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|_| SnapshotError::CorruptData("invalid UTF-8 string".into()))
    }
    fn payload(&mut self) -> Result<&'a [u8], SnapshotError> {
        let len = self.u32()? as usize;
        if len > MAX_PAYLOAD_BYTES {
            return Err(SnapshotError::CorruptData(format!(
                "payload exceeds {MAX_PAYLOAD_BYTES} bytes"
            )));
        }
        self.take(len)
    }
    fn entity_id(&mut self) -> Result<EntityId, SnapshotError> {
        Ok(EntityId {
            world: self.u64()?,
            slot: self.u32()?,
            generation: self.u32()?,
        })
    }
    fn opt_entity_id(&mut self) -> Result<Option<EntityId>, SnapshotError> {
        if self.bool()? {
            Ok(Some(self.entity_id()?))
        } else {
            Ok(None)
        }
    }
    fn component_id(&mut self) -> Result<ComponentId, SnapshotError> {
        Ok(ComponentId {
            owner: self.entity_id()?,
            sequence: self.u64()?,
        })
    }
    fn transform(&mut self) -> Result<Transform2D, SnapshotError> {
        Ok(Transform2D {
            position: self.vec2()?,
            rotation: self.f32()?,
            scale: self.vec2()?,
            size: self.vec2()?,
            origin: origin_from_byte(self.u8()?)?,
            z_offset: self.f32()?,
            inherit_parent: self.bool()?,
            epoch: self.u32()?,
        })
    }
    fn transform3d(&mut self) -> Result<Transform3D, SnapshotError> {
        Ok(Transform3D {
            position: self.vec3()?,
            rotation: Quat::from_xyzw(self.f32()?, self.f32()?, self.f32()?, self.f32()?),
            scale: self.vec3()?,
        })
    }
    fn sample(&mut self) -> Result<TransformSample, SnapshotError> {
        Ok(TransformSample {
            valid: self.bool()?,
            epoch: self.u32()?,
            value: self.transform()?,
        })
    }
}

/// Encodes a built-in's value state with fixed-width little-endian fields, including exact
/// float bits. The owning codec must use a new tag if it changes its value layout.
pub fn encode_snapshot_state<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    use bincode::Options;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PAYLOAD_BYTES as u64)
        .serialize(value)
        .map_err(|error| error.to_string())
}

/// Decodes value state, rejecting trailing bytes and over-limit payloads.
pub fn decode_snapshot_state<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    use bincode::Options;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PAYLOAD_BYTES as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|error| error.to_string())
}
