//! What a [`Locomotion3D`] does after physics: it looks how fast the body has really gone, picks the clips for that and lets
//! the legs, the trunk, the arms and the feet do the rest.

use glam::{Quat, Vec2, Vec3};
use horizon_motion::Role;

use super::balance::{Next, Stature, swings};
use super::bearing::{Bearing, Held, Joints, Stance, ankles};
use super::drives::{Body, falls, mass_of};
use super::trips::{SLOWEST, Toes, feet_at};
use super::{Foot, Known, Locomotion3D, LocomotionChanges3D, LocomotionState3D, Swing, What, flat, is_limp, known_of, model_of};
use crate::components3d::animator::Stride;
use crate::components3d::limbs::smooth;
use crate::components3d::{Animator3D, Poses, Ragdoll3D};
use crate::physics3d::{CharacterBody3D, Filter, Physics3D};
use crate::render3d::nanite::mesh3d::rig::turn_of;
use crate::scene::{EntityId, World};

/// Metres in a tick from which on it was put somewhere else.
const JUMPED: f32 = 1.5;
/// Seconds over which the speed is averaged, so that a stair or a kerb doesn't change the clip.
const AVERAGES: f32 = 0.06;
/// Seconds in which a foot tips over an edge of its sole, and back.
const TIPS_IN: f32 = 0.04;
/// Seconds in the air after which it falls. A step down from a kerb is no fall yet.
const ALOFT: f32 = 0.07;
/// Metres a second upwards from which on it jumps.
const JUMPS: f32 = 0.5;
/// Metres a second below which it stands.
const STANDS: f32 = 0.12;
/// Seconds in which the clips take over from one another, and in which the legs turn into the way.
const TAKES_OVER: f32 = 0.2;
const TURNS_IN: f32 = 0.1;
/// Radians that the trunk is turned back over the legs at most.
const TWISTS: f32 = 1.05;
/// A foot that stays while the body turns takes a step once it is this far from where the clip has it, in lengths of a leg and
/// in radians. The second pair is for somebody who has come to a halt.
const FAR: [[f32; 2]; 2] = [[0.16, 0.5], [0.03, 0.1]];
/// Seconds of such a step, and in which the feet are held and given back to the clips.
const STEPS: f32 = 0.24;
const HOLDS: f32 = 0.08;
const LETS_GO: f32 = 0.15;
/// How far somebody leans who loses their balance, against how far their body is off, and at most, in radians. Then how quickly
/// the trunk follows, by the second.
const LEANS: [f32; 2] = [0.55, 0.45];
const FOLLOWS: f32 = 11.0;
/// Seconds after which somebody who runs on has straightened up by two thirds.
const STRAIGHTENS: f32 = 0.35;
/// How much of the speed of a runner a foot takes away from the leg that gets stuck, and of the whole body in a fall.
const STUCK: [f32; 2] = [0.04, 0.12];
/// Radians by which they hold out their arms at most, how far they have to be off for all of it, and how quickly.
const ARMS: f32 = 0.75;
const ALL_OF_IT: f32 = 0.6;
const REACHES: f32 = 8.0;
/// How far above and below the body a foot can still be put down that catches it, and how far it stays away from a wall, for the
/// toes. In lengths of a leg.
const STEPS_ON: [f32; 2] = [0.5, 0.55];
const TOES: f32 = 0.2;
/// Shares of such a step that somebody tries before an edge.
const SHORTER: [f32; 3] = [1.0, 0.7, 0.4];

/// Gives how the order ended, if it did.
pub(super) fn settle(world: &mut World, id: EntityId, own: &mut Locomotion3D, dt: f32) -> Option<bool> {
    let model = model_of(world, id);
    let known = model.and_then(|model| known_of(world, model, own));
    let body = Body::of(world, id, model, known.as_deref())?;
    own.goes(world, id, &body, dt);
    let (Some(model), Some(known)) = (model, known) else { return None };
    if is_limp(world, model).is_some() {
        own.now.lies();
        if let Some(bearing) = world.get_mut::<Animator3D>(model)?.bearing_mut() {
            (bearing.now, bearing.before) = Default::default();
        }
        return None;
    }
    let on_floor = body.is_on_floor(world.get::<CharacterBody3D>(id).is_some());
    own.now.aloft = if on_floor { 0.0 } else { own.now.aloft + dt };
    // Whoever loses their balance over an edge falls.
    if own.now.lost.is_lost && own.now.aloft > ALOFT {
        own.now.lost = Default::default();
        if falls(world, Some(model)) {
            return None;
        }
    }

    let looks = own.looks.and_then(|goal| goal.seen(world));
    own.looks = own.looks.filter(|_| looks.is_some());
    let animator = world.get_mut::<Animator3D>(model)?;
    own.looks_at(animator, &known, looks);
    let (plays, mut ended) = own.plays(animator, &known);
    let mut stands = false;
    let mut turned = 0.0;
    if !plays {
        (stands, turned) = own.walks(animator, &known, &body);
    }
    let near = 1.0 - (-dt / TURNS_IN).exp();
    own.now.legs += (turned - own.now.legs) * near;
    if turned == 0.0 && own.now.legs.abs() < 2.0e-3 {
        own.now.legs = 0.0;
    }

    let stature = body.stature(own, Some(&known));
    let joints = known.joints.as_ref();
    let mut stance = Stance::default();
    if let (Some(joints), Some(stature)) = (joints, stature) {
        if own.meets_something(world, (id, model), (&body, &stature, &known), !plays && on_floor, dt) {
            return None;
        }
        let is_lost = own.now.lost.is_lost;
        let turns = stands && on_floor && (own.now.turns.abs() > 0.05 || own.now.feet.is_some());
        let mut clips = None;
        if is_lost || turns || own.now.feet.is_some() {
            let animator = world.get_mut::<Animator3D>(model)?;
            let mut made = Poses::default();
            // Where the clips alone have them.
            let bearing = animator.bearing_mut().take();
            animator.clips(&known.rig, 1.0, &mut made);
            *animator.bearing_mut() = bearing;
            clips = ankles(&known.rig, joints, &made);
        }
        let ground = |from: Vec2, to: Vec2| steps_to(world, id, &body, stature.leg, from, to);
        let does = clips.and_then(|clips| own.feet_go((&body, &ground), &stature, clips, turns, dt));
        match does {
            Some(Next::Falls) => {
                own.now.lost = Default::default();
                own.now.slows = true;
                if falls(world, Some(model)) {
                    return None;
                }
                ended = ended.or(own.is_ordered(&What::Stumble).then_some(true));
            }
            Some(Next::Rests) => {
                own.now.slows = true;
                ended = ended.or(own.is_ordered(&What::Stumble).then_some(true));
            }
            _ => {}
        }
        own.leans(&stature, dt);
        stance = own.stance(&body, &stature, clips);
    }
    own.now.hits.go_on(dt);
    stance.gives.extend(own.now.hits.turned());
    world.get_mut::<Animator3D>(model)?.bears(joints, stance);
    // Nothing threw it off its feet, as nobody knows its legs.
    if own.is_ordered(&What::Stumble) && !own.is_stumbling() && own.now.pushes.is_empty() {
        own.now.slows = true;
        ended = ended.or(Some(joints.is_some()));
    }
    ended
}

/// Where a foot comes down that is to go from below the body to a place: there, or as far as a wall and the edge of the ground
/// let it. `None` with nothing to stand on.
fn steps_to(world: &World, id: EntityId, body: &Body, leg: f32, from: Vec2, to: Vec2) -> Option<Vec2> {
    let Some(physics) = world.resources.get::<Physics3D>() else { return Some(to) };
    let filter = Filter { exclude: Some(id), ..Default::default() };
    let [up, down] = STEPS_ON.map(|far| far * leg);
    let above = |place: Vec2| super::along(place).with_y(body.at.y + up);
    let (way, far) = (to - from, from.distance(to));
    let wall = physics.raycast(above(from), super::along(way), far + TOES * leg, filter).filter(|wall| wall.normal.y < 0.5);
    let far = wall.map_or(far, |wall| (wall.distance - TOES * leg).clamp(0.0, far));
    // A ray that begins inside of something says nothing about its top.
    let below = |place: Vec2| physics.raycast(above(place), Vec3::NEG_Y, up + down, filter).filter(|below| below.distance > 0.0);
    SHORTER.into_iter().map(|share| from + way.normalize_or_zero() * far * share).find(|place| below(*place).is_some())
}

impl super::Now {
    /// Lying there, nothing of all this counts.
    fn lies(&mut self) {
        (self.lost, self.swept, self.turns, self.legs) = Default::default();
        (self.lean, self.arms, self.feet, self.held) = Default::default();
        (self.aloft, self.slows) = (0.0, false);
        (self.hits, self.toes, self.wary, self.bent, self.course) = Default::default();
    }
}

impl Locomotion3D {
    fn is_ordered(&self, what: &What) -> bool {
        self.now.order.as_ref().is_some_and(|order| order.what == *what)
    }

    /// Notes what it does now, for the scripts too if that is something else.
    pub(super) fn says(&mut self, world: &mut World, id: EntityId) {
        let is_down = model_of(world, id).is_some_and(|model| is_limp(world, model).is_some());
        // So that somebody who hardly moves doesn't do something else in every tick.
        let stands = if self.now.state == LocomotionState3D::Moving { STANDS * 0.5 } else { STANDS };
        let state = match () {
            () if is_down => LocomotionState3D::Down,
            () if self.is_stumbling() => LocomotionState3D::Stumbling,
            () if self.now.velocity.length() > stands || self.now.aloft > ALOFT => LocomotionState3D::Moving,
            () => LocomotionState3D::Standing,
        };
        if std::mem::replace(&mut self.now.state, state) != state {
            world.resources.get_or_default::<LocomotionChanges3D>().0.push((id, state));
        }
    }

    /// How fast it really goes over what it stands on.
    fn goes(&mut self, world: &mut World, id: EntityId, body: &Body, dt: f32) {
        let now = &mut self.now;
        let hits = body.state.is_some_and(|state| state.on_wall);
        if let Some(character) = world.get::<CharacterBody3D>(id).map(|body| body.velocity) {
            let mut velocity = character;
            if now.swept != Vec2::ZERO && hits {
                now.swept = Vec2::ZERO;
            } else if now.swept != Vec2::ZERO {
                // A script goes on from its own speed, without the push.
                velocity -= super::along(now.swept);
                if let Some(body) = world.get_mut::<CharacterBody3D>(id) {
                    body.velocity = velocity;
                }
            }
            if now.lost.is_lost && hits {
                now.lost.velocity = flat(velocity);
            }
            now.left = velocity;
        }
        let platform = body.state.map_or(Vec3::ZERO, |state| state.platform_velocity);
        let went = match now.was.replace(body.at) {
            Some(was) if was.distance(body.at) < JUMPED && dt > 0.0 => flat((body.at - was) / dt - platform),
            _ => now.velocity,
        };
        now.velocity += (went - now.velocity) * (1.0 - (-dt / AVERAGES).exp());
    }

    /// Turns the head to where it looks.
    fn looks_at(&mut self, animator: &mut Animator3D, known: &Known, looks: Option<Vec3>) {
        let head = known.anatomy.joint(Role::Head).and_then(|joint| known.rig.joints.get(joint));
        let Some(head) = head.filter(|_| looks.is_some() || self.now.looks) else { return };
        match looks {
            Some(place) => animator.look_at(&head.name, place, 1.0),
            None => animator.release_bone(&head.name),
        }
        self.now.looks = looks.is_some();
    }

    /// Whether a clip plays that isn't one of its own, which has precedence until it ends. And how an order for one ended.
    fn plays(&mut self, animator: &mut Animator3D, known: &Known) -> (bool, Option<bool>) {
        if let Some(What::Play { clip, fade, began }) = self.now.order.as_mut().map(|order| &mut order.what) {
            if !*began {
                if known.rig.clip(clip).is_none() {
                    return (false, Some(false));
                }
                animator.looping = false;
                animator.play(clip, fade.unwrap_or(TAKES_OVER));
                *began = true;
                return (true, None);
            }
            let goes_on = animator.clip == *clip && !animator.walks();
            return match goes_on {
                true if !animator.is_over() => (true, None),
                well => (false, Some(well)),
            };
        }
        let own = animator.clip.is_empty() || animator.walks() || known.is_own(&animator.clip);
        (!own && !animator.is_over(), None)
    }

    /// Plays the clips for how it moves. Gives whether it stands, and how far the legs are to turn into the way.
    fn walks(&mut self, animator: &mut Animator3D, known: &Known, body: &Body) -> (bool, f32) {
        let now = &mut self.now;
        if now.aloft > ALOFT && !(known.jump.is_empty() && known.fall.is_empty()) {
            let jumps = known.fall.is_empty() || !known.jump.is_empty() && now.left.y > JUMPS;
            let clip = if jumps { &known.jump } else { &known.fall };
            if animator.clip != *clip || animator.walks() {
                animator.looping = !jumps;
                animator.play(clip, TAKES_OVER);
            }
            return (false, 0.0);
        }
        let gaits = &known.gaits[usize::from(self.crouching)];
        // The feet of somebody who loses their balance go by themselves.
        let stands = now.lost.is_lost || now.velocity.length() < STANDS;
        let velocity = if stands { Vec3::ZERO } else { super::along(now.velocity) };
        let seen = turn_of(&body.matrix).inverse() * velocity / body.size;
        let mix = gaits.mix(Vec2::new(seen.dot(known.anatomy.left()), seen.dot(known.anatomy.front)), now.ahead);
        now.ahead = mix.ahead;
        let idle = known.rig.clip(&gaits.idle).filter(|_| mix.idle > 0.0).map(|clip| Stride {
            clip: &gaits.idle,
            seconds: clip.seconds,
            from: 0.0,
            each: 1.0,
            travels: false,
            steps: false,
            share: mix.idle,
        });
        let steps = mix.shares.iter().map(|(way, clip, share)| {
            let gait = &gaits.ways[*way][*clip];
            Stride {
                clip: &gait.clip,
                seconds: gait.seconds / gait.each.abs(),
                from: gait.from,
                each: gait.each,
                travels: gait.travels,
                steps: true,
                share: *share,
            }
        });
        let strides: Vec<_> = idle.into_iter().chain(steps).collect();
        if !strides.is_empty() {
            animator.looping = true;
            animator.walk(&strides, mix.pace, TAKES_OVER);
        }
        (stands, mix.turned)
    }

    /// One tick of the feet that stay in the world. `clips` is where the clips have them, and `turns` whether they stay
    /// because the body turns on the spot. `ground` says where a step to a place ends, see [`steps_to`]. Gives what somebody does
    /// about their balance who has lost it.
    fn feet_go(
        &mut self,
        (body, ground): (&Body, &dyn Fn(Vec2, Vec2) -> Option<Vec2>),
        stature: &Stature,
        clips: [Held; 2],
        turns: bool,
        dt: f32,
    ) -> Option<Next> {
        let now = &mut self.now;
        let turn = turn_of(&body.matrix);
        let middle = flat(body.matrix.translation.into());
        // While the body turns, a foot comes down where the clip will have it in the middle of the time it stands there.
        let ahead = if now.lost.is_lost { 0.0 } else { now.turns * STEPS * 0.5 };
        let wanted = |ahead: f32| {
            let ahead = Quat::from_rotation_y(ahead);
            clips.map(|clip| {
                let at = flat(body.matrix.transform_point3(clip.at)) - middle;
                (middle + flat(ahead * super::along(at)), ahead * turn * clip.turn)
            })
        };
        let (here, there) = (wanted(0.0), wanted(ahead));
        let foot = |(at, turn)| Foot { at, turn, high: 0.0, tips: Vec2::ZERO, swing: None };
        let feet = now.feet.get_or_insert_with(|| here.map(foot));
        let platform = body.state.map_or(Vec2::ZERO, |state| flat(state.platform_velocity)) * dt;
        for (foot, there) in feet.iter_mut().zip(there) {
            foot.at += platform;
            let Some(swing) = &mut foot.swing else { continue };
            swing.from.0 += platform;
            swing.to = swing.to.map(|to| to + platform);
            swing.time += dt;
            let share = (swing.time / swing.seconds.max(1.0e-3)).min(1.0);
            let (at, high) = swings(swing.from.0, swing.to.unwrap_or(there.0), share, stature.leg);
            (foot.at, foot.high) = (at, high * stature.leg);
            foot.turn = swing.from.1.slerp(there.1, smooth(share));
            if share >= 1.0 {
                (foot.high, foot.swing) = (0.0, None);
            }
        }
        let is_lost = now.lost.is_lost;
        let mut next = None;
        let mut holds = is_lost;
        if is_lost {
            let swinging = feet.iter().position(|foot| foot.swing.is_some());
            let at = (here[0].0 + here[1].0) * 0.5;
            if swinging.is_none() {
                [feet[0].at, feet[1].at] = stature.drags(at, [feet[0].at, feet[1].at]);
            }
            let mut does = now.lost.go_on(stature, at, [feet[0].at, feet[1].at], swinging, dt);
            if let Next::Steps { foot, to, seconds } = does {
                if let Some(to) = ground(at, to) {
                    let foot = &mut feet[foot];
                    foot.swing = Some(Swing { from: (foot.at, foot.turn), to: Some(to), time: 0.0, seconds });
                } else {
                    does = Next::Falls;
                }
            }
            next = Some(does);
        } else if turns {
            holds = true;
            if feet.iter().all(|foot| foot.swing.is_none()) {
                let halts = now.turns.abs() <= 0.05;
                let [far, twisted] = FAR[usize::from(halts)];
                let off = [0, 1].map(|foot| {
                    let (is, there): (&Foot, _) = (&feet[foot], here[foot]);
                    (is.at.distance(there.0) / stature.leg / far).max(is.turn.angle_between(there.1) / twisted)
                });
                let foot = usize::from(off[1] > off[0]);
                if off[foot] > 1.0 {
                    let foot = &mut feet[foot];
                    foot.swing = Some(Swing { from: (foot.at, foot.turn), to: None, time: 0.0, seconds: STEPS });
                } else {
                    holds = !halts;
                }
            }
        }
        let at = (here[0].0 + here[1].0) * 0.5;
        for foot in feet.iter_mut() {
            let way = at - foot.at;
            let stands = is_lost && foot.swing.is_none();
            let tips = if stands { way.normalize_or_zero() * stature.tips(way.length() / stature.leg) } else { Vec2::ZERO };
            foot.tips += (tips - foot.tips) * (1.0 - (-dt / TIPS_IN).exp());
        }
        now.held = if holds { (now.held + dt / HOLDS).min(1.0) } else { (now.held - dt / LETS_GO).max(0.0) };
        if now.held <= 0.0 {
            now.feet = None;
        }
        next
    }

    /// Looks whether a foot runs against something. Gives whether they fall over that.
    fn meets_something(
        &mut self,
        world: &mut World,
        (id, model): (EntityId, EntityId),
        (body, stature, known): (&Body, &Stature, &Known),
        walks: bool,
        dt: f32,
    ) -> bool {
        let looks = self.looks.and_then(|goal| goal.place(world)).map(|place| flat(place - body.at));
        let sees = self.sees_its_way(stature, looks, dt);
        let now = &mut self.now;
        now.wary = (now.wary - dt).max(0.0);
        let velocity = now.velocity;
        let looks = self.can_trip && walks && !now.lost.is_lost && now.wary <= 0.0 && velocity.length() > SLOWEST * stature.fast();
        let feet = world.get::<Animator3D>(model).filter(|_| looks).and_then(|animator| feet_at(animator, known, &body.matrix));
        let Some(feet) = feet else {
            now.toes = Toes::default();
            return false;
        };
        let mass = mass_of(world, Some(model));
        let of_it = (id, body, stature, [mass, known.ankle * body.size]);
        let Some(meets) = now.toes.go_on(world, of_it, feet, (velocity, sees), dt) else { return false };
        let stops = super::along(-velocity);
        self.is_hit(world, (model, body, known), stops * STUCK[0], Some(meets.ankle));
        if !self.trips_over(stature, meets.high, false) || !falls(world, Some(model)) {
            return false;
        }
        // The foot stays behind, and the body goes over it.
        if let Some(ragdoll) = world.get_mut::<Ragdoll3D>(model) {
            ragdoll.apply_impulse(stops * STUCK[1] * mass, Some(meets.ankle));
        }
        true
    }

    /// The trunk goes along with the body that falls, and the arms go out.
    fn leans(&mut self, stature: &Stature, dt: f32) {
        let now = &mut self.now;
        now.bent *= (-dt / STRAIGHTENS).exp();
        if now.bent.length() < 0.03 || now.lost.is_lost {
            now.bent = Vec2::ZERO;
        }
        let off = match now.lost.is_lost {
            true => now.lost.off,
            false if now.bent != Vec2::ZERO => now.bent,
            false => now.swept / stature.fast().max(1.0e-3),
        };
        let far = off.length();
        let goal = Vec3::Y.cross(super::along(off.normalize_or_zero())) * (far * LEANS[0]).min(LEANS[1]);
        let [lean, speed] = &mut now.lean;
        *speed += ((goal - *lean) * FOLLOWS * FOLLOWS - *speed * 2.0 * FOLLOWS) * dt;
        *lean += *speed * dt;
        if goal == Vec3::ZERO && lean.length() < 1.0e-3 && speed.length() < 1.0e-2 {
            now.lean = [Vec3::ZERO; 2];
        }
        let out = ARMS * (far / ALL_OF_IT).min(1.0);
        now.arms += (out - now.arms) * (1.0 - (-REACHES * dt).exp());
        if out == 0.0 && now.arms < 1.0e-3 {
            now.arms = 0.0;
        }
    }

    /// All of that as the model sees it.
    fn stance(&self, body: &Body, stature: &Stature, clips: Option<[Held; 2]>) -> Stance {
        let now = &self.now;
        let turn = turn_of(&body.matrix).inverse();
        let to_model = body.matrix.inverse();
        let feet = now.feet.as_ref().zip(clips).map(|(feet, clips)| {
            [0, 1].map(|number| {
                let foot = &feet[number];
                let (way, angle) = (foot.tips.normalize_or_zero(), foot.tips.length());
                let edge = stature.edge(way) * stature.leg;
                let at = foot.at + way * edge * (1.0 - angle.cos());
                let high = foot.high + edge * angle.sin();
                let at = to_model.transform_point3(super::along(at).with_y(body.matrix.translation.y));
                let tipped = Quat::from_scaled_axis(Vec3::Y.cross(super::along(foot.tips))) * foot.turn;
                Held { at: at.with_y(clips[number].at.y + high / body.size), turn: turn * tipped }
            })
        });
        Stance {
            legs: now.legs,
            trunk: now.legs.clamp(-TWISTS, TWISTS),
            lean: turn * now.lean[0],
            arms: now.arms,
            feet,
            held: if feet.is_some() { smooth(now.held) } else { 0.0 },
            gives: vec![],
        }
    }
}

impl Animator3D {
    /// Takes the stance of this tick.
    fn bears(&mut self, joints: Option<&Joints>, stance: Stance) {
        match self.bearing_mut() {
            Some(bearing) if bearing.joints.as_ref() == joints => {
                bearing.before = std::mem::replace(&mut bearing.now, stance);
            }
            bearing => {
                if stance != Stance::default() {
                    *bearing = Some(Bearing { joints: joints.cloned(), before: Stance::default(), now: stance });
                }
            }
        }
    }
}
