//! What stands still, for whatever grows or lies on it. It is looked at with many rays, so whoever does that asks
//! where something has changed since, and casts them again only there.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec3;
use rapier3d::geometry::{Collider, ColliderHandle, Ray};
use rapier3d::pipeline::QueryFilter;

use crate::convert::{vec3, vector};
use crate::solver::{State, rapier};
use crate::{ALL_LAYERS, Hit3D, Physics3D};

/// More changes than that at once are a new scene, and there everything is looked at again.
const REMEMBERED: usize = 256;

/// One counter for all worlds, so that a world that was put back to a snapshot is never taken for the one before.
fn next() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// The boxes in which something that stands still came, went or changed.
pub struct GroundLog {
    /// Everything after this is known.
    since: u64,
    last: u64,
    boxes: VecDeque<(u64, Vec3, Vec3)>,
    /// Everything that changes at once is one box, from [`together`](State::together) on.
    all: Option<(Vec3, Vec3)>,
}

impl Default for GroundLog {
    fn default() -> Self {
        let now = next();
        Self { since: now, last: now, boxes: VecDeque::new(), all: None }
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
}

impl GroundLog {
    fn note(&mut self, low: Vec3, high: Vec3) {
        let log = self;
        log.last = next();
        if log.boxes.len() == REMEMBERED
            && let Some((gone, ..)) = log.boxes.pop_front()
        {
            log.since = gone;
        }
        log.boxes.push_back((log.last, low, high));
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
        let log = &self.state().ground;
        let after = log.boxes.iter().filter(move |(at, ..)| *at > version);
        (version >= log.since).then(|| after.map(|(_, low, high)| (*low, *high)))
    }

    /// The first thing straight below that stands still: no body, no character, nothing that goes along with one,
    /// such as its arms, and no sensor.
    pub fn ground_below(&self, from: Vec3, distance: f32, mask: u32) -> Option<Hit3D> {
        self.state().still_thing(from, Vec3::NEG_Y, distance, mask)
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
        let test = |handle: ColliderHandle, collider: &Collider| {
            let record = || self.records.get(&self.owner(handle)?);
            collider.parent().is_none()
                && !collider.is_sensor()
                && collider.collision_groups().memberships.bits() & mask != 0
                && !record().is_some_and(|record| record.carried)
                && counts(collider)
        };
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
