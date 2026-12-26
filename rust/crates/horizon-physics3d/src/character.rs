//! Characters: rapier's `KinematicCharacterController`, and what it lacks.
//!
//! The controller sweeps the capsule, slides it along walls and slopes, gets it out of what it is in, snaps
//! it down and pushes bodies. This layer adds:
//!
//! - What counts as a floor. The controller calls every surface that isn't vertical ground. Here a floor
//!   is within the slope limit. The edge of a step counts too, because a capsule on it touches it at a
//!   slant, if a ray says that the face behind the edge is a floor.
//! - Steps, as three sweeps of the controller: up, on and down. Its own autostep moves the capsule over
//!   the edge and then lets it slide back down, as long as it touches the edge at more than the slope
//!   limit. On stairs of 17 cm it lost 30 % of its speed that way.
//! - Platforms. The character goes where the point under its feet goes, turns with it, and takes the
//!   velocity along once when it leaves. The controller's own platform friction adds the velocity again
//!   in each pass, so it is turned off by showing the controller no bodies.
//! - Speed on slopes: the way along the floor is laid out before the sweep.
//! - A limit for the push, and a height for the camera that steps don't shake.

use glam::{Quat, Vec3};
use horizon_scene::EntityId;
use rapier3d::control::{CharacterCollision, CharacterLength, KinematicCharacterController};
use rapier3d::geometry::{Collider, ColliderHandle, InteractionGroups, Ray};
use rapier3d::math::{Pose, Vector};
use rapier3d::na::ComplexField;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::{DefaultQueryDispatcher, ShapeCastHit};
use rapier3d::parry::shape::{Capsule, Shape};
use rapier3d::pipeline::QueryFilter;

use crate::convert::{quat, vec3, vector};
use crate::near::Near;
use crate::solver::{Sim, State, cast_to, rapier};
use crate::{CharacterBody3D, CharacterState3D};

/// Degrees above the limit that still count as within it. It only has to cover rounding.
const SLOPE_SLACK: f32 = 0.2;
/// The lowest `normal.y` at which a capsule may still rest on an edge.
const EDGE: f32 = 0.1;
/// How often a sweep goes on along what it hit, the shortest way that counts as one, and how far it moves off each
/// surface. As in rapier's controller.
const ROUNDS: usize = 20;
const SHORTEST: f32 = 1.0e-5;
const NUDGE: f32 = 1.0e-4;
/// What it reaches on a way this short was already beside it.
const TOUCH: f32 = 5.0e-4;
/// How far around its way a character looks for what it might need next.
const LOOK: f32 = 0.06;
/// How far above the floor a falling character lands.
const LANDING: f32 = 0.005;
/// Kilograms, for the exchange of momentum with what it runs into and for a raft that it stands on.
pub const MASS: f32 = 80.0;
/// Radians a second. The camera's spring is within 2 % after 0.15 s.
const SPRING: f32 = 40.0;

/// What a character stands on.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Floor {
    normal: Vec3,
    collider: ColliderHandle,
    entity: EntityId,
    /// The point under the feet, in the collider's space and in the world.
    local: Vec3,
    point: Vec3,
    rotation: Quat,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Character {
    pub component: CharacterBody3D,
    /// Radius, height and middle, from the first solid collider.
    pub hull: Option<[f32; 5]>,
    pub leaving: bool,
    /// What it stands on or runs into, in the order of the ids.
    pub touching: Vec<EntityId>,
    floor: Option<Floor>,
    on_wall: bool,
    on_ceiling: bool,
    platform_velocity: Vec3,
    /// How fast it really went in the last step, without the platform that carries it. Whoever leans on a wall stands still.
    pub went: Vec3,
    /// The height of the feet, and how far the camera is off it and how fast that changes.
    feet: f32,
    lag: f32,
    lag_speed: f32,
}

impl Character {
    /// Its feet as seen from the place of its entity, which may stand in the middle of the figure or anywhere else.
    pub fn feet_from(&self, rotation: Quat) -> Vec3 {
        self.hull.map_or(Vec3::ZERO, |[_, height, x, y, z]| rotation * Vec3::new(x, y, z) - Vec3::Y * height * 0.5)
    }

    /// The collider it stands on, and where.
    pub fn stands_on(&self) -> Option<(ColliderHandle, Vec3)> {
        self.floor.map(|floor| (floor.collider, floor.point))
    }

    /// Its figure is limp and lies on ground at this height.
    pub fn lie_down(&mut self, feet: f32) {
        self.component.velocity = Vec3::ZERO;
        (self.floor, self.on_wall, self.on_ceiling) = (None, false, false);
        (self.platform_velocity, self.went) = (Vec3::ZERO, Vec3::ZERO);
        (self.feet, self.lag, self.lag_speed) = (feet, 0.0, 0.0);
    }

    pub fn state(&self) -> CharacterState3D {
        CharacterState3D {
            on_floor: self.floor.is_some(),
            on_wall: self.on_wall,
            on_ceiling: self.on_ceiling,
            floor_normal: self.floor.map_or(Vec3::ZERO, |f| f.normal),
            platform_velocity: self.platform_velocity,
            smooth_height: self.feet + self.lag,
            step_lag: self.lag,
        }
    }
}

/// Kept from one step to the next for its memory only.
#[derive(Default)]
pub struct Scratch {
    hits: Vec<CharacterCollision>,
    /// The hits of the way that is tried a step higher.
    raised: Vec<CharacterCollision>,
    touched: Vec<(EntityId, Vec3, Vec3)>,
    near: Near,
}

/// How one character moves.
struct Walk {
    core: Capsule,
    /// `core`, a little slimmer but as tall, for looking down past the walls it leans on.
    slim: Capsule,
    skin: f32,
    /// The cosine of the steepest floor.
    steepest: f32,
    /// Its angle in radians.
    limit: f32,
    controller: KinematicCharacterController,
    groups: InteractionGroups,
}

impl Walk {
    /// How far below its round end the steepest floor that it lies on may be, straight down.
    fn under(&self) -> f32 {
        let radius = self.core.radius + self.skin;
        ((radius + 0.005) / self.steepest).min(radius * 4.0) - radius
    }

    /// What is left of the way after `hit`. A wall is followed but not climbed, and a floor isn't slid down.
    fn along(&self, hit: &ShapeCastHit, wanted: Vector, left: Vector) -> Vector {
        let (up, normal) = (Vector::Y, hit.normal1);
        // Away from the surface, level along it, and up or down it. What goes into it is lost.
        let split = |way: Vector| {
            let off = way.dot(normal);
            let along = way - off * normal;
            let level = normal.cross(up).try_normalize().unwrap_or_default();
            let level = along.dot(level) * level;
            (if off < 0.0 { Vector::ZERO } else { off * normal }, level, along - level)
        };
        let rises = up * up.dot(wanted);
        let (away, level, slope) = split(left);
        let angle = up.angle_between(normal);
        let climbs = up.dot(slope) > 0.0 && angle >= self.limit && up.dot(normal) >= 0.0 && up.dot(rises) <= 0.0;
        let slips = up.dot(slope) < 0.0 && angle <= self.limit && up.dot(split(wanted - rises).2) >= 0.0;
        let rest = if climbs || slips { level + away } else { away + level + slope };
        rest + normal * NUDGE
    }

    /// The same for one that touches more surfaces at once. Going along one of them leads into the other and back, and
    /// what is left of the way gets shorter each time. This is where that ends, without the twenty rounds.
    fn between(&self, touched: [Option<Vector>; 2], normal: Vector, left: Vector) -> Vector {
        let into = |other: Vector, way: Vector| other.dot(way) < -SHORTEST;
        let Some(other) = touched.into_iter().flatten().find(|other| into(*other, left)) else {
            return left;
        };
        let Some(edge) = other.cross(normal).try_normalize() else {
            return Vector::ZERO;
        };
        let rest = edge * edge.dot(left);
        let steep = |n: Vector| n.y >= 0.0 && n.y < self.steepest;
        if rest.y > SHORTEST && (steep(other) || steep(normal)) || touched.into_iter().flatten().any(|n| into(n, rest))
        {
            return Vector::ZERO;
        }
        rest + (other + normal) * NUDGE
    }
}

impl State {
    /// Makes sure that everything character `id` may run into on the way from `from` along `way` is on the list, and
    /// what is at most `more` off the way.
    fn look(&self, near: &mut Near, walk: &Walk, id: EntityId, (from, way): (Vec3, Vec3), more: f32) {
        let start = walk.core.compute_aabb(&Pose::from_translation(vector(from)));
        let space = start.merged(&start.translated(vector(way))).loosened(walk.skin + more);
        let test = |_: ColliderHandle, c: &Collider| !c.is_sensor();
        let queries = self.sim.queries(QueryFilter::default().groups(walk.groups).predicate(&test));
        // Its own parts are none of its business.
        let other = |handle: ColliderHandle| {
            let owner = self.owner(handle);
            let own = owner.is_some_and(|owner| {
                owner == id || self.records.get(&owner).is_some_and(|record| record.ancestors.contains(&id))
            });
            (!own).then_some(owner)
        };
        near.cover(&self.sim, &queries, other, space);
    }

    /// Where `motion` leads. This is what [`KinematicCharacterController::move_shape`] does without steps, snapping and
    /// bodies. The controller also searches for contacts around the capsule in every round, to find out whether it
    /// stands on something. Nobody here asks that, and it took longer than the sweeps. And it goes back and forth
    /// between two surfaces for up to twenty rounds, where [`Walk::between`] says at once what comes of it.
    fn sweep(
        &self,
        near: &mut Near,
        walk: &Walk,
        (id, platform): (EntityId, Option<EntityId>),
        from: Vec3,
        motion: Vec3,
        mut hits: impl FnMut(CharacterCollision),
    ) -> Vec3 {
        let (from, wanted) = (vector(from), vector(motion));
        let (mut moved, mut left) = (Vector::ZERO, wanted);
        // The surfaces it touches where it is now.
        let mut touched = [None; 2];
        for _ in 0..ROUNDS {
            let length = left.length();
            if length <= SHORTEST {
                break;
            }
            let way = left / length;
            self.look(near, walk, id, (vec3(moved + from), vec3(left)), LOOK);
            let (core, options) = (&walk.core, cast_to(length, walk.skin));
            let hit = near.cast(&self.sim, (core, core), platform, (moved + from, way), options);
            #[cfg(test)]
            self.compare(walk, (id, platform), core, (moved + from, way), options, &hit);
            let Some((handle, hit)) = hit else {
                moved += left;
                break;
            };
            moved += way * hit.time_of_impact;
            left -= way * hit.time_of_impact;
            hits(CharacterCollision {
                handle,
                character_pos: Pose::from_translation(moved + from),
                translation_applied: moved,
                translation_remaining: left,
                hit,
            });
            left = walk.along(&hit, wanted, left);
            if hit.time_of_impact > TOUCH {
                touched = [None; 2];
            }
            left = walk.between(touched, hit.normal1, left);
            touched = [Some(hit.normal1), touched[0]];
        }
        vec3(moved)
    }

    /// Holds a sweep to what rapier finds in the whole world.
    #[cfg(test)]
    fn compare(
        &self,
        walk: &Walk,
        (id, platform): (EntityId, Option<EntityId>),
        shape: &Capsule,
        (from, way): (Vector, Vector),
        options: rapier3d::parry::query::ShapeCastOptions,
        found: &Option<(ColliderHandle, ShapeCastHit)>,
    ) {
        use rapier3d::parry::query::{ClosestPoints, details::closest_points_segment_segment};
        if !crate::tests::COMPARE.get() {
            return;
        }
        let test = |handle: ColliderHandle, c: &Collider| {
            !c.is_sensor() && !self.belongs_to(handle, id) && (platform.is_none() || self.owner(handle) != platform)
        };
        let queries = self.sim.queries(QueryFilter::default().groups(walk.groups).predicate(&test));
        let expected = queries.cast_shape(&Pose::from_translation(from), way, shape, options);
        type Hit = (ColliderHandle, ShapeCastHit);
        let time = |hit: &Option<Hit>| hit.map_or(options.max_time_of_impact, |hit| hit.1.time_of_impact);
        // How far the skin is from something after a part of the way.
        let gap = |handle: ColliderHandle, time: f32| {
            let there = Pose::from_translation(from + way * time);
            let other = &self.sim.colliders[handle];
            let between = there.inv_mul(other.position());
            let free = shape.radius + options.target_distance;
            if let Some(capsule) = other.shape().as_capsule() {
                let line = capsule.segment.transformed(&between);
                let near = closest_points_segment_segment(&Pose::IDENTITY, &shape.segment, &line, f32::MAX);
                let ClosestPoints::WithinMargin(a, b) = near else { unreachable!() };
                return a.distance(b) - capsule.radius - free;
            }
            let contact = queries.dispatcher.contact(&between, &shape.segment, other.shape(), f32::MAX);
            contact.unwrap().unwrap().dist - free
        };
        let kind = match (found, &expected) {
            (None, None) => 0,
            // The very end of the way may count or not.
            (a, b) if (time(a) - time(b)).abs() < 1.0e-4 => usize::from(a.map(|a| a.0) != b.map(|b| b.0)),
            // Rapier's sweep now and then stops too early, by millimetres on a wide floor and at things it only passes.
            (_, Some((handle, hit))) if hit.time_of_impact < time(found) => {
                // It may already be inside, and then it must not go deeper.
                let least = gap(*handle, 0.0).min(0.0) - 1.0e-5;
                for part in 0..=16 {
                    let left = time(found) - hit.time_of_impact;
                    let gap = gap(*handle, hit.time_of_impact + left * part as f32 / 16.0);
                    assert!(gap > least, "a sweep finds {found:?} and goes {gap} into {hit:?}");
                }
                2
            }
            // Or it goes on into something.
            (Some((handle, hit)), _) => {
                let gap = gap(*handle, hit.time_of_impact);
                assert!(gap < 1.0e-4, "a sweep stops at {hit:?}, which is {gap} away, and not at {expected:?}");
                3
            }
            (None, Some(_)) => unreachable!("nothing is as late as the end of the way"),
        };
        crate::tests::CASTS.with_borrow_mut(|casts| casts[kind] += 1);
    }

    /// How to get out of whatever has moved into the character. The controller does the same when it is asked to move
    /// by nothing, and then searches for contacts twice more.
    fn way_out(&self, near: &mut Near, walk: &Walk, id: EntityId, from: Vec3) -> Vec3 {
        // No more than a quarter of its height in one go.
        let mut left = (walk.core.segment.length() + walk.core.radius * 2.0) * 0.25;
        let mut way = Vec3::ZERO;
        // Out of one thing may be into another.
        for _ in 0..4 {
            let mut inside = false;
            let around = walk.core.compute_aabb(&Pose::from_translation(vector(from + way))).loosened(walk.skin);
            self.look(near, walk, id, (from + way, Vec3::ZERO), LOOK);
            for index in 0..near.things.len() {
                if !near.meets(index, &around) {
                    continue;
                }
                let contact = near.contact(index, &self.sim, &walk.core, vector(from + way));
                let Some(contact) = contact.filter(|contact| contact.dist < -1.0e-5) else {
                    continue;
                };
                let push = (walk.skin - contact.dist).min(left);
                if push <= 0.0 {
                    return way;
                }
                way -= vec3(contact.normal1) * push;
                left -= push;
                inside = true;
            }
            if !inside {
                break;
            }
        }
        way
    }

    /// The first thing within `reach` below, and whether it holds the character.
    fn below(
        &self,
        near: &mut Near,
        walk: &Walk,
        id: EntityId,
        from: Vec3,
        reach: f32,
    ) -> Option<(f32, Option<Floor>)> {
        self.look(near, walk, id, (from, Vec3::NEG_Y * (reach + walk.under())), LOOK);
        let options = cast_to(reach, walk.skin);
        let hit = near.cast(&self.sim, (&walk.core, &walk.slim), None, (vector(from), -Vector::Y), options);
        #[cfg(test)]
        self.compare(walk, (id, None), &walk.slim, (vector(from), -Vector::Y), options, &hit);
        let (first, hit) = hit?;
        let radius = walk.core.radius + walk.skin;
        // The middle of the round end after the fall.
        let end = from + vec3(walk.core.segment.a) - Vec3::Y * hit.time_of_impact;
        let found = floor_under(walk, &self.sim, near, end, radius)
            .or_else(|| Some((first, floor_at(walk, &self.sim, near, &hit)?, vec3(hit.witness1))));
        let floor = found.and_then(|(collider, normal, point)| {
            let at = self.sim.colliders.get(collider)?.position();
            Some(Floor {
                normal,
                collider,
                entity: self.owner(collider)?,
                local: vec3(at.inverse_transform_point(vector(point))),
                point,
                rotation: quat(at.rotation),
            })
        });
        Some((hit.time_of_impact, floor))
    }

    pub fn step_character(&mut self, id: EntityId, dt: f32) {
        let Some(record) = self.records.get_mut(&id) else {
            return;
        };
        let (mut place, body) = (record.place, record.body);
        let collider = crate::sync::walks_in(record);
        let Some(mut c) = record.character.take() else {
            return;
        };
        let mut velocity = c.component.velocity;
        let leaving = std::mem::take(&mut c.leaving);
        let Some([radius, height, x, y, z]) = c.hull else {
            // Nothing to run into things with.
            place.position += velocity * dt;
            c.went = velocity;
            (c.floor, c.on_wall, c.on_ceiling) = (None, false, false);
            c.platform_velocity = Vec3::ZERO;
            (c.feet, c.lag, c.lag_speed) = (place.position.y, 0.0, 0.0);
            self.touch(id, &mut c.touching, &mut Vec::new(), place.position);
            return self.finish_character(id, c, place, body);
        };

        let settings = &c.component;
        // The radius is never so small that nothing is left between the two, see `LEAST_RADIUS` in sync.rs.
        let skin = settings.skin_width.clamp(0.001, radius * 0.5);
        let slim = (radius - skin) * 0.02;
        let limit = (settings.slope_limit.clamp(0.0, 89.0) + SLOPE_SLACK).to_radians();
        let step = settings.step_height.max(0.0);
        let groups = collider.and_then(|h| self.sim.colliders.get(h)).map(|c| c.collision_groups());
        let snap = settings.snap_distance.max(0.0);
        let walk = Walk {
            // The full capsule touches things, and this smaller one stays a skin away from them.
            core: Capsule::new_y(height * 0.5 - radius, radius - skin),
            slim: Capsule::new_y(height * 0.5 - radius + slim, radius - skin - slim),
            skin,
            // Rapier's cosine, because the platform's own may differ in the last bit.
            steepest: ComplexField::cos(limit),
            limit,
            controller: KinematicCharacterController {
                up: Vector::Y,
                offset: CharacterLength::Absolute(skin),
                slide: true,
                autostep: None,
                max_slope_climb_angle: limit,
                min_slope_slide_angle: limit,
                snap_to_ground: None,
                ..Default::default()
            },
            groups: groups.unwrap_or_default(),
        };
        let middle = Vec3::new(x, y, z);
        let mut at = place.position + place.rotation * middle;
        let feet_before = at.y - height * 0.5;
        let was = c.floor;

        let mut near = std::mem::take(&mut self.walk.near);
        near.forget();
        // All that a step may ask for, or it would look twice.
        let reach = Vec3::new(velocity.x * dt, step.max(velocity.y * dt), velocity.z * dt);
        let down = snap + walk.under() + (velocity.y * dt).min(0.0).abs();
        self.look(&mut near, &walk, id, (at - Vec3::Y * down, reach + Vec3::Y * down), LOOK * 2.0);

        // The platform's motion, at the point under the feet.
        c.platform_velocity = Vec3::ZERO;
        let mut carried = 0.0;
        if let Some((floor, now)) = was.and_then(|f| Some((f, self.sim.colliders.get(f.collider)?.position()))) {
            let motion = vec3(*now * vector(floor.local)) - floor.point;
            c.platform_velocity = motion / dt;
            if settings.inherit_platform {
                if motion.length_squared() > 1e-14 {
                    let moved = self.sweep(&mut near, &walk, (id, Some(floor.entity)), at, motion, |_| {});
                    at += moved;
                    carried = moved.y;
                }
                let turn = quat(now.rotation) * floor.rotation.inverse();
                // Only the part of it around Y.
                let turn = Vec3::new(0.0, turn.y, turn.w);
                if let Some(turn) = turn.try_normalize().filter(|t| t.y != 0.0) {
                    at -= place.rotation * middle;
                    place.rotation = (Quat::from_xyzw(0.0, turn.y, 0.0, turn.z) * place.rotation).normalize();
                    at += place.rotation * middle;
                }
            }
        }
        // Out of whatever has moved into the character.
        at += self.way_out(&mut near, &walk, id, at);

        let holds = was.filter(|_| !leaving);
        let motion = match holds {
            Some(floor) => {
                let flat = Vec3::new(velocity.x, 0.0, velocity.z) * dt;
                flat - Vec3::Y * (flat.dot(floor.normal) / floor.normal.y)
            }
            None => velocity * dt,
        };
        let mut hits = std::mem::take(&mut self.walk.hits);
        hits.clear();
        let mut moved = self.sweep(&mut near, &walk, (id, None), at, motion, |hit| hits.push(hit));

        // Down to the floor: as far as it snaps, or just the last bit of a fall.
        let start = at;
        at += moved;
        let mut floor = None;
        if holds.is_some() || !leaving && velocity.y <= 0.0 {
            let reach = if holds.is_some() { snap + (moved.y - motion.y).max(0.0) } else { LANDING };
            if let Some((fall, Some(found))) = self.below(&mut near, &walk, id, at, reach) {
                at.y -= fall;
                floor = Some(found);
            }
        }

        // Over what stopped it, if that is low enough.
        let flat = Vec3::new(motion.x, 0.0, motion.z);
        let enough = flat.length_squared();
        if holds.is_some() && step > 0.0 && moved.dot(flat) < enough * 0.95 {
            let up = self.sweep(&mut near, &walk, (id, None), start, Vec3::Y * step, |_| {});
            let mut raised = std::mem::take(&mut self.walk.raised);
            raised.clear();
            let over = up + self.sweep(&mut near, &walk, (id, None), start + up, flat, |hit| raised.push(hit));
            if over.dot(flat) > moved.dot(flat) + enough * 0.05 {
                let below = self.below(&mut near, &walk, id, start + over, over.y + snap);
                // A round capsule could slip over an edge that is higher than it was lifted.
                let highest = start.y - height * 0.5 + step + 0.001;
                if let Some((fall, Some(found))) = below.filter(|b| b.1.is_some_and(|f| f.point.y <= highest)) {
                    at = start + over - Vec3::Y * fall;
                    floor = Some(found);
                    // What it was lifted over isn't in its way. A wall that it slides along up there still is.
                    std::mem::swap(&mut hits, &mut raised);
                    moved = over;
                }
            }
            self.walk.raised = raised;
        }

        c.on_wall = false;
        c.on_ceiling = false;
        let asked = velocity;
        let mut touched = std::mem::take(&mut self.walk.touched);
        touched.clear();
        for hit in &hits {
            let normal = vec3(hit.hit.normal1);
            let Some(owner) = self.owner(hit.handle) else {
                continue;
            };
            touched.push((owner, vec3(hit.hit.witness1), -normal));
            if normal.y < -0.1 {
                c.on_ceiling |= asked.y > 0.0;
                velocity.y = velocity.y.min(0.0);
            }
            if normal.y >= walk.steepest {
                continue;
            }
            let toward = -Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero();
            let into = motion.dot(toward);
            if floor.is_some() || normal.y <= 0.0 {
                if into > 0.0 && moved.dot(toward) < into * 0.5 {
                    c.on_wall = true;
                    velocity -= toward * velocity.dot(toward).max(0.0);
                }
            } else {
                // On ground that is too steep it keeps the speed along the slope, but never upwards.
                velocity -= normal * velocity.dot(normal).min(0.0);
                velocity.y = velocity.y.min(asked.y.max(0.0));
            }
        }
        if let Some(found) = floor {
            touched.push((found.entity, found.point, -Vec3::Y));
            velocity.y = 0.0;
        }

        if c.component.inherit_platform {
            match (was, floor) {
                (Some(_), None) => velocity += c.platform_velocity,
                // The other way round, or a jump on a platform would end with its speed twice.
                (None, Some(found)) => {
                    let parent = self.sim.colliders.get(found.collider).and_then(|c| c.parent());
                    if let Some(body) = parent.and_then(|b| self.sim.bodies.get(b)) {
                        c.platform_velocity = vec3(body.velocity_at_point(vector(found.point)));
                        velocity -= Vec3::new(c.platform_velocity.x, 0.0, c.platform_velocity.z);
                    }
                }
                _ => {}
            }
        }

        // What the feet rose or fell by beside the slope of the floor was a step, and the camera takes its time.
        let feet = at.y - height * 0.5;
        if let (Some(from), Some(to)) = (holds, floor) {
            let way = at - start;
            let slope = |n: Vec3| -(way.x * n.x + way.z * n.z) / n.y;
            let rest = |n: Vec3| feet - feet_before - carried - slope(n);
            let (a, b) = (rest(from.normal), rest(to.normal));
            let most = 1.5 * step.max(snap);
            c.lag = (c.lag - if a.abs() < b.abs() { a } else { b }).clamp(-most, most);
        }
        let turn = SPRING * dt;
        // e⁻ˣ as a fraction, which has the same bits everywhere.
        let fade = 1.0 / (1.0 + turn + 0.48 * turn * turn + 0.235 * turn * turn * turn);
        let pull = (c.lag_speed + SPRING * c.lag) * dt;
        c.lag_speed = (c.lag_speed - SPRING * pull) * fade;
        c.lag = (c.lag + pull) * fade;

        c.went = (at - start) / dt;
        c.feet = feet;
        c.floor = floor;
        c.component.velocity = velocity;
        place.position = at - place.rotation * middle;
        self.walk.near = near;
        self.push_bodies(&walk, &hits, dt, c.component.push_force);
        self.touch(id, &mut c.touching, &mut touched, place.position);
        self.walk.hits = hits;
        self.walk.touched = touched;
        self.finish_character(id, c, place, body);
    }

    fn finish_character(
        &mut self,
        id: EntityId,
        c: Character,
        place: crate::solver::Place,
        body: Option<rapier3d::dynamics::RigidBodyHandle>,
    ) {
        let Some(record) = self.records.get_mut(&id) else {
            return;
        };
        let still = record.place == place;
        record.place = place;
        record.character = Some(c);
        if still {
            return;
        }
        // Where it is now, for the next character, the arms and the scripts.
        // Rapier begins a new list of changed bodies in each step.
        if let Some(body) = body.and_then(|b| rapier(|| self.sim.bodies.get_mut(b))) {
            body.set_position(place.pose(), true);
        }
        for handle in record.colliders.iter().filter_map(|c| c.handle) {
            if let Some(collider) = self.sim.colliders.get_mut(handle) {
                let local = collider.position_wrt_parent().copied().unwrap_or(Pose::IDENTITY);
                collider.set_position(place.pose() * local);
            }
            self.sim.refresh(handle);
        }
    }

    /// Rapier's exchange of momentum, for each body that was hit, up to what `force` does in one step.
    fn push_bodies(&mut self, walk: &Walk, hits: &[CharacterCollision], dt: f32, force: f32) {
        let mut left = force.max(0.0) * dt;
        for hit in hits {
            let Some(handle) = self.sim.colliders.get(hit.handle).and_then(|c| c.parent()) else {
                continue;
            };
            let Some(body) = self.sim.bodies.get(handle).filter(|b| b.is_dynamic()) else {
                continue;
            };
            let (before, mass) = (*body.vels(), body.mass());
            let only = |other: ColliderHandle, _: &Collider| other == hit.handle;
            let sim = &mut self.sim;
            let mut queries = sim.broad.as_query_pipeline_mut(
                &DefaultQueryDispatcher,
                &mut sim.bodies,
                &mut sim.colliders,
                QueryFilter::default().predicate(&only),
            );
            rapier(|| {
                walk.controller.solve_character_collision_impulses(dt, &mut queries, &walk.core, MASS, [hit]);
            });
            let Some(body) = sim.bodies.get_mut(handle) else {
                continue;
            };
            let mut after = *body.vels();
            let impulse = (after.linvel - before.linvel).length() * mass;
            if impulse > left {
                let part = left / impulse;
                after.linvel = before.linvel + (after.linvel - before.linvel) * part;
                after.angvel = before.angvel + (after.angvel - before.angvel) * part;
                body.set_vels(after, true);
            }
            left = (left - impulse).max(0.0);
        }
    }

    fn touch(&mut self, id: EntityId, before: &mut Vec<EntityId>, now: &mut Vec<(EntityId, Vec3, Vec3)>, at: Vec3) {
        now.sort_by_key(|t| t.0);
        now.dedup_by_key(|t| t.0);
        for (other, point, normal) in now.iter().filter(|t| before.binary_search(&t.0).is_err()) {
            self.contacts.begin(id, *other, false, *point, *normal);
        }
        for other in before.iter().filter(|old| now.binary_search_by_key(old, |t| &t.0).is_err()) {
            self.contacts.end(id, *other, false, at);
        }
        before.clear();
        before.extend(now.iter().map(|t| t.0));
    }
}

/// The floor straight below, if the round end of the capsule lies on it: its collider, its normal and the
/// point where they touch.
///
/// A sweep's normal is off by a degree now and then, and once in a long while points anywhere. A ray's
/// is exact.
fn floor_under(walk: &Walk, sim: &Sim, near: &Near, end: Vec3, radius: f32) -> Option<(ColliderHandle, Vec3, Vec3)> {
    let ray = Ray::new(vector(end), -Vector::Y);
    let (collider, face) = near.ray(sim, &ray, radius + walk.under())?;
    let normal = vec3(face.normal);
    // How far the plane of the face is from the middle of the round end.
    let away = face.time_of_impact * normal.y;
    (normal.y >= walk.steepest && (away - radius).abs() < 0.005).then_some((collider, normal, end - normal * radius))
}

/// The normal of the floor that a sweep has hit somewhere else, such as on the edge of a step.
fn floor_at(walk: &Walk, sim: &Sim, near: &Near, hit: &ShapeCastHit) -> Option<Vec3> {
    let normal = vec3(hit.normal1);
    if normal.y < EDGE {
        return None;
    }
    // Down onto the face, a little inside its edge. At a corner that may be beside another edge, so it also
    // tries to both sides.
    let inward = -Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero() * 0.01;
    let beside = inward.cross(Vec3::Y);
    let mut lies = false;
    for way in [inward, inward + beside, inward - beside] {
        let ray = Ray::new(vector(vec3(hit.witness1) + way + Vec3::Y * 0.05), -Vector::Y);
        let Some((_, face)) = near.ray(sim, &ray, 0.1) else {
            continue;
        };
        let level = (face.time_of_impact - 0.05).abs() < 0.02;
        let face = vec3(face.normal);
        if level && face.y >= walk.steepest {
            return Some(face);
        }
        lies |= level && face.dot(normal) > 0.995;
    }
    // The top of a ridge or the tip of something, but not a face that is too steep.
    (!lies && normal.y >= walk.steepest).then_some(normal)
}
