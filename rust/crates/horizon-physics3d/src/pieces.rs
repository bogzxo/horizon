//! Things that break. A thing is whole, one body or none, until something tears so many of the bonds between its pieces that
//! a part of it hangs on nothing any more. From then on each piece has a collider, and pieces that still hold together are
//! one body.
//!
//! What is about to hit something breaks it before the step. Then the ball meets loose pieces and pushes them away with what
//! it brings along. If it met the whole wall first, it would stop there, and the wall would fall apart behind it without
//! a push.
//!
//! What has come loose is no entity, but water carries it and the wind takes it along as it does with any other body. What breaks
//! off something that stands still says so to whoever looks at the ground, such as the rain and the grass.
//!
//! Everything goes by the numbers of the entities, pieces and bonds, and nothing here asks a camera or a clock.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use glam::Vec3;
use horizon_scene::EntityId;
use rapier3d::dynamics::{CoefficientCombineRule, LockedAxes, RigidBody, RigidBodyBuilder, RigidBodyHandle};
use rapier3d::geometry::{Aabb, Collider, ColliderBuilder, ColliderHandle, Group as Layers, InteractionGroups};
use rapier3d::math::Pose;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::pipeline::{ActiveEvents, QueryFilter};

use crate::character::MASS;
use crate::convert::{quat, vec3, vector};
use crate::floats::{Afloat, Part};
use crate::scaled::{cast_shapes, distance};
use crate::shapes::{Built, Fragment3D, Fragments3D, ShapeRegistry, SharedData, worker_hulls};
use crate::solver::{Kind, Record, Sim, Source, State, rapier};
use crate::{ALL_LAYERS, Physics3D, ShapeKey};

/// So many metres from where a blow lands, half of it is left. Beyond that it is soon gone, so a ball goes through a wall and
/// leaves the rest standing.
const REACH: f32 = 0.5;
/// Metres a second. Whatever comes more slowly breaks nothing, however heavy it is.
const SLOWEST: f32 = 1.0;
/// A bond that a blow brings to this share of what it bears is cracked. From then on it holds what hangs on it only over so much
/// less of a distance.
const CRACKED: f32 = 0.1;
const WEAKER: f32 = 4.0;
/// Seconds until what has lost its support gives way.
const GIVES: f32 = 0.35;
/// A piece is held by what stands within so many metres of it when the thing breaks.
const HELD: f32 = 0.03;
/// Loose bodies in the whole world, those that move and those that lie.
const MOST_MOVING: usize = 256;
const MOST_LYING: usize = 1024;
const NEW_DEBRIS_PER_TICK: usize = 32;

fn debris_budget() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("HORIZON_TRIAL_DEBRIS_BUDGET").is_some_and(|value| value == "1"))
}
/// Seconds in which one that has to go gets smaller until it is gone.
const VANISHES: f32 = 1.5;
/// Metres a second. An explosion or a blow makes nothing faster than this.
const FASTEST: f32 = 40.0;
/// The same for the pieces before a figure or a platform, by how fast that comes.
const AHEAD: f32 = 1.5;
/// A figure is soft and gives way itself, so only this much of its blow lands at once.
const SOFT: f32 = 0.35;
/// Metres a second that legs take when it lands, a fall from about 1.3 m, and the part of that which still gets through.
const LEGS: f32 = 5.0;
const FEET: f32 = 0.1;
/// Of its speed, a figure loses at most so much to what it runs through, and of its momentum it gives at most so much to that.
const STUMBLES: f32 = 0.3;
const GIVEN: f32 = 0.5;
/// Metres before a figure in which nothing may be left that would stop it, and how much faster than the figure that flies.
const CLEAR: f32 = 0.4;
const FLIES: f32 = 1.2;
/// Metres below its thing. What has fallen that far never lands.
const LOST: f32 = 500.0;
/// Kilograms. rapier has no use for a splinter of a few grams between two heavy stones.
const LIGHTEST: f32 = 0.05;
/// What a blow of something that nothing moves weighs, such as a platform.
const HEAVY: f32 = 1000.0;
/// Of a blow, breaking takes at most so much.
const SPENT: f32 = 0.5;
/// Metres a second that pieces a metre from the middle get when all of a thing falls apart, and a larger thing falls apart as it would
/// in a film of a small one. Without that a wall would stand there like one without mortar.
const CRUMBLES: f32 = 1.5;
/// To which sides the pieces go then, one after the other. All of a thin wall lies above and beside its middle, so nothing would come
/// out of it by the way from there alone.
const SIDES: [Vec3; 8] = [
    Vec3::new(0.0, 0.0, 1.0),
    Vec3::new(0.0, 0.0, -1.0),
    Vec3::new(1.0, 0.0, 0.0),
    Vec3::new(-1.0, 0.0, 0.0),
    Vec3::new(0.7, 0.0, 0.7),
    Vec3::new(-0.7, 0.0, -0.7),
    Vec3::new(0.7, 0.0, -0.7),
    Vec3::new(-0.7, 0.0, 0.7),
];
/// Seconds after which a loose piece that has stayed in its place counts as lying.
const LIES: f32 = 2.0;
/// How far, in metres, it may go and still be in its place. In a heap that has been moving for more than so many seconds that
/// grows by so much a second, up to the last of them, as such a heap settles a little for minutes and costs a lot meanwhile.
const NEAR: [f32; 4] = [0.02, 3.0, 0.02, 0.2];
/// Seconds after which one that only trembles is held back, and how much, for its way and for its turn.
const CALMS: f32 = 0.5;
const HOLDS_BACK: [f32; 2] = [2.0, 6.0];
/// The momentum that frees a held piece, for each kilogram of it.
const STIRS: f32 = 0.5;
/// How far around what moves that is looked for, in metres. A figure stops a little before what it runs into.
const NEARBY: f32 = 0.05;
/// What turns is always held back a little.
const TURNS: f32 = 0.1;
/// How close, in metres, things have to come to touch in the next step.
const TOUCH: f32 = 0.002;
/// Where a collider has the number of its piece, and one more. Below it are the bits of the figures.
const PIECE: u32 = 64;
/// The group of a piece that isn't there any more.
const GONE: u16 = u16::MAX;

/// How something breaks.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Breakable3DSetup {
    /// A [`ShapeData::Fragments`](crate::ShapeData::Fragments) in the registry. Until it is there, nothing breaks the thing.
    pub pieces: ShapeKey,
    /// Newton seconds that tear a square metre.
    pub toughness: f32,
    /// Kilograms in a cubic metre. Something with a body of its own shares out the mass of that.
    pub density: f32,
    pub friction: f32,
    pub restitution: f32,
    /// Metres. Once it is broken, it holds itself so much further out to the side of what is below it than it did while it was
    /// whole. What reaches out further than that gives way a moment later. With 0 nothing does.
    pub span: f32,
    /// Seconds that a loose piece lies there before it goes. With 0 it stays as long as there is room for it.
    pub stays: f32,
    /// Places in the space of the thing. The pieces in which they are never come loose, unless it has a body that moves.
    pub anchored: Vec<Vec3>,
}

/// Something that broke in the last step.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Break3D {
    pub entity: EntityId,
    pub point: Vec3,
    /// Newton seconds that the whole thing got. Of an explosion that is what came to the sides it turned to it, and of
    /// [`Physics3D::shatter`] without a number what tearing it took. 0 for what gives way later because nothing supports it any longer.
    pub impulse: f32,
    /// How many chunks came loose.
    pub chunks: u32,
    /// Metres from the point to the last crack.
    pub size: f32,
    /// Who hit it. `None` for an explosion and for [`Physics3D::shatter`].
    pub by: Option<EntityId>,
}

/// An explosion of the last step, see [`Physics3D::explode`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Explosion3D {
    pub at: Vec3,
    pub radius: f32,
    pub impulse: f32,
}

/// A piece that is too small to be a body. Whoever draws makes splinters and dust of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dust3D {
    pub entity: EntityId,
    pub piece: u16,
    /// Where its middle was, and how fast.
    pub place: Vec3,
    pub velocity: Vec3,
    /// Metres across.
    pub length: f32,
}

/// Where the space of the whole thing is for one of its pieces.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PiecePlace3D {
    pub position: Vec3,
    pub rotation: glam::Quat,
    /// 1, and less for one that is vanishing. 0 is gone.
    pub size: f32,
}

/// A blow or an explosion that somebody has asked for.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Strike {
    /// What it hits. `None` is an explosion.
    entity: Option<EntityId>,
    /// `None` is the middle of the thing.
    at: Option<Vec3>,
    radius: f32,
    /// `None` breaks all of it.
    impulse: Option<f32>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Breakable {
    setup: Breakable3DSetup,
    /// A bit for each bond that is torn.
    torn: Vec<u32>,
    /// The same for those that are cracked.
    cracked: Vec<u32>,
    /// Seconds until it is known what of it has lost its support. 0 if nothing has changed.
    gives: f32,
    broken: Option<Broken>,
    #[serde(skip)]
    known: Option<SharedData>,
    /// Newton seconds. Less than this tears none of the bonds.
    #[serde(skip)]
    weakest: f32,
    /// By piece, whether it is anchored. Empty if none is.
    #[serde(skip)]
    anchored: Vec<bool>,
    /// Groups whose broken bonds still need to become separate bodies. Rebuilt from the bonds on restore.
    #[serde(skip)]
    pending: BTreeSet<usize>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct Broken {
    scale: Vec3,
    /// Of the collider that the whole thing had.
    layers: [u32; 2],
    /// Where the pieces that stand still are.
    at: Pose,
    /// By piece.
    group: Vec<u16>,
    colliders: Vec<Option<ColliderHandle>>,
    /// Whether something that stands still holds it.
    held: Vec<bool>,
    /// By piece, how far it reached out from what holds it while everything was whole.
    reached: Vec<f32>,
    /// Nothing held the thing, and still it stood. Then its largest part goes on doing so.
    hangs: bool,
    /// How much of its room it fills. A crate is hollow, and its boards sink deeper into water than it did.
    fills: f32,
    /// Pieces that hold together. The first group is what is left of the thing itself, and goes where that goes.
    groups: Vec<Group>,
    #[serde(skip)]
    temporary_shapes: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct Group {
    body: Option<RigidBodyHandle>,
    pieces: Vec<u16>,
    /// Half of the box around it, in the space of the thing at its size.
    half: Vec3,
    /// Set while it is in water.
    afloat: Option<Afloat>,
    lee: crate::weather::Lee,
    /// Seconds for which it has been asleep.
    calm: f32,
    /// Seconds for which it has been loose.
    age: f32,
    /// Seconds for which it has been in its place, up to [`LIES`], and where that is.
    stays: f32,
    rests: Pose,
    /// While it is held in its place: what it lies on or leans against, and where the middle of each of that was.
    against: Option<Vec<(ColliderHandle, Vec3)>>,
    /// Where it was when it began to vanish, and how long ago.
    vanishes: Option<(Pose, f32)>,
}

/// What happens to a loose piece that comes to rest.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rest {
    Free,
    HeldBack,
    Held,
}

/// Something that is about to hit a thing.
#[derive(Clone, Copy, Debug)]
struct Blow {
    entity: EntityId,
    piece: Option<u16>,
    at: Vec3,
    /// Newton seconds.
    impulse: f32,
    /// What hits it, if that is something that can be slowed down.
    by: Striker,
    /// Where it is heading, and how fast it makes the pieces at most that it doesn't push itself.
    way: Vec3,
    fastest: f32,
    who: Option<EntityId>,
}

#[derive(Clone, Copy, Debug)]
enum Striker {
    Nobody,
    /// It meets the loose pieces in the step that follows and pushes them away.
    Body(RigidBodyHandle),
    /// A figure that walks. rapier gives it no weight.
    Figure(EntityId),
}

impl Breakable {
    /// The pieces that stay where they are.
    #[cfg(test)]
    pub(crate) fn standing(&self) -> &[u16] {
        self.broken.as_ref().map_or(&[], |broken| &broken.groups[0].pieces)
    }

    fn is_torn(&self, bond: usize) -> bool {
        has(&self.torn, bond)
    }

    /// Which pieces reach out too far from what holds them, by what is left of the bonds.
    fn reaches_too_far(&self, fragments: &Fragments3D, broken: &Broken) -> Vec<bool> {
        let bond = |number: usize| match (self.is_torn(number), has(&self.cracked, number)) {
            (true, _) => None,
            (_, true) => Some(WEAKER),
            _ => Some(1.0),
        };
        let now = reach(fragments, &broken.held, broken.scale, broken.at, bond);
        let too_far = |piece: usize| {
            broken.group[piece] == 0 && now[piece] > broken.reached.get(piece).copied().unwrap_or(0.0) + self.setup.span
        };
        (0..now.len()).map(too_far).collect()
    }

    fn fragments(&self) -> Option<&Fragments3D> {
        self.known.as_ref()?.fragments()
    }

    /// The loose parts that have a body, by their numbers.
    pub fn loose(&self) -> impl Iterator<Item = (usize, RigidBodyHandle)> + '_ {
        let groups = self.broken.iter().flat_map(|broken| broken.groups.iter().enumerate().skip(1));
        groups.filter_map(|(number, group)| Some((number, group.body?)))
    }

    fn group(&self, group: usize) -> Option<&Group> {
        self.broken.as_ref()?.groups.get(group)
    }

    pub fn body_of(&self, group: usize) -> Option<RigidBodyHandle> {
        self.group(group)?.body
    }

    /// Every part with a body and half of the box around it, for the wind. The first one is what is left of the thing.
    pub fn sails(&mut self) -> impl Iterator<Item = (usize, RigidBodyHandle, Vec3, &mut crate::weather::Lee)> + '_ {
        let groups = self.broken.iter_mut().flat_map(|broken| broken.groups.iter_mut().enumerate());
        groups.filter_map(|(number, group)| Some((number, group.body?, group.half, &mut group.lee)))
    }

    pub fn friction(&self) -> f32 {
        self.setup.friction
    }

    pub fn afloat(&self, group: usize) -> Option<Afloat> {
        self.group(group)?.afloat
    }

    pub fn set_afloat(&mut self, group: usize, afloat: Option<Afloat>) {
        if let Some(group) = self.broken.as_mut().and_then(|broken| broken.groups.get_mut(group)) {
            group.afloat = afloat;
        }
    }

    /// Adds the colliders of a part, for the water. What comes back is how many cubic metres it has and how much of them it fills.
    /// `None` for what is whole or gone.
    pub fn parts_of(&self, group: usize, into: &mut Vec<Part>) -> Option<[f32; 2]> {
        let (broken, fragments) = (self.broken.as_ref()?, self.fragments()?);
        let pieces = broken.groups.get(group).map(|group| &group.pieces).filter(|pieces| !pieces.is_empty())?;
        let longer = fragments.longer(broken.scale);
        let mut volume = 0.0;
        for piece in pieces {
            let (number, own) = (usize::from(*piece), &fragments.pieces[usize::from(*piece)]);
            volume += own.volume;
            let part = |collider| Part { collider, middle: own.middle * broken.scale, reach: own.length * longer };
            into.extend(broken.colliders[number].map(part));
        }
        Some([volume * fragments.growth(broken.scale), broken.fills])
    }

    /// The colliders of the pieces and what the registry knows about them.
    pub fn colliders(&self) -> impl Iterator<Item = (ColliderHandle, Built)> + '_ {
        self.broken.iter().flat_map(|broken| {
            broken.colliders.iter().enumerate().filter_map(|(piece, handle)| {
                let built = Built {
                    key: self.setup.pieces,
                    scale: broken.scale,
                    hull: true,
                    carried: false,
                    of_body: false,
                    piece: Some(piece as u16),
                };
                Some(((*handle)?, built))
            })
        })
    }

    /// Splits the pieces into those that still hold together. Both the parts and what is in them are in the order of the
    /// numbers.
    fn parts(&self, fragments: &Fragments3D, pieces: &[u16]) -> Vec<Vec<u16>> {
        const OTHER: u16 = u16::MAX;
        let mut above = vec![OTHER; fragments.pieces.len()];
        pieces.iter().for_each(|piece| above[usize::from(*piece)] = *piece);
        let top = |above: &mut [u16], mut piece: u16| {
            while above[usize::from(piece)] != piece {
                let next = above[usize::from(above[usize::from(piece)])];
                above[usize::from(piece)] = next;
                piece = next;
            }
            piece
        };
        for (number, bond) in fragments.bonds.iter().enumerate() {
            let [a, b] = bond.pieces;
            if self.is_torn(number) || above[usize::from(a)] == OTHER || above[usize::from(b)] == OTHER {
                continue;
            }
            let (a, b) = (top(&mut above, a), top(&mut above, b));
            above[usize::from(a.max(b))] = a.min(b);
        }
        // The top of a part is its lowest number, so it comes before all the others.
        let mut parts: Vec<Vec<u16>> = Vec::new();
        let mut number = vec![0; fragments.pieces.len()];
        let mut sorted = pieces.to_vec();
        sorted.sort_unstable();
        for piece in sorted {
            let first = top(&mut above, piece);
            if first == piece {
                number[usize::from(piece)] = parts.len();
                parts.push(vec![piece]);
            } else {
                parts[number[usize::from(first)]].push(piece);
            }
        }
        parts
    }
}

/// Whether the bit of a bond is set.
fn has(bits: &[u32], bond: usize) -> bool {
    bits.get(bond / 32).is_some_and(|bits| bits >> (bond % 32) & 1 == 1)
}

fn mark(bits: &mut Vec<u32>, bond: usize) {
    if bits.len() <= bond / 32 {
        bits.resize(bond / 32 + 1, 0);
    }
    bits[bond / 32] |= 1 << (bond % 32);
}

/// How far each piece reaches out from what holds it, in metres along the bonds. Straight up costs nothing, because there it stands
/// on what is below it, and up to 45 degrees to the side doesn't either. What hangs down costs as much as what reaches out. `bond`
/// says how many times as much a bond costs, `None` if it isn't there any more.
fn reach(fragments: &Fragments3D, held: &[bool], scale: Vec3, at: Pose, bond: impl Fn(usize) -> Option<f32>) -> Vec<f32> {
    let turn = quat(at.rotation);
    let places: Vec<Vec3> = fragments.pieces.iter().map(|piece| turn * (piece.middle * scale)).collect();
    let mut far: Vec<f32> = held.iter().map(|held| if *held { 0.0 } else { f32::INFINITY }).collect();
    loop {
        let mut any = false;
        for (number, one) in fragments.bonds.iter().enumerate() {
            let Some(costs) = bond(number) else { continue };
            let [a, b] = one.pieces.map(usize::from);
            for (from, to) in [(a, b), (b, a)] {
                let way = places[to] - places[from];
                let aside = way.with_y(0.0).length();
                let out = if way.y > 0.0 { (aside - way.y).max(0.0) } else { aside - way.y };
                let is = far[from] + out * costs;
                if is < far[to] {
                    far[to] = is;
                    any = true;
                }
            }
        }
        if !any {
            return far;
        }
    }
}

impl Broken {
    /// Where a group is.
    fn pose(&self, bodies: &rapier3d::dynamics::RigidBodySet, group: &Group) -> Pose {
        match (group.vanishes, group.body.and_then(|body| bodies.get(body))) {
            (Some((pose, _)), _) => pose,
            (None, Some(body)) => *body.position(),
            (None, None) => self.at,
        }
    }
}

/// By how much a push of one newton second at a place changes the speed there. Nothing for what isn't pushed away.
fn gives(body: Option<&RigidBody>, at: Vec3, way: Vec3) -> f32 {
    let Some(body) = body.filter(|body| body.is_dynamic()) else { return 0.0 };
    if body.locked_axes() == LockedAxes::all() {
        // It is only held until something hits it.
        return 1.0 / body.mass().max(LIGHTEST);
    }
    let mass = body.mass_properties();
    let turn = (at - vec3(mass.world_com)).cross(way);
    vec3(mass.effective_inv_mass).dot(way * way) + turn.dot(vec3(mass.effective_world_inv_inertia * vector(turn)))
}

/// What is left of an explosion.
fn fall(distance: f32, radius: f32) -> f32 {
    let near = (1.0 - distance / radius).max(0.0);
    near * near
}

pub(crate) fn piece_of(collider: &Collider) -> Option<u16> {
    ((collider.user_data >> PIECE) as u32).checked_sub(1).map(|piece| piece as u16)
}

/// The speed of a body after a push that makes nothing faster than `most`. What is faster already stays so.
fn faster_by(body: &RigidBody, more: Vec3, most: f32) -> Vec3 {
    let was = vec3(body.linvel());
    (was + more.clamp_length_max(most)).clamp_length_max(was.length().max(most))
}

/// Half of the box around some pieces of a thing at a size.
fn half_of(fragments: &Fragments3D, pieces: &[u16], scale: Vec3) -> Vec3 {
    let points = pieces.iter().flat_map(|piece| &fragments.pieces[usize::from(*piece)].points).map(|point| *point * scale);
    let (low, high) = points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), point| (low.min(point), high.max(point)));
    ((high - low) * 0.5).max(Vec3::ZERO)
}

/// The piece in which each place is, or which is the nearest to it.
fn pieces_at(fragments: &Fragments3D, places: &[Vec3]) -> Vec<bool> {
    let mut chosen = vec![false; if places.is_empty() { 0 } else { fragments.pieces.len() }];
    // How far a place is outside of the side that it is furthest from.
    let outside = |piece: &Fragment3D, place: Vec3| {
        let sides = piece.triangles.iter().filter_map(|corners| {
            let [a, b, c] = corners.map(|corner| piece.points[corner as usize]);
            Some((b - a).cross(c - a).try_normalize()?.dot(place - a))
        });
        sides.fold(f32::NEG_INFINITY, f32::max)
    };
    for place in places.iter().filter(|place| place.is_finite()) {
        let far = fragments.pieces.iter().filter(|piece| !piece.triangles.is_empty()).map(|piece| outside(piece, *place));
        let nearest = far.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((piece, _)) = nearest {
            chosen[piece] = true;
        }
    }
    chosen
}

/// How far the corner of a loose piece that moved the most is from where it was, in metres. Both places are of its middle. A
/// splinter that rolls about its length hardly moves by that, however fast it is.
fn drift(from: &Pose, to: &Pose, half: Vec3) -> f32 {
    let way = vec3(to.translation) - vec3(from.translation);
    let corners = [Vec3::ONE, Vec3::new(-1.0, 1.0, 1.0), Vec3::new(1.0, -1.0, 1.0), Vec3::new(1.0, 1.0, -1.0)];
    let turned = corners.map(|corner| quat(to.rotation) * (corner * half) - quat(from.rotation) * (corner * half));
    turned.into_iter().flat_map(|corner| [way + corner, way - corner]).map(Vec3::length).fold(0.0, f32::max)
}

/// What a body touches, by its own collider and the other one.
fn touched<'a>(sim: &'a Sim, body: &'a RigidBody) -> impl Iterator<Item = ColliderHandle> + 'a {
    body.colliders().iter().flat_map(|own| {
        let pairs = sim.narrow.contact_pairs_with(*own).filter(|pair| pair.has_any_active_contact());
        pairs.map(move |pair| if pair.collider1 == *own { pair.collider2 } else { pair.collider1 })
    })
}

impl Group {
    /// Says what happens to it when that changes. A heap only sleeps as a whole, and in a large one there is always a piece
    /// that trembles and keeps the others awake. So a piece that stays in its place is held there, until something hits it or
    /// what it lies on goes away.
    fn watch(&mut self, body: &RigidBody, sim: &Sim, dt: f32) -> Option<Rest> {
        self.age += dt;
        if body.is_sleeping() {
            // What wakes it pushes it in the same step, so nothing that sleeps is held.
            self.stays = 0.0;
            return self.against.take().map(|_| Rest::Free);
        }
        let place = Pose::from_parts(body.center_of_mass(), *body.rotation());
        let [near, from, grows, most] = NEAR;
        let near = (near + (self.age - from).max(0.0) * grows).min(most);
        let is_gone = |(other, was): &(ColliderHandle, Vec3)| {
            let Some(there) = sim.colliders.get(*other) else { return true };
            vec3(there.compute_aabb().center()).distance(*was) > NEAR[0] && !touched(sim, body).any(|one| one == *other)
        };
        // What floats goes up and down with the water.
        let moves = self.afloat.is_some()
            || drift(&self.rests, &place, self.half) > near
            || self.against.as_ref().is_some_and(|against| body.is_moving() || against.iter().any(is_gone));
        if moves {
            let was = std::mem::take(&mut self.stays);
            self.rests = place;
            return (self.against.take().is_some() || was >= CALMS).then_some(Rest::Free);
        }
        let was = self.stays;
        self.stays += dt;
        if self.against.is_none() && self.stays >= LIES {
            let middle = |other| Some((other, vec3(sim.colliders.get(other)?.compute_aabb().center())));
            let against: Vec<_> = touched(sim, body).filter_map(middle).collect();
            if !against.is_empty() {
                self.against = Some(against);
                return Some(Rest::Held);
            }
        }
        (was < CALMS && self.stays >= CALMS).then_some(Rest::HeldBack)
    }
}

fn set_rest(body: &mut RigidBody, rest: Rest) {
    let [way, turn] = if rest == Rest::Free { [0.0, TURNS] } else { HOLDS_BACK };
    body.set_linear_damping(way);
    body.set_angular_damping(turn);
    if rest == Rest::Held {
        body.set_linvel(vector(Vec3::ZERO), false);
        body.set_angvel(vector(Vec3::ZERO), false);
        body.set_locked_axes(LockedAxes::all(), false);
    } else if body.locked_axes() == LockedAxes::all() {
        let sleeps = body.is_sleeping();
        body.set_locked_axes(LockedAxes::empty(), !sleeps);
    }
}

impl State {
    pub fn is_broken(&self, id: EntityId) -> bool {
        self.breakables.get(&id).is_some_and(|thing| thing.broken.is_some())
    }

    /// Finds the pieces of things that have none yet.
    pub fn learn_pieces(&mut self, shapes: &ShapeRegistry) {
        let State { breakables, problems, sim, .. } = self;
        for (id, thing) in breakables.iter_mut().filter(|(_, thing)| thing.known.is_none()) {
            let Some(shared) = shapes.shared(thing.setup.pieces) else { continue };
            thing.known = Some(shared.clone());
            let sound = shared.fragments().filter(|fragments| fragments.is_sound());
            let least = sound.map(|fragments| fragments.bonds.iter().map(|bond| bond.area).fold(f32::INFINITY, f32::min));
            thing.anchored = sound.map_or(Vec::new(), |fragments| pieces_at(fragments, &thing.setup.anchored));
            thing.weakest = least.map_or(f32::INFINITY, |least| least * thing.setup.toughness * 0.5);
            if worker_hulls() && let Some(broken) = &mut thing.broken {
                broken.temporary_shapes = broken.colliders.iter().flatten().any(|handle| {
                    sim.colliders.get(*handle).is_some_and(|collider| collider.shape().as_compound().is_some())
                });
            }
            if debris_budget() && let Some(broken) = &thing.broken {
                thing.pending.extend(broken.groups.iter().enumerate().filter_map(|(number, group)| {
                    (group.vanishes.is_none() && !group.pieces.is_empty()).then_some(number)
                }));
            }
            if sound.is_none() {
                let message = "The object can't break: its cooked pieces are damaged. Cook it again.".into();
                problems.push(crate::Problem3D { entity: *id, message });
                thing.known = Some(SharedData::new(crate::ShapeData::Pieces(Vec::new())));
            }
        }
    }

    pub fn set_breakable(&mut self, id: EntityId, setup: &Breakable3DSetup) {
        let sound = |number: f32| if number.is_finite() { number.max(0.0) } else { 0.0 };
        let setup = Breakable3DSetup {
            pieces: setup.pieces,
            toughness: sound(setup.toughness),
            density: sound(setup.density).max(1.0),
            friction: sound(setup.friction),
            restitution: sound(setup.restitution),
            span: sound(setup.span),
            stays: sound(setup.stays),
            anchored: setup.anchored.clone(),
        };
        match self.breakables.get_mut(&id) {
            Some(thing) if thing.setup == setup => {}
            Some(thing) if thing.setup.pieces == setup.pieces => {
                thing.setup = setup;
                // How much it bears is worked out again.
                thing.known = None;
            }
            _ => {
                self.mend(id);
                self.breakables.insert(id, Breakable { setup, ..Default::default() });
            }
        }
    }

    pub fn remove_breakable(&mut self, id: EntityId) {
        self.mend(id);
        self.breakables.remove(&id);
    }

    /// Takes away all pieces, and the thing is whole again.
    pub fn mend(&mut self, id: EntityId) {
        let Some(thing) = self.breakables.get_mut(&id) else { return };
        thing.torn.clear();
        thing.pending.clear();
        thing.cracked.clear();
        thing.gives = 0.0;
        let Some(broken) = thing.broken.take() else { return };
        self.together(|state| {
            for collider in broken.colliders.into_iter().flatten() {
                state.remove_collider(id, Some(collider), false);
            }
        });
        // The first group has the body of the thing.
        for body in broken.groups.iter().skip(1).filter_map(|group| group.body) {
            self.remove_loose(body);
        }
        if let Some(record) = self.records.get_mut(&id) {
            // Its mass was that of the pieces.
            record.bare = -1.0;
            self.unfinished.insert(id);
        }
    }

    fn remove_loose(&mut self, body: RigidBodyHandle) {
        let sim = &mut self.sim;
        let (joints, multibodies) = (&mut sim.joints, &mut sim.multibodies);
        sim.bodies.remove(body, &mut sim.islands, &mut sim.colliders, joints, multibodies, &mut sim.soft, true);
    }

    /// Before a step: breaks what somebody has asked to break and what is about to be hit.
    pub fn break_things(&mut self, dt: f32, gravity: Vec3) {
        self.break_things_with_limit(dt, gravity, debris_budget().then_some(NEW_DEBRIS_PER_TICK));
    }

    pub(crate) fn break_things_with_limit(&mut self, dt: f32, gravity: Vec3, limit: Option<usize>) {
        self.debris_left = limit;
        self.breaks.clear();
        self.dust.clear();
        self.explosions.clear();
        if self.breakables.is_empty() && self.strikes.is_empty() {
            return;
        }
        if worker_hulls() {
            self.use_ready_hulls();
        }
        self.follow_things();
        if self.debris_left.is_some() {
            self.release_pending();
        }
        self.free_the_hit(dt);
        for strike in std::mem::take(&mut self.strikes) {
            match (strike.entity, strike.at, strike.impulse) {
                (Some(entity), at, impulse) => {
                    let Some(at) = at.or_else(|| self.middle(entity)) else { continue };
                    match impulse {
                        Some(impulse) => {
                            let (by, way) = (Striker::Nobody, Vec3::ZERO);
                            self.strike(Blow { entity, piece: None, at, impulse, by, way, fastest: FASTEST, who: None });
                        }
                        None => self.crumble(entity, at),
                    }
                }
                (None, Some(at), Some(impulse)) => {
                    let blast = Explosion3D { at, radius: strike.radius, impulse };
                    self.explosions.push(blast);
                    self.explode(blast);
                }
                _ => {}
            }
        }
        for blow in self.blows(dt, gravity) {
            self.strike(blow);
        }
        let mut late = Vec::new();
        for (id, thing) in self.breakables.iter_mut().filter(|(_, thing)| thing.gives > 0.0) {
            thing.gives -= dt;
            if thing.gives <= 0.0 {
                late.push(*id);
            }
        }
        for id in late {
            self.give_way(id);
        }
        if self.debris_left.is_some() {
            self.cap_debris_before_solver();
        }
    }

    fn release_pending(&mut self) {
        let pending: Vec<_> = self.breakables.iter().flat_map(|(id, thing)| thing.pending.iter().map(|group| (*id, *group))).collect();
        for (id, group) in pending {
            if self.debris_left == Some(0) {
                break;
            }
            let Some(kind) = self.records.get(&id).map(|record| record.kind) else { continue };
            let Some(mut thing) = self.breakables.get_mut(&id).map(std::mem::take) else { continue };
            thing.pending.remove(&group);
            if let Some(known) = thing.known.clone()
                && let Some(fragments) = known.fragments()
                && let Some(broken) = &thing.broken
                && let Some(part) = broken.groups.get(group).filter(|part| part.vanishes.is_none())
            {
                let point = vec3(broken.pose(&self.sim.bodies, part).translation);
                let size = part.half.length();
                if let Some((_, chunks)) = self.together(|state| state.let_loose(id, &mut thing, kind, fragments, &known, group, &[]))
                    && chunks > 0
                {
                    self.breaks.push(Break3D { entity: id, point, impulse: 0.0, chunks, size, by: None });
                }
            }
            self.breakables.insert(id, thing);
        }
    }

    fn use_ready_hulls(&mut self) {
        let mut ready = Vec::new();
        for (id, thing) in &mut self.breakables {
            let (Some(broken), Some(known)) = (&mut thing.broken, &thing.known) else { continue };
            if !broken.temporary_shapes { continue; }
            let Some(shapes) = known.known_pieces(broken.scale) else { continue };
            let boxes = broken.colliders.iter().zip(shapes.iter()).filter_map(|(handle, hull)| {
                let handle = (*handle)?;
                let collider = self.sim.colliders.get(handle)?;
                collider.shape().as_compound()?;
                Some((handle, hull.as_ref()?.clone()))
            });
            let carried = self.records.get(id).is_some_and(|record| record.carried);
            ready.extend(boxes.map(|(handle, hull)| (handle, hull, carried)));
            broken.temporary_shapes = false;
        }
        for (handle, hull, carried) in ready {
            self.note_ground(handle, carried);
            self.sim.colliders[handle].set_shape(hull);
            self.sim.refresh(handle);
            self.note_ground(handle, carried);
        }
    }

    /// The middle of a thing, or of what still stands of it.
    fn middle(&self, id: EntityId) -> Option<Vec3> {
        let (thing, record) = (self.breakables.get(&id)?, self.records.get(&id)?);
        let fragments = thing.fragments()?;
        let (scale, pose) = match &thing.broken {
            Some(broken) => (broken.scale, broken.pose(&self.sim.bodies, &broken.groups[0])),
            None => (record.place.scale, record.place.pose()),
        };
        let every = every_piece(fragments);
        let left = thing.broken.as_ref().map_or(&every, |broken| &broken.groups[0].pieces);
        let sum = left.iter().map(|piece| &fragments.pieces[usize::from(*piece)]).fold((Vec3::ZERO, 0.0), |(at, all), piece| {
            (at + piece.middle * piece.volume, all + piece.volume)
        });
        Some(vec3(pose * vector(sum.0 / sum.1.max(f32::MIN_POSITIVE) * scale)))
    }

    /// Tears everything that still holds together, also from what it stands on, and pushes the pieces apart a little.
    fn crumble(&mut self, id: EntityId, at: Vec3) {
        if !at.is_finite() {
            return;
        }
        let Some((spent, loose)) = self.tear(id, None, at, 0.0, None, |_, _| (f32::INFINITY, 1.0)) else { return };
        if let Some(one) = self.breaks.last_mut() {
            one.impulse = spent;
        }
        let from = |body: &RigidBodyHandle| Some((*body, vec3(self.sim.bodies.get(*body)?.center_of_mass()) - at));
        let pieces: Vec<_> = loose.iter().filter_map(from).collect();
        let far = pieces.iter().map(|(_, from)| from.length()).fold(1.0e-3, f32::max);
        for (number, (body, from)) in pieces.into_iter().enumerate() {
            let Some(body) = self.sim.bodies.get_mut(body) else { continue };
            // Nothing goes up, it falls apart and doesn't burst.
            let way = (from / far).with_y(0.0) + SIDES[number % SIDES.len()];
            body.set_linvel(vector(faster_by(body, way * CRUMBLES * far.sqrt(), FASTEST)), true);
        }
    }

    /// Newton seconds that an explosion gives to the sides that something, or the group of a piece, turns to it. It is taken for the
    /// box around it, in a grid, because a long wall gets most of it in one place.
    fn gets(&self, id: EntityId, piece: Option<u16>, blast: &Explosion3D) -> f32 {
        const GRID: i32 = 8;
        let (Some(thing), Some(record)) = (self.breakables.get(&id), self.records.get(&id)) else { return 0.0 };
        let Some(fragments) = thing.fragments() else { return 0.0 };
        let every = every_piece(fragments);
        let (scale, pose, pieces) = match &thing.broken {
            Some(broken) => {
                let group = piece.and_then(|piece| broken.group.get(usize::from(piece))).map_or(0, |group| usize::from(*group));
                let Some(group) = broken.groups.get(group) else { return 0.0 };
                (broken.scale, broken.pose(&self.sim.bodies, group), &group.pieces)
            }
            None => (record.place.scale, record.place.pose(), &every),
        };
        // One alone holds on to nothing, so it won't break.
        if thing.broken.is_some() && pieces.len() < 2 && piece.is_some() {
            return 0.0;
        }
        let points = pieces.iter().flat_map(|piece| &fragments.pieces[usize::from(*piece)].points).map(|point| *point * scale);
        let (low, high) = points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), point| (low.min(point), high.max(point)));
        if !(low.is_finite() && high.is_finite()) {
            return 0.0;
        }
        let here = vec3(pose.inverse_transform_point(vector(blast.at)));
        let inside = here.cmpge(low).all() && here.cmple(high).all();
        let mut all = 0.0;
        for axis in 0..3 {
            let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
            let size = high - low;
            let cell = size[u] * size[v] / (GRID * GRID) as f32;
            for (side, turned) in [(low[axis], here[axis] < low[axis]), (high[axis], here[axis] > high[axis])] {
                if !(turned || inside) {
                    continue;
                }
                for number in 0..GRID * GRID {
                    let mut place = Vec3::ZERO;
                    place[axis] = side;
                    place[u] = low[u] + size[u] * ((number % GRID) as f32 + 0.5) / GRID as f32;
                    place[v] = low[v] + size[v] * ((number / GRID) as f32 + 0.5) / GRID as f32;
                    let way = place - here;
                    let far = way.length();
                    all += blast.impulse * fall(far, blast.radius) * cell * way[axis].abs() / far.max(1e-3);
                }
            }
        }
        all
    }

    /// What stands still goes along when somebody moves the thing.
    fn follow_things(&mut self) {
        let mut moved = Vec::new();
        for (id, thing) in &mut self.breakables {
            let (Some(broken), Some(record)) = (&mut thing.broken, self.records.get(id)) else { continue };
            let at = record.place.pose();
            if record.kind != Kind::Static || broken.at == at {
                continue;
            }
            broken.at = at;
            let handles = broken.groups[0].pieces.iter().filter_map(|piece| broken.colliders[usize::from(*piece)]);
            moved.extend(handles.map(|handle| (handle, at, record.carried)));
        }
        if moved.is_empty() {
            return;
        }
        self.together(|state| {
            for (handle, at, carried) in moved {
                state.note_ground(handle, carried);
                if let Some(collider) = state.sim.colliders.get_mut(handle) {
                    collider.set_position(at);
                }
                state.note_ground(handle, carried);
                state.sim.refresh(handle);
            }
        });
    }

    /// The number of the group of a thing that a collider belongs to, if that is held.
    fn held_piece(&self, handle: ColliderHandle) -> Option<(EntityId, usize)> {
        let id = self.owner(handle)?;
        let broken = self.breakables.get(&id)?.broken.as_ref()?;
        let group = usize::from(*broken.group.get(usize::from(piece_of(self.sim.colliders.get(handle)?)?))?);
        broken.groups.get(group)?.against.as_ref()?;
        Some((id, group))
    }

    /// Lets a piece that is held move again.
    pub fn free_piece(&mut self, handle: ColliderHandle) {
        let Some((id, group)) = self.held_piece(handle) else { return };
        let broken = self.breakables.get_mut(&id).and_then(|thing| thing.broken.as_mut());
        let Some(group) = broken.and_then(|broken| broken.groups.get_mut(group)) else { return };
        (group.against, group.stays) = (None, 0.0);
        if let Some(body) = group.body.and_then(|body| self.sim.bodies.get_mut(body)) {
            set_rest(body, Rest::Free);
        }
    }

    /// Before a step: lets the held pieces move again that something is about to hit.
    fn free_the_hit(&mut self, dt: f32) {
        let held = |thing: &Breakable| thing.broken.as_ref().is_some_and(|broken| broken.groups.iter().any(|group| group.against.is_some()));
        if !self.breakables.values().any(held) {
            return;
        }
        let sim = &self.sim;
        let queries = sim.queries(QueryFilter::default().exclude_sensors());
        let mut hit = Vec::new();
        for body in sim.islands.active_bodies().filter_map(|body| sim.bodies.get(body)).filter(|body| body.is_enabled()) {
            let velocity = match self.record_of(body).and_then(|record| record.character.as_ref()) {
                // A held piece may be what stops it.
                Some(walk) if walk.component.velocity.length() > walk.went.length() => walk.component.velocity,
                _ if body.is_kinematic() => self.leads(body, dt),
                _ => vec3(body.linvel()),
            };
            let fast = velocity.length();
            if !(fast >= SLOWEST) {
                continue;
            }
            let weighs = if body.is_dynamic() { body.mass() } else { HEAVY };
            for around in body.colliders().iter().filter_map(|own| sim.colliders.get(*own)).map(Collider::compute_aabb) {
                let way = vector(velocity * dt);
                let space = around.merged(&Aabb::new(around.mins + way, around.maxs + way)).loosened(NEARBY);
                for (other, collider) in queries.intersect_aabb_conservative(space) {
                    let Some(there) = collider.parent().and_then(|there| sim.bodies.get(there)) else { continue };
                    if there.locked_axes() == LockedAxes::all() && weighs * fast > there.mass() * STIRS {
                        hit.push(other);
                    }
                }
            }
        }
        for handle in hit {
            self.free_piece(handle);
        }
    }

    /// The held pieces that lean only against each other, so that nothing holds them any more.
    fn hanging(&self) -> Vec<ColliderHandle> {
        let sim = &self.sim;
        let mut held = std::collections::BTreeMap::new();
        for group in self.breakables.values().filter_map(|thing| thing.broken.as_ref()).flat_map(|broken| &broken.groups) {
            if let Some((handle, body)) = group.body.and_then(|body| Some((body, sim.bodies.get(body)?))).filter(|_| group.against.is_some()) {
                held.insert(handle.into_raw_parts(), body);
            }
        }
        let parent = |collider| sim.colliders.get(collider).and_then(Collider::parent).map(|body| body.into_raw_parts());
        let on_others = |body| touched(sim, body).any(|other| parent(other).is_none_or(|other| !held.contains_key(&other)));
        let mut standing: Vec<_> = held.iter().filter(|(_, body)| on_others(body)).map(|(handle, body)| (*handle, *body)).collect();
        let mut left = held.clone();
        left.retain(|handle, _| !standing.iter().any(|(one, _)| one == handle));
        while let Some((_, body)) = standing.pop() {
            for other in touched(sim, body).filter_map(parent) {
                standing.extend(left.remove(&other).map(|body| (other, body)));
            }
        }
        left.values().filter_map(|body| body.colliders().first().copied()).collect()
    }

    /// Looks where each body that moves will be after this step, and what it hits on the way there.
    fn blows(&self, dt: f32, gravity: Vec3) -> Vec<Blow> {
        let least = self.breakables.values().map(|thing| thing.weakest).fold(f32::INFINITY, f32::min);
        let mut blows = Vec::new();
        if !least.is_finite() {
            return blows;
        }
        self.blows_of_figures(dt, &mut blows);
        let sim = &self.sim;
        let queries = sim.queries(QueryFilter::default().exclude_sensors());
        let breaks = |handle| self.breaks_at(handle);
        // How fast it is going to be, at its middle.
        let speed = |body: &RigidBody| {
            if body.is_kinematic() {
                self.leads(body, dt)
            } else if body.is_dynamic() && !body.is_sleeping() {
                vec3(body.linvel()) + gravity * body.gravity_scale() * dt
            } else {
                Vec3::ZERO
            }
        };
        let at_place = |body: Option<&RigidBody>, at: Vec3| {
            body.map_or(Vec3::ZERO, |body| speed(body) + vec3(body.angvel()).cross(at - vec3(body.center_of_mass())))
        };
        let mut pairs = Vec::new();
        for handle in sim.islands.active_bodies() {
            let Some(body) = sim.bodies.get(handle).filter(|body| body.is_enabled()) else { continue };
            if body.is_kinematic() && self.record_of(body).is_some_and(|record| record.kind == Kind::Character) {
                continue;
            }
            let velocity = speed(body);
            let fast = velocity.length();
            // The other one comes towards it no faster than it goes itself, or that one looks for this one.
            if !(fast >= SLOWEST * 0.5) || body.is_dynamic() && body.mass() * fast * 2.0 < least {
                continue;
            }
            let mut first: Option<(f32, ColliderHandle, Blow, Option<Blow>)> = None;
            for own in body.colliders() {
                let Some(collider) = sim.colliders.get(*own).filter(|c| !c.is_sensor() && c.is_enabled()) else { continue };
                let itself = breaks(*own);
                let around = collider.compute_aabb();
                let moved = Aabb::new(around.mins + vector(velocity * dt), around.maxs + vector(velocity * dt));
                let space = around.merged(&moved).loosened(fast * dt + TOUCH);
                let position = *collider.position();
                for (other, hit) in queries.intersect_aabb_conservative(space) {
                    let theirs = breaks(other);
                    let same = hit.parent() == Some(handle);
                    if same || itself.is_none() && theirs.is_none() || !collider.collision_groups().test(hit.collision_groups()) {
                        continue;
                    }
                    let target = hit.parent().and_then(|parent| sim.bodies.get(parent));
                    let their = target.map_or(Vec3::ZERO, speed);
                    let options = ShapeCastOptions {
                        max_time_of_impact: dt,
                        target_distance: TOUCH,
                        stop_at_penetration: false,
                        compute_impact_geometry_on_penetration: true,
                    };
                    let cast = rapier(|| {
                        let (from, to) = (vector(velocity), vector(their));
                        cast_shapes((&position, from, collider.shape()), (hit.position(), to, hit.shape()), options)
                    });
                    let Ok(Some(cast)) = cast else { continue };
                    let way = vec3(position.rotation * cast.normal1);
                    let at = vec3(position * cast.witness1);
                    let nearer = first.as_ref().is_none_or(|(time, known, ..)| {
                        (cast.time_of_impact, other.into_raw_parts()) < (*time, known.into_raw_parts())
                    });
                    let approach = (at_place(Some(body), at) - at_place(target, at)).dot(way);
                    if !nearer || !(approach >= SLOWEST) || !way.is_normalized() {
                        continue;
                    }
                    let give = gives(Some(body), at, way) + gives(target, at, way);
                    let impulse = approach * if give > 0.0 { (1.0 / give).min(1.0e6) } else { HEAVY };
                    let at = at + velocity * cast.time_of_impact;
                    let on = |whose: Option<(EntityId, f32)>, collider: &Collider, by, striker, way| {
                        let (entity, _) = whose.filter(|(_, weakest)| impulse > *weakest)?;
                        let who = self.owner(striker);
                        Some(Blow { entity, piece: piece_of(collider), at, impulse, by, way, fastest: approach * AHEAD, who })
                    };
                    let by = if body.is_dynamic() { Striker::Body(handle) } else { Striker::Nobody };
                    let mut hits = [on(theirs, hit, by, *own, way), on(itself, collider, Striker::Nobody, other, -way)].into_iter().flatten();
                    let Some(one) = hits.next() else { continue };
                    first = Some((cast.time_of_impact, other, one, hits.next()));
                }
            }
            let Some((_, other, one, more)) = first else { continue };
            // Two that fly at each other find each other, and it is still one blow.
            let whose = sim.colliders.get(other).and_then(Collider::parent);
            if let Some(whose) = whose {
                let (a, b) = (handle.into_raw_parts(), whose.into_raw_parts());
                let pair = (a.min(b), a.max(b));
                if pairs.contains(&pair) {
                    continue;
                }
                pairs.push(pair);
            }
            blows.push(one);
            blows.extend(more);
        }
        blows
    }

    /// The thing that a collider belongs to and the least that it takes to break it.
    fn breaks_at(&self, handle: ColliderHandle) -> Option<(EntityId, f32)> {
        let owner = self.owner(handle)?;
        let thing = self.breakables.get(&owner)?;
        thing.fragments().map(|_| (owner, thing.weakest))
    }

    fn record_of(&self, body: &RigidBody) -> Option<&Record> {
        let slot = (body.user_data as usize).checked_sub(1)?;
        self.records.get(&self.reading.in_slot(slot)?)
    }

    /// How fast something goes that a script or its own sweep moves. rapier learns only within the step where it is to be.
    fn leads(&self, body: &RigidBody, dt: f32) -> Vec3 {
        let Some(record) = self.record_of(body) else { return Vec3::ZERO };
        match &record.character {
            Some(walk) => walk.went,
            None => (record.place.position - vec3(body.translation())) / dt,
        }
    }

    /// Whom a figure runs into, falls on or jumps against. It moves by its own sweep, and rapier knows of no speed and no weight.
    fn blows_of_figures(&self, dt: f32, blows: &mut Vec<Blow>) {
        let sim = &self.sim;
        for (id, record) in self.guided().filter(|(id, record)| record.kind == Kind::Character && !self.lies(*id)) {
            let (Some(walk), Some(own)) = (&record.character, crate::sync::walks_in(record)) else { continue };
            let Some(collider) = sim.colliders.get(own).filter(|collider| collider.is_enabled()) else { continue };
            let led = self.led.iter().rev().find(|(who, _)| *who == id).map(|(_, velocity)| *velocity);
            // Whoever leans on a wall wants to go on, but has no run-up. So the lesser of the two counts.
            let (wanted, went) = (led.unwrap_or(walk.component.velocity), walk.went);
            if !(wanted.length() >= SLOWEST && went.length() >= SLOWEST) {
                continue;
            }
            // It stops so far before a wall, and has never touched one.
            let gap = walk.component.skin_width.max(0.0) + TOUCH;
            let around = collider.compute_aabb();
            let moved = Aabb::new(around.mins + vector(wanted * dt), around.maxs + vector(wanted * dt));
            let space = around.merged(&moved).loosened(gap);
            let queries = sim.queries(QueryFilter::default().exclude_sensors());
            let position = *collider.position();
            let mut first: Option<(f32, ColliderHandle, Blow)> = None;
            for (other, hit) in queries.intersect_aabb_conservative(space) {
                let Some((entity, weakest)) = self.breaks_at(other) else { continue };
                // What it carries is a part of it.
                let is_own = self.records.get(&entity).is_some_and(|record| record.ancestors.contains(&id));
                if entity == id || is_own || !collider.collision_groups().test(hit.collision_groups()) {
                    continue;
                }
                let target = hit.parent().and_then(|parent| sim.bodies.get(parent));
                let options = ShapeCastOptions {
                    max_time_of_impact: dt,
                    target_distance: gap,
                    stop_at_penetration: false,
                    compute_impact_geometry_on_penetration: true,
                };
                let still = vector(Vec3::ZERO);
                let cast = rapier(|| cast_shapes((&position, vector(wanted), collider.shape()), (hit.position(), still, hit.shape()), options));
                let Ok(Some(cast)) = cast else { continue };
                let way = vec3(position.rotation * cast.normal1);
                let at = vec3(position * cast.witness1);
                let goes = |body: &RigidBody| if body.is_dynamic() { vec3(body.velocity_at_point(vector(at))) } else { self.leads(body, dt) };
                let their = target.map_or(Vec3::ZERO, goes);
                let approach = wanted.dot(way).min(went.dot(way)) - their.dot(way);
                let nearer = first.as_ref().is_none_or(|(time, known, _)| {
                    (cast.time_of_impact, other.into_raw_parts()) < (*time, known.into_raw_parts())
                });
                if !nearer || !(approach >= SLOWEST) || !way.is_normalized() {
                    continue;
                }
                // Legs take a jump, and what is left of a deep fall lands hard. Nothing of that helps whoever runs into something.
                let falls = (-way.y).clamp(0.0, 1.0);
                let hard = (approach - LEGS * falls).max(0.0) + FEET * approach.min(LEGS * falls);
                let impulse = SOFT * hard / (1.0 / MASS + gives(target, at, way));
                if impulse <= weakest {
                    continue;
                }
                let (at, by) = (at + wanted * cast.time_of_impact, Striker::Figure(id));
                let blow = Blow { entity, piece: piece_of(hit), at, impulse, by, way, fastest: approach * AHEAD, who: Some(id) };
                first = Some((cast.time_of_impact, other, blow));
            }
            blows.extend(first.map(|(.., blow)| blow));
        }
    }

    /// A blow tears the bonds around the place where it lands.
    fn strike(&mut self, blow: Blow) {
        let Blow { entity, piece, at, impulse, by, way, fastest, who } = blow;
        if !(impulse > 0.0 && impulse.is_finite() && at.is_finite()) {
            return;
        }
        let load = |distance: f32| impulse / (1.0 + (distance / REACH).powi(4));
        // How much a bond bears grows with its area.
        let Some((spent, loose)) = self.tear(entity, piece, at, impulse, who, |distance, area| (load(distance), area)) else { return };
        let taken = spent.min(impulse * SPENT);
        let given = match by {
            Striker::Body(body) => {
                if let Some(body) = self.sim.bodies.get_mut(body) {
                    body.apply_impulse(vector(way * -taken), true);
                }
                // With the rest it pushes them itself.
                taken
            }
            Striker::Figure(id) => {
                self.slow_down(id, way, taken / MASS);
                impulse * (1.0 - SPENT)
            }
            // Nobody is there who would push the pieces.
            Striker::Nobody => impulse * (1.0 - SPENT),
        };
        let mut shares = Vec::new();
        for body in loose.iter().copied() {
            let Some(there) = self.sim.bodies.get(body) else { continue };
            let from = vec3(there.center_of_mass()) - at;
            // Away from the blow, and on the whole to where it goes.
            let away = (from + way * REACH).normalize_or(Vec3::Y);
            shares.push((body, away, 1.0 / (1.0 + from.length_squared() / (REACH * REACH))));
        }
        let whole: f32 = shares.iter().map(|(.., share)| share).sum();
        for (body, way, share) in shares {
            if let Some(body) = self.sim.bodies.get_mut(body) {
                let faster = way * (given * share / whole / body.mass().max(LIGHTEST));
                body.set_linvel(vector(faster_by(body, faster, fastest)), true);
            }
        }
        if let Striker::Figure(id) = by {
            self.clear_the_way(id, &loose, way, fastest / AHEAD);
        }
    }

    /// Chunks right before a figure fly ahead of it. rapier knows of no weight of a figure, so they would stop it like a wall.
    fn clear_the_way(&mut self, id: EntityId, loose: &[RigidBodyHandle], way: Vec3, speed: f32) {
        let own = self.records.get(&id).and_then(crate::sync::walks_in).and_then(|own| self.sim.colliders.get(own));
        let Some(around) = own.map(Collider::compute_aabb) else { return };
        let ahead = vector(way * CLEAR);
        let space = around.merged(&Aabb::new(around.mins + ahead, around.maxs + ahead));
        let mut before = Vec::new();
        let mut momentum = 0.0;
        for handle in loose {
            let Some(body) = self.sim.bodies.get(*handle) else { continue };
            let colliders = body.colliders().iter().filter_map(|collider| self.sim.colliders.get(*collider));
            let slower = speed * FLIES - vec3(body.linvel()).dot(way);
            if slower > 0.0 && colliders.into_iter().any(|collider| collider.compute_aabb().intersects(&space)) {
                momentum += slower * body.mass();
                before.push((*handle, slower));
            }
        }
        if momentum <= 0.0 {
            return;
        }
        let part = (MASS * speed * GIVEN / momentum).min(1.0);
        for (handle, slower) in before {
            if let Some(body) = self.sim.bodies.get_mut(handle) {
                let faster = vec3(body.linvel()) + way * slower * part;
                body.set_linvel(vector(faster), true);
            }
        }
        self.slow_down(id, way, (momentum * part / MASS).min(speed * STUMBLES));
    }

    /// Takes metres a second from a figure that has run into something and goes on through it.
    fn slow_down(&mut self, id: EntityId, way: Vec3, by: f32) {
        // It never goes back for that.
        let slower = |velocity: Vec3| velocity - way * by.min(velocity.dot(way).max(0.0));
        for (_, velocity) in self.led.iter_mut().filter(|(who, _)| *who == id) {
            *velocity = slower(*velocity);
        }
        if let Some(walk) = self.records.get_mut(&id).and_then(|record| record.character.as_mut()) {
            walk.component.velocity = slower(walk.component.velocity);
        }
    }

    /// Everything around it breaks and flies away. What it does to a body goes by how much of that faces it.
    fn explode(&mut self, blast: Explosion3D) {
        let Explosion3D { at, radius, impulse } = blast;
        if !(radius > 0.0 && radius.is_finite() && impulse > 0.0 && impulse.is_finite() && at.is_finite()) {
            return;
        }
        let corner = vector(Vec3::splat(radius));
        let space = Aabb::new(vector(at) - corner, vector(at) + corner);
        let near = |state: &Self| {
            let queries = state.sim.queries(QueryFilter::default().exclude_sensors());
            let mut handles: Vec<_> = queries.intersect_aabb_conservative(space).map(|(handle, _)| handle).collect();
            handles.sort_unstable_by_key(|handle| handle.into_raw_parts());
            handles
        };
        let mut hit: Vec<_> = near(self)
            .into_iter()
            .filter_map(|handle| {
                let piece = piece_of(self.sim.colliders.get(handle)?);
                let entity = self.owner(handle).filter(|owner| self.breakables.contains_key(owner))?;
                let broken = self.breakables[&entity].broken.as_ref();
                // One piece of each group stands for all of it.
                let group = piece.zip(broken).map(|(piece, broken)| broken.group[usize::from(piece)]);
                Some((entity, group, piece))
            })
            .collect();
        hit.sort_unstable();
        hit.dedup_by_key(|(entity, group, _)| (*entity, *group));
        for (entity, _, piece) in hit {
            let gets = self.gets(entity, piece, &blast);
            self.tear(entity, piece, at, gets, None, |distance, _| (impulse * fall(distance, radius), 1.0));
        }
        let mut bodies: Vec<(RigidBodyHandle, f32, f32)> = Vec::new();
        for handle in near(self) {
            let Some(collider) = self.sim.colliders.get(handle) else { continue };
            let Some(body) = collider.parent().filter(|body| self.sim.bodies.get(*body).is_some_and(RigidBody::is_dynamic))
            else {
                continue;
            };
            let around = collider.compute_aabb();
            let half = vec3(around.half_extents());
            // A third of the sides of a box face any one place on average.
            let faces = (half.x * half.y + half.y * half.z + half.z * half.x) * 4.0 / 3.0;
            let far = (vec3(around.mins) - at).max(at - vec3(around.maxs)).max(Vec3::ZERO).length();
            match bodies.iter_mut().find(|(known, ..)| *known == body) {
                Some((_, area, nearest)) => (*area, *nearest) = (*area + faces, nearest.min(far)),
                None => bodies.push((body, faces, far)),
            }
        }
        for (body, area, far) in bodies {
            let Some(body) = self.sim.bodies.get_mut(body).filter(|_| far < radius) else { continue };
            let away = (vec3(body.center_of_mass()) - at).normalize_or(Vec3::Y);
            let faster = away * (impulse * fall(far, radius) * area / body.mass().max(LIGHTEST));
            body.set_linvel(vector(faster_by(body, faster, FASTEST)), true);
        }
    }

    /// Tears the bonds that `load` is too much for: it gets how far a bond is and how large, and gives the load and how much
    /// there is to bear it. `piece` is one of the group that is hit, if the thing isn't whole. What comes back is how much of
    /// the blow that took and the bodies that came loose. `None` when nothing came loose.
    fn tear(
        &mut self,
        id: EntityId,
        piece: Option<u16>,
        at: Vec3,
        impulse: f32,
        by: Option<EntityId>,
        load: impl Fn(f32, f32) -> (f32, f32),
    ) -> Option<(f32, Vec<RigidBodyHandle>)> {
        let record = self.records.get(&id).filter(|record| record.kind != Kind::Character)?;
        let (kind, place) = (record.kind, record.place);
        let mut thing = self.breakables.get_mut(&id).map(std::mem::take)?;
        let out = (|| {
            let known = thing.known.clone()?;
            let fragments = known.fragments()?;
            let group = match (&thing.broken, piece) {
                (Some(broken), Some(piece)) => usize::from(*broken.group.get(usize::from(piece)).filter(|g| **g != GONE)?),
                _ => 0,
            };
            let (scale, pose) = match &thing.broken {
                Some(broken) => (broken.scale, broken.pose(&self.sim.bodies, &broken.groups[group])),
                None => (place.scale, place.pose()),
            };
            let grown = fragments.growth(scale);
            let wider = grown.cbrt().powi(2);
            let here = vec3(pose.inverse_transform_point(vector(at)));
            let (mut spent, mut size) = (0.0, 0f32);
            let mut any = false;
            for (number, bond) in fragments.bonds.iter().enumerate() {
                let other = |broken: &Broken| bond.pieces.iter().any(|p| usize::from(broken.group[usize::from(*p)]) != group);
                if thing.is_torn(number) || thing.broken.as_ref().is_some_and(other) {
                    continue;
                }
                let area = bond.area * wider;
                let away = (bond.middle * scale).distance(here);
                let (load, bears) = load(away, area);
                let bears = thing.setup.toughness * bears;
                if load > bears * CRACKED {
                    mark(&mut thing.cracked, number);
                }
                if load > bears {
                    mark(&mut thing.torn, number);
                    spent += thing.setup.toughness * area;
                    size = size.max(away);
                    any = true;
                }
            }
            // What it stands on holds it like another piece would.
            let longer = grown.cbrt();
            let mut freed = Vec::new();
            for (number, piece) in fragments.pieces.iter().enumerate().filter(|_| group == 0 && kind == Kind::Static) {
                if thing.broken.as_ref().is_some_and(|broken| broken.group[number] != 0 || !broken.held[number] && !broken.hangs) {
                    continue;
                }
                let area = piece.volume * grown / (piece.length * longer).max(1e-6);
                let away = (piece.middle * scale).distance(here);
                let (load, bears) = load(away, area);
                if load > thing.setup.toughness * bears && !thing.anchored.get(number).copied().unwrap_or(false) {
                    freed.push(number as u16);
                }
            }
            any |= thing.broken.is_some() && !freed.is_empty();
            if !any {
                return None;
            }
            let let_loose = |state: &mut Self| state.let_loose(id, &mut thing, kind, fragments, &known, group, &freed);
            let (loose, count) = self.together(let_loose)?;
            if group == 0 && kind == Kind::Static && thing.setup.span > 0.0 && thing.gives <= 0.0 {
                thing.gives = GIVES;
            }
            if count > 0 {
                self.breaks.push(Break3D { entity: id, point: at, impulse, chunks: count, size, by });
            }
            Some((spent, loose))
        })();
        if let Some(back) = self.breakables.get_mut(&id) {
            *back = thing;
        }
        out
    }

    /// Lets go what a break has left without support, a moment after it. Whatever goes on without support then gives way later still.
    fn give_way(&mut self, id: EntityId) {
        let Some(kind) = self.records.get(&id).map(|record| record.kind).filter(|kind| *kind == Kind::Static) else { return };
        let Some(mut thing) = self.breakables.get_mut(&id).map(std::mem::take) else { return };
        let gives = (|| {
            let known = thing.known.clone()?;
            let fragments = known.fragments()?;
            let broken = thing.broken.as_ref().filter(|broken| !broken.hangs)?;
            let goes = thing.reaches_too_far(fragments, broken);
            let (at, scale) = (broken.at, broken.scale);
            for (number, bond) in fragments.bonds.iter().enumerate() {
                let [a, b] = bond.pieces.map(|piece| goes[usize::from(piece)]);
                if a != b || a && has(&thing.cracked, number) {
                    mark(&mut thing.torn, number);
                }
            }
            let (_, count) = self.together(|state| state.let_loose(id, &mut thing, kind, fragments, &known, 0, &[]))?;
            let gone = || fragments.pieces.iter().zip(&goes).filter(|(_, goes)| **goes).map(|(piece, _)| piece);
            let volume: f32 = gone().map(|piece| piece.volume).sum();
            let middle = gone().map(|piece| piece.middle * piece.volume).sum::<Vec3>() / volume.max(f32::MIN_POSITIVE);
            let size = gone().map(|piece| ((piece.middle - middle) * scale).length()).fold(0.0, f32::max);
            let point = vec3(at.transform_point(vector(middle * scale)));
            if count > 0 {
                self.breaks.push(Break3D { entity: id, point, impulse: 0.0, chunks: count, size, by: None });
            }
            Some(())
        })();
        thing.gives = if gives.is_some() { GIVES } else { 0.0 };
        if let Some(back) = self.breakables.get_mut(&id) {
            *back = thing;
        }
    }

    /// Makes bodies of the parts of a group that nothing holds any more. `None` if there are none. What it stands on doesn't hold
    /// the pieces in `freed` any longer.
    #[allow(clippy::too_many_arguments)]
    fn let_loose(
        &mut self,
        id: EntityId,
        thing: &mut Breakable,
        kind: Kind,
        fragments: &Fragments3D,
        known: &SharedData,
        group: usize,
        freed: &[u16],
    ) -> Option<(Vec<RigidBodyHandle>, u32)> {
        let record = self.records.get(&id)?;
        let (own, place, carried) = (record.body, record.place, record.carried);
        let whole = thing.broken.is_none();
        let every: Vec<u16>;
        let pieces = match &thing.broken {
            Some(broken) => &broken.groups[group].pieces,
            None => {
                every = (0..fragments.pieces.len() as u16).collect();
                &every
            }
        };
        let mut parts = thing.parts(fragments, pieces);
        if parts.len() < 2 && (group > 0 || kind != Kind::Static) {
            return None;
        }
        let volume = |part: &[u16]| part.iter().map(|piece| fragments.pieces[usize::from(*piece)].volume).sum::<f32>();
        // The first one of the largest.
        let largest = |parts: &[Vec<u16>]| {
            let sizes = parts.iter().map(|part| volume(part)).enumerate();
            sizes.fold((0, -1.0), |most, this| if this.1 > most.1 { this } else { most }).0
        };
        let mut fresh = None;
        let scale = thing.broken.as_ref().map_or(place.scale, |broken| broken.scale);
        let (shapes, temporary_shapes) = known.impact_pieces(scale);
        if whole {
            let solid = record.colliders.iter().find_map(|collider| match &collider.source {
                Source::Collider(c) if !c.sensor && collider.handle.is_some() => Some([c.layer, c.mask]),
                Source::Block(b) if collider.handle.is_some() => Some([b.layer, ALL_LAYERS]),
                Source::Terrain(t) if collider.handle.is_some() => Some([t.layer, ALL_LAYERS]),
                _ => None,
            });
            let mut held = if kind == Kind::Static { self.held(id, &shapes, place.pose()) } else { vec![false; shapes.len()] };
            if kind == Kind::Static {
                held.iter_mut().zip(&thing.anchored).for_each(|(held, anchored)| *held |= anchored);
            }
            let reached = reach(fragments, &held, place.scale, place.pose(), |_| Some(1.0));
            fresh = Some(Broken {
                reached,
                scale: place.scale,
                // Nobody can break what isn't there.
                layers: solid?,
                at: place.pose(),
                group: vec![0; shapes.len()],
                colliders: vec![None; shapes.len()],
                // If all of it was torn away, nothing hangs there any longer.
                hangs: kind == Kind::Static && !held.contains(&true) && freed.len() < shapes.len(),
                held: held.into_iter().enumerate().map(|(piece, held)| held && !freed.contains(&(piece as u16))).collect(),
                groups: vec![Group { body: own, pieces: every_piece(fragments), ..Default::default() }],
                // Set below, where it is known how heavy it is.
                fills: 1.0,
                temporary_shapes,
            });
        }
        if let Some(broken) = &mut thing.broken {
            freed.iter().for_each(|piece| broken.held[usize::from(*piece)] = false);
            broken.hangs &= freed.len() < broken.groups[0].pieces.len();
        }
        let broken = fresh.as_ref().or(thing.broken.as_ref())?;
        let stays: Vec<bool> = if group == 0 && kind == Kind::Static && !broken.hangs {
            parts.iter().map(|part| part.iter().any(|piece| broken.held[usize::from(*piece)])).collect()
        } else {
            let largest = largest(&parts);
            (0..parts.len()).map(|number| number == largest).collect()
        };
        if stays.iter().all(|stays| *stays) {
            // It only has a crack.
            return None;
        }

        let grown = fragments.growth(broken.scale);
        let whole_volume = volume(&every_piece(fragments)) * grown;
        let mass = self.records.get(&id).and_then(|record| record.rigid.as_ref()).filter(|_| kind == Kind::Dynamic);
        let density = mass.map_or(thing.setup.density, |rigid| match rigid.mass {
            Some(mass) => mass.max(1e-3) / whole_volume.max(1e-9),
            None => thing.setup.density * (1.0 - rigid.hollow.clamp(0.0, 1.0)),
        });
        if let Some(mut fresh) = fresh {
            fresh.fills = (density / thing.setup.density).clamp(0.0, 1.0);
            thing.broken = Some(fresh);
            self.hide(id);
        }
        let broken = thing.broken.as_mut()?;
        broken.temporary_shapes |= temporary_shapes;
        let pose = broken.pose(&self.sim.bodies, &broken.groups[group]);
        let old = broken.groups[group].body;
        let before = old.and_then(|old| self.sim.bodies.get(old)).map(|body| {
            (vec3(body.linvel()), vec3(body.angvel()), vec3(body.center_of_mass()))
        });
        let speed = |at: Vec3| before.map_or(Vec3::ZERO, |(way, spin, middle)| way + spin.cross(at - middle));
        let (longer, dust) = (fragments.longer(broken.scale), fragments.dust(broken.scale));

        let layers = broken.layers;
        let surface = [thing.setup.friction, thing.setup.restitution];
        let make = |state: &mut Self, piece: u16, body: Option<RigidBodyHandle>| {
            let number = usize::from(piece);
            let shape = shapes[number].clone()?;
            let mass = (fragments.pieces[number].volume * grown * density).max(LIGHTEST);
            let [layer, mask] = layers.map(Layers::from_bits_retain);
            let builder = ColliderBuilder::new(shape)
                .collision_groups(InteractionGroups::new(layer, mask, Default::default()))
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .mass(mass)
                .friction(surface[0])
                .friction_combine_rule(CoefficientCombineRule::GeometricMean)
                .restitution(surface[1])
                .restitution_combine_rule(CoefficientCombineRule::Max)
                .user_data((u128::from(piece) + 1) << PIECE);
            let sim = &mut state.sim;
            let handle = match body {
                Some(body) => sim.colliders.insert_with_parent(builder, body, &mut sim.bodies),
                None => sim.colliders.insert(builder.position(pose)),
            };
            if let Some(collider) = sim.colliders.get_mut(handle) {
                collider.set_position(pose);
            }
            state.owners.insert(handle.into_raw_parts(), id);
            state.note_ground(handle, carried);
            state.sim.refresh(handle);
            Some(handle)
        };

        let mut loose = Vec::new();
        let mut count = 0;
        let mut kept = Vec::new();
        for (part, stays) in parts.drain(..).zip(stays) {
            if stays {
                kept.extend(part);
                continue;
            }
            let bodiless = part.iter().all(|piece| shapes[usize::from(*piece)].is_none());
            let flies = !bodiless && !matches!(part.as_slice(), [piece] if fragments.pieces[usize::from(*piece)].length * longer <= dust);
            if flies && self.debris_left == Some(0) {
                kept.extend(part);
                thing.pending.insert(group);
                continue;
            }
            count += part.len() as u32;
            for piece in &part {
                let old = broken.colliders[usize::from(*piece)].take();
                self.remove_collider(id, old, carried);
            }
            if let [piece] = part[..]
                && let length = fragments.pieces[usize::from(piece)].length * longer
                && (length <= dust || bodiless)
            {
                broken.group[usize::from(piece)] = GONE;
                let middle = fragments.pieces[usize::from(piece)].middle * broken.scale;
                let place = vec3(pose.transform_point(vector(middle)));
                self.dust.push(Dust3D { entity: id, piece, place, velocity: speed(place), length });
                continue;
            }
            if bodiless {
                part.iter().for_each(|piece| broken.group[usize::from(*piece)] = GONE);
                continue;
            }
            if let Some(left) = &mut self.debris_left {
                *left -= 1;
            }
            let body = self.sim.bodies.insert(RigidBodyBuilder::dynamic().pose(pose).angular_damping(TURNS));
            for piece in &part {
                broken.colliders[usize::from(*piece)] = make(self, *piece, Some(body));
                broken.group[usize::from(*piece)] = broken.groups.len() as u16;
            }
            if let Some(body) = self.sim.bodies.get_mut(body) {
                body.recompute_mass_properties_from_colliders(&self.sim.colliders);
                let middle = vec3(body.center_of_mass());
                body.set_linvel(vector(speed(middle)), true);
                body.set_angvel(vector(before.map_or(Vec3::ZERO, |(_, spin, _)| spin)), true);
            }
            loose.push(body);
            let half = half_of(fragments, &part, broken.scale);
            broken.groups.push(Group { body: Some(body), pieces: part, half, ..Default::default() });
        }
        kept.sort_unstable();
        for piece in &kept {
            let collider = &mut broken.colliders[usize::from(*piece)];
            if collider.is_none() {
                *collider = make(self, *piece, old);
            }
        }
        let left = &mut broken.groups[group];
        (left.half, left.calm) = (half_of(fragments, &kept, broken.scale), 0.0);
        (left.against, left.stays) = (None, 0.0);
        left.pieces = kept;
        if let (Some(old), Some((..))) = (old, before)
            && let Some(body) = self.sim.bodies.get_mut(old)
        {
            if group == 0 {
                body.set_additional_mass(0.0, true);
            }
            if body.locked_axes() == LockedAxes::all() {
                set_rest(body, Rest::Free);
            }
            // What the water did to all of it would throw the rest into the air.
            body.reset_forces(true);
            body.reset_torques(true);
            body.recompute_mass_properties_from_colliders(&self.sim.colliders);
            // Its middle is somewhere else now, and that goes as fast as it did.
            let middle = vec3(body.center_of_mass());
            body.set_linvel(vector(speed(middle)), true);
            body.wake_up(true);
        }
        Some((loose, count))
    }

    /// Takes the colliders of the whole thing away.
    fn hide(&mut self, id: EntityId) {
        let Some(record) = self.records.get_mut(&id) else { return };
        let mut colliders = std::mem::take(&mut record.colliders);
        let carried = record.carried;
        record.bare = 0.0;
        for collider in &mut colliders {
            if !matches!(&collider.source, Source::Collider(c) if c.sensor) {
                self.remove_collider(id, collider.handle.take(), carried);
            }
        }
        if let Some(record) = self.records.get_mut(&id) {
            record.colliders = colliders;
        }
    }

    /// Which pieces of a thing something holds that stands still itself.
    fn held(&self, id: EntityId, shapes: &[Option<rapier3d::geometry::SharedShape>], pose: Pose) -> Vec<bool> {
        let own = |handle| self.owner(handle) == Some(id);
        let test = |handle: ColliderHandle, collider: &Collider| collider.parent().is_none() && !own(handle);
        let queries = self.sim.queries(QueryFilter::default().exclude_sensors().predicate(&test));
        let holds = |shape: &rapier3d::geometry::SharedShape| {
            let space = shape.compute_aabb(&pose).loosened(HELD);
            queries.intersect_aabb_conservative(space).any(|(_, other)| {
                distance((&pose, &**shape), (other.position(), other.shape())).is_ok_and(|far| far <= HELD)
            })
        };
        rapier(|| shapes.iter().map(|shape| shape.as_ref().is_some_and(holds)).collect())
    }

    /// After a step: lets go what has been lying long enough, and what there is no room for.
    pub fn watch_pieces(&mut self, dt: f32) {
        let mut out: Vec<(EntityId, usize)> = Vec::new();
        let mut kinds: [Vec<(f32, EntityId, usize)>; 2] = Default::default();
        let mut changed = Vec::new();
        for (id, thing) in &mut self.breakables {
            let Some(broken) = &mut thing.broken else { continue };
            let deepest = vec3(broken.at.translation).y - LOST;
            for (number, group) in broken.groups.iter_mut().enumerate().skip(1) {
                if let Some((_, age)) = &mut group.vanishes {
                    *age += dt;
                    if *age >= VANISHES && !group.pieces.is_empty() {
                        group.pieces.drain(..).for_each(|piece| broken.group[usize::from(piece)] = GONE);
                    }
                    continue;
                }
                let Some(body) = group.body.and_then(|body| self.sim.bodies.get(body)) else { continue };
                let sleeps = body.is_sleeping();
                if let Some(rest) = group.watch(body, &self.sim, dt) {
                    changed.extend(group.body.map(|body| (body, rest)));
                }
                group.calm = if sleeps { group.calm + dt } else { 0.0 };
                let place = vec3(body.translation());
                if thing.setup.stays > 0.0 && group.calm > thing.setup.stays || !(place.y > deepest && place.is_finite()) {
                    out.push((*id, number));
                    continue;
                }
                if self.debris_left.is_none() {
                    kinds[usize::from(sleeps)].push((debris_priority(body, group), *id, number));
                }
            }
        }
        for (body, rest) in &changed {
            if let Some(body) = self.sim.bodies.get_mut(*body) {
                set_rest(body, *rest);
            }
        }
        if changed.iter().any(|(_, rest)| *rest != Rest::HeldBack) {
            self.hanging().into_iter().for_each(|piece| self.free_piece(piece));
        }
        out.extend(over_debris_budget(&mut kinds));
        self.retire_debris(out);
    }

    fn cap_debris_before_solver(&mut self) {
        let mut kinds: [Vec<(f32, EntityId, usize)>; 2] = Default::default();
        for (id, thing) in &self.breakables {
            let Some(broken) = &thing.broken else { continue };
            for (number, group) in broken.groups.iter().enumerate().skip(1) {
                let Some(body) = group.body.and_then(|handle| self.sim.bodies.get(handle)) else { continue };
                kinds[usize::from(body.is_sleeping())].push((debris_priority(body, group), *id, number));
            }
        }
        self.retire_debris(over_debris_budget(&mut kinds));
    }

    fn retire_debris(&mut self, groups: impl IntoIterator<Item = (EntityId, usize)>) {
        for (id, number) in groups {
            let Some(broken) = self.breakables.get_mut(&id).and_then(|thing| thing.broken.as_mut()) else { continue };
            let pose = broken.pose(&self.sim.bodies, &broken.groups[number]);
            let group = &mut broken.groups[number];
            group.vanishes = Some((pose, 0.0));
            let body = group.body.take();
            let colliders: Vec<_> =
                group.pieces.iter().filter_map(|piece| broken.colliders[usize::from(*piece)].take()).collect();
            for collider in colliders {
                self.remove_collider(id, Some(collider), true);
            }
            if let Some(body) = body {
                self.remove_loose(body);
            }
        }
    }
}

/// Small pieces that have been at rest longer go first.
fn debris_priority(body: &RigidBody, group: &Group) -> f32 {
    body.mass() / (1.0 + group.calm)
}

fn over_debris_budget(kinds: &mut [Vec<(f32, EntityId, usize)>; 2]) -> impl Iterator<Item = (EntityId, usize)> + '_ {
    kinds.iter_mut().zip([MOST_MOVING, MOST_LYING]).flat_map(|(loose, most)| {
        let excess = loose.len().saturating_sub(most);
        if excess > 0 {
            loose.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        }
        loose[..excess].iter().map(|(_, id, number)| (*id, *number))
    })
}

fn every_piece(fragments: &Fragments3D) -> Vec<u16> {
    (0..fragments.pieces.len() as u16).collect()
}

impl Physics3D {
    /// Lets something with a collider break. It stays whole until something hits it hard enough.
    pub fn set_breakable(&mut self, entity: EntityId, setup: &Breakable3DSetup) {
        self.state_mut().set_breakable(entity, setup);
    }

    /// It doesn't break any more, and all its pieces are gone.
    pub fn remove_breakable(&mut self, entity: EntityId) {
        self.state_mut().remove_breakable(entity);
    }

    /// Makes something whole again.
    pub fn mend(&mut self, entity: EntityId) {
        self.state_mut().mend(entity);
    }

    /// A blow in newton seconds at a place, at the start of the next step. Without a place it lands in the middle, and without
    /// a number all of it falls apart.
    pub fn shatter(&mut self, entity: EntityId, at: Option<Vec3>, impulse: Option<f32>) {
        self.state_mut().strikes.push(Strike { entity: Some(entity), at, radius: 0.0, impulse });
    }

    /// An explosion at the start of the next step. `impulse` is what it does to a square metre right beside it, in newton
    /// seconds, and `radius` how far it reaches.
    pub fn explode(&mut self, at: Vec3, radius: f32, impulse: f32) {
        self.state_mut().strikes.push(Strike { entity: None, at: Some(at), radius, impulse: Some(impulse) });
    }

    pub fn is_broken(&self, entity: EntityId) -> bool {
        self.state().is_broken(entity)
    }

    /// Everything that isn't whole, by the numbers of the entities.
    pub fn broken(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.state().breakables.iter().filter(|(_, thing)| thing.broken.is_some()).map(|(id, _)| *id)
    }

    /// How much of something has come loose, by its volume, from 0 for something whole to 1 for nothing that stands. Of a thing with a
    /// body of its own the largest part counts as what stands.
    pub fn broken_share(&self, entity: EntityId) -> f32 {
        let thing = self.state().breakables.get(&entity);
        let Some((broken, fragments)) = thing.and_then(|thing| Some((thing.broken.as_ref()?, thing.fragments()?))) else { return 0.0 };
        let stands = &broken.groups[0].pieces;
        if stands.is_empty() {
            return 1.0;
        }
        let volume = |piece: u16| fragments.pieces[usize::from(piece)].volume;
        let (left, all) = (stands.iter().map(|piece| volume(*piece)).sum::<f32>(), every_piece(fragments).into_iter().map(volume).sum::<f32>());
        (1.0 - left / all.max(f32::MIN_POSITIVE)).clamp(0.0, 1.0)
    }

    /// The explosions of the last step.
    pub fn explosions(&self) -> &[Explosion3D] {
        &self.state().explosions
    }

    /// What broke in the last step, in the order in which it did.
    pub fn breaks(&self) -> &[Break3D] {
        &self.state().breaks
    }

    /// The pieces of the last step that are too small to be bodies.
    pub fn dust(&self) -> &[Dust3D] {
        &self.state().dust
    }

    /// Where the pieces of something are, by their numbers. `false` for something that is whole.
    pub fn pieces(&self, entity: EntityId, into: &mut Vec<PiecePlace3D>) -> bool {
        into.clear();
        let state = self.state();
        let Some(broken) = state.breakables.get(&entity).and_then(|thing| thing.broken.as_ref()) else { return false };
        into.extend(broken.group.iter().map(|group| {
            let Some(group) = broken.groups.get(usize::from(*group)) else {
                return PiecePlace3D { position: vec3(broken.at.translation), rotation: quat(broken.at.rotation), size: 0.0 };
            };
            let pose = broken.pose(&state.sim.bodies, group);
            let size = group.vanishes.map_or(1.0, |(_, age)| (1.0 - age / VANISHES).max(0.0));
            PiecePlace3D { position: vec3(pose.translation), rotation: quat(pose.rotation), size }
        }));
        true
    }
}
