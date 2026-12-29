//! What scripts of a 2D project ask of its components besides setting their fields, as [`physics3d`](super::physics3d)
//! is for those of 3D.
use std::{cell::RefCell, rc::Rc};

use glam::Vec2;
use hidl_runtime::{
    Fields, Handle, Heap, Object, Trap, Value, Vm,
    bindings::{Allocate, Error},
    vm::closed::close,
};
use horizon_camera::{Camera2D, Camera2DControllerComponent};
use horizon_core::Rect;
use horizon_physics2d::{PhysicsWorld2D, RigidBody2D};

use super::{
    convert::as_f64,
    host::{GameplayError, ScriptSource, entity_key, mentions, read_vec2},
};
use crate::{
    assets2d::layers,
    components2d::{Animator2D, ParticleEmitter},
    scene::{EntityId, World},
};

/// A 2D component whose view can do more than keep its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind2D {
    Audio,
    Animator,
    Camera,
    Rigid,
    Particles,
}

impl Kind2D {
    pub fn of(type_name: &str) -> Option<Self> {
        Some(match type_name {
            crate::assets2d::AUDIO_SOURCE => Self::Audio,
            crate::assets2d::ANIMATOR_2D => Self::Animator,
            crate::assets2d::CAMERA_CONTROLLER => Self::Camera,
            crate::assets2d::PHYSICS_BODY => Self::Rigid,
            crate::assets2d::PARTICLE_EMITTER => Self::Particles,
            _ => return None,
        })
    }

    /// The function of the prelude that makes its view.
    pub fn maker(self) -> &'static str {
        match self {
            Self::Audio => "make_audio_view",
            Self::Animator => "make_animator_view",
            Self::Camera => "make_camera_view",
            Self::Rigid => "make_rigid_view",
            Self::Particles => "make_particles_view",
        }
    }
}

/// Shows a script how far the animation of a sprite is. `shown` is the time it saw last.
pub(super) fn show_animation(
    heap: &mut Heap,
    view: Handle<Object>,
    shown: &mut Option<f32>,
    animator: &Animator2D,
) -> Result<(), Trap> {
    let now = animator.time();
    if shown.replace(now) != Some(now) {
        heap.set_field(view, "time", Value::F32(now))?;
    }
    Ok(())
}

/// Starts the clip a script asked for with `play`, and moves to the time it set. Gives the clip. It comes before the
/// fields of the component are written, so that one written after `play` wins, as in the script.
pub(super) fn animate(
    heap: &mut Heap,
    view: Handle<Object>,
    shown: &mut Option<f32>,
    world: &mut World,
    entity: EntityId,
) -> Result<Option<String>, Trap> {
    let fields = heap.object(view)?;
    let asked = match fields.get("_asked") {
        Some(Value::Text(clip)) => Some(clip.as_str().to_owned()),
        _ => None,
    };
    let time = fields.get("time").and_then(as_f64).map(|time| time as f32).filter(|time| time.is_finite());
    let moved = time.is_some() && time != *shown;
    if asked.is_none() && !moved {
        return Ok(None);
    }
    if let Some(animator) = world.get_mut::<Animator2D>(entity) {
        if let Some(clip) = &asked {
            animator.play(clip);
        }
        if let Some(time) = time.filter(|_| moved) {
            animator.set_time(time);
        }
    }
    *shown = time;
    if asked.is_some() {
        heap.set_field(view, "_asked", Value::Null)?;
    }
    Ok(asked)
}

/// The entries of a list that a view keeps in `field` with the last one first, in the order they were asked for, by the
/// fields that `read` wants of each. The list is gone afterwards.
fn taken<T>(
    heap: &mut Heap,
    view: Handle<Object>,
    field: &str,
    read: impl Fn(&Heap, &Fields) -> Option<T>,
) -> Result<Vec<T>, Trap> {
    let mut last = match heap.object(view)?.get(field) {
        Some(&Value::Object(last)) => last,
        _ => return Ok(Vec::new()),
    };
    heap.set_field(view, field, Value::Null)?;
    let mut all = Vec::new();
    loop {
        let entry = heap.object(last)?;
        all.extend(read(heap, entry));
        let Some(&Value::Object(before)) = entry.get("before") else { break };
        last = before;
    }
    all.reverse();
    Ok(all)
}

/// Does what a script asked of a camera, a body or an emitter since the last time.
pub(super) fn carry_out(
    kind: Kind2D,
    heap: &mut Heap,
    view: Handle<Object>,
    world: &mut World,
    entity: EntityId,
) -> Result<(), Trap> {
    let number = |entry: &Fields, name: &str| {
        entry.get(name).and_then(as_f64).map(|number| number as f32).filter(|number| number.is_finite())
    };
    match kind {
        Kind2D::Audio | Kind2D::Animator => {}
        Kind2D::Camera => {
            let shakes = taken(heap, view, "_shake", |_, entry| {
                Some((number(entry, "strength")?, entry.get("time").and_then(seconds)?))
            })?;
            if let Some(camera) = world.get_mut::<Camera2DControllerComponent>(entity).filter(|_| !shakes.is_empty()) {
                shakes.into_iter().for_each(|(strength, time)| camera.trigger_shake(strength, time));
            }
        }
        Kind2D::Rigid => {
            let pushes = taken(heap, view, "_pushes", |heap, entry| {
                read_vec2(heap, entry.get("impulse")?).filter(|impulse| impulse.is_finite())
            })?;
            if pushes.is_empty() {
                return Ok(());
            }
            let Some(rigid) = world.get::<RigidBody2D>(entity) else { return Ok(()) };
            let Some(body) = rigid.body else {
                if let Some(rigid) = world.get_mut::<RigidBody2D>(entity) {
                    pushes.into_iter().for_each(|impulse| rigid.push_when_made(impulse));
                }
                return Ok(());
            };
            if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>()
                && let Some(body) = physics.world.body_mut(body)
            {
                pushes.into_iter().for_each(|impulse| body.apply_impulse(impulse));
            }
        }
        Kind2D::Particles => {
            let bursts = taken(heap, view, "_bursts", |_, entry| {
                Some(number(entry, "count")?.clamp(0.0, MOST_PARTICLES) as usize)
            })?;
            if let Some(emitter) = world.get_mut::<ParticleEmitter>(entity).filter(|_| !bursts.is_empty()) {
                let speed = emitter.emitter.speed;
                bursts.into_iter().for_each(|count| emitter.burst(count, speed));
            }
        }
    }
    Ok(())
}

/// Of one burst. The emitter has a limit of its own, but works through all that it is asked for.
pub(super) const MOST_PARTICLES: f32 = 100_000.0;

/// A length of time as it comes from a script.
pub(super) fn seconds(time: &Value) -> Option<f32> {
    let seconds = match time {
        Value::Seconds(time) => *time as f32,
        Value::Milliseconds(time) => (*time / 1000.0) as f32,
        Value::Frames(frames) => *frames as f32 / 60.0,
        time => as_f64(time)? as f32,
    };
    seconds.is_finite().then_some(seconds)
}

// ---- questions ------------------------------------------------------------------------------

/// The names scripts call the questions by. The compiler makes a direct call of each.
pub(super) const QUERIES: [&str; 4] = [
    "physics2d.raycast",
    "physics2d.overlap",
    // Only the prelude calls these, for `place` and `project` of a camera.
    "__view_place",
    "__view_project",
];

/// Whether any script can ask one, so that a game without them has nothing to do with this.
pub(super) fn asks(sources: &[ScriptSource]) -> bool {
    sources.iter().any(|source| {
        let text = &source.text;
        text.contains(".screen_to_world(") || text.contains(".world_to_screen(") || mentions(text, "physics2d", '.')
    })
}

pub(super) type Hands = Rc<RefCell<Shared>>;

thread_local! {
    /// Those of the host whose scripts are running, as in `physics3d`.
    static LENT: RefCell<Option<Hands>> = const { RefCell::new(None) };
}

/// Lets the questions reach `hands` while `scripts` run.
pub(super) fn lend<R>(hands: &Hands, scripts: impl FnOnce() -> R) -> R {
    let before = LENT.replace(Some(hands.clone()));
    let out = scripts();
    LENT.set(before);
    out
}

fn ask(question: impl FnOnce(&mut Shared) -> Result<Value, Error>) -> Result<Value, Error> {
    let hands = LENT.with_borrow(Clone::clone);
    let hands = hands.ok_or_else(|| Error::Failed("physics queries are only available during a tick".into()))?;
    question(&mut hands.borrow_mut())
}

/// What the questions share with the host.
#[derive(Default)]
pub(super) struct Shared {
    /// The world's while scripts run, an empty one otherwise.
    physics: PhysicsWorld2D,
    /// The views by the slot of their entity.
    entities: Vec<Option<(EntityId, Handle<Object>)>>,
    /// The entity whose script is running. Its own body is not in its way.
    pub asker: Option<EntityId>,
    layers: Rc<[String]>,
    /// The entities with a `Camera2D` that scripts see, and what those show while scripts run.
    cameras: Vec<EntityId>,
    looks: Vec<(EntityId, Camera2D)>,
}

impl Shared {
    pub fn set_layers(&mut self, layers: Rc<[String]>) {
        self.layers = layers;
    }

    pub fn set_cameras(&mut self, cameras: impl Iterator<Item = EntityId>) {
        self.cameras.clear();
        self.cameras.extend(cameras);
    }

    pub fn set_entities(&mut self, views: impl Iterator<Item = (EntityId, Handle<Object>)>) {
        self.entities.clear();
        for (id, view) in views {
            if self.entities.len() <= id.index() {
                self.entities.resize(id.index() + 1, None);
            }
            self.entities[id.index()] = Some((id, view));
        }
    }

    /// Takes what the questions are about out of the world.
    pub fn take(&mut self, world: &mut World) {
        self.looks.clear();
        let camera = |&id: &EntityId| Some((id, world.get::<Camera2DControllerComponent>(id)?.camera));
        self.looks.extend(self.cameras.iter().filter_map(camera));
        self.swap(world);
    }

    /// Gives it back.
    pub fn give(&mut self, world: &mut World) {
        self.swap(world);
    }

    fn swap(&mut self, world: &mut World) {
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() {
            std::mem::swap(physics, &mut self.physics);
        }
    }

    fn view(&self, entity: EntityId) -> Value {
        match self.entities.get(entity.index()) {
            Some(Some((id, view))) if *id == entity => Value::Object(*view),
            _ => Value::Null,
        }
    }

    /// The camera that the view of an entity names by its number.
    fn camera(&self, key: Option<&Value>) -> Option<&Camera2D> {
        let Some(Value::Int(key)) = key else { return None };
        self.looks.iter().find(|(id, _)| entity_key(*id) == *key as u64).map(|(_, camera)| camera)
    }

    fn mask(&self, heap: &Heap, layer: Option<&Value>) -> Result<u32, Error> {
        match layer {
            None | Some(Value::Null) => Ok(u32::MAX),
            Some(layer) => layers_of(&self.layers, heap, layer),
        }
    }
}

/// The bits of a layer that a script names, or of a list of them.
pub(super) fn layers_of(names: &[String], heap: &Heap, value: &Value) -> Result<u32, Error> {
    match value {
        Value::Text(name) if name.as_str() == layers::ALL => Ok(u32::MAX),
        Value::Text(name) => layers::number_of(Some(names), name.as_str())
            .map(|number| 1 << (number - 1))
            .map_err(Error::Failed),
        Value::Int(number) if (1..=layers::LAYERS as i64).contains(number) => Ok(1 << (number - 1)),
        Value::List(list) | Value::Tuple(list) => {
            let mut bits = 0;
            for layer in heap.list(*list).map_err(|_| Error::Failed("the list of layers no longer exists".into()))? {
                bits |= layers_of(names, heap, layer)?;
            }
            Ok(bits)
        }
        _ => Err(Error::Failed("a layer must be a layer name of the project or a number from 1 to 32".into())),
    }
}

/// The whole of what a camera shows, in the numbers of `input.pointer()`: 0 is the middle, 1 the upper edge, and as much
/// is as far to the right.
fn picture(camera: &Camera2D) -> Option<Rect> {
    let size = camera.view_size;
    let half = size.x / size.y;
    (half.is_finite() && half > 0.0).then(|| Rect::new(-half, -1.0, half * 2.0, 2.0))
}

/// The place in the world that is at a point of the picture.
fn place_of(camera: &Camera2D, point: Vec2) -> Option<Vec2> {
    let place = camera.screen_to_world(Vec2::new(point.x, -point.y), picture(camera)?);
    place.is_finite().then_some(place)
}

/// The point of the picture where a place of the world is.
fn point_of(camera: &Camera2D, place: Vec2) -> Option<Vec2> {
    let point = camera.world_to_screen(place, picture(camera)?);
    point.is_finite().then(|| Vec2::new(point.x, -point.y))
}

fn vec2(v: Vec2) -> Value {
    Value::Vec2(v.to_array())
}

/// An argument that is a point or a direction.
fn vector(heap: &Heap, args: &[Value], at: usize) -> Result<Vec2, Error> {
    args.get(at).and_then(|v| read_vec2(heap, v)).filter(|v| v.is_finite()).ok_or(Error::Argument(at))
}

/// An argument that is a length. A negative one is as good as none.
fn length(args: &[Value], at: usize) -> Result<f32, Error> {
    let value = args.get(at).and_then(as_f64).ok_or(Error::Argument(at))? as f32;
    Ok(value.max(0.0))
}

fn memory(trap: Trap) -> Error {
    Error::Failed(trap.to_string())
}

/// Installs the questions. They only read, and what they read is put back by a rewind, as in `physics3d`.
pub(super) fn install(vm: &mut Vm) -> Result<(), GameplayError> {
    type Params = &'static [(&'static str, &'static str)];
    let mut add = |name: &'static str, params: Params, call: Allocate| {
        let done = vm.bindings_mut().install_query(name, params, "dynamic", call);
        done.map_err(|error| GameplayError::Script(format!("{name}: {error:?}")))
    };
    let [raycast, overlap, place, project] = QUERIES;
    add(
        raycast,
        &[("from", "vec2"), ("direction", "vec2"), ("distance", "f32"), ("layer", "dynamic")],
        |heap, args| {
            ask(|hands| {
                let mask = hands.mask(heap, args.get(3))?;
                let (from, direction) = (vector(heap, args, 0)?, vector(heap, args, 1)?);
                let physics = &hands.physics;
                let own = |body| hands.asker.is_some() && physics.entity_for_body(body) == hands.asker;
                let hit = physics.world.raycast_past(from, direction, length(args, 2)?, mask, own);
                let Some(hit) = hit else { return Ok(Value::Null) };
                let made = (|| {
                    let object = heap.alloc_object()?;
                    heap.set_field(object, "point", vec2(hit.point))?;
                    heap.set_field(object, "normal", vec2(hit.normal))?;
                    heap.set_field(object, "distance", Value::F32(hit.distance))?;
                    let entity = physics.entity_for_body(hit.body).map_or(Value::Null, |id| hands.view(id));
                    heap.set_field(object, "entity", entity)?;
                    close(heap, object, "Hit2D")?;
                    Ok(Value::Object(object))
                })();
                made.map_err(memory)
            })
        },
    )?;
    add(overlap, &[("at", "vec2"), ("radius", "f32"), ("layer", "dynamic")], |heap, args| {
        ask(|hands| {
            let mask = hands.mask(heap, args.get(2))?;
            let (at, radius) = (vector(heap, args, 0)?, length(args, 1)?);
            let bodies = hands.physics.world.overlap_circle(at, radius, mask, false);
            let mut found: Vec<EntityId> =
                bodies.into_iter().filter_map(|body| hands.physics.entity_for_body(body)).collect();
            found.retain(|id| Some(*id) != hands.asker);
            // In an order that doesn't tell how the bodies are kept, and each once.
            found.sort_unstable_by_key(|id| entity_key(*id));
            found.dedup();
            // An entity that came to be after the views were made has none yet.
            let views = found.iter().map(|&id| hands.view(id)).filter(|view| !matches!(view, Value::Null));
            heap.list_from(views.collect()).map(Value::List).map_err(memory)
        })
    })?;
    add(place, &[("camera", "dynamic"), ("point", "vec2")], |heap, args| {
        ask(|hands| {
            let point = vector(heap, args, 1)?;
            Ok(hands.camera(args.first()).and_then(|camera| place_of(camera, point)).map_or(Value::Null, vec2))
        })
    })?;
    add(project, &[("camera", "dynamic"), ("place", "vec2")], |heap, args| {
        ask(|hands| {
            let place = vector(heap, args, 1)?;
            Ok(hands.camera(args.first()).and_then(|camera| point_of(camera, place)).map_or(Value::Null, vec2))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_of_the_picture_and_its_place_lead_to_each_other() {
        let mut camera = Camera2D::new(Vec2::new(320.0, 180.0));
        camera.position = Vec2::new(100.0, -40.0);
        // The middle, the upper edge, and the right one.
        let near = |a: Option<Vec2>, b: Vec2| assert!(a.unwrap().abs_diff_eq(b, 1e-3), "{a:?} and not {b}");
        near(place_of(&camera, Vec2::ZERO), camera.position);
        near(place_of(&camera, Vec2::Y), Vec2::new(100.0, 50.0));
        near(place_of(&camera, Vec2::new(16.0 / 9.0, 0.0)), Vec2::new(260.0, -40.0));
        (camera.zoom, camera.rotation) = (0.5, 30.0);
        for point in [Vec2::new(0.3, -0.8), Vec2::new(-1.5, 0.9)] {
            near(point_of(&camera, place_of(&camera, point).unwrap()), point);
        }
        camera.view_size = Vec2::ZERO;
        assert_eq!(place_of(&camera, Vec2::ZERO), None);
    }
}
