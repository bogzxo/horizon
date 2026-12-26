//! `animation_event` of an `Animator3D` and a `Locomotion3D`: who waits for a moment of a clip that has a name.
//!
//! The animations go on in the step of the world, which lists what they came past. So whoever waits is told in front of the
//! scripts of the next tick, as `on_animation_event` is.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::{Mesh3D, Rigs3D};

/// So many ticks in a row nothing may come to the event before nobody waits for it any more. A script says what is to be
/// played in the tick in which it begins to wait, or right after it.
const PATIENCE: u32 = 3;

/// Somebody who waits. It belongs to the state of a game, so going back leads into the middle of it.
#[derive(Clone)]
pub(super) struct Awaited {
    /// The one with the animator, or the one that walks with it.
    entity: EntityId,
    name: Text,
    task: TaskId,
    /// For how many ticks nothing has come to it.
    missed: u32,
}

/// Whose clips are meant. Somebody who walks often has the model below.
fn animated(world: &World, entity: EntityId) -> EntityId {
    Locomotion3D::model(world, entity).unwrap_or(entity)
}

/// Whether the animator on an entity still comes to an event with this name. A model that isn't there yet can have any.
fn comes(world: &World, entity: EntityId, name: &str) -> bool {
    let Some(animator) = world.get::<Animator3D>(entity) else { return false };
    let Some(mesh) = world.get::<Mesh3D>(entity).filter(|mesh| !mesh.asset.as_str().is_empty()) else { return false };
    let rigs = world.resources.get::<Rigs3D>().filter(|rigs| rigs.get(&mesh.asset).is_some());
    rigs.is_none_or(|rigs| animator.comes_to(name, rigs.events(&mesh.asset)))
}

impl GameplayHost {
    /// Takes what scripts wait for since the last time, with the tasks, which would end when tasks are delivered.
    pub(super) fn hold_animation_events(&mut self) -> Result<(), Trap> {
        let Some(wanted) = self.globals.asked.animation_events else { return Ok(()) };
        let mut next = match self.vm.global(wanted)? {
            Value::Null => return Ok(()),
            next => next.clone(),
        };
        self.vm.set_global(wanted, Value::Null)?;
        let mut requests = Vec::new();
        while let Value::Object(request) = next {
            requests.push(request);
            next = self.vm.heap().object(request)?.get("before").cloned().unwrap_or(Value::Null);
        }
        for request in requests.into_iter().rev() {
            let heap = self.vm.heap();
            let fields = heap.object(request)?;
            let (Some(Value::Task(task)), Some(Value::Text(name))) = (fields.get("task"), fields.get("name")) else { continue };
            let (task, name) = (heap.task(*task)?.id, name.clone());
            let entity = self.entity_of(fields.get("entity"));
            // One that was stopped in the tick in which it began has nothing to wait for.
            if !self.vm.hold_task(task) {
                continue;
            }
            match entity {
                Some(entity) => self.state.awaited.push(Awaited { entity, name, task, missed: 0 }),
                None => self.vm.end_task(task, PortableValue::Bool(false)),
            }
        }
        Ok(())
    }

    /// Tells those whose event came in the last step of the world, and those whose event can't come any more.
    pub(super) fn run_animation_events(&mut self, world: &World) {
        if self.state.awaited.is_empty() {
            return;
        }
        let passed = world.resources.get::<AnimationEvents3D>().map_or(&[][..], |events| &events.0);
        let vm = &mut self.vm;
        self.state.awaited.retain_mut(|Awaited { entity, name, task, missed }| {
            if vm.task_is_done(*task) {
                return false;
            }
            let model = animated(world, *entity);
            let has_come = passed.iter().any(|(who, which)| *who == model && which == name.as_str());
            *missed = if has_come || comes(world, model, name.as_str()) { 0 } else { *missed + 1 };
            let is_over = has_come || *missed >= PATIENCE;
            if is_over {
                vm.end_task(*task, PortableValue::Bool(has_come));
            }
            !is_over
        });
    }

    /// Ends what the scripts of a scene wait for, because the next one has others.
    pub(super) fn give_up_animation_events(&mut self) -> Result<(), Trap> {
        self.hold_animation_events()?;
        for Awaited { task, .. } in std::mem::take(&mut self.state.awaited) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        Ok(())
    }
}
