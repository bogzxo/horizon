//! The pose of a 3D entity as scripts see it: `transform` with everything, `pose` under the names 2D scripts
//! use, and `position`, `world_position`, `rotation` and `scale` for short.

use std::rc::Rc;

use glam::{Quat, Vec3};
use hidl_runtime::{Handle, Heap, Object, Trap, Value};
use hidl_std::spatial;
use horizon_scene::{EntityId, Transform3D, World};

use super::host::{peek, put, read_f32};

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
}

/// What a script changed of a pose.
#[derive(Default)]
struct Changed {
    position: bool,
    rotation: bool,
    scale: bool,
    world_position: bool,
}

impl Changed {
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
        let was = self.shown;
        let rotation = was.is_none_or(|was| !same_quat(was.local.rotation, local.rotation));
        let euler = match was {
            Some(was) if !rotation => was.euler,
            _ => spatial::quat_to_euler(local.rotation.to_array()).into(),
        };
        self.show(heap, Shown { local, euler, world_position })
    }

    fn show(&mut self, heap: &mut Heap, now: Shown) -> Result<(), Trap> {
        let was = self.shown.replace(now);
        let Self { view, pose, transform, slots, .. } = self;
        let (view, pose, transform) = (*view, *pose, *transform);
        let changed = |same: fn(&Shown, &Shown) -> bool| was.as_ref().is_none_or(|was| !same(was, &now));
        let position = changed(|a, b| same_vec(a.local.position, b.local.position));
        let rotation = changed(|a, b| same_quat(a.local.rotation, b.local.rotation) && same_vec(a.euler, b.euler));
        let scale = changed(|a, b| same_vec(a.local.scale, b.local.scale));
        let [at, turn, orientation, size, forward, right, up, matrix] = &mut slots.transform;
        if position {
            let v = vec3(now.local.position);
            put(heap, transform, at, "at", v.clone())?;
            put(heap, pose, &mut slots.pose[0], "at", v.clone())?;
            put(heap, view, &mut slots.position, "position", v)?;
        }
        if rotation {
            let q = now.local.rotation.to_array();
            let v = vec3(now.euler);
            put(heap, transform, turn, "rotation", v.clone())?;
            put(heap, pose, &mut slots.pose[1], "rotation", v.clone())?;
            put(heap, view, &mut slots.rotation, "rotation", v)?;
            put(heap, transform, orientation, "orientation", Value::Quat(self.orientation.next(q)))?;
            put(heap, transform, forward, "forward", Value::Vec3(spatial::quat_rotate(q, [0.0, 0.0, -1.0])))?;
            put(heap, transform, right, "right", Value::Vec3(spatial::quat_rotate(q, [1.0, 0.0, 0.0])))?;
            put(heap, transform, up, "up", Value::Vec3(spatial::quat_rotate(q, [0.0, 1.0, 0.0])))?;
        }
        if scale {
            let v = vec3(now.local.scale);
            put(heap, transform, size, "scale", v.clone())?;
            put(heap, pose, &mut slots.pose[2], "scale", v.clone())?;
            put(heap, view, &mut slots.scale, "scale", v)?;
        }
        if position || rotation || scale {
            let Transform3D { position, rotation, scale } = now.local;
            let m = spatial::mat4_trs(position.into(), rotation.to_array(), scale.into());
            put(heap, transform, matrix, "matrix", Value::Mat4(self.matrix.next(m)))?;
        }
        if changed(|a, b| same_vec(a.world_position, b.world_position)) {
            put(heap, view, &mut slots.world_position, "world_position", vec3(now.world_position))?;
        }
        Ok(())
    }

    /// Moves the entity to where a script put it. Of the names of one thing the longest wins: `transform`
    /// before `pose` before the short ones, and `orientation` before `rotation`. Returns whether it moved, or
    /// what is wrong with where it was put.
    pub fn write_back(&mut self, heap: &mut Heap, world: &mut World, id: EntityId) -> Result<bool, String> {
        let Some(was) = self.shown else { return Ok(false) };
        let (now, changed) = self.read(heap, was);
        if !changed.any() {
            return Ok(false);
        }
        let mut shown = now;
        if !(now.local.matrix().is_finite() && now.world_position.is_finite()) {
            // What the entity has is shown again, under every name.
            self.shown = None;
            let _ = self.show(heap, was);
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
        // `show` compares with what the objects hold, which is what the script left there.
        self.shown = None;
        let _ = self.show(heap, shown);
        Ok(true)
    }

    fn read(&mut self, heap: &Heap, was: Shown) -> (Shown, Changed) {
        let mut now = was;
        let mut changed = Changed::default();
        let (Ok(view), Ok(pose), Ok(transform)) =
            (heap.object(self.view), heap.object(self.pose), heap.object(self.transform))
        else {
            return (now, changed);
        };
        let slots = &mut self.slots;
        let differs = |value: Option<&Value>, was: Vec3| {
            value.and_then(|v| read_vec3(heap, v)).filter(|v| !same_vec(*v, was))
        };
        let [at, turn, orientation, size, ..] = &mut slots.transform;
        let position = differs(peek(transform, at, "at"), was.local.position)
            .or_else(|| differs(peek(pose, &mut slots.pose[0], "at"), was.local.position))
            .or_else(|| differs(peek(view, &mut slots.position, "position"), was.local.position));
        if let Some(position) = position {
            now.local.position = position;
            changed.position = true;
        }
        let turned = match peek(transform, orientation, "orientation") {
            Some(Value::Quat(q)) if !same_quat(Quat::from_array(**q), was.local.rotation) => Some(**q),
            _ => None,
        };
        if let Some(q) = turned {
            let q = spatial::quat_normalize(q);
            now.local.rotation = Quat::from_array(q);
            now.euler = spatial::quat_to_euler(q).into();
            changed.rotation = true;
        } else {
            let euler = differs(peek(transform, turn, "rotation"), was.euler)
                .or_else(|| differs(peek(pose, &mut slots.pose[1], "rotation"), was.euler))
                .or_else(|| differs(peek(view, &mut slots.rotation, "rotation"), was.euler));
            if let Some(euler) = euler {
                now.euler = euler;
                now.local.rotation = Quat::from_array(spatial::quat_from_euler(euler.into()));
                changed.rotation = true;
            }
        }
        let scale = differs(peek(transform, size, "scale"), was.local.scale)
            .or_else(|| differs(peek(pose, &mut slots.pose[2], "scale"), was.local.scale))
            .or_else(|| differs(peek(view, &mut slots.scale, "scale"), was.local.scale));
        if let Some(scale) = scale {
            now.local.scale = scale;
            changed.scale = true;
        }
        if let Some(position) =
            differs(peek(view, &mut slots.world_position, "world_position"), was.world_position)
        {
            now.world_position = position;
            changed.world_position = true;
        }
        (now, changed)
    }
}

/// Where `id`, whose own pose is `local`, is in the world. A camera on a spring arm is at its end, from where the
/// picture is seen.
pub(super) fn world_position(world: &World, id: EntityId, local: Transform3D) -> Vec3 {
    match world.parent_of(id).flatten() {
        Some(_) => world.world_matrix(id).map_or(local.position, |matrix| matrix.translation) + on_the_arm(world, id),
        None => local.position,
    }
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
