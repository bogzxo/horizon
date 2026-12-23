//! Physics as a part of the scene: components ask for a step, and the world takes it at the end of the tick.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use horizon_scene::{Context, EntityId, World};

use crate::solver::Source;
use crate::{Physics3D, pose};

/// Something in the scene that can't work as it is set up.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem3D {
    pub entity: EntityId,
    /// Says what is wrong and what to do about it, and has the entity's name in it.
    pub message: String,
}

impl Physics3D {
    /// One step for the whole world, with the world's own [`gravity`](Self::gravity): the components in, the
    /// step, and the poses and velocities back out.
    ///
    /// `World::fixed_update` does this by itself after every component has had its turn.
    pub fn tick(world: &mut World, dt: f32) {
        let Some(physics) = world.resources.get_mut::<Self>() else { return };
        if let Some(prepare) = physics.prepare {
            prepare(world);
        }
        let Some(physics) = world.resources.get_mut::<Self>() else { return };
        // Only its box is taken out. `World::with_resource` would make a new one each time.
        let Some(mut state) = physics.state.take() else { return };
        let shapes = std::mem::take(&mut physics.shapes);
        let gravity = physics.gravity;
        let out = catch_unwind(AssertUnwindSafe(|| {
            state.sync(world, &shapes);
            if dt > 0.0 {
                state.step(dt, gravity);
            } else {
                state.settle();
            }
            state.write_back(world);
        }));
        if let Some(physics) = world.resources.get_mut::<Self>() {
            physics.state = Some(state);
            physics.shapes = shapes;
        }
        if let Err(panic) = out {
            resume_unwind(panic);
        }
    }

    /// Runs before each [`tick`](Self::tick) reads the components. The engine keeps the colliders of its
    /// blocks and meshes up to date with it.
    pub fn prepare_with(&mut self, prepare: fn(&mut World)) {
        self.prepare = Some(prepare);
    }

    /// Asks for one step at the end of this tick. Every physical component does, and the first one counts.
    pub fn request(ctx: &mut Context<'_>, dt: f32) {
        let physics = ctx.resources.get_or_default::<Self>();
        if physics.due.replace(dt).is_none() {
            // A function that captures nothing needs no memory of its own.
            ctx.commands.after_fixed::<Self>(false, |world| {
                let due = world.resources.get_mut::<Self>().and_then(|physics| physics.due.take());
                if let Some(dt) = due {
                    Self::tick(world, dt);
                }
            });
        }
    }

    /// Takes a collider away at once when its component is switched off or removed, because it may have been
    /// the last one that asks for steps.
    pub(crate) fn drop_collider(resources: &mut horizon_scene::Resources, owner: EntityId, source: &Source) {
        if let Some(physics) = resources.get_mut::<Self>() {
            physics.state_mut().drop_collider(owner, source);
        }
    }

    /// Adds to [`problems`](Self::problems).
    pub fn report(&mut self, entity: EntityId, message: String) {
        self.state_mut().problems.push(Problem3D { entity, message });
    }

    /// What was found wrong since [`take_problems`](Self::take_problems) was last called. Each is said once.
    pub fn problems(&self) -> &[Problem3D] {
        &self.state().problems
    }
    pub fn take_problems(&mut self) -> Vec<Problem3D> {
        std::mem::take(&mut self.state_mut().problems)
    }
}

/// For the `initialize` of a 3D component: gives its entity a 3D pose if it has none.
pub fn place(ctx: &mut Context<'_>) {
    if ctx.transform3d.is_none() {
        let id = ctx.entity;
        ctx.commands.defer(move |world| pose::ensure(world, id));
    }
}
