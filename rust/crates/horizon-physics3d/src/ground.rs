//! What stands still, for whatever grows or lies on it. It is looked at with many rays, so whoever does that asks
//! where something has changed since, and casts them again only there.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec3;
use horizon_scene::EntityId;
use rapier3d::geometry::{Collider, ColliderHandle, Ray};
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::shape::{Shape, TypedShape};
use rapier3d::pipeline::QueryFilter;

use crate::convert::{vec3, vector};
use crate::scaled::Scaled;
use crate::solver::{Kind, State, rapier};
use crate::{ALL_LAYERS, Hit3D, Physics3D};

/// More changes than that at once are a new scene, and there everything is looked at again.
const REMEMBERED: usize = 256;

/// One counter for all worlds, so that a world that was put back to a snapshot is never taken for the one before.
fn next() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Steps for which a platform has to stand until it counts as at rest.
const WAITS: u8 = 30;

/// What [`Physics3D::ground_triangles`] gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundWanted {
    /// The layers of the colliders.
    pub mask: u32,
    /// A solid is hollow. With a number above 0 it gets level layers inside, turned downwards and so many metres apart, so that
    /// whoever looks for room to stand finds none in there. A closed mesh stays hollow.
    pub spacing: f32,
    /// Whether bodies that are at rest count too: those that sleep, and platforms that stand. Only the colliders on the entity
    /// of the body, not those below it.
    pub lying: bool,
}

impl Default for GroundWanted {
    fn default() -> Self {
        Self { mask: ALL_LAYERS, spacing: 0.0, lying: false }
    }
}

/// How much somebody knows of [`Physics3D::walk_changes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalkSeen(u64, u64);

/// The boxes in which something that stands still came, went or changed.
pub struct GroundLog {
    /// Everything after this is known.
    since: u64,
    last: u64,
    /// The version it began with, and the one at the end of the last tick.
    began: u64,
    told: u64,
    boxes: VecDeque<(u64, Vec3, Vec3)>,
    /// Everything that changes at once is one box, from [`together`](State::together) on.
    all: Option<(Vec3, Vec3)>,
}

impl Default for GroundLog {
    fn default() -> Self {
        let now = next();
        Self { since: now, last: now, began: now, told: now, boxes: VecDeque::new(), all: None }
    }
}

impl GroundLog {
    pub fn note(&mut self, low: Vec3, high: Vec3) {
        self.last = next();
        if self.boxes.len() == REMEMBERED
            && let Some((gone, ..)) = self.boxes.pop_front()
        {
            self.since = gone;
        }
        self.boxes.push_back((self.last, low, high));
    }

    /// The boxes after `version`, `None` when it doesn't know all of them.
    fn after(&self, version: u64) -> Option<impl Iterator<Item = (Vec3, Vec3)> + '_> {
        let after = self.boxes.iter().filter(move |(at, ..)| *at > version);
        (version >= self.since).then(|| after.map(|(_, low, high)| (*low, *high)))
    }

    /// Whoever looks after each tick knows everything up to now.
    pub fn end_tick(&mut self) {
        self.told = self.last;
    }

    /// The boxes since the last tick, for a snapshot. Whoever looks after each tick hasn't seen them yet. `None` when there
    /// were more than it remembers.
    pub fn untold(&self) -> Option<Vec<(Vec3, Vec3)>> {
        let boxes = self.boxes.iter().filter(|(at, ..)| *at > self.told);
        (self.told >= self.since).then(|| boxes.map(|(_, low, high)| (*low, *high)).collect())
    }

    /// The log of a world that was put back to a snapshot, with what [`untold`](Self::untold) gave.
    pub fn again(untold: Option<Vec<(Vec3, Vec3)>>) -> Self {
        let mut log = Self::default();
        match untold {
            Some(boxes) => log.boxes.extend(boxes.into_iter().take(REMEMBERED).map(|(low, high)| (next(), low, high))),
            None => log.since = next(),
        }
        log.last = log.boxes.back().map_or(log.since, |(at, ..)| *at);
        log
    }
}

impl State {
    /// Call it before and after a change of the collider. `carried` is that of its [`Record`](crate::solver::Record).
    pub fn note_ground(&mut self, handle: ColliderHandle, carried: bool) {
        if carried {
            return;
        }
        let Some(collider) = self.sim.colliders.get(handle) else { return };
        if collider.parent().is_some() || collider.is_sensor() {
            return;
        }
        let around = collider.compute_aabb();
        let (low, high) = (vec3(around.mins), vec3(around.maxs));
        match &mut self.ground.all {
            Some((least, most)) => (*least, *most) = (least.min(low), most.max(high)),
            None => self.ground.note(low, high),
        }
    }

    /// Runs `change`, which may note many colliders of one thing, and notes them as one box. A wall that falls apart would
    /// make everything else forgotten otherwise.
    pub fn together<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        let is_outer = self.ground.all.is_none();
        if is_outer {
            self.ground.all = Some((Vec3::INFINITY, Vec3::NEG_INFINITY));
        }
        let out = change(self);
        if is_outer
            && let Some((low, high)) = self.ground.all.take()
            && low.cmple(high).all()
        {
            self.ground.note(low, high);
        }
        out
    }

    /// Notes which bodies have come to rest in this step, and which of them aren't at rest any more.
    pub fn note_lying(&mut self) {
        for id in &self.lively {
            let Some(record) = self.records.get_mut(id) else { continue };
            let Some(body) = record.body.and_then(|body| self.sim.bodies.get(body)) else { continue };
            let lies = match record.kind {
                Kind::Dynamic => body.is_sleeping(),
                // A platform that waits for a moment only is on its way.
                Kind::Kinematic => {
                    let moves = body.linvel() != Vector::ZERO || body.angvel() != Vector::ZERO;
                    record.moves = if moves { WAITS } else { record.moves.saturating_sub(1) };
                    record.moves == 0
                }
                Kind::Static | Kind::Character => false,
            };
            if lies == record.lies.is_some() {
                continue;
            }
            if let Some((low, high)) = record.lies.take() {
                self.laid.note(low, high);
            }
            let solid = record.colliders.iter().filter_map(|c| self.sim.colliders.get(c.handle?)).filter(|c| !c.is_sensor());
            if lies && let Some(around) = solid.map(Collider::compute_aabb).reduce(|a, b| a.merged(&b)) {
                let (low, high) = (vec3(around.mins), vec3(around.maxs));
                record.lies = Some((low, high));
                self.laid.note(low, high);
            }
        }
    }

    /// A body that was at rest in this box isn't there any more, or not as it was.
    pub fn note_risen(&mut self, lies: Option<(Vec3, Vec3)>) {
        if let Some((low, high)) = lies {
            self.laid.note(low, high);
        }
    }

    /// A body that is at rest.
    fn lies_still(&self, handle: ColliderHandle, collider: &Collider, mask: u32) -> bool {
        collider.parent().is_some()
            && !collider.is_sensor()
            && collider.collision_groups().memberships.bits() & mask != 0
            && self.owner(handle).and_then(|owner| self.records.get(&owner)).is_some_and(|record| record.lies.is_some())
    }

    /// No body, no character, nothing that goes along with one, such as its arms, and no sensor.
    fn stands_still(&self, handle: ColliderHandle, collider: &Collider, mask: u32) -> bool {
        let record = || self.records.get(&self.owner(handle)?);
        collider.parent().is_none()
            && !collider.is_sensor()
            && collider.collision_groups().memberships.bits() & mask != 0
            && !record().is_some_and(|record| record.carried)
    }
}

impl Physics3D {
    /// Changes whenever something that stands still comes, goes, moves or gets another shape.
    pub fn ground_version(&self) -> u64 {
        self.state().ground.last
    }

    /// The boxes in which that happened after `version`, lowest and highest corner. `None` when it is too long ago or was
    /// another world, and then everything may be different.
    pub fn ground_changes(&self, version: u64) -> Option<impl Iterator<Item = (Vec3, Vec3)> + '_> {
        self.state().ground.after(version)
    }

    /// The boxes in which something has changed for whoever walks, since this was called with the same `seen`: what stands
    /// still, and bodies that came to rest or are moved again. `None` when everything may be different.
    ///
    /// Somebody who has called it after each tick until a snapshot was taken, and is put back with it, begins without a `seen`
    /// and misses nothing. Whoever is new and has looked at everything takes that of [`walk_seen`](Self::walk_seen).
    pub fn walk_changes(&self, seen: &mut Option<WalkSeen>) -> Option<Vec<(Vec3, Vec3)>> {
        let state = self.state();
        let WalkSeen(stands, lies) = seen.replace(self.walk_seen()).unwrap_or(WalkSeen(state.ground.began, state.laid.began));
        Some(state.ground.after(stands)?.chain(state.laid.after(lies)?).collect())
    }

    pub fn walk_seen(&self) -> WalkSeen {
        WalkSeen(self.state().ground.last, self.state().laid.last)
    }

    /// The first thing straight below that stands still: no body, no character, nothing that goes along with one,
    /// such as its arms, and no sensor.
    pub fn ground_below(&self, from: Vec3, distance: f32, mask: u32) -> Option<Hit3D> {
        self.state().still_thing(from, Vec3::NEG_Y, distance, mask)
    }

    /// The triangles of everything that stands still and reaches into the box, the same things as those of
    /// [`ground_below`](Self::ground_below). They are turned outwards, counter-clockwise, and a round shape has flat sides.
    /// Of a mesh only the triangles near the box are given, so a large landscape can be asked for piece by piece.
    ///
    /// The order depends on nothing but the things themselves, so it is the same in each run and after going back.
    pub fn ground_triangles(&self, low: Vec3, high: Vec3, wanted: GroundWanted, mut each: impl FnMut(EntityId, [Vec3; 3])) {
        let GroundWanted { mask, spacing, lying } = wanted;
        let state = self.state();
        let wanted = Aabb::new(vector(low.min(high)), vector(low.max(high)));
        let test = |handle: ColliderHandle, collider: &Collider| {
            state.stands_still(handle, collider, mask) || lying && state.lies_still(handle, collider, mask)
        };
        let queries = state.sim.queries(QueryFilter::default().predicate(&test));
        let mut found: Vec<_> = rapier(|| {
            // The list of rapier keeps a wider box around each, and which things are near depends on that.
            let near = queries.intersect_aabb_conservative(wanted);
            near.filter(|(_, collider)| collider.compute_aabb().intersects(&wanted))
                .filter_map(|(handle, collider)| Some((state.owner(handle)?, handle.into_raw_parts(), collider)))
                .collect()
        });
        found.sort_unstable_by_key(|(entity, handle, _)| (*entity, *handle));
        for (entity, _, collider) in found {
            triangles(collider.shape(), collider.position(), &wanted, spacing, &mut |corners| each(entity, corners.map(vec3)));
        }
    }
}

impl State {
    /// Whether something that stands still is above a place, as a roof is.
    pub fn is_below(&self, place: Vec3, distance: f32) -> bool {
        // A little higher, so that the ground it lies on doesn't count.
        let from = place + Vec3::Y * 0.02;
        let point = vector(from);
        let around = |collider: &Collider| {
            collider.compute_aabb().contains_local_point(point) && collider.shape().contains_point(collider.position(), point)
        };
        self.first_still(from, Vec3::Y, distance, ALL_LAYERS, |collider| !around(collider)).is_some()
    }

    /// The first thing along a direction of length 1 that stands still, as for [`Physics3D::ground_below`].
    pub fn still_thing(&self, from: Vec3, direction: Vec3, distance: f32, mask: u32) -> Option<Hit3D> {
        self.first_still(from, direction, distance, mask, |_| true)
    }

    fn first_still(&self, from: Vec3, direction: Vec3, distance: f32, mask: u32, counts: impl Fn(&Collider) -> bool) -> Option<Hit3D> {
        let test = |handle: ColliderHandle, collider: &Collider| self.stands_still(handle, collider, mask) && counts(collider);
        let queries = self.sim.queries(QueryFilter::default().predicate(&test));
        let ray = Ray::new(vector(from), vector(direction));
        let (handle, hit) = rapier(|| queries.cast_ray_and_get_normal(&ray, distance, true))?;
        Some(Hit3D {
            point: from + direction * hit.time_of_impact,
            normal: vec3(hit.normal).try_normalize().unwrap_or(-direction),
            distance: hit.time_of_impact,
            entity: self.owner(handle)?,
        })
    }
}

/// How many sides a round shape gets.
const SIDES: u32 = 16;

/// So many layers a solid gets at most, further apart if need be.
const LAYERS: f32 = 256.0;

fn triangles(shape: &dyn Shape, at: &Pose, wanted: &Aabb, spacing: f32, each: &mut impl FnMut([Vector; 3])) {
    let shared = shape.as_shape::<Scaled>().map(|shared| (&**shared.parts().0, shared.parts().1));
    if let Some((mesh, scale)) = shared.or_else(|| Some((shape.as_trimesh()?, 1.0))) {
        let near = wanted.transform_by(&at.inverse()).scaled(Vector::splat(1.0 / scale));
        let mut near: Vec<_> = mesh.bvh().intersect_aabb(&near).collect();
        near.sort_unstable();
        for index in near {
            let triangle = mesh.triangle(index);
            each([triangle.a, triangle.b, triangle.c].map(|corner| at * (corner * scale)));
        }
        return;
    }
    let (corners, indices) = match shape.as_typed_shape() {
        TypedShape::Compound(parts) => {
            for (place, part) in parts.shapes() {
                let at = at * place;
                if part.compute_aabb(&at).intersects(wanted) {
                    triangles(&**part, &at, wanted, spacing, each);
                }
            }
            return;
        }
        TypedShape::HeightField(field) => field.to_trimesh(),
        TypedShape::Cuboid(cuboid) => cuboid.to_trimesh(),
        TypedShape::Ball(ball) => ball.to_trimesh(SIDES, SIDES / 2),
        TypedShape::Capsule(capsule) => capsule.to_trimesh(SIDES, SIDES / 2),
        TypedShape::Cylinder(cylinder) => cylinder.to_trimesh(SIDES),
        TypedShape::ConvexPolyhedron(hull) => hull.to_trimesh(),
        // The engine makes no other shapes. If it does one day, its box is in the way, instead of nothing.
        _ => shape.compute_local_aabb().to_trimesh(),
    };
    let corners: Vec<Vector> = corners.into_iter().map(|corner| at * corner).collect();
    let solid = || indices.iter().map(|triangle| triangle.map(|corner| corners[corner as usize]));
    solid().for_each(&mut *each);
    let (low, high) = corners.iter().fold((f32::MAX, f32::MIN), |(low, high), corner| (low.min(corner.y), high.max(corner.y)));
    if !(spacing > 0.0 && high - low > spacing) {
        return;
    }
    let count = ((high - low) / spacing).ceil().min(LAYERS);
    for layer in 1..count as u32 {
        let level = low + (high - low) * layer as f32 / count;
        if level >= wanted.mins.y && level <= wanted.maxs.y {
            cut(solid(), level, each);
        }
    }
}

/// The level cut through a convex solid as a fan of triangles that are turned downwards.
fn cut(solid: impl Iterator<Item = [Vector; 3]>, level: f32, each: &mut impl FnMut([Vector; 3])) {
    let mut edges: Vec<(Vector, Vector)> = Vec::new();
    for triangle in solid {
        // Where its sides go through the level. A corner on the level counts as above it, so there are two of them or none.
        let mut through = (0..3).filter_map(|n| {
            let (from, to) = (triangle[n], triangle[(n + 1) % 3]);
            ((from.y < level) != (to.y < level)).then(|| from + (to - from) * ((level - from.y) / (to.y - from.y)))
        });
        if let (Some(one), Some(other)) = (through.next(), through.next()) {
            edges.push((one, other));
        }
    }
    let Some(&(middle, _)) = edges.first() else { return };
    // One corner of a convex outline sees all the others.
    for (one, other) in edges {
        let up = (one - middle).cross(other - middle).y;
        if up != 0.0 {
            each(if up < 0.0 { [middle, one, other] } else { [middle, other, one] });
        }
    }
}
