//! Things that break. A script hears of it in `on_break`, and `physics3d.explode` leaves an explosion for the next physics step.

use hidl_runtime::{Trap, Value};
use horizon_scene::World;

use super::{GameplayHost, Halt, Kind, Todo, read_f32, view3d};
use crate::physics3d::Physics3D;

impl GameplayHost {
    /// Hands the explosions that scripts asked for to physics, in the order in which they did.
    pub(super) fn carry_out_explosions(&mut self, world: &mut World) -> Result<(), Trap> {
        let Some(wanted) = self.globals.explosions else { return Ok(()) };
        let heap = self.vm.heap_mut();
        let mut next = heap.object(wanted)?.get("last").cloned().unwrap_or(Value::Null);
        if matches!(next, Value::Null) {
            return Ok(());
        }
        heap.set_field(wanted, "last", Value::Null)?;
        let mut asked = Vec::new();
        while let Value::Object(one) = next {
            let fields = heap.object(one)?;
            let number = |name: &str| fields.get(name).and_then(read_f32).filter(|number| number.is_finite());
            let at = fields.get("at").and_then(|at| view3d::read_vec3(heap, at));
            if let (Some(at), Some(radius), Some(impulse)) = (at, number("radius"), number("impulse")) {
                asked.push((at, radius, impulse));
            }
            next = fields.get("before").cloned().unwrap_or(Value::Null);
        }
        let physics = world.resources.get_or_default::<Physics3D>();
        asked.into_iter().rev().for_each(|(at, radius, impulse)| physics.explode(at, radius, impulse));
        Ok(())
    }

    /// The last scripts of a scene may have asked for one. The next scene has nothing to do with it.
    pub(super) fn give_up_explosions(&mut self) -> Result<(), Trap> {
        match self.globals.explosions {
            Some(wanted) => self.vm.heap_mut().set_field(wanted, "last", Value::Null),
            None => Ok(()),
        }
    }

    /// Tells the behaviours of whatever broke in the last physics step, in their `on_break`. It goes on with the one at `at`, and
    /// there with the instance `from`.
    pub(super) fn tell_breaks(&mut self, world: &World, at: usize, mut from: usize) -> Result<(), Halt> {
        for at in at..self.space.breaks.len() {
            let broke = self.space.breaks[at];
            for index in std::mem::take(&mut from)..self.state.instances.len() {
                let instance = &self.state.instances[index];
                if instance.entity != broke.entity || instance.kind != Kind::Behaviour || !self.is_on(world, broke.entity) {
                    continue;
                }
                let fields = |_: &Self| [
                    ("point", view3d::vec3(broke.point)),
                    ("impulse", Value::F32(broke.impulse)),
                    ("chunks", Value::Int(i64::from(broke.chunks))),
                ];
                let told = self.tell_touch(index, ("on_break", "Impact3D"), broke.by, fields);
                self.or_later(told, || Todo::Breaks(at, index + 1))?;
            }
        }
        Ok(())
    }
}
