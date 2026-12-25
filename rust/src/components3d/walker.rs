//! Lets a figure walk to a place or along a line, by the ways of the [`WalkArea3D`](super::WalkArea3D) that it is in.

use glam::{Quat, Vec2, Vec3};
use horizon_walk::{Finder, Spot, Throng, Walker, Way};
use serde::{Deserialize, Serialize};

use crate::nature::turns;
use crate::physics3d::{CharacterBody3D, Physics3D, place, pose};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::walk_area::{Area, NoGround, Ways3D};
use super::{Ragdoll3D, RagdollState3D};

mod line;

use line::Line;

/// After the scripts and before physics, which carries the steps out.
const TURN: u32 = turns::PHYSICS - 50;
/// Ways that are looked for in one tick. The others have waited longer then and are the first in the next one.
const SEARCHES: usize = 8;
/// Ticks between two searches of the same figure for the same goal.
const RESTS: u8 = 12;
/// Ticks until a figure that goes along a line for ever and is stuck tries again.
const TRIES_AGAIN: u8 = 60;
/// Metres to a place at which somebody is there.
const THERE: f32 = 0.12;
/// How far a goal may move before the way to it is another one: metres, and a share of the metres that are left.
const MOVED: [f32; 2] = [0.25, 0.1];
/// Somebody who comes less far than this share of their speed in a second isn't getting on, and after some seconds of that they
/// are stuck.
const CRAWLS: f32 = 0.15;
const SECONDS: u8 = 3;
/// Metres a second below which somebody stands and doesn't turn.
const STANDS: f32 = 0.05;
/// Metres that somebody without a body looks up and down for the ground, besides their highest step.
const REACH: f32 = 0.3;

/// What a figure with a [`Walker3D`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WalkState3D {
    /// It has no goal, or it is there.
    #[default]
    Standing,
    Walking,
    /// It can't get to its goal.
    Stuck,
}

impl WalkState3D {
    /// As scripts write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Standing => "standing",
            Self::Walking => "walking",
            Self::Stuck => "stuck",
        }
    }
}

/// The figures that do something else since the last tick, with what they do now. It is part of a snapshot, since scripts are
/// told of it only in the tick after that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkChanges3D(pub Vec<(EntityId, WalkState3D)>);

/// Lets a figure walk by itself. It finds the way in the `WalkArea3D` around it, goes around others who walk, and falls when
/// nothing is below it.
///
/// It belongs on the entity with the [`CharacterBody3D`], whose velocity it sets while it walks. An entity without a body is
/// moved over the ground, which costs less and runs into nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Walker3D {
    /// Metres a second.
    pub speed: f32,
    /// How quickly it gets faster and slower, in metres a second for each second.
    pub acceleration: f32,
    /// How far it turns in a second towards where it walks. With 0 it doesn't turn by itself.
    pub turn_speed: f32,
    /// Whether it goes around others who walk or stand in its way.
    pub avoids_walkers: bool,
    walk: Walk,
}

impl Default for Walker3D {
    fn default() -> Self {
        Self { speed: 3.5, acceleration: 12.0, turn_speed: 540.0, avoids_walkers: true, walk: Walk::default() }
    }
}

impl Component for Walker3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.resources.get_or_default::<Walkers3D>().asked.push(ctx.entity);
        ctx.commands.every_fixed::<Walkers3D>(TURN, Walkers3D::tick);
    }
    fn active_changed(&mut self, _: EntityId, _: &mut Resources, active: bool) {
        if !active {
            self.stop();
        }
    }
    fn stays_as_it_is(&self) -> bool {
        self.walk.rests()
    }
}

impl Walker3D {
    /// Walks to a place until it is at most `within` metres away. What comes of it says [`answer`](Self::answer) with the number
    /// that this gives. Asking again and again with a goal that moves is fine.
    pub fn go_to(&mut self, place: Vec3, within: f32) -> u32 {
        let within = if within.is_finite() { within.max(0.0) } else { 0.0 };
        // On the way to a place nearby it goes on.
        let goes_on = self.walk.is_going_to_a_place();
        self.walk.begin(Goal::Place { place, within }, goes_on)
    }

    /// Walks along a line, from the point of it that is nearest. A `closed` one goes on from its last point to the first. With
    /// `repeat` it never ends: a closed one goes round and round, and at the ends of another one the figure turns back.
    pub fn follow(&mut self, points: Vec<Vec3>, closed: bool, repeat: bool) -> u32 {
        self.walk.begin(Goal::Along(Line::new(points, closed, repeat)), false)
    }

    /// Stops walking. Whoever waits for the goal gets `false`.
    pub fn stop(&mut self) {
        self.walk.order = self.walk.order.wrapping_add(1);
        self.walk.finish(WalkState3D::Standing, false);
    }

    pub fn state(&self) -> WalkState3D {
        self.walk.state
    }

    /// Where it wants to. Along a line it is the point of the line that comes next.
    pub fn goal(&self) -> Option<Vec3> {
        match self.walk.goal.as_ref()? {
            Goal::Place { place, .. } => Some(*place),
            Goal::Along(line) => line.next(),
        }
    }

    /// Whether it has got to the goal of [`go_to`](Self::go_to) or [`follow`](Self::follow) with this number. `None` while it is
    /// on its way, `false` also when it got another goal since.
    pub fn answer(&self, order: u32) -> Option<bool> {
        if order == self.walk.order { self.walk.ended } else { Some(false) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Goal {
    Place { place: Vec3, within: f32 },
    Along(Line),
}

/// How far somebody is on their way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Walk {
    state: WalkState3D,
    /// What was said last of the state.
    told: WalkState3D,
    /// Counts the goals.
    order: u32,
    ended: Option<bool>,
    goal: Option<Goal>,
    /// The area of the way, and its version when the way was found.
    area: Option<EntityId>,
    version: u32,
    way: Way,
    /// The place that the way was meant to lead to.
    leads_to: Vec3,
    /// Of the last tick. Whoever has a body has theirs.
    velocity: Vec2,
    /// It slows down until it stands. After that the velocity is nobody's or that of a script.
    brakes: bool,
    /// Ticks until it may look for a way again, and those it has waited because others came first.
    rests: u8,
    waited: u8,
    /// Where it was a while ago, the seconds since then, and how many times it hadn't got on.
    mark: Vec3,
    since: f32,
    slow: u8,
}

/// What somebody does in this tick.
enum Next {
    /// Nothing.
    Stand,
    /// Goes in a direction, 1 long or nothing, with a share of their speed that leaves so many metres to stop.
    Go { to: Vec2, left: f32 },
    /// Needs a way to a place, and has none until then.
    Look { from: Spot, to: Spot, wanted: Vec3 },
    /// Waits for the ground or for their turn.
    Wait,
}

/// One who walks, for one tick.
struct One {
    id: EntityId,
    feet: Vec3,
    velocity: Vec2,
    radius: f32,
    height: f32,
    speed: f32,
    acceleration: f32,
    turn_speed: f32,
    has_body: bool,
    on_floor: bool,
    gives_way: bool,
    /// Taken out of the component of those who do something.
    walk: Option<Walk>,
    wish: Vec2,
}

impl Walk {
    /// Whether nothing changes in a tick.
    fn rests(&self) -> bool {
        self.goal.is_none() && !self.brakes && self.told == self.state
    }

    fn is_going_to_a_place(&self) -> bool {
        matches!(self.goal, Some(Goal::Place { .. }))
    }

    fn begin(&mut self, goal: Goal, goes_on: bool) -> u32 {
        self.order = self.order.wrapping_add(1);
        (self.goal, self.ended, self.state) = (Some(goal), None, WalkState3D::Walking);
        if !goes_on {
            self.way.clear();
            (self.rests, self.waited, self.since, self.slow) = (0, 0, 0.0, 0);
        }
        self.order
    }

    fn finish(&mut self, state: WalkState3D, there: bool) {
        if self.goal.take().is_some() {
            (self.ended, self.brakes) = (Some(there), true);
        }
        self.state = state;
        self.way.clear();
        (self.waited, self.since, self.slow) = (0, 0.0, 0);
    }

    /// It can't get there. Along a line without an end it tries again after a while.
    fn fail(&mut self) {
        match &self.goal {
            Some(Goal::Along(line)) if line.repeats() => {
                self.state = WalkState3D::Stuck;
                self.way.clear();
                (self.rests, self.since, self.slow, self.brakes) = (TRIES_AGAIN, 0.0, 0, true);
            }
            _ => self.finish(WalkState3D::Stuck, false),
        }
    }

    /// What comes next, on the ground of an area.
    fn next(&mut self, me: &One, area: &Area, finder: &mut Finder<'_>) -> Next {
        let near = |place: Vec3, within: f32| {
            let away = place - me.feet;
            flat(away).length() <= within && away.y.abs() < me.height.max(1.0)
        };
        match &mut self.goal {
            None => Next::Stand,
            Some(Goal::Place { place, within }) => {
                let (place, within) = (*place, *within);
                if near(place, within.max(THERE)) {
                    self.finish(WalkState3D::Standing, true);
                    return Next::Stand;
                }
                match self.walk_to(me, area, finder, place, within) {
                    Leg::On(next) => next,
                    Leg::There => {
                        self.finish(WalkState3D::Standing, true);
                        Next::Stand
                    }
                    Leg::Never => {
                        self.fail();
                        Next::Stand
                    }
                }
            }
            Some(Goal::Along(line)) => {
                if self.state == WalkState3D::Stuck && self.rests > 0 {
                    return Next::Wait;
                }
                let ahead = (me.speed * 0.35).clamp(0.5, 3.0);
                let Some(target) = line.go_on(me.feet, ahead) else {
                    self.finish(WalkState3D::Standing, true);
                    return Next::Stand;
                };
                let reach = me.radius.max(0.2) * 2.0;
                // Straight along the line as long as the ground lets them.
                if target.beside < 1.0
                    && let (Some(on), Some(to)) = (finder.stand(me.feet, reach), finder.stand(target.place, reach))
                    && finder.is_straight(on, to.place)
                {
                    self.way.clear();
                    let away = flat(target.place - me.feet);
                    return Next::Go { to: away.normalize_or_zero(), left: target.left.unwrap_or(f32::MAX) };
                }
                // Around what is in the way, or first of all to the line.
                let place = line.detour(me.feet, ahead);
                let leg = match finder.stand(place, reach) {
                    Some(_) => self.walk_to(me, area, finder, place, 0.0),
                    None => Leg::Never,
                };
                let Some(Goal::Along(line)) = &mut self.goal else { return Next::Stand };
                match leg {
                    Leg::On(next) => next,
                    Leg::There => {
                        line.is_back();
                        Next::Wait
                    }
                    // The line leads through something here, and goes on behind it.
                    Leg::Never if line.look_further() => {
                        self.way.clear();
                        Next::Wait
                    }
                    Leg::Never => {
                        self.fail();
                        Next::Stand
                    }
                }
            }
        }
    }

    /// The next step on the way to a place.
    fn walk_to(&mut self, me: &One, area: &Area, finder: &mut Finder<'_>, place: Vec3, within: f32) -> Leg {
        let step = finder.go_on(&mut self.way, me.feet);
        let moved = place.distance(self.leads_to);
        let another = moved > MOVED[0].max(me.feet.distance(place) * MOVED[1]);
        // A way that ends too early may go on by now.
        let longer = !self.way.is_whole() && self.version != area.version;
        if step.is_none() || another || longer {
            if self.rests == 0 {
                let reach = me.radius.max(0.2) * 2.0;
                let Some(from) = finder.stand(me.feet, reach) else { return Leg::On(Next::Wait) };
                return match finder.stand(place, within.max(reach)) {
                    Some(to) => Leg::On(Next::Look { from, to, wanted: place }),
                    None if area.is_behind() => Leg::On(Next::Wait),
                    None => Leg::Never,
                };
            }
            if step.is_none() {
                return Leg::On(Next::Wait);
            }
        }
        let Some(step) = step else { return Leg::On(Next::Wait) };
        let away = flat(step.to - me.feet);
        if step.is_last && away.length() <= THERE {
            return match self.way.is_whole() {
                true if !another => Leg::There,
                false if !area.is_behind() && !longer => Leg::Never,
                _ => Leg::On(Next::Wait),
            };
        }
        let left = if step.is_last { away.length() } else { f32::MAX };
        Leg::On(Next::Go { to: away.normalize_or_zero(), left })
    }

    /// Takes the way that was found.
    fn take(&mut self, area: &Area, wanted: Vec3) {
        (self.leads_to, self.version, self.rests, self.waited) = (wanted, area.version, RESTS, 0);
    }

    /// Notices when somebody who wants to go somewhere doesn't get on.
    fn count(&mut self, me: &One, seconds: f32) {
        if self.goal.is_none() || self.state == WalkState3D::Stuck && self.rests > 0 {
            return;
        }
        if self.since == 0.0 {
            self.mark = me.feet;
        }
        self.since += seconds;
        if self.since < 1.0 {
            return;
        }
        let gone = flat(me.feet - self.mark).length();
        self.since = 0.0;
        if gone > me.speed * CRAWLS {
            (self.slow, self.state) = (0, WalkState3D::Walking);
            return;
        }
        // Another way may be a better one.
        self.way.clear();
        self.slow += 1;
        if self.slow >= SECONDS {
            self.fail();
        }
    }
}

/// What comes of a tick on the way to a place.
enum Leg {
    On(Next),
    There,
    /// Nothing leads there.
    Never,
}

/// Those who walk in a [`World`]. Among its resources, and empty between two ticks.
#[derive(Default)]
pub struct Walkers3D {
    asked: Vec<EntityId>,
    all: Vec<One>,
    throng: Throng,
    walkers: Vec<Walker>,
    go: Vec<Vec2>,
}

impl Walkers3D {
    fn tick(world: &mut World, dt: f32) {
        // Whoever was to be told of them was told in this tick.
        if let Some(changes) = world.resources.get_mut::<WalkChanges3D>() {
            changes.0.clear();
        }
        if !(dt > 0.0 && dt.is_finite()) || !world.resources.contains::<Self>() {
            return;
        }
        world.with_resource::<Self, _>(|world, walkers| walkers.go_on(world, dt));
    }

    fn go_on(&mut self, world: &mut World, dt: f32) {
        self.asked.sort_unstable();
        self.asked.dedup();
        self.all.clear();
        for id in self.asked.drain(..) {
            self.all.extend(One::of(world, id));
        }
        self.find_ways(world);
        self.make_way(world, dt);
        let gravity = world.resources.get::<Physics3D>().map_or(Vec3::ZERO, Physics3D::gravity);
        for (mut one, go) in self.all.drain(..).zip(&self.go) {
            if let Some(walk) = &mut one.walk {
                walk.count(&one_of(&one.feet, one.speed), dt);
            }
            one.carry_out(world, *go, gravity, dt);
        }
    }
}
