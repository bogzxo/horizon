//! What the host need not look at again: the entities no script changed since the end of the last tick, and what is
//! the same for all children of an entity.

use glam::Affine3;
use hidl_runtime::Heap;
use horizon_scene::{EntityId, World};

use super::{GameplayHost, Seen, Views};

/// The entities whose views a script may have changed. The heap tells which objects were written of those the host
/// watches. An entity with an object that it does not watch is looked at in every tick.
#[derive(Default)]
pub(super) struct Touched {
    /// The timeline of the heap that all of this is about. None when everything has to be looked at.
    timeline: Option<u32>,
    /// By the handle slot of an object, the index of the entity it shows something of.
    owners: Vec<u32>,
    /// By the index of the entity.
    marks: Vec<bool>,
    /// The entities of the last time, for its memory.
    pub changed: Vec<EntityId>,
}

const NOBODY: u32 = u32::MAX;

impl Touched {
    /// The next time every entity is looked at. For when objects came or went.
    pub fn forget(&mut self) {
        self.timeline = None;
    }

    pub fn mark(&mut self, id: EntityId) {
        if let Some(mark) = self.marks.get_mut(id.index()) {
            *mark = true;
        }
    }

    /// Whether the host has to look at the entity again even if nothing is written to it.
    pub fn settle(&mut self, id: EntityId, views: &Views, heap: &Heap) {
        if let (Some(mark), Some(view)) = (self.marks.get_mut(id.index()), views.get(&id)) {
            *mark = !view.is_watched(heap);
        }
    }
}

impl GameplayHost {
    /// Whether each tick compares every entity with what the scripts have of it, as if nobody told what changed. It
    /// plays the same game, only slower. For tests of just that.
    #[doc(hidden)]
    pub fn look_at_everything(&mut self, everything: bool) {
        self.everything = everything;
    }

    pub(super) fn forget_what_is_known(&mut self) {
        self.touched.forget();
        for (_, view) in self.state.views.0.iter_mut().flatten() {
            view.known = None;
            view.seen.iter_mut().for_each(Seen::forget);
            for comp in &mut view.comps {
                comp.seen.forget();
                comp.own_values = false;
            }
        }
    }

    /// The entities whose views may have changed, in the order of the world.
    pub(super) fn find_touched(&mut self) -> Vec<EntityId> {
        let Touched { timeline, owners, marks, changed } = &mut self.touched;
        let heap = self.vm.heap_mut();
        if *timeline == Some(heap.timeline()) {
            heap.take_touched(|slot| {
                if let Some(&owner) = owners.get(slot as usize)
                    && owner != NOBODY
                {
                    marks[owner as usize] = true;
                }
            });
        } else {
            *timeline = Some(heap.timeline());
            heap.take_touched(|_| {});
            owners.clear();
            for (id, view) in self.state.views.0.iter().flatten() {
                let comps = view.comps.iter().map(|comp| comp.handle);
                for object in view.objects().into_iter().flatten().chain(comps) {
                    let slot = object.to_bits().0 as u32 as usize;
                    if owners.len() <= slot {
                        owners.resize(slot + 1, NOBODY);
                    }
                    owners[slot] = id.index() as u32;
                }
            }
            marks.clear();
            marks.resize(self.state.views.0.len(), true);
        }
        let mut found = std::mem::take(changed);
        found.clear();
        let marked = |id: &&EntityId| marks.get(id.index()).is_none_or(|mark| *mark);
        found.extend(self.state.order.iter().filter(marked));
        #[cfg(debug_assertions)]
        self.nothing_is_missed(&found);
        found
    }

    /// Compares every view as if nobody had told what changed.
    #[cfg(debug_assertions)]
    fn nothing_is_missed(&mut self, found: &[EntityId]) {
        let mut found = found.iter().peekable();
        let heap = self.vm.heap_mut();
        for id in &self.state.order {
            if found.next_if_eq(&id).is_some() {
                continue;
            }
            let Some(view) = self.state.views.get(id) else { continue };
            assert!(view.is_known(heap), "a script changed the view of entity {id:?} unseen");
            for comp in &view.comps {
                let known = comp.seen.is_current(heap, comp.handle);
                assert!(known, "a script changed {} of entity {id:?} unseen", comp.field);
            }
        }
    }
}

/// What the children of an entity have in common, for one look at the world.
#[derive(Clone, Copy)]
pub(in crate::gameplay) struct Shelter {
    pub enabled: bool,
    /// Whether it has a spring arm, which moves what is right below it.
    pub arm: bool,
    /// None if neither the entity nor what is above it is in 3D.
    pub matrix: Option<Affine3>,
}

/// The [`Shelter`] of each entity with children, by its index.
#[derive(Default)]
pub(super) struct Above {
    look: u64,
    known: Vec<Option<(u64, EntityId, Shelter)>>,
    /// Empty between two calls.
    path: Vec<EntityId>,
}

impl Above {
    /// The world may be another one from here on.
    pub fn begin(&mut self) {
        self.look += 1;
    }

    pub fn get(&mut self, world: &World, id: EntityId) -> Shelter {
        // Up to one that is known, and down again. A hierarchy may be deeper than the stack.
        let mut next = Some(id);
        let mut above = None;
        while let Some(id) = next {
            above = self.of(id);
            if above.is_some() {
                break;
            }
            self.path.push(id);
            next = world.entity(id).and_then(|entity| entity.parent());
        }
        while let Some(id) = self.path.pop() {
            let matrix = above.and_then(|above| above.matrix);
            let entity = world.entity(id);
            let local = entity.and_then(|entity| entity.transform3d()).map(|local| local.matrix());
            let shelter = Shelter {
                #[cfg(feature = "nanite")]
                arm: entity.is_some_and(|entity| entity.get::<crate::components3d::SpringArm3D>().is_some()),
                #[cfg(not(feature = "nanite"))]
                arm: false,
                enabled: entity.is_some_and(|entity| entity.enabled) && above.is_none_or(|above| above.enabled),
                matrix: match (matrix, local) {
                    (Some(above), Some(local)) => Some(above * local),
                    (above, local) => local.or(above),
                },
            };
            if self.known.len() <= id.index() {
                self.known.resize(id.index() + 1, None);
            }
            self.known[id.index()] = Some((self.look, id, shelter));
            above = Some(shelter);
        }
        above.unwrap_or(Shelter { enabled: false, arm: false, matrix: None })
    }

    fn of(&self, id: EntityId) -> Option<Shelter> {
        let &(look, of, shelter) = self.known.get(id.index())?.as_ref()?;
        ((look, of) == (self.look, id)).then_some(shelter)
    }
}
