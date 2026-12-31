//! Physics as a part of the scene: components ask for steps, and the world takes one at the end of every tick.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use horizon_nature::{Happening, Happenings, SurfaceType, WeatherNow, What, turns};
use horizon_scene::{Context, EntityId, World};

use crate::solver::{Source, State};
use crate::{Kinds3D, Physics3D, pose};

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
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        let mut parts = crate::tick_profile::Parts::begin();
        let Some(physics) = world.resources.get_mut::<Self>() else { return };
        if let Some(prepare) = physics.prepare {
            prepare(world);
        }
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        parts.was("shapes");
        let Some(physics) = world.resources.get_mut::<Self>() else { return };
        // Only its box is taken out. `World::with_resource` would make a new one each time.
        let Some(mut state) = physics.state.take() else { return };
        let shapes = std::mem::take(&mut physics.shapes);
        let (gravity, kinds) = (physics.gravity, physics.kinds);
        let out = catch_unwind(AssertUnwindSafe(|| {
            state.sync(world, &shapes, kinds);
            #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
            parts.was("sync");
            if dt > 0.0 {
                // Without a painted ground and without weather every floor has the grip its collider has.
                if kinds.is_some() || world.resources.contains::<WeatherNow>() {
                    state.feel_weather(world, kinds, gravity, dt);
                }
                #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
                parts.was("weather");
                state.feel_water(world, gravity, dt);
                #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
                parts.was("water");
                state.step(dt, gravity);
                #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
                parts.was("step");
            } else {
                state.settle();
            }
            state.write_back(world);
            #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
            parts.was("write");
            state.tell_blows(world, kinds);
            state.tell_splashes(world);
            state.tell_breaks(world, kinds);
            state.feel_changes();
            state.ground.end_tick();
            state.laid.end_tick();
            #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
            parts.was("tell");
        }));
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        parts.report();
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
    ///
    /// `kinds` says what things are made of, from which their grip follows.
    pub fn prepare_with(&mut self, prepare: fn(&mut World), kinds: Kinds3D) {
        (self.prepare, self.kinds) = (Some(prepare), Some(kinds));
    }

    /// Asks for one step at the end of this tick and of every one after it. Every physical component does so once and has
    /// no turn after that, however many of them there are.
    pub fn request(ctx: &mut Context<'_>) {
        Self::keep_going(ctx);
        ctx.rest();
    }

    /// The same for a component that has more to do in each tick.
    pub fn keep_going(ctx: &mut Context<'_>) {
        ctx.commands.every_fixed::<Self>(turns::PHYSICS, |world, dt| {
            world.resources.get_or_default::<Self>();
            Self::tick(world, dt);
        });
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

impl State {
    /// Puts the blows of the last step among what has happened, for each of the two that hit each other. Only if somebody
    /// wants to know.
    fn tell_blows(&mut self, world: &mut World, kinds: Option<Kinds3D>) {
        if self.blows.is_empty() {
            return;
        }
        let mut blows = std::mem::take(&mut self.blows);
        if world.resources.contains::<Happenings>() {
            for blow in &blows {
                for (on, by) in [(blow.between[0], blow.between[1]), (blow.between[1], blow.between[0])] {
                    let made_of = kinds.map(|kinds| kinds(world, on, Some(blow.place))).unwrap_or_default();
                    let size = 0.1 * blow.strength.cbrt();
                    let one = Happening { what: What::Blow, place: blow.place, size, strength: blow.strength, made_of, on: Some(on), by: Some(by) };
                    world.resources.get_or_default::<Happenings>().tell(one);
                }
            }
        }
        blows.clear();
        self.blows = blows;
    }

    /// The same for what has broken and for explosions.
    fn tell_breaks(&self, world: &mut World, kinds: Option<Kinds3D>) {
        if self.breaks.is_empty() && self.explosions.is_empty() || !world.resources.contains::<Happenings>() {
            return;
        }
        for one in &self.explosions {
            let (what, made_of) = (What::Explosion, SurfaceType::Auto);
            let told = Happening { what, place: one.at, size: one.radius, strength: one.impulse, made_of, on: None, by: None };
            world.resources.get_or_default::<Happenings>().tell(told);
        }
        for one in &self.breaks {
            let made_of = kinds.map(|kinds| kinds(world, one.entity, Some(one.point))).unwrap_or_default();
            let on = Some(one.entity);
            let told = Happening { what: What::Break, place: one.point, size: one.size, strength: one.impulse, made_of, on, by: one.by };
            world.resources.get_or_default::<Happenings>().tell(told);
        }
    }
}

/// For the `initialize` of a 3D component: gives its entity a 3D pose if it has none.
pub fn place(ctx: &mut Context<'_>) {
    if ctx.transform3d.is_none() {
        let id = ctx.entity;
        ctx.commands.defer(move |world| pose::ensure(world, id));
    }
}
