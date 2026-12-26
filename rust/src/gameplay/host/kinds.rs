//! What `world.all(SpawnPoint)` gives: every component of one kind that a script declares. Scripts find the lists in the
//! heap, as those of `world.query(tag)`, and only a kind that something came to or went from gets a new one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use hidl_runtime::{Handle, List, Trap, Value};

use super::{GameplayHost, Kind};

#[derive(Default)]
pub(super) struct Kinds {
    /// The list each kind has in the heap.
    lists: HashMap<Rc<str>, Handle<List>>,
    /// What has to be shown again.
    stale: BTreeSet<Rc<str>>,
    /// Whether the lists in the heap were made with this.
    is_shown: bool,
}

impl Kinds {
    /// The next time every list is made again.
    pub fn forget_what_is_shown(&mut self) {
        self.is_shown = false;
    }

    /// One of this kind came or went.
    pub fn changed(&mut self, kind: &Rc<str>) {
        if !self.stale.contains(kind) {
            self.stale.insert(kind.clone());
        }
    }
}

impl GameplayHost {
    /// Brings the lists up to date.
    pub(super) fn show_kinds(&mut self) -> Result<(), Trap> {
        let heap = self.vm.heap_mut();
        let Some(&Value::Map(by_kind)) = heap.object(self.globals.world_view)?.get("by_kind") else {
            return Err(Trap::ExpectedReference);
        };
        let Kinds { lists, stale, is_shown } = &mut self.kinds;
        let components = self.state.instances.iter().filter(|instance| instance.kind == Kind::Component);
        if !std::mem::replace(is_shown, true) {
            let shown: Vec<_> = heap.map(by_kind)?.iter().map(|(kind, _)| kind.clone()).collect();
            for kind in shown {
                heap.map_remove(by_kind, kind.as_str())?;
            }
            lists.clear();
            stale.extend(components.clone().map(|instance| instance.type_name.clone()));
        }
        // A script has the list itself, and may have taken something out of it.
        stale.extend(lists.iter().filter(|(_, list)| !heap.is_list_watched(**list)).map(|(kind, _)| kind.clone()));
        if stale.is_empty() {
            return Ok(());
        }
        let mut all: BTreeMap<_, Vec<_>> = std::mem::take(stale).into_iter().map(|kind| (kind, vec![])).collect();
        for instance in components {
            if let Some(all) = all.get_mut(&instance.type_name) {
                all.push(instance.object.clone());
            }
        }
        for (kind, all) in all {
            if all.is_empty() {
                heap.map_remove(by_kind, &kind)?;
                lists.remove(&kind);
                continue;
            }
            let list = heap.list_from(all)?;
            heap.map_insert(by_kind, &kind, Value::List(list))?;
            heap.watch_list(list)?;
            lists.insert(kind, list);
        }
        Ok(())
    }

    /// Compares the lists with what there is, as if nobody had told what changed.
    #[cfg(debug_assertions)]
    pub(super) fn kinds_are_right(&self) {
        let heap = self.vm.heap();
        let mut all = BTreeMap::<&str, Vec<_>>::new();
        for instance in self.state.instances.iter().filter(|instance| instance.kind == Kind::Component) {
            all.entry(&*instance.type_name).or_default().push(instance.object.clone());
        }
        let world = heap.object(self.globals.world_view).expect("it is alive");
        let Some(&Value::Map(by_kind)) = world.get("by_kind") else { panic!("there are no kinds") };
        let shown = heap.map(by_kind).expect("it is alive").iter().map(|(kind, list)| match list {
            Value::List(list) => (kind.as_str(), heap.list(*list).expect("it is alive").to_vec()),
            other => panic!("{other:?} is no list"),
        });
        assert_eq!(shown.collect::<BTreeMap<_, _>>(), all, "what scripts find by a kind");
    }
}
