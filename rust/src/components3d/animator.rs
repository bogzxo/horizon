//! Moves the bones of the [`Mesh3D`](super::Mesh3D) beside it by the clips of its model.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::assets3d::AssetPath;
use crate::render3d::nanite::mesh3d::rig::{Clip, Placement, Pose, Rig};
use crate::rig3d::RigFile;
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::anatomy::Anatomy;
use super::limbs::{self, Aim, Limbs, smooth};
use super::locomotion::Bearing;
use super::ragdoll::Fall;
use super::soft_motion::{self, SoftPlan, Softness};
use super::{Garment3D, Mesh3D, place};

/// More clips than this are never mixed. The oldest go first.
const MOST_LAYERS: usize = 4;
/// The same for clips that only move a part of the model.
const MOST_PARTS: usize = 4;
/// Seconds in which the clips of a walk take over from one another.
const CHANGES: f32 = 0.12;
/// Where in a round somebody begins to walk, so that the left foot goes up first.
const BEGINS: f64 = 0.75;

struct Model {
    rig: Arc<Rig>,
    anatomy: Arc<Anatomy>,
    soft: Arc<SoftPlan>,
}

/// The bones and clips of the models that are there, for whatever has to know of them in a tick.
#[derive(Default)]
pub struct Rigs3D {
    models: HashMap<AssetPath, Model>,
    /// What an editor tries on, see [`preview_rig`].
    previews: HashMap<AssetPath, Arc<Anatomy>>,
    events: HashMap<AssetPath, Arc<[ClipEvent3D]>>,
}

impl Rigs3D {
    /// `None` as long as nobody has provided the model, and for one that has no bones.
    pub fn get(&self, asset: &AssetPath) -> Option<&Arc<Rig>> {
        self.models.get(asset).map(|model| &model.rig)
    }

    /// What its joints are, in the same cases.
    pub fn anatomy(&self, asset: &AssetPath) -> Option<&Arc<Anatomy>> {
        self.previews.get(asset).or_else(|| self.models.get(asset).map(|model| &model.anatomy))
    }

    /// What of it doesn't move as stiffly as its clips, in the same cases.
    pub(super) fn soft(&self, asset: &AssetPath) -> Option<&Arc<SoftPlan>> {
        self.models.get(asset).map(|model| &model.soft)
    }

    /// The moments of its clips that have a name.
    pub fn events(&self, asset: &AssetPath) -> &[ClipEvent3D] {
        self.events.get(asset).map_or(&[], |events| events)
    }
}

/// Lets every [`Animator3D`] beside a [`Mesh3D`] of `asset` know how long its clips are, from the next tick on. Call
/// it once a mesh is cooked, and again when it is cooked anew.
pub fn provide_rig(world: &mut World, asset: &AssetPath, rig: Option<&Arc<Rig>>) {
    provide_rig_with(world, asset, rig, None);
}

/// The same with what somebody changed about the rig by hand, see [`rig3d`](crate::rig3d).
pub fn provide_rig_with(world: &mut World, asset: &AssetPath, rig: Option<&Arc<Rig>>, file: Option<&RigFile>) {
    world.note_given();
    let rigs = world.resources.get_or_default::<Rigs3D>();
    let anatomy = |rig: &Rig| Arc::new(file.map_or_else(|| Anatomy::of(rig), |file| Anatomy::with(rig, file)));
    // An editor that tries something on counts the joints of the model as it was.
    if rigs.models.get(asset).is_some_and(|before| rig.is_none_or(|rig| rig.joints != before.rig.joints)) {
        rigs.previews.remove(asset);
    }
    let changed = match rig {
        Some(rig) => {
            let anatomy = anatomy(rig);
            let soft = Arc::new(SoftPlan::of(rig, &anatomy));
            drop(rigs.models.insert(asset.clone(), Model { rig: rig.clone(), anatomy, soft }));
            true
        }
        None => rigs.models.remove(asset).is_some(),
    };
    if changed {
        revisit_clothes(world, asset);
    }
}

/// Says which moments of the clips of a model have a name, from the next tick on.
pub fn provide_events(world: &mut World, asset: &AssetPath, events: &Arc<[ClipEvent3D]>) {
    world.note_given();
    let all = &mut world.resources.get_or_default::<Rigs3D>().events;
    if events.is_empty() { drop(all.remove(asset)) } else { drop(all.insert(asset.clone(), events.clone())) }
}

/// Lets IK and ragdolls in this world go by what an editor has and hasn't saved yet, from the next tick on. A ragdoll that
/// lies already stays as it is. `None` takes it back.
pub fn preview_rig(world: &mut World, asset: &AssetPath, anatomy: Option<Arc<Anatomy>>) {
    world.note_given();
    let previews = &mut world.resources.get_or_default::<Rigs3D>().previews;
    let changed = match anatomy {
        Some(anatomy) => previews.insert(asset.clone(), anatomy.clone()).is_none_or(|old| !Arc::ptr_eq(&old, &anatomy)),
        None => previews.remove(asset).is_some(),
    };
    if changed {
        revisit_clothes(world, asset);
    }
}

/// An attachment reads the anatomy while its owner is extracted. Mark the dressed figures so a
/// still frame will look at them again when that resource changes independently of the mesh.
fn revisit_clothes(world: &mut World, asset: &AssetPath) {
    let figures: Vec<_> = world
        .query2::<Garment3D, Mesh3D>()
        .filter(|(_, _, mesh)| &mesh.asset == asset)
        .map(|(id, _, _)| id)
        .collect();
    for id in figures {
        world.get_mut::<Garment3D>(id);
    }
}

/// The clips that came to their end in the last tick, with the entity of their animator. One that loops has no end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationEnds3D(pub Vec<(EntityId, String)>);

impl AnimationEnds3D {
    /// Each animator takes back what it said, so that this holds whoever counts the ticks.
    fn forget(resources: &mut Resources, owner: EntityId) {
        if let Some(ends) = resources.get_mut::<Self>().filter(|ends| !ends.0.is_empty()) {
            ends.0.retain(|(entity, _)| *entity != owner);
        }
    }
}

/// A moment of a clip that has a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipEvent3D {
    pub clip: String,
    pub name: String,
    /// Seconds from where the clip begins.
    pub time: f32,
}

/// The names of the moments that clips came past in the last tick, with the entity of their animator, the first one first. The
/// list of clips beside a model, `figure.clips.hor`, gives moments their names. Of a clip that fades out nobody hears.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationEvents3D(pub Vec<(EntityId, String)>);

impl AnimationEvents3D {
    /// See [`AnimationEnds3D::forget`].
    fn forget(resources: &mut Resources, owner: EntityId) {
        if let Some(events) = resources.get_mut::<Self>().filter(|events| !events.0.is_empty()) {
            events.0.retain(|(entity, _)| *entity != owner);
        }
    }
}

/// Plays a clip of the model. The clip is a name in the file, and one the file doesn't have leaves the model at rest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animator3D {
    /// The name of the clip in the file of the model. A name that isn't there leaves the model at rest.
    pub clip: String,
    /// 1 is as fast as the clip was made. Below 0 it goes backwards.
    pub speed: f32,
    /// Starts anew at its end. Otherwise it keeps its last pose.
    pub looping: bool,
    /// Otherwise it holds the pose it has.
    pub playing: bool,
    /// A second clip that is mixed into the first and keeps step with it, such as a run into a walk. Both should begin with
    /// the same foot.
    pub blend: String,
    /// How much of `blend` there is, from 0 for `clip` alone to 1 for `blend` alone.
    pub blend_weight: f32,
    /// For clips that walk away from where they began: keeps the model where its entity is, and `travel` says how far the
    /// clip went, for a script to move the entity by.
    pub root_motion: bool,
    /// What is played, the newest last. Each covers those before it more and more.
    layers: Vec<Layer>,
    /// Clips that move a part of the model only, over all that.
    parts: Vec<Part>,
    /// Since the tick before.
    root_motion_delta: Vec3,
    /// What is done to the pose after the clips.
    limbs: Limbs,
    /// The pose of a [`Ragdoll3D`](super::Ragdoll3D) over all of it.
    fall: Option<Fall>,
    /// What a [`Locomotion3D`](super::Locomotion3D) does to the pose of the clips.
    bearing: Option<Bearing>,
    /// What a [`SoftMotion3D`](super::SoftMotion3D) does to all of that. Without one it does the usual.
    soft: Option<Box<Softness>>,
    /// See [`try_on`](Self::try_on).
    #[serde(skip)]
    tries: Option<Arc<Clip>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Layer {
    clip: String,
    speed: f32,
    looping: bool,
    /// Seconds since its start, which go on past the end of the clip. Now, and one tick before.
    time: [f64; 2],
    /// How much of what is below it covers. Now, and one tick before.
    share: [f32; 2],
    /// Seconds it takes to cover all.
    fade: f32,
    end: End,
    blend: String,
    /// How much of `blend` there is. Now, and one tick before.
    blend_weight: [f32; 2],
    /// The clip it takes over from with its time, until its first tick, when it shall go on at the same moment of its round.
    after: Option<(String, f64)>,
    /// The clips of a walk, which all keep step with one another. With any of them the time is in rounds instead of seconds, and
    /// `clip` is the one there is most of.
    steps: Vec<Step>,
    /// Rounds a second.
    pace: f32,
}

/// One clip of a walk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Step {
    clip: String,
    seconds: f32,
    /// Where in the clip a round begins and how much of the clip it is, in lengths of the clip.
    from: f32,
    each: f32,
    /// Whether its way over the ground is taken out.
    travels: bool,
    /// Its own time in seconds, now and one tick before, for one without steps, which keeps step with nobody.
    own: Option<[f64; 2]>,
    /// How much of it there shall be, and how much there is. Now, and one tick before.
    goal: f32,
    share: [f32; 2],
}

impl Step {
    /// Seconds from its start, at a time in rounds.
    fn at(&self, rounds: f64, alpha: f32) -> f32 {
        let length = f64::from(self.seconds);
        match self.own {
            Some(own) => inside(between64(own, alpha), self.seconds, true),
            None => ((f64::from(self.from) + f64::from(self.each) * rounds).rem_euclid(1.0) * length) as f32,
        }
    }
}

/// What [`Animator3D::walk`] is told about each clip.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stride<'a> {
    pub clip: &'a str,
    pub seconds: f32,
    pub from: f32,
    pub each: f32,
    pub travels: bool,
    /// Whether it keeps step with the others.
    pub steps: bool,
    pub share: f32,
}

/// A clip for one bone and everything that hangs on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Part {
    bone: String,
    clip: String,
    looping: bool,
    /// Now, and one tick before.
    time: [f64; 2],
    share: [f32; 2],
    fade: f32,
    leaves: bool,
    end: End,
}

/// Room to work out a pose in, to be used again. `pose` is what came out, and `places` where each joint is in the space of the
/// model, which only [`Animator3D::pose`] says.
#[derive(Default)]
pub struct Poses {
    pub pose: Pose,
    pub places: Vec<Affine3A>,
    other: Pose,
    third: Pose,
    covered: Vec<bool>,
}

/// The weights that a script has set, by the names of the shape keys. A document can't have them, so they aren't in the registry. A
/// snapshot of a running game keeps them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ShapeOverrides3D {
    pub(super) weights: Vec<(String, f32)>,
}

impl ShapeOverrides3D {
    /// Sets or clears the weight overriding the animation for a named shape.
    pub fn set(&mut self, rig: &Rig, name: &str, weight: Option<f32>) -> Result<(), String> {
        rig.shape_key(name).map_err(|error| error.to_string())?;
        if weight.is_some_and(|weight| !weight.is_finite()) {
            return Err(format!("the weight of shape key {name:?} must be finite"));
        }
        match (weight, self.weights.iter().position(|(known, _)| known == name)) {
            (Some(weight), Some(index)) => self.weights[index].1 = weight,
            (Some(weight), None) => self.weights.push((name.into(), weight)),
            (None, Some(index)) => { self.weights.remove(index); }
            (None, None) => {}
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.weights.is_empty()
    }

    pub(crate) fn apply(&self, rig: &Rig, weights: &mut [f32]) {
        for (name, weight) in &self.weights {
            // A different model can be assigned after the override was entered.
            if let Ok(index) = rig.shape_key(name) {
                weights[index] = *weight;
            }
        }
    }
}

impl Component for ShapeOverrides3D {}

/// Reuses memory when sampling per-frame shape weights.
#[derive(Default)]
pub struct ShapePose {
    pub weights: Vec<f32>,
    layer: Vec<f32>,
    other: Vec<f32>,
    covered: Vec<bool>,
}

/// Whether a clip that doesn't loop has come to its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum End {
    #[default]
    Ahead,
    /// In the last tick.
    Now,
    Behind,
}

impl Default for Animator3D {
    fn default() -> Self {
        Self {
            clip: String::new(),
            speed: 1.0,
            looping: true,
            playing: true,
            blend: String::new(),
            blend_weight: 0.0,
            root_motion: false,
            layers: vec![],
            parts: vec![],
            root_motion_delta: Vec3::ZERO,
            limbs: Limbs::default(),
            fall: None,
            bearing: None,
            soft: None,
            tries: None,
        }
    }
}

impl Animator3D {
    /// Plays a clip over and over from the start.
    pub fn new(clip: &str) -> Self {
        Self { clip: clip.into(), ..Self::default() }
    }

    /// Starts a clip from its beginning and lets it take over from what was played, within so many seconds. It is alone at
    /// first, without a `blend`.
    pub fn play(&mut self, clip: &str, fade: f32) {
        self.follow();
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        if fade == 0.0 {
            self.layers.clear();
        }
        self.clip.clear();
        self.clip.push_str(clip);
        self.playing = true;
        self.blend.clear();
        self.blend_weight = 0.0;
        let share = if self.layers.is_empty() { 1.0 } else { 0.0 };
        self.layers.push(self.layer(share, fade));
        if self.layers.len() > MOST_LAYERS {
            self.layers.remove(0);
        }
    }

    /// Like [`play`](Self::play), but the clip goes on at that moment of its round at which the one before was. So a walk
    /// goes over into a run without a wrong step.
    pub fn play_in_step(&mut self, clip: &str, fade: f32) {
        self.follow();
        let after = self.top().map(|layer| (layer.clip.clone(), layer.time[0]));
        self.play(clip, fade);
        if let Some(layer) = self.layers.last_mut() {
            layer.after = after;
        }
    }

    /// Plays the clips of a walk at so many rounds a second, all in step with one another and each as much as it says. Whatever
    /// else was played goes away within `fade` seconds.
    pub(super) fn walk(&mut self, strides: &[Stride<'_>], pace: f32, fade: f32) {
        let Some(most) = strides.iter().max_by(|a, b| a.share.total_cmp(&b.share)) else { return };
        let new = !self.walks();
        if new {
            self.play(most.clip, fade);
        }
        let Some(layer) = self.layers.last_mut() else { return };
        layer.steps.iter_mut().for_each(|step| step.goal = 0.0);
        for stride in strides {
            let same = |step: &&mut Step| step.clip == stride.clip && step.each == stride.each;
            match layer.steps.iter_mut().find(same) {
                Some(step) => step.goal = stride.share,
                None => layer.steps.push(Step {
                    clip: stride.clip.into(),
                    seconds: stride.seconds,
                    from: stride.from,
                    each: stride.each,
                    travels: stride.travels,
                    own: (!stride.steps).then_some([0.0; 2]),
                    goal: stride.share,
                    share: [if new { stride.share } else { 0.0 }; 2],
                }),
            }
        }
        if layer.steps.iter().all(|step| step.own.is_some() || step.share[0] <= 0.0) || new {
            layer.time = [BEGINS; 2];
        }
        layer.pace = pace;
        if layer.clip != most.clip {
            most.clip.clone_into(&mut layer.clip);
            most.clip.clone_into(&mut self.clip);
        }
    }

    /// Whether the clip that is set is one of a walk, and nobody has asked for another one since.
    pub(super) fn walks(&self) -> bool {
        self.top().is_some_and(|layer| !layer.steps.is_empty())
    }

    /// Whether the clip that is set doesn't loop and has come to its end.
    pub(super) fn is_over(&self) -> bool {
        self.top().is_some_and(|layer| layer.end != End::Ahead)
    }

    pub(super) fn bearing(&self) -> &Option<Bearing> {
        &self.bearing
    }

    pub(super) fn bearing_mut(&mut self) -> &mut Option<Bearing> {
        &mut self.bearing
    }

    pub(super) fn soft(&self) -> Option<&Softness> {
        self.soft.as_deref()
    }

    pub(super) fn soft_mut(&mut self) -> &mut Option<Box<Softness>> {
        &mut self.soft
    }

    /// Whether a clip of the model goes on now, and `None` if the pose is held. One at its end lies or sits there, and nobody
    /// knows whether it still breathes.
    pub(super) fn goes_on(&self, rig: &Rig) -> Option<bool> {
        let top = self.top().filter(|_| self.playing)?;
        let is_there = self.tries.is_some() || !top.steps.is_empty() || rig.clip(&top.clip).is_some();
        (is_there && (self.speed != 0.0 || !top.steps.is_empty())).then_some(top.end == End::Ahead)
    }

    /// The joints that a script aims with, and how much. A clip for a part of the model is meant as it is as well.
    pub(super) fn aims(&self, rig: &Rig, into: &mut Vec<(u32, f32)>) {
        into.clear();
        into.extend(self.limbs.aims());
        for part in &self.parts {
            let joint = rig.joints.iter().position(|joint| joint.name == part.bone);
            into.extend(joint.map(|joint| (joint as u32, smooth(part.share[0]))));
        }
    }

    /// Holds the pose it has.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Plays a clip on a bone and everything that hangs on it, over what the rest of the model does, such as a wave while
    /// walking. One that doesn't loop goes away by itself at its end.
    pub fn play_layer(&mut self, bone: &str, clip: &str, fade: f32, looping: bool) {
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        self.stop_layer(bone, fade);
        self.playing = true;
        let (bone, clip) = (bone.to_owned(), clip.to_owned());
        let share = if fade > 0.0 { [0.0; 2] } else { [1.0; 2] };
        self.parts.push(Part { bone, clip, looping, time: [0.0; 2], share, fade, leaves: false, end: End::Ahead });
        if self.parts.len() > MOST_PARTS {
            self.parts.remove(0);
        }
    }

    /// Ends what [`play_layer`](Self::play_layer) began on a bone, within so many seconds.
    pub fn stop_layer(&mut self, bone: &str, fade: f32) {
        for part in self.parts.iter_mut().filter(|part| part.bone == bone && !part.leaves) {
            (part.leaves, part.fade) = (true, if fade.is_finite() { fade.max(0.0) } else { 0.0 });
        }
    }

    /// Turns a bone beside what the clips do, about the axes of the model: X to its right, Y up. It stays like that until
    /// another turn, or [`release`](Self::release).
    pub fn rotate_bone(&mut self, bone: &str, by: Quat) {
        self.limbs.hold(bone, Aim::Turn(by), 1.0);
    }

    /// Turns a bone, such as a head, to a place in the world, as far as a neck can.
    pub fn look_at(&mut self, bone: &str, place: Vec3, share: f32) {
        self.limbs.hold(bone, Aim::Look(place), share);
    }

    /// Holds a bone, such as a hand, at a place in the world. The two bones above it bend for that, as far as they reach.
    pub fn ik_to(&mut self, bone: &str, place: Vec3, share: f32) {
        self.limbs.hold(bone, Aim::Reach(place), share);
    }

    /// Ends a turn, a look and a reach of a bone.
    pub fn release_bone(&mut self, bone: &str) {
        self.limbs.release(bone);
    }

    /// How far the clips went over the ground in the last tick, in the space of the model. Only with `root_motion`.
    pub fn root_motion_delta(&self) -> Vec3 {
        self.root_motion_delta
    }

    pub(super) fn limbs(&self) -> &Limbs {
        &self.limbs
    }

    pub(super) fn limbs_mut(&mut self) -> &mut Limbs {
        &mut self.limbs
    }

    pub(super) fn fall(&self) -> &Option<Fall> {
        &self.fall
    }

    pub(super) fn fall_mut(&mut self) -> &mut Option<Fall> {
        &mut self.fall
    }

    /// Seconds since the clip began. For one of a walk it is the time inside of it.
    pub fn time(&self) -> f32 {
        let Some(layer) = self.top() else { return 0.0 };
        match layer.steps.iter().find(|step| step.clip == layer.clip) {
            Some(step) => step.at(layer.time[0], 1.0),
            None => layer.time[0] as f32,
        }
    }

    pub fn set_time(&mut self, seconds: f32) {
        self.follow();
        // Who walks is where their feet are.
        if self.walks() {
            return;
        }
        if let (Some(layer), true) = (self.layers.last_mut(), seconds.is_finite()) {
            (layer.time, layer.end, layer.after) = ([f64::from(seconds); 2], End::Ahead, None);
        }
    }

    /// Shows a clip that the model doesn't have, over and over and instead of all others, until it gets `None`. It is for an
    /// editor that lets somebody look at a clip before the model takes it. [`set_time`](Self::set_time) says the moment.
    pub fn try_on(&mut self, clip: Option<Arc<Clip>>) {
        self.tries = clip;
    }

    /// The clips that came to their end in the last tick.
    fn finished(&self) -> impl Iterator<Item = &String> {
        let whole = self.top().filter(|layer| layer.end == End::Now).map(|layer| &layer.clip);
        whole.into_iter().chain(self.parts.iter().filter(|part| part.end == End::Now).map(|part| &part.clip))
    }

    /// Whether something that plays now still comes to an event with this name, so that nobody waits for one that can't come any
    /// more. `events` are those of the model, see [`Rigs3D::events`].
    pub fn comes_to(&self, name: &str, events: &[ClipEvent3D]) -> bool {
        let mut named = events.iter().filter(|event| event.name == name);
        named.any(|event| {
            let time = f64::from(event.time);
            // One that goes on over and over comes to all of its events.
            let whole = self.clip == event.clip
                && self.top().is_none_or(|top| {
                    let is_ahead = if self.speed < 0.0 { time <= top.time[0] } else { time >= top.time[0] };
                    self.looping || !top.steps.is_empty() || top.end == End::Ahead && is_ahead
                });
            whole || self.parts.iter().any(|part| {
                part.clip == event.clip && (part.looping && !part.leaves || part.end == End::Ahead && time >= part.time[0])
            })
        })
    }

    /// The events that the clip that is set and the clips on single bones came past in the last tick, the first one first. Of a
    /// walk it is the clip there is most of.
    fn passed<'a>(&self, events: &'a [ClipEvent3D], length: impl Fn(&str) -> Option<f32>) -> Vec<&'a ClipEvent3D> {
        let mut all: Vec<(f64, &ClipEvent3D)> = vec![];
        // `each` is how long a second is in the times, and `round` how long they take to come back to the same moment.
        let mut add = |clip: &str, times: [f64; 2], each: f64, round: Option<f64>, is_over: bool| {
            for event in events.iter().filter(|event| event.clip == clip) {
                all.extend(passes(f64::from(event.time) * each, times, round, is_over).map(|share| (share, event)));
            }
        };
        if let Some(top) = self.top().filter(|_| !events.is_empty()) {
            let round = |looping: bool, clip: &str| if looping { length(clip).map(f64::from) } else { None };
            match top.steps.iter().find(|step| step.clip == top.clip) {
                Some(step) => {
                    let (seconds, from, each) = (f64::from(step.seconds), f64::from(step.from), f64::from(step.each));
                    match step.own {
                        Some(own) => add(&step.clip, own, 1.0, Some(seconds), false),
                        None => add(&step.clip, top.time.map(|time| from + each * time), seconds.recip(), Some(1.0), false),
                    }
                }
                None => add(&top.clip, top.time, 1.0, round(top.looping, &top.clip), top.end == End::Now),
            }
            for part in &self.parts {
                add(&part.clip, part.time, 1.0, round(part.looping, &part.clip), part.end == End::Now);
            }
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.into_iter().map(|(_, event)| event).collect()
    }

    /// `blend_weight`, whatever a script wrote into it.
    fn wanted_blend(&self) -> f32 {
        if self.blend_weight.is_finite() && !self.blend.is_empty() { self.blend_weight.clamp(0.0, 1.0) } else { 0.0 }
    }

    fn layer(&self, share: f32, fade: f32) -> Layer {
        let (clip, speed, looping) = (self.clip.clone(), self.speed, self.looping);
        let (blend, blend_weight) = (self.blend.clone(), [self.wanted_blend(); 2]);
        let (time, share, end) = ([0.0; 2], [share; 2], End::Ahead);
        Layer { clip, speed, looping, time, share, fade, end, blend, blend_weight, after: None, steps: vec![], pace: 0.0 }
    }

    /// The layer of the clip that is set.
    fn top(&self) -> Option<&Layer> {
        self.layers.last().filter(|layer| layer.clip == self.clip)
    }

    /// Whoever sets another clip without [`play`](Self::play) gets it at once.
    fn follow(&mut self) {
        if self.top().is_none() {
            self.layers.clear();
            self.layers.push(self.layer(1.0, 0.0));
        }
        let blended = self.wanted_blend();
        if let Some(top) = self.layers.last_mut() {
            (top.speed, top.looping) = (self.speed, self.looping);
            if top.blend != self.blend {
                top.blend.clone_from(&self.blend);
                top.blend_weight = [blended; 2];
            }
        }
    }

    /// One tick. `length` gives that of a clip, once the model is there.
    pub(super) fn go_on(&mut self, seconds: f32, length: impl Fn(&str) -> Option<f32>) {
        let looped = self.top().is_some_and(|layer| layer.looping);
        self.follow();
        let (blended, last) = (self.wanted_blend(), self.layers.len() - 1);
        if let Some((before, time)) = self.layers[last].after.take()
            && let (Some(old), Some(new)) = (length(&before), length(&self.layers[last].clip))
            && old > 0.0
        {
            self.layers[last].time[0] = (time / f64::from(old)).rem_euclid(1.0) * f64::from(new);
        }
        for (number, layer) in self.layers.iter_mut().enumerate() {
            (layer.time[1], layer.share[1]) = (layer.time[0], layer.share[0]);
            layer.blend_weight[1] = layer.blend_weight[0];
            if number == last {
                layer.blend_weight[0] = blended;
            }
            if self.playing {
                layer.time[0] += f64::from(seconds) * f64::from(layer.speed) * layer.pace(&length);
                layer.walk_on(seconds);
                layer.share[0] = if layer.fade > 0.0 { (layer.share[0] + seconds / layer.fade).min(1.0) } else { 1.0 };
            }
        }
        if self.playing {
            self.parts.retain_mut(|part| part.go_on(seconds, length(&part.clip)));
        } else {
            self.parts.iter_mut().for_each(Part::hold);
        }
        if let Some(top) = self.layers.last_mut() {
            top.end = if top.end == End::Ahead { End::Ahead } else { End::Behind };
            let goes_on = top.looping || !top.steps.is_empty();
            let length = if goes_on { None } else { length(&top.clip).map(f64::from) };
            // Asked to stop looping, it plays the round it is in to the end.
            if let Some(length) = length.filter(|length| looped && *length > 0.0) {
                let rounds = (top.time[1] / length).floor() * length;
                top.time = top.time.map(|time| time - rounds);
            }
            if let Some(length) = length.filter(|_| self.playing && top.speed != 0.0) {
                let is_over =
                    if top.speed < 0.0 { top.time[0] <= 0.0 } else { top.speed > 0.0 && top.time[0] >= length };
                // There it stays, so that nothing has to be drawn anew for it.
                top.time[0] = top.time[0].clamp(0.0, length);
                top.end = match (is_over, top.end) {
                    (false, _) => End::Ahead,
                    (true, End::Ahead) => End::Now,
                    (true, _) => End::Behind,
                };
            }
        }
        // What was covered in the last tick too can't be seen between the two.
        if let Some(whole) = self.layers.iter().rposition(|layer| layer.share == [1.0; 2]) {
            self.layers.drain(..whole);
        }
    }

    /// Whether the next frame may show another pose than this one.
    pub fn is_moving(&self) -> bool {
        // Whatever the clips do under a limp figure, nobody sees it.
        if let Some(fall) = self.fall.as_ref().filter(|fall| fall.share == [1.0; 2]) {
            return fall.is_moving() || self.soft.as_ref().is_some_and(|soft| soft.is_moving());
        }
        let differs = |two: &[f32; 2]| two[0] != two[1];
        self.layers.iter().any(|l| l.time[0] != l.time[1] || differs(&l.share) || differs(&l.blend_weight) || l.changes())
            || self.bearing.as_ref().is_some_and(Bearing::is_moving)
            || self.soft.as_ref().is_some_and(|soft| soft.is_moving())
            || self.parts.iter().any(|part| part.time[0] != part.time[1] || differs(&part.share))
            || self.limbs.is_moving()
            || self.fall.as_ref().is_some_and(Fall::is_moving)
    }

    /// The pose, so far from the last tick to the next.
    pub fn pose(&self, rig: &Rig, alpha: f32, made: &mut Poses) {
        self.sways(rig, alpha, made);
        self.acts(rig, alpha, made);
        if self.soft.as_ref().is_some_and(|soft| soft.hang(alpha, &mut made.pose)) {
            rig.joints_into(&made.pose, &mut made.places);
        }
    }

    /// The animated and overridden weights, in the rig's shape-key order.
    pub(crate) fn shape_pose(&self, rig: &Rig, alpha: f32, overrides: Option<&ShapeOverrides3D>, into: &mut ShapePose) {
        let ShapePose { weights, layer, other, covered } = into;
        if rig.morphs.is_empty() {
            weights.clear();
            return;
        }

        if let Some(clip) = &self.tries {
            let time = self.top().map_or(0.0, |layer| between64(layer.time, alpha));
            rig.sample_shapes(Some(clip), inside(time, clip.seconds, true), weights);
        } else {
            let first;
            let layers = if self.top().is_some() {
                &self.layers[..]
            } else {
                first = self.layer(1.0, 0.0);
                std::slice::from_ref(&first)
            };
            for (number, own) in layers.iter().enumerate() {
                let target = if number == 0 { &mut *weights } else { &mut *layer };
                own.sample_shapes(rig, alpha, target, other);
                if number > 0 {
                    mix_shapes(weights, layer, smooth(between(own.share, alpha)));
                }
            }
            for part in &self.parts {
                let Some(top) = rig.joints.iter().position(|joint| joint.name == part.bone) else { continue };
                let Some(clip) = rig.clip(&part.clip) else { continue };
                rig.sample_shapes(Some(clip), inside(between64(part.time, alpha), clip.seconds, part.looping), layer);
                let share = smooth(between(part.share, alpha));
                covered.clear();
                for (at, joint) in rig.joints.iter().enumerate() {
                    let applies = at == top || joint.parent.is_some_and(|parent| covered[parent as usize]);
                    covered.push(applies);
                }
                for (index, target) in rig.morphs.iter().enumerate() {
                    if covered[target.node as usize] {
                        weights[index] = weights[index] * (1.0 - share) + layer[index] * share;
                    }
                }
            }
        }
        if let Some(overrides) = overrides {
            overrides.apply(rig, weights);
        }
    }

    /// What each bone does to the vertices of the mesh in the pose that is in `made`.
    pub fn bones(&self, rig: &Rig, alpha: f32, made: &Poses, bones: &mut Vec<Affine3A>) {
        rig.bones_into(&made.places, bones);
        if let Some(soft) = &self.soft {
            soft.give_way(rig, alpha, &made.places, bones);
        }
    }

    /// The clips with what a body does by itself, before anybody aims with it.
    pub(super) fn sways(&self, rig: &Rig, alpha: f32, made: &mut Poses) {
        self.clips(rig, alpha, made);
        rig.joints_into(&made.pose, &mut made.places);
        if let Some(soft) = &self.soft {
            soft.bend(rig, alpha, (&mut made.pose, &mut made.places), &mut made.covered);
        }
    }

    /// What it aims with, and how it lies or gets up, over the pose that is there.
    pub(super) fn acts(&self, rig: &Rig, alpha: f32, made: &mut Poses) {
        self.limbs.apply(rig, alpha, (&mut made.pose, &mut made.places), &mut made.covered);
        if let Some(up) = self.fall.as_ref().and_then(|fall| fall.up.as_ref())
            && let Some(clip) = rig.clip(&up.clip)
        {
            let Poses { pose, other, places, .. } = &mut *made;
            rig.sample(clip, inside(between64(up.time, alpha), clip.seconds, false), other);
            let place = up.place[1].toward(&up.place[0], alpha).matrix();
            for (_, own) in rig.joints.iter().zip(&mut *other).filter(|(joint, _)| joint.parent.is_none()) {
                *own = Placement::of(&(place * own.matrix()));
            }
            mix(pose, other, smooth(between(up.share, alpha)), |_| true);
            rig.joints_into(pose, places);
        }
        if let Some(fall) = self.fall.as_ref().filter(|fall| fall.pose.iter().all(|pose| pose.len() == made.pose.len())) {
            let share = smooth(between(fall.share, alpha));
            let Poses { pose, other, places, covered, .. } = &mut *made;
            let lowest = |places: &[Affine3A], end: &[u32]| {
                let heights = end.iter().filter_map(|joint| places.get(*joint as usize)).map(|place| place.translation.y);
                heights.fold(f32::MAX, f32::min)
            };
            let ends = fall.up.as_ref().map(|up| &up.ends).filter(|_| share > 0.0 && share < 1.0);
            let over = ends.map(|ends| ends.each_ref().map(|end| lowest(places, &end.joints)));
            other.clear();
            other.extend(fall.pose[0].iter().zip(&fall.pose[1]).map(|(now, before)| before.toward(now, alpha)));
            pose.iter_mut().zip(&*other).for_each(|(own, lies)| *own = own.toward(lies, share));
            let lies = ends.map(|ends| {
                rig.joints_into(other, places);
                ends.each_ref().map(|end| lowest(places, &end.joints))
            });
            rig.joints_into(pose, places);
            // Shoulders come up before the arms are below them, and a leg that lies turned out swings down on its way to the
            // other one. Hands and feet would go through the ground there, so none goes lower than in the two poses.
            if let (Some(ends), Some(over), Some(lies)) = (ends, over, lies) {
                for ((end, over), lies) in ends.iter().zip(over).zip(lies) {
                    let by = over.min(lies) - lowest(places, &end.joints);
                    if let Some(limb) = end.limb.as_ref().filter(|_| by > 0.0) {
                        limbs::lift(rig, (&mut *pose, &mut *places), covered, limb, by);
                    }
                }
            }
        }
    }

    /// The pose of some joints. What they hang on has to be among them, see [`Rig::carriers_of`]. Nobody may ask it for the
    /// others.
    pub(super) fn pose_some(&self, rig: &Rig, alpha: f32, made: &mut Poses, wanted: &[bool]) {
        if self.limbs.is_empty() && self.fall.is_none() && self.soft.is_none() {
            self.clips_some(rig, alpha, made, |joint| wanted.get(joint) == Some(&true));
        } else {
            self.pose(rig, alpha, made);
        }
    }

    /// The pose of the clips alone.
    pub(super) fn clips(&self, rig: &Rig, alpha: f32, made: &mut Poses) {
        self.clips_some(rig, alpha, made, |_| true);
    }

    /// The same for some joints.
    pub(super) fn clips_some(&self, rig: &Rig, alpha: f32, made: &mut Poses, wanted: impl Fn(usize) -> bool + Copy) {
        if let Some(clip) = &self.tries {
            let time = self.top().map_or(0.0, |layer| between64(layer.time, alpha));
            return rig.sample_some(clip, inside(time, clip.seconds, true), &mut made.pose, wanted);
        }
        let first;
        let layers = if self.top().is_some() {
            &self.layers[..]
        } else {
            first = self.layer(1.0, 0.0);
            std::slice::from_ref(&first)
        };
        let Poses { pose, other, third, covered, places } = made;
        for (number, layer) in layers.iter().enumerate() {
            let target = if number == 0 { &mut *pose } else { &mut *other };
            layer.sample(rig, alpha, self.root_motion, (target, third), wanted);
            if number > 0 {
                mix(pose, other, smooth(between(layer.share, alpha)), wanted);
            }
        }
        for part in &self.parts {
            let Some(top) = rig.joints.iter().position(|joint| joint.name == part.bone) else { continue };
            let Some(clip) = rig.clip(&part.clip) else { continue };
            rig.sample_some(clip, inside(between64(part.time, alpha), clip.seconds, part.looping), other, wanted);
            let share = smooth(between(part.share, alpha));
            covered.clear();
            for (at, joint) in rig.joints.iter().enumerate() {
                let is_covered = at == top || joint.parent.is_some_and(|parent| covered[parent as usize]);
                covered.push(is_covered);
                if is_covered && wanted(at) {
                    pose[at] = pose[at].toward(&other[at], share);
                }
            }
        }
        if let Some(bearing) = &self.bearing {
            bearing.apply(rig, alpha, (pose, places), covered);
        }
    }

    /// How far the clips went in this tick, mixed as their poses are.
    fn way(&self, rig: &Rig) -> Vec3 {
        let mut all = Vec3::ZERO;
        for (number, layer) in self.layers.iter().enumerate() {
            let way = layer.way(rig);
            all = if number == 0 { way } else { all.lerp(way, smooth(layer.share[0])) };
        }
        all
    }
}

fn mix_shapes(into: &mut [f32], other: &[f32], share: f32) {
    for (own, other) in into.iter_mut().zip(other) {
        *own = *own * (1.0 - share) + *other * share;
    }
}

impl Layer {
    fn sample_shapes(&self, rig: &Rig, alpha: f32, into: &mut Vec<f32>, other: &mut Vec<f32>) {
        let time = between64(self.time, alpha);
        if !self.steps.is_empty() {
            let mut whole = 0.0;
            for step in &self.steps {
                let share = between(step.share, alpha);
                let Some(clip) = rig.clip(&step.clip).filter(|_| share > 1.0e-3) else { continue };
                let target = if whole > 0.0 { &mut *other } else { &mut *into };
                rig.sample_shapes(Some(clip), step.at(time, alpha), target);
                if whole > 0.0 {
                    mix_shapes(into, other, share / (whole + share));
                }
                whole += share;
            }
            if whole <= 0.0 {
                rig.sample_shapes(None, 0.0, into);
            }
            return;
        }

        let clip = rig.clip(&self.clip);
        let at = clip.map_or(0.0, |clip| inside(time, clip.seconds, self.looping));
        rig.sample_shapes(clip, at, into);
        if let Some((blend, time)) = self.other(rig, clip, time) {
            rig.sample_shapes(Some(blend), inside(time, blend.seconds, self.looping), other);
            mix_shapes(into, other, between(self.blend_weight, alpha));
        }
    }

    /// One tick of the clips of a walk.
    fn walk_on(&mut self, seconds: f32) {
        let near = 1.0 - (-seconds / CHANGES).exp();
        self.steps.retain_mut(|step| {
            let is = step.share[0];
            let now = is + (step.goal - is) * near;
            step.share = [if (step.goal - now).abs() < 0.002 { step.goal } else { now }, is];
            if let Some([now, before]) = &mut step.own {
                *before = *now;
                *now += f64::from(seconds) * f64::from(self.speed);
            }
            step.goal > 0.0 || step.share != [0.0; 2]
        });
    }

    fn changes(&self) -> bool {
        self.steps.iter().any(|step| step.share[0] != step.share[1] || step.own.is_some_and(|own| own[0] != own[1]))
    }

    /// How much faster or slower the clip goes so that `blend` keeps step with it: a mix of the two takes as long as a mix
    /// of their lengths.
    fn pace(&self, length: impl Fn(&str) -> Option<f32>) -> f64 {
        if !self.steps.is_empty() {
            return f64::from(self.pace);
        }
        if self.blend_weight[0] <= 0.0 {
            return 1.0;
        }
        match (length(&self.clip), length(&self.blend)) {
            (Some(own), Some(other)) if own > 0.0 && other > 0.0 => {
                f64::from(own) / f64::from(own + (other - own) * self.blend_weight[0])
            }
            _ => 1.0,
        }
    }

    /// `blend` with its time, at a time of the clip.
    fn other<'a>(&self, rig: &'a Rig, clip: Option<&Clip>, time: f64) -> Option<(&'a Clip, f64)> {
        let other = rig.clip(&self.blend).filter(|_| self.blend_weight != [0.0; 2])?;
        let length = clip.map_or(other.seconds, |clip| clip.seconds);
        let rounds = if length > 0.0 { time / f64::from(length) } else { 0.0 };
        Some((other, rounds * f64::from(other.seconds)))
    }

    /// Into the first of the two poses. The other one is room.
    fn sample(
        &self,
        rig: &Rig,
        alpha: f32,
        stays: bool,
        (into, other): (&mut Pose, &mut Pose),
        wanted: impl Fn(usize) -> bool + Copy,
    ) {
        let time = between64(self.time, alpha);
        if !self.steps.is_empty() {
            return self.sample_steps(rig, (time, alpha), (into, other), wanted);
        }
        let one = |clip: &Clip, time: f64, into: &mut Pose| {
            let time = inside(time, clip.seconds, self.looping);
            rig.sample_some(clip, time, into, wanted);
            if stays {
                rig.stay(clip, time, into);
            }
        };
        let clip = rig.clip(&self.clip);
        match clip {
            Some(clip) => one(clip, time, into),
            None => {
                into.clear();
                into.extend(rig.joints.iter().map(|joint| joint.rest));
            }
        }
        if let Some((blend, time)) = self.other(rig, clip, time) {
            one(blend, time, other);
            mix(into, other, between(self.blend_weight, alpha), wanted);
        }
    }

    fn sample_steps(
        &self,
        rig: &Rig,
        (time, alpha): (f64, f32),
        (into, other): (&mut Pose, &mut Pose),
        wanted: impl Fn(usize) -> bool + Copy,
    ) {
        let mut whole = 0.0;
        for step in &self.steps {
            let share = between(step.share, alpha);
            let Some(clip) = rig.clip(&step.clip).filter(|_| share > 1.0e-3) else { continue };
            let (at, target) = (step.at(time, alpha), if whole > 0.0 { &mut *other } else { &mut *into });
            rig.sample_some(clip, at, target, wanted);
            if step.travels {
                rig.stay(clip, at, target);
            }
            if whole > 0.0 {
                mix(into, other, share / (whole + share), wanted);
            }
            whole += share;
        }
        if whole <= 0.0 {
            into.clear();
            into.extend(rig.joints.iter().map(|joint| joint.rest));
        }
    }

    fn way(&self, rig: &Rig) -> Vec3 {
        if !self.steps.is_empty() {
            return Vec3::ZERO;
        }
        let went = |clip: &Clip, [now, before]: [f64; 2]| {
            rig.travel(clip, now, self.looping) - rig.travel(clip, before, self.looping)
        };
        let clip = rig.clip(&self.clip);
        let own = clip.map_or(Vec3::ZERO, |clip| went(clip, self.time));
        let [now, before] = self.time.map(|time| self.other(rig, clip, time));
        match (now, before) {
            (Some((other, now)), Some((_, before))) => own.lerp(went(other, [now, before]), self.blend_weight[0]),
            _ => own,
        }
    }
}

impl Part {
    fn hold(&mut self) {
        (self.time[1], self.share[1]) = (self.time[0], self.share[0]);
        self.end = if self.end == End::Ahead { End::Ahead } else { End::Behind };
    }

    /// One tick. `false` once nothing of it is left.
    fn go_on(&mut self, seconds: f32, length: Option<f32>) -> bool {
        self.hold();
        self.time[0] += f64::from(seconds);
        if let Some(length) = length.filter(|_| !self.looping) {
            let left = f64::from(length) - self.time[0];
            // It goes while its last moments are played, so that nothing stands still in between.
            self.leaves |= left <= f64::from(self.fade);
            if left <= 0.0 {
                self.time[0] = f64::from(length);
                self.end = if self.end == End::Ahead { End::Now } else { End::Behind };
            }
        }
        let step = if self.fade > 0.0 { seconds / self.fade } else { 1.0 };
        self.share[0] = (self.share[0] + if self.leaves { -step } else { step }).clamp(0.0, 1.0);
        self.end == End::Now || !self.leaves || self.share != [0.0; 2]
    }
}

/// Mixes a pose into another: 0 leaves it, 1 takes its place.
fn mix(into: &mut Pose, other: &Pose, share: f32, wanted: impl Fn(usize) -> bool) {
    let both = into.iter_mut().zip(other).enumerate().filter(|(joint, _)| wanted(*joint));
    both.for_each(|(_, (into, other))| *into = into.toward(other, share));
}

fn between([now, before]: [f32; 2], alpha: f32) -> f32 {
    before + (now - before) * alpha
}

fn between64([now, before]: [f64; 2], alpha: f32) -> f64 {
    before + (now - before) * f64::from(alpha)
}

/// How much of a tick is gone when a clip comes past a moment. `None` if it doesn't, and at most once in a tick. What is right at
/// the end of a tick belongs to the next one, or to this one if it is the last.
fn passes(moment: f64, [now, before]: [f64; 2], round: Option<f64>, is_last: bool) -> Option<f64> {
    let goes = now - before;
    let far = (moment - before) * goes.signum();
    let far = round.filter(|round| *round > 0.0).map_or(far, |round| far.rem_euclid(round));
    let whole = goes.abs();
    // The remainder of whole rounds back is -0, which would stand before the 0 of another event at the same moment.
    (whole > 0.0 && far >= 0.0 && (far < whole || is_last && far <= whole)).then(|| far / whole + 0.0)
}

/// The time in a clip after so many seconds of playing.
fn inside(time: f64, seconds: f32, looping: bool) -> f32 {
    let length = f64::from(seconds);
    if looping && length > 0.0 { time.rem_euclid(length) as f32 } else { time.clamp(0.0, length) as f32 }
}

impl Component for Animator3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let mesh = ctx.get::<Mesh3D>();
        let rig = mesh.and_then(|mesh| ctx.resources.get::<Rigs3D>()?.get(&mesh.asset));
        self.go_on(dt, |clip| Some(rig?.clip(clip)?.seconds));
        if self.fall.as_mut().is_some_and(|fall| !fall.go_on(dt)) {
            self.fall = None;
        }
        self.root_motion_delta = rig.filter(|_| self.root_motion).map_or(Vec3::ZERO, |rig| self.way(rig));
        let events = mesh.zip(ctx.resources.get::<Rigs3D>()).map_or(&[][..], |(mesh, rigs)| rigs.events(&mesh.asset));
        let passed = self.passed(events, |clip| Some(rig?.clip(clip)?.seconds));
        let passed: Vec<_> = passed.into_iter().map(|event| (ctx.entity, event.name.clone())).collect();
        AnimationEvents3D::forget(ctx.resources, ctx.entity);
        if !passed.is_empty() {
            ctx.resources.get_or_default::<AnimationEvents3D>().0.extend(passed);
        }
        AnimationEnds3D::forget(ctx.resources, ctx.entity);
        for clip in self.finished() {
            ctx.resources.get_or_default::<AnimationEnds3D>().0.push((ctx.entity, clip.clone()));
        }
        if !self.limbs.is_empty() {
            limbs::ask(ctx, dt, false);
        }
        if soft_motion::SoftBodyMotion3D::is_enabled(ctx.resources) {
            let soft = ctx.get::<Mesh3D>().and_then(|mesh| ctx.resources.get::<Rigs3D>()?.soft(&mesh.asset));
            if soft.is_some_and(|soft| !soft.is_empty()) {
                soft_motion::ask(ctx);
            }
        } else if self.soft.is_some() {
            soft_motion::ask(ctx);
        }
    }
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if !active {
            AnimationEvents3D::forget(resources, owner);
            AnimationEnds3D::forget(resources, owner);
        }
    }
    /// Asked before a tick, about that tick.
    fn stays_as_it_is(&self) -> bool {
        self.top().is_some_and(|top| {
            let is_over = top.end == End::Behind && !self.looping && self.layers.len() == 1;
            let holds = !self.playing || self.speed == 0.0 && self.layers.len() == 1 || is_over;
            let is_told = (top.speed, top.looping) == (self.speed, self.looping)
                && (&top.blend, top.blend_weight[0]) == (&self.blend, self.wanted_blend())
                && top.end != End::Now;
            let is_alone =
                self.parts.is_empty() && self.limbs.is_empty() && self.fall.is_none() && self.root_motion_delta == Vec3::ZERO;
            holds && is_told && is_alone && !self.is_moving()
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::render3d::nanite::mesh3d::rig::{Between, Bone, Joint, Keys, Placement, Track};

    use super::*;

    /// One joint that goes along x by `speed` metres a second, for two seconds.
    fn rig() -> Rig {
        let clip = |name: &str, speed: f32| Clip {
            name: name.into(),
            seconds: 2.0,
            tracks: vec![(
                0,
                Track::Translation(Keys {
                    between: Between::Linear,
                    times: vec![0.0, 2.0],
                    values: vec![Vec3::ZERO, Vec3::X * speed * 2.0],
                }),
            )],
        };
        Rig {
            joints: vec![Joint { name: "hip".into(), parent: None, rest: Placement::IDENTITY }],
            bones: vec![Bone { joint: 0, bind: Affine3A::IDENTITY, low: Vec3::ZERO, high: Vec3::ONE }],
            clips: vec![clip("walk", 1.0), clip("run", 10.0)],
            ..Default::default()
        }
    }

    #[test]
    fn named_shape_keys_follow_blends_and_can_be_overridden() {
        use crate::render3d::nanite::mesh3d::morph::Binding;

        let mut rig = rig();
        rig.morphs.push(Binding { node: 0, source: "Smile".into(), name: "Smile".into(), weight: 0.25, reach: 0.02, room: None });
        rig.clips[0].tracks.push((0, Track::Morph {
            name: "Smile".into(),
            keys: Keys { between: Between::Linear, times: vec![0.0, 2.0], values: vec![0.0, 1.0] },
        }));
        let mut animator = Animator3D { blend: "run".into(), blend_weight: 0.5, ..Animator3D::new("walk") };
        animator.go_on(1.0, |clip| Some(rig.clip(clip)?.seconds));
        let mut shapes = ShapePose::default();
        let mut overrides = ShapeOverrides3D::default();
        animator.shape_pose(&rig, 1.0, Some(&overrides), &mut shapes);
        assert_eq!(shapes.weights, [0.375]);

        let unknown = overrides.set(&rig, "Missing Lid", Some(1.0)).unwrap_err();
        assert!(unknown.contains("Missing Lid"));
        assert!(overrides.is_empty());
        overrides.set(&rig, "Smile", Some(-0.5)).unwrap();
        animator.shape_pose(&rig, 1.0, Some(&overrides), &mut shapes);
        assert_eq!(shapes.weights, [-0.5]);

        overrides.set(&rig, "Smile", None).unwrap();
        animator.shape_pose(&rig, 1.0, Some(&overrides), &mut shapes);
        assert_eq!(shapes.weights, [0.375]);
        rig.morphs.clear();
        animator.shape_pose(&rig, 1.0, Some(&overrides), &mut shapes);
        assert!(shapes.weights.is_empty());
    }

    fn x(animator: &Animator3D, alpha: f32) -> f32 {
        let mut made = Poses::default();
        animator.pose(&rig(), alpha, &mut made);
        made.pose[0].translation.x
    }

    fn go_on(animator: &mut Animator3D, seconds: f32) {
        animator.go_on(seconds, |clip| Some(rig().clip(clip)?.seconds));
    }

    #[test]
    fn a_clip_goes_on_between_the_ticks_and_starts_anew() {
        let mut animator = Animator3D { clip: "walk".into(), ..Default::default() };
        // Before the first tick, as in an editor.
        assert_eq!(x(&animator, 0.5), 0.0);
        go_on(&mut animator, 0.5);
        assert_eq!([x(&animator, 0.0), x(&animator, 0.5), x(&animator, 1.0)], [0.0, 0.25, 0.5]);
        (0..4).for_each(|_| go_on(&mut animator, 0.5));
        assert_eq!(x(&animator, 1.0), 0.5);
        animator.looping = false;
        (0..4).for_each(|_| go_on(&mut animator, 0.5));
        assert_eq!(x(&animator, 1.0), 2.0);
        animator.stop();
        go_on(&mut animator, 0.5);
        assert!(!animator.is_moving() && animator.stays_as_it_is());
        // Held in its second round, it stays in the pose it has when it shall not loop any more.
        let mut held = Animator3D::new("walk");
        (0..5).for_each(|_| go_on(&mut held, 0.5));
        held.stop();
        go_on(&mut held, 0.5);
        held.looping = false;
        assert!(!held.stays_as_it_is());
        go_on(&mut held, 0.5);
        assert_eq!(x(&held, 1.0), 0.5);
        assert!(held.stays_as_it_is());
        held.playing = true;
        assert!(!held.stays_as_it_is(), "it goes on in the next tick");
        assert_eq!(Animator3D { clip: "swim".into(), ..Default::default() }.time(), 0.0);
        assert_eq!(x(&Animator3D { clip: "swim".into(), ..Default::default() }, 1.0), 0.0);
    }

    #[test]
    fn a_clip_that_is_tried_on_is_seen_instead_of_all_others() {
        let mut animator = Animator3D::new("walk");
        animator.set_time(0.5);
        let mut other = rig().clips[1].clone();
        other.name = "from another file".into();
        animator.try_on(Some(Arc::new(other)));
        assert_eq!(x(&animator, 1.0), 5.0);
        // It goes round, and it needs no clip of the model.
        animator.clip.clear();
        animator.set_time(2.5);
        assert_eq!(x(&animator, 1.0), 5.0);
        animator.clip = "walk".into();
        animator.set_time(0.5);
        animator.try_on(None);
        assert_eq!(x(&animator, 1.0), 0.5);
    }

    #[test]
    fn a_fade_never_jumps_and_ends_with_the_new_clip_alone() {
        let mut animator = Animator3D { clip: "walk".into(), ..Default::default() };
        go_on(&mut animator, 0.25);
        let seen = [0.0, 0.5, 1.0].map(|alpha| x(&animator, alpha));
        animator.play("run", 0.5);
        assert_eq!([0.0, 0.5, 1.0].map(|alpha| x(&animator, alpha)), seen);
        go_on(&mut animator, 0.25);
        assert_eq!((x(&animator, 0.0), x(&animator, 1.0)), (0.25, 0.5 + (2.5 - 0.5) * 0.5));
        // Another one in the middle of it goes on from what is seen.
        let seen = [0.0, 0.5, 1.0].map(|alpha| x(&animator, alpha));
        animator.play("walk", 1.0);
        assert_eq!([0.0, 0.5, 1.0].map(|alpha| x(&animator, alpha)), seen);
        (0..6).for_each(|_| go_on(&mut animator, 0.25));
        assert_eq!((animator.layers.len(), x(&animator, 1.0)), (1, 1.5));
        // Without a fade it is there at once.
        animator.clip = "run".into();
        go_on(&mut animator, 0.25);
        assert_eq!((animator.layers.len(), x(&animator, 1.0)), (1, 2.5));
    }

    /// `run` takes a second here, and `walk` two.
    #[test]
    fn a_blend_keeps_step() {
        let mut rig = rig();
        rig.clips[1].seconds = 1.0;
        let Track::Translation(keys) = &mut rig.clips[1].tracks[0].1 else { unreachable!() };
        keys.times[1] = 1.0;
        let go_on = |animator: &mut Animator3D, seconds| {
            animator.go_on(seconds, |clip| Some(rig.clip(clip)?.seconds));
        };
        let x = |animator: &Animator3D| {
            let mut made = Poses::default();
            animator.pose(&rig, 1.0, &mut made);
            made.pose[0].translation.x
        };
        let mut animator = Animator3D { blend: "run".into(), blend_weight: 0.5, ..Animator3D::new("walk") };
        // Half of each takes one and a half seconds, so this is a third of the way through both.
        go_on(&mut animator, 0.5);
        assert!((animator.time() - 2.0 / 3.0).abs() < 1e-5, "{}", animator.time());
        assert!((x(&animator) - (2.0 / 3.0 + 20.0 / 3.0) / 2.0).abs() < 1e-4, "{}", x(&animator));
        // Its share alone is a new pose.
        animator.speed = 0.0;
        go_on(&mut animator, 0.5);
        assert!(!animator.is_moving() && animator.stays_as_it_is());
        animator.blend_weight = 1.0;
        assert!(!animator.stays_as_it_is());
        go_on(&mut animator, 0.5);
        assert!(animator.is_moving() && (x(&animator) - 20.0 / 3.0).abs() < 1e-4);
        // From a third of the walk to a third of the run.
        let mut other = Animator3D::new("walk");
        other.set_time(2.0 / 3.0);
        for fade in [0.0, 0.25] {
            let mut other = other.clone();
            other.play_in_step("run", fade);
            go_on(&mut other, 0.25);
            assert!((other.time() - 1.0 / 3.0 - 0.25).abs() < 1e-5, "{}", other.time());
        }
        // Another clip begins alone.
        animator.play("run", 0.0);
        assert_eq!((animator.blend.as_str(), animator.blend_weight), ("", 0.0));
        // One that isn't in the file does nothing.
        let mut animator = Animator3D { blend: "swim".into(), blend_weight: 0.5, ..Animator3D::new("walk") };
        go_on(&mut animator, 0.5);
        assert_eq!((animator.time(), x(&animator)), (0.5, 0.5));
    }

    #[test]
    fn a_part_moves_alone_and_goes_at_its_end() {
        let mut rig = rig();
        let rest = Placement { translation: Vec3::Y, ..Placement::IDENTITY };
        rig.joints.push(Joint { name: "arm".into(), parent: Some(0), rest });
        rig.joints.push(Joint { name: "leg".into(), parent: Some(0), rest });
        let mut wave = rig.clips[0].clone();
        wave.name = "wave".into();
        wave.tracks = (0..3).map(|joint| (joint, wave.tracks[0].1.clone())).collect();
        rig.clips.push(wave);
        let mut animator = Animator3D::new("walk");
        let mut made = Poses::default();
        let mut tick = |animator: &mut Animator3D| {
            animator.go_on(0.25, |clip| Some(rig.clip(clip)?.seconds));
            animator.pose(&rig, 1.0, &mut made);
            [0, 1, 2].map(|joint| made.pose[joint].translation)
        };
        tick(&mut animator);
        animator.play_layer("arm", "wave", 0.25, false);
        assert_eq!(tick(&mut animator), [Vec3::X * 0.5, Vec3::X * 0.25, Vec3::Y]);
        assert_eq!(tick(&mut animator), [Vec3::X * 0.75, Vec3::X * 0.5, Vec3::Y], "it began later than the walk");
        let mut ends = vec![];
        for number in 0..8 {
            tick(&mut animator);
            ends.extend(animator.finished().map(|clip| (number, clip.clone())));
        }
        assert_eq!(ends, [(5, "wave".to_owned())]);
        assert!(animator.parts.is_empty());
        assert_eq!(tick(&mut animator)[1], Vec3::Y);
        // One that loops stays until it is told.
        animator.play_layer("arm", "wave", 0.0, true);
        (0..20).for_each(|_| drop(tick(&mut animator)));
        assert_eq!(animator.parts.len(), 1);
        animator.stop_layer("arm", 0.5);
        (0..4).for_each(|_| drop(tick(&mut animator)));
        assert!(animator.parts.is_empty());
    }

    #[test]
    fn some_joints_are_where_they_are_with_all_the_others() {
        let mut rig = rig();
        let rest = Placement { translation: Vec3::Y, ..Placement::IDENTITY };
        let joint = |(name, parent): (&str, u32)| Joint { name: name.into(), parent: Some(parent), rest };
        rig.joints.extend([("arm", 0), ("hand", 1), ("leg", 0), ("foot", 3)].map(joint));
        for (clip, speed) in rig.clips.iter_mut().zip([1.0, 3.0]) {
            let turns = |joint: u32| {
                let to = Quat::from_rotation_z(speed + joint as f32 * 0.1);
                Track::Rotation(Keys { between: Between::Linear, times: vec![0.0, 2.0], values: vec![Quat::IDENTITY, to] })
            };
            clip.tracks.extend((0..5).map(|joint| (joint, turns(joint))));
        }
        let hand = rig.carriers_of([2]);
        assert_eq!(hand, [true, true, true, false, false]);
        assert_eq!(rig.carriers_of([1, 4, 9]), [true, true, false, true, true]);
        let mut animator = Animator3D { blend: "run".into(), blend_weight: 0.4, root_motion: true, ..Animator3D::new("walk") };
        animator.go_on(0.3, |clip| Some(rig.clip(clip)?.seconds));
        animator.play("run", 0.5);
        animator.play_layer("arm", "walk", 0.25, true);
        for _ in 0..3 {
            animator.go_on(0.1, |clip| Some(rig.clip(clip)?.seconds));
            let [mut all, mut some] = [Poses::default(), Poses::default()];
            animator.pose(&rig, 0.7, &mut all);
            animator.pose_some(&rig, 0.7, &mut some, &hand);
            assert_eq!(all.pose[..3], some.pose[..3]);
            assert!(all.places == rig.joints_of(&all.pose));
            assert!(some.pose[4] == rest && all.pose[4] != rest, "nobody has asked for the foot");
        }
    }

    #[test]
    fn a_clip_that_walks_away_says_how_far() {
        let mut animator = Animator3D { root_motion: true, ..Animator3D::new("walk") };
        for _ in 0..9 {
            go_on(&mut animator, 0.25);
            assert!(animator.way(&rig()).distance(Vec3::X * 0.25) < 1e-5);
            assert_eq!(x(&animator, 1.0), 0.0);
        }
    }

    #[test]
    fn a_clip_that_does_not_loop_finishes_once() {
        let mut animator = Animator3D::default();
        let ends = |animator: &mut Animator3D, ticks: usize| -> Vec<bool> {
            let tick = |_| {
                go_on(animator, 0.75);
                animator.finished().next().is_some()
            };
            (0..ticks).map(tick).collect()
        };
        animator.play("walk", 0.0);
        assert_eq!(ends(&mut animator, 6), [false; 6], "one that loops has no end");
        // 4.5 s, so half a second of its third round, which it now plays to the end.
        animator.looping = false;
        assert_eq!(ends(&mut animator, 4), [false, true, false, false]);
        assert_eq!((animator.time(), x(&animator, 1.0), animator.is_moving()), (2.0, 2.0, false));
        animator.play("run", 0.5);
        assert_eq!(ends(&mut animator, 4), [false, false, true, false]);
        // Backwards, from where it is.
        animator.speed = -2.0;
        assert_eq!(ends(&mut animator, 3), [false, true, false]);
        assert_eq!(x(&animator, 1.0), 0.0);
        // Held just before its end, it isn't there yet.
        animator.speed = 1.0;
        animator.play("walk", 0.0);
        assert_eq!(ends(&mut animator, 2), [false, false]);
        animator.stop();
        assert_eq!(ends(&mut animator, 2), [false, false]);
        animator.playing = true;
        assert_eq!(ends(&mut animator, 2), [true, false]);
        // Nobody knows how long a clip is before the model is there.
        animator.play("walk", 0.0);
        (0..5).for_each(|_| animator.go_on(1.0, |_| None));
        assert!(animator.finished().next().is_none());
        assert_eq!(ends(&mut animator, 2), [true, false]);
    }

    /// The names of what is passed in each tick of a quarter of a second.
    fn hears(animator: &mut Animator3D, ticks: usize) -> Vec<String> {
        let event = |(clip, name, time): (&str, &str, f32)| ClipEvent3D { clip: clip.into(), name: name.into(), time };
        let of_walk = [("walk", "ends", 2.0), ("walk", "begins", 0.0), ("walk", "b", 0.7), ("walk", "a", 0.6)];
        let events: Vec<_> = of_walk.into_iter().chain([("run", "fast", 1.0)]).map(event).collect();
        let mut tick = || {
            go_on(animator, 0.25);
            let passed = animator.passed(&events, |clip| rig().clip(clip).map(|clip| clip.seconds));
            passed.iter().map(|event| event.name.as_str()).collect::<Vec<_>>().join(" ")
        };
        (0..ticks).map(|_| tick()).collect()
    }

    #[test]
    fn an_event_is_told_each_time_a_clip_comes_past_it() {
        let mut animator = Animator3D { looping: false, ..Animator3D::new("walk") };
        assert_eq!(hears(&mut animator, 10), ["begins", "", "a b", "", "", "", "", "ends", "", ""]);
        // In a loop the end is the beginning.
        let mut animator = Animator3D::new("walk");
        let round = ["ends begins", "", "a b", "", "", "", "", ""];
        assert_eq!(hears(&mut animator, 16), [round, round].concat());
        // Backwards, with the first one last.
        animator.speed = -1.0;
        assert_eq!(hears(&mut animator, 8), ["ends begins", "", "", "", "", "b a", "", ""]);
        // Held, nothing passes, and whatever is jumped over isn't told.
        animator.playing = false;
        assert_eq!(hears(&mut animator, 3), ["", "", ""]);
        (animator.playing, animator.speed) = (true, 1.0);
        animator.set_time(0.65);
        assert_eq!(hears(&mut animator, 2), ["b", ""]);
        // Of the one that fades out nobody hears.
        animator.set_time(0.5);
        animator.play("run", 1.0);
        assert_eq!(hears(&mut animator, 5), ["", "", "", "", "fast"]);
        // A clip on a bone has its own.
        let mut animator = Animator3D { looping: false, ..Animator3D::new("run") };
        animator.set_time(1.75);
        assert_eq!(hears(&mut animator, 2), ["", ""]);
        animator.play_layer("hip", "walk", 0.0, false);
        assert_eq!(hears(&mut animator, 4), ["begins", "", "a b", ""]);
    }

    #[test]
    fn nobody_waits_for_an_event_that_can_not_come() {
        let events = [("walk", "a", 0.6), ("run", "fast", 1.0)];
        let events = events.map(|(clip, name, time)| ClipEvent3D { clip: clip.into(), name: name.into(), time });
        let mut animator = Animator3D { looping: false, ..Animator3D::new("walk") };
        let comes = |animator: &Animator3D| ["a", "fast", "none"].map(|name| animator.comes_to(name, &events));
        assert_eq!(comes(&animator), [true, false, false], "before its first tick");
        go_on(&mut animator, 0.5);
        assert_eq!(comes(&animator), [true, false, false]);
        go_on(&mut animator, 0.25);
        assert_eq!(comes(&animator), [false; 3], "it is past it");
        animator.speed = -1.0;
        assert_eq!(comes(&animator), [true, false, false], "on its way back");
        (animator.speed, animator.looping) = (1.0, true);
        assert_eq!(comes(&animator), [true, false, false], "in the next round");
        animator.play("run", 0.5);
        assert_eq!(comes(&animator), [false, true, false], "another one has taken over");
        animator.play_layer("hip", "walk", 0.0, false);
        assert_eq!(comes(&animator), [true, true, false]);
        go_on(&mut animator, 0.75);
        assert_eq!(comes(&animator), [false, true, false]);
    }

    #[test]
    fn a_walk_tells_the_events_of_its_strongest_clip() {
        let stride = |clip, seconds, from, each, share| Stride { clip, seconds, from, each, travels: true, steps: true, share };
        // Two rounds are in the clip for walking, which goes one a second, and it begins at a quarter.
        let mut animator = Animator3D::default();
        let mut all = vec![];
        for _ in 0..8 {
            animator.walk(&[stride("walk", 2.0, 0.25, 0.5, 0.8), stride("run", 2.0, 0.0, 1.0, 0.2)], 1.0, 0.0);
            all.append(&mut hears(&mut animator, 1));
        }
        let told = |name: &str| all.iter().filter(|names| names.split(' ').any(|other| other == name)).count();
        assert_eq!(["begins", "a", "b", "fast"].map(told), [1, 1, 1, 0], "{all:?}");
    }

    #[test]
    fn a_world_lists_events_for_one_tick() {
        let (mut world, asset) = (World::new(), AssetPath::new("hero.glb"));
        let hero = world.spawn("hero");
        world.set_spatial(hero, crate::scene::Spatial::D3(Default::default()));
        world.add(hero, Animator3D { clip: "walk".into(), looping: false, ..Default::default() });
        world.add(hero, Mesh3D { asset: asset.clone(), ..Default::default() });
        provide_rig(&mut world, &asset, Some(&Arc::new(rig())));
        provide_events(&mut world, &asset, &[ClipEvent3D { clip: "walk".into(), name: "ends".into(), time: 2.0 }].into());
        let told = |world: &World| world.resources.get::<AnimationEvents3D>().map_or(0, |events| events.0.len());
        let all: Vec<_> = (0..5).map(|_| (world.fixed_update(0.75), told(&world)).1).collect();
        assert_eq!(all, [0, 0, 1, 0, 0]);
        provide_events(&mut world, &asset, &[].into());
        assert!(world.resources.get::<Rigs3D>().unwrap().events(&asset).is_empty());
    }

    #[test]
    fn a_world_lists_an_end_for_one_tick_and_again_after_going_back() {
        let mut codecs = crate::scene::SnapshotCodecs::default();
        crate::components3d::register_snapshot_codecs(&mut codecs).unwrap();
        let (mut world, asset) = (World::new(), AssetPath::new("hero.glb"));
        let hero = |world: &mut World, looping| {
            let id = world.spawn("hero");
            world.set_spatial(id, crate::scene::Spatial::D3(Default::default()));
            world.add(id, Animator3D { clip: "walk".into(), looping, ..Default::default() });
            world.add(id, Mesh3D { asset: AssetPath::new("hero.glb"), ..Default::default() });
            id
        };
        let [once, _, other] = [false, true, false].map(|looping| hero(&mut world, looping));
        provide_rig(&mut world, &asset, Some(&Arc::new(rig())));
        let tick = |world: &mut World| {
            world.fixed_update(0.75);
            world.resources.get::<AnimationEnds3D>().map_or(vec![], |ends| ends.0.clone())
        };
        assert!(tick(&mut world).is_empty() && tick(&mut world).is_empty());
        let before = world.snapshot(&codecs).unwrap();
        let wanted = [once, other].map(|id| (id, "walk".to_string()));
        assert_eq!(tick(&mut world), wanted);
        world.restore(&before, &codecs).unwrap();
        assert_eq!(tick(&mut world), wanted, "at the same tick again");
        world.destroy(other);
        assert_eq!(world.resources.get::<AnimationEnds3D>().unwrap().0, wanted[..1]);
        assert!(tick(&mut world).is_empty());
    }

    /// An animator that rests isn't asked in a tick, so it can't take back an end that was undone.
    #[test]
    fn an_end_that_was_undone_is_not_told() {
        let mut codecs = crate::scene::SnapshotCodecs::default();
        crate::components3d::register_snapshot_codecs(&mut codecs).unwrap();
        let (mut world, asset) = (World::new(), AssetPath::new("hero.glb"));
        let hero = world.spawn("hero");
        world.set_spatial(hero, crate::scene::Spatial::D3(Default::default()));
        world.add(hero, Animator3D { clip: "walk".into(), looping: false, ..Default::default() });
        world.add(hero, Mesh3D { asset: asset.clone(), ..Default::default() });
        provide_rig(&mut world, &asset, Some(&Arc::new(rig())));
        let play = |world: &mut World, on| world.get_mut::<Animator3D>(hero).unwrap().playing = on;
        let told = |world: &World| world.resources.get::<AnimationEnds3D>().is_some_and(|ends| !ends.0.is_empty());
        world.fixed_update(0.75);
        play(&mut world, false);
        (0..3).for_each(|_| world.fixed_update(0.75));
        let resting = world.snapshot(&codecs).unwrap();
        play(&mut world, true);
        world.fixed_update(0.75);
        world.fixed_update(0.75);
        assert!(told(&world), "it never came to its end");
        world.restore(&resting, &codecs).unwrap();
        assert!(!told(&world));
        world.fixed_update(0.75);
        assert!(!told(&world));
    }
}
