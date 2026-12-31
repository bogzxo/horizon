//! What the weather does to bodies: the push of the wind, and the grip of a wet or a painted floor. Without weather and
//! without a painted ground it changes nothing.

use glam::Vec3;
use horizon_nature::{SurfaceType, WeatherNow};
use horizon_scene::{EntityId, World};
use rapier3d::dynamics::RigidBodyHandle;
use rapier3d::geometry::{Collider, ColliderHandle};

use crate::contacts::deepest;
use crate::convert::{quat, vec3, vector};
use crate::solver::{Kind, Record, State};
use crate::{ALL_LAYERS, Kinds3D};

/// Newtons on a square metre that stands across an air of one metre a second. They grow with the square of the speed.
const PRESSURE: f32 = 0.6;
/// The part of its hold from which on the wind takes something along that lies still. With less than that it may sleep, because
/// otherwise nothing would ever come to rest outside.
const TAKES: f32 = 0.5;
/// The same for what hangs on a joint. A sign swings in a breeze.
const SWINGS: f32 = 0.05;
/// Of all that sleeps, one in so many is asked in each step whether the wind takes it. A gust lasts longer.
const ASKED: usize = 8;
/// Seconds for which the wind pushes something that doesn't move, until that counts as standing firm.
const TRIES: f32 = 0.5;
/// What stands firm is pushed again by a wind that is by so much stronger than the one it has withstood. Each time that it stands firm
/// again this doubles, because then something is in its way.
const STRONGER: f32 = 0.1;
/// Into so many directions a quarter turn is divided, for how much of the wind gets to a place.
const WAYS: f32 = 32.0;
/// Metres something moves until it is asked anew how much of the wind gets there. The end of a wall is a matter of centimetres.
const STEP: f32 = 0.05;
/// Metres and radians a second below which something lies still.
const STILL: f32 = 0.05;
/// Metres behind a wall after which the wind is as strong as anywhere.
const LEE: f32 = 6.0;
/// Metres in which a wall and a roof make a room, where there is no wind at all.
const ROOM: f32 = 40.0;
/// Metres up to the last roof that keeps the rain off.
pub const SKY: f32 = 200.0;
/// How much of its grip a soaked floor loses.
const SLIPPERY: f32 = 0.3;
/// Metres something moves, and how much wetter it gets, until it is asked anew what lies below it.
const MOVED: f32 = 0.25;
const WETTER: f32 = 0.05;

/// What hold a body has where it lies.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Grip {
    /// Where it was when that was found out, and how wet it was outside.
    asked: Option<(Vec3, f32)>,
    /// How much more friction it has than its component says, as a part of that. Below 0 it is less.
    more: f32,
}

impl Grip {
    pub fn of(&self, friction: f32) -> f32 {
        friction * (1.0 + self.more)
    }
}

/// What a body knows of the wind at its place. Finding out takes rays, and what leans against a wall would be kept awake by a wind that
/// can't move it. So it is asked again when the body has moved, when something that stands still has changed near it, or when the wind
/// is stronger than any before.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Lee {
    at: Vec3,
    /// How much of the wind gets there, by the number of its direction.
    shares: Vec<(u8, f32)>,
    /// Seconds for which it has been pushed and didn't move.
    tried: f32,
    firm: Vec<Firm>,
}

/// How firm something stands when it is pushed in about one direction, in newtons.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
struct Firm {
    number: u8,
    /// The strongest push since `tried` is counted, and the one up to which it doesn't move.
    pushed: f32,
    stands: f32,
    /// How often it has withstood one.
    times: u8,
}

impl Lee {
    fn forget(&mut self) {
        self.tried = 0.0;
        self.shares.clear();
        self.firm.clear();
    }

    /// Forgets what it knew of another place.
    fn is_at(&mut self, at: Vec3) {
        if self.at.distance_squared(at) >= STEP * STEP {
            self.at = at;
            self.forget();
        }
    }

    /// It moves, so it stands firm no more.
    fn gives_way(&mut self) {
        self.tried = 0.0;
        self.firm.clear();
    }

    fn share(&mut self, wind: Vec3, find: impl FnOnce() -> f32) -> f32 {
        let number = (turn_of(wind) * WAYS) as u8;
        if let Some((_, share)) = self.shares.iter().find(|(known, _)| *known == number) {
            return *share;
        }
        let share = find();
        self.shares.push((number, share));
        share
    }

    /// It lies still and is pushed with so many newtons for `dt` seconds. Whether that is worth doing, since it might move.
    fn may_move(&mut self, along: Vec3, push: f32, dt: f32) -> bool {
        // An eighth of a turn each, with the axes in the middle.
        let number = (turn_of(along) * 2.0 + 0.5) as u8 % 8;
        let at = self.firm.iter().position(|firm| firm.number == number).unwrap_or_else(|| {
            self.firm.push(Firm { number, ..Firm::default() });
            self.firm.len() - 1
        });
        let firm = &mut self.firm[at];
        if push <= firm.stands {
            return false;
        }
        firm.pushed = firm.pushed.max(push);
        self.tried += dt;
        if self.tried >= TRIES {
            self.tried = 0.0;
            for firm in self.firm.iter_mut().filter(|firm| firm.pushed > 0.0) {
                firm.stands = firm.stands.max(firm.pushed * (1.0 + STRONGER * f32::from(1_u8 << firm.times)));
                (firm.pushed, firm.times) = (0.0, (firm.times + 1).min(7));
            }
        }
        true
    }
}

/// A direction on the ground, from 0 to 4 for a whole turn. It goes round a square in place of a circle, which is the same on every
/// computer.
fn turn_of(along: Vec3) -> f32 {
    let part = along.x / (along.x.abs() + along.z.abs()).max(f32::MIN_POSITIVE);
    if along.z >= 0.0 { 1.0 - part } else { 3.0 + part }
}

/// What the wind has to know of a body.
struct Sail {
    body: RigidBodyHandle,
    /// As in [`RigidBody3D::wind`](crate::RigidBody3D::wind).
    wind: f32,
    /// The part of its weight that the wind has to push with to take it along when it lies still.
    least: f32,
    /// How strongly it falls.
    falls: f32,
    /// On a joint. The wind can hold it at any angle, so it never stands firm.
    hangs: bool,
}

/// How strongly the wind pushes a body, in newtons.
struct Push {
    body: RigidBodyHandle,
    force: Vec3,
}

impl State {
    /// Before a step.
    pub fn feel_weather(&mut self, world: &World, kinds: Option<Kinds3D>, gravity: Vec3, dt: f32) {
        let now = world.resources.get::<WeatherNow>();
        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        ids.extend(self.lively().filter(|(_, record)| record.kind == Kind::Dynamic).map(|(id, _)| id));
        let wet = now.map_or(0.0, |now| now.outside().wetness);
        for id in &ids {
            self.find_grip(world, kinds, *id, wet);
        }
        if let Some(now) = now.filter(|now| now.blowing().blows()) {
            // One that the wind takes along is found by rapier as any other that is woken.
            let turn = self.syncs as usize;
            ids.extend(self.resting.iter().filter(|id| turn.wrapping_add(id.index()).is_multiple_of(ASKED)));
            // Which of them sleep is forgotten when a world goes back, and rapier must hear of them in the same order again.
            ids.sort_unstable();
            for id in &ids {
                let Some(record) = self.records.get_mut(id) else { continue };
                let mut lee = std::mem::take(&mut record.lee);
                let push = self.records.get(id).and_then(|record| self.push_on(record, &mut lee, now, gravity.length(), dt));
                if let Some(record) = self.records.get_mut(id) {
                    record.lee = lee;
                }
                let Some(push) = push else { continue };
                if let Some(body) = self.sim.bodies.get_mut(push.body) {
                    body.apply_impulse(vector(push.force * dt), true);
                }
            }
            self.blow_on_pieces(now, gravity.length(), dt);
        }
        self.ids = ids;
    }

    /// The same for the parts of what is broken. A splinter flies away where a crate stays.
    fn blow_on_pieces(&mut self, now: &WeatherNow, gravity: f32, dt: f32) {
        let mut pushes = Vec::new();
        // The wind asks the ground and the bodies, and nothing of this.
        let mut breakables = std::mem::take(&mut self.breakables);
        for (id, thing) in &mut breakables {
            let rigid = self.records.get(id).and_then(|record| record.rigid.as_ref());
            let wind = rigid.map_or(1.0, |rigid| rigid.wind);
            let least = TAKES * thing.friction();
            for (number, body, half, lee) in thing.sails() {
                let Some(there) = self.sim.bodies.get(body) else { continue };
                if there.is_sleeping() && !(self.syncs as usize).wrapping_add(number).is_multiple_of(ASKED) {
                    continue;
                }
                let turn = quat(*there.rotation());
                // All pieces of a part lie in the space of its body.
                let area = |along: Vec3| across_box(half, turn.inverse() * along);
                let sail = Sail { body, wind, least, falls: there.gravity_scale(), hangs: false };
                pushes.extend(self.blown(&sail, lee, area, now, gravity, dt));
            }
        }
        self.breakables = breakables;
        for push in pushes {
            if let Some(body) = self.sim.bodies.get_mut(push.body) {
                body.apply_impulse(vector(push.force * dt), true);
            }
        }
    }

    /// After a step: what has a wall or a roof near it that came, went or changed has to find out anew how much wind it gets.
    pub fn feel_changes(&mut self) {
        let boxes = self.ground.untold();
        if boxes.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let near = |at: Vec3| {
            let is_in = |(low, high): &(Vec3, Vec3)| at.cmpge(*low - ROOM).all() && at.cmple(*high + ROOM).all();
            boxes.as_ref().is_none_or(|boxes| boxes.iter().any(is_in))
        };
        let own = self.records.values_mut().map(|record| &mut record.lee);
        let pieces = self.breakables.values_mut().flat_map(|thing| thing.sails()).map(|(.., lee)| lee);
        for lee in own.chain(pieces).filter(|lee| !lee.shares.is_empty() && near(lee.at)) {
            lee.forget();
        }
    }

    fn push_on(&self, record: &Record, lee: &mut Lee, now: &WeatherNow, gravity: f32, dt: f32) -> Option<Push> {
        let (body, rigid) = (record.body?, record.rigid.as_ref()?);
        let least = if record.joint.is_some() { SWINGS } else { TAKES * record.colliders.first().map_or(0.0, |own| record.friction_of(own)) };
        let sail = Sail { body, wind: rigid.wind, least, falls: rigid.gravity_scale, hangs: record.joint.is_some() };
        let area = |along| {
            let solid = record.colliders.iter().filter_map(|c| self.sim.colliders.get(c.handle?)).filter(|c| !c.is_sensor());
            solid.map(|collider| across(collider, along)).sum()
        };
        self.blown(&sail, lee, area, now, gravity, dt)
    }

    /// `area` says how many square metres it has across a direction.
    fn blown(&self, sail: &Sail, lee: &mut Lee, area: impl Fn(Vec3) -> f32, now: &WeatherNow, gravity: f32, dt: f32) -> Option<Push> {
        let body = self.sim.bodies.get(sail.body).filter(|body| body.is_dynamic() && body.mass() > 0.0)?;
        let (at, moves) = (vec3(body.center_of_mass()), vec3(body.linvel()));
        let wind = now.wind_at(at);
        let air = wind - moves;
        let speed = air.length();
        if speed <= 0.0 {
            return None;
        }
        let along = air / speed;
        let open = PRESSURE * area(along) * speed * speed * sail.wind.max(0.0);

        let lies = body.is_sleeping() || moves.length() < STILL && vec3(body.angvel()).length() < STILL;
        let hold = sail.least * body.mass() * gravity * sail.falls.abs();
        lee.is_at(at);
        #[cfg(test)]
        if tests::ANEW.get() {
            lee.forget();
        }
        if !lies {
            lee.gives_way();
        } else if open <= hold {
            return None;
        }
        // Only now, because it takes rays.
        let force = open * lee.share(wind, || self.share_of_wind(at, wind));
        if lies && (force <= hold || !sail.hangs && !lee.may_move(along, force, dt)) {
            return None;
        }
        // Paper gets as fast as the air, and never faster.
        let most = 0.5 * body.mass() * speed / dt;
        (force > 0.0).then(|| Push { body: sail.body, force: along * force.min(most) })
    }

    /// How much of the wind gets to a place, from 0 behind a wall and in a room to 1.
    fn share_of_wind(&self, at: Vec3, wind: Vec3) -> f32 {
        #[cfg(test)]
        tests::RAYS.set(tests::RAYS.get() + 1);
        let Some(from) = (-wind.with_y(0.0)).try_normalize() else { return 1.0 };
        let Some(wall) = self.still_thing(at, from, ROOM, ALL_LAYERS) else { return 1.0 };
        if self.is_below(at, ROOM) {
            return 0.0;
        }
        (wall.distance / LEE).min(1.0).powi(2)
    }

    /// Looks at what a body lies on, and gives it the grip that goes with it. Rapier has one friction for a whole collider, and
    /// a floor can be painted with gravel here and ice there, or be wet outside and dry below a roof. So the body has it.
    fn find_grip(&mut self, world: &World, kinds: Option<Kinds3D>, id: EntityId, wet: f32) {
        let Some(record) = self.records.get(&id) else { return };
        let Some(body) = record.body.and_then(|body| self.sim.bodies.get(body)).filter(|body| !body.is_sleeping()) else { return };
        let at = vec3(body.translation());
        let same = |(there, was): (Vec3, f32)| there.distance_squared(at) < MOVED * MOVED && (was - wet).abs() < WETTER;
        if record.grip.asked.is_some_and(same) {
            return;
        }
        // In the air it keeps what it had.
        let Some((floor, owner, place)) = self.lies_on(record) else { return };
        let own = floor.friction();
        let dry = kinds.and_then(|kinds| kinds(world, owner, Some(place)).known()).map_or(own, |kind| kind.facts().friction);
        let is_wet = wet > 0.0 && !self.is_below(place, SKY);
        let here = if is_wet { dry * (1.0 - SLIPPERY * wet) } else { dry };
        // The two of a contact are multiplied and the root taken, so this makes up for what the floor has.
        let more = if own > 1e-3 && here != own { (here / own).min(16.0) - 1.0 } else { 0.0 };
        let Some(record) = self.records.get_mut(&id) else { return };
        let changed = record.grip.more != more;
        record.grip = Grip { asked: Some((at, wet)), more };
        if !changed {
            return;
        }
        for own in &record.colliders {
            if let Some(collider) = own.handle.and_then(|handle| self.sim.colliders.get_mut(handle)) {
                collider.set_friction(record.friction_of(own));
            }
        }
    }

    /// The lowest place at which a body touches something that stands still.
    fn lies_on(&self, record: &Record) -> Option<(&Collider, EntityId, Vec3)> {
        let sim = &self.sim;
        let own = record.colliders.iter().filter_map(|c| c.handle);
        let pairs = own.flat_map(|own| sim.narrow.contact_pairs_with(own).map(move |pair| (own, pair)));
        let touched = pairs.filter(|(_, pair)| pair.has_any_active_contact()).filter_map(|(own, pair)| {
            let other: ColliderHandle = if pair.collider1 == own { pair.collider2 } else { pair.collider1 };
            let collider = sim.colliders.get(other).filter(|collider| collider.parent().is_none())?;
            Some((collider, other, deepest(&sim.colliders, pair)?.0))
        });
        // Nothing says in which order they come.
        let order = |other: &ColliderHandle| other.into_raw_parts();
        let (collider, handle, place) =
            touched.min_by(|(_, a, low), (_, b, other)| low.y.total_cmp(&other.y).then_with(|| order(a).cmp(&order(b))))?;
        Some((collider, self.owner(handle)?, place))
    }
}

/// Square metres that a collider has across a direction, by the box around it.
fn across(collider: &Collider, along: Vec3) -> f32 {
    let shape = collider.shape();
    if let Some(ball) = shape.as_ball() {
        return std::f32::consts::PI * ball.radius * ball.radius;
    }
    let half = vec3(shape.compute_local_aabb().half_extents());
    across_box(half, quat(collider.position().rotation).inverse() * along)
}

/// The same for a box with these half sides, in its own space.
fn across_box(half: Vec3, along: Vec3) -> f32 {
    let along = along.abs();
    4.0 * (along.x * half.y * half.z + along.y * half.x * half.z + along.z * half.x * half.y)
}

/// What the collider of an entity is made of, whoever says it.
pub fn kind_of(world: &World, kinds: Option<Kinds3D>, id: EntityId, own: SurfaceType) -> Option<SurfaceType> {
    own.known().or_else(|| kinds?(world, id, None).known())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use horizon_nature::Weather;
    use horizon_scene::{Spatial, Transform3D};

    use super::*;
    use crate::{Collider3D, Physics3D, RigidBody3D};

    const DT: f32 = 1.0 / 60.0;

    thread_local! {
        /// How often it was looked up how much of the wind gets to a place.
        pub static RAYS: Cell<usize> = const { Cell::new(0) };
        /// Asks for the wind in every step, to compare with.
        pub static ANEW: Cell<bool> = const { Cell::new(false) };
    }

    fn put(world: &mut World, name: &str, at: Vec3, collider: Collider3D) -> EntityId {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
        world.add(id, collider);
        id
    }

    /// A floor whose top is at zero.
    fn yard(weather: Option<Weather>) -> World {
        let mut world = World::new();
        if let Some(weather) = weather {
            let sky = world.spawn("Sky");
            world.add(sky, weather);
        }
        put(&mut world, "Floor", Vec3::NEG_Y * 0.5, Collider3D { size: Vec3::new(200.0, 1.0, 200.0), ..Default::default() });
        world
    }

    fn crate_of(world: &mut World, at: Vec3, mass: f32) -> EntityId {
        let id = put(world, "Crate", at + Vec3::Y * 0.5, Collider3D::default());
        world.add(id, RigidBody3D { mass: Some(mass), ..Default::default() });
        id
    }

    fn go_on(world: &mut World, seconds: f32) {
        for _ in 0..(seconds / DT).round() as u32 {
            world.fixed_update(DT);
        }
    }

    fn place(world: &World, id: EntityId) -> Vec3 {
        world.entity(id).and_then(|entity| entity.transform3d()).expect("a pose").position
    }

    fn sleeps(world: &World, id: EntityId) -> bool {
        world.resources.get::<Physics3D>().unwrap().state().resting.contains(&id)
    }

    fn gale() -> Weather {
        Weather { wind: 1.0, ..Default::default() }
    }

    #[test]
    fn the_wind_takes_a_box_along_and_leaves_a_heavy_one() {
        let mut world = yard(Some(gale()));
        let (light, heavy) = (crate_of(&mut world, Vec3::ZERO, 5.0), crate_of(&mut world, Vec3::Z * 20.0, 400.0));
        go_on(&mut world, 4.0);
        assert!(place(&world, light).x > 3.0, "{}", place(&world, light));
        assert!((place(&world, heavy) - Vec3::new(0.0, 0.5, 20.0)).length() < 0.01, "{}", place(&world, heavy));
        assert!(sleeps(&world, heavy) && !sleeps(&world, light));
    }

    #[test]
    fn a_gust_wakes_what_has_come_to_rest() {
        let mut world = yard(None);
        let id = crate_of(&mut world, Vec3::ZERO, 5.0);
        go_on(&mut world, 4.0);
        assert!(sleeps(&world, id));
        let sky = world.spawn("Sky");
        world.add(sky, gale());
        go_on(&mut world, 4.0);
        assert!(place(&world, id).x > 2.0, "{}", place(&world, id));
    }

    /// The wind can take the crate along, but there is a wall in its way and one on each side.
    #[test]
    fn what_leans_against_a_wall_sleeps_in_the_wind_until_the_wall_is_gone() {
        let run = |saved: bool| {
            let mut world = yard(Some(gale()));
            let wall = put(&mut world, "Wall", Vec3::new(1.0, 1.0, 0.0), Collider3D { size: Vec3::new(0.8, 2.0, 4.0), ..Default::default() });
            for side in [-0.6, 0.6] {
                put(&mut world, "Side", Vec3::new(0.0, 0.5, side), Collider3D { size: Vec3::new(1.0, 1.0, 0.1), ..Default::default() });
            }
            let id = crate_of(&mut world, Vec3::ZERO, 5.0);
            go_on(&mut world, 1.0);
            if saved {
                let physics = world.resources.get_mut::<Physics3D>().unwrap();
                let (mut bytes, shapes) = (Vec::new(), physics.shapes().clone());
                physics.encode(&mut bytes);
                physics.decode(&bytes, &shapes).unwrap();
            }
            go_on(&mut world, 9.0);
            let asleep = (0..600).filter(|_| {
                world.fixed_update(DT);
                sleeps(&world, id)
            });
            let asleep = asleep.count();
            assert!(asleep > 400, "the wind keeps it awake although it can't move it, asleep in {asleep} of 600 steps");
            assert!(place(&world, id).x.abs() < 0.2, "{}", place(&world, id));
            world.destroy(wall);
            go_on(&mut world, 4.0);
            assert!(place(&world, id).x > 2.0, "{}", place(&world, id));
            place(&world, id).to_array().map(f32::to_bits)
        };
        assert_eq!(run(false), run(true), "it goes on in another way after it was saved");
    }

    #[test]
    fn what_lies_still_asks_for_its_shelter_once() {
        let mut world = yard(Some(gale()));
        let wall = put(&mut world, "Wall", Vec3::new(-1.0, 2.0, 0.0), Collider3D { size: Vec3::new(0.2, 4.0, 10.0), ..Default::default() });
        let id = crate_of(&mut world, Vec3::ZERO, 5.0);
        go_on(&mut world, 4.0);
        RAYS.set(0);
        go_on(&mut world, 10.0);
        assert!(sleeps(&world, id) && RAYS.get() <= WAYS as usize, "{} times", RAYS.get());
        // Far away nothing changes for it, and without its wall everything does.
        put(&mut world, "Shed", Vec3::X * 90.0, Collider3D::default());
        go_on(&mut world, 1.0);
        assert!(RAYS.get() <= WAYS as usize, "{} times", RAYS.get());
        world.destroy(wall);
        go_on(&mut world, 4.0);
        assert!(place(&world, id).x > 2.0, "{}", place(&world, id));
    }

    /// Crates slide out from behind a wall, each a little further on than the one before it.
    #[test]
    fn what_slides_has_the_wind_of_its_place() {
        let run = |anew: bool| {
            ANEW.set(anew);
            let mut world = yard(Some(gale()));
            put(&mut world, "Wall", Vec3::new(-1.0, 2.0, 0.0), Collider3D { size: Vec3::new(0.2, 4.0, 10.0), ..Default::default() });
            let ids: Vec<_> = (0..6).map(|n| crate_of(&mut world, Vec3::new(n as f32 * 3.0, 0.0, 2.0 + n as f32 * 0.07), 8.0)).collect();
            go_on(&mut world, 0.5);
            for id in &ids {
                world.get_mut::<RigidBody3D>(*id).unwrap().velocity = Vec3::Z * 5.0;
            }
            go_on(&mut world, 3.0);
            ANEW.set(false);
            ids.iter().map(|id| place(&world, *id)).collect::<Vec<_>>()
        };
        let (kept, anew) = (run(false), run(true));
        let off: Vec<f32> = kept.iter().zip(&anew).map(|(a, b)| a.distance(*b)).collect();
        assert!(off.iter().all(|off| *off < 0.05), "{off:?}");
    }

    /// Signs that hang on a hinge, light and heavy, in gusts and in a wind that never changes. That one holds them at an angle.
    #[test]
    fn a_sign_hangs_in_the_wind_as_if_it_asked_in_every_step() {
        let run = |anew: bool, weather: Weather, mass: f32| {
            ANEW.set(anew);
            let mut world = yard(Some(weather));
            let sign = Collider3D { size: Vec3::new(0.04, 0.6, 0.8), ..Default::default() };
            let id = put(&mut world, "Sign", Vec3::Y * 3.0, sign);
            world.add(id, RigidBody3D { mass: Some(mass), ..Default::default() });
            world.add(id, crate::Joint3D { anchor: Vec3::Y * 0.3, axis: Vec3::Z, damping: 0.4 * mass, ..Default::default() });
            go_on(&mut world, 5.0);
            // How far out it hangs, in each step of 20 seconds.
            let out: Vec<f32> = (0..1200)
                .map(|_| {
                    world.fixed_update(DT);
                    place(&world, id).x
                })
                .collect();
            ANEW.set(false);
            let mean = out.iter().sum::<f32>() / out.len() as f32;
            let way: f32 = out.windows(2).map(|pair| (pair[1] - pair[0]).abs()).sum();
            (mean, way)
        };
        for (name, weather) in [("gusts", Weather { wind: 0.4, ..Default::default() }), ("steady", Weather { wind: 0.4, gusts: 0.0, ..Default::default() })] {
            for mass in [2.0, 6.0, 20.0] {
                let (kept, anew) = (run(false, weather.clone(), mass), run(true, weather.clone(), mass));
                assert!((kept.0 - anew.0).abs() < 0.01 && (kept.1 - anew.1).abs() < 0.02 + 0.1 * anew.1, "{name}, {mass} kg: {kept:?} and {anew:?}");
            }
        }
    }

    /// Sheets that the wind presses against a wall, a metre above the ground.
    #[test]
    fn paper_at_a_wall_slips_down_as_if_it_asked_in_every_step() {
        let run = |anew: bool, weather: Weather, friction: f32| {
            ANEW.set(anew);
            let mut world = yard(Some(weather));
            let wall = Collider3D { size: Vec3::new(1.0, 4.0, 10.0), ..Default::default() };
            put(&mut world, "Wall", Vec3::new(0.5, 2.0, 0.0), wall);
            let sheet = Collider3D { size: Vec3::new(0.02, 0.3, 0.3), ..Default::default() };
            let ids: Vec<_> = (0..3)
                .map(|n| {
                    let id = put(&mut world, "Sheet", Vec3::new(-0.011, 1.5, n as f32 * 2.0 - 2.0), sheet.clone());
                    world.add(id, RigidBody3D { mass: Some(0.05 + n as f32 * 0.05), friction: Some(friction), ..Default::default() });
                    id
                })
                .collect();
            go_on(&mut world, 21.0);
            ANEW.set(false);
            ids.iter().map(|id| place(&world, *id).y).collect::<Vec<_>>()
        };
        for (wind, gusts) in [(0.6, 0.0), (0.6, 1.0), (0.9, 0.0)] {
            for friction in [0.5, 0.9] {
                let weather = Weather { wind, gusts, ..Default::default() };
                let (kept, anew) = (run(false, weather.clone(), friction), run(true, weather, friction));
                assert!(kept.iter().zip(&anew).all(|(a, b)| (a - b).abs() < 0.01), "{wind} {gusts} {friction}: {kept:?} and {anew:?}");
            }
        }
    }

    #[test]
    fn there_is_less_wind_behind_a_wall_and_none_in_a_room() {
        let mut world = yard(Some(gale()));
        let wall = Collider3D { size: Vec3::new(0.2, 4.0, 10.0), ..Default::default() };
        // One right behind it, and one far behind it with a roof above.
        put(&mut world, "Wall", Vec3::new(-1.5, 2.0, 0.0), wall.clone());
        put(&mut world, "Wall", Vec3::new(-10.0, 2.0, 40.0), wall);
        put(&mut world, "Roof", Vec3::new(0.0, 4.0, 40.0), Collider3D { size: Vec3::new(20.0, 0.2, 10.0), ..Default::default() });
        let (behind, inside) = (crate_of(&mut world, Vec3::ZERO, 10.0), crate_of(&mut world, Vec3::Z * 40.0, 1.0));
        go_on(&mut world, 4.0);
        assert!(place(&world, behind).x.abs() < 0.01 && place(&world, inside).x.abs() < 0.01);
    }

    /// A push of the same strength goes further on a wet floor, but not on one below a roof.
    #[test]
    fn a_wet_floor_is_slippery() {
        let slides = |rain: f32, roof: bool| {
            let mut world = yard(Some(Weather { rain, ..Default::default() }));
            if roof {
                put(&mut world, "Roof", Vec3::Y * 5.0, Collider3D { size: Vec3::new(50.0, 0.2, 50.0), ..Default::default() });
            }
            let id = crate_of(&mut world, Vec3::ZERO, 10.0);
            go_on(&mut world, 0.5);
            world.get_mut::<RigidBody3D>(id).unwrap().velocity = Vec3::X * 4.0;
            go_on(&mut world, 3.0);
            place(&world, id).x
        };
        let (dry, wet, below) = (slides(0.0, false), slides(1.0, false), slides(1.0, true));
        assert!(dry > 1.0 && wet > dry * 1.1, "{dry} {wet}");
        assert_eq!(below.to_bits(), dry.to_bits());
    }

    #[test]
    fn a_body_feels_as_much_wind_as_it_says() {
        let mut world = yard(Some(gale()));
        let id = crate_of(&mut world, Vec3::ZERO, 5.0);
        world.get_mut::<RigidBody3D>(id).unwrap().wind = 0.0;
        go_on(&mut world, 3.0);
        assert!(place(&world, id).x.abs() < 0.01 && sleeps(&world, id));
    }

    /// What moves is no roof, and neither is what a place lies in.
    #[test]
    fn rain_reaches_what_has_no_roof() {
        let mut world = yard(None);
        crate_of(&mut world, Vec3::ZERO, 5.0);
        put(&mut world, "Roof", Vec3::new(20.0, 4.0, 0.0), Collider3D { size: Vec3::new(6.0, 1.0, 6.0), ..Default::default() });
        go_on(&mut world, 0.1);
        let physics = world.resources.get::<Physics3D>().unwrap();
        for (place, reaches) in [
            (Vec3::X * 5.0, true),
            (Vec3::Y * 0.2, true),
            (Vec3::Y * -0.5, true),
            (Vec3::new(20.0, 1.0, 0.0), false),
            (Vec3::new(20.0, 4.0, 0.0), true),
            (Vec3::new(20.0, 5.0, 0.0), true),
        ] {
            assert_eq!(physics.reaches(place), reaches, "{place}");
        }
    }

    /// Weather without wind and rain changes no bit.
    #[test]
    fn a_calm_day_is_as_no_weather() {
        let run = |weather| {
            let mut world = yard(weather);
            let id = crate_of(&mut world, Vec3::Y * 3.0, 10.0);
            world.get_mut::<RigidBody3D>(id).unwrap().angular_velocity = Vec3::new(1.0, 2.0, 3.0);
            go_on(&mut world, 3.0);
            place(&world, id).to_array().map(f32::to_bits)
        };
        assert_eq!(run(None), run(Some(Weather::default())));
    }
}
