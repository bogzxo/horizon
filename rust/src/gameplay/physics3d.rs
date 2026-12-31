//! What scripts ask of 3D physics and what it tells them.
//!
//! The world owns its [`Physics3D`]. While scripts run, the host holds it in a [`Hands`] that the functions of
//! `physics3d` share, and puts it back before the world changes again. Scripts only read it: what they want
//! moved, pushed or played waits in their views, and [`GameplayHost`] carries it out after the hooks. So every
//! script of a tick sees the world as the last physics step left it, whatever order they run in.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use glam::{Quat, Vec2, Vec3};
use hidl_runtime::{
    Handle, Heap, Object, Trap, Value, Vm,
    bindings::{Allocate, Error},
    vm::closed::close,
};
use horizon_scene::{EntityId, World};

use super::{
    convert::as_f64,
    host::{GameplayError, Sounds, entity_key, has_weather, read_f32},
    plane2d::{MOST_PARTICLES, layers_of, seconds},
    view3d::{read_vec3, vec3},
};
use crate::{
    components3d::{Animator3D, Mesh3D, Rigs3D, ShapeOverrides3D, ShapePose, Breakable3D, Camera3D, Terrain3D, GroundAsked, GroundMasks3D, Locomotion3D, ParticleEmitter3D, Ragdoll3D, NavMeshAgent3D, NavMeshes3D, behind_the_pivot, made_of_painted, up_at},
    assets2d::SceneSpec,
    hidl::Value as Doc,
    nature::{Line, Path3D, SurfaceType, Waters, WeatherNow},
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

scoped_tls::scoped_thread_local! {
    /// The world of the scripts that run, for the questions that nothing in [`Shared`] answers. Nobody changes it until they
    /// are through.
    static SEEN: World
}

/// Runs `scripts`, whose questions about the world are answered by this one.
pub(super) fn see<R>(world: &World, scripts: impl FnOnce() -> R) -> R {
    SEEN.set(world, scripts)
}

fn ask_world(question: impl FnOnce(&World) -> Result<Value, Error>) -> Result<Value, Error> {
    if !SEEN.is_set() {
        return Err(Error::Failed("physics queries are only available during a tick".into()));
    }
    SEEN.with(question)
}

fn ask(question: impl FnOnce(&mut Shared) -> Result<Value, Error>) -> Result<Value, Error> {
    let hands = LENT.with_borrow(Clone::clone);
    let hands = hands.ok_or_else(|| Error::Failed("physics queries are only available during a tick".into()))?;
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
    /// `explosions_wanted` of the prelude. What `explode` is asked for stays in the heap until the scripts are through, so that
    /// a game that goes back in time forgets it with everything else.
    pub explosions: Option<Handle<Object>>,
    /// Whether any script asks what something is made of.
    pub tells_kinds: bool,
    layers: Rc<[String]>,
    found: Vec<EntityId>,
    /// The entities with a `Terrain3D` that scripts see.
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
        let asked = self.grounds.iter().filter_map(|&id| Some((id, Terrain3D::asked(world, id)?)));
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
            Some(layer) => layers_of(&self.layers, heap, layer)?,
        };
        Ok(Filter { mask, exclude: self.asker, sensors: false })
    }

    /// The name of what `entity` is made of at a place, `null` if nobody knows or no script asks.
    pub fn made_of(&self, world: &World, entity: EntityId, place: Vec3) -> Value {
        if !self.tells_kinds {
            return Value::Null;
        }
        let painted = || {
            let (_, ground) = self.asked.iter().find(|(id, _)| *id == entity)?;
            ground.made_of(&self.masks, place, self.up_at(ground, entity, place))
        };
        kind(made_of_painted(world, entity, painted))
    }

    /// How steep a ground is at a place, if its layers go by that.
    fn up_at(&self, ground: &GroundAsked, entity: EntityId, place: Vec3) -> Option<f32> {
        if ground.asks_for_slope() { up_at(&self.physics, entity, place) } else { None }
    }

    fn hit(&self, heap: &mut Heap, hit: Option<Hit3D>) -> Result<Value, Error> {
        let Some(hit) = hit else { return Ok(Value::Null) };
        let made_of = match SEEN.is_set() {
            true => SEEN.with(|world| self.made_of(world, hit.entity, hit.point)),
            false => Value::Null,
        };
        let made = (|| {
            let object = heap.alloc_object()?;
            heap.set_field(object, "surface", made_of)?;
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

fn kind(made_of: SurfaceType) -> Value {
    made_of.known().map_or(Value::Null, |kind| Value::Text(kind.name().into()))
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

const PLACE: (&str, &str) = ("place", "vec3");
const FROM: (&str, &str) = ("from", "vec3");
const DIRECTION: (&str, &str) = ("direction", "vec3");
const DISTANCE: (&str, &str) = ("distance", "f32");
const RADIUS: (&str, &str) = ("radius", "f32");
const LAYER: (&str, &str) = ("layer", "dynamic");
const AT: (&str, &str) = ("at", "vec3");
const IMPULSE: (&str, &str) = ("impulse", "f32");

/// The names scripts call the queries by. The compiler makes a direct call of each.
pub(super) const QUERIES: [&str; 17] = [
    "physics3d.raycast",
    "physics3d.sweep_sphere",
    "physics3d.sweep_capsule",
    "physics3d.overlap",
    // Only the prelude calls these, for `under` of a ground, and `screen_to_ray` and `world_to_screen` of a camera.
    "__ground_under",
    "__camera_ray",
    "__camera_project",
    "water3d.at",
    "water3d.surface_height",
    // For `change`, `wind_at` and `reaches` of `weather`.
    "__weather_there",
    "__wind_at",
    "__open_sky",
    // For `path` and `nearest` of a `NavMesh3D`.
    "__nav_mesh_path",
    "__nav_mesh_nearest",
    // And these for a path.
    "__path_position",
    "__path_distance",
    // Not a question. It leaves what it is asked for in the heap, as the functions of the prelude do.
    "physics3d.explode",
];

/// Installs the functions of `physics3d`. They only read the bodies, and a rewind puts those back exactly, so
/// they are the questions `install_query` is for.
pub(super) fn install(vm: &mut Vm) -> Result<(), GameplayError> {
    type Params = &'static [(&'static str, &'static str)];
    let mut add = |name: &'static str, params: Params, call: Allocate| {
        let done = vm.bindings_mut().install_query(name, params, "dynamic", call);
        done.map_err(|error| GameplayError::Script(format!("{name}: {error:?}")))
    };
    let [raycast, sphere, capsule, overlap, under, ray, project, water, surface, weather, wind, sky, path, nearest, position, distance, explode] = QUERIES;
    add(explode, &[AT, RADIUS, IMPULSE], |heap, args| {
        let (at, radius, impulse) = (vector(heap, args, 0)?, length(args, 1)?, length(args, 2)?);
        let wanted = ask(|hands| Ok(hands.explosions.map_or(Value::Null, Value::Object)))?;
        let Value::Object(wanted) = wanted else { return Ok(Value::Null) };
        let left = (|| {
            let before = heap.object(wanted)?.get("last").cloned().unwrap_or(Value::Null);
            let one = heap.alloc_object()?;
            heap.set_field(one, "at", vec3(at))?;
            heap.set_field(one, "radius", Value::F32(radius))?;
            heap.set_field(one, "impulse", Value::F32(impulse))?;
            heap.set_field(one, "before", before)?;
            heap.set_field(wanted, "last", Value::Object(one))?;
            Ok(Value::Null)
        })();
        left.map_err(memory)
    })?;
    add(water, &[PLACE], |heap, args| {
        let place = vector(heap, args, 0)?;
        let there = |world: &World| world.resources.get::<Waters>()?.at(place);
        ask_world(|world| {
            let Some(water) = there(world) else { return Ok(Value::Null) };
            let entity = ask(|hands| Ok(hands.view(water.entity)))?;
            let made = (|| {
                let object = heap.alloc_object()?;
                heap.set_field(object, "depth", Value::F32(water.depth))?;
                heap.set_field(object, "entity", entity)?;
                close(heap, object, "WaterAt")?;
                Ok(Value::Object(object))
            })();
            made.map_err(memory)
        })
    })?;
    add(surface, &[PLACE], |heap, args| {
        let place = vector(heap, args, 0)?;
        let height = |world: &World| world.resources.get::<Waters>()?.surface(place);
        ask_world(|world| Ok(height(world).map_or(Value::Null, Value::F32)))
    })?;
    add(weather, &[], |_, _| {
        ask_world(|world| has_weather(world).map(|()| Value::Null).map_err(|why| Error::Failed(why.into())))
    })?;
    add(wind, &[PLACE], |heap, args| {
        let place = vector(heap, args, 0)?;
        let blows = |world: &World| world.resources.get::<WeatherNow>().map(|now| now.wind_at(place));
        ask_world(|world| Ok(vec3(blows(world).unwrap_or(Vec3::ZERO))))
    })?;
    add(sky, &[PLACE], |heap, args| {
        let place = vector(heap, args, 0)?;
        ask(|hands| Ok(Value::Bool(hands.physics.reaches(place))))
    })?;
    add(path, &[("area", "dynamic"), FROM, ("to", "vec3")], |heap, args| {
        let (from, to) = (vector(heap, args, 1)?, vector(heap, args, 2)?);
        let found = |world: &World| nav_mesh(world, args.first())?.path(from, to);
        ask_world(|world| {
            let Some(places) = found(world) else { return Ok(Value::Null) };
            heap.list_from(places.into_iter().map(vec3).collect()).map(Value::List).map_err(memory)
        })
    })?;
    add(nearest, &[("area", "dynamic"), PLACE, ("within", "f32")], |heap, args| {
        let (place, within) = (vector(heap, args, 1)?, length(args, 2)?);
        let found = |world: &World| nav_mesh(world, args.first())?.nearest(place, within);
        ask_world(|world| Ok(found(world).map_or(Value::Null, vec3)))
    })?;
    add(position, &[("path", "dynamic"), ("distance", "f32")], |_, args| {
        let metres = args.get(1).and_then(read_f32).filter(|metres| metres.is_finite()).ok_or(Error::Argument(1))?;
        ask_world(|world| Ok(line_of(world, args.first()).map_or(Value::Null, |line| vec3(line.position_at(metres)))))
    })?;
    add(distance, &[("path", "dynamic"), ("position", "vec3")], |heap, args| {
        let place = vector(heap, args, 1)?;
        ask_world(|world| Ok(line_of(world, args.first()).map_or(Value::Null, |line| Value::F32(line.distance_at(place)))))
    })?;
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
            let Some((entity, ground)) = hands.asked.iter().find(|(id, _)| entity_key(*id) == *key as u64) else {
                return Ok(Value::Null);
            };
            let up = hands.up_at(ground, *entity, place);
            let Some((name, paint, weight)) = ground.under(&hands.masks, place, up) else { return Ok(Value::Null) };
            let made_of = ground.made_of(&hands.masks, place, up).unwrap_or_default();
            let made = (|| {
                let object = heap.alloc_object()?;
                heap.set_field(object, "surface", kind(made_of))?;
                heap.set_field(object, "name", Value::Text(name.into()))?;
                heap.set_field(object, "paint", Value::Text(paint.into()))?;
                heap.set_field(object, "weight", Value::F32(weight))?;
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

/// The ground of a `NavMesh3D`, by the number of its entity.
fn nav_mesh<'a>(world: &'a World, key: Option<&Value>) -> Option<&'a horizon_walk::Ground> {
    let Some(Value::Int(key)) = key else { return None };
    world.resources.get::<NavMeshes3D>()?.grounds().find(|(id, _)| entity_key(*id) == *key as u64).map(|(_, ground)| ground)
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

/// The line of the path that a view stands for.
fn line_of(world: &World, path: Option<&Value>) -> Option<Arc<Line>> {
    let Some(Value::Int(key)) = path else { return None };
    let entity = world.query::<Path3D>().map(|(id, _)| id).find(|id| entity_key(*id) == *key as u64)?;
    Path3D::line(world, entity)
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
    Breakable,
    Ragdoll,
    Locomotion,
    Audio,
    Animator,
    Environment,
    Ground,
    Camera,
    Particles,
    NavMeshAgent,
    NavMesh,
    Path,
    Outfit,
}

impl Kind3D {
    pub fn of(type_name: &str) -> Option<Self> {
        Some(match type_name {
            "Horizon.Physics.CharacterBody3D" => Self::Character,
            "Horizon.Physics.RigidBody3D" => Self::Rigid,
            "Horizon.Physics.Breakable3D" => Self::Breakable,
            "Horizon.Physics.Ragdoll3D" => Self::Ragdoll,
            "Horizon.Physics.Locomotion3D" => Self::Locomotion,
            "Horizon.Physics.NavMeshAgent3D" => Self::NavMeshAgent,
            "Horizon.Physics.NavMesh3D" => Self::NavMesh,
            "Horizon.Audio.AudioSource3D" => Self::Audio,
            "Horizon.Rendering.Animator3D" => Self::Animator,
            "Horizon.Rendering.Environment3D" => Self::Environment,
            "Horizon.Rendering.Terrain3D" => Self::Ground,
            "Horizon.Rendering.Camera3D" => Self::Camera,
            "Horizon.Rendering.ParticleEmitter3D" => Self::Particles,
            "Horizon.World.Path3D" => Self::Path,
            "Horizon.Rendering.Outfit3D" => Self::Outfit,
            _ => return None,
        })
    }

    /// Whether its view has to know whose it is, because its functions ask for it by number.
    pub fn asks(self) -> bool {
        matches!(
            self,
            Self::Ground | Self::Camera | Self::Path | Self::NavMeshAgent | Self::NavMesh | Self::Locomotion | Self::Animator
        )
    }

    /// The function of the prelude that makes its view.
    pub fn maker(self) -> Option<&'static str> {
        Some(match self {
            Self::Character => "make_character_view3d",
            Self::Rigid => "make_rigid_view3d",
            Self::Breakable => "make_breakable_view3d",
            Self::Ragdoll => "make_ragdoll_view3d",
            Self::Locomotion => "make_locomotion_view3d",
            Self::Audio => "make_audio_view3d",
            Self::Animator => "make_animator_view3d",
            Self::Ground => "make_ground_view3d",
            Self::Camera => "make_camera_view3d",
            Self::Particles => "make_particles_view3d",
            Self::NavMeshAgent => "make_nav_mesh_agent_view3d",
            Self::NavMesh => "make_nav_mesh_view3d",
            Self::Path => "make_path_view3d",
            Self::Outfit => "make_outfit_view3d",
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
    let moved = animator.root_motion_delta();
    if heap.object(view)?.get("root_motion_delta").and_then(|was| read_vec3(heap, was)) != Some(moved) {
        heap.set_field(view, "root_motion_delta", vec3(moved))?;
    }
    Ok(())
}

/// Shows a script how long a path is.
pub(super) fn show_path(heap: &mut Heap, view: Handle<Object>, world: &World, entity: EntityId) -> Result<(), Trap> {
    let length = Path3D::line(world, entity).map_or(0.0, |line| line.length());
    if heap.object(view)?.get("length").and_then(read_f32) != Some(length) {
        heap.set_field(view, "length", Value::F32(length))?;
    }
    Ok(())
}

/// Shows a script how much of something has come loose.
pub(super) fn show_breakable(heap: &mut Heap, view: Handle<Object>, breaks: &Breakable3D) -> Result<(), Trap> {
    let broken = breaks.broken();
    if heap.object(view)?.get("broken").and_then(read_f32) != Some(broken) {
        heap.set_field(view, "broken", Value::F32(broken))?;
    }
    Ok(())
}

/// Shows a script how a limp figure lies.
pub(super) fn show_ragdoll(heap: &mut Heap, view: Handle<Object>, ragdoll: &Ragdoll3D) -> Result<(), Trap> {
    let state = ragdoll.state().name();
    if !matches!(heap.object(view)?.get("state"), Some(Value::Text(was)) if was.as_str() == state) {
        heap.set_field(view, "state", Value::Text(state.into()))?;
    }
    let face_up = ragdoll.face_up();
    if !matches!(heap.object(view)?.get("face_up"), Some(Value::Bool(was)) if *was == face_up) {
        heap.set_field(view, "face_up", Value::Bool(face_up))?;
    }
    Ok(())
}

/// Shows a script what a figure that walks by itself is about.
pub(super) fn show_locomotion(heap: &mut Heap, view: Handle<Object>, walks: &Locomotion3D) -> Result<(), Trap> {
    let state = walks.state().name();
    if !matches!(heap.object(view)?.get("state"), Some(Value::Text(was)) if was.as_str() == state) {
        heap.set_field(view, "state", Value::Text(state.into()))?;
    }
    Ok(())
}

/// Shows a script what an agent does.
pub(super) fn show_nav_mesh_agent(heap: &mut Heap, view: Handle<Object>, agent: &NavMeshAgent3D) -> Result<(), Trap> {
    let state = agent.state().name();
    if !matches!(heap.object(view)?.get("state"), Some(Value::Text(was)) if was.as_str() == state) {
        heap.set_field(view, "state", Value::Text(state.into()))?;
    }
    let goal = agent.goal();
    if heap.object(view)?.get("goal").and_then(|was| read_vec3(heap, was)) != goal {
        heap.set_field(view, "goal", goal.map_or(Value::Null, vec3))?;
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
            // Beside `play` and `stop` it is the time to fade in.
            let share = fields.get("share").and_then(seconds).filter(|share| share.is_finite());
            asked.push((bone, does, what, share, matches!(fields.get("again"), Some(Value::Bool(true)))));
        }
        last = fields.get("before").cloned().unwrap_or(Value::Null);
    }
    heap.set_field(view, "_bones", Value::Null)?;
    let Some(animator) = world.get_mut::<Animator3D>(entity) else { return Ok(()) };
    for (bone, does, what, share, again) in asked.iter().rev() {
        let place = || read_vec3(heap, what).filter(|place| place.is_finite());
        match (does.as_str(), what) {
            ("play", Value::Text(clip)) => animator.play_layer(bone, clip.as_str(), share.unwrap_or(0.0), *again),
            ("stop", _) => animator.stop_layer(bone, share.unwrap_or(0.0)),
            ("turn", Value::Quat(by)) => animator.rotate_bone(bone, Quat::from_array(**by)),
            ("look", _) => place().into_iter().for_each(|place| animator.look_at(bone, place, share.unwrap_or(1.0))),
            ("reach", _) => place().into_iter().for_each(|place| animator.ik_to(bone, place, share.unwrap_or(1.0))),
            ("release", _) => animator.release_bone(bone),
            _ => {}
        }
    }
    Ok(())
}

fn rig_of(world: &World, entity: EntityId) -> Option<&Arc<crate::render3d::nanite::mesh3d::rig::Rig>> {
    let mesh = world.get::<Mesh3D>(entity)?;
    world.resources.get::<Rigs3D>()?.get(&mesh.asset)
}

/// Shows the ordered shape keys and their current effective weights to a script.
pub(super) fn show_shapes(
    heap: &mut Heap, view: Handle<Object>, world: &World, entity: EntityId, animator: &Animator3D,
) -> Result<(), Trap> {
    let Some(rig) = rig_of(world, entity).filter(|rig| !rig.morphs.is_empty()) else {
        for field in ["shape_names", "shape_weights"] {
            if matches!(heap.object(view)?.get(field), Some(Value::List(list)) if !heap.list(*list)?.is_empty()) {
                let empty = heap.alloc_list()?;
                heap.set_field(view, field, Value::List(empty))?;
            }
        }
        return Ok(());
    };

    let names = heap.object(view)?.get("shape_names").and_then(|value| match value {
        Value::List(list) => Some(*list),
        _ => None,
    });
    let same = |items: &[Value]| {
        items.len() == rig.morphs.len() && items.iter().zip(&rig.morphs)
            .all(|(value, shape)| matches!(value, Value::Text(name) if name.as_str() == shape.name))
    };
    if !names.and_then(|list| heap.list(list).ok()).is_some_and(same) {
        let list = heap.alloc_list()?;
        for shape in &rig.morphs {
            heap.push(list, Value::Text(shape.name.as_str().into()))?;
        }
        heap.set_field(view, "shape_names", Value::List(list))?;
    }

    let mut pose = ShapePose::default();
    animator.shape_pose(rig, 1.0, world.get::<ShapeOverrides3D>(entity), &mut pose);
    let old = heap.object(view)?.get("shape_weights").and_then(|value| match value {
        Value::List(list) => Some(*list),
        _ => None,
    });
    if let Some(list) = old.filter(|list| heap.list(*list).is_ok_and(|items| items.len() == pose.weights.len())) {
        for (at, weight) in pose.weights.into_iter().enumerate() {
            if heap.list(list)?.get(at).and_then(read_f32) != Some(weight) {
                heap.list_set(list, at, Value::F32(weight))?;
            }
        }
    } else {
        let list = heap.alloc_list()?;
        for weight in pose.weights {
            heap.push(list, Value::F32(weight))?;
        }
        heap.set_field(view, "shape_weights", Value::List(list))?;
    }
    Ok(())
}

/// Applies shape weight overrides in the order requested during the tick.
fn move_shapes(heap: &mut Heap, view: Handle<Object>, world: &mut World, entity: EntityId) -> Result<(), Trap> {
    let mut last = heap.object(view)?.get("_shapes").cloned().unwrap_or(Value::Null);
    if !matches!(last, Value::Object(_)) {
        return Ok(());
    }
    let mut asked = Vec::new();
    while let Value::Object(one) = last {
        let fields = heap.object(one)?;
        if let Some(Value::Text(name)) = fields.get("name") {
            match fields.get("weight") {
                Some(Value::Null) => asked.push((name.as_str().to_owned(), None)),
                Some(weight) => {
                    if let Some(weight) = read_f32(weight) {
                        asked.push((name.as_str().to_owned(), Some(weight)));
                    }
                }
                None => {}
            }
        }
        last = fields.get("before").cloned().unwrap_or(Value::Null);
    }
    heap.set_field(view, "_shapes", Value::Null)?;
    let Some(rig) = rig_of(world, entity).cloned() else {
        for (name, _) in asked {
            horizon_core::log_warning!("shape key {name:?} is unavailable because this model has no loaded rig");
        }
        return Ok(());
    };
    let mut overrides = world.get::<ShapeOverrides3D>(entity).cloned().unwrap_or_default();
    for (name, weight) in asked.into_iter().rev() {
        if let Err(error) = overrides.set(&rig, &name, weight) {
            horizon_core::log_warning!("{error}");
        }
    }
    if let Some(there) = world.get_mut::<ShapeOverrides3D>(entity) {
        *there = overrides;
    } else if !overrides.is_empty() {
        let _ = world.add(entity, overrides);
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
    move_shapes(heap, view, world, entity)?;
    let fields = heap.object(view)?;
    let asked = match fields.get("_asked") {
        Some(Value::Object(asked)) => {
            let asked = heap.object(*asked)?;
            let clip = match asked.get("clip") {
                Some(Value::Text(clip)) => clip.as_str().to_owned(),
                _ => return Err(Trap::ExpectedReference),
            };
            let fade = asked.get("fade").and_then(seconds).filter(|fade| *fade > 0.0).unwrap_or(0.0);
            Some((clip, fade, matches!(asked.get("sync"), Some(Value::Bool(true)))))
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

/// Tells physics and `sounds` what a script asked of one component since the last time.
pub(super) fn carry_out(
    kind: Kind3D,
    heap: &mut Heap,
    view: Handle<Object>,
    world: &mut World,
    entity: EntityId,
    sounds: &mut Sounds,
) -> Result<(), Trap> {
    let (field, nothing) = match kind {
        Kind3D::Character => ("_leave", Value::Bool(false)),
        Kind3D::Rigid | Kind3D::Ragdoll => ("_pushes", Value::Null),
        Kind3D::Breakable => ("_shatters", Value::Null),
        Kind3D::Particles => ("_burst", Value::Null),
        Kind3D::Audio => return sounds.take_from(heap, view, entity),
        // What is asked of the last three of these comes over lists of their own, see `host/navigation.rs` and `host/locomotion.rs`.
        Kind3D::Animator | Kind3D::Environment | Kind3D::Ground | Kind3D::Camera | Kind3D::Path => return Ok(()),
        Kind3D::NavMeshAgent | Kind3D::NavMesh | Kind3D::Locomotion => return Ok(()),
        // See `host/outfits.rs`.
        Kind3D::Outfit => return Ok(()),
    };
    let asked = match heap.object(view)?.get(field) {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(()),
        Some(asked) => asked.clone(),
    };
    heap.set_field(view, field, nothing)?;
    match (kind, asked) {
        (Kind3D::Character, Value::Bool(true)) => {
            world.resources.get_or_default::<Physics3D>().leave_floor(entity);
        }
        (Kind3D::Particles, count) => {
            if let (Some(count), Some(emitter)) = (read_f32(&count), world.get_mut::<ParticleEmitter3D>(entity)) {
                emitter.burst(count.clamp(0.0, MOST_PARTICLES) as u32);
            }
        }
        (Kind3D::Breakable, mut last) => {
            let mut blows = Vec::new();
            while let Value::Object(blow) = last {
                let fields = heap.object(blow)?;
                let given = |name: &str| fields.get(name).filter(|value| !matches!(value, Value::Null));
                let at = given("at").map(|at| read_vec3(heap, at).filter(|at| at.is_finite()));
                let impulse = given("impulse").map(|impulse| read_f32(impulse).filter(|impulse| impulse.is_finite()));
                // One with a place or a strength that is no number does nothing. Without either the middle and all of it are meant.
                if at != Some(None) && impulse != Some(None) {
                    blows.push((at.flatten(), impulse.flatten()));
                }
                last = fields.get("before").cloned().unwrap_or(Value::Null);
            }
            let physics = world.resources.get_or_default::<Physics3D>();
            blows.into_iter().rev().for_each(|(at, impulse)| physics.shatter(entity, at, impulse));
        }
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
                    pushes.for_each(|(impulse, at)| ragdoll.apply_impulse(impulse, at));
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
