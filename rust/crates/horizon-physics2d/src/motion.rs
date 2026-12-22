//! What the world moves itself: platforms with what stands on them or is in their way, and bodies that stop flush.
//!
//! A character has to go exactly where its speed says and stand exactly on what holds it. So the bodies that stop
//! flush don't take part in rapier's step. They go sideways and then up or down, each as far as a sweep says is
//! free, and rapier finds them in place. Nothing moves for rapier either when a platform moves: the
//! platform has taken its riders along before, so whatever stands on it is at rest.

use glam::Vec2;
use rapier2d::geometry::ColliderHandle as Handle;
use rapier2d::math::Vector;
use rapier2d::parry::bounding_volume::Aabb;

use crate::body::{BodyHandle, BodyKind, PhysicsBody};
use crate::contacts::ContactKey;
use crate::geometry::{Placed, gap, vector};
use crate::shape::{Collider, ColliderHandle, ColliderRole};
use crate::sim::{ONE_WAY_TOLERANCE, rises, tagged};
use crate::world::PhysicsWorld;

/// How far below a body the platform may be that carries it.
const REACH: f32 = 1.5;

/// A solid part near a body. They sort by kind of body, then by age, so that a step always goes through them in
/// the same order.
#[derive(Clone, Copy)]
pub(crate) struct Near {
    order: (u8, u64, u64, u32),
    body: BodyHandle,
    collider: ColliderHandle,
    part: Handle,
    walks: bool,
}

/// Something a body that the world moves has run into, for the events.
#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub body: BodyHandle,
    pub other: BodyHandle,
    pub collider: ColliderHandle,
    pub other_collider: ColliderHandle,
    pub point: Vec2,
    pub normal: Vec2,
}

pub(crate) fn rank(kind: BodyKind) -> u8 {
    match kind {
        BodyKind::Static => 0,
        BodyKind::Kinematic => 1,
        BodyKind::Dynamic => 2,
    }
}

fn swept(aabb: Aabb, by: Vec2, margin: f32) -> Aabb {
    let (low, high) = (vector(by.min(Vec2::ZERO)), vector(by.max(Vec2::ZERO)));
    let margin = Vector::splat(margin);
    Aabb::new(aabb.mins + low - margin, aabb.maxs + high + margin)
}

impl PhysicsWorld {
    /// The solid parts of a body, with the collider each belongs to.
    fn solid_parts<'a>(&'a self, body: &'a PhysicsBody) -> impl Iterator<Item = (&'a Collider, Handle)> + 'a {
        let solid = body.colliders.iter().filter_map(|c| self.collider(*c)).filter(|c| c.role == ColliderRole::Solid);
        solid.flat_map(|c| c.parts.iter().map(move |part| (c, *part)))
    }

    fn placed_parts<'a>(&'a self, body: &'a PhysicsBody) -> impl Iterator<Item = (&'a Collider, Placed<'a>)> + 'a {
        self.solid_parts(body).filter_map(|(c, part)| Some((c, self.sim.placed(part, body.position)?)))
    }

    /// The box around the solid parts of a body.
    fn bounds(&self, body: &PhysicsBody) -> Option<Aabb> {
        use rapier2d::parry::bounding_volume::BoundingVolume;
        self.placed_parts(body).map(|(_, p)| p.aabb()).reduce(|a, b| a.merged(&b))
    }

    /// The solid parts in a box that belong to bodies this one can meet, in their order.
    fn solids_near(&self, body: &PhysicsBody, area: Aabb, out: &mut Vec<Near>, keep: impl Fn(&PhysicsBody, &Collider) -> bool) {
        out.clear();
        for leaf in self.sim.bvh().intersect_aabb(&area) {
            let Some((part, handle)) = self.sim.colliders.get_unknown_gen(leaf) else { continue };
            let collider = tagged(part.user_data);
            let Some(near) = self.collider(collider).filter(|c| c.role == ColliderRole::Solid) else { continue };
            let Some(other) = self.body(near.body) else { continue };
            let meets = other.handle != body.handle && other.enabled && body.filter.can_collide(other.filter);
            let pushed = || body.rapier.zip(other.rapier).is_some_and(|pair| self.sim.pushed.contains(&pair));
            if part.is_sensor() || !meets || pushed() || !keep(other, near) {
                continue;
            }
            let order = (rank(other.kind), other.serial, near.serial, handle.into_raw_parts().0);
            out.push(Near { order, body: other.handle, collider, part: handle, walks: other.walks() });
        }
        out.sort_unstable_by_key(|n| n.order);
    }

    /// How far a body gets along `way`, a direction, up to `length`, before it is up against one of `near`.
    fn free_way(&self, body: &PhysicsBody, way: Vec2, length: f32, near: &[Near]) -> f32 {
        let mut free = length;
        for (_, part) in self.placed_parts(body) {
            for other in near {
                let Some(place) = self.body(other.body).map(|b| b.position) else { continue };
                let Some(other) = self.sim.placed(other.part, place) else { continue };
                let gap = gap(part.at.abs().max(other.at.abs()));
                if let Some(met) = part.meets(way, length + gap, &other) {
                    free = free.min((met - gap).max(0.0));
                }
            }
        }
        free
    }

    /// Whether a body stands on something at most this far below it.
    pub(crate) fn has_below(&self, body: &PhysicsBody, reach: f32) -> bool {
        let Some(bounds) = self.bounds(body) else { return false };
        let mut near = vec![];
        self.solids_near(body, swept(bounds, Vec2::new(0.0, -reach), 0.0), &mut near, |other, collider| {
            let top = collider.shape.local_bounds().map_or(f32::MAX, |(_, max)| other.position.y + max.y);
            !collider.one_way || !body.passes_one_way && bounds.mins.y >= top - ONE_WAY_TOLERANCE
        });
        self.free_way(body, -Vec2::Y, reach, &near) < reach
    }

    /// Takes a body out of its place, so that the rest of the world can be looked at and changed while it moves.
    fn lift(&mut self, handle: BodyHandle) -> Option<PhysicsBody> {
        let slot = self.bodies.get_mut(handle.index as usize)?;
        if slot.generation == handle.generation { slot.value.take() } else { None }
    }

    /// Puts it back where it is now.
    fn put(&mut self, body: PhysicsBody) {
        let handle = body.handle;
        self.bodies[handle.index as usize].value = Some(body);
        self.moved(handle);
    }

    /// The queries and rapier learn where a body is that the step has moved.
    pub(crate) fn moved(&mut self, handle: BodyHandle) {
        let Self { bodies, colliders, sim, .. } = self;
        let Some(body) = bodies.get(handle.index as usize).and_then(|s| s.value.as_ref()) else { return };
        if let Some(rigid) = body.rapier.and_then(|b| sim.body_mut(b)) {
            rigid.set_translation(vector(body.position), true);
        }
        for collider in &body.colliders {
            let Some(collider) = colliders.get(collider.index as usize).and_then(|s| s.value.as_ref()) else { continue };
            for part in &collider.parts {
                sim.place(*part, body.position);
            }
        }
    }

    // --- Platforms ---

    pub(crate) fn move_platforms(&mut self, dt: f32) {
        self.sim.pushed.clear();
        let mut near = std::mem::take(&mut self.near);
        for i in 0..self.kinematic_body_ids.len() {
            let Some(platform) = self.body(self.kinematic_body_ids[i]).filter(|b| b.enabled) else { continue };
            let (handle, delta) = (platform.handle, platform.velocity * dt);
            if delta == Vec2::ZERO {
                continue;
            }
            near.clear();
            if let Some(bounds) = self.bounds(platform) {
                self.solids_near(platform, swept(bounds, delta, REACH + 0.5), &mut near, |other, _| {
                    other.kind == BodyKind::Dynamic
                });
            }
            near.dedup_by_key(|n| n.body);
            for other in &near {
                if self.stands_on(other.body, handle, dt) {
                    if let Some(rider) = self.record_mut(other.body) {
                        rider.position += delta;
                    }
                    self.moved(other.body);
                } else {
                    self.push_aside(other.body, handle, delta, dt);
                }
            }
            if let Some(platform) = self.record_mut(handle) {
                platform.position += delta;
            }
            self.moved(handle);
        }
        self.near = near;
    }

    /// Direction a resting body is pulled, which is where a platform it rides must be. It is the
    /// world gravity scaled by the body's own gravity scale. With no gravity at all, a body can
    /// only rest on what is below it.
    fn rest_direction(&self, body: &PhysicsBody) -> Vec2 {
        let pull = (self.gravity * body.gravity_scale).normalize_or_zero();
        if pull == Vec2::ZERO { -Vec2::Y } else { pull }
    }

    fn stands_on(&self, rider: BodyHandle, platform: BodyHandle, dt: f32) -> bool {
        let (Some(rider), Some(platform)) = (self.body(rider), self.body(platform)) else { return false };
        let down = self.rest_direction(rider);
        // Rapier lets a body at rest sink in a little, so what it stood on in the last step still holds it.
        let key = ContactKey { a: rider.handle, b: platform.handle, is_trigger: false };
        let stood = self.prev_contacts.get(&key).is_some_and(|c| c.normal.dot(down) < -0.5);
        // A body passing through or rising off a one-way platform is not riding it, the same
        // rule landing on one follows.
        // One that rapier moves may still be settling, with a speed that gravity ends within two steps.
        let settles = (self.gravity * rider.gravity_scale).length() * dt * 2.0;
        let leaves = rider.passes_one_way || rises(rider) && (rider.walks() || rider.velocity.y > settles);
        self.placed_parts(rider).any(|(_, foot)| {
            self.placed_parts(platform).any(|(deck, top)| {
                !(deck.one_way && leaves)
                    && foot.moved(down * REACH).overlaps(&top)
                    && (stood || !foot.overlaps(&top))
            })
        })
    }

    /// Pushes a body that a platform runs into on its way, as far as the scenery lets it.
    fn push_aside(&mut self, pushed: BodyHandle, platform: BodyHandle, delta: Vec2, dt: f32) {
        let (Some(body), Some(kin)) = (self.body(pushed), self.body(platform)) else { return };
        let length = delta.length();
        let way = delta / length;
        let mut push = 0.0f32;
        let mut pair = None;
        for (wall, front) in self.placed_parts(kin).filter(|(c, _)| !c.one_way) {
            for (mine, side) in self.placed_parts(body) {
                let met = match front.depth(&side) {
                    // Deeper than a step takes it, the platform is around the body and doesn't push it.
                    Some((depth, out)) => (out.dot(way) > 0.5 && depth <= length.max(0.5)).then_some(-depth),
                    None => front.meets(way, length, &side),
                };
                if let Some(met) = met
                    && length - met > push
                {
                    push = length - met;
                    pair = Some((mine.handle, wall.handle));
                }
            }
        }
        let Some((mine, wall)) = pair else { return };

        // A body can be pushed into scenery. Only the free part of the push is applied, the rest is a squeeze.
        let mut near = std::mem::take(&mut self.walls);
        let (body, speed) = (self.body(pushed).expect("it was there"), self.body(platform).map_or(Vec2::ZERO, |k| k.velocity));
        if let Some(bounds) = self.bounds(body) {
            self.solids_near(body, swept(bounds, way * push, 1.0), &mut near, |other, c| {
                other.kind == BodyKind::Static && !c.one_way
            });
        }
        let free = self.free_way(body, way, push, &near);
        let both = body.rapier.zip(self.body(platform).and_then(|k| k.rapier));
        self.walls = near;
        let gravity = self.gravity;
        if free > 0.0 {
            let Some(body) = self.record_mut(pushed) else { return };
            // A body that is pushed leaves with the platform's speed along the push. The rest of the step moves it
            // by its speed once more, so the distance of that move is taken off the push. It ends touching the
            // platform instead of a step ahead of it. A squeezed body keeps its own speed.
            let mut coming = Vec2::ZERO;
            if free == push {
                if delta.x != 0.0 && body.velocity.x * delta.x <= 0.0 {
                    body.velocity.x = speed.x;
                }
                if delta.y != 0.0 && body.velocity.y * delta.y <= 0.0 {
                    body.velocity.y = speed.y;
                }
                let next = body.velocity + (gravity * body.gravity_scale + body.force * body.inverse_mass()) * dt;
                coming = next * dt * Vec2::new(f32::from(delta.x != 0.0), f32::from(delta.y != 0.0));
            }
            body.position += way * free - coming;
            self.moved(pushed);
            if free == push {
                // It may start that move from the other side of a fast platform.
                self.sim.pushed.extend(both);
            }
            // Rapier has to hear of the speed as well.
            self.touch(pushed);
        }
        let point = self.body(pushed).map_or(Vec2::ZERO, |b| b.position);
        self.mark_contact_pair(pushed, platform, mine, wall, point, way, false);
    }

    // --- Bodies that stop flush ---

    /// Moves the bodies that rapier doesn't, one after the other in the order they were made.
    pub(crate) fn walk(&mut self, dt: f32) {
        self.hits.clear();
        for i in 0..self.dynamic_body_ids.len() {
            let handle = self.dynamic_body_ids[i];
            if !self.body(handle).is_some_and(|b| b.enabled && b.walks()) {
                continue;
            }
            let Some(mut body) = self.lift(handle) else { continue };
            self.accelerate(&mut body, dt);
            let sideways = Vec2::new(body.velocity.x * dt, 0.0);
            self.walk_along(&mut body, sideways, dt);
            let upright = Vec2::new(0.0, body.velocity.y * dt);
            self.walk_along(&mut body, upright, dt);
            self.put(body);
        }
    }

    fn accelerate(&self, body: &mut PhysicsBody, dt: f32) {
        body.velocity += (self.gravity * body.gravity_scale + body.force * body.inverse_mass()) * dt;
        if body.material.linear_drag > 0.0 {
            body.velocity *= (1.0 - body.material.linear_drag * dt).max(0.0);
        }
        if body.max_fall_speed > 0.0 && self.gravity != Vec2::ZERO {
            let down = self.gravity.normalize_or_zero();
            let falling = body.velocity.dot(down);
            if falling > body.max_fall_speed {
                body.velocity -= down * (falling - body.max_fall_speed);
            }
        }
        body.force = Vec2::ZERO;
    }

    /// `by` goes along one axis.
    fn walk_along(&mut self, body: &mut PhysicsBody, by: Vec2, dt: f32) {
        let length = by.length();
        if !(length > 0.0 && length.is_finite()) {
            return;
        }
        let way = by / length;
        let Some(bounds) = self.bounds(body) else {
            body.position += by;
            return;
        };
        let mut near = std::mem::take(&mut self.near);
        let falls = by.y < 0.0 && !body.passes_one_way;
        self.solids_near(body, swept(bounds, by, 1.0), &mut near, |other, collider| {
            let top = collider.shape.local_bounds().map_or(f32::MAX, |(_, max)| other.position.y + max.y);
            !collider.one_way || falls && bounds.mins.y >= top - ONE_WAY_TOLERANCE
        });
        // Without pushing, bodies that both stop flush have a rule of their own.
        let mut others = std::mem::take(&mut self.walls);
        others.clear();
        if !self.bodies_push && !body.blocked {
            others.extend(near.iter().filter(|n| n.walks).copied());
            near.retain(|n| !n.walks);
        }
        let start = body.position;
        let free = self.free_way(body, way, length, &near);
        let stopped = free < length;
        if stopped {
            body.position += way * free;
            self.run_into(body, way, &near, dt);
        } else {
            body.position += by;
        }
        self.stay_out(body, start, way, &others, stopped);
        self.walls = others;
        self.near = near;
    }

    /// A body that would end in another one that stops flush, stays where it was. It turns back with what its
    /// restitution leaves it, and the other one goes on with that.
    fn stay_out(&mut self, body: &mut PhysicsBody, start: Vec2, way: Vec2, others: &[Near], mut bounced: bool) {
        let axis = usize::from(way.y != 0.0);
        let mut met = None;
        for other in others {
            let Some(place) = self.body(other.body).map(|b| b.position) else { continue };
            let Some(solid) = self.sim.placed(other.part, place) else { continue };
            let mine = self.placed_parts(body).find(|(_, part)| part.overlaps(&solid)).map(|(c, _)| c.handle);
            let Some(mine) = mine else { continue };
            body.position = start;
            if !bounced {
                body.velocity[axis] *= -body.material.restitution;
                bounced = true;
            }
            if met != Some(other.body)
                && let Some(thing) = self.record_mut(other.body)
            {
                thing.velocity[axis] = -body.velocity[axis];
                met = Some(other.body);
            }
            self.hits.push(Hit {
                body: body.handle,
                other: other.body,
                collider: mine,
                other_collider: other.collider,
                point: body.position,
                normal: -way,
            });
        }
    }

    /// What becomes of the speed of a body that has been stopped, and of what stopped it.
    fn run_into(&mut self, body: &mut PhysicsBody, way: Vec2, near: &[Near], dt: f32) {
        let upright = way.y != 0.0;
        let axis = usize::from(upright);
        let rests = way.dot(self.rest_direction(body)) > 0.5;
        let strength = self.gravity.length();
        let mut bounced = false;
        let mut shoved = None;
        for other in near {
            let place = self.body(other.body).map_or(Vec2::ZERO, |b| b.position);
            let touching = self.sim.placed(other.part, place).and_then(|other| {
                self.placed_parts(body).find(|(_, part)| {
                    let near = 2.5 * gap(part.at.abs().max(other.at.abs()));
                    part.meets(way, near, &other).is_some()
                })
            });
            let Some(mine) = touching.map(|(c, _)| c.handle) else { continue };
            let Some(thing) = self.body(other.body) else { continue };
            let (kind, friction, speed) = (thing.kind, thing.material.friction, thing.velocity[axis]);
            let restitution = body.material.restitution;
            match kind {
                BodyKind::Static if !bounced => {
                    body.velocity[axis] = bounce(body.velocity[axis], restitution, dt, strength);
                }
                BodyKind::Kinematic if !bounced => {
                    // On a platform the body is at rest, as the platform takes it along.
                    let up = bounce(body.velocity[axis] - speed, restitution, dt, strength);
                    body.velocity[axis] = if rests && up == 0.0 { 0.0 } else { speed + up };
                }
                BodyKind::Dynamic if self.bodies_push => {
                    if shoved != Some(other.body)
                        && let Some(thing) = self.body_mut(other.body)
                    {
                        shove_pair(body, thing, axis);
                        shoved = Some(other.body);
                    }
                }
                BodyKind::Dynamic if !bounced => body.velocity[axis] *= -restitution,
                _ => {}
            }
            bounced |= kind != BodyKind::Dynamic || !self.bodies_push;
            if kind == BodyKind::Static || kind == BodyKind::Kinematic && upright {
                rub(body, friction, 1 - axis, dt);
            }
            self.hits.push(Hit {
                body: body.handle,
                other: other.body,
                collider: mine,
                other_collider: other.collider,
                point: body.position,
                normal: -way,
            });
        }
    }
}

/// A bounce that gravity would end within two steps is none.
fn bounce(speed: f32, restitution: f32, dt: f32, gravity: f32) -> f32 {
    let bounced = -speed * restitution;
    if bounced.abs() <= gravity * dt * 2.0 { 0.0 } else { bounced }
}

/// Friction takes a part of the speed along the surface.
fn rub(body: &mut PhysicsBody, other: f32, along: usize, dt: f32) {
    let mine = body.material.friction;
    let mu = if mine > 0.0 && other > 0.0 { (mine * other).sqrt() } else { mine.max(other) };
    if mu > 0.0 {
        body.velocity[along] *= (1.0 - mu * 10.0 * dt).max(0.0);
    }
}

/// Two bodies meet along an axis and share what they had between them.
fn shove_pair(body: &mut PhysicsBody, other: &mut PhysicsBody, axis: usize) {
    let (mine, theirs) = (body.velocity[axis], other.velocity[axis]);
    let bounce = body.material.restitution.min(other.material.restitution);
    let (after, theirs_after) = if other.mass <= 0.0 {
        (theirs - (mine - theirs) * bounce, theirs)
    } else if body.mass <= 0.0 {
        (mine, mine + (mine - theirs) * bounce)
    } else {
        let both = body.mass + other.mass;
        let together = (body.mass * mine + other.mass * theirs) / both;
        (
            together - other.mass * bounce * (mine - theirs) / both,
            together + body.mass * bounce * (mine - theirs) / both,
        )
    };
    body.velocity[axis] = after;
    other.velocity[axis] = theirs_after;
}
