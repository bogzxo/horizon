//! The trunk, the arms and the head of somebody on two legs: each joint comes a little after the one before it, the trunk leans
//! into what the body does, the knees give way on landing, and somebody who stands breathes and shifts their weight.

use glam::{Affine3A, Quat, Vec2, Vec3};
use horizon_motion::{Role, Side};
use serde::{Deserialize, Serialize};

use super::spring::{Spring, within};
use super::{Asked, Moves};
use crate::components3d::Anatomy;
use crate::components3d::limbs::{Bends, plant, smooth};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};

/// More links than this nobody has: eight joints of the back, four of the neck, a head and two arms of four.
const MOST: usize = 24;
/// Radians that a clip turns a joint in a tick at most. Beyond that it was cut, and nothing follows.
const CUT: f32 = 0.6;
/// Radians and radians a second below which a joint is where it belongs. At the end of an arm that is less than 0.1 mm.
const STILL: [f32; 2] = [1.0e-4, 1.0e-3];
/// Radians by which the trunk leans for each metre a second that the body gets faster in a second. Braking has the other sign, as the
/// feet stop first and the trunk goes on over them. The last one is for going to the side.
const LEANS: f32 = 0.022;
const BRAKES: f32 = -0.75;
const ASIDE: f32 = 0.8;
/// Radians by which somebody who turns on the spot leans to that side, for each radian a second.
const INTO: f32 = 0.014;
/// The most that it leans, in radians.
const LOWEST: f32 = 0.35;
/// Metres a second, in a second, that count at most.
const HARDEST: f32 = 9.0;
/// It comes back a little too far, once.
const LEANING: Spring = Spring::new(1.8, 0.5);
/// How fast the hips go down for each metre a second of the fall, how far at most in lengths of a leg, and how far the trunk bends to
/// the front for that, in radians a metre.
const GIVES_WAY: f32 = 0.38;
const DEEPEST: f32 = 0.2;
const BOWS: f32 = 1.6;
const LANDING: Spring = Spring::new(1.5, 0.8);
/// Metres a second of a fall that nobody feels.
const SOFT: f32 = 1.0;
/// Radians by which a breath bends the chest back and lifts the collarbones, and how much deeper and quicker somebody breathes who
/// is out of breath.
const CHEST: f32 = 0.026;
const COLLAR: f32 = 0.04;
const DEEPER: f32 = 1.3;
const QUICKER: f32 = 1.4;
/// Seconds in which somebody who runs gets out of breath by two thirds, and in which it goes away again.
const TIRES: [f32; 2] = [9.0, 25.0];
/// Seconds in which breathing begins and ends.
const WAKES: f32 = 0.6;
/// Metres by which the weight goes to a side and to the front, for a leg of [`LEG`], and seconds between two of these, from and to.
const SIDE: f32 = 0.014;
const AHEAD: f32 = 0.006;
const LEG: f32 = 0.85;
const WAITS: [f32; 2] = [3.5, 8.0];
/// Seconds in which that begins and ends.
const STOPS: f32 = 0.3;
const SHIFTING: Spring = Spring::new(0.35, 1.0);

/// What a link of the body does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Trunk,
    Head,
    Collar,
    Arm,
}

/// A joint that comes after the one before it.
#[derive(Clone, Debug)]
struct Link {
    joint: u32,
    /// The link it hangs on.
    above: Option<u8>,
    kind: Kind,
    spring: Spring,
    /// Radians.
    limit: f32,
    /// How much of the lean it takes, and how much of a turn of the whole body it doesn't go along with at first.
    leans: f32,
    turns: f32,
    /// How it goes along later, and how far it is behind at most, in radians. The clip knows nothing of what the body does, so this is
    /// slower than what follows the clip: a shoulder arrives a tenth of a second after the hips.
    drifts: (Spring, f32),
    /// A breath in, as an axis with the angle for its length, and how much of the way back over the leg with the weight it takes.
    breath: Vec3,
    tilts: f32,
    /// Radians by which it swings for each metre a second that the body gets faster in a second, and the joints between which it does.
    swings: Option<(f32, [u32; 2])>,
}

/// What is known of the body of a model.
#[derive(Clone, Debug)]
pub(super) struct Body {
    hips: u32,
    legs: [Bends; 2],
    hands: Option<[u32; 2]>,
    links: Vec<Link>,
    front: Vec3,
    /// The length of a leg and the height of the hips over the ankles at rest, in units of the model.
    leg: f32,
    high: f32,
}

impl Body {
    /// `None` for a model that isn't built like that.
    pub fn of(rig: &Rig, anatomy: &Anatomy) -> Option<Self> {
        let joint = |role: Role| anatomy.joint(role).map(|joint| joint as u32);
        let hips = joint(Role::Hips).filter(|_| !anatomy.four_legs)?;
        let leg = |side: Side| Bends::of(rig, anatomy, anatomy.joint(Role::Foot(side))?);
        let legs = [leg(Side::Left)?, leg(Side::Right)?];
        let rest = rig.joints_of(&rig.rest());
        let place = |joint: u32| Vec3::from(rest[joint as usize].translation);
        let ankle = place(legs[0].end());
        let [top, middle] = anatomy.above(rig, legs[0].end() as usize)?.map(|joint| place(joint as u32));
        let (leg, high) = (top.distance(middle) + middle.distance(ankle), place(hips).y - ankle.y);
        if !(leg > 1.0e-4 && high > 1.0e-4) {
            return None;
        }
        let front = anatomy.front;
        let mut links: Vec<Link> = vec![];
        let mut add = |role: Role, kind: Kind, (hertz, damping, degrees): (f32, f32, f32), swings: Option<(f32, [Role; 2])>| {
            let Some(own) = joint(role).filter(|_| links.len() < MOST) else { return };
            let mut next = rig.joints[own as usize].parent;
            let mut above = None;
            while let Some(at) = next.filter(|_| above.is_none()) {
                above = links.iter().position(|link| link.joint == at).map(|at| at as u8);
                next = rig.joints[at as usize].parent;
            }
            links.push(Link {
                joint: own,
                above,
                kind,
                spring: Spring::new(hertz, damping),
                limit: degrees.to_radians(),
                leans: 0.0,
                turns: 0.0,
                drifts: (Spring::new(3.0, 0.6), 0.2),
                breath: Vec3::ZERO,
                tilts: 0.0,
                swings: swings.and_then(|(by, [from, to])| Some((by, [joint(from)?, joint(to)?]))),
            });
        };
        let backs = (0..8).take_while(|number| joint(Role::Spine(*number)).is_some()).count() as u8;
        for number in 0..backs {
            // From stiff above the hips to softer below the neck.
            let up = f32::from(number + 1) / f32::from(backs);
            add(Role::Spine(number), Kind::Trunk, (9.5 - 2.5 * up, 0.7, 6.0), None);
        }
        (0..4).for_each(|number| add(Role::Neck(number), Kind::Head, (6.0, 0.7, 7.0), None));
        add(Role::Head, Kind::Head, (5.0, 0.7, 8.0), None);
        for side in [Side::Left, Side::Right] {
            add(Role::Clavicle(side), Kind::Collar, (6.5, 0.65, 5.0), None);
            add(Role::UpperArm(side), Kind::Arm, (5.0, 0.6, 12.0), Some((0.030, [Role::UpperArm(side), Role::LowerArm(side)])));
            add(Role::LowerArm(side), Kind::Arm, (4.2, 0.55, 16.0), Some((0.036, [Role::LowerArm(side), Role::Hand(side)])));
            add(Role::Hand(side), Kind::Arm, (3.6, 0.5, 20.0), Some((0.038, [Role::LowerArm(side), Role::Hand(side)])));
        }
        let mut number = 0.0;
        for link in &mut links {
            match link.kind {
                Kind::Trunk => {
                    number += 1.0;
                    let up = number / f32::from(backs);
                    // To the front of somebody is up when the chest goes back.
                    let chest = if number == f32::from(backs) { 1.0 } else { 0.4 * up };
                    (link.leans, link.turns, link.breath, link.tilts) = (up, 0.6 * up, front.cross(Vec3::Y) * CHEST * chest, 1.0 - up);
                    link.drifts = (Spring::new(2.6, 0.6), 20.0f32.to_radians());
                }
                // It looks ahead while the trunk leans, and goes into a turn before the shoulders.
                Kind::Head => (link.leans, link.turns, link.drifts) = (0.35, 0.25, (Spring::new(3.0, 0.7), 12.0f32.to_radians())),
                Kind::Collar => {
                    let is_left = joint(Role::Clavicle(Side::Left)) == Some(link.joint);
                    let out = if is_left { Vec3::Y.cross(front) } else { front.cross(Vec3::Y) };
                    (link.leans, link.turns, link.breath) = (1.0, 0.75, out.cross(Vec3::Y) * COLLAR);
                    link.drifts = (Spring::new(1.9, 0.6), 32.0f32.to_radians());
                }
                // Arms hang down from a trunk that leans.
                Kind::Arm => (link.leans, link.turns, link.drifts) = (0.45, 0.85, (Spring::new(1.6, 0.55), 45.0f32.to_radians())),
            }
        }
        let hands = joint(Role::Hand(Side::Left)).zip(joint(Role::Hand(Side::Right))).map(|(left, right)| [left, right]);
        Some(Self { hips, legs, hands, links, front, leg, high })
    }

    /// Every joint that it asks for.
    pub fn joints(&self) -> impl Iterator<Item = usize> + '_ {
        let ends = self.links.iter().flat_map(|link| link.swings.into_iter().flat_map(|swings| swings.1));
        let all = self.links.iter().map(|link| link.joint).chain(ends).chain(self.legs.iter().map(Bends::end));
        all.chain([self.hips]).chain(self.hands.into_iter().flatten()).map(|joint| joint as usize)
    }
}

/// What a link does now.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Follows {
    joint: u32,
    above: Option<u8>,
    /// How the clip had it a tick ago, in the space of the model.
    was: Option<Quat>,
    /// How far it is from there, as an axis with the angle for its length, and how fast it turns.
    off: [Vec3; 2],
    /// The same for what the whole body did, beside the clip.
    drift: [Vec3; 2],
    /// What the pose gets of all of it. Now, and one tick before.
    turned: [Vec3; 2],
}

/// The body in motion. It belongs to an [`Animator3D`](crate::components3d::Animator3D). All of it is in the space of the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Sways {
    hips: u32,
    legs: [Bends; 2],
    links: Vec<Follows>,
    /// How far the hips are from their place in the clip. Now, and one tick before.
    shift: [Vec3; 2],
    lean: [Vec3; 2],
    /// Along y alone.
    dip: [Vec3; 2],
    weight: [Vec3; 2],
    /// Where the weight goes, for how many seconds more, and how many times it went.
    to: Vec2,
    waits: f32,
    times: u32,
    /// Where in a breath it is, how much it breathes and how much out of breath it is.
    breath: f32,
    lives: f32,
    tired: f32,
    /// How much it stands, and doesn't walk, crouch or fly.
    stands: f32,
    grip: Grip,
}

/// Whether both hands hold the same thing, such as a rifle. Then neither goes its own way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Grip {
    /// How far the hands are from each other on average, and by how much that changes, in lengths of a leg.
    far: f32,
    changes: f32,
    share: f32,
}

impl Grip {
    fn go_on(&mut self, far: f32, is_raised: bool, is_new: bool, dt: f32) {
        if is_new {
            // Nobody knows yet whether that changes.
            (self.far, self.changes) = (far, 0.1);
        }
        let near = 1.0 - (-dt / 0.5).exp();
        self.far += (far - self.far) * near;
        self.changes += ((far - self.far).abs() - self.changes) * near;
        let holds = (1.0 - smooth((self.far - 0.45) / 0.25)) * (1.0 - smooth((self.changes - 0.012) / 0.03));
        let goal = if is_raised { holds } else { 0.0 };
        self.share += (goal - self.share) * (1.0 - (-dt / 0.15).exp());
        if goal == 0.0 && self.share < 1.0e-3 {
            self.share = 0.0;
        }
    }
}

/// The same number for the same two, from 0 to 1.
fn chance(seed: u32, number: u32) -> f32 {
    let mut mixed = (seed.wrapping_mul(0x9E37_79B9) ^ number.wrapping_mul(0x85EB_CA6B)).wrapping_add(0x6A09_E667);
    mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D);
    mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297A_2D39);
    (mixed ^ (mixed >> 15)) as f32 / u32::MAX as f32
}

/// How full the lungs are: they fill quicker than they empty, and wait a moment.
fn breath(phase: f32) -> f32 {
    if phase < 0.4 { smooth(phase / 0.4) } else { 1.0 - smooth((phase - 0.4) / 0.5) }
}

/// The spring stands still at its goal once nobody could see the rest.
fn settles(now: &mut [Vec3; 2], goal: Vec3, still: [f32; 2]) {
    if now[0].distance_squared(goal) < still[0] * still[0] && now[1].length_squared() < still[1] * still[1] {
        *now = [goal, Vec3::ZERO];
    }
}

impl Sways {
    pub fn new(body: &Body, seed: u32) -> Self {
        let follows = |link: &Link| Follows {
            joint: link.joint,
            above: link.above,
            was: None,
            off: [Vec3::ZERO; 2],
            drift: [Vec3::ZERO; 2],
            turned: [Vec3::ZERO; 2],
        };
        Self {
            hips: body.hips,
            legs: body.legs,
            links: body.links.iter().map(follows).collect(),
            shift: [Vec3::ZERO; 2],
            lean: [Vec3::ZERO; 2],
            dip: [Vec3::ZERO; 2],
            weight: [Vec3::ZERO; 2],
            to: Vec2::ZERO,
            waits: 0.0,
            times: 0,
            // A crowd doesn't breathe in step.
            breath: chance(seed, 0),
            lives: 1.0,
            tired: 0.0,
            stands: 0.0,
            grip: Grip::default(),
        }
    }

    /// Whether it was made for this body.
    pub fn is_of(&self, body: &Body) -> bool {
        let same = |(own, link): (&Follows, &Link)| (own.joint, own.above) == (link.joint, link.above);
        self.hips == body.hips && self.links.len() == body.links.len() && self.links.iter().zip(&body.links).all(same)
    }

    /// Forgets how it moved. Somebody who was put elsewhere hasn't gone there, and one that is limp doesn't sway.
    pub fn forget(&mut self, is_limp: bool) {
        for link in &mut self.links {
            (link.was, link.off, link.drift) = (None, [Vec3::ZERO; 2], [Vec3::ZERO; 2]);
            if is_limp {
                link.turned = [Vec3::ZERO; 2];
            }
        }
        (self.lean, self.dip) = ([Vec3::ZERO; 2], [Vec3::ZERO; 2]);
        if is_limp {
            (self.shift, self.weight) = ([Vec3::ZERO; 2], [Vec3::ZERO; 2]);
            (self.to, self.waits, self.stands) = (Vec2::ZERO, 0.0, 0.0);
        }
    }

    /// The last tick is over, and nothing goes on in this one.
    pub fn hold(&mut self) {
        self.shift[1] = self.shift[0];
        for link in &mut self.links {
            (link.turned[1], link.was) = (link.turned[0], None);
        }
    }

    pub fn is_moving(&self) -> bool {
        self.shift[0] != self.shift[1] || self.links.iter().any(|link| link.turned[0] != link.turned[1])
    }

    /// One tick. `places` are the joints as the clips have them, and `free` says how much of a joint nobody aims with.
    pub fn go_on(&mut self, body: &Body, places: &[Affine3A], moves: &Moves, asked: &Asked, free: impl Fn(u32) -> f32) {
        let (dt, seed) = (moves.dt, moves.seed);
        let place = |joint: u32| Vec3::from(places[joint as usize].translation);
        let is_new = self.links.iter().all(|link| link.was.is_none());
        let left = Vec3::Y.cross(body.front);

        let ankles = body.legs.iter().map(|leg| place(leg.end()).y).fold(f32::MAX, f32::min);
        let upright = smooth(((place(body.hips).y - ankles) / body.high - 0.75) / 0.17);
        self.lives = (self.lives + (if moves.lives { dt } else { -dt }) / WAKES).clamp(0.0, 1.0);
        let lives = smooth(self.lives);
        // As fast as somebody as large as that has to run.
        let fast = moves.speed / (body.leg * moves.size / LEG).sqrt().max(0.1);
        let goal = smooth((fast - 2.2) / 3.0);
        self.tired += (goal - self.tired) * (1.0 - (-dt / TIRES[usize::from(goal < self.tired)]).exp());
        if goal == 0.0 && self.tired < 1.0e-3 {
            self.tired = 0.0;
        }
        self.breath = (self.breath + asked.breaths / 60.0 * (1.0 + QUICKER * self.tired) * dt).fract();
        let breathes = breath(self.breath) * (1.0 + DEEPER * self.tired) * lives * asked.breathing;

        // Into the way that the body is pushed.
        let push = moves.push.with_y(0.0).clamp_length_max(HARDEST);
        let ahead = push.dot(body.front);
        let push = body.front * ahead * if ahead < 0.0 { BRAKES } else { 1.0 } + left * push.dot(left) * ASIDE;
        // On the spot nothing pushes to the inside of a turn, and somebody leans to it all the same.
        let inside = -body.front * (moves.turned / dt).clamp(-8.0, 8.0) * INTO * (1.0 - smooth((fast - 0.5) / 1.5));
        let goal = if moves.is_aloft || moves.stumbles { Vec3::ZERO } else { Vec3::Y.cross(push) * LEANS + inside };
        self.lean = LEANING.go_on(self.lean, goal, dt);
        settles(&mut self.lean, goal, STILL);

        // Metres from here on, until they go into the pose.
        let leg = body.leg * moves.size;
        self.dip = LANDING.go_on(self.dip, Vec3::ZERO, dt);
        settles(&mut self.dip, Vec3::ZERO, [5.0e-5, 1.0e-3]);
        // In this tick it still came down with the feet. The knees give way from the next one on, or it would do both at once.
        if let Some(fell) = moves.landed.filter(|fell| *fell > SOFT) {
            self.dip[1].y -= (fell - SOFT) * GIVES_WAY;
        }
        let down = within(self.dip[0].min(Vec3::ZERO) * asked.follow, DEEPEST * leg).y;

        let goal = (1.0 - smooth((fast - 0.1) / 0.5)) * upright * f32::from(!moves.is_aloft);
        self.stands += (goal - self.stands).clamp(-dt / STOPS, dt / STOPS);
        let stands = smooth(self.stands) * lives;
        if stands == 0.0 {
            (self.to, self.waits, self.weight) = (Vec2::ZERO, 0.0, [Vec3::ZERO; 2]);
        } else {
            self.waits -= dt;
            if self.waits <= 0.0 {
                self.times = self.times.wrapping_add(1);
                let by = |what: u32| chance(seed, self.times.wrapping_mul(4).wrapping_add(what));
                // From one leg to the other, now more and now less.
                let side = if self.times % 2 == seed % 2 { 1.0 } else { -1.0 };
                self.to = Vec2::new(side * (0.35 + 0.65 * by(1)), by(2) * 2.0 - 1.0);
                self.waits = WAITS[0] + (WAITS[1] - WAITS[0]) * by(3);
            }
            let goal = (left * self.to.x * SIDE + body.front * self.to.y * AHEAD) * leg / LEG;
            self.weight = SHIFTING.go_on(self.weight, goal, dt);
        }
        let weight = self.weight[0] * stands * asked.weight_shift;
        let shift = (weight + Vec3::Y * down) / moves.size;
        self.shift = [shift, self.shift[0]];

        if let Some(hands) = body.hands {
            let [one, other] = hands.map(place);
            let is_raised = one.y.min(other.y) > place(body.hips).y;
            self.grip.go_on(one.distance(other) / body.leg, is_raised, is_new, dt);
        }
        // Bent to the front over knees that give way, and back over the leg that has the weight.
        let bows = Vec3::Y.cross(body.front) * -down * BOWS / (moves.size * body.leg / LEG).max(1.0e-3);
        let lean = within(self.lean[0] * asked.follow, LOWEST) + bows;
        let tilts = body.front * weight.dot(left) / leg.max(1.0e-3) * 0.5;
        let back = Quat::from_rotation_y(-moves.turned);
        let mut chest = 0;
        for number in 0..self.links.len() {
            let (link, own) = (&body.links[number], &mut self.links[number]);
            let is = turn_of(&places[link.joint as usize]);
            let went = own.was.map_or(Vec3::ZERO, |was| {
                let went = is * was.inverse();
                (if went.w < 0.0 { -went } else { went }).to_scaled_axis()
            });
            own.was = Some(is);
            let went = if went.length() < CUT { went } else { Vec3::ZERO };
            // It stays where it was in the world, and the clip and the body have gone on.
            (own.off, own.drift) = (own.off.map(|off| back * off), own.drift.map(|off| back * off));
            own.off[0] = (own.off[0] - went).clamp_length_max(link.limit * 3.0);
            own.off = link.spring.go_on(own.off, Vec3::ZERO, dt);
            settles(&mut own.off, Vec3::ZERO, STILL);
            let swings = link.swings.map_or(Vec3::ZERO, |(by, [from, to])| {
                (place(to) - place(from)).normalize_or_zero().cross(-moves.push.clamp_length_max(HARDEST)) * by
            });
            let (spring, farthest) = link.drifts;
            own.drift[0] = (own.drift[0] - Vec3::Y * moves.turned * link.turns).clamp_length_max(farthest * 3.0);
            own.drift = spring.go_on(own.drift, swings, dt);
            settles(&mut own.drift, swings, STILL);
            let mut turned = within(own.off[0], link.limit) * asked.follow + within(own.drift[0] * asked.follow, farthest);
            turned += lean * link.leans + link.breath * breathes + tilts * link.tilts;
            match link.kind {
                Kind::Trunk => chest = number,
                Kind::Head => {}
                Kind::Collar | Kind::Arm => turned = turned.lerp(self.links[chest].turned[0], self.grip.share),
            }
            let own = &mut self.links[number];
            own.turned = [turned * free(link.joint), own.turned[0]];
        }
    }

    /// Puts it into a pose with the places of its joints. `moved` is room to be used again.
    pub fn bend(&self, rig: &Rig, alpha: f32, strength: f32, (pose, places): (&mut Pose, &mut Vec<Affine3A>), moved: &mut Vec<bool>) {
        let end = pose.len().min(places.len()).min(rig.joints.len());
        let joints = self.links.iter().map(|link| link.joint).chain([self.hips]).chain(self.legs.iter().map(Bends::end));
        if joints.into_iter().any(|joint| joint as usize >= end) {
            return;
        }
        let mut turns = [Quat::IDENTITY; MOST];
        let mut is_bent = false;
        for (number, link) in self.links.iter().enumerate().take(MOST) {
            let turned = link.turned[1].lerp(link.turned[0], alpha) * strength;
            let above = link.above.map_or(Quat::IDENTITY, |above| turns[usize::from(above)]);
            let joint = link.joint as usize;
            if turned.is_finite() {
                turns[number] = Quat::from_scaled_axis(turned);
            }
            let by = above.inverse() * turns[number];
            if turns[number] == above {
                continue;
            }
            // What it hangs on has turned by `above` already, which cancels out here.
            let parent = rig.joints[joint].parent.map_or(Quat::IDENTITY, |parent| turn_of(&places[parent as usize]));
            pose[joint].rotation = (parent.inverse() * by * parent * pose[joint].rotation).normalize();
            is_bent = true;
        }
        let shift = self.shift[1].lerp(self.shift[0], alpha) * strength;
        let above = rig.joints[self.hips as usize].parent.map_or(Affine3A::IDENTITY, |parent| places[parent as usize]);
        let shifts = shift != Vec3::ZERO && shift.is_finite() && above.matrix3.determinant().abs() > 1.0e-12;
        let feet = self.legs.map(|leg| {
            let foot = places[leg.end() as usize];
            (leg, Vec3::from(foot.translation), turn_of(&foot), 1.0)
        });
        if shifts {
            pose[self.hips as usize].translation += above.inverse().transform_vector3(shift);
        }
        if is_bent || shifts {
            rig.joints_into(pose, places);
        }
        if shifts {
            plant(rig, (pose, places), moved, self.hips as usize, feet);
        }
    }
}
