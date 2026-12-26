//! `go_to` and `stop` of a `Walker3D`, and `path` of a `WalkArea3D`.
//!
//! What scripts ask for waits in a list of the prelude, the last one first. The host takes it before tasks are delivered,
//! because theirs would end then, and carries it out behind the scripts, in the order they said it. The walker keeps how far
//! it is, so what stands here is only who waits for it.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::Walker3D;
use crate::gameplay::view3d::read_vec3;

/// What the host knows of the walks. It belongs to the state of a game, so going back leads into the middle of one.
#[derive(Clone, Default)]
pub(super) struct Walks {
    asked: Vec<Asked>,
    waiting: Vec<Waiting>,
}

#[derive(Clone)]
struct Asked {
    entity: EntityId,
    does: Does,
}

#[derive(Clone)]
enum Does {
    Go { place: Vec3, within: f32, task: TaskId },
    Stop,
}

/// A walk whose task goes on.
#[derive(Clone)]
struct Waiting {
    entity: EntityId,
    /// What [`Walker3D::go_to`] gave.
    order: u32,
    task: TaskId,
}

/// The path that `__walk_path` found, to be given to whoever waits for it.
fn path_of(heap: &Heap, found: Option<&Value>) -> PortableValue {
    let Some(Value::List(list)) = found else { return PortableValue::Null };
    let place = |value: &Value| read_vec3(heap, value).map(|place| PortableValue::Vec3(place.to_array()));
    let places = heap.list(*list).map(|places| places.iter().filter_map(place).collect());
    places.map_or(PortableValue::Null, PortableValue::List)
}

impl GameplayHost {
    /// The entity whose number the host wrote into the view of a component.
    fn entity_of(&self, key: Option<&Value>) -> Option<EntityId> {
        let Some(Value::Int(key)) = key else { return None };
        let slot = usize::try_from(*key as u64 & u64::from(u32::MAX)).ok()?;
        let (id, _) = self.state.views.0.get(slot)?.as_ref()?;
        (entity_key(*id) == *key as u64).then_some(*id)
    }

    /// Takes what scripts asked for since the last time, with the tasks, which would end when tasks are delivered.
    pub(super) fn hold_walks(&mut self) -> Result<(), Trap> {
        let Some(wanted) = self.globals.asked.walks else { return Ok(()) };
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
            let task = match fields.get("task") {
                Some(Value::Task(task)) => Some(heap.task(*task)?.id),
                _ => None,
            };
            let does = match (fields.get("does"), task) {
                (Some(Value::Text(does)), Some(task)) if does.as_str() == "go" => {
                    let place = fields.get("place").and_then(|place| read_vec3(heap, place)).filter(|place| place.is_finite());
                    let within = fields.get("within").and_then(read_f32).unwrap_or(0.0);
                    place.map(|place| Does::Go { place, within, task })
                }
                (Some(Value::Text(does)), Some(task)) if does.as_str() == "path" => {
                    let path = path_of(heap, fields.get("path"));
                    if self.vm.hold_task(task) {
                        self.vm.end_task(task, path);
                    }
                    continue;
                }
                _ => Some(Does::Stop),
            };
            let entity = self.entity_of(fields.get("entity"));
            // One that was cancelled in the tick in which it was asked for never begins.
            if task.is_some_and(|task| !self.vm.hold_task(task)) {
                continue;
            }
            match (entity, does) {
                (Some(entity), Some(does)) => self.state.walks.asked.push(Asked { entity, does }),
                _ => task.into_iter().for_each(|task| self.vm.end_task(task, PortableValue::Bool(false))),
            }
        }
        Ok(())
    }

    /// Does what the scripts asked of the walkers.
    pub(super) fn carry_out_walks(&mut self, world: &mut World) -> Result<(), Trap> {
        self.hold_walks()?;
        for Asked { entity, does } in std::mem::take(&mut self.state.walks.asked) {
            let walker = world.get_mut::<Walker3D>(entity);
            match (does, walker) {
                (Does::Stop, walker) => walker.into_iter().for_each(Walker3D::stop),
                (Does::Go { place, within, task }, Some(walker)) if !self.vm.task_is_done(task) => {
                    let order = walker.go_to(place, within);
                    self.state.walks.waiting.push(Waiting { entity, order, task });
                }
                (Does::Go { task, .. }, _) => self.vm.end_task(task, PortableValue::Bool(false)),
            }
        }
        Ok(())
    }

    /// Ends the tasks of walks that are over. A walker whose task a script cancelled stops.
    pub(super) fn run_walks(&mut self, world: &mut World) {
        if self.state.walks.waiting.is_empty() {
            return;
        }
        let vm = &mut self.vm;
        self.state.walks.waiting.retain(|Waiting { entity, order, task }| {
            let answer = world.get::<Walker3D>(*entity).map_or(Some(false), |walker| walker.answer(*order));
            if vm.task_is_done(*task) {
                if answer.is_none()
                    && let Some(walker) = world.get_mut::<Walker3D>(*entity)
                {
                    walker.stop();
                }
                return false;
            }
            if let Some(there) = answer {
                vm.end_task(*task, PortableValue::Bool(there));
            }
            answer.is_none()
        });
    }

    /// Ends what the scripts of a scene wanted of its walkers, because the next one has others.
    pub(super) fn give_up_walks(&mut self) -> Result<(), Trap> {
        self.hold_walks()?;
        let Walks { asked, waiting } = std::mem::take(&mut self.state.walks);
        let asked = asked.into_iter().filter_map(|asked| match asked.does {
            Does::Go { task, .. } => Some(task),
            Does::Stop => None,
        });
        for task in asked.chain(waiting.into_iter().map(|waiting| waiting.task)) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        Ok(())
    }
}
