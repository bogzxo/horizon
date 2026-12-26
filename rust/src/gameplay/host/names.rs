//! Where scripts find entities: `scene` and `world.query(tag)` by name and tag, `me.Model.Hat` by the way down to one,
//! and `nodes.Hat` by a name that is there once below the owner. All of it follows what changes, so that a large level
//! can make and destroy something in every tick, and finding something costs no more than reading a field.

use std::collections::{BTreeSet, HashMap, HashSet};

use hidl_runtime::{Handle, Heap, List, Map, Object, Trap, Value};
use horizon_scene::{Entity, EntityId};

use super::Views;

#[derive(Default)]
pub(super) struct Names {
    /// By the index of an entity, what was known of it when it was looked at last.
    of: Vec<Option<Known>>,
    names: HashMap<String, Name>,
    tags: HashMap<String, Tag>,
    /// What is right below an entity.
    below: HashMap<EntityId, HashMap<String, Child>>,
    /// What has to be shown again.
    stale_names: Vec<String>,
    stale_tags: Vec<String>,
    stale_children: Vec<(EntityId, String)>,
    /// Those with something else below them, however deep.
    pub stale_owners: BTreeSet<EntityId>,
    /// Whether `scene` and the lists in the heap were made with this.
    is_shown: bool,
}

#[derive(Clone, PartialEq)]
struct Known {
    id: EntityId,
    name: String,
    tags: Vec<String>,
    parent: Option<EntityId>,
}

#[derive(Default)]
struct Name {
    /// Everybody with the name, in the order of the world. The first one has it.
    ids: Vec<EntityId>,
    shown: Option<EntityId>,
}

#[derive(Default)]
struct Tag {
    ids: Vec<EntityId>,
    list: Option<Handle<List>>,
}

#[derive(Default)]
struct Child {
    /// Everybody with the name below the same entity. Only one alone is shown.
    ids: Vec<EntityId>,
    shown: Option<Handle<Object>>,
}

fn join(ids: &mut Vec<EntityId>, id: EntityId) {
    if let Err(at) = ids.binary_search(&id) {
        ids.insert(at, id);
    }
}

fn leave(ids: &mut Vec<EntityId>, id: EntityId) {
    if let Ok(at) = ids.binary_search(&id) {
        ids.remove(at);
    }
}

impl Names {
    /// The next time everything in the heap is compared.
    pub fn forget_what_is_shown(&mut self) {
        self.is_shown = false;
    }

    pub fn note(&mut self, id: EntityId, entity: &Entity) {
        if self.of.len() <= id.index() {
            self.of.resize(id.index() + 1, None);
        }
        let parent = entity.parent();
        if let Some(known) = &self.of[id.index()] {
            if (known.id, &known.name, &known.tags, known.parent) == (id, &entity.name, &entity.tags, parent) {
                return;
            }
            self.gone(known.id);
        }
        let known = Known { id, name: entity.name.clone(), tags: entity.tags.clone(), parent };
        if !known.name.is_empty() {
            join(&mut self.names.entry(known.name.clone()).or_default().ids, id);
            self.stale_names.push(known.name.clone());
            if let Some(parent) = parent {
                let below = self.below.entry(parent).or_default();
                join(&mut below.entry(known.name.clone()).or_default().ids, id);
                self.stale_children.push((parent, known.name.clone()));
            }
        }
        for tag in known.tags.iter().filter(|tag| !tag.is_empty()) {
            join(&mut self.tags.entry(tag.clone()).or_default().ids, id);
            self.stale_tags.push(tag.clone());
        }
        self.of[id.index()] = Some(known);
        self.tell_above(parent);
    }

    pub fn gone(&mut self, id: EntityId) {
        let Some(slot) = self.of.get_mut(id.index()) else { return };
        let Some(Known { name, tags, parent, .. }) = slot.take_if(|known| known.id == id) else { return };
        if let Some(known) = self.names.get_mut(&name) {
            leave(&mut known.ids, id);
            self.stale_names.push(name.clone());
        }
        for tag in tags {
            if let Some(known) = self.tags.get_mut(&tag) {
                leave(&mut known.ids, id);
                self.stale_tags.push(tag);
            }
        }
        if let Some(parent) = parent
            && let Some(known) = self.below.get_mut(&parent).and_then(|below| below.get_mut(&name))
        {
            leave(&mut known.ids, id);
            self.stale_children.push((parent, name));
        }
        self.tell_above(parent);
    }

    fn parent(&self, id: EntityId) -> Option<EntityId> {
        self.known(id)?.parent
    }

    fn known(&self, id: EntityId) -> Option<&Known> {
        self.of.get(id.index())?.as_ref().filter(|known| known.id == id)
    }

    /// What the entity was called when it was looked at last. Nothing for one without a name.
    pub fn name(&self, id: EntityId) -> Option<&str> {
        Some(self.known(id)?.name.as_str()).filter(|name| !name.is_empty())
    }

    /// Whoever moves tells those above its old and its new place. So the way up may end at one that is told already,
    /// and at one nothing is known of yet.
    fn tell_above(&mut self, mut above: Option<EntityId>) {
        while let Some(id) = above.filter(|id| self.stale_owners.insert(*id)) {
            above = self.parent(id);
        }
    }

    /// The ways down from `owner` to everything called `name`.
    pub fn ways(&self, owner: EntityId, name: &str) -> Vec<String> {
        let ids = self.names.get(name).map_or(&[][..], |known| &known.ids);
        let way = |&id: &EntityId| {
            let (mut id, mut way) = (id, vec![]);
            while id != owner {
                let known = self.of.get(id.index())?.as_ref().filter(|known| known.id == id)?;
                way.push(known.name.as_str());
                id = known.parent?;
            }
            way.push("me");
            way.reverse();
            Some(way.join("."))
        };
        ids.iter().filter_map(way).filter(|way| way != "me").collect()
    }

    /// Brings what scripts find in the heap up to date. `scripts` are the objects of the scripts on the entities.
    pub fn show(
        &mut self,
        heap: &mut Heap,
        views: &Views,
        scene: Handle<Object>,
        by_tag: Handle<Map>,
        scripts: impl Iterator<Item = (u64, u32)>,
    ) -> Result<(), Trap> {
        let view = |id: EntityId| views.get(&id).map(|view| view.handle);
        let is_shown = self.is_shown;
        if !std::mem::replace(&mut self.is_shown, true) {
            let shown: HashMap<_, _> =
                heap.object(scene)?.iter().map(|(name, value)| (name.clone(), value.clone())).collect();
            for (name, value) in &shown {
                let known = self.names.entry(name.as_str().to_owned()).or_default();
                let of = known.ids.first().copied().filter(|id| view(*id).map(Value::Object).as_ref() == Some(value));
                known.shown = of;
                if of.is_none() {
                    heap.remove_field(scene, name.as_str())?;
                }
            }
            let tags: Vec<_> = heap.map(by_tag)?.iter().map(|(tag, _)| tag.clone()).collect();
            for tag in tags {
                heap.map_remove(by_tag, tag.as_str())?;
            }
            // In the order of the world, so that two games that went the same way have it the same way.
            self.stale_names.clear();
            self.stale_tags.clear();
            for known in self.of.iter().flatten() {
                self.stale_names.push(known.name.clone());
                self.stale_tags.extend(known.tags.iter().cloned());
            }
        }
        for name in self.stale_names.drain(..) {
            let Some(known) = self.names.get_mut(&name) else { continue };
            let first = known.ids.first().copied();
            if first != known.shown {
                match first.and_then(view) {
                    Some(view) => heap.set_field(scene, &name, Value::Object(view))?,
                    None => drop(heap.remove_field(scene, &name)?),
                }
                known.shown = first;
            }
            if first.is_none() {
                self.names.remove(&name);
            }
        }
        for (tag, known) in &self.tags {
            // A script has the list itself, and may have taken something out of it.
            if known.list.is_some_and(|list| !heap.is_list_watched(list)) {
                self.stale_tags.push(tag.clone());
            }
        }
        self.stale_tags.sort_unstable();
        self.stale_tags.dedup();
        for tag in self.stale_tags.drain(..) {
            let Some(known) = self.tags.get_mut(&tag) else { continue };
            if known.ids.is_empty() {
                heap.map_remove(by_tag, &tag)?;
                self.tags.remove(&tag);
                continue;
            }
            let list = heap.list_from(known.ids.iter().filter_map(|id| view(*id)).map(Value::Object).collect())?;
            heap.map_insert(by_tag, &tag, Value::List(list))?;
            heap.watch_list(list)?;
            known.list = Some(list);
        }
        if !is_shown {
            self.compare_children(heap, views, scripts)?;
        }
        self.show_children(heap, views)
    }

    /// Finds out what the views show of what is below their entities.
    fn compare_children(
        &mut self,
        heap: &mut Heap,
        views: &Views,
        scripts: impl Iterator<Item = (u64, u32)>,
    ) -> Result<(), Trap> {
        for below in self.below.values_mut() {
            below.values_mut().for_each(|child| child.shown = None);
        }
        self.stale_children.clear();
        let comps = views.0.iter().flatten().flat_map(|(_, view)| &view.comps);
        let parts: HashSet<_> = comps.map(|comp| comp.handle.to_bits()).chain(scripts).collect();
        for (id, view) in views.0.iter().flatten() {
            // It may be one that is gone, of which the host has nothing any more.
            let is_entity = |value: &Value| match value {
                Value::Object(shown) if !parts.contains(&shown.to_bits()) => {
                    heap.object(*shown).is_ok_and(|fields| fields.get("pose").is_some()).then_some(*shown)
                }
                _ => None,
            };
            let fields = heap.object(view.handle)?.iter();
            let shown: Vec<_> = fields.filter_map(|(name, value)| Some((name.clone(), is_entity(value)?))).collect();
            for (name, shown) in shown {
                match self.below.get_mut(id).and_then(|below| below.get_mut(name.as_str())) {
                    Some(child) => {
                        child.shown = Some(shown);
                        self.stale_children.push((*id, name.as_str().to_owned()));
                    }
                    None => drop(heap.remove_field(view.handle, name.as_str())?),
                }
            }
        }
        for known in self.of.iter().flatten() {
            if let Some(parent) = known.parent.filter(|_| !known.name.is_empty()) {
                self.stale_children.push((parent, known.name.clone()));
            }
            self.stale_owners.insert(known.id);
        }
        Ok(())
    }

    fn show_children(&mut self, heap: &mut Heap, views: &Views) -> Result<(), Trap> {
        for (parent, name) in self.stale_children.drain(..) {
            let Some(view) = views.get(&parent).map(|view| view.handle) else {
                self.below.remove(&parent);
                continue;
            };
            let Some(below) = self.below.get_mut(&parent) else { continue };
            let Some(child) = below.get_mut(&name) else { continue };
            let now = match child.ids[..] {
                [id] => views.get(&id).map(|view| view.handle),
                _ => None,
            };
            let shows = heap.object(view)?.get(&name);
            // What the entity has itself, such as a component, wins.
            let is_free = match (shows, child.shown) {
                (None, _) => true,
                (Some(Value::Object(there)), Some(shown)) => *there == shown,
                _ => false,
            };
            if !is_free {
                child.shown = None;
            } else {
                match now {
                    Some(now) => heap.set_field(view, &name, Value::Object(now))?,
                    None if shows.is_some() => drop(heap.remove_field(view, &name)?),
                    None => {}
                }
                child.shown = now;
            }
            if child.ids.is_empty() {
                below.remove(&name);
                if below.is_empty() {
                    self.below.remove(&parent);
                }
            }
        }
        Ok(())
    }
}
