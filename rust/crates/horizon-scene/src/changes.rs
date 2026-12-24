//! Which entities have changed, for somebody who comes by once a frame and would have to look at all of them.

use std::any::TypeId;
use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::marker::PhantomData;

use crate::{Component, Entity, EntityId, World};

/// How far somebody has read the list of changes of a [`World`]. A new one has read nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeenChanges {
    world: u64,
    /// Changes up to this one are read.
    at: u64,
}

/// The entities of a world that have a component of type `T`, for somebody who asks for them once a frame. Only the first
/// time it goes over the whole world, and after that over what has changed.
pub struct Holders<T> {
    seen: SeenChanges,
    slots: BTreeSet<usize>,
    of: PhantomData<fn() -> T>,
}

impl<T> Default for Holders<T> {
    fn default() -> Self {
        Self { seen: SeenChanges::default(), slots: BTreeSet::new(), of: PhantomData }
    }
}

impl<T: Component> Holders<T> {
    /// All of them as they are now, also those that are switched off, in the order of [`World::iter`].
    pub fn find<'a>(&'a mut self, world: &'a World) -> impl Iterator<Item = (EntityId, &'a Entity)> + use<'a, T> {
        let holds = |slot: &usize| {
            let parts = world.entity_in(*slot).map(|(_, entity)| entity.components.iter());
            parts.is_some_and(|mut parts| parts.any(|part| part.type_id == TypeId::of::<T>()))
        };
        match world.changes_since(&mut self.seen) {
            Some(changes) => changes.for_each(|slot| {
                if holds(&slot) {
                    self.slots.insert(slot);
                } else {
                    self.slots.remove(&slot);
                }
            }),
            None => self.slots = (0..world.slots.len()).filter(holds).collect(),
        }
        self.slots.iter().filter_map(|slot| world.entity_in(*slot))
    }
}

/// The slots of a world in the order they were changed in. The changes are counted from 1.
///
/// An entity that somebody changes a hundred times between two frames is in it once, so it is never longer than the world
/// has slots, except for readers that come at different times.
#[derive(Default)]
pub(crate) struct ChangeLog {
    entries: VecDeque<u32>,
    /// The number of the last change.
    count: u64,
    /// By slot, the number of its last change that is in the list.
    last: Vec<u64>,
    /// Up to where the reader that is furthest has read.
    read: Cell<u64>,
}

impl ChangeLog {
    /// Changes that are kept beyond two for each slot.
    const SPARE: usize = 64;

    /// The world has a slot more.
    pub(crate) fn grow(&mut self) {
        self.last.push(0);
    }

    #[inline]
    pub(crate) fn note(&mut self, slot: usize) {
        // Everybody still has that one before them.
        if self.last[slot] <= self.read.get() {
            self.push(slot);
        }
    }

    fn push(&mut self, slot: usize) {
        self.count += 1;
        self.last[slot] = self.count;
        self.entries.push_back(slot as u32);
        if self.entries.len() > self.last.len() * 2 + Self::SPARE {
            self.entries.pop_front();
        }
    }

    /// Everything has changed. Whoever reads next has to look at the whole world.
    pub(crate) fn start_again(&mut self, slots: usize) {
        self.entries.clear();
        self.last.clear();
        self.last.resize(slots, 0);
        self.count += 1;
        self.read.set(self.count);
    }

    /// The number of the change before the first in the list.
    fn before(&self) -> u64 {
        self.count - self.entries.len() as u64
    }
}

impl World {
    /// The slots in which something has changed since `seen` last read them, each of them once: the entity itself, its own
    /// pose, one of its components, or it is a new one or gone. [`entity_in`](Self::entity_in) says what is in a slot now.
    /// `None` when that isn't known, because `seen` read another world, comes for the first time or after too long, or the
    /// world went back to a snapshot. Then everything may have changed.
    ///
    /// As with [`changed`](Self::changed), a change of a parent is one of the parent alone. Other than there, a call of
    /// [`capture_transforms`](Self::capture_transforms) counts only for entities that it gives another
    /// [`interpolated_matrix`](Self::interpolated_matrix).
    pub fn changes_since<'w>(&'w self, seen: &mut SeenChanges) -> Option<impl Iterator<Item = usize> + use<'w>> {
        let log = &self.log;
        let last = std::mem::replace(seen, SeenChanges { world: self.identity.0, at: log.count });
        log.read.set(log.count);
        let before = log.before();
        if last.world != self.identity.0 || last.at < before {
            return None;
        }
        let changes = log.entries.range((last.at - before) as usize..).zip(last.at + 1..);
        Some(changes.filter(move |(slot, change)| log.last[**slot as usize] == *change).map(|(slot, _)| *slot as usize))
    }

    /// The entity whose [`index`](EntityId::index) this is.
    pub fn entity_in(&self, slot: usize) -> Option<(EntityId, &Entity)> {
        let s = self.slots.get(slot)?;
        let id = EntityId { world: self.identity.0, slot: slot as u32, generation: s.generation };
        Some((id, s.entity.as_ref()?))
    }

    /// Whether [`interpolated_matrix`](Self::interpolated_matrix) depends on how far a frame is between two ticks because of
    /// the entity's own 3D pose. That of a parent isn't asked.
    pub fn is_between_poses(&self, id: EntityId) -> bool {
        self.entity(id).is_some_and(|entity| entity.spatial.is_between())
    }
}
