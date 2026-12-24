//! Which entities touch, and what began and ended in the last step.
//!
//! Rapier reports pairs of colliders. Characters report what they stand on and run into, because their
//! capsule only ever comes up to a surface. Both are counted here by pair of entities, so two entities
//! with several colliders begin and end touching once.

use std::collections::BTreeMap;
use std::sync::Mutex;

use glam::Vec3;
use horizon_scene::EntityId;
use rapier3d::dynamics::{RigidBodySet, SoftBodySet, SoftBodyTearEvent};
use rapier3d::geometry::{ColliderSet, CollisionEvent, ContactPair};
use rapier3d::pipeline::EventHandler;

use crate::convert::vec3;
use crate::{Contact3D, ContactPhase3D};

/// The smaller id, the larger, and whether one is a sensor.
pub type Pair = (EntityId, EntityId, bool);

#[derive(Default)]
pub struct Contacts {
    pub counts: BTreeMap<Pair, u32>,
    pub changes: Vec<Contact3D>,
    /// How many of the changes the last step has reported. Those after them came since then, because somebody is gone, and are
    /// part of the next one.
    pub told: usize,
}

impl Contacts {
    /// `normal` points from `a` to `b`.
    pub fn begin(&mut self, a: EntityId, b: EntityId, sensor: bool, point: Vec3, normal: Vec3) {
        let (pair, normal) = if a <= b { ((a, b, sensor), normal) } else { ((b, a, sensor), -normal) };
        let count = self.counts.entry(pair).or_default();
        *count += 1;
        if *count == 1 {
            self.changes.push(Contact3D { phase: ContactPhase3D::Began, a: pair.0, b: pair.1, sensor, point, normal });
        }
    }

    pub fn end(&mut self, a: EntityId, b: EntityId, sensor: bool, point: Vec3) {
        let pair = (a.min(b), a.max(b), sensor);
        let Some(count) = self.counts.get_mut(&pair) else { return };
        *count -= 1;
        if *count == 0 {
            self.counts.remove(&pair);
            let phase = ContactPhase3D::Ended;
            self.changes.push(Contact3D { phase, a: pair.0, b: pair.1, sensor, point, normal: Vec3::ZERO });
        }
    }

    /// Forgets what the last step has reported.
    pub fn start(&mut self) {
        self.changes.drain(..self.told);
        self.told = 0;
    }

    pub fn finish(&mut self) {
        self.changes.sort_by_key(|c| (c.a, c.b, c.sensor));
        self.told = self.changes.len();
    }

    /// What the last step has reported.
    pub fn reported(&self) -> &[Contact3D] {
        &self.changes[..self.told]
    }
}

/// One change rapier reports, with the deepest point and the normal from the first collider to the second.
pub struct Event {
    pub event: CollisionEvent,
    pub place: Option<(Vec3, Vec3)>,
}

/// Rapier's handler has to be `Sync`. Nothing else ever holds the lock.
#[derive(Default)]
pub struct Collector(Mutex<Vec<Event>>);

impl Collector {
    pub fn events(&mut self) -> &mut Vec<Event> {
        self.0.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl EventHandler for Collector {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        colliders: &ColliderSet,
        event: CollisionEvent,
        pair: Option<&ContactPair>,
    ) {
        let place = pair.filter(|_| event.started()).and_then(|pair| {
            let (manifold, contact) = pair.find_deepest_contact()?;
            let at = colliders.get(pair.collider1)?.position();
            let first = match manifold.subshape_pos1() {
                Some(inner) => *at * *inner,
                None => *at,
            };
            // The pair may name the two colliders the other way round.
            let turn = if pair.collider1 == event.collider1() { 1.0 } else { -1.0 };
            Some((vec3(first * contact.local_p1), vec3(manifold.data.normal) * turn))
        });
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(Event { event, place });
    }

    fn handle_contact_force_event(&self, _: f32, _: &RigidBodySet, _: &ColliderSet, _: &ContactPair, _: f32) {}

    fn handle_soft_body_tear_event(&self, _: &SoftBodySet, _: &SoftBodyTearEvent) {}
}
