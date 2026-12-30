//! Where agents find their paths. Every [`NavMesh3D`] keeps the ground of its box, made of what stands still in physics, and makes
//! those parts of it again in which something has changed.

use std::collections::BTreeSet;
use std::ops::Bound::{Excluded, Unbounded};

use glam::{Vec2, Vec3};
use horizon_walk::{Figure, Flood, Ground, Tile, WalkError};
use serde::{Deserialize, Serialize};

use crate::nature::{Basin, WaterShape3D, Waters, turns};
use crate::physics3d::{ALL_LAYERS, GroundWanted, Physics3D, WalkSeen, place};
use crate::scene::{Component, Context, EntityId, World};

/// After physics, which knows what has changed, and before whoever comes next.
const TURN: u32 = turns::PHYSICS + 50;
/// Units of work in one tick, for all areas together. The tile that goes over it is still finished.
const WORK: u64 = 600_000;
/// Tiles that a new area makes at once, so that a scene of usual size has its ground from the first moment. The others come
/// in the ticks after that.
const AT_ONCE: u32 = 256;
/// Metres by which a water has to rise or sink before anybody walks in another place because of it.
const RISES: f32 = 0.1;
/// Metres below the bottom of a water that still count as in it.
const DEEPER: f32 = 0.5;
/// Sides of a round pond.
const SIDES: usize = 16;

/// The ground on which each [`NavMeshAgent3D`](super::NavMeshAgent3D) in a box finds its path. Somebody larger needs a nav mesh of their own.
///
/// The entity is in the middle of the box, which lies along the axes of the world however the entity is turned. The ground is
/// what stands still and has a collider, and so is a body that has come to rest. When a wall breaks, a door opens or a water
/// rises, the way follows. A box that moves makes all of its ground again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavMesh3D {
    /// Metres from one side to the other. It has to be high enough for every floor in it.
    pub size: Vec3,
    /// Metres from the middle of an agent to its side. They keep that far from walls.
    pub radius: f32,
    /// Metres an agent needs above the ground.
    pub height: f32,
    /// Metres of the highest step they take.
    pub step_height: f32,
    /// The steepest ground they walk on.
    pub slope_limit: f32,
    /// Metres of water in which they still walk. They go around what is deeper.
    pub wade_depth: f32,
    /// The layers of the colliders that are ground or obstacles.
    pub layer: u32,
}

impl Default for NavMesh3D {
    fn default() -> Self {
        let Figure { radius, height, step_height, slope_limit } = Figure::default();
        Self { size: Vec3::new(60.0, 12.0, 60.0), radius, height, step_height, slope_limit, wade_depth: 0.6, layer: ALL_LAYERS }
    }
}

impl Component for NavMesh3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.resources.get_or_default::<NavMeshes3D>().asked.push(ctx.entity);
        ctx.commands.every_fixed::<NavMeshes3D>(TURN, NavMeshes3D::tick);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// What the ground of an area depends on besides what lies in it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Look {
    low: Vec3,
    high: Vec3,
    figure: Figure,
    wade_depth: f32,
    layer: u32,
}

impl Look {
    fn of(world: &World, id: EntityId) -> Option<Self> {
        let area = world.get::<NavMesh3D>(id)?;
        let middle = Vec3::from(world.world_matrix(id)?.translation);
        let half = area.size * 0.5;
        let figure =
            Figure { radius: area.radius, height: area.height, step_height: area.step_height, slope_limit: area.slope_limit };
        Some(Self { low: middle - half, high: middle + half, figure, wade_depth: area.wade_depth, layer: area.layer })
    }
}

/// The ground of one [`NavMesh3D`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Area {
    pub entity: EntityId,
    look: Look,
    /// `None` when there can't be one with this look.
    ground: Option<Ground>,
    /// The waters as the ground was made with them.
    waters: Vec<Basin>,
    /// The tiles that have to be made, and the last one that was. The others have their turn before it comes again.
    left: BTreeSet<Tile>,
    last: Option<Tile>,
    /// How many more are made without counting the work.
    at_once: u32,
    /// Whether every tile was made once.
    pub begun: bool,
    /// Changes whenever a tile becomes another one.
    pub version: u32,
    /// Whether its entity has asked in this tick.
    on: bool,
    /// Whether somebody was told of a tile that couldn't be made.
    told: bool,
    /// How much of the changes in physics is known. After going back to a snapshot it isn't there, and physics knows it.
    #[serde(skip)]
    seen: Option<WalkSeen>,
}

impl Area {
    fn new(entity: EntityId, look: Look, physics: &Physics3D) -> (Self, Option<WalkError>) {
        let (ground, error) = match Ground::new(look.low, look.high, look.figure) {
            Ok(ground) => (Some(ground), None),
            Err(error) => (None, Some(error)),
        };
        let left = ground.iter().flat_map(Ground::tiles).collect();
        let area = Self {
            entity,
            look,
            ground,
            waters: Vec::new(),
            left,
            last: None,
            at_once: AT_ONCE,
            begun: false,
            version: 0,
            on: true,
            told: false,
            seen: Some(physics.walk_seen()),
        };
        (area, error)
    }

    pub fn ground(&self) -> Option<&Ground> {
        self.ground.as_ref()
    }

    pub fn layer(&self) -> u32 {
        self.look.layer
    }

    /// Whether something still has to be made.
    pub fn is_behind(&self) -> bool {
        !self.left.is_empty()
    }

    /// Finds the tiles in which something has changed since the last tick.
    fn look_around(&mut self, physics: &Physics3D, waters: &[&Basin]) {
        let Some(ground) = &self.ground else { return };
        match physics.walk_changes(&mut self.seen) {
            Some(boxes) => boxes.into_iter().for_each(|(low, high)| self.left.extend(ground.touched(low, high))),
            None => self.left.extend(ground.tiles()),
        }

        let wade = self.look.wade_depth;
        let near = |basin: &&&Basin| {
            let (low, high) = around(basin);
            low.cmple(self.look.high).all() && high.cmpge(self.look.low).all()
        };
        // Both are in the order of their entities.
        let mut before = std::mem::take(&mut self.waters).into_iter().peekable();
        for &now in waters.iter().filter(near) {
            while let Some(gone) = before.next_if(|basin| basin.entity < now.entity) {
                self.left.extend(tiles_in(ground, &gone));
            }
            let Some(known) = before.next_if(|basin| basin.entity == now.entity) else {
                self.left.extend(tiles_in(ground, now));
                self.waters.push(now.clone());
                continue;
            };
            if is_elsewhere(&known, now) {
                self.left.extend(tiles_in(ground, &known).chain(tiles_in(ground, now)));
                self.waters.push(now.clone());
                continue;
            }
            let [from, to] = [&known, now].map(level);
            if (from - to).abs() < RISES {
                self.waters.push(known);
                continue;
            }
            // Only where there is ground between the two shores. A river goes down on its way, so there it is all of its height.
            let (low, high) = match now.river {
                Some(_) => (now.bottom(), now.middle.y.max(known.middle.y)),
                None => (from.min(to), from.max(to)),
            };
            let matters = |[lowest, highest]: [f32; 2]| lowest <= high - wade && highest >= low - wade;
            let matters = |tile: &Tile| ground.heights(*tile).is_some_and(matters);
            self.left.extend(tiles_in(ground, now).filter(matters));
            self.waters.push(now.clone());
        }
        before.for_each(|gone| self.left.extend(tiles_in(ground, &gone)));
    }

    /// Makes one tile and gives the work of it, `None` when there is none left.
    fn make_one(&mut self, physics: &Physics3D, triangles: &mut Vec<[Vec3; 3]>) -> Option<Result<u64, WalkError>> {
        let ground = self.ground.as_mut()?;
        let after = self.last.and_then(|last| self.left.range((Excluded(last), Unbounded)).next());
        let tile = *after.or_else(|| self.left.first())?;
        self.left.remove(&tile);
        self.last = Some(tile);

        let (low, high) = ground.around(tile);
        triangles.clear();
        // Somebody would find room between layers that are further apart than they are high.
        let wanted = GroundWanted { mask: self.look.layer, spacing: self.look.figure.height * 0.5, lying: true };
        physics.ground_triangles(low, high, wanted, |_, corners| triangles.push(corners));
        let mut floods = Vec::new();
        self.waters.iter().for_each(|basin| flood(basin, self.look.wade_depth, (low, high), &mut floods));
        let made = match ground.make(tile, triangles, &floods) {
            Ok(made) => made,
            Err(error) => return Some(Err(error)),
        };
        if made.begins_anew {
            self.left.extend(ground.tiles());
        }
        if made.changed {
            self.version = self.version.wrapping_add(1);
        }
        self.begun |= self.left.is_empty();
        Some(Ok(made.work))
    }
}

/// The box around a water. The top of a river is its highest place.
fn around(basin: &Basin) -> (Vec3, Vec3) {
    let half = Vec2::new(basin.size.x, basin.size.z) * 0.5;
    let half = (basin.along * half.x).abs() + (basin.along.perp() * half.y).abs();
    let half = Vec3::new(half.x, 0.0, half.y);
    ((basin.middle - half).with_y(basin.bottom() - DEEPER), basin.middle + half)
}

fn tiles_in(ground: &Ground, basin: &Basin) -> impl Iterator<Item = Tile> + use<> {
    let (low, high) = around(basin);
    ground.touched(low, high)
}

/// Whether a water has another place or shape now, whatever its level.
fn is_elsewhere(a: &Basin, b: &Basin) -> bool {
    let course = |basin: &Basin| basin.river.as_ref().map(|river| (river.course.clone(), river.depth));
    let place = |basin: &Basin| (basin.middle.with_y(0.0), basin.along, basin.size.x, basin.size.z, basin.shape);
    course(a) != course(b) || a.river.is_none() && (place(a) != place(b) || a.size.y != b.size.y)
}

/// How high a water stands, without waves. For a river it is how far it has risen.
fn level(basin: &Basin) -> f32 {
    let Some(river) = &basin.river else { return basin.middle.y };
    let middle = crate::nature::Spot { level: 0.0, along: Vec3::ZERO, across: 0.0, share: 1.0, gone: river.course.length() * 0.5, fallen: 0.0, runs: [1.0, 0.0] };
    river.flows(&middle).0
}

/// Where a water is too deep to walk in, as far as it reaches into a box.
fn flood(basin: &Basin, wade_depth: f32, (low, high): (Vec3, Vec3), into: &mut Vec<Flood>) {
    let mut add = |corners: Vec<Vec2>, bottom: f32, top: f32| {
        let reaches = |at: fn(&Vec2) -> f32, low: f32, high: f32| {
            corners.iter().map(at).fold(f32::MAX, f32::min) <= high && corners.iter().map(at).fold(f32::MIN, f32::max) >= low
        };
        let (from, to) = (bottom - DEEPER, top - wade_depth.max(0.0));
        if from <= to && from <= high.y && to >= low.y && reaches(|c| c.x, low.x, high.x) && reaches(|c| c.y, low.z, high.z) {
            into.push(Flood { corners, low: from, high: to });
        }
    };
    let flat = |place: Vec3| Vec2::new(place.x, place.z);
    if let Some(river) = &basin.river {
        for piece in river.course.cuts().windows(2) {
            // The banks on both sides, once around.
            let [one, other] = [&piece[0], &piece[1]].map(|cut| [-1.0, 1.0].map(|side| flat(cut.at) + cut.along.perp() * cut.half * side));
            let rest = (piece[0].at.y + piece[1].at.y) * 0.5;
            let gone = (piece[0].gone + piece[1].gone) * 0.5;
            let spot = crate::nature::Spot { level: rest, along: Vec3::ZERO, across: 0.0, share: 1.0, gone, fallen: 0.0, runs: [1.0, 0.0] };
            add(vec![one[0], one[1], other[1], other[0]], rest - river.depth, river.flows(&spot).0);
        }
        return;
    }
    let half = Vec2::new(basin.size.x, basin.size.z) * 0.5;
    let at = |own: Vec2| flat(basin.middle) + basin.along * own.x + basin.along.perp() * own.y;
    let corners = match basin.shape {
        WaterShape3D::Box => [Vec2::new(-1.0, -1.0), Vec2::new(1.0, -1.0), Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0)].map(|c| at(c * half)).to_vec(),
        WaterShape3D::Disc => circle().map(|corner| at(corner * half)).collect(),
    };
    add(corners, basin.bottom(), basin.middle.y);
}

/// Corners once around a circle. They are halved out of a square, because a sine may have another last bit elsewhere.
fn circle() -> impl Iterator<Item = Vec2> {
    let mut corners = vec![Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];
    while corners.len() < SIDES {
        let between = |at: usize| (corners[at] + corners[(at + 1) % corners.len()]).normalize();
        corners = (0..corners.len()).flat_map(|at| [corners[at], between(at)]).collect();
    }
    corners.into_iter()
}

/// The grounds of all areas of a [`World`]. Among its resources.
#[derive(Default, Serialize, Deserialize)]
pub struct NavMeshes3D {
    /// By their entity.
    areas: Vec<Area>,
    /// Which area comes first in the next tick, so that one with much to do doesn't keep the others waiting.
    first: u32,
    #[serde(skip)]
    asked: Vec<EntityId>,
    #[serde(skip)]
    triangles: Vec<[Vec3; 3]>,
}

/// Why somebody has no ground to walk on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoGround {
    /// No area holds the place.
    Outside,
    /// The figure is too large for all that do.
    TooLarge,
}

impl NavMeshes3D {
    fn tick(world: &mut World, _: f32) {
        let _slow = crate::core::diagnostics::SlowRender::scope("navigation meshes", "bring up to date");
        world.resources.get_or_default::<Self>();
        let said = world.with_resource::<Self, _>(|world, ways| ways.go_on(world)).unwrap_or_default();
        if let Some(physics) = world.resources.get_mut::<Physics3D>() {
            said.into_iter().for_each(|(id, message)| physics.report(id, message));
        }
    }

    fn go_on(&mut self, world: &World) -> Vec<(EntityId, String)> {
        let (mut said, mut asked) = (Vec::new(), std::mem::take(&mut self.asked));
        // An entity may have two, and the order must not depend on who had its turn first.
        asked.sort_unstable();
        asked.dedup();
        // One that is switched off keeps its ground for the time when it is on again.
        self.areas.retain_mut(|area| {
            area.on = asked.binary_search(&area.entity).is_ok();
            area.on || world.get::<NavMesh3D>(area.entity).is_some()
        });
        let Some(physics) = world.resources.get::<Physics3D>() else {
            // Without physics nothing is there to walk on.
            self.areas.clear();
            asked.clear();
            self.asked = asked;
            return said;
        };
        for id in asked.drain(..) {
            let Some(look) = Look::of(world, id) else { continue };
            let at = self.areas.binary_search_by_key(&id, |area| area.entity);
            if at.is_ok_and(|at| self.areas[at].look == look) {
                continue;
            }
            let (area, error) = Area::new(id, look, physics);
            said.extend(error.map(|error| (id, problem(world, id, &error))));
            match at {
                Ok(at) => self.areas[at] = area,
                Err(at) => self.areas.insert(at, area),
            }
        }
        self.asked = asked;
        if self.areas.is_empty() {
            return said;
        }

        let mut waters: Vec<&Basin> = world.resources.get::<Waters>().map_or(&[][..], Waters::basins).iter().collect();
        waters.sort_by_key(|basin| basin.entity);
        self.areas.iter_mut().for_each(|area| area.look_around(physics, &waters));

        let (count, mut work) = (self.areas.len(), 0);
        for number in 0..count {
            let area = &mut self.areas[(self.first as usize + number) % count];
            while area.on && (area.at_once > 0 || work < WORK) {
                let Some(made) = area.make_one(physics, &mut self.triangles) else { break };
                match made {
                    Ok(units) if area.at_once == 0 => work += units,
                    Ok(_) => area.at_once -= 1,
                    Err(error) => {
                        // What it cost is unknown, so nothing else comes in this tick.
                        (work, area.at_once) = (WORK, 0);
                        if !std::mem::replace(&mut area.told, true) {
                            said.push((area.entity, problem(world, area.entity, &error)));
                        }
                    }
                }
            }
            if !area.is_behind() {
                area.at_once = 0;
            }
        }
        self.first = (self.first + 1) % count as u32;
        said
    }

    /// The ground of the [`NavMesh3D`] of an entity, as it was after the last tick.
    pub fn ground(&self, area: EntityId) -> Option<&Ground> {
        self.area(area)?.ground()
    }

    /// All grounds that are there, by the entities of their areas.
    pub fn grounds(&self) -> impl Iterator<Item = (EntityId, &Ground)> {
        self.areas.iter().filter(|area| area.on).filter_map(|area| Some((area.entity, area.ground()?)))
    }

    pub(super) fn area(&self, entity: EntityId) -> Option<&Area> {
        let at = self.areas.binary_search_by_key(&entity, |area| area.entity).ok()?;
        Some(&self.areas[at]).filter(|area| area.on)
    }

    /// The area whose ways fit best for somebody with their feet at a place: the narrowest one they fit into, and of those the
    /// smallest one.
    pub(super) fn area_for(&self, feet: Vec3, radius: f32, height: f32) -> Result<&Area, NoGround> {
        let mut found: Result<&Area, NoGround> = Err(NoGround::Outside);
        for area in self.areas.iter().filter(|area| area.on) {
            let Some(ground) = area.ground() else { continue };
            let figure = ground.figure();
            // Feet may be a little below the ground they stand on.
            if !ground.holds(feet + Vec3::Y * 0.1) && !ground.holds(feet) {
                continue;
            }
            if figure.radius + 0.01 < radius || figure.height + 0.01 < height {
                found = found.map_err(|_| NoGround::TooLarge);
                continue;
            }
            let size = |area: &Area| (area.look.figure.radius, (area.look.high - area.look.low).element_product());
            if found.is_ok_and(|best| size(best) <= size(area)) {
                continue;
            }
            found = Ok(area);
        }
        found
    }
}

fn problem(world: &World, id: EntityId, error: &WalkError) -> String {
    let name = world.entity(id).map_or("", |entity| entity.name.as_str());
    match error {
        WalkError::TooMuch => format!("NavMesh3D of '{name}': a section is too complex and has no navigation: {error}. Use simpler colliders there or a different `layer`."),
        _ => format!("The NavMesh3D of '{name}' has no walkable area: {error}."),
    }
}
