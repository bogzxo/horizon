//! What a [`Locomotion3D`] does after the scripts of a tick and before physics: it takes the pushes, goes where an order wants it
//! to and turns the model there.

use glam::{Affine3A, Quat, Vec2, Vec3};

use super::balance::Stature;
use super::trips::SLOWEST;
use super::{Known, Locomotion3D, Push, What, along, angle, flat, is_limp, known_of, model_of, toward};
use crate::components3d::{Ragdoll3D, RagdollState3D};
use crate::physics3d::{CharacterBody3D, CharacterState3D, Physics3D};
use crate::render3d::nanite::mesh3d::rig::turn_of;
use crate::scene::{EntityId, World};

/// How fast somebody turns on the spot at most, in degrees a second.
const ON_THE_SPOT: f32 = 200.0;
/// How much faster and slower somebody turns in a second, against how fast they turn at most. While they go and on the spot.
const QUICKENS: [f32; 2] = [12.0, 5.0];
/// Metres a second from which on somebody looks where they go.
const GOES: f32 = 0.3;
/// Radians that are as good as none.
const THERE: f32 = 0.02;
/// Seconds without getting nearer after which somebody gives up to go to a place, and the metres that count as nearer.
const PATIENCE: f32 = 1.0;
const NEARER: f32 = 0.05;
/// Metres that a place may be higher or lower than somebody who has come there.
const HIGHER: f32 = 1.5;
/// How softly somebody slows down before a place, against how quickly they get going.
const BRAKES: f32 = 0.4;
/// Metres that it may still go on once it is near enough.
const HALTS: f32 = 0.1;
/// How much of that is left in the air.
const IN_THE_AIR: f32 = 0.2;
/// Metres a second from which on somebody walks off a small push.
const WALKS: f32 = 0.5;
/// Such a push is as fast as this at most, for somebody of middling skill, in lengths of a leg while the body topples. A model
/// without legs that anybody knows falls from `TOPPLES` on.
const WALKED_OFF: f32 = 0.42;
/// How much of what they can catch at all an order to stumble makes at most, together with the way they are on.
const STUMBLES: f32 = 0.95;
const TOPPLES: f32 = 0.6;
/// Seconds after which a third of it is left.
const FADES: f32 = 0.4;
/// Kilograms of somebody without a [`Ragdoll3D`].
const MASS: f32 = 70.0;
/// The gravity of a world without physics.
const EARTH: f32 = 9.81;

/// Everything about somebody that both halves of a tick look at.
pub(super) struct Body {
    /// Where the entity is, and the model with its size.
    pub at: Vec3,
    pub matrix: Affine3A,
    pub size: f32,
    /// Where the model looks, seen from above.
    pub front: Vec2,
    pub state: Option<CharacterState3D>,
    pub gravity: f32,
}

impl Body {
    pub fn of(world: &World, id: EntityId, model: Option<EntityId>, known: Option<&Known>) -> Option<Self> {
        let at = Vec3::from(world.world_matrix(id)?.translation);
        let matrix = Affine3A::from(world.world_matrix(model.unwrap_or(id))?);
        let size = matrix.matrix3.determinant().abs().cbrt();
        if !(size.is_finite() && size > 1.0e-4 && at.is_finite()) {
            return None;
        }
        let front = known.map_or(Vec3::NEG_Z, |known| known.anatomy.front);
        let front = flat(turn_of(&matrix) * front).try_normalize()?;
        let physics = world.resources.get::<Physics3D>();
        let state = world.get::<CharacterBody3D>(id).and_then(|_| physics?.character(id));
        let gravity = physics.map_or(EARTH, |physics| physics.gravity().length());
        Some(Self { at, matrix, size, front, state, gravity })
    }

    /// Without a [`CharacterBody3D`] nobody knows, and it is taken for standing.
    pub fn is_on_floor(&self, has_body: bool) -> bool {
        self.state.map_or(!has_body, |state| state.on_floor)
    }

    /// `None` without legs to stand on.
    pub fn stature(&self, own: &Locomotion3D, known: Option<&Known>) -> Option<Stature> {
        let leg = known.filter(|known| known.joints.is_some())?.leg * self.size;
        let balance = if own.balance.is_finite() { own.balance.clamp(0.0, 1.0) } else { 0.5 };
        // A script that orders somebody to stumble doesn't want them to fall.
        let ordered = own.now.order.as_ref().is_some_and(|order| order.what == What::Stumble);
        let skill = if ordered { balance.max(0.5) } else { balance };
        (leg > 0.01).then_some(Stature { leg, gravity: self.gravity, skill, front: self.front })
    }
}

/// What somebody weighs, in kilograms.
pub(super) fn mass_of(world: &World, model: Option<EntityId>) -> f32 {
    model.and_then(|model| world.get::<Ragdoll3D>(model)).map_or(MASS, |ragdoll| ragdoll.mass.max(0.1))
}

/// Lets the model go limp. `false` for one that can't.
pub(super) fn falls(world: &mut World, model: Option<EntityId>) -> bool {
    let ragdoll = model.and_then(|model| world.get_mut::<Ragdoll3D>(model));
    ragdoll.map(|ragdoll| ragdoll.active = true).is_some()
}

/// Gives how the order ended, if it did.
pub(super) fn drive(world: &mut World, id: EntityId, own: &mut Locomotion3D, dt: f32) -> Option<bool> {
    let model = model_of(world, id);
    if let Some((model, state)) = model.and_then(|model| Some((model, is_limp(world, model)?))) {
        return lies(world, model, state, own);
    }
    let known = model.and_then(|model| known_of(world, model, own));
    let body = Body::of(world, id, model, known.as_deref())?;
    let has_body = world.get::<CharacterBody3D>(id).is_some();
    let mut velocity = world.get::<CharacterBody3D>(id).map_or(Vec3::ZERO, |body| body.velocity);
    if own.now.was.is_none() {
        own.now.left = velocity;
    }
    // Whoever has another speed than at the end of the last tick got it from a script.
    if flat(velocity) != flat(own.now.left) {
        (own.now.steered, own.now.slows) = (true, false);
    }
    let falls_down = velocity.y != own.now.left.y;
    let on_floor = body.is_on_floor(has_body);

    if pushed(world, model, own, &body, known.as_deref(), (&mut velocity, on_floor)) {
        // It goes on falling as fast as it was.
        set_velocity(world, id, velocity);
        return own.now.order.as_ref().is_some_and(|order| order.what != What::Fall).then_some(false);
    }

    // The order, and where it lets somebody look.
    let is_lost = own.now.lost.is_lost;
    let mut ended = None;
    let (mut wants, mut leads) = (flat(velocity), is_lost);
    // Whoever it was turned to may be gone.
    let faces = own.facing.and_then(|goal| goal.place(world));
    own.facing = own.facing.filter(|_| faces.is_some());
    let (mut looks, mut share) = (faces, None);
    let mut turns_there = false;
    let quickens = own.acceleration.max(0.1) * dt;
    match own.now.order.as_mut().map(|order| &mut order.what) {
        Some(What::Go { .. }) if !has_body => ended = Some(false),
        Some(What::Go { to, facing, within, speed, nearest, waits, was }) if let Some(goal) = to.place(world) => {
            leads = true;
            let from = flat(body.at);
            let way = flat(goal) - from;
            let far = way.length();
            // How far the goal has gone away by itself, which counts neither for it nor against it.
            let goes = was.replace(flat(goal)).map_or(0.0, |was| far - was.distance(from));
            *nearest += goes;
            looks = facing.and_then(|facing| facing.place(world)).or(looks);
            let within = within.unwrap_or_else(|| to.near(world));
            if far < *nearest - NEARER {
                (*nearest, *waits) = (far, 0.0);
            } else if !is_lost {
                *waits += dt;
            }
            if far <= within || *waits > PATIENCE {
                ended = Some(far <= within && (goal.y - body.at.y).abs() < HIGHER);
                own.now.slows = true;
            } else {
                // Slow enough to come to a halt there, and as fast as that itself goes away.
                let brakes = (2.0 * own.acceleration.max(0.1) * BRAKES * (far - within + HALTS)).sqrt() + (goes / dt.max(1.0e-4)).max(0.0);
                let quickens = if on_floor { quickens } else { quickens * IN_THE_AIR };
                wants = toward(flat(own.now.left), way / far * speed.min(brakes), quickens);
                // It goes on, even if it has just caught itself and was about to stand.
                own.now.slows = false;
            }
        }
        // Whoever it went to is gone.
        Some(What::Go { .. }) => (ended, own.now.slows) = (Some(false), true),
        Some(What::Turn { to, seconds, gone }) if let Some(goal) = to.place(world) => {
            looks = Some(goal);
            turns_there = true;
            if let Some(seconds) = seconds {
                // As much of what is left as goes with a soft beginning and a soft end.
                let done = |time: f32| super::super::limbs::smooth((time / *seconds).clamp(0.0, 1.0));
                let (before, after) = (done(*gone), done(*gone + dt));
                *gone += dt;
                share = Some(if after >= 1.0 { 1.0 } else { (after - before) / (1.0 - before) });
            }
        }
        Some(What::Turn { .. }) => ended = Some(false),
        // Up, or it would lie there.
        Some(What::GetUp) => ended = Some(true),
        // It can't.
        Some(What::Fall) => ended = Some(false),
        _ => {}
    }
    if own.now.slows && !is_lost {
        leads = true;
        wants = toward(wants, Vec2::ZERO, quickens);
        own.now.slows = wants != Vec2::ZERO;
    }
    if is_lost {
        wants = own.now.lost.velocity;
    }

    // Where to. Somebody about to fall doesn't care.
    let place = looks.map(|place| flat(place) - flat(body.at)).filter(|way| way.length() > 0.05);
    let place = place.or_else(|| (looks.is_none() && wants.length() > GOES).then_some(wants));
    let left = place.filter(|_| !is_lost).map(|way| angle(body.front, way));
    let by = match (left, share) {
        (Some(left), Some(share)) => {
            own.now.turns = left * share / dt.max(1.0e-4);
            left * share
        }
        (left, _) => own.turns_by(left, wants.length() > GOES, turns_there, dt),
    };
    turn(world, model.unwrap_or(id), by);
    if turns_there && !is_lost && left.is_none_or(|left| (left - by).abs() < THERE) {
        ended = Some(true);
    }

    // A script that does the gravity itself has changed the height already.
    if !on_floor && !falls_down && (leads || !own.now.steered) {
        velocity.y -= body.gravity * dt;
    }
    own.now.swept *= (-dt / FADES).exp();
    if own.now.swept.length_squared() < 1.0e-4 || !on_floor {
        own.now.swept = Vec2::ZERO;
    }
    set_velocity(world, id, along(wants + own.now.swept).with_y(velocity.y));
    ended
}

fn set_velocity(world: &mut World, id: EntityId, velocity: Vec3) {
    if world.get::<CharacterBody3D>(id).is_some_and(|body| body.velocity != velocity)
        && let Some(body) = world.get_mut::<CharacterBody3D>(id)
    {
        body.velocity = velocity;
    }
}

/// Turns something about the axis that points up, where it is.
fn turn(world: &mut World, id: EntityId, by: f32) {
    let Some(matrix) = world.world_matrix(id).filter(|_| by != 0.0) else { return };
    let now = turn_of(&Affine3A::from(matrix));
    if let Some(own) = world.entity_mut(id).and_then(|entity| entity.transform3d_mut()) {
        let above = now * own.rotation.inverse();
        own.rotation = (above.inverse() * Quat::from_rotation_y(by) * now).normalize();
    }
}

/// What is left to do for one that is limp or gets up.
fn lies(world: &mut World, model: EntityId, state: RagdollState3D, own: &mut Locomotion3D) -> Option<bool> {
    let ragdoll = world.get_mut::<Ragdoll3D>(model)?;
    for push in own.now.pushes.drain(..) {
        if let Push::Impulse(impulse, at) = push {
            ragdoll.apply_impulse(impulse, at);
        }
    }
    match own.now.order.as_ref()?.what {
        What::GetUp if state != RagdollState3D::Rising => ragdoll.active = false,
        What::GetUp => {}
        What::Fall => return (state == RagdollState3D::Lying).then_some(true),
        _ => return Some(false),
    }
    None
}

/// Takes the pushes. Gives whether it falls over right away.
fn pushed(
    world: &mut World,
    model: Option<EntityId>,
    own: &mut Locomotion3D,
    body: &Body,
    known: Option<&Known>,
    (velocity, on_floor): (&mut Vec3, bool),
) -> bool {
    if own.now.pushes.is_empty() {
        return false;
    }
    let mass = mass_of(world, model);
    let stature = body.stature(own, known);
    let mut falls_over = false;
    let mut thrown = None;
    // Ahead if there is nothing to go by, or if it is right there.
    let places: Vec<_> = own.now.pushes.iter().map(|push| push.toward().and_then(|goal| goal.place(world))).collect();
    let way_to = |place: Option<Vec3>| place.map_or(Vec2::ZERO, |place| flat(place - body.at)).normalize_or(body.front);
    for (push, place) in std::mem::take(&mut own.now.pushes).into_iter().zip(places) {
        // An order to stumble is one also for somebody who would walk such a push off.
        let mut told = false;
        let by = match (push, &stature) {
            (Push::Falls, _) => {
                falls_over = true;
                continue;
            }
            (Push::Impulse(impulse, at), _) => {
                if let Some((model, known)) = model.zip(known) {
                    own.is_hit(world, (model, body, known), impulse / mass, at);
                }
                thrown = Some((impulse, at));
                flat(impulse) / mass
            }
            (Push::Stumble { strength, .. }, Some(stature)) => {
                let toward = way_to(place);
                // What their way takes already of what they can catch. Nobody who runs has any of it left.
                let takes = own.now.velocity.length() / stature.catches(own.now.velocity);
                told = !own.now.lost.is_lost && takes < STUMBLES;
                let most = if told { STUMBLES - takes } else { STUMBLES };
                toward * stature.catches(toward) * (0.35 + 0.6 * strength).min(most)
            }
            (Push::Trip(_), Some(stature)) if own.now.velocity.length() > SLOWEST * stature.fast() => {
                own.trips_over(stature, 0.0, true);
                continue;
            }
            (Push::Trip(_), Some(stature)) => {
                let toward = way_to(place);
                toward * stature.catches(toward) * 0.8
            }
            (Push::Stumble { .. } | Push::Trip(_), None) => continue,
        };
        if !on_floor {
            *velocity += along(by);
            continue;
        }
        let now = &mut own.now;
        let walks = now.velocity.length() > WALKS;
        let skill = if own.balance.is_finite() { 0.5 + own.balance.clamp(0.0, 1.0) } else { 1.0 };
        match &stature {
            Some(stature) if now.lost.is_lost || !walks || told || by.length() > WALKED_OFF * skill * stature.fast() => {
                if walks && !now.lost.is_lost {
                    now.lost.velocity = now.velocity;
                }
                now.lost.push(by, stature);
            }
            None if by.length() > TOPPLES * skill * body.gravity.sqrt() => falls_over = true,
            _ => now.swept += by,
        }
    }
    if falls_over && falls(world, model) {
        let carried = if own.now.lost.is_lost { own.now.lost.velocity } else { flat(*velocity) + own.now.swept };
        *velocity = along(carried).with_y(velocity.y);
        // One without legs that anybody knows is taken as it is, so the last push has moved nothing yet.
        if let Some((impulse, at)) = thrown.filter(|_| stature.is_none())
            && let Some(ragdoll) = model.and_then(|model| world.get_mut::<Ragdoll3D>(model))
        {
            ragdoll.apply_impulse(impulse, at);
        }
        return true;
    }
    false
}

impl Locomotion3D {
    /// Radians by which it turns in this tick to do `left` of them.
    fn turns_by(&mut self, left: Option<f32>, moves: bool, ordered: bool, dt: f32) -> f32 {
        let own = if self.turn_speed.is_finite() { self.turn_speed.max(0.0) } else { 0.0 };
        let most = match (moves, ordered && own == 0.0) {
            (true, false) => own,
            (false, false) => own.min(ON_THE_SPOT),
            (_, true) => ON_THE_SPOT,
        };
        let most = most.to_radians();
        let quickens = most.max(1.0) * QUICKENS[usize::from(!moves)];
        let left = left.filter(|left| left.abs() > 1.0e-4).unwrap_or(0.0);
        // As fast as it can still come to a halt.
        let wants = most.min((1.6 * quickens * left.abs()).sqrt()).min(left.abs() / dt.max(1.0e-4)).copysign(left);
        let wants = if left == 0.0 { 0.0 } else { wants };
        let turns = &mut self.now.turns;
        *turns += (wants - *turns).clamp(-quickens * dt, quickens * dt);
        if turns.abs() < 1.0e-3 && left == 0.0 {
            *turns = 0.0;
        }
        *turns * dt
    }
}
