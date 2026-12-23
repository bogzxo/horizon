//! Where scripts find entities by their name and their tag: `scene` and `world.query(tag)`. Both follow what changes, so
//! that a large level can make and destroy something in every tick.

use std::collections::HashMap;

use hidl_runtime::{Handle, Heap, List, Map, Object, Trap, Value};
use horizon_scene::{Entity, EntityId};

use super::Views;

#[derive(Default)]
pub(super) struct Names {
    /// By the index of an entity, what it was called when it was looked at last, and its tag.
    of: Vec<Option<(EntityId, String, String)>>,
    names: HashMap<String, Name>,
    tags: HashMap<String, Tag>,
    /// What has to be shown again.
    stale_names: Vec<String>,
    stale_tags: Vec<String>,
    /// Whether `scene` and the lists in the heap were made with this.
    is_shown: bool,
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
        if let Some((known, name, tag)) = &self.of[id.index()] {
            if (*known, name, tag) == (id, &entity.name, &entity.tag) {
                return;
            }
            self.gone(*known);
        }
        self.of[id.index()] = Some((id, entity.name.clone(), entity.tag.clone()));
        if !entity.name.is_empty() {
            join(&mut self.names.entry(entity.name.clone()).or_default().ids, id);
            self.stale_names.push(entity.name.clone());
        }
        if !entity.tag.is_empty() {
            join(&mut self.tags.entry(entity.tag.clone()).or_default().ids, id);
            self.stale_tags.push(entity.tag.clone());
        }
    }

    pub fn gone(&mut self, id: EntityId) {
        let Some(slot) = self.of.get_mut(id.index()) else { return };
        let Some((_, name, tag)) = slot.take_if(|(known, ..)| *known == id) else { return };
        if let Some(known) = self.names.get_mut(&name) {
            leave(&mut known.ids, id);
            self.stale_names.push(name);
        }
        if let Some(known) = self.tags.get_mut(&tag) {
            leave(&mut known.ids, id);
            self.stale_tags.push(tag);
        }
    }

    /// Brings `scene` and the lists of the tags in the heap up to date.
    pub fn show(
        &mut self,
        heap: &mut Heap,
        views: &Views,
        scene: Handle<Object>,
        by_tag: Handle<Map>,
    ) -> Result<(), Trap> {
        let view = |id: EntityId| views.get(&id).map(|view| view.handle);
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
            for (_, name, tag) in self.of.iter().flatten() {
                self.stale_names.push(name.clone());
                self.stale_tags.push(tag.clone());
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
        Ok(())
    }
}
