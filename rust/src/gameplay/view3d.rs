//! The pose of a 3D entity as scripts see it: `transform` with everything, `pose` under the names 2D scripts
//! use, and `position`, `world_position`, `rotation` and `scale` for short.

use std::rc::Rc;

use glam::{Quat, Vec3};
use hidl_runtime::{Handle, Heap, Object, Trap, Value, vm::closed::close};
use hidl_std::spatial;
use horizon_scene::{EntityId, Transform3D, World};

use super::host::{Shelter, peek, put, read_f32};

/// Where the fields sit in the objects, as last seen, see [`peek`].
#[derive(Clone, Copy, Default)]
struct Slots {
    position: usize,
    world_position: usize,
    rotation: usize,
    scale: usize,
    pose: [usize; 3],
    transform: [usize; 8],
}

#[derive(Clone, Copy)]
struct Shown {
    local: Transform3D,
    /// Pitch, yaw and roll in degrees. The ones a script wrote, for as long as they mean `local.rotation`.
    euler: Vec3,
    world_position: Vec3,
    /// Forward, right and up.
    axes: [[f32; 3]; 3],
}

/// Parts of a pose, such as those a script changed.
#[derive(Clone, Copy, Default)]
struct Changed {
    position: bool,
    rotation: bool,
    scale: bool,
    world_position: bool,
}

/// What came of [`View3D::write_back`].
pub(super) struct Wrote {
    pub moved: bool,
    /// Whether every name of the pose has a vector now, and none a list, which can change without the object.
    pub plain: bool,
}

impl Changed {
    const ALL: Self = Self { position: true, rotation: true, scale: true, world_position: true };

    fn any(&self) -> bool {
        self.position || self.rotation || self.scale || self.world_position
    }
}

/// The last two values shown of a kind that scripts share by reference. The heap holds the newer one, so the older
/// one is free to be written over, unless a script kept it. An entity that moves in every tick needs no memory.
#[derive(Clone, Default)]
struct Shared<T>([Option<Rc<T>>; 2]);

impl<T> Shared<T> {
    fn next(&mut self, now: T) -> Rc<T> {
        let [newer, older] = &mut self.0;
        match older.as_mut().and_then(Rc::get_mut) {
            Some(free) => *free = now,
            None => *older = Some(Rc::new(now)),
        }
        std::mem::swap(newer, older);
        newer.clone().expect("it was just put there")
    }
}

#[derive(Clone)]
pub(super) struct View3D {
    /// The entity's view, its `pose` and its `transform`.
    view: Handle<Object>,
    pose: Handle<Object>,
    transform: Handle<Object>,
    slots: Slots,
    orientation: Shared<[f32; 4]>,
    matrix: Shared<[f32; 16]>,
    /// `None` until the first refresh.
    shown: Option<Shown>,
}

impl View3D {
    /// Adds what a 3D entity has to its view. `pose` is there already.
    pub fn new(heap: &mut Heap, view: Handle<Object>, pose: Handle<Object>) -> Result<Self, Trap> {
        let transform = heap.alloc_object()?;
        close(heap, transform, "Transform3D")?;
        heap.set_field(view, "transform", Value::Object(transform))?;
        Ok(Self {
            view,
            pose,
            transform,
            slots: Slots::default(),
            orientation: Shared::default(),
            matrix: Shared::default(),
            shown: None,
        })
    }

    pub fn transform(&self) -> Handle<Object> {
        self.transform
    }

    /// Whether scripts were last shown this pose.
    pub fn shows(&self, local: Transform3D, world_position: Vec3) -> bool {
        self.shown.is_some_and(|was| {
            same_vec(was.local.position, local.position)
                && same_quat(was.local.rotation, local.rotation)
                && same_vec(was.local.scale, local.scale)
                && same_vec(was.world_position, world_position)
        })
    }

    /// Shows a script where the entity is now. One that did not move costs a comparison.
    pub fn refresh(&mut self, heap: &mut Heap, local: Transform3D, world_position: Vec3) -> Result<(), Trap> {
        let Some(was) = self.shown else {
            let euler = spatial::quat_to_euler(local.rotation.to_array()).into();
            let axes = axes_of(local.rotation);
            return self.show(heap, Shown { local, euler, world_position, axes }, Changed::ALL);
        };
        let parts = Changed {
            position: !same_vec(was.local.position, local.position),
            rotation: !same_quat(was.local.rotation, local.rotation),
            scale: !same_vec(was.local.scale, local.scale),
            world_position: !same_vec(was.world_position, world_position),
        };
        let mut now = Shown { local, world_position, ..was };
        if parts.rotation {
            now.euler = spatial::quat_to_euler(local.rotation.to_array()).into();
            now.axes = axes_of(local.rotation);
        }
        self.show(heap, now, parts)
    }

    /// Writes these `parts` of a pose under each of their names. The objects hold the others.
    fn show(&mut self, heap: &mut Heap, now: Shown, parts: Changed) -> Result<(), Trap> {
        self.shown = Some(now);
        let Self { view, pose, transform, slots, .. } = self;
        let (view, pose, transform) = (*view, *pose, *transform);
        let [place, turn, orientation, size, forward, right, up, matrix] = &mut slots.transform;
        if parts.position {
            let v = vec3(now.local.position);
            put(heap, transform, place, "position", v.clone())?;
            put(heap, pose, &mut slots.pose[0], "position", v.clone())?;
            put(heap, view, &mut slots.position, "position", v)?;
        }
        if parts.rotation {
            let q = now.local.rotation.to_array();
            let v = vec3(now.euler);
            put(heap, transform, turn, "rotation", v.clone())?;
            put(heap, pose, &mut slots.pose[1], "rotation", v.clone())?;
            put(heap, view, &mut slots.rotation, "rotation", v)?;
            put(heap, transform, orientation, "orientation", Value::Quat(self.orientation.next(q)))?;
            for ((slot, name), axis) in [(forward, "forward"), (right, "right"), (up, "up")].into_iter().zip(now.axes) {
                put(heap, transform, slot, name, Value::Vec3(axis))?;
            }
        }
        if parts.scale {
            let v = vec3(now.local.scale);
            put(heap, transform, size, "scale", v.clone())?;
            put(heap, pose, &mut slots.pose[2], "scale", v.clone())?;
            put(heap, view, &mut slots.scale, "scale", v)?;
        }
        if parts.position || parts.rotation || parts.scale {
            let Transform3D { position, rotation, scale } = now.local;
            let m = spatial::mat4_trs(position.into(), rotation.to_array(), scale.into());
            put(heap, transform, matrix, "matrix", Value::Mat4(self.matrix.next(m)))?;
        }
        if parts.world_position {
            put(heap, view, &mut slots.world_position, "world_position", vec3(now.world_position))?;
        }
        Ok(())
    }

    /// Moves the entity to where a script put it. Each axis counts that was set under any of the names of one thing. Where
    /// it was set under two, the longest wins: `transform` before `pose` before the short ones. And `orientation` wins
    /// before `rotation`. An error is what is wrong with where
    /// it was put.
    pub fn write_back(&mut self, heap: &mut Heap, world: &mut World, id: EntityId) -> Result<Wrote, String> {
        let Some(was) = self.shown else { return Ok(Wrote { moved: false, plain: false }) };
        let (now, changed, mut parts) = self.read(heap, was);
        if !changed.any() {
            return Ok(Wrote { moved: false, plain: !parts.any() });
        }
        let mut shown = now;
        if !(now.local.matrix().is_finite() && now.world_position.is_finite()) {
            // What the entity has is shown again, under every name.
            let _ = self.show(heap, was, Changed::ALL);
            return Err("a script gave it a pose that is not a number".into());
        }
        let parent = world.parent_of(id).flatten();
        if changed.world_position {
            let into = parent.and_then(|parent| world.world_matrix(parent)).map(|matrix| matrix.inverse());
            shown.local.position = match into {
                Some(into) if into.is_finite() => {
                    into.transform_point3(now.world_position - on_the_arm(world, id))
                }
                Some(_) => shown.local.position,
                None => now.world_position,
            };
        }
        if let Some(own) = world.entity_mut(id).and_then(|entity| entity.transform3d_mut()) {
            *own = shown.local;
        }
        shown.world_position = world_position(world, id, shown.local);
        parts.position |= !same_vec(shown.local.position, was.local.position);
        parts.world_position |= !same_vec(shown.world_position, was.world_position);
        if changed.rotation {
            shown.axes = axes_of(shown.local.rotation);
        }
        let plain = self.show(heap, shown, parts).is_ok();
        Ok(Wrote { moved: true, plain })
    }

    /// The pose a script left, what it changed of it, and which parts the objects do not hold as they were shown
    /// under each of their names.
    fn read(&mut self, heap: &Heap, was: Shown) -> (Shown, Changed, Changed) {
        let mut now = was;
        let mut changed = Changed::default();
        let (Ok(view), Ok(pose), Ok(transform)) =
            (heap.object(self.view), heap.object(self.pose), heap.object(self.transform))
        else {
            return (now, changed, changed);
        };
        let slots = &mut self.slots;
        let [place, turn, orientation, size, forward, right, up, _] = &mut slots.transform;
        // `was` with each axis that has another value under one of these names, the first of them first, unless there is
        // none, and whether all of them have just that one.
        let look = |names: [Option<&Value>; 3], was: Vec3| {
            let is = |v: &Option<&Value>| matches!(v, Some(Value::Vec3(v)) if same_vec(Vec3::from_array(*v), was));
            if names.iter().all(is) {
                return (None, true);
            }
            let mut now = was;
            for read in names.into_iter().rev().flatten().filter_map(|v| read_vec3(heap, v)) {
                now = Vec3::from_array(std::array::from_fn(|axis| {
                    if read[axis].to_bits() == was[axis].to_bits() { now[axis] } else { read[axis] }
                }));
            }
            (Some(now).filter(|now| !same_vec(*now, was)), false)
        };
        let position = [
            peek(transform, place, "position"),
            peek(pose, &mut slots.pose[0], "position"),
            peek(view, &mut slots.position, "position"),
        ];
        let (position, same_position) = look(position, was.local.position);
        if let Some(position) = position {
            now.local.position = position;
            changed.position = true;
        }
        let turned = peek(transform, orientation, "orientation");
        let same_turn = matches!(turned, Some(Value::Quat(q)) if same_quat(Quat::from_array(**q), was.local.rotation));
        let euler = [
            peek(transform, turn, "rotation"),
            peek(pose, &mut slots.pose[1], "rotation"),
            peek(view, &mut slots.rotation, "rotation"),
        ];
        let (euler, same_euler) = look(euler, was.euler);
        if let Some(Value::Quat(q)) = turned
            && !same_turn
        {
            let q = spatial::quat_normalize(**q);
            now.local.rotation = Quat::from_array(q);
            now.euler = spatial::quat_to_euler(q).into();
            changed.rotation = true;
        } else if let Some(euler) = euler {
            now.euler = euler;
            now.local.rotation = Quat::from_array(spatial::quat_from_euler(euler.into()));
            changed.rotation = true;
        }
        let scale = [
            peek(transform, size, "scale"),
            peek(pose, &mut slots.pose[2], "scale"),
            peek(view, &mut slots.scale, "scale"),
        ];
        let (scale, same_scale) = look(scale, was.local.scale);
        if let Some(scale) = scale {
            now.local.scale = scale;
            changed.scale = true;
        }
        let world_position = peek(view, &mut slots.world_position, "world_position");
        let (world_position, same_world_position) = look([world_position; 3], was.world_position);
        if let Some(position) = world_position {
            now.world_position = position;
            changed.world_position = true;
        }
        let axes = [(forward, "forward"), (right, "right"), (up, "up")].into_iter().zip(was.axes);
        let mut axes = axes.map(|((slot, name), was)| {
            matches!(peek(transform, slot, name), Some(Value::Vec3(v)) if same_vec((*v).into(), was.into()))
        });
        let parts = Changed {
            position: !same_position,
            rotation: !(same_turn && same_euler && axes.all(|same| same)),
            scale: !same_scale,
            world_position: !same_world_position,
        };
        (now, changed, parts)
    }
}

/// Where an entity that is turned like this has its front, its right and its top.
fn axes_of(rotation: Quat) -> [[f32; 3]; 3] {
    let q = rotation.to_array();
    [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|axis| spatial::quat_rotate(q, axis))
}

/// Where `id`, whose own pose is `local`, is in the world. A camera on a spring arm is at its end, from where the
/// picture is seen.
pub(super) fn world_position(world: &World, id: EntityId, local: Transform3D) -> Vec3 {
    match world.parent_of(id).flatten() {
        Some(_) => world.world_matrix(id).map_or(local.position, |matrix| matrix.translation) + on_the_arm(world, id),
        None => local.position,
    }
}

/// [`world_position`] of an entity in 3D below this one.
pub(super) fn world_position_below(
    world: &World,
    id: EntityId,
    local: Transform3D,
    above: Option<Shelter>,
) -> Vec3 {
    let position = match above {
        None => local.position,
        Some(above) => {
            let behind = if above.arm { on_the_arm(world, id) } else { Vec3::ZERO };
            above.matrix.map_or(local.position, |matrix| matrix.transform_point3(local.position)) + behind
        }
    };
    debug_assert!(same_vec(position, world_position(world, id, local)), "{position} is not where the world has it");
    position
}

fn on_the_arm(world: &World, id: EntityId) -> Vec3 {
    #[cfg(feature = "nanite")]
    if crate::components3d::hangs_on_an_arm(world, id) {
        return crate::components3d::behind_the_pivot(world, id, 1.0);
    }
    let _ = (world, id);
    Vec3::ZERO
}

pub(super) fn vec3(v: Vec3) -> Value {
    Value::Vec3(v.to_array())
}

pub(super) fn read_vec3(heap: &Heap, v: &Value) -> Option<Vec3> {
    match v {
        Value::Vec3(v) => Some(Vec3::from_array(*v)),
        Value::Tuple(h) | Value::List(h) => match heap.list(*h).ok()? {
            [x, y, z] => Some(Vec3::new(read_f32(x)?, read_f32(y)?, read_f32(z)?)),
            _ => None,
        },
        _ => None,
    }
}

fn same_vec(a: Vec3, b: Vec3) -> bool {
    a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits)
}

fn same_quat(a: Quat, b: Quat) -> bool {
    a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits)
}
