//! A thing that is broken on trial, in a small world of its own with a floor. The scene it comes from stays as it is.

use super::apart::meets;
use super::*;
use crate::assets3d::{CookService, CookState, CookTicket, MeshSource};
use crate::components3d::{BlockMesh3D, FloorPlan3D, Material3D, Opening3D, Path3D, PrototypeBlock3D};
use crate::physics3d::{BodyKind3D, Collider3D, ColliderShape3D, RigidBody3D};
use crate::render3d::nanite::CookOptions;
use crate::scene::{Entity, Spatial, Transform3D};

/// Seconds in one step.
const STEP: f32 = 1.0 / 60.0;
/// What hits it is a ball of so many metres across half, which starts so far away and is gone after so many seconds.
const BALL: f32 = 0.12;
const AWAY: f32 = 0.3;
const BALL_STAYS: f32 = 1.0;
/// It is over once nothing has moved for so many seconds, and at the latest after so many.
const CALM: f32 = 0.5;
const LONGEST: f32 = 30.0;
/// How far from the side an explosion is that nobody has given a place, in metres.
const BESIDE: f32 = 0.5;
/// Metres of the floor to each side, and how thick it is.
const FLOOR: Vec3 = Vec3::new(400.0, 1.0, 400.0);

/// What happens to the thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cause3D {
    /// A ball hits it with an impulse in newton seconds. Without a direction it comes from the side that is the widest, and
    /// without a place in the world it goes for the middle.
    Hit { at: Option<Vec3>, direction: Option<Vec3>, impulse: f32 },
    /// It falls from so many metres above the floor.
    Drop { height: f32 },
    /// The same as [`Physics3D::explode`]. Without a place it is half a metre in front of the side that is the widest.
    Blast { at: Option<Vec3>, radius: f32, impulse: f32 },
}

/// A copy of something with a [`Breakable3D`], and what comes of it when it is hit or dropped.
pub struct Trial3D {
    world: World,
    thing: EntityId,
    cause: Cause3D,
    /// Where the blow lands and where it goes, once that is known.
    blow: Option<(Vec3, Vec3)>,
    start: Affine3A,
    scale: Vec3,
    model: Option<AssetPath>,
    ticket: Option<CookTicket>,
    ball: Option<EntityId>,
    began: bool,
    ticks: u32,
    calm: f32,
}

fn copy<T: Component + Clone>(from: &Entity, world: &mut World, to: EntityId) {
    for component in from.enabled_components::<T>() {
        world.add(to, component.clone());
    }
}

/// Prototype blocks that cut or join the shape, stairs, and openings in its walls.
fn copy_shape_parts(from: &World, id: EntityId, world: &mut World, to: EntityId) {
    for child in from.children_of(id).unwrap_or_default() {
        let Some(entity) = from.entity(*child).filter(|entity| {
            from.hierarchy_enabled(*child) && (entity.get::<PrototypeBlock3D>().is_some() || entity.get::<Opening3D>().is_some())
        }) else { continue };
        let Ok(new) = world.spawn_child(to, entity.name.clone()) else { continue };
        world.set_spatial(new, entity.spatial());
        copy::<PrototypeBlock3D>(entity, world, new);
        copy::<Opening3D>(entity, world, new);
        copy_shape_parts(from, *child, world, new);
    }
}

impl Trial3D {
    /// `None` for something without a [`Breakable3D`] or without a place in 3D. What somebody [looks at](Pieces3D::look_at)
    /// breaks into the chunks that they see, also when others are baked.
    pub fn new(from: &World, id: EntityId, cause: Cause3D) -> Option<Self> {
        let entity = from.entity(id)?;
        let pose = world_pose(from, id)?;
        let mut breaks = entity.get::<Breakable3D>()?.clone();
        breaks.broken = None;
        if Pieces3D::looked_at(from) == Some(id) {
            breaks.baked = AssetPath::default();
        }
        let mut world = World::new();
        let thing = world.spawn(entity.name.clone());
        let raised = if let Cause3D::Drop { height } = cause { Vec3::Y * height.max(0.0) } else { Vec3::ZERO };
        world.set_spatial(thing, Spatial::D3(Transform3D { position: pose.position + raised, ..pose }));
        copy::<Mesh3D>(entity, &mut world, thing);
        copy::<PrototypeBlock3D>(entity, &mut world, thing);
        copy::<Material3D>(entity, &mut world, thing);
        copy::<BlockMesh3D>(entity, &mut world, thing);
        if entity.get::<FloorPlan3D>().is_some() {
            copy::<FloorPlan3D>(entity, &mut world, thing);
            copy::<Path3D>(entity, &mut world, thing);
        }
        copy_shape_parts(from, id, &mut world, thing);
        let generated = crate::components3d::building_recipe(&world, thing).is_some();
        let falls = matches!(cause, Cause3D::Drop { .. });
        let body = entity.get::<RigidBody3D>().cloned().or_else(|| falls.then(RigidBody3D::default));
        if let Some(mut body) = body {
            (body.velocity, body.angular_velocity) = (Vec3::ZERO, Vec3::ZERO);
            if falls {
                body.kind = BodyKind3D::Dynamic;
            }
            world.add(thing, body);
        }
        // It is alone here, so nothing has to be told apart by layers.
        let Collider3D { layer, mask, .. } = Collider3D::default();
        for collider in entity.enabled_components::<Collider3D>().filter(|collider| !collider.sensor) {
            // Whatever falls needs an inside.
            let shape = if falls && collider.shape == ColliderShape3D::Mesh { ColliderShape3D::Convex } else { collider.shape };
            world.add(thing, Collider3D { layer, mask, shape, ..collider.clone() });
        }
        if world.get::<Collider3D>(thing).is_none() && entity.get::<PrototypeBlock3D>().is_none() && !generated {
            world.add(thing, Collider3D { shape: ColliderShape3D::Convex, ..Default::default() });
        }
        world.add(thing, breaks);
        world.initialize_all();
        Some(Self {
            world,
            thing,
            cause,
            blow: None,
            start: Affine3A::from_scale_rotation_translation(pose.scale, pose.rotation, pose.position),
            scale: pose.scale,
            model: entity.get::<Mesh3D>().map(|mesh| mesh.asset.clone()).filter(|asset| !asset.is_empty()),
            ticket: None,
            ball: None,
            began: false,
            ticks: 0,
            calm: 0.0,
        })
    }

    /// Gets the chunks and the shape of the model from the cooker. Call it until it says `true`, which is at once if the same
    /// chunks were cut before. The reason if it can't be broken.
    pub fn provide(&mut self, cooks: &mut CookService) -> Result<bool, String> {
        if self.began {
            return Ok(true);
        }
        let mut waits = false;
        if let Some(model) = &self.model {
            let ticket = *self.ticket.get_or_insert_with(|| cooks.request(MeshSource::File(model.clone()), CookOptions::default()));
            match cooks.state(ticket) {
                Some(CookState::Ready(_)) => {}
                Some(CookState::Failed(why)) => return Err(why.to_string()),
                _ => waits = true,
            }
        }
        cooks.provide_collisions(&mut self.world);
        waits |= cooks.prepare_collisions(&self.world, false) > 0;
        let sides: Vec<[Vec3; 3]> = match self.fragments() {
            None => return Ok(false),
            Some(Err(why)) => return Err(why.to_owned()),
            Some(Ok(_)) if waits => return Ok(false),
            Some(Ok(fragments)) => {
                let place = |point: &Vec3| self.start.transform_point3(*point);
                let sides = |piece: &crate::physics3d::Fragment3D| {
                    let points: Vec<Vec3> = piece.points.iter().map(place).collect();
                    piece.triangles.iter().map(|corners| corners.map(|corner| points[corner as usize])).collect::<Vec<_>>()
                };
                fragments.pieces.iter().flat_map(sides).collect()
            }
        };
        if let Some(ticket) = self.ticket.take() {
            cooks.release(ticket);
        }
        self.begin(&sides);
        Ok(true)
    }

    /// Where a blow lands on these triangles, and where it goes.
    fn aim(sides: &[[Vec3; 3]], (low, high): (Vec3, Vec3), at: Option<Vec3>, direction: Option<Vec3>) -> (Vec3, Vec3) {
        let size = high - low;
        let widest = if size.x < size.z { Vec3::NEG_X } else { Vec3::NEG_Z };
        let direction = direction.and_then(Vec3::try_normalize).unwrap_or(widest);
        let at = at.unwrap_or_else(|| {
            let from = (low + high) * 0.5 - direction * (size.length() + 1.0);
            let far = sides.iter().filter_map(|corners| meets(from, direction, *corners)).fold(f32::INFINITY, f32::min);
            if far.is_finite() { from + direction * far } else { (low + high) * 0.5 - direction * (size * 0.5).dot(direction.abs()) }
        });
        (at, direction)
    }

    fn begin(&mut self, sides: &[[Vec3; 3]]) {
        self.began = true;
        let empty = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let (low, high) = sides.iter().flatten().fold(empty, |(low, high), point| (low.min(*point), high.max(*point)));
        let span = if low.is_finite() { (low, high) } else { (Vec3::from(self.start.translation), Vec3::from(self.start.translation)) };
        let middle = Vec3::new(self.start.translation.x, span.0.y - FLOOR.y * 0.5, self.start.translation.z);
        let floor = self.world.spawn("Floor");
        self.world.set_spatial(floor, Spatial::D3(Transform3D { position: middle, ..Default::default() }));
        self.world.add(floor, Collider3D { shape: ColliderShape3D::Box, size: FLOOR, ..Default::default() });
        if let Cause3D::Blast { at, .. } = self.cause {
            let (surface, direction) = Self::aim(sides, span, None, None);
            self.blow = Some((at.unwrap_or(surface - direction * BESIDE), direction));
        }
        if let Cause3D::Hit { at, direction, impulse } = self.cause {
            let (at, direction) = Self::aim(sides, span, at, direction);
            self.blow = Some((at, direction));
            // A hard blow comes from something that is both heavier and faster.
            let mass = impulse.max(0.01).sqrt();
            let ball = self.world.spawn("Ball");
            let position = at - direction * (BALL + AWAY);
            self.world.set_spatial(ball, Spatial::D3(Transform3D { position, ..Default::default() }));
            let velocity = direction * (impulse.max(0.0) / mass);
            let body = RigidBody3D { mass: Some(mass), velocity, gravity_scale: 0.0, continuous: true, ..Default::default() };
            self.world.add(ball, body);
            self.world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: BALL, ..Default::default() });
            self.ball = Some(ball);
        }
        self.world.initialize_all();
    }

    /// Goes on by one sixtieth of a second. Nothing happens before [`provide`](Self::provide) has said `true`.
    pub fn step(&mut self) {
        if !self.began || self.is_over() {
            return;
        }
        // Physics has to know the thing before something explodes beside it.
        if self.ticks == 2
            && let (Cause3D::Blast { radius, impulse, .. }, Some((at, _))) = (self.cause, self.blow)
        {
            self.world.resources.get_or_default::<Physics3D>().explode(at, radius, impulse);
        }
        if self.seconds() > BALL_STAYS
            && let Some(ball) = self.ball.take()
        {
            self.world.destroy(ball);
        }
        let before = world_pose(&self.world, self.thing);
        self.world.fixed_update(STEP);
        self.ticks += 1;
        let still = self.ball.is_none() && self.moving() == 0 && before == world_pose(&self.world, self.thing);
        self.calm = if still && self.ticks > 4 { self.calm + STEP } else { 0.0 };
    }

    /// Goes on until nothing moves any more, for whoever only wants to know how it ends. `goes_on` is asked before each step.
    pub fn run(&mut self, mut goes_on: impl FnMut() -> bool) {
        while self.began && !self.is_over() && goes_on() {
            self.step();
        }
    }

    /// Whether everything has come to rest, or it has gone on for 30 seconds.
    pub fn is_over(&self) -> bool {
        self.began && (self.calm >= CALM || self.seconds() >= LONGEST)
    }

    /// How long it has gone on.
    pub fn seconds(&self) -> f32 {
        self.ticks as f32 * STEP
    }

    /// Where the blow or the explosion is and where it goes, once the chunks are there.
    pub fn blow(&self) -> Option<(Vec3, Vec3)> {
        self.blow
    }

    /// How much of it has come loose, from 0 to 1.
    pub fn broken(&self) -> f32 {
        self.breaks().map_or(0.0, Breakable3D::broken)
    }

    /// How many chunks there are, and 0 while they are being cut.
    pub fn chunks(&self) -> usize {
        self.fragments().and_then(Result::ok).map_or(0, |fragments| fragments.pieces.len())
    }

    /// How many chunks moved in the last step.
    pub fn moving(&self) -> usize {
        let broken = self.breaks().and_then(|breaks| breaks.broken.as_ref());
        broken.map_or(0, |broken| broken.now.iter().zip(&broken.before).filter(|(now, before)| now != before).count())
    }

    /// Where the space of the whole thing is now for each of its chunks, in the world.
    pub fn places(&self) -> Vec<PiecePlace3D> {
        if let Some(broken) = self.breaks().and_then(|breaks| breaks.broken.as_ref()) {
            return broken.now.clone();
        }
        let whole = world_pose(&self.world, self.thing);
        let whole = whole.map(|pose| PiecePlace3D { position: pose.position, rotation: pose.rotation, size: 1.0 });
        whole.map_or(vec![], |whole| vec![whole; self.chunks()])
    }

    /// The same as [`bake_rubble`](crate::assets3d::bake_rubble) wants it: seen from the thing as it stands in the scene, and
    /// nothing for a chunk that is gone or about to go.
    pub fn rubble(&self) -> Vec<Option<Affine3A>> {
        let back = self.start.inverse();
        let place = |at: PiecePlace3D| {
            (at.size >= 1.0).then(|| back * Affine3A::from_scale_rotation_translation(self.scale, at.rotation, at.position))
        };
        self.places().into_iter().map(place).collect()
    }

    fn breaks(&self) -> Option<&Breakable3D> {
        self.world.get(self.thing)
    }

    fn fragments(&self) -> Option<Result<&Fragments3D, &str>> {
        self.world.resources.get::<Pieces3D>()?.fragments(self.thing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::PathCorners3D;

    #[test]
    fn breaking_a_floor_plan_on_trial_keeps_its_wall_openings() {
        let mut world = World::new();
        let house = world.spawn("House");
        world.set_spatial(house, Spatial::D3(Transform3D::default()));
        world.add(house, FloorPlan3D::default());
        world.add(house, Path3D {
            points: vec![Vec3::ZERO, Vec3::X * 6.0, Vec3::new(6.0, 0.0, 5.0), Vec3::Z * 5.0],
            closed: true,
            corners: PathCorners3D::Sharp,
            ..Default::default()
        });
        world.add(house, Breakable3D::default());
        let door = world.spawn_child(house, "Door").unwrap();
        world.add(door, Opening3D { along: 2.5, ..Default::default() });
        world.initialize_all();

        let trial = Trial3D::new(&world, house, Cause3D::Drop { height: 1.0 }).unwrap();
        let original = crate::components3d::building_recipe(&world, house).unwrap();
        let copied = crate::components3d::building_recipe(&trial.world, trial.thing).unwrap();
        assert_eq!(copied, original);
        assert!(world.get::<Opening3D>(door).is_some());
    }
}
