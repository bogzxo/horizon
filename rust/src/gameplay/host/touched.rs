//! What the host need not look at again: the entities no script changed since the end of the last tick, and what is
//! the same for all children of an entity.

use std::collections::BTreeSet;

use glam::Affine3;
use hidl_runtime::Heap;
use horizon_scene::{Entity, EntityId, Population, SeenChanges, World};

use super::{CompView, GameplayHost, Seen, View, Views};

/// The entities whose views a script may have changed. The heap tells which objects were written of those the host
/// watches. An entity with an object that it does not watch is looked at in every tick.
#[derive(Default)]
pub(super) struct Touched {
    /// The timeline of the heap that all of this is about. None when everything has to be looked at.
    timeline: Option<u32>,
    /// By the handle slot of an object or a list, the index of the entity it shows something of.
    owners: Vec<u32>,
    /// By the index of an entity, whether it is in `marked`.
    marks: Vec<bool>,
    /// The indices of the entities to look at.
    marked: Vec<u32>,
    /// The entities of the last time, for its memory.
    pub changed: Vec<EntityId>,
}

const NOBODY: u32 = u32::MAX;

impl Touched {
    /// The next time every entity is looked at.
    pub fn forget(&mut self) {
        self.timeline = None;
    }

    pub fn mark(&mut self, id: EntityId) {
        mark(&mut self.marks, &mut self.marked, id.index() as u32);
    }

    /// What is written to the object or list with these [`bits`](hidl_runtime::Handle::to_bits) is written to `id`.
    pub fn own(&mut self, id: EntityId, bits: (u64, u32)) {
        let slot = bits.0 as u32 as usize;
        if self.owners.len() <= slot {
            self.owners.resize(slot + 1, NOBODY);
        }
        self.owners[slot] = id.index() as u32;
    }

    pub fn own_lists(&mut self, id: EntityId, comp: &CompView, heap: &Heap) {
        for list in comp.lists(heap) {
            self.own(id, list.to_bits());
        }
    }

    /// The entity has a new view.
    pub fn adopt(&mut self, id: EntityId, view: &View) {
        let comps = view.comps.iter().map(|comp| comp.handle);
        for object in view.objects().into_iter().flatten().chain(comps) {
            self.own(id, object.to_bits());
        }
        self.mark(id);
    }

    /// The host has looked at the entity. Whether it has to do so again even if nothing is written to it.
    pub fn settle(&mut self, id: EntityId, views: &Views, heap: &Heap) {
        let Some(view) = views.get(&id) else { return };
        for comp in &view.comps {
            self.own_lists(id, comp, heap);
        }
        if !view.is_watched(heap) {
            self.mark(id);
        }
    }
}

fn mark(marks: &mut Vec<bool>, marked: &mut Vec<u32>, index: u32) {
    if marks.len() <= index as usize {
        marks.resize(index as usize + 1, false);
    }
    if !std::mem::replace(&mut marks[index as usize], true) {
        marked.push(index);
    }
}

/// What the views show of the world, so that they are brought up to date only where it has changed.
#[derive(Default)]
pub(super) struct Changes {
    /// That for which the host has a view of every entity.
    pub population: Population,
    seen: SeenChanges,
    /// By the index of an entity with children, what they had from it when they were looked at last.
    given: Vec<Option<Given>>,
    /// Entities that show something else than what the world tells the changes of.
    restless: BTreeSet<EntityId>,
    slots: Vec<usize>,
    /// The entities to bring up to date, in the order of the world.
    pub ids: Vec<EntityId>,
}

#[derive(Clone, Copy, PartialEq)]
struct Given {
    to: EntityId,
    enabled: bool,
    arm: bool,
    /// To the bit, as the views compare it.
    matrix: Option<[u32; 12]>,
    flat: [u32; 5],
}

impl Changes {
    /// Whether the entity has to be looked at in every tick.
    pub fn set_restless(&mut self, id: EntityId, restless: bool) {
        if !restless {
            self.restless.remove(&id);
        } else if !self.restless.contains(&id) {
            self.restless.insert(id);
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
        self.changes.seen = SeenChanges::default();
        self.names.forget_what_is_shown();
        self.kinds.forget_what_is_shown();
        for view in self.state.views.all_mut() {
            view.known = None;
            view.seen.iter_mut().for_each(Seen::forget);
            for comp in &mut view.comps {
                comp.seen.forget();
                comp.own_values = false;
            }
        }
    }

    /// Finds the entities whose views may show something that isn't so any more.
    pub(super) fn find_changed(&mut self, world: &World) {
        let Changes { seen, given, restless, slots, ids, .. } = &mut self.changes;
        ids.clear();
        self.above.begin();
        let above = &mut self.above;
        // What the children of an entity have from it now, and whether that is something else.
        let mut gives = |id: EntityId, entity: &Entity| {
            let now = (!entity.children().is_empty()).then(|| {
                let Shelter { enabled, arm, matrix } = above.get(world, id);
                let flat = world.transform(id).unwrap_or_default();
                Given {
                    to: id,
                    enabled,
                    arm,
                    matrix: matrix.map(|matrix| matrix.to_cols_array().map(f32::to_bits)),
                    flat: [flat.position.x, flat.position.y, flat.rotation, flat.scale.x, flat.scale.y]
                        .map(f32::to_bits),
                }
            });
            if given.len() <= id.index() {
                given.resize(id.index() + 1, None);
            }
            now.is_some() && std::mem::replace(&mut given[id.index()], now) != now
        };
        let Some(changes) = world.changes_since(seen) else {
            for (id, entity) in world.iter() {
                gives(id, entity);
                ids.push(id);
            }
            return;
        };
        slots.clear();
        slots.extend(changes);
        // The world may not have taken what a script wrote in the last tick, and then the script has to see the value
        // of the world again. No test covers `touched.changed` here: without it they all pass.
        slots.extend(restless.iter().chain(&self.touched.changed).map(|id| id.index()));
        while let Some(slot) = slots.pop() {
            let Some((id, entity)) = world.entity_in(slot) else { continue };
            ids.push(id);
            if gives(id, entity) {
                slots.extend(entity.children().iter().map(|child| child.index()));
            }
        }
        // One place in the world has one entity, so this is the order of the ids and quicker to compare.
        ids.sort_unstable_by_key(|id| id.index());
        ids.dedup();
        restless.retain(|id| world.contains(*id));
    }

    /// Compares every view with the world as if nobody had told what changed.
    #[cfg(debug_assertions)]
    pub(super) fn nothing_is_stale(&mut self, world: &World) {
        self.names_are_right(world);
        self.kinds_are_right();
        for id in &self.state.order {
            let (Some(entity), Some(view)) = (world.entity(*id), self.state.views.get(id)) else { continue };
            let name = &entity.name;
            assert_eq!(view.shadow.enabled, world.hierarchy_enabled(*id), "whether '{name}' is on");
            assert_eq!(view.shadow.tags, entity.tags, "the tags of '{name}'");
            if let Some(local) = entity.transform3d() {
                let position = super::view3d::world_position(world, *id, *local);
                let shows = view.spatial.as_ref().is_some_and(|spatial| spatial.shows(*local, position));
                assert!(shows, "a script sees '{name}' where it was");
            } else {
                let local = entity.transform();
                let position = world.world_position(*id).unwrap_or(local.position);
                let now = [local.position, position, local.scale].map(|v| v.to_array().map(f32::to_bits));
                let shadow = &view.shadow;
                let shown =
                    [shadow.position, shadow.world_position, shadow.scale].map(|v| v.to_array().map(f32::to_bits));
                assert!(now == shown && local.rotation == shadow.rotation, "a script sees '{name}' where it was");
            }
            for comp in &view.comps {
                let same = self.registry.component_unchanged(world, *id, comp.ty.slot, comp.nth, comp.ty.part, &comp.shadow);
                assert_ne!(same, Some(false), "a script sees {} of '{name}' as it was", comp.field);
            }
        }
    }

    #[cfg(debug_assertions)]
    fn names_are_right(&self, world: &World) {
        use hidl_runtime::Value;
        use std::collections::BTreeMap;

        let heap = self.vm.heap();
        let view = |id: &EntityId| self.state.views.get(id).map(|view| Value::Object(view.handle));
        let field = |object, name| heap.object(object).ok().and_then(|fields| fields.get(name)).cloned();
        let (mut names, mut tags) = (BTreeMap::new(), BTreeMap::<_, Vec<_>>::new());
        for (id, entity) in world.iter() {
            names.entry(entity.name.as_str()).or_insert_with(|| view(&id));
            for tag in &entity.tags {
                let tagged = tags.entry(tag.as_str()).or_default();
                tagged.extend(view(&id).filter(|view| !tagged.contains(view)));
            }
        }
        names.remove("");
        tags.remove("");
        let Some(Value::Object(scene)) = field(self.globals.anchor, "scene") else { panic!("there is no scene") };
        let shown = heap.object(scene).expect("it is alive").iter();
        let shown: BTreeMap<_, _> = shown.map(|(name, value)| (name.as_str(), Some(value.clone()))).collect();
        assert_eq!(shown, names, "the names that scripts find in the scene");
        let Some(Value::Map(by_tag)) = field(self.globals.world_view, "by_tag") else { panic!("there are no tags") };
        let list = |value: &Value| match value {
            Value::List(list) => heap.list(*list).expect("it is alive").to_vec(),
            other => panic!("{other:?} is no list"),
        };
        let shown = heap.map(by_tag).expect("it is alive").iter();
        let shown: BTreeMap<_, _> = shown.map(|(tag, value)| (tag.as_str(), list(value))).collect();
        assert_eq!(shown, tags, "what scripts find by a tag");
        let entities: BTreeMap<_, _> =
            self.state.views.0.iter().flatten().map(|(id, view)| (view.handle.to_bits(), *id)).collect();
        let shown = |object| -> BTreeMap<String, Option<EntityId>> {
            let fields = heap.object(object).expect("it is alive").iter();
            let entity = |value: &Value| match value {
                Value::Object(object) => entities.get(&object.to_bits()).copied(),
                _ => None,
            };
            fields.map(|(name, value)| (name.as_str().to_owned(), entity(value))).collect()
        };
        // Those that have their name alone.
        let alone = |ids: &[EntityId]| {
            let mut found = BTreeMap::new();
            for id in ids {
                let name = &world.entity(*id).expect("it is there").name;
                found.entry(name.clone()).and_modify(|other| *other = None).or_insert(Some(*id));
            }
            found.retain(|name, id| !name.is_empty() && id.is_some());
            found
        };
        for (id, view) in self.state.views.0.iter().flatten() {
            let mut shown = shown(view.handle);
            let mut below = alone(world.children_of(*id).unwrap_or(&[]));
            let comps = view.comps.iter().map(|comp| comp.field.as_str());
            let scripts = self.state.instances.iter().filter(|instance| instance.entity == *id);
            for own in comps.chain(scripts.map(|instance| &*instance.field)) {
                below.remove(own);
            }
            shown.retain(|_, entity| entity.is_some());
            assert_eq!(shown, below, "what scripts find below an entity");
        }
        for instance in &self.state.instances {
            let Some(nodes) = instance.nodes else { continue };
            let mut below = world.children_of(instance.entity).unwrap_or(&[]).to_vec();
            let mut at = 0;
            while let Some(&id) = below.get(at) {
                below.extend(world.children_of(id).unwrap_or(&[]));
                at += 1;
            }
            assert_eq!(shown(nodes), alone(&below), "what scripts find in nodes");
        }
    }

    /// The entities whose views may have changed, in the order of the world.
    pub(super) fn find_touched(&mut self, _world: &World) -> Vec<EntityId> {
        let heap = self.vm.heap_mut();
        let touched = &mut self.touched;
        if touched.timeline == Some(heap.timeline()) {
            let Touched { owners, marks, marked, .. } = touched;
            heap.take_touched(|slot| {
                if let Some(&owner) = owners.get(slot as usize)
                    && owner != NOBODY
                {
                    mark(marks, marked, owner);
                }
            });
        } else {
            touched.timeline = Some(heap.timeline());
            heap.take_touched(|_| {});
            touched.owners.clear();
            for (id, view) in self.state.views.0.iter().flatten() {
                touched.adopt(*id, view);
            }
        }
        let mut found = std::mem::take(&mut touched.changed);
        found.clear();
        let mut marked = std::mem::take(&mut touched.marked);
        marked.sort_unstable();
        for index in marked.drain(..) {
            touched.marks[index as usize] = false;
            // Something may have been written to what is left of one that is gone.
            found.extend(self.state.views.0.get(index as usize).into_iter().flatten().map(|(id, _)| *id));
        }
        touched.marked = marked;
        #[cfg(debug_assertions)]
        self.nothing_is_missed(_world, &found);
        found
    }

    /// Compares every view as if nobody had told what changed.
    #[cfg(debug_assertions)]
    fn nothing_is_missed(&mut self, world: &World, found: &[EntityId]) {
        let mut found = found.iter().peekable();
        let heap = self.vm.heap_mut();
        for id in &self.state.order {
            // Where several are destroyed in one tick, the views of the first are still there when the next one goes.
            if found.next_if_eq(&id).is_some() || !world.contains(*id) {
                continue;
            }
            let Some(view) = self.state.views.get(id) else { continue };
            assert!(view.is_known(heap), "a script changed the view of entity {id:?} unseen");
            for comp in &view.comps {
                let known = comp.is_current(heap);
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
