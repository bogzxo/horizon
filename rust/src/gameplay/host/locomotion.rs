//! `locomotion` of an entity: what scripts order somebody who walks by themselves, and the tasks that end with it.
//!
//! The orders for all of them wait in one list of the prelude, each with its task, so that they are carried out in the order
//! the scripts gave them.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::{Goal3D, LocomotionEnds3D};
use crate::gameplay::{plane2d::seconds, view3d::read_vec3};

/// An order whose task goes on.
#[derive(Clone)]
pub(super) struct Ordered {
    entity: EntityId,
    /// What [`Locomotion3D`] gave.
    number: u32,
    task: TaskId,
}

struct Request {
    entity: Option<EntityId>,
    does: String,
    place: Option<Goal3D>,
    clip: Option<String>,
    /// What it looks at, or the place that an impulse hits.
    facing: Option<Goal3D>,
    /// `within`, `strength`, `time` or `fade`.
    amount: Option<f32>,
    task: TaskId,
}

impl GameplayHost {
    /// What scripts have ordered since the last time, the first one first.
    fn orders_asked(&self) -> Result<Vec<Request>, Trap> {
        let Some(list) = self.globals.asked.locomotion else { return Ok(Vec::new()) };
        let mut asked = Vec::new();
        let mut next = self.vm.global(list)?.clone();
        let heap = self.vm.heap();
        while let Value::Object(request) = next {
            let fields = heap.object(request)?;
            next = fields.get("before").cloned().unwrap_or(Value::Null);
            let text = |name: &str| match fields.get(name) {
                Some(Value::Text(text)) => Some(text.as_str().to_owned()),
                _ => None,
            };
            let place = |name: &str| match fields.get(name)? {
                Value::Object(view) => match heap.object(*view).ok()?.get("id") {
                    Some(Value::Int(key)) => self.state.views.entity(*key as u64).map(Goal3D::Entity),
                    _ => None,
                },
                value => read_vec3(heap, value).filter(|place| place.is_finite()).map(Goal3D::Place),
            };
            let (Some(Value::Task(task)), Some(does)) = (fields.get("task"), text("does")) else { continue };
            let entity = match fields.get("entity") {
                Some(Value::Int(key)) => self.state.views.entity(*key as u64),
                _ => None,
            };
            let amount = fields.get("amount");
            // A plain number counts as seconds too, as everywhere.
            let amount = if matches!(does.as_str(), "turn_to" | "play") { amount.and_then(seconds) } else { amount.and_then(read_f32) };
            let task = heap.task(*task)?.id;
            asked.push(Request { entity, does, place: place("what"), clip: text("what"), facing: place("facing"), amount, task });
        }
        asked.reverse();
        Ok(asked)
    }

    /// Takes the tasks of new orders, which would end when tasks are delivered.
    pub(super) fn hold_orders(&mut self) -> Result<(), Trap> {
        for request in self.orders_asked()? {
            self.vm.hold_task(request.task);
        }
        Ok(())
    }

    /// Gives the orders to those they are for.
    pub(super) fn carry_out_orders(&mut self, world: &mut World) -> Result<(), Trap> {
        let asked = self.orders_asked()?;
        if asked.is_empty() {
            return Ok(());
        }
        self.forget_orders()?;
        for request in asked {
            // One that was stopped in the tick in which it was given never begins.
            if self.vm.task_is_done(request.task) {
                continue;
            }
            self.vm.hold_task(request.task);
            let walks = request.entity.and_then(|id| Some((id, world.get_mut::<Locomotion3D>(id)?)));
            let begun = walks.and_then(|(id, walks)| Some((id, give(walks, &request)?)));
            match begun {
                Some((entity, Some(number))) => self.state.orders.push(Ordered { entity, number, task: request.task }),
                // Done at once.
                Some((_, None)) => self.vm.end_task(request.task, PortableValue::Bool(true)),
                None => self.vm.end_task(request.task, PortableValue::Bool(false)),
            }
        }
        Ok(())
    }

    fn forget_orders(&mut self) -> Result<(), Trap> {
        self.globals.asked.locomotion.map_or(Ok(()), |list| self.vm.set_global(list, Value::Null))
    }

    /// Ends all orders of a scene, because another one begins. Who waits is told that they weren't carried out.
    pub(super) fn give_up_orders(&mut self) -> Result<(), Trap> {
        let asked = self.orders_asked()?.into_iter().map(|request| request.task);
        let waiting = std::mem::take(&mut self.state.orders).into_iter().map(|ordered| ordered.task);
        for task in asked.chain(waiting) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        self.forget_orders()
    }

    /// Ends the tasks of orders that are over. Somebody whose task a script stopped stops.
    pub(super) fn run_orders(&mut self, world: &mut World) {
        for ordered in std::mem::take(&mut self.state.orders) {
            let Ordered { entity, number, task } = ordered;
            let ends = world.resources.get::<LocomotionEnds3D>();
            let ended = ends.and_then(|ends| ends.0.iter().find(|(who, which, _)| (*who, *which) == (entity, number)));
            let well = ended.map(|(.., well)| *well);
            if self.vm.task_is_done(task) {
                if let Some(walks) = world.get_mut::<Locomotion3D>(entity) {
                    walks.give_up(number);
                }
            } else if let Some(well) = well {
                self.vm.end_task(task, PortableValue::Bool(well));
            } else if world.get::<Locomotion3D>(entity).is_some_and(|walks| walks.carries_out(number)) {
                self.state.orders.push(ordered);
            } else {
                // Its entity is gone, or was switched off.
                self.vm.end_task(task, PortableValue::Bool(false));
            }
        }
    }
}

/// Gives the number of the order, or `None` inside for something that is done at once. `None` for an order that lacks its place.
fn give(walks: &mut Locomotion3D, request: &Request) -> Option<Option<u32>> {
    let Request { place, facing, amount, .. } = *request;
    let vector = |goal| match goal {
        Some(Goal3D::Place(place)) => Some(place),
        _ => None,
    };
    Some(match request.does.as_str() {
        "walk_to" => Some(walks.walk_to(place?, facing, amount)),
        "run_to" => Some(walks.run_to(place?, facing, amount)),
        "turn_to" => Some(walks.turn_to(place?, amount)),
        "play" => Some(walks.play(request.clip.as_deref()?, amount)),
        "stumble" => Some(walks.stumble(place?, amount.unwrap_or(0.5))),
        "trip" => Some(walks.trip(place)),
        "fall" => Some(walks.fall()),
        "get_up" => Some(walks.get_up()),
        "stop" => {
            walks.stop();
            None
        }
        "face" => {
            walks.face(place);
            None
        }
        "look_at" => {
            walks.look_at(place);
            None
        }
        "apply_impulse" => {
            walks.apply_impulse(vector(place)?, vector(facing));
            None
        }
        _ => return None,
    })
}
