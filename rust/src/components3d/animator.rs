//! Moves the bones of the [`NaniteMesh3D`](super::NaniteMesh3D) beside it by the clips of its model.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::assets3d::AssetPath;
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, mix};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::{NaniteMesh3D, place};

/// More clips than this are never mixed. The oldest go first.
const MOST_LAYERS: usize = 4;

/// The bones and clips of the models that are there, for whatever has to know of them in a tick.
#[derive(Default)]
pub struct Rigs3D {
    models: HashMap<AssetPath, Arc<Rig>>,
}

impl Rigs3D {
    /// `None` as long as nobody has provided the model, and for one that has no bones.
    pub fn get(&self, asset: &AssetPath) -> Option<&Arc<Rig>> {
        self.models.get(asset)
    }
}

/// Lets every [`Animator3D`] beside a [`NaniteMesh3D`] of `asset` know how long its clips are, from the next tick on. Call
/// it once a mesh is cooked, and again when it is cooked anew.
pub fn provide_rig(world: &mut World, asset: &AssetPath, rig: Option<&Arc<Rig>>) {
    let rigs = world.resources.get_or_default::<Rigs3D>();
    match rig {
        Some(rig) => drop(rigs.models.insert(asset.clone(), rig.clone())),
        None => drop(rigs.models.remove(asset)),
    }
}

/// The clips that came to their end in the last tick, with the entity of their animator. One that loops has no end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnimationEnds3D(pub Vec<(EntityId, String)>);

impl AnimationEnds3D {
    /// Each animator takes back what it said, so that this holds whoever counts the ticks.
    fn forget(resources: &mut Resources, owner: EntityId) {
        if let Some(ends) = resources.get_mut::<Self>().filter(|ends| !ends.0.is_empty()) {
            ends.0.retain(|(entity, _)| *entity != owner);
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
    /// What is played, the newest last. Each covers those before it more and more.
    layers: Vec<Layer>,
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
        Self { clip: String::new(), speed: 1.0, looping: true, playing: true, layers: vec![] }
    }
}

impl Animator3D {
    /// Plays a clip over and over from the start.
    pub fn new(clip: &str) -> Self {
        Self { clip: clip.into(), ..Self::default() }
    }

    /// Starts a clip from its beginning and lets it take over from what was played, within so many seconds.
    pub fn play(&mut self, clip: &str, fade: f32) {
        self.follow();
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        if fade == 0.0 {
            self.layers.clear();
        }
        self.clip.clear();
        self.clip.push_str(clip);
        self.playing = true;
        let share = if self.layers.is_empty() { 1.0 } else { 0.0 };
        self.layers.push(self.layer(share, fade));
        if self.layers.len() > MOST_LAYERS {
            self.layers.remove(0);
        }
    }

    /// Holds the pose it has.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Seconds since the clip began.
    pub fn time(&self) -> f32 {
        self.top().map_or(0.0, |layer| layer.time[0] as f32)
    }

    pub fn set_time(&mut self, seconds: f32) {
        self.follow();
        if let (Some(layer), true) = (self.layers.last_mut(), seconds.is_finite()) {
            (layer.time, layer.end) = ([f64::from(seconds); 2], End::Ahead);
        }
    }

    fn has_finished(&self) -> bool {
        self.top().is_some_and(|layer| layer.end == End::Now)
    }

    fn layer(&self, share: f32, fade: f32) -> Layer {
        let (clip, speed, looping) = (self.clip.clone(), self.speed, self.looping);
        Layer { clip, speed, looping, time: [0.0; 2], share: [share; 2], fade, end: End::Ahead }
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
        if let Some(top) = self.layers.last_mut() {
            (top.speed, top.looping) = (self.speed, self.looping);
        }
    }

    /// One tick. `length` gives that of a clip, once the model is there.
    fn go_on(&mut self, seconds: f32, length: impl Fn(&str) -> Option<f32>) {
        let looped = self.top().is_some_and(|layer| layer.looping);
        self.follow();
        for layer in &mut self.layers {
            (layer.time[1], layer.share[1]) = (layer.time[0], layer.share[0]);
            if self.playing {
                layer.time[0] += f64::from(seconds) * f64::from(layer.speed);
                layer.share[0] = if layer.fade > 0.0 { (layer.share[0] + seconds / layer.fade).min(1.0) } else { 1.0 };
            }
        }
        if let Some(top) = self.layers.last_mut() {
            top.end = if top.end == End::Ahead { End::Ahead } else { End::Behind };
            let length = if top.looping { None } else { length(&top.clip).map(f64::from) };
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
        self.layers.iter().any(|layer| layer.time[0] != layer.time[1] || layer.share[0] != layer.share[1])
    }

    /// The pose, so far from the last tick to the next. `other` is there to be used again.
    pub fn pose(&self, rig: &Rig, alpha: f32, into: &mut Pose, other: &mut Pose) {
        let first = self.layer(1.0, 0.0);
        let layers = if self.top().is_some() { &self.layers[..] } else { std::slice::from_ref(&first) };
        for (number, layer) in layers.iter().enumerate() {
            let target = if number == 0 { &mut *into } else { &mut *other };
            match rig.clip(&layer.clip) {
                Some(clip) => {
                    let [now, before] = layer.time;
                    rig.sample(
                        clip,
                        inside(before + (now - before) * f64::from(alpha), clip.seconds, layer.looping),
                        target,
                    );
                }
                None => {
                    target.clear();
                    target.extend(rig.joints.iter().map(|joint| joint.rest));
                }
            }
            if number > 0 {
                let [now, before] = layer.share;
                let share = (before + (now - before) * alpha).clamp(0.0, 1.0);
                // Slow at both ends, so that nothing jerks.
                mix(into, other, share * share * (3.0 - 2.0 * share));
            }
        }
    }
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
        let mesh = ctx.get::<NaniteMesh3D>();
        let rig = mesh.and_then(|mesh| ctx.resources.get::<Rigs3D>()?.get(&mesh.asset));
        self.go_on(dt, |clip| Some(rig?.clip(clip)?.seconds));
        AnimationEnds3D::forget(ctx.resources, ctx.entity);
        if self.has_finished() {
            ctx.resources.get_or_default::<AnimationEnds3D>().0.push((ctx.entity, self.clip.clone()));
        }
    }
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if !active {
            AnimationEnds3D::forget(resources, owner);
        }
    }
    /// Asked before a tick, about that tick.
    fn stays_as_it_is(&self) -> bool {
        self.top().is_some_and(|top| {
            let is_over = top.end == End::Behind && !self.looping && self.layers.len() == 1;
            let holds = !self.playing || self.speed == 0.0 && self.layers.len() == 1 || is_over;
            let is_told = (top.speed, top.looping) == (self.speed, self.looping) && top.end != End::Now;
            holds && is_told && !self.is_moving()
        })
    }
}

#[cfg(test)]
mod tests {
    use glam::{Affine3A, Vec3};

    use crate::render3d::nanite::mesh3d::rig::{Between, Bone, Clip, Joint, Keys, Placement, Track};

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
        }
    }

    fn x(animator: &Animator3D, alpha: f32) -> f32 {
        let (mut pose, mut other) = (vec![], vec![]);
        animator.pose(&rig(), alpha, &mut pose, &mut other);
        pose[0].translation.x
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

    #[test]
    fn a_clip_that_does_not_loop_finishes_once() {
        let mut animator = Animator3D::default();
        let ends = |animator: &mut Animator3D, ticks: usize| -> Vec<bool> {
            let tick = |_| {
                go_on(animator, 0.75);
                animator.has_finished()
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
        assert!(!animator.has_finished());
        assert_eq!(ends(&mut animator, 2), [true, false]);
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
            world.add(id, NaniteMesh3D { asset: AssetPath::new("hero.glb"), ..Default::default() });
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
}
