//! What scripts ask of 3D physics and what it tells them.
//!
//! The world owns its [`Physics3D`]. While scripts run, the host holds it in a [`Hands`] that the functions of
//! `physics3d` share, and puts it back before the world changes again. Scripts only read it: what they want
//! moved, pushed or played waits in their views, and [`GameplayHost`] carries it out after the hooks. So every
//! script of a tick sees the world as the last physics step left it, whatever order they run in.

use std::{cell::RefCell, rc::Rc};

use glam::{Quat, Vec2, Vec3};
use hidl_runtime::{
    Handle, Heap, Object, Trap, Value, Vm,
    bindings::{Allocate, Error},
    vm::closed::close,
};
use horizon_scene::{EntityId, World};

use super::{
    convert::as_f64,
    host::{GameplayError, entity_key, read_f32},
    view3d::{read_vec3, vec3},
};
use crate::{
    components3d::{Animator3D, Camera3D, Ground3D, GroundAsked, GroundMasks3D, Ragdoll3D, behind_the_pivot},
    assets2d::{SceneSpec, layers},
    hidl::Value as Doc,
    physics3d::{ALL_LAYERS, CharacterState3D, Filter, Hit3D, Physics3D},
    render3d::{Camera, Projection3D},
};

pub(super) type Hands = Rc<RefCell<Shared>>;

thread_local! {
    /// Those of the host whose scripts are running. A query is a plain function, so that the scripts can be
    /// rewound with it, and finds the world here.
    static LENT: RefCell<Option<Hands>> = const { RefCell::new(None) };
}

/// Runs `scripts`, whose queries ask `hands`.
pub(super) fn lend<R>(hands: &Hands, scripts: impl FnOnce() -> R) -> R {
    let before = LENT.replace(Some(hands.clone()));
    let out = scripts();
    LENT.set(before);
    out
}

fn ask(question: impl FnOnce(&mut Shared) -> Result<Value, Error>) -> Result<Value, Error> {
    let hands = LENT.with_borrow(Clone::clone);
    let hands = hands.ok_or_else(|| Error::Failed("there is no world to ask outside of a tick".into()))?;
    question(&mut hands.borrow_mut())
}

/// What the functions of `physics3d` share with the host.
#[derive(Default)]
pub(super) struct Shared {
    /// The world's while scripts run, an empty one otherwise.
    physics: Physics3D,
    /// The views by the slot of their entity.
    entities: Vec<Option<(EntityId, Handle<Object>)>>,
    /// The entity whose script is running. Its own colliders are not in its way.
    pub asker: Option<EntityId>,
    layers: Rc<[String]>,
    found: Vec<EntityId>,
    /// The entities with a `Ground3D` that scripts see.
    grounds: Vec<EntityId>,
    /// The grounds as they are while scripts run, and the world's masks.
    asked: Vec<(EntityId, GroundAsked)>,
    masks: GroundMasks3D,
    /// The entities with a `Camera3D` that scripts see, and where they are while scripts run.
    cameras: Vec<EntityId>,
    looks: Vec<(EntityId, Camera)>,
}

impl Shared {
    pub fn set_layers(&mut self, layers: Rc<[String]>) {
        self.layers = layers;
    }

    /// Takes what the questions are about out of the world.
    pub fn take(&mut self, world: &mut World) {
        self.asked.clear();
        let asked = self.grounds.iter().filter_map(|&id| Some((id, Ground3D::asked(world, id)?)));
        self.asked.extend(asked);
        self.looks.clear();
        self.looks.extend(self.cameras.iter().filter_map(|&id| Some((id, camera_of(world, id)?))));
        self.swap(world);
    }

    /// Gives it back.
    pub fn give(&mut self, world: &mut World) {
        self.swap(world);
    }

    fn swap(&mut self, world: &mut World) {
        if !self.grounds.is_empty()
            && let Some(masks) = world.resources.get_mut::<GroundMasks3D>()
        {
            std::mem::swap(masks, &mut self.masks);
        }
        if let Some(physics) = world.resources.get_mut::<Physics3D>() {
            std::mem::swap(physics, &mut self.physics);
        }
    }

    pub fn physics(&self) -> &Physics3D {
        &self.physics
    }

    pub fn set_grounds(&mut self, grounds: impl Iterator<Item = EntityId>) {
        self.grounds.clear();
        self.grounds.extend(grounds);
    }

    pub fn set_cameras(&mut self, cameras: impl Iterator<Item = EntityId>) {
        self.cameras.clear();
        self.cameras.extend(cameras);
    }

    /// The camera that the view of an entity names by its number.
    fn camera(&self, key: Option<&Value>) -> Option<&Camera> {
        let Some(Value::Int(key)) = key else { return None };
        self.looks.iter().find(|(id, _)| entity_key(*id) == *key as u64).map(|(_, camera)| camera)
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

    pub fn view(&self, entity: EntityId) -> Value {
        match self.entities.get(entity.index()) {
            Some(Some((id, view))) if *id == entity => Value::Object(*view),
            _ => Value::Null,
        }
    }

    fn filter(&self, heap: &Heap, layer: Option<&Value>) -> Result<Filter, Error> {
        let mask = match layer {
            None | Some(Value::Null) => ALL_LAYERS,
            Some(layer) => self.layers_of(heap, layer)?,
        };
        Ok(Filter { mask, exclude: self.asker, sensors: false })
    }

    /// The bits of a layer, or of a list of them.
    fn layers_of(&self, heap: &Heap, value: &Value) -> Result<u32, Error> {
        match value {
            Value::Text(name) if name.as_str() == layers::ALL => Ok(ALL_LAYERS),
            Value::Text(name) => layers::number_of(Some(&self.layers), name.as_str())
                .map(|number| 1 << (number - 1))
                .map_err(Error::Failed),
            Value::Int(number) if (1..=layers::LAYERS as i64).contains(number) => Ok(1 << (number - 1)),
            Value::List(list) | Value::Tuple(list) => {
                let mut bits = 0;
                for layer in heap.list(*list).map_err(|_| Error::Failed("the list of layers is gone".into()))? {
                    bits |= self.layers_of(heap, layer)?;
                }
                Ok(bits)
            }
            _ => Err(Error::Failed("a layer is one of the project's names, or a number from 1 to 32".into())),
        }
    }

    fn hit(&self, heap: &mut Heap, hit: Option<Hit3D>) -> Result<Value, Error> {
        let Some(hit) = hit else { return Ok(Value::Null) };
        let made = (|| {
            let object = heap.alloc_object()?;
            heap.set_field(object, "point", vec3(hit.point))?;
            heap.set_field(object, "normal", vec3(hit.normal))?;
            heap.set_field(object, "distance", Value::F32(hit.distance))?;
            heap.set_field(object, "entity", self.view(hit.entity))?;
            close(heap, object, "Hit3D")?;
            Ok(Value::Object(object))
        })();
        made.map_err(memory)
    }
}

fn memory(trap: Trap) -> Error {
    Error::Failed(trap.to_string())
}

/// An argument that is a point or a direction.
fn vector(heap: &Heap, args: &[Value], at: usize) -> Result<Vec3, Error> {
    args.get(at).and_then(|v| read_vec3(heap, v)).filter(|v| v.is_finite()).ok_or(Error::Argument(at))
}

/// An argument that is a length. A negative one is as good as none.
fn length(args: &[Value], at: usize) -> Result<f32, Error> {
    let value = args.get(at).and_then(as_f64).ok_or(Error::Argument(at))? as f32;
    Ok(value.max(0.0))
}

const FROM: (&str, &str) = ("from", "vec3");
const DIRECTION: (&str, &str) = ("direction", "vec3");
const DISTANCE: (&str, &str) = ("distance", "f32");
const RADIUS: (&str, &str) = ("radius", "f32");
const LAYER: (&str, &str) = ("layer", "dynamic");

/// The names scripts call the queries by. The compiler makes a direct call of each.
pub(super) const QUERIES: [&str; 7] = [
    "physics3d.raycast",
    "physics3d.sweep_sphere",
    "physics3d.sweep_capsule",
    "physics3d.overlap",
    // Only the prelude calls these, for `under` of a ground, and `ray` and `project` of a camera.
    "__ground_under",
    "__camera_ray",
    "__camera_project",
];

/// Installs the functions of `physics3d`. They only read the bodies, and a rewind puts those back exactly, so
/// they are the questions `install_query` is for.
pub(super) fn install(vm: &mut Vm) -> Result<(), GameplayError> {
    type Params = &'static [(&'static str, &'static str)];
    let mut add = |name: &'static str, params: Params, call: Allocate| {
        let done = vm.bindings_mut().install_query(name, params, "dynamic", call);
        done.map_err(|error| GameplayError::Script(format!("{name}: {error:?}")))
    };
    let [raycast, sphere, capsule, overlap, under, ray, project] = QUERIES;
    add(ray, &[("camera", "dynamic"), ("point", "vec2")], |heap, args| {
        ask(|hands| {
            let Some(Value::Vec2(point)) = args.get(1) else { return Err(Error::Argument(1)) };
            let point = Vec2::from_array(*point);
            let Some(camera) = hands.camera(args.first()).filter(|_| point.is_finite()) else { return Ok(Value::Null) };
            let (from, direction) = ray_through(camera, point);
            let made = (|| {
                let object = heap.alloc_object()?;
                heap.set_field(object, "from", vec3(from))?;
                heap.set_field(object, "direction", vec3(direction))?;
                close(heap, object, "Ray3D")?;
                Ok(Value::Object(object))
            })();
            made.map_err(memory)
        })
    })?;
    add(project, &[("camera", "dynamic"), ("place", "vec3")], |heap, args| {
        ask(|hands| {
            let place = vector(heap, args, 1)?;
            let point = hands.camera(args.first()).and_then(|camera| point_of(camera, place));
            Ok(point.map_or(Value::Null, |point| Value::Vec2(point.to_array())))
        })
    })?;
    add(under, &[("ground", "dynamic"), ("place", "vec3")], |heap, args| {
        ask(|hands| {
            let place = vector(heap, args, 1)?;
            let Some(Value::Int(key)) = args.first() else { return Ok(Value::Null) };
            let Some((_, ground)) = hands.asked.iter().find(|(id, _)| entity_key(*id) == *key as u64) else {
                return Ok(Value::Null);
            };
            let Some((name, paint, share)) = ground.under(&hands.masks, place) else { return Ok(Value::Null) };
            let made = (|| {
                let object = heap.alloc_object()?;
                heap.set_field(object, "name", Value::Text(name.into()))?;
                heap.set_field(object, "paint", Value::Text(paint.into()))?;
                heap.set_field(object, "share", Value::F32(share))?;
                close(heap, object, "GroundUnder")?;
                Ok(Value::Object(object))
            })();
            made.map_err(memory)
        })
    })?;
    add(raycast, &[FROM, DIRECTION, DISTANCE, LAYER], |heap, args| {
        ask(|hands| {
            let filter = hands.filter(heap, args.get(3))?;
            let (from, direction) = (vector(heap, args, 0)?, vector(heap, args, 1)?);
            let hit = hands.physics.raycast(from, direction, length(args, 2)?, filter);
            hands.hit(heap, hit)
        })
    })?;
    add(sphere, &[FROM, DIRECTION, DISTANCE, RADIUS, LAYER], |heap, args| {
        ask(|hands| {
            let filter = hands.filter(heap, args.get(4))?;
            let (from, direction) = (vector(heap, args, 0)?, vector(heap, args, 1)?);
            let hit = hands.physics.spherecast(from, direction, length(args, 2)?, length(args, 3)?, filter);
            hands.hit(heap, hit)
        })
    })?;
    add(capsule, &[FROM, DIRECTION, DISTANCE, RADIUS, ("height", "f32"), LAYER], |heap, args| {
        ask(|hands| {
            let filter = hands.filter(heap, args.get(5))?;
            let (from, direction) = (vector(heap, args, 0)?, vector(heap, args, 1)?);
            let (distance, radius, height) = (length(args, 2)?, length(args, 3)?, length(args, 4)?);
            let hit = hands.physics.capsulecast(from, direction, distance, radius, height, filter);
            hands.hit(heap, hit)
        })
    })?;
    add(overlap, &[("at", "vec3"), RADIUS, LAYER], |heap, args| {
        ask(|hands| {
            let filter = hands.filter(heap, args.get(2))?;
            let (at, radius) = (vector(heap, args, 0)?, length(args, 1)?);
            let mut found = std::mem::take(&mut hands.found);
            found.clear();
            hands.physics.overlap(at, radius, filter, &mut found);
            // An entity that came to be after the views were made has none yet.
            let views = found.iter().map(|&id| hands.view(id)).filter(|view| !matches!(view, Value::Null));
            let list = heap.list_from(views.collect());
            hands.found = found;
            list.map(Value::List).map_err(memory)
        })
    })
}

/// The camera of an entity where it really stands, at the end of its arm if it has one.
fn camera_of(world: &World, id: EntityId) -> Option<Camera> {
    let camera = world.get::<Camera3D>(id)?;
    let (_, rotation, position) = world.world_matrix(id)?.to_scale_rotation_translation();
    let position = position + behind_the_pivot(world, id, 1.0);
    Some(Camera { position, rotation: rotation.normalize(), projection: camera.projection(), near: camera.near })
}

/// Where a point of the picture looks from, and which way. The middle is 0, and 1 is its upper edge.
fn ray_through(camera: &Camera, point: Vec2) -> (Vec3, Vec3) {
    let ahead = camera.rotation * Vec3::NEG_Z;
    match camera.projection {
        Projection3D::Perspective { fov } => {
            let high = (fov.to_radians() * 0.5).tan();
            (camera.position, (camera.rotation * (point * high).extend(-1.0)).normalize())
        }
        Projection3D::Orthographic { height } => {
            (camera.position + camera.rotation * (point * height * 0.5).extend(0.0), ahead)
        }
    }
}

/// Where a place of the world is in the picture, if it is in front of the camera.
fn point_of(camera: &Camera, place: Vec3) -> Option<Vec2> {
    let seen = camera.rotation.inverse() * (place - camera.position);
    let half = match camera.projection {
        Projection3D::Perspective { fov } => (fov.to_radians() * 0.5).tan() * -seen.z,
        Projection3D::Orthographic { height } => height * 0.5,
    };
    (seen.z < 0.0 && half > 1e-6).then(|| seen.truncate() / half)
}

/// A 3D component whose view can do more than keep its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind3D {
    Character,
    Rigid,
    Ragdoll,
    Audio,
    Animator,
    Environment,
    Ground,
    Camera,
}

impl Kind3D {
    pub fn of(type_name: &str) -> Option<Self> {
        Some(match type_name {
            "Horizon.Physics.CharacterBody3D" => Self::Character,
            "Horizon.Physics.RigidBody3D" => Self::Rigid,
            "Horizon.Physics.Ragdoll3D" => Self::Ragdoll,
            "Horizon.Audio.AudioSource3D" => Self::Audio,
            "Horizon.Rendering.Animator3D" => Self::Animator,
            "Horizon.Rendering.WorldEnvironment3D" => Self::Environment,
            "Horizon.Rendering.Ground3D" => Self::Ground,
            "Horizon.Rendering.Camera3D" => Self::Camera,
            _ => return None,
        })
    }

    /// The function of the prelude that makes its view.
    pub fn maker(self) -> Option<&'static str> {
        Some(match self {
            Self::Character => "make_character_view3d",
            Self::Rigid => "make_rigid_view3d",
            Self::Ragdoll => "make_ragdoll_view3d",
            Self::Audio => "make_audio_view3d",
            Self::Animator => "make_animator_view3d",
            Self::Ground => "make_ground_view3d",
            Self::Camera => "make_camera_view3d",
            Self::Environment => return None,
        })
    }
}

/// Shows a script where its character stands. `shown` is what it saw last.
pub(super) fn show_character(
    heap: &mut Heap,
    view: Handle<Object>,
    shown: &mut Option<CharacterState3D>,
    now: CharacterState3D,
) -> Result<(), Trap> {
    let was = shown.replace(now);
    if was == Some(now) {
        return Ok(());
    }
    let was = was.as_ref();
    for (field, before, value) in [
        ("_floor", was.map(|was| was.on_floor), now.on_floor),
        ("_wall", was.map(|was| was.on_wall), now.on_wall),
        ("_ceiling", was.map(|was| was.on_ceiling), now.on_ceiling),
    ] {
        if before != Some(value) {
            heap.set_field(view, field, Value::Bool(value))?;
        }
    }
    for (field, before, value) in [
        ("floor_normal", was.map(|was| was.floor_normal), now.floor_normal),
        ("platform_velocity", was.map(|was| was.platform_velocity), now.platform_velocity),
    ] {
        if before != Some(value) {
            heap.set_field(view, field, vec3(value))?;
        }
    }
    Ok(())
}

/// Shows a script how far the animation of an entity is. `shown` is the time it saw last.
pub(super) fn show_animation(
    heap: &mut Heap,
    view: Handle<Object>,
    shown: &mut Option<f32>,
    animator: &Animator3D,
) -> Result<(), Trap> {
    let now = animator.time();
    if shown.replace(now) != Some(now) {
        heap.set_field(view, "time", Value::F32(now))?;
    }
    let travel = animator.travel();
    if heap.object(view)?.get("travel").and_then(|was| read_vec3(heap, was)) != Some(travel) {
        heap.set_field(view, "travel", vec3(travel))?;
    }
    Ok(())
}

/// Shows a script how a limp figure lies.
pub(super) fn show_ragdoll(heap: &mut Heap, view: Handle<Object>, ragdoll: &Ragdoll3D) -> Result<(), Trap> {
    for (field, now) in [("still", ragdoll.still()), ("face_up", ragdoll.face_up())] {
        if !matches!(heap.object(view)?.get(field), Some(Value::Bool(was)) if *was == now) {
            heap.set_field(view, field, Value::Bool(now))?;
        }
    }
    Ok(())
}

/// Does what a script asked for single bones of a model, in the order it asked.
fn move_bones(heap: &mut Heap, view: Handle<Object>, world: &mut World, entity: EntityId) -> Result<(), Trap> {
    let mut last = match heap.object(view)?.get("_bones") {
        Some(Value::Object(last)) => Value::Object(*last),
        _ => return Ok(()),
    };
    let mut asked = Vec::new();
    while let Value::Object(one) = last {
        let fields = heap.object(one)?;
        let text = |name: &str| match fields.get(name) {
            Some(Value::Text(text)) => Some(text.as_str().to_owned()),
            _ => None,
        };
        if let (Some(bone), Some(does)) = (text("bone"), text("does")) {
            let what = fields.get("what").cloned().unwrap_or(Value::Null);
            let share = fields.get("share").and_then(read_f32).filter(|share| share.is_finite());
            asked.push((bone, does, what, share, matches!(fields.get("again"), Some(Value::Bool(true)))));
        }
        last = fields.get("before").cloned().unwrap_or(Value::Null);
    }
    heap.set_field(view, "_bones", Value::Null)?;
    let Some(animator) = world.get_mut::<Animator3D>(entity) else { return Ok(()) };
    for (bone, does, what, share, again) in asked.iter().rev() {
        let place = || read_vec3(heap, what).filter(|place| place.is_finite());
        match (does.as_str(), what) {
            ("play", Value::Text(clip)) => animator.play_on(bone, clip.as_str(), share.unwrap_or(0.0), *again),
            ("stop", _) => animator.stop_on(bone, share.unwrap_or(0.0)),
            ("turn", Value::Quat(by)) => animator.turn(bone, Quat::from_array(**by)),
            ("look", _) => place().into_iter().for_each(|place| animator.look_at(bone, place, share.unwrap_or(1.0))),
            ("reach", _) => place().into_iter().for_each(|place| animator.reach(bone, place, share.unwrap_or(1.0))),
            ("release", _) => animator.release(bone),
            _ => {}
        }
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
    move_bones(heap, view, world, entity)?;
    let fields = heap.object(view)?;
    let asked = match fields.get("_asked") {
        Some(Value::Object(asked)) => {
            let asked = heap.object(*asked)?;
            let clip = match asked.get("clip") {
                Some(Value::Text(clip)) => clip.as_str().to_owned(),
                _ => return Err(Trap::ExpectedReference),
            };
            let fade = asked.get("fade").and_then(read_f32).filter(|fade| *fade > 0.0).unwrap_or(0.0);
            Some((clip, fade, matches!(asked.get("in_step"), Some(Value::Bool(true)))))
        }
        _ => None,
    };
    let time = fields.get("time").and_then(read_f32).filter(|time| time.is_finite());
    let was = if asked.is_some() { Some(0.0) } else { *shown };
    if asked.is_none() && (time == was || time.is_none()) {
        return Ok(None);
    }
    if let Some(animator) = world.get_mut::<Animator3D>(entity) {
        match &asked {
            Some((clip, fade, true)) => animator.play_in_step(clip, *fade),
            Some((clip, fade, false)) => animator.play(clip, *fade),
            None => {}
        }
        if let Some(time) = time.filter(|_| time != was) {
            animator.set_time(time);
        }
    }
    *shown = time;
    if asked.is_some() {
        heap.set_field(view, "_asked", Value::Null)?;
    }
    Ok(asked.map(|(clip, ..)| clip))
}

/// Whether a sound should start or stop, for the engine to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundRequest3D {
    /// The entity with the [`AudioSource3D`](crate::components3d::AudioSource3D).
    pub entity: EntityId,
    /// Starts it, from the beginning if it plays already. Stops it otherwise.
    pub play: bool,
}

/// Tells physics and `sounds` what a script asked of one component since the last time.
pub(super) fn carry_out(
    kind: Kind3D,
    heap: &mut Heap,
    view: Handle<Object>,
    world: &mut World,
    entity: EntityId,
    sounds: &mut Vec<SoundRequest3D>,
) -> Result<(), Trap> {
    let (field, nothing) = match kind {
        Kind3D::Character => ("_leave", Value::Bool(false)),
        Kind3D::Rigid | Kind3D::Ragdoll => ("_pushes", Value::Null),
        Kind3D::Audio => ("_sound", Value::Null),
        Kind3D::Animator | Kind3D::Environment | Kind3D::Ground | Kind3D::Camera => return Ok(()),
    };
    let asked = match heap.object(view)?.get(field) {
        None | Some(Value::Null | Value::Bool(false)) if kind != Kind3D::Audio => return Ok(()),
        None | Some(Value::Null) => return Ok(()),
        Some(asked) => asked.clone(),
    };
    heap.set_field(view, field, nothing)?;
    match (kind, asked) {
        (Kind3D::Character, Value::Bool(true)) => {
            world.resources.get_or_default::<Physics3D>().leave_floor(entity);
        }
        (Kind3D::Audio, Value::Bool(play)) => sounds.push(SoundRequest3D { entity, play }),
        (Kind3D::Rigid | Kind3D::Ragdoll, mut last) => {
            let mut pushes = Vec::new();
            while let Value::Object(push) = last {
                let fields = heap.object(push)?;
                let vector = |name: &str| fields.get(name).and_then(|v| read_vec3(heap, v)).filter(|v| v.is_finite());
                if let Some(impulse) = vector("impulse") {
                    pushes.push((impulse, vector("at")));
                }
                last = fields.get("before").cloned().unwrap_or(Value::Null);
            }
            let pushes = pushes.into_iter().rev();
            if kind == Kind3D::Ragdoll {
                if let Some(ragdoll) = world.get_mut::<Ragdoll3D>(entity) {
                    pushes.for_each(|(impulse, at)| ragdoll.push(impulse, at));
                }
            } else {
                let physics = world.resources.get_or_default::<Physics3D>();
                pushes.for_each(|(impulse, at)| physics.push(entity, impulse, at));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Gives the physics of `world` the gravity that the settings of a 3D scene ask for, `gravity: (x, y, z)`.
pub fn set_scene_gravity(world: &mut World, scene: &SceneSpec) {
    let gravity = scene.properties.iter().find(|(name, _)| name == "gravity");
    if let Some((_, Doc::Vector(v))) = gravity
        && let [x, y, z] = v[..]
    {
        world.resources.get_or_default::<Physics3D>().set_gravity(Vec3::new(x, y, z));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_through_the_picture_comes_back_to_its_point() {
        let rotation = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.3);
        for projection in [Projection3D::Perspective { fov: 60.0 }, Projection3D::Orthographic { height: 12.0 }] {
            let camera = Camera { position: Vec3::new(3.0, 2.0, -5.0), rotation, projection, near: 0.05 };
            for point in [Vec2::ZERO, Vec2::new(1.4, -0.8), Vec2::new(-0.2, 1.0)] {
                let (from, way) = ray_through(&camera, point);
                assert!(way.is_normalized());
                assert!(point_of(&camera, from + way * 7.0).unwrap().distance(point) < 1e-4, "{projection:?} {point}");
                assert_eq!(point_of(&camera, from - way * 7.0), None, "behind it");
            }
        }
    }
}
