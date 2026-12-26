//! `move_to`, `follow` and `stop` of a `NavMeshAgent3D`, and `path` of a `NavMesh3D`.
//!
//! What scripts ask for waits in a list of the prelude, the last one first. The host takes it before tasks are delivered,
//! because theirs would end then, and carries it out behind the scripts, in the order they said it. The agent keeps how far
//! it is, so what stands here is only who waits for it.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::NavMeshAgent3D;
use crate::gameplay::view3d::read_vec3;
use crate::nature::Path3D;

/// What the host knows of where agents go. It belongs to the state of a game, so going back leads into the middle of one.
#[derive(Clone, Default)]
pub(super) struct Navigation {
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
    Move { place: Vec3, within: f32, task: TaskId },
    Follow { path: EntityId, repeat: bool, task: TaskId },
    Stop,
}

/// A `move_to` or `follow` whose task goes on.
#[derive(Clone)]
struct Waiting {
    entity: EntityId,
    /// What [`NavMeshAgent3D::move_to`] or [`NavMeshAgent3D::follow`] gave.
    order: u32,
    task: TaskId,
}

/// The path that `__nav_mesh_path` found, to be given to whoever waits for it.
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
    pub(super) fn hold_navigation(&mut self) -> Result<(), Trap> {
        let Some(wanted) = self.globals.asked.navigation else { return Ok(()) };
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
                (Some(Value::Text(does)), Some(task)) if does.as_str() == "move" => {
                    let place = fields.get("place").and_then(|place| read_vec3(heap, place)).filter(|place| place.is_finite());
                    let within = fields.get("within").and_then(read_f32).unwrap_or(0.0);
                    place.map(|place| Does::Move { place, within, task })
                }
                (Some(Value::Text(does)), Some(task)) if does.as_str() == "follow" => {
                    let repeat = matches!(fields.get("repeat"), Some(Value::Bool(true)));
                    self.entity_of(fields.get("path")).map(|path| Does::Follow { path, repeat, task })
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
                (Some(entity), Some(does)) => self.state.navigation.asked.push(Asked { entity, does }),
                _ => task.into_iter().for_each(|task| self.vm.end_task(task, PortableValue::Bool(false))),
            }
        }
        Ok(())
    }

    /// Does what the scripts asked of the agents.
    pub(super) fn carry_out_navigation(&mut self, world: &mut World) -> Result<(), Trap> {
        self.hold_navigation()?;
        for Asked { entity, does } in std::mem::take(&mut self.state.navigation.asked) {
            let (order, task) = match does {
                Does::Stop => {
                    world.get_mut::<NavMeshAgent3D>(entity).into_iter().for_each(NavMeshAgent3D::stop);
                    continue;
                }
                Does::Move { task, .. } | Does::Follow { task, .. } if self.vm.task_is_done(task) => (None, task),
                Does::Move { place, within, task } => (world.get_mut::<NavMeshAgent3D>(entity).map(|agent| agent.move_to(place, within)), task),
                Does::Follow { path, repeat, task } => {
                    let line = Path3D::line(world, path);
                    let agent = world.get_mut::<NavMeshAgent3D>(entity);
                    (agent.zip(line).map(|(agent, line)| agent.follow(line.places().to_vec(), line.is_closed(), repeat)), task)
                }
            };
            match order {
                Some(order) => self.state.navigation.waiting.push(Waiting { entity, order, task }),
                None => self.vm.end_task(task, PortableValue::Bool(false)),
            }
        }
        Ok(())
    }

    /// Ends the tasks of agents that are there or can't get there. An agent whose task a script cancelled stops.
    pub(super) fn run_navigation(&mut self, world: &mut World) {
        if self.state.navigation.waiting.is_empty() {
            return;
        }
        let vm = &mut self.vm;
        self.state.navigation.waiting.retain(|Waiting { entity, order, task }| {
            let answer = world.get::<NavMeshAgent3D>(*entity).map_or(Some(false), |agent| agent.answer(*order));
            if vm.task_is_done(*task) {
                if answer.is_none()
                    && let Some(agent) = world.get_mut::<NavMeshAgent3D>(*entity)
                {
                    agent.stop();
                }
                return false;
            }
            if let Some(there) = answer {
                vm.end_task(*task, PortableValue::Bool(there));
            }
            answer.is_none()
        });
    }

    /// Ends what the scripts of a scene wanted of its agents, because the next one has others.
    pub(super) fn give_up_navigation(&mut self) -> Result<(), Trap> {
        self.hold_navigation()?;
        let Navigation { asked, waiting } = std::mem::take(&mut self.state.navigation);
        let asked = asked.into_iter().filter_map(|asked| match asked.does {
            Does::Move { task, .. } | Does::Follow { task, .. } => Some(task),
            Does::Stop => None,
        });
        for task in asked.chain(waiting.into_iter().map(|waiting| waiting.task)) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        Ok(())
    }
}
