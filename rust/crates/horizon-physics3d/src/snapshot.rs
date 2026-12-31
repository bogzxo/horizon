//! The state as bytes.
//!
//! Rapier's own `serde` support writes everything the next step depends on, and also the triangles of
//! every static shape. They would be most of a snapshot, and each world that takes one has them already.
//! So [`Writer`] writes what `bincode` would, but leaves two things out and notes where they were:
//!
//! - Shapes from the registry. Their keys are kept, and [`decode`] builds them again. Among them are the meshes that share their
//!   triangles with other scales, which Rapier could neither write nor read.
//! - The number of the world in entity ids. It differs between two runs of one process, which must have
//!   equal digests.
//!
//! [`decode`] puts both back and leaves the rest to `bincode`.

use std::collections::BTreeMap;

use glam::Vec3;
use horizon_nature::Basin;
use horizon_scene::{EntityId, SnapshotError};
use rapier3d::dynamics::{
    ImpulseJointSet, IntegrationParameters, IslandManager, MultibodyJointSet, RigidBodyHandle, RigidBodySet,
};
use rapier3d::geometry::{BroadPhaseBvh, ColliderBuilder, ColliderHandle, ColliderSet, NarrowPhase, SharedShape};
use rapier3d::pipeline::CollisionPipeline;
use serde::ser::{self, Serialize};
use bincode::Options;
use serde::de::DeserializeOwned;

use crate::contacts::{Contacts, Pair};
use crate::floats::Afloat;
use crate::ground::GroundLog;
use crate::scaled::{Scaled, Shapes};
use crate::shapes::{Built, ShapeKey, ShapeRegistry};
use crate::solver::{Kind, Record, Sim, State};
use crate::{Contact3D, ContactPhase3D, WaterTouch3D};

/// The format's name and version, the number of the world, and a checksum of all the rest.
const HEADER: usize = 24;
const MAGIC: [u8; 8] = *b"HZPHY3D\x0e";

type Push = (EntityId, Vec3, Option<Vec3>);
type Change = (bool, EntityId, EntityId, bool, Vec3, Vec3);

#[derive(serde::Serialize)]
struct Out<'a> {
    gravity: Vec3,
    params: &'a IntegrationParameters,
    islands: &'a IslandManager,
    broad: &'a BroadPhaseBvh,
    narrow: &'a NarrowPhase,
    bodies: &'a RigidBodySet,
    joints: &'a ImpulseJointSet,
    multibodies: &'a MultibodyJointSet,
    records: &'a BTreeMap<EntityId, Record>,
    retired: &'a [(ColliderHandle, EntityId, bool)],
    pushes: &'a [Push],
    counts: &'a BTreeMap<Pair, u32>,
    ragdolls: &'a BTreeMap<EntityId, crate::ragdoll::Ragdoll>,
    afloat: &'a BTreeMap<EntityId, Afloat>,
    basins: &'a [Basin],
    touches: &'a [WaterTouch3D],
    leaving: &'a [(RigidBodyHandle, ColliderHandle, EntityId)],
    breakables: &'a BTreeMap<EntityId, crate::pieces::Breakable>,
    strikes: &'a [crate::pieces::Strike],
    breaks: &'a [crate::Break3D],
    changes: Vec<Change>,
    told: u32,
    syncs: u32,
    ground: Option<Vec<(Vec3, Vec3)>>,
    laid: Option<Vec<(Vec3, Vec3)>>,
    /// The only place with shapes in it.
    colliders: &'a ColliderSet,
}

/// Has the fields of [`Out`].
#[derive(serde::Deserialize)]
struct In {
    gravity: Vec3,
    params: IntegrationParameters,
    islands: IslandManager,
    broad: BroadPhaseBvh,
    narrow: NarrowPhase,
    bodies: RigidBodySet,
    joints: ImpulseJointSet,
    multibodies: MultibodyJointSet,
    records: BTreeMap<EntityId, Record>,
    retired: Vec<(ColliderHandle, EntityId, bool)>,
    pushes: Vec<Push>,
    counts: BTreeMap<Pair, u32>,
    ragdolls: BTreeMap<EntityId, crate::ragdoll::Ragdoll>,
    afloat: BTreeMap<EntityId, Afloat>,
    basins: Vec<Basin>,
    touches: Vec<WaterTouch3D>,
    leaving: Vec<(RigidBodyHandle, ColliderHandle, EntityId)>,
    breakables: BTreeMap<EntityId, crate::pieces::Breakable>,
    strikes: Vec<crate::pieces::Strike>,
    breaks: Vec<crate::Break3D>,
    changes: Vec<Change>,
    told: u32,
    syncs: u32,
    ground: Option<Vec<(Vec3, Vec3)>>,
    laid: Option<Vec<(Vec3, Vec3)>>,
    colliders: ColliderSet,
}

/// What was left out, by its place in the bytes.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Holes {
    shapes: Vec<(u64, Built)>,
    /// Eight bytes each, written as zeros.
    worlds: Vec<u64>,
}

/// The colliders whose shape is in the registry.
fn registered(
    records: &BTreeMap<EntityId, Record>,
    breakables: &BTreeMap<EntityId, crate::pieces::Breakable>,
    colliders: &ColliderSet,
) -> BTreeMap<(u32, u32), Built> {
    let own = records.values().flat_map(|r| &r.colliders).filter_map(|c| Some((c.handle?, c.built?)));
    let pieces = breakables.values().flat_map(|thing| thing.colliders()).filter(|(handle, _)| {
        // A temporary box is part of the recorded state even when its hull has since finished.
        colliders.get(*handle).is_some_and(|collider| collider.shape().as_compound().is_none())
    });
    own.chain(pieces).map(|(handle, built)| (handle.into_raw_parts(), built)).collect()
}

/// Gives these colliders their shapes back. Parry can't read a [`Scaled`] mesh, so there is something else in its place.
///
/// A collider that gets another shape says so to the next step, which then wakes whatever lies on it and forgets where they touched.
/// But nothing has changed. So it is a copy that gets the shape, and the copy goes through a step in which there is nothing else. After
/// that it has nothing to say any more, and it takes the place of the collider. None of them belongs to a body.
fn put_back(colliders: &mut ColliderSet, shapes: Vec<(ColliderHandle, SharedShape)>) {
    if shapes.is_empty() {
        return;
    }
    // What moved in the last step is still to be told to the next one, in the same order.
    let untold = colliders.take_modified();
    let mut beside = ColliderSet::new();
    let silent = beside.insert(ColliderBuilder::ball(1.0));
    let mut copies = vec![];
    for (handle, shape) in shapes {
        if untold.contains(&handle) {
            if let Some(collider) = colliders.get_mut(handle) {
                collider.set_shape(shape);
            }
        } else if let Some(mut copy) = colliders.get(handle).cloned() {
            copy.set_shape(shape);
            copies.push((handle, beside.insert(copy)));
        }
    }
    CollisionPipeline::new().step(
        0.0,
        &mut IslandManager::new(),
        &mut BroadPhaseBvh::new(),
        &mut NarrowPhase::with_query_dispatcher(Shapes),
        &mut RigidBodySet::new(),
        &mut beside,
        &(),
        &(),
    );
    for (handle, copy) in copies {
        if let (Some(collider), Some(copy)) = (colliders.get_mut(handle), beside.get(copy)) {
            *collider = copy.clone();
        }
    }
    // Whoever asks for a collider to change it puts it on the list, unless the collider says that it is there already. So those that
    // belong there are silent for a moment, and all others are off it.
    colliders.take_modified();
    for handle in untold.iter() {
        let was = colliders.get(*handle).cloned();
        if let (Some(collider), Some(silent)) = (colliders.get_mut(*handle), beside.get(silent)) {
            *collider = silent.clone();
        }
        if let (Some(collider), Some(was)) = (colliders.get_mut(*handle), was) {
            *collider = was;
        }
    }
}

pub fn encode(state: &State, gravity: Vec3, out: &mut Vec<u8>) {
    let registered = registered(&state.records, &state.breakables, &state.sim.colliders);
    let shapes = state.sim.colliders.iter().map(|(h, _)| registered.get(&h.into_raw_parts()).copied()).collect();
    let mut writer = Writer { shapes, ..Default::default() };
    let change = |c: &Contact3D| (c.phase == ContactPhase3D::Began, c.a, c.b, c.sensor, c.point, c.normal);
    let sim = &state.sim;
    let content = Out {
        gravity,
        params: &sim.params,
        islands: &sim.islands,
        broad: &sim.broad,
        narrow: &sim.narrow,
        bodies: &sim.bodies,
        joints: &sim.joints,
        multibodies: &sim.multibodies,
        records: &state.records,
        retired: &state.retired,
        pushes: &state.pushes,
        counts: &state.contacts.counts,
        ragdolls: &state.ragdolls,
        afloat: &state.afloat,
        basins: &state.basins,
        touches: &state.touches,
        leaving: &state.leaving,
        breakables: &state.breakables,
        strikes: &state.strikes,
        breaks: &state.breaks,
        changes: state.contacts.changes.iter().map(change).collect(),
        told: state.contacts.told as u32,
        syncs: state.syncs,
        ground: state.ground.untold(),
        laid: state.laid.untold(),
        colliders: &sim.colliders,
    };
    content.serialize(&mut writer).expect("every length in the state is known");

    let start = out.len();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&writer.world.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    bincode::serialize_into(&mut *out, &writer.holes).expect("a vector takes everything");
    out.extend_from_slice(&writer.bytes);
    let sum = checksum(writer.world, &out[start + HEADER..]);
    out[start + 16..start + HEADER].copy_from_slice(&sum.to_le_bytes());
}

pub fn decode(bytes: &[u8], shapes: &ShapeRegistry) -> Result<(State, Vec3), SnapshotError> {
    let corrupt = |what: &str| SnapshotError::CorruptData(format!("3D physics: {what}"));
    let word = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
    if bytes.get(..8) != Some(&MAGIC) {
        return Err(corrupt("the snapshot was created by a different version of the engine or isn't a physics snapshot"));
    }
    let (Some(world), Some(sum)) = (word(8), word(16)) else { return Err(corrupt("incomplete header")) };
    let mut rest = &bytes[HEADER..];
    if checksum(world, rest) != sum {
        return Err(corrupt("invalid checksum"));
    }
    let holes: Holes = read(&mut rest)?;

    // Back to what `bincode` would have written.
    let mut content = rest.to_vec();
    for at in &holes.worlds {
        let at = *at as usize;
        let place = content.get_mut(at..at.saturating_add(8)).ok_or_else(|| corrupt("an ID is out of range"))?;
        place.copy_from_slice(&world.to_le_bytes());
    }
    let mut full = Vec::with_capacity(content.len());
    let mut built: BTreeMap<_, Vec<u8>> = BTreeMap::new();
    let mut shared: BTreeMap<_, SharedShape> = BTreeMap::new();
    let mut from = 0;
    for (at, shape) in &holes.shapes {
        let at = *at as usize;
        full.extend_from_slice(content.get(from..at).ok_or_else(|| corrupt("a shape is out of range"))?);
        from = at;
        let key = shape.order();
        if let std::collections::btree_map::Entry::Vacant(entry) = built.entry(key) {
            let mut solid = shape.build(shapes).ok_or_else(|| missing(shape.key))?;
            if solid.as_shape::<Scaled>().is_some() {
                shared.insert(key, std::mem::replace(&mut solid, SharedShape::ball(1.0)));
            }
            entry.insert(bincode::serialize(&solid).map_err(|e| corrupt(&e.to_string()))?);
        }
        full.extend_from_slice(&built[&key]);
    }
    full.extend_from_slice(&content[from..]);

    let mut rest = &full[..];
    let mut read: In = read(&mut rest)?;
    if !rest.is_empty() {
        return Err(corrupt("the data contains more than one snapshot"));
    }
    read.narrow.set_query_dispatcher(Shapes);
    let shape_of = |((index, generation), built): ((u32, u32), Built)| {
        Some((ColliderHandle::from_raw_parts(index, generation), shared.get(&built.order())?.clone()))
    };
    let registered = registered(&read.records, &read.breakables, &read.colliders);
    put_back(&mut read.colliders, registered.into_iter().filter_map(shape_of).collect());
    let change = |(began, a, b, sensor, point, normal): Change| Contact3D {
        phase: if began { ContactPhase3D::Began } else { ContactPhase3D::Ended },
        a,
        b,
        sensor,
        point,
        normal,
    };
    let owner = |(id, record): (&EntityId, &Record)| {
        let id = *id;
        let handles: Vec<_> = record.colliders.iter().filter_map(|c| c.handle).collect();
        handles.into_iter().map(move |handle| (handle.into_raw_parts(), id))
    };
    let limp = read.ragdolls.iter().flat_map(|(id, limp)| limp.colliders().map(move |handle| (handle.into_raw_parts(), *id)));
    let pieces = read.breakables.iter().flat_map(|(id, thing)| thing.colliders().map(move |(handle, _)| (handle.into_raw_parts(), *id)));
    let are = |is: fn(&Record) -> bool| read.records.iter().filter(|(_, r)| is(r)).map(|(id, _)| *id).collect();
    let told = (read.told as usize).min(read.changes.len());
    let state = State {
        lively: are(|r| r.kind != Kind::Static || r.arm.is_some()),
        guided: are(|r| matches!(r.kind, Kind::Kinematic | Kind::Character) || r.arm.is_some()),
        owners: read.records.iter().flat_map(owner).chain(limp).chain(pieces).collect(),
        sim: Sim {
            params: read.params,
            islands: read.islands,
            broad: read.broad,
            narrow: read.narrow,
            bodies: read.bodies,
            colliders: read.colliders,
            joints: read.joints,
            multibodies: read.multibodies,
            ..Default::default()
        },
        records: read.records,
        retired: read.retired,
        pushes: read.pushes,
        ragdolls: read.ragdolls,
        afloat: read.afloat,
        basins: read.basins,
        touches: read.touches,
        leaving: read.leaving,
        breakables: read.breakables,
        strikes: read.strikes,
        breaks: read.breaks,
        contacts: Contacts { counts: read.counts, changes: read.changes.into_iter().map(change).collect(), told },
        syncs: read.syncs,
        ground: GroundLog::again(read.ground),
        laid: GroundLog::again(read.laid),
        ..Default::default()
    };
    Ok((state, read.gravity))
}

fn read<T: DeserializeOwned>(from: &mut &[u8]) -> Result<T, SnapshotError> {
    let mut source = bincode::Deserializer::with_reader(from, bincode::options().with_fixint_encoding());
    T::deserialize(&mut source).map_err(|e| SnapshotError::CorruptData(format!("3D physics: {e}")))
}

fn missing(key: ShapeKey) -> SnapshotError {
    let hash: String = key.0.iter().map(|b| format!("{b:02x}")).collect();
    SnapshotError::CodecDecode {
        kind: "resource",
        tag: "physics3d".into(),
        message: format!("static shape {hash} isn't registered"),
    }
}

/// FNV-1a over eight bytes at a time.
fn checksum(world: u64, bytes: &[u8]) -> u64 {
    let mix = |sum: u64, word: u64| {
        let sum = (sum ^ word).wrapping_mul(0x0000_0100_0000_01b3);
        // The product alone never carries a high bit down.
        sum ^ sum >> 32
    };
    let words = bytes.chunks(8).map(|chunk| {
        let mut word = [0; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        u64::from_le_bytes(word)
    });
    words.fold(mix(0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64, world), mix)
}

/// Writes what `bincode::serialize` does, apart from the holes.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    holes: Holes,
    world: u64,
    /// What the registry knows about each collider, in the order they are written.
    shapes: Vec<Option<Built>>,
    next: usize,
    /// How many shapes the current one lies in.
    depth: usize,
    /// Set between the start of an entity id and its number of the world.
    id: bool,
    /// Set between the start of a collider and its shape. Our own records have fields of that name too.
    collider: bool,
}

impl Writer {
    fn length(&mut self, len: Option<usize>) -> Result<(), bincode::Error> {
        let len = len.ok_or(bincode::ErrorKind::SequenceMustHaveLength)?;
        self.bytes.extend_from_slice(&(len as u64).to_le_bytes());
        Ok(())
    }
    fn variant(&mut self, index: u32) {
        self.bytes.extend_from_slice(&index.to_le_bytes());
    }
}

macro_rules! numbers {
    ($($name:ident $type:ty),*) => {
        $(fn $name(self, v: $type) -> Result<(), bincode::Error> {
            self.bytes.extend_from_slice(&v.to_le_bytes());
            Ok(())
        })*
    };
}

impl ser::Serializer for &mut Writer {
    type Ok = ();
    type Error = bincode::Error;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    numbers!(
        serialize_i8 i8, serialize_i16 i16, serialize_i32 i32, serialize_i64 i64, serialize_i128 i128,
        serialize_u8 u8, serialize_u16 u16, serialize_u32 u32, serialize_u64 u64, serialize_u128 u128,
        serialize_f32 f32, serialize_f64 f64
    );

    fn serialize_bool(self, v: bool) -> Result<(), bincode::Error> {
        self.serialize_u8(v.into())
    }
    fn serialize_char(self, v: char) -> Result<(), bincode::Error> {
        self.bytes.extend_from_slice(v.encode_utf8(&mut [0; 4]).as_bytes());
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), bincode::Error> {
        self.serialize_bytes(v.as_bytes())
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), bincode::Error> {
        self.length(Some(v.len()))?;
        self.bytes.extend_from_slice(v);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), bincode::Error> {
        self.serialize_u8(0)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), bincode::Error> {
        self.bytes.push(1);
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), bincode::Error> {
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), bincode::Error> {
        Ok(())
    }
    fn serialize_unit_variant(self, _: &'static str, i: u32, _: &'static str) -> Result<(), bincode::Error> {
        self.variant(i);
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Result<(), bincode::Error> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        _: &'static str,
        v: &T,
    ) -> Result<(), bincode::Error> {
        // Parry writes every shape as this enum.
        let shape = name == "TypedShape";
        self.next += usize::from(shape && self.depth == 0);
        self.variant(index);
        self.depth += usize::from(shape);
        v.serialize(&mut *self)?;
        self.depth -= usize::from(shape);
        Ok(())
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self, bincode::Error> {
        self.length(len)?;
        Ok(self)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self, bincode::Error> {
        Ok(self)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self, bincode::Error> {
        Ok(self)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self, bincode::Error> {
        self.variant(index);
        Ok(self)
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self, bincode::Error> {
        self.length(len)?;
        Ok(self)
    }
    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Self, bincode::Error> {
        (self.id, self.collider) = (name == "EntityId", name == "Collider");
        Ok(self)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        index: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self, bincode::Error> {
        self.variant(index);
        Ok(self)
    }
    fn is_human_readable(&self) -> bool {
        false
    }
}

macro_rules! parts {
    ($($trait:ident $method:ident),*) => {
        $(impl ser::$trait for &mut Writer {
            type Ok = ();
            type Error = bincode::Error;
            fn $method<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), bincode::Error> {
                v.serialize(&mut **self)
            }
            fn end(self) -> Result<(), bincode::Error> {
                Ok(())
            }
        })*
    };
}
parts!(
    SerializeSeq serialize_element, SerializeTuple serialize_element,
    SerializeTupleStruct serialize_field, SerializeTupleVariant serialize_field
);

impl ser::SerializeMap for &mut Writer {
    type Ok = ();
    type Error = bincode::Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), bincode::Error> {
        v.serialize(&mut **self)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), bincode::Error> {
        v.serialize(&mut **self)
    }
    fn end(self) -> Result<(), bincode::Error> {
        Ok(())
    }
}

impl ser::SerializeStruct for &mut Writer {
    type Ok = ();
    type Error = bincode::Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, name: &'static str, v: &T) -> Result<(), bincode::Error> {
        // The shape of a collider. Parry can't even begin to write a [`Scaled`] mesh, so it isn't asked.
        if name == "shape" && std::mem::take(&mut self.collider) && let Some(built) = self.shapes.get(self.next).copied().flatten() {
            self.next += 1;
            self.holes.shapes.push((self.bytes.len() as u64, built));
            return Ok(());
        }
        let world = std::mem::take(&mut self.id) && name == "world";
        let at = self.bytes.len();
        v.serialize(&mut **self)?;
        if let (true, Some(place)) = (world, self.bytes.get_mut(at..at + 8)) {
            self.world = u64::from_le_bytes((&*place).try_into().expect("it is eight bytes"));
            place.fill(0);
            self.holes.worlds.push(at as u64);
        }
        Ok(())
    }
    fn end(self) -> Result<(), bincode::Error> {
        Ok(())
    }
}

impl ser::SerializeStructVariant for &mut Writer {
    type Ok = ();
    type Error = bincode::Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, _: &'static str, v: &T) -> Result<(), bincode::Error> {
        v.serialize(&mut **self)
    }
    fn end(self) -> Result<(), bincode::Error> {
        Ok(())
    }
}
