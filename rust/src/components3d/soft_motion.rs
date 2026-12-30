//! Lets a body move like one: every joint comes a little after the one before it, the trunk leans into what the body does, the
//! knees give way on landing, somebody who stands breathes and shifts their weight, and hair and skirts swing. It is worked out
//! once a tick, after physics and [`Locomotion3D`](super::Locomotion3D), and a frame goes from one tick to the next.
//!
//! In a pose the body comes after the clips and before whatever aims with it, and what hangs on it comes last.

use std::any::TypeId;

use glam::{Affine3A, Vec3};
use serde::{Deserialize, Serialize};

use crate::nature::{WeatherNow, turns};
use crate::physics3d::{CharacterBody3D, CharacterState3D, Physics3D, place};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::outfit::held;
use super::{Anatomy, Animator3D, BoneAttachment3D, Mesh3D, Poses, Rigs3D, attach_to_bone};

mod body;
mod chains;
#[cfg(not(target_arch = "wasm32"))]
mod regions;
mod spring;
mod tissue;
mod trial;
#[cfg(not(target_arch = "wasm32"))]
mod zones;
#[cfg(test)]
mod mannequin;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tissue_tests;
#[cfg(test)]
mod trial_tests;

use body::{Body, Sways};
use chains::{Chains, Swings};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use regions::SOFTENED;
use tissue::Shakes;
pub use trial::{MotionTrial3D, TrialPart3D};

/// Tells the parts of a body when its model is cooked: gives the soft ones bones of their own, and all of them their zones.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn soften(mesh: &mut crate::render3d::nanite::mesh3d::TriMesh, file: &crate::rig3d::RigFile) {
    regions::soften(mesh, file);
    zones::mark(mesh, file);
}

/// Metres in a tick, and radians, from which on it was put somewhere else.
const JUMPED: [f32; 2] = [1.5, 1.5];
/// Seconds over which a change of the speed is spread, twice. A script that sets the speed changes it within a tick.
const SPREADS: f32 = 0.05;
/// Seconds in the air after which somebody lands. A step down from a kerb is no fall yet.
const ALOFT: f32 = 0.1;
/// The most that there is of anything.
const MOST: f32 = 2.0;

/// What somebody's body is like. It says how far soft parts go and how fast they swing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoftBuild3D {
    /// By the waist of the model. It tells slim from heavy, and leaves muscles and age to you.
    #[default]
    Auto,
    Slim,
    Muscular,
    Heavy,
    Older,
}

/// A soft part of a body. Without a number it is what fits the build and the size of the model.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftRegion3D {
    /// How much it moves, from 0 to 3. With 0 it is firm, and 1 is what is usual for the build.
    pub amount: f32,
    /// How often it swings in a second, from 1 to 20 Hz, with the mass that it has in the model. More is stiffer.
    pub stiffness: Option<f32>,
    /// How soon it comes to rest, from 0.05 to 1. With 1 it doesn't swing past its place.
    pub damping: Option<f32>,
    /// Metres that it goes from its place at most.
    pub limit: Option<f32>,
    /// Kilograms that swing. More of them swing slower and further. Without a number it is as much as the mesh has there.
    pub mass: Option<f32>,
    /// How much its weight pulls it to another side when the body bends or lies down, from 0 to 2.
    pub gravity: f32,
    /// How firmly clothes or armor hold it, from 0 to 1. For a chest 0.5 is an everyday bra and 0.63 a sports bra. With 1 it doesn't
    /// move.
    pub cover: f32,
    /// How much of it there is on the left side, from 0 to 2.
    pub left: f32,
    /// How much of it there is on the right side, from 0 to 2.
    pub right: f32,
}

impl Default for SoftRegion3D {
    fn default() -> Self {
        Self { amount: 1.0, stiffness: None, damping: None, limit: None, mass: None, gravity: 1.0, cover: 0.0, left: 1.0, right: 1.0 }
    }
}

/// How much the body of the [`Mesh3D`] beside it moves by itself, beside the clips of its [`Animator3D`]. Every model whose bones
/// are known does so without it. This component is for more or less of it.
///
/// Feet stay where the clips have them, and a bone that a script aims with points where it should.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftMotion3D {
    /// Multiplies all of it, from 0 to 2. With 0 the model moves by its clips alone, and hair by the keys they have for it.
    pub amount: f32,
    /// How far head, trunk and arms follow behind, how far the trunk leans into a start, a stop and a turn, and how far the knees
    /// give way on landing. From 0 to 2.
    pub follow: f32,
    /// How deep it breathes, from 0 to 2.
    pub breathing: f32,
    /// Breaths a minute of somebody at rest. After running they are up to 2.4 times as many for a while.
    pub breaths: f32,
    /// How far somebody who stands shifts their weight from one leg to the other, from 0 to 2.
    pub weight_shift: f32,
    /// How firm muscles get while it runs or jumps, from 0 to 1.
    pub tension: f32,
    /// What the body is like.
    pub build: SoftBuild3D,
    pub chest: SoftRegion3D,
    pub belly: SoftRegion3D,
    pub buttocks: SoftRegion3D,
    pub thighs: SoftRegion3D,
    pub calves: SoftRegion3D,
    /// The backs of the upper arms.
    pub arms: SoftRegion3D,
    pub cheeks: SoftRegion3D,
    /// The skin below the neck of an animal.
    pub neck: SoftRegion3D,
}

impl Default for SoftMotion3D {
    fn default() -> Self {
        let region = SoftRegion3D::default();
        Self {
            amount: 1.0,
            follow: 1.0,
            breathing: 1.0,
            breaths: 15.0,
            weight_shift: 1.0,
            tension: 0.5,
            build: SoftBuild3D::Auto,
            chest: SoftRegion3D { cover: 0.5, ..region },
            belly: region,
            buttocks: region,
            thighs: region,
            calves: region,
            arms: region,
            cheeks: region,
            neck: region,
        }
    }
}

impl Component for SoftMotion3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        if SoftBodyMotion3D::is_enabled(ctx.resources) {
            ask(ctx);
        }
    }
    /// So that a change counts for a model that holds its pose, too.
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        if SoftBodyMotion3D::is_enabled(ctx.resources) {
            ask(ctx);
        }
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// A game-wide switch. Without a resource, soft motion starts enabled at full strength.
pub(crate) struct SoftBodyMotion3D {
    enabled: bool,
}

impl SoftBodyMotion3D {
    pub(super) fn is_enabled(resources: &Resources) -> bool {
        resources.get::<Self>().is_none_or(|switch| switch.enabled)
    }

    #[cfg(any(feature = "scripting", test))]
    pub(crate) fn set_enabled(world: &mut World, enabled: bool) {
        if enabled == Self::is_enabled(&world.resources) {
            return;
        }
        world.resources.insert(Self { enabled });
        if !enabled {
            // Retire poses even for characters whose animation callbacks are stopped.
            let fading: Vec<_> = world.query::<Animator3D>()
                .filter_map(|(id, animator)| animator.soft().is_some().then_some(id))
                .collect();
            if !fading.is_empty() {
                world.resources.get_or_default::<SoftMotions3D>().asked = fading;
            }
        }
    }
}

/// Whose body goes on after the physics of this tick, and room to work in.
#[derive(Default)]
pub struct SoftMotions3D {
    asked: Vec<EntityId>,
    made: Poses,
    aims: Vec<(u32, f32)>,
}

pub(super) fn ask(ctx: &mut Context<'_>) {
    ctx.resources.get_or_default::<SoftMotions3D>().asked.push(ctx.entity);
    // Behind Locomotion3D, and before whoever looks at the pose.
    ctx.commands.every_fixed::<SoftMotions3D>(turns::READERS - 25, |world, dt| {
        let Some(all) = world.resources.get_mut::<SoftMotions3D>() else { return };
        if all.asked.is_empty() {
            return;
        }
        let mut all = std::mem::take(all);
        all.asked.sort_unstable();
        all.asked.dedup();
        if SoftBodyMotion3D::is_enabled(&world.resources) {
            for id in all.asked.drain(..) {
                let (asked, state) = (Asked::of(world, id), character_of(world, id));
                settle(world, id, asked, state, dt, (&mut all.made, &mut all.aims));
            }
        } else {
            all.asked.retain(|id| settle_out(world, *id, dt));
            if all.asked.is_empty() {
                world.resources.remove::<SoftMotions3D>();
                return;
            }
        }
        *world.resources.get_or_default::<SoftMotions3D>() = all;
    });
}

/// What of a model doesn't move as stiffly as its clips. Everybody with that model shares it.
pub(super) struct SoftPlan {
    body: Option<Body>,
    chains: Chains,
    /// The joints that a tick asks for, with all that they hang on.
    wanted: Vec<bool>,
    /// Whether anything of its mesh gives way.
    is_soft: bool,
}

impl SoftPlan {
    pub fn of(rig: &Rig, anatomy: &Anatomy) -> Self {
        let (body, chains) = (Body::of(rig, anatomy), Chains::of(rig, anatomy));
        let soft = rig.soft.regions.iter().flat_map(|region| [Some(region.joint), region.beside.map(|(joint, _)| joint)]).flatten().map(|joint| joint as usize);
        let wanted = rig.carriers_of(body.iter().flat_map(Body::joints).chain(chains.joints()).chain(soft));
        Self { body, chains, wanted, is_soft: !rig.soft.regions.is_empty() }
    }

    pub fn is_empty(&self) -> bool {
        self.body.is_none() && self.chains.is_empty() && !self.is_soft
    }
}

/// What somebody wants of it, whatever a script wrote there.
#[derive(Clone, Copy, Debug)]
struct Asked {
    amount: f32,
    follow: f32,
    breathing: f32,
    breaths: f32,
    weight_shift: f32,
}

impl Asked {
    /// Together with what is written there. `None` for somebody who shall move by the clips alone.
    fn of(world: &World, id: EntityId) -> Option<(Self, SoftMotion3D)> {
        let entity = world.entity(id)?;
        let own = entity.enabled_components::<SoftMotion3D>().next().copied();
        // Switched off is something else than not there.
        if own.is_none() && entity.component_infos().any(|info| info.type_id == TypeId::of::<SoftMotion3D>()) {
            return None;
        }
        let own = held(world, entity, own.unwrap_or_default());
        let sound = |value: f32| if value.is_finite() { value.clamp(0.0, MOST) } else { 0.0 };
        let amount = sound(own.amount);
        let breaths = if own.breaths.is_finite() { own.breaths.clamp(0.0, 60.0) } else { 0.0 };
        let asked = Self {
            amount,
            follow: amount * sound(own.follow),
            breathing: amount * sound(own.breathing),
            breaths,
            weight_shift: amount * sound(own.weight_shift),
        };
        (amount > 0.0).then_some((asked, own))
    }
}

/// What the entity of a model did in a tick. Speeds are in metres a second, and directions in the axes of the world or, for the
/// body, in those of the model.
#[derive(Clone, Copy, Debug)]
struct Moves {
    dt: f32,
    /// Another one for each entity.
    seed: u32,
    /// Metres that a unit of the model is long.
    size: f32,
    velocity: Vec3,
    /// How fast the air goes where it stands.
    wind: Vec3,
    speed: f32,
    /// How much faster it gets in a second, spread over a moment.
    push: Vec3,
    /// Radians to the left.
    turned: f32,
    is_aloft: bool,
    /// How fast it came down, if it landed in this tick.
    landed: Option<f32>,
    stumbles: bool,
    /// Its clip goes on.
    lives: bool,
}

/// How the entity of a model moved up to now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Track {
    /// Where it was, and which way it looked in radians.
    was: Option<(Vec3, f32)>,
    velocity: Vec3,
    /// Two averages of how much faster it gets, the second one of the first.
    push: [Vec3; 2],
    aloft: f32,
    /// How fast it comes down.
    falls: f32,
}

/// Belongs to an [`Animator3D`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Softness {
    track: Track,
    body: Option<Sways>,
    chains: Swings,
    tissue: Shakes,
    /// Presentation strength at this tick and the previous one.
    #[serde(skip, default = "full_strength")]
    strength: [f32; 2],
    #[serde(skip)]
    retiring: bool,
}

const FADE_SECONDS: f32 = 0.18;

fn full_strength() -> [f32; 2] {
    [1.0; 2]
}

impl Softness {
    fn new(plan: &SoftPlan, rig: &Rig, seed: u32, strength: f32) -> Self {
        let body = plan.body.as_ref().map(|body| Sways::new(body, seed));
        Self {
            track: Track::default(),
            body,
            chains: Swings::new(&plan.chains),
            tissue: Shakes::new(&rig.soft),
            strength: [strength; 2],
            retiring: false,
        }
    }

    fn advance_strength(&mut self, target: f32, dt: f32) {
        let now = self.strength[0];
        let step = dt.max(0.0) / FADE_SECONDS;
        self.strength = [now + (target - now).clamp(-step, step), now];
    }

    fn strength_at(&self, alpha: f32) -> f32 {
        let [now, before] = self.strength;
        before + (now - before) * alpha
    }

    fn is_of(&self, plan: &SoftPlan, rig: &Rig) -> bool {
        let same = match (&self.body, &plan.body) {
            (Some(own), Some(body)) => own.is_of(body),
            (own, body) => own.is_none() && body.is_none(),
        };
        same && self.chains.is_of(&plan.chains) && self.tissue.is_of(&rig.soft)
    }

    pub fn is_moving(&self) -> bool {
        self.retiring
            || self.strength[0] != self.strength[1]
            || self.body.as_ref().is_some_and(Sways::is_moving)
            || self.chains.is_moving()
            || self.tissue.is_moving()
    }

    /// The pose is held. Whoever goes on later begins from here.
    fn hold(&mut self) {
        self.track = Track::default();
        self.body.iter_mut().for_each(Sways::hold);
        self.chains.hold();
        self.tissue.hold();
    }

    /// Puts the body into a pose of the clips with the places of its joints.
    pub fn bend(&self, rig: &Rig, alpha: f32, posed: (&mut Pose, &mut Vec<Affine3A>), moved: &mut Vec<bool>) {
        if let Some(body) = &self.body {
            body.bend(rig, alpha, self.strength_at(alpha), posed, moved);
        }
    }

    /// Puts what hangs on the body into the whole pose, and says whether that changed anything.
    pub fn hang(&self, alpha: f32, pose: &mut Pose) -> bool {
        self.chains.bend(alpha, self.strength_at(alpha), pose)
    }

    /// Moves what is soft of the mesh, once it is known where each joint of the pose is and what each bone does.
    pub fn give_way(&self, rig: &Rig, alpha: f32, places: &[Affine3A], bones: &mut [Affine3A]) {
        self.tissue.bend(rig, alpha, self.strength_at(alpha), places, bones);
    }
}

impl Track {
    /// One tick. The second is true for one that was put somewhere else.
    fn go_on(&mut self, matrix: &Affine3A, front: Vec3, state: Option<&CharacterState3D>, dt: f32) -> (f32, Option<f32>, bool) {
        let at = Vec3::from(matrix.translation);
        let looks = turn_of(matrix) * front;
        let looks = looks.x.atan2(looks.z);
        let Some((was, looked)) = self.was.replace((at, looks)) else { return (0.0, None, false) };
        let turned = (looks - looked + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        if was.distance(at) > JUMPED[0] || turned.abs() > JUMPED[1] || dt <= 0.0 {
            *self = Self { was: self.was, ..Self::default() };
            return (0.0, None, true);
        }
        let velocity = (at - was) / dt - state.map_or(Vec3::ZERO, |state| state.platform_velocity);
        let gets = (velocity - self.velocity) / dt;
        self.velocity = velocity;
        let near = 1.0 - (-dt / SPREADS).exp();
        let [now, before] = &mut self.push;
        *before += (gets - *before) * near;
        *now += (*before - *now) * near;
        // What is left of a start after some seconds moves nothing.
        if gets == Vec3::ZERO && before.length_squared() < 1.0e-6 && now.length_squared() < 1.0e-6 {
            self.push = [Vec3::ZERO; 2];
        }
        let mut landed = None;
        if state.is_some_and(|state| !state.on_floor) {
            (self.aloft, self.falls) = (self.aloft + dt, -velocity.y);
        } else {
            landed = Some(self.falls).filter(|_| self.aloft > ALOFT);
            (self.aloft, self.falls) = (0.0, 0.0);
        }
        (turned, landed, false)
    }
}

/// Advance the fade using the last solved offsets, without stepping any springs.
fn settle_out(world: &mut World, id: EntityId, dt: f32) -> bool {
    let Some(animator) = world.get_mut::<Animator3D>(id) else { return false };
    let Some(soft) = animator.soft_mut() else { return false };
    if !soft.retiring {
        soft.hold();
        soft.retiring = true;
    }
    soft.advance_strength(0.0, dt);
    let fading = soft.strength != [0.0; 2];
    if !fading {
        *animator.soft_mut() = None;
    }
    attach(world, id);
    fading
}

/// One tick of a model, after physics. `asked` is what [`Asked::of`] says, and `state` is that of the character it belongs to.
fn settle(
    world: &mut World,
    id: EntityId,
    asked: Option<(Asked, SoftMotion3D)>,
    state: Option<CharacterState3D>,
    dt: f32,
    (made, aims): (&mut Poses, &mut Vec<(u32, f32)>),
) {
    let Some(animator) = world.get::<Animator3D>(id) else { return };
    let Some((asked, own)) = asked else {
        // Asking for the animator to change it counts as a change.
        if animator.soft().is_some()
            && let Some(animator) = world.get_mut::<Animator3D>(id)
        {
            *animator.soft_mut() = None;
            attach(world, id);
        }
        return;
    };
    let known = world.get::<Mesh3D>(id).zip(world.resources.get::<Rigs3D>());
    let known = known.and_then(|(mesh, rigs)| Some((rigs.get(&mesh.asset)?, rigs.anatomy(&mesh.asset)?, rigs.soft(&mesh.asset)?)));
    let Some((rig, front, plan)) = known.map(|(rig, anatomy, plan)| (rig.clone(), anatomy.front, plan.clone())) else { return };
    let goes_on = animator.goes_on(&rig);
    let is_held = goes_on.is_none() && animator.soft().is_none_or(|soft| !soft.is_moving());
    let Some(matrix) = world.world_matrix(id).map(Affine3A::from).filter(|_| !is_held && !plan.is_empty()) else { return };
    let size = matrix.matrix3.determinant().abs().cbrt();
    if !(matrix.is_finite() && size > 1.0e-4) {
        return;
    }
    let new_strength = if world.resources.contains::<SoftBodyMotion3D>() { 0.0 } else { 1.0 };
    let wind = world.resources.get::<WeatherNow>().map_or(Vec3::ZERO, |now| now.wind_at(matrix.translation.into()));
    let Some(animator) = world.get_mut::<Animator3D>(id) else { return };
    let seed = id.index() as u32;
    let mut soft = animator.soft_mut().take().filter(|soft| soft.is_of(&plan, &rig))
        .unwrap_or_else(|| Box::new(Softness::new(&plan, &rig, seed, new_strength)));
    soft.retiring = false;
    soft.advance_strength(1.0, dt);
    let Some(lives) = goes_on else {
        soft.hold();
        *animator.soft_mut() = Some(soft);
        return attach(world, id);
    };
    let (turned, landed, jumped) = soft.track.go_on(&matrix, front, state.as_ref(), dt);
    let track = soft.track;
    let is_limp = animator.fall().as_ref().is_some_and(|fall| fall.share == [1.0; 2]);
    let moves = Moves {
        dt,
        seed,
        size,
        velocity: track.velocity,
        wind,
        speed: track.velocity.with_y(0.0).length(),
        push: track.push[0],
        turned,
        is_aloft: track.aloft > ALOFT,
        landed,
        stumbles: animator.bearing().as_ref().is_some_and(|bearing| bearing.leans()),
        lives,
    };
    if jumped {
        soft.chains.forget();
        soft.tissue.forget();
    }
    animator.clips_some(&rig, 1.0, made, |joint| plan.wanted[joint]);
    rig.joints_into(&made.pose, &mut made.places);
    if let (Some(sways), Some(body)) = (&mut soft.body, &plan.body) {
        if jumped || is_limp {
            sways.forget(is_limp);
        }
        if !is_limp {
            animator.aims(&rig, aims);
            let above = |joint: u32| std::iter::successors(Some(joint), |joint| rig.joints[*joint as usize].parent);
            let aimed = |joint: u32| {
                let shares = aims.iter().filter(|(aims, _)| above(joint).any(|above| above == *aims));
                1.0 - shares.map(|(_, share)| *share).fold(0.0, f32::max)
            };
            let back = turn_of(&matrix).inverse();
            let moves = Moves { velocity: back * moves.velocity, push: back * moves.push, ..moves };
            sways.go_on(body, &made.places, &moves, &asked, aimed);
        }
    }
    *animator.soft_mut() = Some(soft);
    if plan.is_soft || !plan.chains.is_empty() {
        // Where the head and the back are at the end of this tick. What they aim at is that of the tick before.
        if let Some(body) = animator.soft().and_then(|soft| soft.body.as_ref()) {
            body.bend(&rig, 1.0, 1.0, (&mut made.pose, &mut made.places), &mut Vec::new());
        }
        animator.acts(&rig, 1.0, made);
        if let Some(soft) = animator.soft_mut() {
            soft.tissue.go_on(&rig.soft, &made.places, &matrix, &moves, &own, &asked);
            soft.chains.go_on(&plan.chains, &rig, &mut made.places, &matrix, &moves, asked.amount);
        }
    }
    attach(world, id);
}

/// The nearest character that a model belongs to, as physics left it in this tick.
fn character_of(world: &World, id: EntityId) -> Option<CharacterState3D> {
    let mut next = Some(id);
    while let Some(id) = next {
        let entity = world.entity(id)?;
        if entity.get::<CharacterBody3D>().is_some() {
            return world.resources.get::<Physics3D>()?.character(id);
        }
        next = entity.parent();
    }
    None
}

/// What hangs on a bone took the pose from before.
fn attach(world: &mut World, id: EntityId) {
    for child in world.children_of(id).map(<[_]>::to_vec).unwrap_or_default() {
        if world.get::<BoneAttachment3D>(child).is_some() {
            attach_to_bone(world, child);
        }
    }
}
