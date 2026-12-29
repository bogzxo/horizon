//! Bodies in the water of the scene: what is lighter floats, what is heavier sinks, and all of it goes with the waves. Without
//! water nothing of this runs.

use glam::{DMat3, DVec2, DVec3, Vec3};
use horizon_nature::{Basin, Happening, Happenings, SurfaceType, Waters, What};
use horizon_scene::{EntityId, World};
use rapier3d::dynamics::{RigidBody, RigidBodyHandle};
use rapier3d::geometry::ColliderHandle;

use crate::WaterTouch3D;
use crate::character::MASS;
use crate::convert::{quat, vec3, vector};
use crate::solver::{Kind, Sim, State};
use crate::wet::{DENSITY, Lowest, Surface, Wet};

/// Metres above the surface from which on something is out of the water, and seconds after which it is although it is nearer.
const OUT: f32 = 0.15;
const DRY: f32 = 0.3;
/// Something that floats lies still when it goes by less than so many metres and turns by less than so many radians a second, and
/// both change by less than so much from one second to the next. It may sleep then. What only turns back at the top of its swing
/// is as slow, but not for long.
const STILL: f32 = 0.01;
const STILL_TURN: f32 = 0.02;
const CALM: f32 = 0.05;
/// Something that goes through the surface makes rings all along its way, one in so many seconds, if it gives the water at least so
/// many newton seconds in that time.
const RINGS: f32 = 0.125;
const LEAST: f32 = 0.5;
/// The shortest wave goes 20 times into the length after which waves repeat. Half of one is no longer nearly flat.
const PIECES: f64 = 40.0;
/// The same for the waves that bodies make on calm water, two of whose cells a piece is wide.
const MADE_WAVES: f32 = 20.0;

/// One collider of a body, for the water.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub collider: ColliderHandle,
    /// Its middle in its own space, and how far it reaches from there at most, whichever way it is turned.
    pub middle: Vec3,
    pub reach: f32,
}

/// Something that has come into the water and isn't out of it yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Afloat {
    water: Option<EntityId>,
    /// For how many steps all of it has been above the surface.
    dry: u32,
    /// How fast it went and turned before the last step.
    moved: [Vec3; 2],
    /// How many steps ago it has made a ring.
    ringed: u32,
}

/// Kept from one step to the next for its memory only.
#[derive(Default)]
pub struct Scratch {
    points: Vec<(DVec3, f64)>,
    /// The bodies that somebody stands on, and where.
    loads: Vec<(RigidBodyHandle, Vec3)>,
    parts: Vec<Part>,
    bodies: Vec<(EntityId, f32)>,
    /// Loose pieces of what is broken, by the thing and the number of their group.
    loose: Vec<(EntityId, usize)>,
}

/// What is known of a body from before: the water that it was in, and how fast it went and turned. `None` when nobody knows.
type Known = (Option<EntityId>, Option<[Vec3; 2]>);

/// The waters of this step, and which of them are as they were in the last one.
struct Sea<'a> {
    waters: Option<&'a Waters>,
    basins: &'a [Basin],
    same: Vec<bool>,
    dt: f32,
    pull: f32,
    gravity: Vec3,
}

/// Something that touches the water or is near it.
struct Found {
    water: EntityId,
    above: f32,
    point: Vec3,
    speed: f32,
    /// Where on the surface it stirs the water, and with how many newtons.
    stirs: Option<(Vec3, f32)>,
}

impl Sea<'_> {
    fn highest(&self, basin: &Basin) -> f32 {
        let Some(waters) = self.waters else { return 0.0 };
        waters.table(basin).map_or(0.0, |table| table.highest) + waters.ripples().most_felt(basin.entity)
    }

    /// Whether the surface goes on by itself, so that nothing in it comes to rest for good.
    fn moves(&self, basin: &Basin) -> bool {
        self.highest(basin) > 0.0 || basin.river.as_ref().is_some_and(|river| river.moves())
    }

    /// The water that something in a box of the world is in or over. Where a river flows into a lake it is the higher one.
    fn around(&self, middle: Vec3, low: f32) -> Option<(usize, &Basin)> {
        let there = self.basins.iter().enumerate().filter_map(|(number, basin)| {
            let height = basin.over(middle)?;
            (low < height + self.highest(basin) + OUT).then_some((height, (number, basin)))
        });
        there.max_by(|(a, _), (b, _)| a.total_cmp(b)).map(|(_, found)| found)
    }

    /// See [`Wet::add`].
    fn find(&self, middle: DVec3, low: DVec3, high: DVec3) -> Option<(usize, Surface)> {
        let at = (middle + (low + high) * 0.5).as_vec3();
        let (number, basin) = self.around(at, (middle.y + low.y) as f32)?;
        let waters = self.waters?;
        let (level, flow) = waters.stream(basin, at);
        // A thing lies on the mean of what is below it, and what it makes itself goes up beside it as much as down below it.
        let table = waters.table(basin).map(|table| table.metres);
        let piece = table.or_else(|| (waters.ripples().most_felt(basin.entity) > 0.0 && basin.river.is_none()).then_some(MADE_WAVES));
        let Some(metres) = piece else {
            // A river falls so little along a thing that it is flat there. Its water takes the thing down with it.
            let mut surface = Surface::flat(f64::from(level) - middle.y);
            surface.flow = flow.as_dvec3();
            return Some((number, surface));
        };
        let height = |place: DVec2| {
            let place = DVec3::new(middle.x + place.x, middle.y, middle.z + place.y).as_vec3();
            f64::from(waters.height(basin, place)) - middle.y
        };
        let piece = f64::from(metres) / PIECES;
        let mut surface = Surface::waves(DVec2::new(low.x, low.z), DVec2::new(high.x, high.z), piece, height);
        surface.flow = flow.as_dvec3();
        Some((number, surface))
    }

    /// Whether a ball around something has to do with a water that something new goes on in: it has moved or changed, or it has
    /// waves or flows and the ball is near its surface.
    fn stirs(&self, middle: Vec3, reach: f32) -> bool {
        self.basins.iter().zip(&self.same).any(|(basin, same)| {
            // The level of a river is another one everywhere, so it is asked for only once the rest doesn't rule it out.
            let (highest, moves) = (self.highest(basin), self.moves(basin));
            if *same && !moves || middle.y - reach >= basin.middle.y + highest + OUT {
                return false;
            }
            let (level, depth) = match &basin.river {
                Some(river) => match river.course.at(middle) {
                    Some(spot) => (river.flows(&spot).0, river.depth),
                    None => return false,
                },
                None if basin.holds(middle) => (basin.middle.y, basin.size.y),
                None => return false,
            };
            let near = |up: f32, down: f32| middle.y - reach < level + up && middle.y + reach > level - down;
            moves && near(highest, highest) || !same && near(highest + OUT, depth)
        })
    }

    fn is_same(&self, water: EntityId) -> bool {
        self.basins.iter().zip(&self.same).any(|(basin, same)| *same && basin.entity == water)
    }

    /// The lowest point of something, as others are told of it.
    fn tell(&self, lowest: Lowest, middle: DVec3, moves: [DVec3; 2]) -> Found {
        let goes = moves[0] + moves[1].cross(lowest.place);
        Found {
            water: self.basins[lowest.water].entity,
            above: lowest.above as f32,
            point: (middle + lowest.place - DVec3::Y * lowest.above).as_vec3(),
            speed: (goes.y - lowest.rises).abs() as f32,
            stirs: None,
        }
    }
}

impl State {
    /// Before a step. It gives the bodies in the water the push that belongs to it. Rapier goes on with it as long as a body
    /// sleeps, so one that is woken in the middle of a step is still carried.
    pub fn feel_water(&mut self, world: &World, gravity: Vec3, dt: f32) {
        self.touches.clear();
        self.splashes.clear();
        let waters = world.resources.get::<Waters>();
        let basins = waters.map_or(&[][..], Waters::basins);
        if basins.is_empty() && self.basins.is_empty() && self.afloat.is_empty() {
            return;
        }
        let same: Vec<bool> = basins.iter().map(|basin| self.basins.contains(basin)).collect();
        let stirred = same.contains(&false) || !self.basins.iter().all(|basin| basins.contains(basin));
        let sea = Sea { waters, basins, same, dt, pull: (-gravity.y).max(0.0), gravity };
        let mut scratch = std::mem::take(&mut self.wet);
        self.find_loads(&mut scratch.loads);

        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        ids.extend(self.lively().filter(|(id, record)| record.kind != Kind::Static && !self.lies(*id)).map(|(id, _)| id));
        // What sleeps in water that lies still goes on doing so.
        let everything = stirred || basins.iter().any(|basin| sea.moves(basin));
        if everything {
            ids.extend(self.resting.iter());
        }
        for id in &ids {
            let Some(record) = self.records.get(id) else { continue };
            match record.kind {
                Kind::Character => self.wade(&sea, *id),
                Kind::Dynamic | Kind::Kinematic => {
                    let Some(body) = record.body else { continue };
                    scratch.parts.clear();
                    // Of a thing that is broken its first pieces are what is left of it.
                    let broken = self.breakables.get(id).and_then(|thing| thing.parts_of(0, &mut scratch.parts));
                    let [volume, fills] = broken.unwrap_or_else(|| {
                        let part = |c: &crate::solver::ColliderRecord| Some(Part { collider: c.handle?, middle: Vec3::ZERO, reach: c.reach });
                        scratch.parts.extend(record.colliders.iter().filter_map(part));
                        [record.colliders.iter().map(|c| c.volume).sum(), 1.0]
                    });
                    let known = self.afloat.get(id).map_or((None, None), |known| (known.water, Some(known.moved)));
                    if let Some(found) = self.soak(&sea, known, body, fills, &mut scratch) {
                        self.note_water(&sea, *id, found, volume);
                    }
                }
                Kind::Static => {}
            }
        }
        self.ids = ids;
        self.soak_ragdolls(&sea, &mut scratch);
        self.soak_pieces(&sea, everything, &mut scratch);
        // Somebody who was limp may be gone without having been a body of their own.
        let (records, ragdolls) = (&self.records, &self.ragdolls);
        self.afloat.retain(|id, _| records.contains_key(id) || ragdolls.contains_key(id));
        self.wet = scratch;
        if stirred {
            self.basins.clear();
            self.basins.extend_from_slice(basins);
        }
        self.touches.sort_by_key(|touch| (touch.entity, touch.began));
    }

    /// Finds the bodies that somebody stands on. A character has no weight for rapier, and a raft has to feel it.
    fn find_loads(&self, loads: &mut Vec<(RigidBodyHandle, Vec3)>) {
        loads.clear();
        let characters = self.guided().filter(|(id, record)| record.kind == Kind::Character && !self.lies(*id));
        loads.extend(characters.filter_map(|(_, record)| {
            let (collider, at) = record.character.as_ref()?.stands_on()?;
            let body = self.sim.colliders.get(collider)?.parent()?;
            self.sim.bodies.get(body)?.is_dynamic().then_some((body, at))
        }));
    }

    /// Limp figures. Each of their parts is as heavy for its size as flesh is, however thin its capsule may be.
    fn soak_ragdolls(&mut self, sea: &Sea<'_>, scratch: &mut Scratch) {
        let mut limp = std::mem::take(&mut scratch.bodies);
        limp.clear();
        limp.extend(self.ragdolls.keys().map(|id| (*id, 0.0)));
        let mut bodies = Vec::new();
        for (id, _) in &limp {
            let Some(ragdoll) = self.ragdolls.get(id) else { continue };
            let who = ragdoll.carrier.unwrap_or(*id);
            // How fast each part was is written down nowhere.
            let known = (self.afloat.get(&who).and_then(|known| known.water), None);
            bodies.clear();
            bodies.extend(ragdoll.bodies());
            let (mut nearest, mut volume): (Option<Option<Found>>, f32) = (None, 0.0);
            for (body, collider) in &bodies {
                let sim = &self.sim;
                let Some((mass, shape)) = sim.bodies.get(*body).zip(sim.colliders.get(*collider)).map(|(b, c)| (b.mass(), c.shape())) else {
                    continue;
                };
                let around = shape.compute_local_aabb();
                let reach = around.mins.abs().max(around.maxs.abs()).length();
                let flesh = mass / SurfaceType::Flesh.facts().density;
                let own = shape.mass_properties(1.0).mass();
                let fills = if own > 0.0 { flesh / own } else { 0.0 };
                volume += flesh;
                scratch.parts.clear();
                scratch.parts.push(Part { collider: *collider, middle: Vec3::ZERO, reach });
                let Some(found) = self.soak(sea, known, *body, fills, scratch) else { continue };
                let nearer = match (&nearest, &found) {
                    (Some(Some(known)), Some(found)) => found.above < known.above,
                    (Some(Some(_)), None) => false,
                    _ => true,
                };
                if nearer {
                    nearest = Some(found);
                }
            }
            if let Some(found) = nearest {
                self.note_water(sea, who, found, volume);
            }
        }
        scratch.bodies = limp;
    }

    /// Loose pieces of what is broken, which are bodies of their own and no entities. `all` says whether those that sleep have to be
    /// looked at too. They make rings and sprays, but no script hears of each of them.
    fn soak_pieces(&mut self, sea: &Sea<'_>, all: bool, scratch: &mut Scratch) {
        let mut loose = std::mem::take(&mut scratch.loose);
        loose.clear();
        for (id, thing) in &self.breakables {
            let awake = |body| all || self.sim.bodies.get(body).is_some_and(|body| !body.is_sleeping());
            loose.extend(thing.loose().filter(|(_, body)| awake(*body)).map(|(group, _)| (*id, group)));
        }
        for (id, group) in &loose {
            let Some(thing) = self.breakables.get(id) else { continue };
            scratch.parts.clear();
            let (Some([volume, fills]), Some(body)) = (thing.parts_of(*group, &mut scratch.parts), thing.body_of(*group)) else { continue };
            let was = thing.afloat(*group);
            let known = was.map_or((None, None), |known| (known.water, Some(known.moved)));
            let Some(found) = self.soak(sea, known, body, fills, scratch) else { continue };
            let Some(there) = self.sim.bodies.get(body) else { continue };
            let (mass, moved) = (there.mass(), [vec3(there.linvel()), vec3(there.angvel())]);
            let (now, splash) = go_on(was, found.as_ref(), moved, mass.min(volume * DENSITY as f32), sea.dt);
            if let Some(thing) = self.breakables.get_mut(id) {
                thing.set_afloat(*group, now);
            }
            if let Some((water, at, strength)) = splash {
                self.splash(*id, water, at, volume, strength);
            }
        }
        scratch.loose = loose;
    }

    /// Gives a body what the water does to it. `None` for one that sleeps and is left alone, and `Some(None)` for one that is
    /// nowhere near any water.
    fn soak(&mut self, sea: &Sea<'_>, known: Known, handle: RigidBodyHandle, fills: f32, scratch: &mut Scratch) -> Option<Option<Found>> {
        let sim = &self.sim;
        let body = sim.bodies.get(handle)?;
        let solid = |handle: &ColliderHandle| sim.colliders.get(*handle).filter(|collider| !collider.is_sensor());
        let place = |part: &Part| solid(&part.collider).map(|collider| vec3(*collider.position() * vector(part.middle)));
        if body.is_sleeping() {
            let left = known.0.is_some_and(|water| !sea.is_same(water));
            if !left && !scratch.parts.iter().any(|part| place(part).is_some_and(|at| sea.stirs(at, part.reach))) {
                return None;
            }
        }
        let middle = vec3(body.center_of_mass()).as_dvec3();
        let moves = [vec3(body.linvel()), vec3(body.angvel())];
        let wide = moves.map(|way| way.as_dvec3());
        let is_dynamic = body.is_dynamic();
        let scale = if is_dynamic { body.gravity_scale().max(0.0) } else { 0.0 };
        let near = |part: &&Part| {
            let over = |at: Vec3| sea.basins.iter().any(|basin| at.y - part.reach < basin.middle.y + sea.highest(basin) + OUT);
            place(part).is_some_and(|at| at.is_finite() && over(at))
        };
        let mut wet = Wet::new(middle, wide, f64::from(fills), f64::from(sea.pull * scale), f64::from(sea.dt), &mut scratch.points);
        if middle.is_finite() && wide.iter().all(|way| way.is_finite()) {
            for part in scratch.parts.iter().filter(near) {
                if let Some(collider) = solid(&part.collider) {
                    wet.add(collider.shape(), collider.position(), &|middle, low, high| sea.find(middle, low, high));
                }
            }
        }
        let stirs = wet.stirs().map(|(at, force)| (at.as_vec3(), force as f32));
        let found = wet.lowest.map(|lowest| Found { stirs, ..sea.tell(lowest, middle, wide) });
        if !is_dynamic {
            return Some(found);
        }
        let mut push = None;
        let mut loaded = false;
        if wet.is_in() {
            let mut load = [DVec3::ZERO; 2];
            for (_, at) in scratch.loads.iter().filter(|(on, _)| *on == handle) {
                let weight = (sea.gravity * MASS).as_dvec3();
                load[0] += weight;
                load[1] += (at.as_dvec3() - middle).cross(weight);
                loaded = true;
            }
            push = wet.force(f64::from(body.mass()), inertia(body), (sea.gravity * scale).as_dvec3(), load);
        }
        // Of a limp figure nobody knows how fast each part was.
        let known = known.1.unwrap_or(moves);
        let slow = moves[0].length() < STILL && moves[1].length() < STILL_TURN;
        let calm = (moves[0] - known[0]).length() < CALM * sea.dt && (moves[1] - known[1]).length() < CALM * sea.dt;
        // What lies on the ground of the water rests there as anywhere, if nothing of it is above.
        let floats = push.is_some() && (wet.crosses || !lies(sim, &scratch.parts));
        let waves = floats && scratch.parts.iter().any(|part| place(part).is_some_and(|at| sea.stirs(at, part.reach)));
        let stays = loaded || waves || floats && !(slow && calm);
        let Some(body) = self.sim.bodies.get_mut(handle) else { return Some(found) };
        let had = body.user_force() != vector(Vec3::ZERO) || body.user_torque() != vector(Vec3::ZERO);
        if had {
            body.reset_forces(false);
            body.reset_torques(false);
        }
        if let Some([push, turn]) = push {
            body.add_force(vector(push.as_vec3()), false);
            body.add_torque(vector(turn.as_vec3()), false);
        }
        if stays || body.is_sleeping() && (had || push.is_some()) {
            body.wake_up(true);
        }
        Some(found)
    }

    /// A character walks through water as through air, but it is told of it.
    fn wade(&mut self, sea: &Sea<'_>, id: EntityId) {
        let Some(record) = self.records.get(&id) else { return };
        let Some(walk) = &record.character else { return };
        let feet = record.place.position + walk.feet_from(record.place.rotation);
        let tall = walk.hull.map_or(0.0, |[_, height, ..]| height);
        let volume = record.colliders.iter().map(|c| c.volume).sum();
        let rises = walk.component.velocity.y;
        let found = sea.around(feet + Vec3::Y * tall * 0.5, feet.y).and_then(|(_, basin)| {
            let (height, flow) = sea.waters?.stream(basin, feet);
            let (speed, above, point) = ((rises - flow.y).abs(), feet.y - height, feet.with_y(height));
            // As a post pushes the water aside that is dragged through it.
            let wide = walk.hull.map_or(0.0, |[radius, ..]| radius * 2.0);
            let force = 0.5 * DENSITY as f32 * wide * -above * (walk.component.velocity - flow).with_y(0.0).length_squared();
            let stirs = (above < 0.0 && -above < tall).then_some((point, force));
            Some(Found { water: basin.entity, above, point, speed, stirs })
        });
        self.note_water(sea, id, found, volume);
    }

    /// Says when something comes into the water and when it is out again. `volume` is that of all of it.
    fn note_water(&mut self, sea: &Sea<'_>, id: EntityId, found: Option<Found>, volume: f32) {
        let moved = self.records.get(&id).and_then(|record| self.sim.bodies.get(record.body?));
        let moved = moved.map_or([Vec3::ZERO; 2], |body| [vec3(body.linvel()), vec3(body.angvel())]);
        let known = self.afloat.get(&id).copied();
        let is_in = found.as_ref().is_some_and(|found| found.above < 0.0);
        let dry = known.map_or(0, |known| if is_in { 0 } else { known.dry + 1 });
        if let Some(water) = known.and_then(|known| known.water) {
            let there = found.as_ref().filter(|found| found.water == water);
            // A tick is no exact part of a second.
            let is_out = there.is_none_or(|found| found.above >= OUT || !is_in && dry as f32 * sea.dt > DRY - 0.5 * sea.dt);
            if is_out {
                self.afloat.remove(&id);
                let place = self.records.get(&id).map_or(Vec3::ZERO, |record| record.place.position);
                let (point, speed) = there.or(found.as_ref()).map_or((place, moved[0].y.abs()), |found| (found.point, found.speed));
                self.tell_touch(WaterTouch3D { entity: id, water, began: false, point, speed }, volume);
            }
        }
        if let Some(own) = self.afloat.get_mut(&id) {
            (own.dry, own.moved, own.ringed) = (dry, moved, own.ringed.saturating_add(1));
            let strength = found.as_ref().and_then(|found| found.stirs).map(|(at, force)| (at, force * RINGS));
            if let Some((at, strength)) = strength.filter(|(_, strength)| *strength > LEAST && own.ringed as f32 * sea.dt >= RINGS) {
                own.ringed = 0;
                let water = own.water;
                self.splash(id, water, at, volume, strength);
            }
        } else if let Some(found) = found.filter(|_| is_in) {
            self.afloat.insert(id, Afloat { water: Some(found.water), dry: 0, moved, ringed: 0 });
            let Found { water, point, speed, .. } = found;
            self.tell_touch(WaterTouch3D { entity: id, water, began: true, point, speed }, volume);
        }
    }

    fn tell_touch(&mut self, touch: WaterTouch3D, volume: f32) {
        self.touches.push(touch);
        let mass = match self.records.get(&touch.entity) {
            Some(record) if record.kind == Kind::Dynamic => {
                record.body.and_then(|body| self.sim.bodies.get(body)).map_or(0.0, |body| body.mass())
            }
            Some(record) if record.kind == Kind::Character => MASS,
            _ => volume * DENSITY as f32,
        };
        // Nothing takes more water along than it has room for.
        let strength = touch.speed * mass.min(volume * DENSITY as f32);
        self.splash(touch.entity, Some(touch.water), touch.point, volume, strength);
    }

    fn splash(&mut self, by: EntityId, on: Option<EntityId>, place: Vec3, volume: f32, strength: f32) {
        // Of a ball that is as large.
        let size = 0.62 * volume.max(0.0).cbrt();
        self.splashes.push(Happening { what: What::Splash, place, size, strength, made_of: SurfaceType::Auto, on, by: Some(by) });
    }

    /// Puts what went in and out among what has happened, if somebody wants to know.
    pub fn tell_splashes(&mut self, world: &mut World) {
        if !self.splashes.is_empty()
            && let Some(all) = world.resources.get_mut::<Happenings>()
        {
            self.splashes.drain(..).for_each(|splash| all.tell(splash));
        }
    }
}

/// How hard a body is to turn, about the axes of the world. `None` for one that never turns.
fn inertia(body: &RigidBody) -> Option<DMat3> {
    if body.is_rotation_locked().contains(&true) {
        return None;
    }
    let own = &body.mass_properties().local_mprops;
    let light = vec3(own.inv_principal_inertia).as_dvec3();
    if !(light.min_element() > 0.0 && light.is_finite()) {
        return None;
    }
    let turn = (quat(*body.rotation()) * quat(own.principal_inertia_local_frame)).as_dquat().normalize();
    let axes = DMat3::from_quat(turn);
    Some(axes * DMat3::from_diagonal(light.recip()) * axes.transpose())
}

/// What has become of a piece in the water, and where on which water it splashes, with how many newton seconds. `takes` are the
/// kilograms of water that it can take along.
#[allow(clippy::type_complexity)]
fn go_on(
    was: Option<Afloat>,
    found: Option<&Found>,
    moved: [Vec3; 2],
    takes: f32,
    dt: f32,
) -> (Option<Afloat>, Option<(Option<EntityId>, Vec3, f32)>) {
    let is_in = found.is_some_and(|found| found.above < 0.0);
    let Some(was) = was else {
        let Some(found) = found.filter(|_| is_in) else { return (None, None) };
        let now = Afloat { water: Some(found.water), dry: 0, moved, ringed: 0 };
        let strength = found.speed * takes;
        return (Some(now), (strength > LEAST).then_some((now.water, found.point, strength)));
    };
    let mut now = Afloat { dry: if is_in { 0 } else { was.dry + 1 }, moved, ringed: was.ringed.saturating_add(1), ..was };
    let there = found.filter(|found| was.water == Some(found.water));
    // A piece that goes from a river into its lake comes into that in the next step.
    if there.is_none_or(|found| found.above >= OUT || !is_in && now.dry as f32 * dt > DRY - 0.5 * dt) {
        return (None, None);
    }
    let rings = there.and_then(|found| found.stirs).map(|(at, force)| (now.water, at, force * RINGS));
    let rings = rings.filter(|(.., strength)| *strength > LEAST && now.ringed as f32 * dt >= RINGS);
    if rings.is_some() {
        now.ringed = 0;
    }
    (Some(now), rings)
}

/// Whether one of these colliders touches something.
fn lies(sim: &Sim, parts: &[Part]) -> bool {
    let mut pairs = parts.iter().flat_map(|part| sim.narrow.contact_pairs_with(part.collider));
    pairs.any(|pair| pair.has_any_active_contact())
}
