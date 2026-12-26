//! Walks a figure: picks the clips that go with how fast it goes and where, turns it, keeps it on its feet when something
//! pushes it, and carries out what a script orders, such as going to a place.

use std::sync::Arc;

use glam::{Quat, Vec2, Vec3};
use horizon_motion::{Role, Side};
use serde::{Deserialize, Serialize};

use crate::nature::turns;
use crate::physics3d::place;
use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::{Anatomy, Animator3D, Mesh3D, Ragdoll3D, RagdollState3D, Rigs3D};

mod balance;
mod bearing;
mod drives;
mod gaits;
mod hits;
mod settles;
#[cfg(test)]
mod tests;
mod trips;

use balance::Balance;
pub(super) use bearing::Bearing;
use bearing::Joints;
use gaits::{For, Gait, Gaits};
use hits::Hits;
use trips::Toes;

/// A model without legs that anybody knows walks and runs at these speeds, in units of the model a second.
const GUESSED: [f32; 3] = [1.5, 4.5, 7.5];
/// Pushes that wait for the next tick.
const MOST_PUSHES: usize = 16;

/// Walks the figure of a [`CharacterBody3D`](super::CharacterBody3D), with the [`Animator3D`] on it or below it. It goes by how fast the body really
/// moves, so a script sets the `velocity` of the body as it always does, or orders it to go somewhere.
///
/// Every clip may be left empty. Then the file is searched for one with a usual name, such as `Walk` or `Walk_Loop`. How fast and
/// which way a clip goes is seen from its feet, so nobody has to say it. Where no clip goes to the side, the legs turn into the
/// way and the trunk stays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Locomotion3D {
    /// The clip for standing. Empty takes one with a usual name, as for all of these.
    pub idle: String,
    /// The clip for walking ahead.
    pub walk: String,
    /// The clip for running.
    pub run: String,
    /// The clip for running as fast as it can.
    pub sprint: String,
    /// The clip for walking backwards. Without one the clip for walking ahead is played backwards.
    pub walk_back: String,
    /// The clip for walking to the left while looking ahead.
    pub step_left: String,
    /// The clip for walking to the right while looking ahead.
    pub step_right: String,
    /// The clip for standing crouched.
    pub crouch: String,
    /// The clip for walking crouched.
    pub crouch_walk: String,
    /// The clip for going up in the air.
    pub jump: String,
    /// The clip for coming down again.
    pub fall: String,
    /// Metres a second at which `walk_to` goes.
    pub walk_speed: f32,
    /// Metres a second at which `run_to` goes.
    pub run_speed: f32,
    /// How quickly it gets faster and slower on such a way, in metres a second for each second.
    pub acceleration: f32,
    /// Degrees a second by which it turns to where it goes or looks. With 0 a script turns it.
    pub turn_speed: f32,
    /// How sure-footed it is when something pushes it, from 0 for somebody who falls as soon as a step is needed, to 1.
    pub balance: f32,
    /// Whether it trips over loose things in its way, and when it is faster than a walk also over the edge of a kerb. Never on
    /// stairs and slopes.
    pub trips: bool,
    /// Whether it stands and walks crouched.
    pub crouching: bool,
    /// The places in the world that the body and the head alone are turned to.
    facing: Option<Vec3>,
    looks: Option<Vec3>,
    now: Now,
}

impl Default for Locomotion3D {
    fn default() -> Self {
        let none = String::new;
        Self {
            idle: none(),
            walk: none(),
            run: none(),
            sprint: none(),
            walk_back: none(),
            step_left: none(),
            step_right: none(),
            crouch: none(),
            crouch_walk: none(),
            jump: none(),
            fall: none(),
            walk_speed: 1.5,
            run_speed: 4.5,
            acceleration: 10.0,
            turn_speed: 540.0,
            balance: 0.5,
            trips: false,
            crouching: false,
            facing: None,
            looks: None,
            now: Now::default(),
        }
    }
}

/// Where it is in all of that. Directions over the ground have `y` for the z of the world.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Now {
    /// Where it was a tick before, and how fast it goes over what it stands on, averaged.
    was: Option<Vec3>,
    velocity: Vec2,
    /// Seconds in the air.
    aloft: f32,
    /// How far the legs are turned into the way, and whether they walk ahead there.
    legs: f32,
    ahead: bool,
    /// Radians a second by which it turns to the left.
    turns: f32,
    order: Option<Order>,
    /// Of the last order, and those that another one has taken the place of.
    number: u32,
    dropped: Vec<u32>,
    /// The `velocity` of the body after the last tick. If it isn't the same before the next one, a script steers it.
    left: Vec3,
    steered: bool,
    /// An order is through, and it still slows down.
    slows: bool,
    pushes: Vec<Push>,
    /// Metres a second by which a push carries it along that it can walk off.
    swept: Vec2,
    lost: Balance,
    /// How the trunk leans in the world, as an axis with the angle for its length, and how fast that changes.
    lean: [Vec3; 2],
    /// How far the arms are held out, in radians.
    arms: f32,
    /// The head is turned to a place.
    looks: bool,
    /// Both feet, for somebody whose clips don't move them, and how much they are held.
    feet: Option<[Foot; 2]>,
    held: f32,
    /// Limbs that give way because something hit them.
    hits: Hits,
    /// Its feet on their way, for what they run against, and seconds until it can trip again.
    toes: Toes,
    wary: f32,
    /// How far it is bent over while it runs on after that, as [`Balance::off`].
    bent: Vec2,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Push {
    /// Newton seconds, and where in the world. Without a place it is the chest.
    Impulse(Vec3, Option<Vec3>),
    /// Ordered, and just so strong that it can catch itself.
    Stumble { toward: Vec3, strength: f32 },
    /// Ordered as well. The way is for somebody who stands.
    Trip(Option<Vec3>),
    Falls,
}

/// Something a script wants. Each has a number, by which [`LocomotionEnds3D`] says how it ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Order {
    number: u32,
    what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum What {
    /// `nearest` is how near it has come, and `waits` for how long it hasn't come nearer.
    Go { to: Vec3, facing: Option<Vec3>, within: f32, speed: f32, nearest: f32, waits: f32 },
    /// Turns there within so many seconds, of which some are gone, or as fast as it does anyway.
    Turn { to: Vec3, seconds: Option<f32>, gone: f32 },
    /// `began` once the animator plays it.
    Play { clip: String, began: bool },
    /// Until it has its balance again.
    Stumble,
    /// Until it lies there.
    Fall,
    GetUp,
}

/// A foot that stays where it is in the world, or is on its way to another place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Foot {
    /// `x` and `z` of its ankle, and how that is turned. The clip says how high it is.
    at: Vec2,
    turn: Quat,
    high: f32,
    swing: Option<Swing>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Swing {
    from: (Vec2, Quat),
    /// `None` for one that goes to where the clip has the foot.
    to: Option<Vec2>,
    time: f32,
    seconds: f32,
}

/// The orders that ended in the last tick, with the entity and the number of each, and whether it was carried out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocomotionEnds3D(pub Vec<(EntityId, u32, bool)>);

/// Who is walked in this tick, and what is known of the models. Among the resources of a [`World`].
#[derive(Default)]
pub struct Locomotions3D {
    asked: Vec<EntityId>,
    known: Vec<Arc<Known>>,
}

/// What the clips and the joints of a model say, for one set of names. Everybody with that model shares it.
struct Known {
    rig: Arc<Rig>,
    anatomy: Arc<Anatomy>,
    named: [String; 11],
    /// Standing and crouched.
    gaits: [Gaits; 2],
    jump: String,
    fall: String,
    joints: Option<Joints>,
    /// What both feet hang on, see [`Rig::carriers_of`].
    carriers: Vec<bool>,
    /// The length of a leg, in the units of the model. Without one it is half as long as the model is high.
    leg: f32,
}

impl Known {
    fn of(rig: &Arc<Rig>, anatomy: &Arc<Anatomy>, own: &Locomotion3D) -> Self {
        let find = |what: For, named: &str| what.find(rig, named).to_owned();
        let feet = [Side::Left, Side::Right].map(|side| anatomy.joint(Role::Foot(side)));
        let rest = rig.joints_of(&rig.rest());
        let leg = feet[0].and_then(|foot| {
            let [top, middle] = anatomy.above(rig, foot)?;
            let far = |a: usize, b: usize| rest[a].translation.distance(rest[b].translation);
            Some(far(top, middle) + far(middle, foot))
        });
        let high = rest.iter().map(|place| place.translation.y).fold(0.0, f32::max);
        let leg = leg.filter(|leg| *leg > 0.0).unwrap_or(high * 0.5);
        let steps = |idle: &str, names: &[&str]| match feet {
            [Some(left), Some(right)] => Gaits::of(rig, anatomy, [left, right], leg, idle, names),
            _ => Gaits { idle: idle.into(), ..Default::default() },
        };
        let ahead = [(For::Walk, &own.walk), (For::Run, &own.run), (For::Sprint, &own.sprint)].map(|(what, own)| find(what, own));
        let beside = [(For::Back, &own.walk_back), (For::Left, &own.step_left), (For::Right, &own.step_right)];
        let beside = beside.map(|(what, own)| find(what, own));
        let all: Vec<&str> = ahead.iter().chain(&beside).map(String::as_str).collect();
        let mut stands = steps(&find(For::Idle, &own.idle), &all);
        let mut crouches = steps(&find(For::Crouch, &own.crouch), &[&find(For::CrouchWalk, &own.crouch_walk)]);
        if stands.is_empty() {
            let clips = ahead.iter().zip(GUESSED).filter_map(|(name, speed)| Some(Gait::guessed(rig, rig.clip(name)?, speed)));
            stands.ways[0] = clips.collect();
        }
        if crouches.is_empty() {
            crouches.ways.clone_from(&stands.ways);
        }
        if crouches.idle.is_empty() {
            crouches.idle.clone_from(&stands.idle);
        }
        Self {
            rig: rig.clone(),
            anatomy: anatomy.clone(),
            named: own.named().map(String::clone),
            gaits: [stands, crouches],
            jump: find(For::Jump, &own.jump),
            fall: find(For::Fall, &own.fall),
            joints: Joints::of(rig, anatomy),
            carriers: rig.carriers_of(feet.into_iter().flatten()),
            leg,
        }
    }

    /// Whether a clip is one of those that belong to walking and standing.
    fn is_own(&self, clip: &str) -> bool {
        let of_gaits = |gaits: &Gaits| gaits.idle == clip || gaits.ways.iter().flatten().any(|gait| gait.clip == clip);
        clip == self.jump || clip == self.fall || self.gaits.iter().any(of_gaits)
    }
}

/// What is known of the model of an entity. `None` while the model isn't there.
fn known_of(world: &mut World, model: EntityId, own: &Locomotion3D) -> Option<Arc<Known>> {
    let rigs = world.resources.get::<Rigs3D>()?;
    let asset = &world.get::<Mesh3D>(model)?.asset;
    let (rig, anatomy) = (rigs.get(asset)?, rigs.anatomy(asset)?);
    let is_it = |known: &&Arc<Known>| {
        let named = known.named.iter().zip(own.named()).all(|(known, own)| known == own);
        named && Arc::ptr_eq(&known.rig, rig) && Arc::ptr_eq(&known.anatomy, anatomy)
    };
    if let Some(known) = world.resources.get::<Locomotions3D>().and_then(|all| all.known.iter().find(is_it)) {
        return Some(known.clone());
    }
    let new = Arc::new(Known::of(rig, anatomy, own));
    let all = &mut world.resources.get_or_default::<Locomotions3D>().known;
    // A model that was cooked anew has other bones, and nobody else has the old ones any more.
    all.retain(|known| Arc::strong_count(&known.rig) > 1);
    all.push(new.clone());
    Some(new)
}

/// The model that an entity walks with: its own, or the nearest one below it that doesn't walk by itself.
fn model_of(world: &World, id: EntityId) -> Option<EntityId> {
    let mut level = vec![id];
    while !level.is_empty() {
        let is_it = |id: &&EntityId| world.get::<Animator3D>(**id).is_some() && world.get::<Mesh3D>(**id).is_some();
        if let Some(found) = level.iter().find(is_it) {
            return Some(*found);
        }
        let below = level.iter().flat_map(|id| world.children_of(*id).unwrap_or_default());
        level = below.copied().filter(|id| world.get::<Locomotion3D>(*id).is_none()).collect();
    }
    None
}

/// What a [`Ragdoll3D`] of the model does, as long as it isn't up.
fn is_limp(world: &World, model: EntityId) -> Option<RagdollState3D> {
    let ragdoll = world.get::<Ragdoll3D>(model)?;
    match ragdoll.state() {
        RagdollState3D::Up if ragdoll.active => Some(RagdollState3D::Falling),
        RagdollState3D::Up => None,
        state => Some(state),
    }
}

/// Runs for everybody who asked in this tick, and says which orders ended.
fn for_all(world: &mut World, dt: f32, run: fn(&mut World, EntityId, &mut Locomotion3D, f32) -> Option<bool>) {
    let mut asked = std::mem::take(&mut world.resources.get_or_default::<Locomotions3D>().asked);
    for &id in &asked {
        let Some(mut own) = world.get_mut::<Locomotion3D>(id).map(std::mem::take) else { continue };
        let ended = run(world, id, &mut own, dt);
        let mut ends: Vec<_> = own.now.dropped.drain(..).map(|number| (id, number, false)).collect();
        if let Some(well) = ended {
            ends.extend(own.now.order.take().map(|order| (id, order.number, well)));
        }
        if !ends.is_empty() {
            world.resources.get_or_default::<LocomotionEnds3D>().0.append(&mut ends);
        }
        if let Some(there) = world.get_mut::<Locomotion3D>(id) {
            *there = own;
        }
    }
    asked.retain(|id| world.entity(*id).is_some());
    world.resources.get_or_default::<Locomotions3D>().asked = asked;
}

impl Component for Locomotion3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.resources.get_or_default::<Locomotions3D>().asked.push(ctx.entity);
        // After the scripts of this tick, and then once more when physics has moved everybody.
        ctx.commands.every_fixed::<Locomotions3D>((turns::WATERS + turns::PHYSICS) / 2, |world, dt| {
            // Scripts have read by now what ended in the last tick.
            if let Some(ends) = world.resources.get_mut::<LocomotionEnds3D>() {
                ends.0.clear();
            }
            for_all(world, dt, drives::drive);
        });
        ctx.commands.every_fixed::<Known>((turns::PHYSICS + turns::READERS) / 2, |world, dt| {
            for_all(world, dt, settles::settle);
            world.resources.get_or_default::<Locomotions3D>().asked.clear();
        });
    }
    fn active_changed(&mut self, _: EntityId, _: &mut Resources, active: bool) {
        if !active {
            // Who waits for an order sees that nobody carries it out any more.
            let number = self.now.number;
            self.now = Now { number, ..Now::default() };
        }
    }
}

impl Locomotion3D {
    fn named(&self) -> [&String; 11] {
        let Self { idle, walk, run, sprint, walk_back, step_left, step_right, crouch, crouch_walk, jump, fall, .. } = self;
        [idle, walk, run, sprint, walk_back, step_left, step_right, crouch, crouch_walk, jump, fall]
    }

    fn order(&mut self, what: What) -> u32 {
        self.now.number = self.now.number.wrapping_add(1);
        let before = self.now.order.replace(Order { number: self.now.number, what });
        self.now.dropped.extend(before.map(|order| order.number));
        self.now.number
    }

    /// Goes straight to a place at `walk_speed`, until it is at most `within` metres away. It looks at `facing` on its way, or
    /// where it goes. Gives the number of the order.
    pub fn walk_to(&mut self, to: Vec3, facing: Option<Vec3>, within: Option<f32>) -> u32 {
        self.go(to, facing, within, self.walk_speed)
    }

    /// The same at `run_speed`.
    pub fn run_to(&mut self, to: Vec3, facing: Option<Vec3>, within: Option<f32>) -> u32 {
        self.go(to, facing, within, self.run_speed)
    }

    fn go(&mut self, to: Vec3, facing: Option<Vec3>, within: Option<f32>, speed: f32) -> u32 {
        let within = within.filter(|within| within.is_finite()).unwrap_or(0.1).max(0.02);
        self.order(What::Go { to, facing: facing.filter(|place| place.is_finite()), within, speed: speed.max(0.0), nearest: f32::MAX, waits: 0.0 })
    }

    /// Turns to a place, within so many seconds if they are given.
    pub fn turn_to(&mut self, to: Vec3, seconds: Option<f32>) -> u32 {
        self.order(What::Turn { to, seconds: seconds.filter(|seconds| *seconds > 0.0 && seconds.is_finite()), gone: 0.0 })
    }

    /// Plays a clip of the model once, and is through at its end.
    pub fn play(&mut self, clip: &str) -> u32 {
        self.order(What::Play { clip: clip.into(), began: false })
    }

    /// Loses its balance toward a direction and catches itself with a few steps. With a `strength` of 1 it only just does, and
    /// with 0 it hardly has to step.
    pub fn stumble(&mut self, toward: Vec3, strength: f32) -> u32 {
        let strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.5 };
        self.push(Push::Stumble { toward: if toward.is_finite() { toward } else { Vec3::ZERO }, strength });
        self.order(What::Stumble)
    }

    /// Catches a foot on nothing. Somebody who walks catches themselves with a few steps, one who runs goes on bent over, and one
    /// who stands does it toward a direction, or ahead.
    pub fn trip(&mut self, toward: Option<Vec3>) -> u32 {
        self.push(Push::Trip(toward.filter(|toward| toward.is_finite())));
        self.order(What::Stumble)
    }

    /// An impulse in newton seconds, at a place in the world or at the chest. The limbs there give way, and it sways, takes a few
    /// steps, or falls if its model has a [`Ragdoll3D`].
    pub fn apply_impulse(&mut self, impulse: Vec3, at: Option<Vec3>) {
        if impulse.is_finite() {
            self.push(Push::Impulse(impulse, at.filter(|at| at.is_finite())));
        }
    }

    /// Falls over at once, if its model has a [`Ragdoll3D`], and is through once it lies there.
    pub fn fall(&mut self) -> u32 {
        self.push(Push::Falls);
        self.order(What::Fall)
    }

    /// Turns the body to a place in the world from now on, also while it goes somewhere else. Without one it looks where it
    /// goes again.
    pub fn face(&mut self, place: Option<Vec3>) {
        self.facing = place.filter(|place| place.is_finite());
    }

    /// The same with the head alone, as far as a neck can.
    pub fn look_at(&mut self, place: Option<Vec3>) {
        self.looks = place.filter(|place| place.is_finite());
    }

    fn push(&mut self, push: Push) {
        if self.now.pushes.len() < MOST_PUSHES {
            self.now.pushes.push(push);
        }
    }

    /// Gets up again after a fall, with the clip of its [`Ragdoll3D`] for that.
    pub fn get_up(&mut self) -> u32 {
        self.order(What::GetUp)
    }

    /// Ends the order it has, and stands.
    pub fn stop(&mut self) {
        let before = self.now.order.take();
        self.now.dropped.extend(before.map(|order| order.number));
        self.now.slows = true;
    }

    /// Ends an order if it is still the one it has.
    pub fn give_up(&mut self, number: u32) {
        if self.carries_out(number) {
            self.stop();
        }
    }

    /// Whether an order isn't through yet.
    pub fn carries_out(&self, number: u32) -> bool {
        self.now.order.as_ref().is_some_and(|order| order.number == number) || self.now.dropped.contains(&number)
    }

    /// Whether it still carries out an order.
    pub fn is_busy(&self) -> bool {
        self.now.order.is_some()
    }

    /// Whether it is about to fall over and takes steps against that, or runs on bent over after it has tripped.
    pub fn is_stumbling(&self) -> bool {
        self.now.lost.is_lost || self.now.bent != Vec2::ZERO
    }
}

/// Seen from above.
fn flat(place: Vec3) -> Vec2 {
    Vec2::new(place.x, place.z)
}

/// The way back, along the ground.
fn along(way: Vec2) -> Vec3 {
    Vec3::new(way.x, 0.0, way.y)
}

/// Goes from one value to another by so much at most.
fn toward(from: Vec2, to: Vec2, most: f32) -> Vec2 {
    from + (to - from).clamp_length_max(most.max(0.0))
}

/// Radians to the left from one direction over the ground to another.
fn angle(from: Vec2, to: Vec2) -> f32 {
    (from.y * to.x - from.x * to.y).atan2(from.dot(to))
}
