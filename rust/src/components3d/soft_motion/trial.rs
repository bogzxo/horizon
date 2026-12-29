//! One figure stands, walks, runs, stops, turns and jumps, over and over, for an editor in which somebody tunes how its body moves.
//! It stays where it stands. The body feels the way that it would have gone.

use std::f32::consts::{PI, TAU};

use glam::{Affine3A, Quat, Vec3};

use super::{Asked, SoftMotion3D, settle};
use crate::components3d::locomotion::usual_clips;
use crate::components3d::{Animator3D, Mesh3D, Poses, Rigs3D};
use crate::physics3d::CharacterState3D;
use crate::render3d::nanite::mesh3d::rig::{Rig, turn_of};
use crate::scene::{EntityId, Spatial, Transform3D, World};

const TICK: f32 = 1.0 / 60.0;
/// Metres a second of the walk and of the run, about those at which people were measured.
const WALKS: f32 = 1.4;
const RUNS: f32 = 3.0;
/// How quickly it gets faster and slower, as [`Locomotion3D`](crate::components3d::Locomotion3D) does.
const HASTE: f32 = 10.0;
/// Radians a second of the turn.
const TURNS: f32 = TAU;
/// Metres a second at which it leaves the ground.
const JUMPS: f32 = 3.2;
const GRAVITY: f32 = 9.81;
/// More seconds than that nobody waited for. The window was away.
const MOST: f32 = 0.1;

/// What a figure does in a [`MotionTrial3D`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrialPart3D {
    #[default]
    Idle,
    Walk,
    Run,
    Stop,
    Turn,
    Jump,
    Landing,
}

impl TrialPart3D {
    pub const ALL: [Self; 7] = [Self::Idle, Self::Walk, Self::Run, Self::Stop, Self::Turn, Self::Jump, Self::Landing];

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Walk => "Walk",
            Self::Run => "Run",
            Self::Stop => "Stop",
            Self::Turn => "Turn",
            Self::Jump => "Jump",
            Self::Landing => "Landing",
        }
    }

    /// How many seconds it takes. A jump ends on the ground.
    fn lasts(self) -> f32 {
        match self {
            Self::Idle => 1.5,
            Self::Walk | Self::Run => 3.0,
            Self::Stop | Self::Landing => 1.6,
            Self::Turn => 1.4,
            Self::Jump => f32::MAX,
        }
    }

    fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

/// The trial of one figure. It may be made anew between two frames, as it is in an editor with each change of the text, and goes on
/// all the same.
#[derive(Default)]
pub struct MotionTrial3D {
    part: TrialPart3D,
    /// Seconds in this part, and those that no tick had yet.
    since: f32,
    left: f32,
    /// Whether the part has begun.
    begun: bool,
    /// The animator as the scene has it, and as it was left here.
    animator: Option<[Animator3D; 2]>,
    /// The same for its place.
    place: Option<[Transform3D; 2]>,
    speed: f32,
    /// How far it would have gone, how high it is and how fast it rises.
    way: Vec3,
    high: f32,
    rises: f32,
    /// Radians to the left, and how many it shall be.
    turned: f32,
    goal: f32,
    made: Poses,
    aims: Vec<(u32, f32)>,
}

/// What stays the same during a frame.
struct Figure {
    id: EntityId,
    rig: std::sync::Arc<Rig>,
    clips: [String; 5],
    /// What it hangs on, and its own place there.
    above: Affine3A,
    own: Transform3D,
    front: Vec3,
}

impl Figure {
    /// Its place after it went that far and turned round itself.
    fn at(&self, way: Vec3, turned: f32) -> Transform3D {
        let (turn, back) = (turn_of(&self.above), self.above.inverse());
        let at = back.transform_point3(self.above.transform_point3(self.own.position) + way);
        let rotation = turn.inverse() * Quat::from_rotation_y(turned) * turn * self.own.rotation;
        Transform3D { position: at, rotation: rotation.normalize(), scale: self.own.scale }
    }
}

impl MotionTrial3D {
    /// What it does now.
    pub fn part(&self) -> TrialPart3D {
        self.part
    }

    /// Goes on so many seconds. Without `is_soft` the clips alone move it, whatever its [`SoftMotion3D`] says. False for an entity
    /// without a model, a pose or clips, and as long as the model isn't there.
    pub fn go_on(&mut self, world: &mut World, id: EntityId, seconds: f32, is_soft: bool) -> bool {
        let known = world.get::<Mesh3D>(id).zip(world.resources.get::<Rigs3D>());
        let known = known.and_then(|(mesh, rigs)| Some((rigs.get(&mesh.asset)?.clone(), rigs.anatomy(&mesh.asset)?.front)));
        let (Some((rig, front)), Some(Spatial::D3(place)), Some(animator)) = (known, world.spatial(id), world.get::<Animator3D>(id)) else {
            return false;
        };
        let above = world.parent_of(id).flatten().and_then(|above| world.world_matrix(above)).map_or(Affine3A::IDENTITY, Affine3A::from);
        if !(above.is_finite() && above.matrix3.determinant().abs() > 1.0e-12) {
            return false;
        }
        // Whatever isn't as it was left here is from the scene.
        let own = self.place.filter(|[_, left]| *left == place).map_or(place, |[own, _]| own);
        let [before, mut animator] = match self.animator.take() {
            Some([before, left]) if left == *animator => [before, left],
            // The scene was read anew. What it says of the animator doesn't matter to the trial, which plays its own clips.
            Some([_, left]) => [animator.clone(), left],
            None => [animator.clone(), Animator3D::default()],
        };
        let clips = usual_clips(&rig);
        if clips.iter().all(String::is_empty) {
            return false;
        }
        // The soft parts are those of this model.
        (animator.speed, animator.looping, animator.playing) = (1.0, true, true);
        if let Some(entity) = world.get_mut::<Animator3D>(id) {
            *entity = animator;
        }
        let ahead = turn_of(&(above * Affine3A::from(own.matrix()))) * front;
        let figure = Figure { id, rig, clips, above, own, front: ahead.with_y(0.0).normalize_or(Vec3::NEG_Z) };
        self.left += seconds.clamp(0.0, MOST);
        while self.left >= TICK {
            self.left -= TICK;
            self.tick(world, &figure, is_soft);
        }
        let shown = figure.at(Vec3::Y * self.high, self.turned);
        world.set_spatial(id, Spatial::D3(shown));
        self.place = Some([own, shown]);
        self.animator = world.get::<Animator3D>(id).map(|left| [before, left.clone()]);
        true
    }

    /// Puts the figure back as the scene has it.
    pub fn end(self, world: &mut World, id: EntityId) {
        if let Some([own, left]) = self.place
            && world.spatial(id) == Some(Spatial::D3(left))
        {
            world.set_spatial(id, Spatial::D3(own));
        }
        if let Some([before, left]) = self.animator
            && let Some(animator) = world.get_mut::<Animator3D>(id)
            && *animator == left
        {
            *animator = before;
        }
    }

    fn begin(&mut self, animator: &mut Animator3D, [idle, walk, run, jump, _]: &[String; 5]) {
        let mut play = |clip: &str, fade: f32, in_step: bool| {
            if clip.is_empty() || animator.clip == clip {
                return;
            }
            if in_step { animator.play_in_step(clip, fade) } else { animator.play(clip, fade) }
        };
        match self.part {
            TrialPart3D::Idle | TrialPart3D::Stop => play(idle, 0.25, false),
            TrialPart3D::Walk => play(walk, 0.3, false),
            TrialPart3D::Run => play(run, 0.3, true),
            TrialPart3D::Turn => {
                play(idle, 0.25, false);
                self.goal += PI;
            }
            TrialPart3D::Jump => {
                play(jump, 0.1, false);
                (self.high, self.rises) = (0.0, JUMPS);
            }
            TrialPart3D::Landing => play(idle, 0.15, false),
        }
    }

    fn tick(&mut self, world: &mut World, figure: &Figure, is_soft: bool) {
        self.since += TICK;
        let is_aloft = self.part == TrialPart3D::Jump && self.begun;
        if self.begun && if is_aloft { self.high <= 0.0 && self.rises < 0.0 } else { self.since > self.part.lasts() } {
            (self.part, self.since, self.begun) = (self.part.next(), 0.0, false);
        }
        let goal = match self.part {
            TrialPart3D::Walk => WALKS,
            TrialPart3D::Run => RUNS,
            _ => 0.0,
        };
        if let Some(animator) = world.get_mut::<Animator3D>(figure.id) {
            if !std::mem::replace(&mut self.begun, true) {
                self.begin(animator, &figure.clips);
            }
            let fall = &figure.clips[4];
            if self.part == TrialPart3D::Jump && self.rises < 0.0 && !fall.is_empty() && animator.clip != *fall {
                animator.play(fall, 0.2);
            }
            // A jump that is over is held until it comes down.
            animator.looping = self.part != TrialPart3D::Jump || animator.clip == *fall;
            animator.go_on(TICK, |clip| Some(figure.rig.clip(clip)?.seconds));
        }
        self.speed += (goal - self.speed).clamp(-HASTE * TICK, HASTE * TICK);
        self.turned += (self.goal - self.turned).clamp(-TURNS * TICK, TURNS * TICK);
        if self.goal >= TAU && self.turned == self.goal {
            (self.turned, self.goal) = (0.0, 0.0);
        }
        self.way += Quat::from_rotation_y(self.turned) * figure.front * self.speed * TICK;
        if self.part == TrialPart3D::Jump {
            self.high = (self.high + self.rises * TICK).max(0.0);
            self.rises -= GRAVITY * TICK;
        }
        let state = CharacterState3D { on_floor: self.part != TrialPart3D::Jump || self.high <= 0.0, ..CharacterState3D::default() };
        world.set_spatial(figure.id, Spatial::D3(figure.at(self.way + Vec3::Y * self.high, self.turned)));
        let asked: Option<(Asked, SoftMotion3D)> = Asked::of(world, figure.id).filter(|_| is_soft);
        settle(world, figure.id, asked, Some(state), TICK, (&mut self.made, &mut self.aims));
    }
}
