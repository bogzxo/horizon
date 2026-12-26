//! Moves a figure to a place or along a line, by the paths of the [`NavMesh3D`](super::NavMesh3D) that it is in.

use glam::{Quat, Vec2, Vec3};
use horizon_walk::{Finder, Spot, Throng, Walker, Way};
use serde::{Deserialize, Serialize};

use crate::nature::turns;
use crate::physics3d::{CharacterBody3D, Physics3D, place, pose};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::nav_mesh::{Area, NoGround, NavMeshes3D};
use super::{Ragdoll3D, RagdollState3D};

mod line;
#[cfg(test)]
mod tests;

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

/// What a [`NavMeshAgent3D`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavigationState3D {
    /// It has no goal, or it is there.
    #[default]
    Standing,
    Moving,
    /// It can't get to its goal.
    Stuck,
}

impl NavigationState3D {
    /// As scripts write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Standing => "standing",
            Self::Moving => "moving",
            Self::Stuck => "stuck",
        }
    }
}

/// The figures that do something else since the last tick, with what they do now. It is part of a snapshot, since scripts are
/// told of it only in the tick after that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavigationChanges3D(pub Vec<(EntityId, NavigationState3D)>);

/// Lets a figure move by itself to where a script sends it, by a path of the [`NavMesh3D`](super::NavMesh3D) it is in.
///
/// It belongs beside the [`CharacterBody3D`], sets its velocity while it moves and lets it fall. An entity without a body is moved
/// over the ground, which costs less and runs into nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavMeshAgent3D {
    /// Metres a second.
    pub speed: f32,
    /// How quickly it gets faster and slower, in metres a second for each second.
    pub acceleration: f32,
    /// How far it turns in a second towards where it goes. With 0 it doesn't turn by itself.
    pub turn_speed: f32,
    /// Whether it goes around other agents that move or stand in its way.
    pub avoidance: bool,
    walk: Walk,
}

impl Default for NavMeshAgent3D {
    fn default() -> Self {
        Self { speed: 3.5, acceleration: 12.0, turn_speed: 540.0, avoidance: true, walk: Walk::default() }
    }
}

impl Component for NavMeshAgent3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.resources.get_or_default::<NavMeshAgents3D>().asked.push(ctx.entity);
        ctx.commands.every_fixed::<NavMeshAgents3D>(TURN, NavMeshAgents3D::tick);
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

impl NavMeshAgent3D {
    /// Goes to a place until it is at most `within` metres away. What comes of it says [`answer`](Self::answer) with the number
    /// that this gives. Asking again and again with a goal that moves is fine.
    pub fn move_to(&mut self, place: Vec3, within: f32) -> u32 {
        let within = if within.is_finite() { within.max(0.0) } else { 0.0 };
        // On the way to a place nearby it goes on.
        let goes_on = self.walk.is_going_to_a_place();
        self.walk.begin(Goal::Place { place, within }, goes_on)
    }

    /// Goes along a line, from the place of it that is nearest. A `closed` one goes on from its last point to the first. With
    /// `repeat` it never ends: a closed one goes round and round, and at the ends of another one the figure turns back.
    pub fn follow(&mut self, points: Vec<Vec3>, closed: bool, repeat: bool) -> u32 {
        let line = Line::new(points, closed, repeat);
        let is_empty = line.is_empty();
        let order = self.walk.begin(Goal::Along(line), false);
        if is_empty {
            self.walk.finish(NavigationState3D::Stuck, false);
        }
        order
    }

    /// Stops where it is. Whoever waits for the goal gets `false`.
    pub fn stop(&mut self) {
        self.walk.order = self.walk.order.wrapping_add(1);
        self.walk.finish(NavigationState3D::Standing, false);
    }

    pub fn state(&self) -> NavigationState3D {
        self.walk.state
    }

    /// Where it wants to. Along a line it is the point of the line that comes next.
    pub fn goal(&self) -> Option<Vec3> {
        match self.walk.goal.as_ref()? {
            Goal::Place { place, .. } => Some(*place),
            Goal::Along(line) => line.next(),
        }
    }

    /// Whether it has got to the goal of [`move_to`](Self::go_to) or [`follow`](Self::follow) with this number. `None` while it is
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
    state: NavigationState3D,
    /// What was said last of the state.
    told: NavigationState3D,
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
    /// Ticks without an area to walk in.
    lost: u8,
    /// Where it was a while ago, the seconds since then, and how many times it hadn't got on.
    mark: Vec3,
    since: f32,
    slow: u8,
}

/// What somebody does in this tick.
#[derive(Clone, Copy)]
enum Next {
    /// Nothing, or they wait for the ground or for their turn.
    Stand,
    Go(Go),
    /// Needs a way to a place, and goes on along the old one until then.
    Look { from: Spot, to: Spot, wanted: Vec3, meanwhile: Option<Go> },
}

/// A direction along x and z, 1 long or nothing, and the metres that are left to stop in.
#[derive(Clone, Copy)]
struct Go {
    to: Vec2,
    left: f32,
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
    /// Degrees a second.
    turn_speed: f32,
    has_body: bool,
    on_floor: bool,
    gives_way: bool,
    /// Its figure is limp, and nothing of what the walker wants matters.
    limp: bool,
    /// Taken out of the component of those who do something.
    walk: Option<Walk>,
    /// Where it may stand: the layers and the highest step of its area.
    ground: Option<(u32, f32)>,
    /// Whether the area still makes its ground for the first time.
    early: bool,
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
        (self.goal, self.ended, self.state) = (Some(goal), None, NavigationState3D::Moving);
        if !goes_on {
            self.way.clear();
            (self.rests, self.waited, self.since, self.slow) = (0, 0, 0.0, 0);
        }
        self.order
    }

    fn finish(&mut self, state: NavigationState3D, there: bool) {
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
                self.state = NavigationState3D::Stuck;
                self.way.clear();
                (self.rests, self.since, self.slow, self.brakes) = (TRIES_AGAIN, 0.0, 0, true);
            }
            _ => self.finish(NavigationState3D::Stuck, false),
        }
    }

    /// What comes next, on the ground of an area.
    fn next(&mut self, me: &One, area: &Area, finder: &mut Finder<'_>) -> Next {
        match &mut self.goal {
            None => Next::Stand,
            Some(Goal::Place { place, within }) => {
                let (place, within) = (*place, *within);
                let away = place - me.feet;
                let is_there = flat(away).length() <= within.max(THERE) && away.y.abs() < me.height.max(1.0);
                let leg = if is_there { Leg::There } else { self.walk_to(me, area, finder, place, within, false) };
                match leg {
                    Leg::On(next) => return next,
                    Leg::There => self.finish(NavigationState3D::Standing, true),
                    Leg::Never => self.fail(),
                }
                Next::Stand
            }
            Some(Goal::Along(line)) => {
                if self.state == NavigationState3D::Stuck && self.rests > 0 {
                    return Next::Stand;
                }
                let ahead = (me.speed * 0.35).clamp(0.5, 3.0);
                let Some(target) = line.go_on(me.feet, ahead) else {
                    self.finish(NavigationState3D::Standing, true);
                    return Next::Stand;
                };
                // Straight along the line as long as the ground lets them.
                let reach = me.reach();
                if target.beside < 1.0
                    && let (Some(on), Some(to)) = (finder.stand(me.feet, reach), finder.stand(target.place, reach))
                    && finder.is_straight(on, to.place)
                {
                    line.is_on();
                    self.way.clear();
                    let to = flat(target.place - me.feet).normalize_or_zero();
                    return Next::Go(Go { to, left: target.left.unwrap_or(f32::MAX) });
                }
                // Around what is in the way, or first of all to the line.
                let place = line.detour(ahead);
                let leg = self.walk_to(me, area, finder, place, 0.0, true);
                let Some(Goal::Along(line)) = &mut self.goal else { return Next::Stand };
                match leg {
                    Leg::On(next) => return next,
                    Leg::There => line.is_back(),
                    // The line leads through something here, and goes on behind it.
                    Leg::Never if line.look_further() => self.way.clear(),
                    Leg::Never => self.fail(),
                }
                Next::Stand
            }
        }
    }

    /// The next step on the way to a place. With `whole` a way that ends before it is none.
    fn walk_to(&mut self, me: &One, area: &Area, finder: &mut Finder<'_>, place: Vec3, within: f32, whole: bool) -> Leg {
        let step = finder.go_on(&mut self.way, me.feet);
        let go = step.map(|step| {
            let away = flat(step.to - me.feet);
            Go { to: away.normalize_or_zero(), left: if step.is_last { away.length() } else { f32::MAX } }
        });
        let another = place.distance(self.leads_to) > MOVED[0].max(me.feet.distance(place) * MOVED[1]);
        // A way that ends too early may go on by now.
        let longer = !self.way.is_whole() && self.version != area.version;
        if (step.is_none() || another || longer) && self.rests == 0 {
            // In the air, or on something that isn't ground yet.
            let Some(from) = finder.stand(me.feet, me.reach()) else { return Leg::On(Next::Stand) };
            return match finder.stand(place, within.max(me.reach())) {
                Some(to) => Leg::On(Next::Look { from, to, wanted: place, meanwhile: go }),
                None if area.is_behind() => Leg::On(Next::Stand),
                None => Leg::Never,
            };
        }
        let Some(go) = go else { return Leg::On(Next::Stand) };
        let ends_early = !self.way.is_whole() && !another && !longer && !area.is_behind();
        if ends_early && (whole || go.left <= THERE) {
            return Leg::Never;
        }
        match go.left > THERE {
            true => Leg::On(Next::Go(go)),
            false if self.way.is_whole() && !another => Leg::There,
            false => Leg::On(Next::Stand),
        }
    }

    /// Notices when somebody who wants to go somewhere doesn't get on.
    fn count(&mut self, me: &One, seconds: f32) {
        self.rests = self.rests.saturating_sub(1);
        let tries = self.goal.is_some() && !(self.state == NavigationState3D::Stuck && self.rests > 0);
        if !tries || me.early || !me.on_floor || me.speed < STANDS {
            return;
        }
        if self.since == 0.0 {
            self.mark = me.feet;
        }
        self.since += seconds;
        if self.since < 1.0 {
            return;
        }
        self.since = 0.0;
        if flat(me.feet - self.mark).length() > me.speed * CRAWLS {
            (self.slow, self.state) = (0, NavigationState3D::Moving);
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

fn flat(way: Vec3) -> Vec2 {
    Vec2::new(way.x, way.z)
}

/// Whether the figure of an entity lies on the ground.
fn is_limp(world: &World, id: EntityId) -> bool {
    world.get::<Ragdoll3D>(id).is_some_and(|ragdoll| ragdoll.active || ragdoll.state() != RagdollState3D::Up)
        || world.children_of(id).into_iter().flatten().any(|child| is_limp(world, *child))
}

/// A number that a script or a scene has given, or 0.
fn real(number: f32) -> f32 {
    if number.is_finite() { number.max(0.0) } else { 0.0 }
}

impl One {
    fn of(world: &mut World, id: EntityId) -> Option<Self> {
        let place = pose::world_pose(world, id)?.position;
        let walker = world.get::<NavMeshAgent3D>(id)?;
        let body = world.get::<CharacterBody3D>(id);
        let physics = world.resources.get::<Physics3D>().filter(|_| body.is_some());
        let stature = physics.and_then(|physics| physics.stature(id));
        let on_floor = body.is_none() || physics.and_then(|physics| physics.character(id)).is_some_and(|state| state.on_floor);
        let rests = walker.walk.rests();
        let mut one = Self {
            id,
            feet: place + stature.map_or(Vec3::ZERO, |stature| stature.feet),
            velocity: body.map_or(walker.walk.velocity, |body| flat(body.velocity)),
            radius: stature.map_or(0.0, |stature| stature.radius),
            height: stature.map_or(0.0, |stature| stature.height),
            speed: real(walker.speed),
            acceleration: real(walker.acceleration),
            turn_speed: real(walker.turn_speed),
            has_body: body.is_some(),
            on_floor,
            gives_way: walker.avoidance,
            limp: !(rests && on_floor) && is_limp(world, id),
            walk: None,
            ground: None,
            early: false,
            wish: Vec2::ZERO,
        };
        if !rests && !one.limp {
            one.walk = world.get_mut::<NavMeshAgent3D>(id).map(|walker| std::mem::take(&mut walker.walk));
        }
        Some(one)
    }

    /// Metres in which the ground below somebody or a goal may be.
    fn reach(&self) -> f32 {
        self.radius.max(0.2) * 2.0
    }

    /// As those see it who make way.
    fn walker(&self) -> Walker {
        Walker {
            at: self.feet,
            velocity: self.velocity,
            wish: self.wish,
            radius: self.radius.max(0.2),
            height: self.height.max(1.0),
            speed: self.speed,
            gives_way: self.gives_way && self.on_floor && self.walk.is_some(),
        }
    }

    fn want(&mut self, go: Option<Go>) {
        self.wish = go.map_or(Vec2::ZERO, |go| go.to * self.speed.min((2.0 * self.acceleration * go.left).sqrt()));
    }

    /// Writes into the world what somebody does in this tick, and gives what they do now if it is something else.
    fn carry_out(mut self, world: &mut World, go: Vec2, gravity: Vec3, dt: f32) -> Option<NavigationState3D> {
        if self.limp {
            return None;
        }
        let mut walk = self.walk.take();
        let moves = self.on_floor && walk.as_ref().is_some_and(|walk| walk.goal.is_some() || walk.brakes);
        if moves {
            self.velocity = self.velocity.move_towards(go, self.acceleration * dt);
            if go == Vec2::ZERO && self.velocity.length() < STANDS {
                self.velocity = Vec2::ZERO;
            }
        }
        if (moves || !self.on_floor)
            && let Some(body) = world.get_mut::<CharacterBody3D>(self.id)
        {
            if moves {
                (body.velocity.x, body.velocity.z) = (self.velocity.x, self.velocity.y);
            } else {
                body.velocity += gravity * dt;
            }
        }
        if moves {
            self.turn_and_move(world, go, dt);
        }
        let walk = walk.as_mut()?;
        walk.count(&self, dt);
        if walk.goal.is_none() && self.velocity == Vec2::ZERO {
            walk.brakes = false;
        }
        walk.velocity = if self.has_body { Vec2::ZERO } else { self.velocity };
        let changed = walk.told != walk.state;
        walk.told = walk.state;
        let state = walk.state;
        world.get_mut::<NavMeshAgent3D>(self.id)?.walk = std::mem::take(walk);
        changed.then_some(state)
    }

    fn turn_and_move(&self, world: &mut World, go: Vec2, dt: f32) {
        let Some(mut place) = pose::world_pose(world, self.id) else { return };
        let before = place;
        if self.turn_speed > 0.0 && go != Vec2::ZERO && self.velocity.length() > STANDS {
            let ahead = flat(place.rotation * Vec3::NEG_Z);
            place.rotation = (turn(ahead, self.velocity, self.turn_speed.to_radians() * dt) * place.rotation).normalize();
        }
        if !self.has_body {
            let gone = Vec3::new(self.velocity.x, 0.0, self.velocity.y) * dt;
            place.position += gone;
            let physics = world.resources.get::<Physics3D>();
            let below = self.ground.zip(physics).and_then(|((layer, step), physics)| {
                let up = step + REACH;
                physics.ground_below(self.feet + gone + Vec3::Y * up, up * 2.0, layer)
            });
            // Without any it stays as high as it is, as on a platform that stands.
            place.position.y += below.map_or(0.0, |below| below.point.y - self.feet.y);
        }
        if place != before {
            pose::set_world_pose(world, self.id, place);
        }
    }
}

/// The turn around the vertical from one direction along x and z towards another, by so many radians at most. It takes no sine
/// of the system, whose last bit may be another one elsewhere.
fn turn(from: Vec2, to: Vec2, most: f32) -> Quat {
    let (Some(from), Some(to)) = (from.try_normalize(), to.try_normalize()) else { return Quat::IDENTITY };
    let (along, side) = (from.dot(to).clamp(-1.0, 1.0), from.y * to.x - from.x * to.y);
    let half = (most * 0.5).clamp(0.0, std::f32::consts::FRAC_PI_2);
    let square = half * half;
    let farthest = (half * (1.0 - square / 6.0 * (1.0 - square / 20.0 * (1.0 - square / 42.0)))).min(1.0);
    // The sine of half the angle, from its cosine.
    let half = ((1.0 - along) * 0.5).sqrt().min(farthest);
    let sine = if side < 0.0 { -half } else { half };
    Quat::from_xyzw(0.0, sine, 0.0, (1.0 - half * half).sqrt())
}

/// Those who walk in a [`World`]. Among its resources, and empty between two ticks.
#[derive(Default)]
pub struct NavMeshAgents3D {
    asked: Vec<EntityId>,
    all: Vec<One>,
    throng: Throng,
    walkers: Vec<Walker>,
    go: Vec<Vec2>,
}

impl NavMeshAgents3D {
    fn tick(world: &mut World, dt: f32) {
        // Whoever was to be told of them was told in this tick.
        if let Some(changes) = world.resources.get_mut::<NavigationChanges3D>() {
            changes.0.clear();
        }
        world.with_resource::<Self, _>(|world, walkers| walkers.go_on(world, dt));
    }

    fn go_on(&mut self, world: &mut World, dt: f32) {
        self.asked.sort_unstable();
        self.asked.dedup();
        self.all.clear();
        let asked = self.asked.drain(..);
        if !(dt > 0.0 && dt.is_finite()) {
            return;
        }
        self.all.extend(asked.filter_map(|id| One::of(world, id)));
        for (id, message) in self.find_ways(world) {
            if let Some(physics) = world.resources.get_mut::<Physics3D>() {
                physics.report(id, message);
            }
        }
        self.make_way(world, dt);
        let gravity = world.resources.get::<Physics3D>().map_or(Vec3::ZERO, Physics3D::gravity);
        for (one, go) in self.all.drain(..).zip(&self.go) {
            let id = one.id;
            if let Some(state) = one.carry_out(world, *go, gravity, dt) {
                world.resources.get_or_default::<NavigationChanges3D>().0.push((id, state));
            }
        }
    }

    /// Says for each of them where to go, and looks for the ways that they need. Gives what is to be told to whoever makes the
    /// game.
    fn find_ways(&mut self, world: &World) -> Vec<(EntityId, String)> {
        let mut said = Vec::new();
        let none = NavMeshes3D::default();
        let ways = world.resources.get::<NavMeshes3D>().unwrap_or(&none);
        let mut finders: Vec<(EntityId, Finder<'_>)> = Vec::new();
        let mut looks: Vec<(u8, usize, Next)> = Vec::new();
        for (number, one) in self.all.iter_mut().enumerate() {
            let Some(mut walk) = one.walk.take_if(|walk| walk.goal.is_some()) else { continue };
            // In the air there is nothing to decide.
            if one.on_floor {
                match ways.area_for(one.feet, one.radius, one.height) {
                    Ok(area) => {
                        if walk.area != Some(area.entity) {
                            walk.way.clear();
                            walk.area = Some(area.entity);
                        }
                        walk.lost = 0;
                        one.stand_in(area);
                        if let Some(finder) = finder(&mut finders, area) {
                            match walk.next(one, area, finder) {
                                Next::Stand => one.want(None),
                                Next::Go(go) => one.want(Some(go)),
                                look @ Next::Look { meanwhile, .. } => {
                                    one.want(meanwhile);
                                    looks.push((walk.waited, number, look));
                                    walk.waited = walk.waited.saturating_add(1);
                                }
                            }
                        }
                    }
                    // An area has its ground only after its first tick.
                    Err(_) if walk.lost < RESTS => walk.lost += 1,
                    Err(why) => {
                        if walk.lost == RESTS {
                            walk.lost += 1;
                            said.push((one.id, no_ground(world, one, why)));
                        }
                        walk.finish(NavigationState3D::Stuck, false);
                    }
                }
            }
            one.walk = Some(walk);
        }
        // Whoever has waited longest comes first.
        looks.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, number, look) in looks.into_iter().take(SEARCHES) {
            let one = &mut self.all[number];
            let (Next::Look { from, to, wanted, .. }, Some(mut walk)) = (look, one.walk.take()) else { continue };
            if let Some(area) = walk.area.and_then(|area| ways.area(area))
                && let Some(finder) = finder(&mut finders, area)
            {
                finder.search(from, to, &mut walk.way);
                (walk.leads_to, walk.version, walk.rests, walk.waited) = (wanted, area.version, RESTS, 0);
                // It rests now, so it doesn't ask for another one.
                match walk.next(one, area, finder) {
                    Next::Go(go) => one.want(Some(go)),
                    Next::Stand | Next::Look { .. } => one.want(None),
                }
            }
            one.walk = Some(walk);
        }
        said
    }

    /// Lets them go around each other and around everybody else who stands or walks.
    fn make_way(&mut self, world: &World, dt: f32) {
        self.walkers.clear();
        self.walkers.extend(self.all.iter().map(One::walker));
        if !self.walkers.iter().any(|walker| walker.gives_way && walker.wish != Vec2::ZERO) {
            self.go.clear();
            self.go.extend(self.walkers.iter().map(|walker| walker.wish));
            return;
        }
        if let Some(physics) = world.resources.get::<Physics3D>() {
            let others = physics.characters().filter(|(id, ..)| self.all.binary_search_by_key(id, |one| one.id).is_err());
            self.walkers.extend(others.map(|(_, stature, place, velocity)| {
                let velocity = flat(velocity);
                Walker {
                    at: place + stature.feet,
                    velocity,
                    wish: velocity,
                    radius: stature.radius,
                    height: stature.height,
                    speed: velocity.length(),
                    gives_way: false,
                }
            }));
        }
        self.throng.make_way(&self.walkers, dt, &mut self.go);
    }
}

impl One {
    fn stand_in(&mut self, area: &Area) {
        self.early = !area.begun;
        self.ground = area.ground().map(|ground| (area.layer(), ground.figure().step_height));
        // Whoever has no body is as large as the area is made for.
        if let Some(figure) = area.ground().map(|ground| ground.figure()).filter(|_| self.radius <= 0.0) {
            (self.radius, self.height) = (figure.radius, figure.height);
        }
    }
}

fn finder<'a, 'b>(finders: &'b mut Vec<(EntityId, Finder<'a>)>, area: &'a Area) -> Option<&'b mut Finder<'a>> {
    let at = match finders.iter().position(|(entity, _)| *entity == area.entity) {
        Some(at) => at,
        None => {
            finders.push((area.entity, Finder::new(area.ground()?)?));
            finders.len() - 1
        }
    };
    Some(&mut finders[at].1)
}

fn no_ground(world: &World, one: &One, why: NoGround) -> String {
    let name = world.entity(one.id).map_or("", |entity| entity.name.as_str());
    match why {
        NoGround::Outside => format!("'{name}' stands in no `NavMesh3D`, so it finds no way."),
        NoGround::TooLarge => {
            let (radius, height) = (one.radius, one.height);
            format!("No `NavMesh3D` here is wide enough for this figure (radius {radius}, height {height}). '{name}' finds no way.")
        }
    }
}
