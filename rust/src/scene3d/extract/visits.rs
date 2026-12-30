//! Whom a frame has to look at. Nearly everything in a world stands still, and what stood still in the last frame is drawn
//! as it was, so a frame only visits
//!
//! - what the world says has changed, see [`World::changes_since`],
//! - who asked for it in the last frame, because a pose is between two ticks or was in the last frame, or because a cut
//!   block waits for its mesh,
//! - the users of a mesh or texture that has arrived,
//! - what is below any of these, if its place, whether it is shown or whether it is a block has changed,
//! - and the blocks that any of these is cut out of or joined to.
//!
//! Lights and other things that a frame lists anew are in a list of their own.

use std::any::TypeId;
use std::collections::HashMap;

use glam::Affine3;

use crate::components3d::{
    AudioArea3D, AudioListener3D, AudioSource3D, CharacterBody3D, DirectionalLight3D, PlantField3D, LightProbeVolume3D, OmniLight3D,
    ParticleEmitter3D,
    FogVolume3D, Hair3D, ReflectionProbe3D, SpotLight3D, Environment3D, EnvironmentVolume3D,
};
use crate::nature::{River3D, Water3D, Weather};
use crate::scene::{EntityId, SeenChanges};

/// What the children of an entity go by.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Passed {
    pub matrix: Option<Affine3>,
    pub shown: bool,
    /// Whether it has a block that children can act on.
    pub block: bool,
}

#[derive(Default)]
pub(super) struct Visits {
    pub seen: SeenChanges,
    /// The next frame looks at the whole world.
    pub all: bool,
    /// Visited by the next frame, whatever happens.
    again: Vec<EntityId>,
    /// Visited by this frame, in this order. Some are in it more than once.
    waiting: Vec<EntityId>,
    next: usize,
    /// By slot of the world, the walk that last came by.
    came: Vec<u32>,
    /// By slot of the world, for entities with children.
    passed: HashMap<u32, Passed>,
    /// Slots of the world whose entity has something that a frame lists anew, from the first to the last.
    pub listed: Vec<u32>,
    /// Entities that this frame came by.
    pub count: usize,
}

impl Visits {
    /// Before anything else in a frame.
    pub fn start(&mut self, all: bool) {
        self.waiting.clear();
        (self.next, self.count) = (0, 0);
        std::mem::swap(&mut self.waiting, &mut self.again);
        if all {
            self.waiting.clear();
            self.passed.clear();
            self.listed.clear();
        }
    }

    pub fn now(&mut self, id: EntityId) {
        self.waiting.push(id);
    }

    pub fn next_time(&mut self, id: EntityId) {
        self.again.push(id);
    }

    /// Those that this frame still has to come by, as far as is known by now.
    pub fn waiting(&self) -> &[EntityId] {
        &self.waiting[self.next.min(self.waiting.len())..]
    }

    pub fn next(&mut self) -> Option<EntityId> {
        self.next += 1;
        self.waiting.get(self.next - 1).copied()
    }

    /// Whether this is the first time that a walk comes by. A second visit would take the first for the last frame.
    pub fn is_first(&mut self, slot: usize, walk: u32) -> bool {
        if self.came.len() <= slot {
            self.came.resize(slot + 1, 0);
        }
        let first = std::mem::replace(&mut self.came[slot], walk) != walk;
        self.count += usize::from(first);
        first
    }

    /// Whether the children of an entity have to be visited. `None` for one without any.
    pub fn pass_on(&mut self, slot: usize, now: Option<Passed>) -> bool {
        match now {
            Some(now) => self.passed.insert(slot as u32, now) != Some(now),
            None => {
                if !self.passed.is_empty() {
                    self.passed.remove(&(slot as u32));
                }
                false
            }
        }
    }

    /// Nobody is in the slot any more.
    pub fn leave(&mut self, slot: usize) {
        self.pass_on(slot, None);
        put(&mut self.listed, slot, false);
    }
}

/// Puts a slot into a sorted list or takes it out.
pub(super) fn put(list: &mut Vec<u32>, slot: usize, there: bool) {
    let slot = slot as u32;
    if there && list.last().is_none_or(|last| *last < slot) {
        return list.push(slot);
    }
    match (list.binary_search(&slot), there) {
        (Ok(at), false) => drop(list.remove(at)),
        (Err(at), true) => list.insert(at, slot),
        _ => {}
    }
}

/// Whether a frame lists components of this kind anew.
pub(super) fn is_listed(kind: TypeId) -> bool {
    kind == TypeId::of::<OmniLight3D>()
        || kind == TypeId::of::<SpotLight3D>()
        || kind == TypeId::of::<DirectionalLight3D>()
        || kind == TypeId::of::<ReflectionProbe3D>()
        || kind == TypeId::of::<LightProbeVolume3D>()
        || kind == TypeId::of::<EnvironmentVolume3D>()
        || kind == TypeId::of::<FogVolume3D>()
        || kind == TypeId::of::<Hair3D>()
        || kind == TypeId::of::<PlantField3D>()
        || kind == TypeId::of::<ParticleEmitter3D>()
        || kind == TypeId::of::<AudioSource3D>()
        || kind == TypeId::of::<AudioArea3D>()
        || kind == TypeId::of::<AudioListener3D>()
        || kind == TypeId::of::<Environment3D>()
        || kind == TypeId::of::<Weather>()
        || kind == TypeId::of::<Water3D>()
        || kind == TypeId::of::<River3D>()
        || kind == TypeId::of::<CharacterBody3D>()
}

#[test]
fn a_list_of_slots_stays_sorted() {
    let mut list = vec![];
    for (slot, there) in [(4, true), (9, true), (4, true), (6, true), (7, false), (9, false), (1, true)] {
        put(&mut list, slot, there);
    }
    assert_eq!(list, [1, 4, 6]);
}
