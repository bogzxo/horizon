//! Snapshots of a world while it is played, one a step. Most of a big world is scenery that nobody moves, so what
//! scenery was written as is kept, and copied into the next snapshot until it changes.
//!
//! The bytes are the ones serde and bincode write without any of this, down to the last one: what reads a snapshot
//! doesn't know how it was made, and a snapshot doesn't depend on the ones before it.

use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use bincode::{Error, Options};
use serde::ser::{Error as _, Impossible, SerializeSeq, SerializeStruct, Serializer};
use serde::Serialize;

use crate::world::PhysicsWorld;

/// Rapier marks what is written to, and takes the mark off again in the step after. So a thing is what it stays
/// when this many steps have passed.
const SETTLES: u64 = 2;
/// Moves in every step, or may.
const NEVER: u64 = u64::MAX;

/// What is kept of one of the world's lists.
#[derive(Default)]
pub struct List {
    /// The step in which each thing was last written to. A thing that isn't here is never kept.
    written: Vec<u64>,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    places: Vec<Place>,
}

#[derive(Default, Clone)]
struct Place {
    bytes: Range<usize>,
    /// The step in which it was put here.
    step: u64,
}

impl List {
    /// There is a new thing in this place, or it became another kind of thing.
    pub fn begin(&mut self, index: u32, stays: bool, step: u64) {
        let index = index as usize;
        if index >= self.written.len() {
            if !stays {
                return;
            }
            self.written.resize(index + 1, NEVER);
        }
        self.written[index] = if stays { step } else { NEVER };
    }

    /// Something in this place changed.
    pub fn wrote(&mut self, index: u32, step: u64) {
        if let Some(written) = self.written.get_mut(index as usize).filter(|w| **w != NEVER) {
            *written = step;
        }
    }

    pub fn wrote_all(&mut self, step: u64) {
        self.written.iter_mut().filter(|w| **w != NEVER).for_each(|w| *w = step);
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.kept.lock().unwrap().places.iter().enumerate().filter(|(i, p)| self.holds(*i, p.step)).count()
    }

    /// Whether what was written down in a step is still what is in this place.
    fn holds(&self, index: usize, step: u64) -> bool {
        self.written.get(index).is_some_and(|w| step >= w.saturating_add(SETTLES))
    }
}

impl Kept {
    /// Puts what is still in use side by side again, once most isn't.
    fn tidy(&mut self) {
        let used: usize = self.places.iter().map(|p| p.bytes.len()).sum();
        if self.bytes.len() <= 2 * used + 4096 {
            return;
        }
        let mut bytes = Vec::with_capacity(used + used / 4);
        for place in &mut self.places {
            let start = bytes.len();
            bytes.extend_from_slice(&self.bytes[place.bytes.clone()]);
            place.bytes = start..bytes.len();
        }
        self.bytes = bytes;
    }
}

fn write<T: Serialize + ?Sized>(value: &T, out: &mut Vec<u8>) -> Result<(), Error> {
    bincode::DefaultOptions::new().with_fixint_encoding().serialize_into(out, value)
}

/// Writes something that has the world in it after what is in `out`, with the scenery as it was kept.
pub fn encode<T: Serialize>(value: &T, world: &PhysicsWorld, out: &mut Vec<u8>) -> Result<(), String> {
    let mut size = world.snapshot_size.lock().unwrap_or_else(PoisonError::into_inner);
    let start = out.len();
    out.reserve(*size + *size / 16);
    value.serialize(Way { out: &mut *out, world, list: None }).map_err(|error| error.to_string())?;
    *size = out.len() - start;
    Ok(())
}

/// Goes down to the lists that are kept, and leaves everything beside its way to bincode.
struct Way<'a> {
    out: &'a mut Vec<u8>,
    world: &'a PhysicsWorld,
    list: Option<&'a List>,
}

struct Fields<'a> {
    way: Way<'a>,
    of: &'static str,
}

impl SerializeStruct for Fields<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), Error> {
        let Way { world, list, .. } = self.way;
        let list = match (self.of, key) {
            ("PhysicsWorld2D", "world") | ("PhysicsWorld", "sim") => None,
            ("PhysicsWorld", "bodies") => Some(&world.kept_bodies),
            ("PhysicsWorld", "colliders") => Some(&world.kept_colliders),
            ("Sim", "bodies") => Some(&world.sim.kept_bodies),
            ("Sim", "colliders") => Some(&world.sim.kept_colliders),
            // The set, the arena in it, and the list in that.
            ("RigidBodySet", "bodies") | ("ColliderSet", "colliders") | ("Arena", "items") => list,
            _ => return write(value, self.way.out),
        };
        value.serialize(Way { out: self.way.out, world, list })
    }

    fn end(self) -> Result<(), Error> {
        Ok(())
    }
}

struct Things<'a> {
    way: Way<'a>,
    list: &'a List,
    kept: std::sync::MutexGuard<'a, Kept>,
    index: usize,
    /// What lies side by side is copied in one go.
    copy: Range<usize>,
}

impl Things<'_> {
    fn flush(&mut self) {
        self.way.out.extend_from_slice(&self.kept.bytes[std::mem::take(&mut self.copy)]);
    }
}

impl SerializeSeq for Things<'_> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let index = self.index;
        self.index += 1;
        if let Some(place) = self.kept.places.get(index).filter(|p| !p.bytes.is_empty() && self.list.holds(index, p.step)) {
            let bytes = place.bytes.clone();
            if bytes.start != self.copy.end {
                self.flush();
                self.copy = bytes;
            } else {
                self.copy.end = bytes.end;
            }
            return Ok(());
        }
        self.flush();
        let start = self.way.out.len();
        write(value, self.way.out)?;
        let step = self.way.world.sim.steps;
        if self.list.holds(index, step) {
            let kept = &mut *self.kept;
            let from = kept.bytes.len();
            kept.bytes.extend_from_slice(&self.way.out[start..]);
            if index >= kept.places.len() {
                kept.places.resize(index + 1, Place::default());
            }
            kept.places[index] = Place { bytes: from..kept.bytes.len(), step };
        }
        Ok(())
    }

    fn end(mut self) -> Result<(), Error> {
        self.flush();
        self.kept.tidy();
        Ok(())
    }
}

macro_rules! not_on_the_way {
    ($($name:ident($($kind:ty),*) $(-> $out:ty)?;)*) => {
        $(fn $name(self, $(_: $kind),*) -> Result<not_on_the_way!(@ $($out)?), Error> {
            Err(Error::custom("the physics world isn't laid out as expected"))
        })*
    };
    (@) => { () };
    (@ $out:ty) => { $out };
}

impl<'a> Serializer for Way<'a> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Things<'a>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Fields<'a>;
    type SerializeStructVariant = Impossible<(), Error>;

    fn serialize_struct(self, of: &'static str, _: usize) -> Result<Fields<'a>, Error> {
        Ok(Fields { way: self, of })
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Things<'a>, Error> {
        let (Some(len), Some(list)) = (len, self.list) else {
            return Err(Error::custom("the physics world isn't laid out as expected"));
        };
        write(&(len as u64), self.out)?;
        let kept = list.kept.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Things { way: self, list, kept, index: 0, copy: 0..0 })
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    not_on_the_way! {
        serialize_bool(bool);
        serialize_i8(i8);
        serialize_i16(i16);
        serialize_i32(i32);
        serialize_i64(i64);
        serialize_u8(u8);
        serialize_u16(u16);
        serialize_u32(u32);
        serialize_u64(u64);
        serialize_f32(f32);
        serialize_f64(f64);
        serialize_char(char);
        serialize_str(&str);
        serialize_bytes(&[u8]);
        serialize_none();
        serialize_unit();
        serialize_unit_struct(&'static str);
        serialize_unit_variant(&'static str, u32, &'static str);
        serialize_tuple(usize) -> Self::SerializeTuple;
        serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
        serialize_map(Option<usize>) -> Self::SerializeMap;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, _: &T) -> Result<(), Error> {
        self.serialize_unit()
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), Error> {
        self.serialize_unit()
    }
}
