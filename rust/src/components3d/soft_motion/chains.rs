//! Ponytails, hair, skirts and tails: rows of joints that hang on the body. The end of each joint is a small weight on a spring
//! toward its place at rest. It stays behind, swings, hangs down and slides along the body, whatever keys a clip has for it.

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::Moves;
use super::spring::Spring;
use crate::components3d::Anatomy;
use crate::components3d::ragdoll::plan::{Plan, words};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};

/// More links than this aren't simulated. The clip has the others.
const MOST: usize = 64;
/// Parts of the body that a link may touch.
const TOUCHES: usize = 5;
/// How much of its room at rest the body leaves to a link, so that hair that lies on a head isn't pushed off it.
const ROOM: f32 = 0.97;
const GRAVITY: f32 = 9.81;
/// Metres a second, in a second, by which the air slows it for each metre a second.
const AIR: f32 = 0.8;
/// Metres a second, in a second, that count at most. A script that stops somebody within a few ticks asks for more than any legs do.
const HARDEST: f32 = 12.0;
/// Metres, and metres a second, below which it is where it belongs.
const STILL: [f32; 2] = [5.0e-5, 1.0e-3];

/// What hangs on a body, by the words in its name. Those in the first list stand alone.
#[derive(Clone, Copy, Debug)]
struct Stuff {
    spring: Spring,
    /// Radians from its place at rest at most, for one that hangs alone. The links of a row share a little more than that, so that
    /// none of them winds round a neck.
    limit: f32,
}

fn stuff(name: &str) -> Option<Stuff> {
    const EARS: (&[&str], &[&str]) = (&["ear", "ears"], &[]);
    const HAIR: (&[&str], &[&str]) = (&["bang", "bangs"], &["hair", "ponytail", "pigtail", "braid"]);
    const CLOTH: (&[&str], &[&str]) = (&["coat"], &["skirt", "cloth", "cape", "cloak", "ribbon", "scarf", "strap"]);
    const TAILS: (&[&str], &[&str]) = (&[], &["tail"]);
    const GEAR: (&[&str], &[&str]) = (&["bag", "gear"], &["backpack", "rucksack", "pouch", "satchel", "holster", "scabbard", "quiver"]);
    let words = words(name);
    let is = |(alone, inside): (&[&str], &[&str])| {
        words.iter().any(|word| alone.contains(&word.as_str()) || inside.iter().any(|part| word.contains(part)))
    };
    let of = |hertz, damping, degrees: f32| Some(Stuff { spring: Spring::new(hertz, damping), limit: degrees.to_radians() });
    match () {
        () if is(HAIR) => of(2.0, 0.3, 40.0),
        () if is(CLOTH) => of(2.6, 0.5, 40.0),
        () if is(TAILS) => of(2.0, 0.3, 40.0),
        () if is(EARS) => of(5.0, 0.35, 25.0),
        () if is(GEAR) => of(3.0, 0.5, 6.0),
        () => None,
    }
}

/// Whether a joint hangs on a body and isn't a part of it, by its name.
pub(super) fn is_loose(name: &str) -> bool {
    stuff(name).is_some()
}

#[derive(Clone, Debug)]
struct Link {
    joint: u32,
    stuff: Stuff,
    /// Its end, as seen from it.
    tip: Vec3,
    /// How the joint it hangs on is turned at rest, in the space of the model.
    hangs: Quat,
    /// The parts of the body it may touch, and how near its end may come to the middle of each, in units of the model.
    touches: Vec<(u8, f32)>,
}

/// A part of the body that nothing goes through. Its ends are seen from its joint.
#[derive(Clone, Debug)]
struct Part {
    joint: u32,
    ends: [Vec3; 2],
}

/// What is known of all that hangs on a model.
#[derive(Clone, Debug, Default)]
pub(super) struct Chains {
    links: Vec<Link>,
    parts: Vec<Part>,
}

impl Chains {
    pub fn of(rig: &Rig, anatomy: &Anatomy) -> Self {
        let rest = rig.joints_of(&rig.rest());
        // Whatever carries a part of the body isn't loose, whatever its name is.
        let carries = rig.carriers_of(anatomy.mapping.body.joints.values().map(|joint| *joint as usize));
        let is_loose = |joint: usize| if carries[joint] { None } else { stuff(&rig.joints[joint].name) };
        let above = |joint: usize| rig.joints[joint].parent.map(|parent| parent as usize);
        let place = |joint: usize| Vec3::from(rest[joint].translation);
        let mut links: Vec<Link> = vec![];
        for joint in 0..rig.joints.len() {
            let (Some(own), Some(parent)) = (is_loose(joint), above(joint)) else { continue };
            // The whole model may be called "Ponytail". Something has to hold what hangs.
            if links.len() == MOST || rest[joint].matrix3.determinant().abs() < 1.0e-12 {
                continue;
            }
            let next: Vec<Vec3> = (joint + 1..rig.joints.len()).filter(|next| above(*next) == Some(joint)).map(place).collect();
            let far = |tip: Vec3| tip.distance(place(joint)) > 1.0e-4;
            let middle = next.iter().sum::<Vec3>() / next.len().max(1) as f32;
            let end = if next.is_empty() { None } else { Some(middle) }.filter(|end| far(*end));
            // The last one of a row reaches to the end of what goes with it, or as far as the one before.
            let box_end = || {
                let bone = rig.bones.iter().find(|bone| bone.joint as usize == joint && bone.low.cmple(bone.high).all())?;
                let middle = (rest[joint] * bone.bind).transform_point3((bone.low + bone.high) * 0.5);
                Some(place(joint) + (middle - place(joint)) * 2.0)
            };
            let goes_on = || Some(place(joint) * 2.0 - place(parent));
            let Some(tip) = end.or_else(|| box_end().filter(|end| far(*end))).or_else(|| goes_on().filter(|end| far(*end))) else { continue };
            links.push(Link {
                joint: joint as u32,
                stuff: own,
                tip: rest[joint].inverse().transform_point3(tip),
                hangs: turn_of(&rest[parent]),
                touches: vec![],
            });
        }
        if links.is_empty() {
            return Self::default();
        }
        let hangs_on = |link: &Link| links.iter().position(|other| Some(other.joint) == rig.joints[link.joint as usize].parent);
        let on: Vec<Option<usize>> = links.iter().map(hangs_on).collect();
        // How many there are in the longest row that goes through each.
        let above = |link: usize| std::iter::successors(Some(link), |link| on[*link]).count();
        let mut rows: Vec<usize> = (0..links.len()).map(above).collect();
        for link in (0..links.len()).rev() {
            if let Some(on) = on[link] {
                rows[on] = rows[on].max(rows[link]);
            }
        }
        links.iter_mut().zip(rows).for_each(|(link, row)| link.stuff.limit /= (row as f32).powf(0.65));
        let is_link = |joint: u32| links.iter().any(|link| link.joint == joint);
        let planned: Vec<_> = Plan::of(rig, anatomy).parts.into_iter().filter(|part| !is_link(part.joint)).collect();
        let near = |part: usize, at: Vec3| at.distance(nearest(planned[part].ends, at));
        let touches: Vec<Vec<(u8, f32)>> = links
            .iter()
            .map(|link| {
                let tip = rest[link.joint as usize].transform_point3(link.tip);
                let mut all: Vec<usize> = (0..planned.len()).collect();
                all.sort_by(|a, b| (near(*a, tip) - planned[*a].radius).total_cmp(&(near(*b, tip) - planned[*b].radius)));
                all.truncate(TOUCHES);
                // Hair is a finger or two thick, and a body wears clothes. It only makes room where there is some at rest.
                let own = rig.bones.iter().filter(|bone| bone.joint == link.joint && bone.low.cmple(bone.high).all());
                let thick = own.map(|bone| (bone.high - bone.low).min_element() * 0.5).fold(0.0, f32::max);
                all.into_iter().map(|part| (part as u8, (planned[part].radius + thick).min(near(part, tip) * ROOM))).collect()
            })
            .collect();
        links.iter_mut().zip(touches).for_each(|(link, touches)| link.touches = touches);
        let part = |part: &crate::components3d::ragdoll::plan::Planned| {
            let inverse = rest[part.joint as usize].inverse();
            Part { joint: part.joint, ends: part.ends.map(|end| inverse.transform_point3(end)) }
        };
        Self { links, parts: planned.iter().map(part).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// Every joint that it asks for.
    pub fn joints(&self) -> impl Iterator<Item = usize> + '_ {
        self.links.iter().map(|link| link.joint).chain(self.parts.iter().map(|part| part.joint)).map(|joint| joint as usize)
    }
}

/// The place on a line between two ends that is nearest to another one.
fn nearest([from, to]: [Vec3; 2], at: Vec3) -> Vec3 {
    let way = to - from;
    from + way * ((at - from).dot(way) / way.length_squared().max(1.0e-12)).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Hangs {
    joint: u32,
    /// Where its end is, as seen from the place of the model but with the axes of the world, and how fast it goes beside the model.
    tip: Vec3,
    speed: Vec3,
    /// How it is turned on what it hangs on. Now, and one tick before.
    turn: [Quat; 2],
}

/// All of that in motion. It belongs to an [`Animator3D`](crate::components3d::Animator3D).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Swings {
    links: Vec<Hangs>,
    /// How much of it there is against the keys of the clip.
    share: f32,
    /// Its first tick is still to come, or it was put somewhere else.
    is_new: bool,
}

impl Swings {
    pub fn new(chains: &Chains) -> Self {
        let hangs = |link: &Link| Hangs { joint: link.joint, tip: Vec3::ZERO, speed: Vec3::ZERO, turn: [Quat::IDENTITY; 2] };
        Self { links: chains.links.iter().map(hangs).collect(), share: 0.0, is_new: true }
    }

    pub fn is_of(&self, chains: &Chains) -> bool {
        self.links.len() == chains.links.len() && self.links.iter().zip(&chains.links).all(|(own, link)| own.joint == link.joint)
    }

    pub fn forget(&mut self) {
        self.is_new = true;
    }

    pub fn hold(&mut self) {
        self.links.iter_mut().for_each(|link| link.turn[1] = link.turn[0]);
    }

    pub fn is_moving(&self) -> bool {
        self.links.iter().any(|link| link.turn[0] != link.turn[1])
    }

    /// One tick. `places` are the joints of the body as they are shown at its end, and `matrix` is the one of the model.
    pub fn go_on(&mut self, chains: &Chains, rig: &Rig, places: &mut [Affine3A], matrix: &Affine3A, moves: &Moves, share: f32) {
        let mut own = *matrix;
        own.translation = Vec3::ZERO.into();
        let (dt, is_new) = (moves.dt, std::mem::take(&mut self.is_new));
        self.share = share.clamp(0.0, 1.0);
        let turned = turn_of(&own);
        // Seen from the model, all goes the other way.
        let gets = (moves.push * -1.0).clamp_length_max(HARDEST);
        let air = ((moves.wind - moves.velocity) * AIR).clamp_length_max(HARDEST);
        for (number, link) in chains.links.iter().enumerate() {
            let joint = link.joint as usize;
            let Some(parent) = rig.joints[joint].parent.map(|parent| places[parent as usize]) else { continue };
            let at_rest = parent * rig.joints[joint].rest.matrix();
            let head = own.transform_point3(at_rest.translation.into());
            let there = own.transform_point3(at_rest.transform_point3(link.tip));
            let (long, straight) = ((there - head).length(), (there - head).normalize_or(Vec3::NEG_Y));
            let above = turned * turn_of(&parent);
            // How it lies at rest has its weight in it. Only what its weight pulls to another side now is new.
            let weight = Vec3::NEG_Y - above * (link.hangs.inverse() * Vec3::NEG_Y);
            let spring = link.stuff.spring;
            let goal = there + (weight * GRAVITY + air) / (spring.turns() * spring.turns());
            let state = &mut self.links[number];
            let mut now = if is_new { [goal, Vec3::ZERO] } else { spring.go_on([state.tip, state.speed + gets * dt], goal, dt) };
            // It is as long as it is, and bends only so far.
            let limited = |now: &mut [Vec3; 2]| {
                let way = (now[0] - head).normalize_or(straight);
                let far = straight.angle_between(way);
                let bent = if far > link.stuff.limit { straight.rotate_towards(way, link.stuff.limit) } else { way };
                if far > link.stuff.limit {
                    now[1] *= 0.5;
                }
                now[1] = now[1].reject_from_normalized(bent);
                now[0] = head + bent * long;
            };
            limited(&mut now);
            let mut touched = false;
            for (part, room) in &link.touches {
                let part = &chains.parts[usize::from(*part)];
                let place = own * places[part.joint as usize];
                let middle = nearest(part.ends.map(|end| place.transform_point3(end)), now[0]);
                let (out, room) = (now[0] - middle, room * moves.size);
                if out.length_squared() < room * room
                    && let Some(out) = out.try_normalize()
                {
                    now[0] = middle + out * room;
                    now[1] -= out * now[1].dot(out).min(0.0);
                    touched = true;
                }
            }
            if touched {
                limited(&mut now);
            }
            let rests = head + (goal - head).normalize_or(straight) * long;
            // One that leans on the body stops beside that place, once nobody moves any more.
            let rests = if !moves.lives && now[0].distance_squared(state.tip) < STILL[0] * STILL[0] { state.tip } else { rests };
            if now[0].distance_squared(rests) < STILL[0] * STILL[0] && now[1].length_squared() < STILL[1] * STILL[1] {
                now = [rests, Vec3::ZERO];
            }
            (state.tip, state.speed) = (now[0], now[1]);
            let way = (now[0] - head).normalize_or(straight);
            let turn = Quat::from_rotation_arc(straight, way) * turned * turn_of(&at_rest);
            let turn = (above.inverse() * turn).normalize();
            let turn = if turn.is_finite() { turn } else { rig.joints[joint].rest.rotation };
            state.turn = [turn, if is_new { turn } else { state.turn[0] }];
            let mut place = rig.joints[joint].rest;
            place.rotation = turn;
            places[joint] = parent * place.matrix();
        }
    }

    /// Puts it into a pose, and says whether that changed anything.
    pub fn bend(&self, alpha: f32, strength: f32, pose: &mut Pose) -> bool {
        let share = self.share * strength;
        if self.is_new || share <= 0.0 {
            return false;
        }
        for link in &self.links {
            if let Some(own) = pose.get_mut(link.joint as usize) {
                own.rotation = own.rotation.slerp(link.turn[1].slerp(link.turn[0], alpha), share);
            }
        }
        true
    }
}
