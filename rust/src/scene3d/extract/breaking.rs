//! What has broken, see [`Breakable3D`]. Its pieces are one instance of their own, whose bones are where physics says. It is there
//! from the start, so that its mesh is loaded, and shown from the frame on in which the thing itself no longer is. And the dust
//! that flies up.

use std::cmp::Ordering;

use glam::Vec2;

use super::*;
use crate::assets3d::{PiecesOf, Whole};
use crate::blockout3d::pieces::INTERIOR;
use crate::components3d::{Breakable3D, MaterialMaps3D, Pieces3D, Puff};
use crate::nature::{RisesFrom, WeatherNow, Waters};
use crate::physics3d::{ALL_LAYERS, Physics3D};
use crate::render3d::Soon;
use crate::render3d::nanite::MeshAsset;
use crate::render3d::particles::{Emitter, Floor, Lands, Look, NO_GROUND, Shape as From};

/// The pieces of something, and what they take from it.
#[derive(Clone, PartialEq)]
pub(super) struct InPieces {
    pub of: Arc<PiecesOf>,
    /// The model that it was.
    pub model: Option<Mesh3D>,
    pub interior: AssetPath,
}

impl InPieces {
    /// Whether it was a block. The names of its slots are those of its materials.
    pub fn is_block(&self) -> bool {
        matches!(self.of.of, Whole::Block(_))
    }

    /// The material of the cracks if nobody has chosen another one.
    pub fn picture(&self, slot: &str) -> Option<Material3D> {
        let has = slot == INTERIOR && !self.interior.is_empty();
        has.then(|| Material3D { maps: MaterialMaps3D { base_color: self.interior.clone(), ..Default::default() }, roughness: 0.95, ..Default::default() })
    }
}

/// Whether something in pieces was seen whole, and how dry the faces of its cracks still are. They are dry at first, and then the
/// rain gets to them.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Crack {
    was_whole: bool,
    /// From 1 to 0.
    dry: f32,
    /// When it was looked at last.
    at: f64,
    /// The mesh whose pieces are shown.
    shown: Option<MeshHandle>,
    /// Since when they wait for their geometry, and for how many frames.
    waits: Option<(f64, u32)>,
    /// The ball around all of it, and by how much its mesh is scaled. `None` while nobody may see it.
    ball: Option<(Vec3, f32, f32)>,
    /// The same ball as the mesh has it, and which version of which mesh that is.
    rest: Option<((MeshHandle, u32), (Vec3, f32))>,
}

/// The ball around all pieces while they hold together. In their mesh they lie side by side, and only their bones put them where they belong.
fn ball_at_rest(mesh: &dyn MeshAsset) -> (Vec3, f32) {
    let header = mesh.header();
    let (low, high) = match mesh.rig() {
        Some(rig) => rig.bounds_of(&rig.bones_of(&rig.joints_of(&rig.rest()))),
        None => (header.bounds_min.into(), header.bounds_max.into()),
    };
    ((low + high) * 0.5, (high - low).length() * 0.5)
}

/// Seconds that something which has broken stays whole at most because the geometry of its pieces isn't there. By then holes are better
/// than something that doesn't break. As long as nothing at all can be drawn of them it stays whole, or it would be gone.
const WAITS: f64 = 0.1;
/// The same in frames, for an editor in which time stands still.
const FRAMES: u32 = 30;

impl Crack {
    /// Seconds until a cloudburst has made it as wet as all around it, and until damp air alone has.
    const RAIN: f32 = 6.0;
    const AIR: f32 = 30.0;

    /// In steps, so that its material isn't another one in each frame.
    pub fn dry(&self) -> f32 {
        (self.dry * 63.0).ceil() / 63.0
    }

    /// Whether the pieces are shown now, which stays so. `mesh` is theirs, or `None` if they can't be shown or aren't to be.
    fn comes(&mut self, mesh: Option<MeshHandle>, is_ready: impl FnOnce(MeshHandle) -> bool, is_absent: impl FnOnce(MeshHandle) -> bool, time: f64) -> bool {
        let Some(mesh) = mesh else {
            (self.shown, self.waits) = (None, None);
            return false;
        };
        if self.shown != Some(mesh) {
            let (since, frames) = self.waits.unwrap_or((time, 0));
            // Time that goes back was undone.
            let is_over = !(0.0..WAITS).contains(&(time - since)) || frames >= FRAMES;
            if !is_ready(mesh) && (!is_over || is_absent(mesh)) {
                self.waits = Some((since, frames.saturating_add(1)));
                return false;
            }
            (self.shown, self.waits) = (Some(mesh), None);
        }
        true
    }

    /// Goes on to this time. `true` if it looks another way since.
    fn go_on(&mut self, is_broken: bool, rain: f32, time: f64) -> bool {
        let before = self.dry();
        let passed = (time - std::mem::replace(&mut self.at, time)).max(0.0) as f32;
        if !is_broken {
            (self.was_whole, self.dry) = (true, 0.0);
        } else if std::mem::take(&mut self.was_whole) {
            self.dry = 1.0;
        } else {
            self.dry = (self.dry - passed * (rain / Self::RAIN + 1.0 / Self::AIR)).max(0.0);
        }
        self.dry() != before
    }
}

impl Extractor3D {
    /// Brings the pieces of an entity up to date. `true` if they are shown instead of it.
    pub(super) fn break_up(&mut self, walk: &Walk<'_>, id: EntityId, entity: &Entity, place: &mut dyn FnMut() -> (bool, Option<Affine3>)) -> bool {
        let kind = TypeId::of::<Breakable3D>();
        let Some(info) = entity.component_infos().find(|info| info.type_id == kind) else { return false };
        let of = walk.world.resources.get::<Pieces3D>().and_then(|all| all.of(id));
        let (Some(breaks), Some(of), (shown, Some(matrix))) = (walk.world.component::<Breakable3D>(info.id), of, place()) else {
            return false;
        };
        let model = match of.of {
            Whole::Model(_) => entity.enabled_components::<Mesh3D>().find(|mesh| !mesh.asset.is_empty()),
            Whole::Block(_) | Whole::Made(_) => None,
        };
        let same = |old: &InPieces| (Arc::ptr_eq(&old.of, of) || old.of == *of) && old.model.as_ref() == model && old.interior == breaks.interior;
        let at = self.slot(info.id, |shape| matches!(shape, Shape::Pieces(old) if same(old)), || {
            Shape::Pieces(Box::new(InPieces { of: of.clone(), model: model.cloned(), interior: breaks.interior.clone() }))
        });
        let mesh = self.slots[at].as_ref().and_then(|slot| slot.mesh);
        // Without a mesh the thing stands there whole for a moment longer, which is better than a hole. So it does without the
        // geometry, of which only a few pages are always there.
        let ready = mesh.and_then(|mesh| {
            let (version, ready) = self.meshes.get(mesh);
            Some(((mesh, version), ready?))
        });
        let known = self.slots[at].as_ref().and_then(|slot| slot.crack.rest);
        // It takes a look at every bone, and most frames have the mesh of the last one.
        let rest = ready.map(|(which, ready)| known.filter(|known| known.0 == which).unwrap_or_else(|| (which, ball_at_rest(&*ready.mesh))));
        let can = shown && model.is_none_or(|mesh| mesh.visible);
        let mesh = ready.map(|((mesh, _), _)| mesh).filter(|_| breaks.is_broken());
        let mut there = false;
        if let Some(slot) = &mut self.slots[at] {
            there = slot.crack.comes(mesh, |mesh| !can || self.link.are_ready([number(mesh, at)]), |mesh| self.link.lacks(number(mesh, at)), self.time);
            slot.crack.rest = rest;
            slot.crack.ball = rest.filter(|_| can).map(|(_, (middle, radius))| {
                let whole = Affine3 { matrix3: matrix.matrix3 * glam::Mat3::from_diagonal(slot.scale), ..matrix };
                let scale = largest_scale(&whole);
                (whole.transform_point3(middle), radius * scale, scale)
            });
            if slot.crack.waits.is_some() {
                self.visits.next_time(id);
            }
        }
        self.ahead.add(at);
        let rain = self.sky_of_frame(walk.world).map_or(0.0, |now| now.rain);
        if let Some(slot) = &mut self.slots[at] {
            if slot.crack.go_on(there, rain, self.time) {
                // Its materials are made again.
                slot.version = 0;
            }
            if slot.crack.dry > 0.0 {
                self.visits.next_time(id);
            }
        }
        self.instance(walk, entity, at, matrix, can && there);
        there
    }

    /// Lists what is whole and may break soon, so that the geometry of its pieces is read before.
    pub(super) fn look_for_breakables(&mut self, world: &World, views: &[ViewRequest3D], own: Option<Camera>) {
        let is_chosen = world.resources.get::<Pieces3D>().is_some_and(Pieces3D::is_looked_at);
        let Ahead { places, soon, near } = &mut self.ahead;
        places.sort_unstable();
        places.dedup();
        near.clear();
        soon.clear();
        places.retain(|at| {
            let slot = self.slots.get(*at as usize).and_then(Option::as_ref).filter(|slot| matches!(slot.shape, Shape::Pieces(_)));
            let Some(slot) = slot else { return false };
            let (Some(mesh), Some((middle, radius, scale)), None) = (slot.mesh, slot.crack.ball, slot.crack.shown) else { return true };
            let eyes = views.iter().filter_map(|view| view.camera.or(own));
            let gap = eyes.map(|eye| eye.position.distance(middle) - radius).fold(f32::INFINITY, f32::min);
            let now = slot.crack.waits.is_some();
            if now || is_chosen || gap < NEAR {
                near.push((gap, Soon { id: number(mesh, *at as usize), mesh, middle, radius, scale, now }));
            }
            true
        });
        // What waits goes first, and then what is nearest.
        let order = |a: &(f32, Soon), b: &(f32, Soon)| b.1.now.cmp(&a.1.now).then(a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
        near.sort_by(order);
        soon.extend(near.iter().take(SOON).map(|(_, soon)| *soon));
    }
}

/// Metres from the camera within which something may break in the next second or two, also behind it.
const NEAR: f32 = 40.0;
/// So many things at most have their geometry read ahead.
const SOON: usize = 256;

/// A number for the pieces in a place that is another one as soon as they are others.
fn number(mesh: MeshHandle, at: usize) -> u64 {
    u64::from(mesh.0) << 32 | at as u64
}

/// What is whole and may break.
#[derive(Default)]
pub(super) struct Ahead {
    /// The slots of all pieces, some of which may be gone.
    places: Vec<u32>,
    /// Those near the camera in this frame.
    pub soon: Vec<Soon>,
    near: Vec<(f32, Soon)>,
}

impl Ahead {
    fn add(&mut self, at: usize) {
        // One that moves comes in every frame. Doubles go when the list is looked at.
        if self.places.last() != Some(&(at as u32)) {
            self.places.push(at as u32);
        }
    }
}

/// Nobody else has these numbers, because the emitters of a scene count from 1 and the weather from the last one down.
const FIRST_ID: u64 = u64::MAX / 2;
/// Clouds and splinters that are in the air at once. With more, the oldest thin out.
const MOST: usize = 36;
/// Seconds that one of them takes to thin out. One that is gone from one frame to the next is seen as a flicker.
const THINS: f64 = 0.7;
/// Those in the air together with those that thin out. While there are so many, nothing more rises.
const ALL: usize = 72;
/// Seconds after which nobody wants to see a burst any more that was not rendered in time.
const LATE: f64 = 0.25;
/// Metres a second in every second.
const PULL: f32 = 9.81;

/// How one of them looks.
struct Rises {
    count: f32,
    lifetime: f32,
    speed: f32,
    size: [f32; 2],
    color: [f32; 4],
    pull: f32,
    drag: f32,
    turbulence: f32,
    look: Look,
    lands: Lands,
    stretch: f32,
}

/// Slow and soft, and it hangs in the air.
const CLOUD: Rises = Rises {
    count: 14.0,
    lifetime: 1.8,
    speed: 1.4,
    size: [0.35, 1.1],
    color: [0.62, 0.6, 0.57, 0.26],
    pull: 0.25,
    drag: 2.2,
    turbulence: 0.35,
    look: Look::Smoke,
    lands: Lands::Passes,
    stretch: 0.0,
};
/// Goes along the ground where the debris comes down.
const LAYER: Rises = Rises {
    count: 12.0,
    lifetime: 2.6,
    speed: 0.9,
    size: [0.45, 1.5],
    color: [0.62, 0.6, 0.57, 0.14],
    pull: 0.5,
    drag: 0.7,
    turbulence: 0.4,
    look: Look::Smoke,
    lands: Lands::Bounces,
    stretch: 0.0,
};
/// Small and heavy, and it falls down.
const CRUMBS: Rises = Rises {
    count: 40.0,
    lifetime: 1.1,
    speed: 3.2,
    size: [0.022, 0.018],
    color: [0.5, 0.48, 0.45, 1.0],
    pull: PULL,
    drag: 0.4,
    turbulence: 0.0,
    look: Look::Dot,
    lands: Lands::Bounces,
    stretch: 0.0,
};

/// What flies up from a kind: a cloud, crumbs or both.
fn rises(from: RisesFrom) -> [Option<Rises>; 2] {
    let cloud = |r: f32, g: f32, b: f32, a: f32| Some(Rises { color: [r, g, b, a], ..CLOUD });
    let crumbs = |r: f32, g: f32, b: f32| Some(Rises { color: [r, g, b, 1.0], ..CRUMBS });
    match from {
        RisesFrom::Nothing | RisesFrom::Blades | RisesFrom::Threads => [None, None],
        RisesFrom::Dust => [cloud(0.62, 0.6, 0.57, 0.26), crumbs(0.5, 0.48, 0.45)],
        RisesFrom::RedDust => [cloud(0.63, 0.45, 0.37, 0.38), crumbs(0.55, 0.28, 0.2)],
        RisesFrom::Stones => [cloud(0.6, 0.58, 0.54, 0.25), crumbs(0.45, 0.43, 0.4)],
        RisesFrom::Sand => [cloud(0.76, 0.66, 0.48, 0.35), crumbs(0.7, 0.6, 0.42)],
        RisesFrom::Crumbs | RisesFrom::Clods => [cloud(0.42, 0.34, 0.26, 0.25), crumbs(0.3, 0.22, 0.15)],
        RisesFrom::Splinters => {
            [cloud(0.64, 0.59, 0.52, 0.08), Some(Rises { color: [0.66, 0.5, 0.32, 1.0], stretch: 0.02, ..CRUMBS })]
        }
        RisesFrom::Sparks => [
            None,
            Some(Rises { color: [1.0, 0.72, 0.35, 1.0], size: [0.012, 0.004], speed: 5.0, lifetime: 0.6, look: Look::Spark, stretch: 0.03, ..CRUMBS }),
        ],
        RisesFrom::Shards => {
            [None, Some(Rises { color: [0.8, 0.9, 0.92, 0.7], size: [0.016, 0.014], speed: 3.8, look: Look::Spark, stretch: 0.004, ..CRUMBS })]
        }
        RisesFrom::Chips => [None, crumbs(0.6, 0.6, 0.6)],
        RisesFrom::Snow => [cloud(0.94, 0.96, 1.0, 0.4), crumbs(0.93, 0.95, 1.0)],
    }
}

/// How much of its dust gets into the air, from 1 for all of it to 0 for what breaks under water. Rain binds most of it, but
/// not under a roof.
fn dry(world: &World, puff: &Puff) -> f32 {
    /// The part that a soaked thing still gives.
    const LEFT: f32 = 0.15;
    /// Metres beside a crack from which one looks up, because the place itself lies on a wall.
    const BESIDE: f32 = 0.6;
    let surface = world.resources.get::<Waters>().and_then(|waters| waters.surface(puff.place));
    if surface.is_some_and(|height| puff.place.y < height) {
        return 0.0;
    }
    let wet = world.resources.get::<WeatherNow>().map_or(0.0, |now| now.outside().wetness);
    if wet <= 0.0 {
        return 1.0;
    }
    let sides = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z].map(|side| puff.place + side * BESIDE);
    let physics = world.resources.get::<Physics3D>();
    let is_open = physics.is_none_or(|physics| sides.into_iter().any(|place| physics.reaches(place)));
    if is_open { 1.0 + (LEFT - 1.0) * wet } else { 1.0 }
}

/// How high the ground is for some metres around, looked at once.
fn floor(world: &World, puff: &Puff) -> Option<Arc<Floor>> {
    const CELL: f32 = 0.75;
    const SIDE: i32 = 8;
    let physics = world.resources.get::<Physics3D>()?;
    let mut ground = particles::Ground::new(CELL, SIDE, puff.place.y + 0.05, ALL_LAYERS);
    ground.look_down(Vec2::new(puff.place.x, puff.place.z), physics, &mut { (SIDE * SIDE) as u32 });
    Some(ground.floor)
}

/// How high the ground is at a place.
fn height(floor: &Floor, place: Vec3) -> Option<f32> {
    let [x, z] = [place.x, place.z].map(|v| ((v / floor.cell).floor() as i32).rem_euclid(floor.side.max(1) as i32) as usize);
    let height = *floor.heights.get(z * floor.side as usize + x)?;
    (height > NO_GROUND).then_some(height)
}

struct Flying {
    puff: Puff,
    floor: Option<Arc<Floor>>,
    rises: Rises,
    id: u64,
    began: f64,
    /// Seconds from the break until it begins, for what rises where debris lands.
    waits: f64,
    /// When it began to make room for others.
    thins: Option<f64>,
}

/// What is in the air.
#[derive(Default)]
pub(super) struct Dust {
    /// How many puffs the world had when somebody last looked.
    seen: Option<u64>,
    flying: Vec<Flying>,
    ids: u64,
}

impl Dust {
    /// Puts what flies in this frame into `out`.
    pub fn fly(&mut self, world: &World, time: f64, out: &mut Vec<Emitter>) {
        let Some(all) = world.resources.get::<Pieces3D>() else {
            self.flying.clear();
            return;
        };
        // What broke before anybody looked has settled.
        let is_new = self.seen.is_none();
        let seen = self.seen.get_or_insert(0);
        let before = self.flying.len();
        for puff in all.puffs(seen).filter(|_| !is_new) {
            // Each puff adds up to three.
            if self.flying.len() + 3 > ALL.min(before + MOST) {
                break;
            }
            let mut below = None;
            let dry = dry(world, puff);
            // Water has rings and a spray of its own.
            if dry <= 0.0 {
                continue;
            }
            let all = rises(puff.kind.facts().rises);
            if let Some(cloud) = &all[0]
                && let Some(floor) = below.get_or_insert_with(|| floor(world, puff)).clone()
                && let Some(height) = height(&floor, puff.place)
                && let deep = (puff.place.y - height).max(0.0)
                && deep < 12.0
            {
                self.ids = (self.ids + 1) % (FIRST_ID / 2);
                let [r, g, b, a] = cloud.color;
                let rises = Rises { color: [r, g, b, a * 0.5 * dry], ..LAYER };
                let puff = Puff { place: puff.place.with_y(height + 0.15), velocity: Vec3::ZERO, ..*puff };
                let waits = f64::from((2.0 * deep / PULL).sqrt());
                self.flying.push(Flying { puff, rises, id: FIRST_ID + self.ids, began: time + waits, waits, thins: None, floor: Some(floor) });
            }
            for mut rises in all.into_iter().flatten() {
                self.ids = (self.ids + 1) % (FIRST_ID / 2);
                if rises.look == Look::Smoke {
                    rises.color[3] *= dry;
                }
                let floor = (rises.lands != Lands::Passes).then(|| below.get_or_insert_with(|| floor(world, puff)).clone()).flatten();
                self.flying.push(Flying { puff: *puff, rises, id: FIRST_ID + self.ids, began: time, waits: 0.0, thins: None, floor });
            }
        }
        self.make_room(time);
        out.extend(self.flying.iter().filter(|one| time >= one.began).map(|one| one.emitter(time)));
    }

    /// Lets go of what has settled, and lets the oldest thin out while there are too many.
    fn make_room(&mut self, time: f64) {
        // One whose time goes back was undone.
        self.flying.retain(|one| {
            (-one.waits..f64::from(one.rises.lifetime) * 1.5).contains(&(time - one.began)) && one.thins.is_none_or(|since| time - since < THINS)
        });
        let stay = self.flying.iter().filter(|one| one.thins.is_none()).count();
        let oldest = self.flying.iter_mut().filter(|one| one.thins.is_none());
        oldest.take(stay.saturating_sub(MOST)).for_each(|one| one.thins = Some(time));
    }
}

impl Flying {
    fn emitter(&self, time: f64) -> Emitter {
        let Self { puff, rises, id, .. } = self;
        let size = puff.size.clamp(0.1, 6.0);
        // More of it comes from a large hole, and from pieces that became splinters.
        let more = if rises.look == Look::Smoke { 0.2 } else { 2.0 };
        let count = (rises.count * size.sqrt() + puff.splinters as f32 * more).clamp(4.0, 120.0) as u32;
        let [r, g, b, a] = rises.color;
        let left = self.thins.map_or(1.0, |since| 1.0 - ((time - since) / THINS).clamp(0.0, 1.0) as f32);
        let color = Color { r, g, b, a: a * left }.linear();
        let color = [color.r, color.g, color.b, color.a];
        // A cloud over a small crack is small too.
        let grows = if rises.look == Look::Smoke { size.sqrt().clamp(0.35, 1.8) } else { 1.0 };
        let along = puff.velocity.clamp_length_max(8.0);
        let is_layer = rises.look == Look::Smoke && rises.lands != Lands::Passes;
        Emitter {
            id: *id,
            place: Affine3::from_translation(puff.place),
            time,
            born: f64::from(count),
            // The renderer may see it some frames late, and takes a burst only once.
            thrown: if time - self.began < LATE { count } else { 0 },
            maximum: count,
            seed: *id as u32,
            shape: From::Ball,
            size: if is_layer { Vec3::new(size, 0.1, size) } else { Vec3::splat(size) },
            direction: along.normalize_or(Vec3::Y),
            spread: if along.length() > 0.5 { 150.0 } else { 360.0 },
            speed: rises.speed + along.length() * 0.35,
            speed_spread: 0.8,
            lifetime: rises.lifetime,
            lifetime_spread: 0.4,
            pull: Vec3::NEG_Y * rises.pull,
            drag: rises.drag,
            wind: if rises.look == Look::Smoke { 0.8 } else { 0.1 },
            turbulence: rises.turbulence,
            turbulence_size: 0.8,
            lands: rises.lands,
            bounce: if is_layer { 0.9 } else { 0.25 },
            floor: self.floor.clone(),
            look: rises.look,
            start_size: rises.size[0] * 0.5 * grows,
            end_size: rises.size[1] * 0.5 * grows,
            size_spread: 0.6,
            stretch: rises.stretch,
            turn: if rises.look == Look::Smoke { 25.0 } else { 0.0 },
            start_color: color,
            end_color: if rises.look == Look::Smoke { [color[0], color[1], color[2], 0.0] } else { color },
            fade_in: if rises.look == Look::Smoke { 0.12 } else { 0.0 },
            fade_out: 0.4,
            softness: if rises.look == Look::Smoke { 0.4 } else { 0.02 },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room full of dust and one more window: what was in the air thins out over more than half a second.
    #[test]
    fn dust_that_makes_room_for_more_thins_out() {
        const FRAME: f64 = 1.0 / 60.0;
        let puff = Puff { place: Vec3::ZERO, size: 1.0, velocity: Vec3::ZERO, kind: SurfaceType::default(), splinters: 0 };
        let one = |id: usize, began: f64| Flying { puff, rises: CLOUD, id: id as u64, began, waits: 0.0, thins: None, floor: None };
        let mut dust = Dust { flying: (0..MOST).map(|id| one(id, 0.0)).collect(), ..Dust::default() };
        let mut last = vec![CLOUD.color[3]; MOST];
        let (mut thinned, mut gone) = (None, None);
        for frame in 0..80 {
            let time = f64::from(frame) * FRAME;
            if frame == 12 {
                dust.flying.extend((MOST..ALL).map(|id| one(id, time)));
            }
            dust.make_room(time);
            assert!(dust.flying.len() <= ALL);
            for (id, last) in last.iter_mut().enumerate() {
                let now = dust.flying.iter().find(|one| one.id == id as u64).map_or(0.0, |one| one.emitter(time).start_color[3]);
                assert!((*last - now).abs() < CLOUD.color[3] * 0.05, "cloud {id} jumps from {last} to {now} in frame {frame}");
                if now < *last {
                    thinned.get_or_insert(time);
                }
                *last = now;
            }
            if frame > 12 && dust.flying.len() == MOST {
                gone.get_or_insert(time);
            }
        }
        let (Some(thinned), Some(gone)) = (thinned, gone) else { panic!("nothing makes room") };
        assert!(gone - thinned > 0.5, "gone after {} s", gone - thinned);
        assert!(dust.flying.iter().all(|one| one.id >= MOST as u64 && one.thins.is_none()), "the oldest go first");
    }
}
