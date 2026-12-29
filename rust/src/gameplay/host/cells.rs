//! `world.load_around`, which loads the part of a large scene around a place before something goes there.
//!
//! What scripts ask for waits in a list of the prelude, the last one first, as for the agents in [`navigation`](super::navigation).
//! The world answers when the cells around the place are there, and what stands here is only who waits for it.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::gameplay::view3d::read_vec3;
#[cfg(not(target_arch = "wasm32"))]
use crate::scene3d::streaming::authored::{self, LoadId};

/// Who waits for a part of the scene. It belongs to the state of a game. After a jump back the world has forgotten what was
/// asked of it then, so the place is kept and asked for again.
#[derive(Clone, Default)]
pub(super) struct Loading {
    waiting: Vec<Waiting>,
}

#[derive(Clone)]
struct Waiting {
    #[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "all of the scene is there"))]
    place: Vec3,
    task: TaskId,
    #[cfg(not(target_arch = "wasm32"))]
    asked: Option<LoadId>,
}

impl Loading {
    /// The world isn't the one that was asked any more.
    pub(super) fn ask_again(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.waiting.iter_mut().for_each(|waiting| waiting.asked = None);
    }
}

impl GameplayHost {
    /// Takes what scripts asked for since the last time, with the tasks, which would end when tasks are delivered.
    pub(super) fn hold_cells(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.cells;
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
            let Some(Value::Task(task)) = fields.get("task") else { continue };
            let task = heap.task(*task)?.id;
            let place = fields.get("place").and_then(|place| read_vec3(heap, place)).filter(|place| place.is_finite());
            // One that was cancelled in the tick in which it was asked for never begins.
            if !self.vm.hold_task(task) {
                continue;
            }
            match place {
                Some(place) => self.state.loading.waiting.push(Waiting {
                    place,
                    task,
                    #[cfg(not(target_arch = "wasm32"))]
                    asked: None,
                }),
                None => self.vm.end_task(task, PortableValue::Bool(false)),
            }
        }
        Ok(())
    }

    /// Asks the world for the places that scripts want, and ends the tasks of those that are there.
    pub(super) fn run_cells(&mut self, #[cfg_attr(target_arch = "wasm32", expect(unused_variables))] world: &mut World) {
        let vm = &mut self.vm;
        self.state.loading.waiting.retain_mut(|waiting| {
            if vm.task_is_done(waiting.task) {
                return false;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let answer = {
                let id = *waiting.asked.get_or_insert_with(|| authored::load_around(world, waiting.place));
                authored::ready(world, id)
            };
            // A page has all of its scene from the start.
            #[cfg(target_arch = "wasm32")]
            let answer = Some(true);
            if let Some(there) = answer {
                vm.end_task(waiting.task, PortableValue::Bool(there));
            }
            answer.is_none()
        });
    }

    /// Ends what the scripts of a scene still wanted of it.
    pub(super) fn give_up_cells(&mut self) -> Result<(), Trap> {
        self.hold_cells()?;
        for waiting in std::mem::take(&mut self.state.loading.waiting) {
            self.vm.end_task(waiting.task, PortableValue::Bool(false));
        }
        Ok(())
    }
}
