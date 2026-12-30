//! The plants of a [`Growth3D`], which stand out of its cover: tufts and ferns in the joints of a wall, and the leaves of ivy.
//!
//! Where they can stand is worked out in the space of the model, on another thread. Only the last step, their places in the world, is
//! done with the frame, so they go with a model that moves.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use glam::{Affine3, IVec3, Quat, Vec3};

use super::plant_kind::{Block, Placed, Sown};
use super::{AssetPath, Growth3D, PlantKind3D};
use crate::render3d::grass::MOST_AMOUNT;
use crate::render3d::nanite::CollisionMesh;
use crate::surface::{Cells, Climbing, Cover, Place, Sowing, climb, places};

/// Metres from one tuft to the next, and from one leaf of ivy to the next, for plants of the usual size.
const APART: f32 = 0.16;
const LEAVES_APART: f32 = 0.11;
/// Metres along a side of what is drawn together.
const BLOCK: f32 = 3.0;

/// What decides about the plants, apart from where the model stands.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    /// Of the cover.
    version: u64,
    climbing: Option<(Vec<Vec3>, f32)>,
    weights: Vec<f32>,
    density: f32,
    scale: f32,
    up: Vec3,
    /// Metres of the world to one of the model.
    metres: f32,
    seed: u32,
}

/// The plants of one kind in the space of the model.
#[derive(Debug, Default, PartialEq)]
struct Rows {
    places: Vec<Placed>,
    blocks: Vec<(u64, std::ops::Range<usize>)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Placement {
    Tufts(Sowing),
    Ivy(Climbing, Vec<Vec3>),
}

/// Places and the cover bricks that contribute to the sample at each one.
struct Sites {
    placement: Placement,
    mesh: CollisionMesh,
    cells: Arc<OnceLock<Cells>>,
    places: Arc<Vec<Place>>,
    bricks: HashMap<IVec3, Vec<usize>>,
    /// The same places in drawing order, with the index used for their random numbers.
    order: Vec<(u64, usize)>,
    size: f32,
    metres: f32,
}

type Picked = Option<(usize, Placed)>;

#[derive(Clone)]
struct PaintRows {
    sites: Arc<Sites>,
    picked: Arc<Vec<Picked>>,
}

struct Prepared {
    rows: Arc<Vec<Rows>>,
    sown: Vec<Arc<Sown>>,
    matrix: Affine3,
    paint: Option<PaintRows>,
}

type Coming = Arc<OnceLock<Prepared>>;

#[derive(Default)]
pub(super) struct Plants {
    wanted: Option<Wanted>,
    rows: Option<Arc<Vec<Rows>>>,
    coming: Option<(Wanted, Coming)>,
    paint: Option<PaintRows>,
    /// The changed cover bricks since the last request. `None` means the whole cover was replaced.
    changed_bricks: Option<BTreeSet<[i32; 3]>>,
    matrix: Affine3,
    /// The light when the first climbing rows were sown, in the space of their model.
    light: Option<Vec3>,
    /// By the number of the plant in [`Growth3D::plants`].
    pub sown: Vec<Arc<Sown>>,
}

impl Plants {
    pub fn is_growing(&self) -> bool {
        self.coming.is_some()
    }

    pub fn paint_changed(&mut self, bricks: Vec<IVec3>) {
        if let Some(changed) = &mut self.changed_bricks {
            changed.extend(bricks.into_iter().map(|brick| brick.to_array()));
        }
    }

    pub fn cover_replaced(&mut self) {
        self.changed_bricks = None;
    }

    /// Whether any of them is another one now, or stands in another place. `cells` are there as soon as there is a cover.
    pub fn follow(
        &mut self, look: &Growth3D, version: u64, cover: &Arc<Cover>, cells: &Arc<OnceLock<Cells>>, mesh: &CollisionMesh,
        up: Vec3, matrix: Affine3, painting: bool, light: impl FnOnce() -> Vec3,
    ) -> bool {
        if look.plants.is_empty() || !(look.plant_scale > 0.0) || !matrix.is_finite() {
            return self.clear();
        }
        let metres = matrix.matrix3.determinant().abs().cbrt();
        let wanted = Wanted {
            version,
            climbing: look.climbs.then(|| (look.roots.clone(), look.length)),
            weights: (0..look.plants.len()).map(|number| look.weights.get(number).copied().unwrap_or(1.0).max(0.0)).collect(),
            density: look.plant_density.clamp(0.0, 1.0),
            scale: look.plant_scale,
            up,
            metres,
            seed: look.seed,
        };
        if !painting {
            self.paint = None;
        }
        let mut is_new = false;
        let mut stood = false;
        if let Some((wanted, ready)) = self.coming.take_if(|(_, ready)| ready.get().is_some()) {
            let ready = ready.get().unwrap();
            self.rows = Some(ready.rows.clone());
            if painting {
                self.paint = ready.paint.clone();
            }
            self.wanted = Some(wanted);
            is_new = true;
            if ready.matrix == matrix {
                self.sown.clone_from(&ready.sown);
                self.matrix = matrix;
                stood = true;
            }
        }
        // The one that is on its way comes first, or a stroke of a brush would show nothing until it ends.
        let needs_places = painting && self.paint.is_none();
        if self.coming.is_none() && (self.wanted.as_ref() != Some(&wanted) || needs_places) {
            if wanted.climbing.is_some() && self.light.is_none() {
                let (_, turn, _) = matrix.to_scale_rotation_translation();
                self.light = Some(turn.inverse() * light());
            }
            let rows = Coming::default();
            let (to, cover, cells, mesh, of) = (rows.clone(), cover.clone(), cells.clone(), mesh.clone(), wanted.clone());
            let light = of.climbing.as_ref().and(self.light);
            let before = self.wanted.clone();
            let paint = self.paint.clone();
            let changed = self.changed_bricks.replace(BTreeSet::new());
            super::growth::on_another_thread(move || {
                let (rows, paint) = if painting {
                    let (rows, paint) = painted_rows(&of, &cover, &cells, &mesh, before.as_ref(), paint.as_ref(), changed.as_ref());
                    (rows, Some(paint))
                } else {
                    (cells.get().map_or_else(Vec::new, |cells| rows_of(&of, &cover, cells, &mesh)), None)
                };
                _ = to.set(Prepared::new(rows, matrix, light, paint));
            });
            self.coming = Some((wanted, rows));
        }
        if stood {
            return true;
        }
        if !is_new && self.matrix == matrix {
            return false;
        }
        self.matrix = matrix;
        let Some(rows) = self.rows.as_ref() else { return false };
        let light = self.wanted.as_ref().and_then(|wanted| wanted.climbing.as_ref()).and(self.light);
        self.sown = rows.iter().map(|rows| Arc::new(rows.stand(matrix, light))).collect();
        true
    }

    /// Whether there were any.
    pub fn clear(&mut self) -> bool {
        let had = self.sown.iter().any(|sown| !sown.places.is_empty());
        *self = Self::default();
        had
    }
}

impl Prepared {
    fn new(rows: Vec<Rows>, matrix: Affine3, light: Option<Vec3>, paint: Option<PaintRows>) -> Self {
        let sown = rows.iter().map(|rows| Arc::new(rows.stand(matrix, light))).collect();
        Self { rows: Arc::new(rows), sown, matrix, paint }
    }
}

impl Rows {
    fn push(&mut self, key: u64, placed: Placed) {
        let at = self.places.len();
        if let Some((_, range)) = self.blocks.last_mut().filter(|(last, _)| *last == key) {
            range.end += 1;
        } else {
            self.blocks.push((key, at..at + 1));
        }
        self.places.push(placed);
    }

    /// The same plants in the world.
    fn stand(&self, matrix: Affine3, light: Option<Vec3>) -> Sown {
        let (_, turn, _) = matrix.to_scale_rotation_translation();
        let places: Vec<Placed> = self.places.iter().map(|placed| {
            let mut rotation = placed.rotation;
            if let Some(light) = light {
                let normal = rotation * Vec3::Y;
                let along = light - normal * light.dot(normal);
                let tilted = (normal + along * 0.32).normalize();
                rotation = Quat::from_rotation_arc(normal, tilted) * rotation;
            }
            Placed { at: matrix.transform_point3(placed.at), rotation: turn * rotation, ..*placed }
        }).collect();
        let blocks: Vec<Block> = self.blocks.iter().map(|(key, range)| Block::of(*key, range.start, &places[range.clone()])).collect();
        let low = blocks.iter().map(|block| block.low).reduce(Vec3::min).unwrap_or_default();
        let high = blocks.iter().map(|block| block.high).reduce(Vec3::max).unwrap_or_default();
        Sown { places, blocks, low, high }
    }
}

/// Another random number for each place, from 0 to below 1.
fn shares(number: usize, seed: u32) -> [f32; 3] {
    let mut state = (u64::from(seed) << 32 | number as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    std::array::from_fn(|_| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = (state ^ state >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ mixed >> 31) >> 40) as f32 / 16_777_216.0
    })
}

/// Orders blocks by where they are. No model is larger than a million of them along a side.
fn key_of(block: IVec3) -> u64 {
    let along = |at: i32| (i64::from(at) + (1 << 20)).clamp(0, (1 << 21) - 1) as u64;
    along(block.y) << 42 | along(block.z) << 21 | along(block.x)
}

impl Placement {
    fn of(wanted: &Wanted) -> Self {
        let apart = |usual: f32| usual * wanted.scale / wanted.metres;
        match &wanted.climbing {
            Some((roots, length)) => Self::Ivy(
                Climbing { length: length.max(0.0) / wanted.metres, spacing: apart(LEAVES_APART), up: wanted.up, seed: wanted.seed, ..Default::default() },
                roots.clone(),
            ),
            None => Self::Tufts(Sowing { spacing: apart(APART), up: wanted.up, seed: wanted.seed, ..Default::default() }),
        }
    }

    fn positions(&self, cells: &Cells, mesh: &CollisionMesh) -> Vec<Place> {
        match self {
            Self::Ivy(climbing, roots) => climb(cells, roots, climbing),
            Self::Tufts(sowing) => {
                let points: Vec<Vec3> = mesh.positions.iter().map(|at| Vec3::from(*at)).collect();
                places(&points, &mesh.indices, sowing)
            }
        }
    }
}

fn drawing_key(at: Vec3, metres: f32) -> u64 {
    key_of((at * metres / BLOCK).floor().as_ivec3())
}

impl Sites {
    fn new(placement: Placement, mesh: CollisionMesh, cells: Arc<OnceLock<Cells>>, places: Arc<Vec<Place>>, size: f32, metres: f32) -> Self {
        let side = IVec3::splat(Cover::SIDE);
        let mut bricks: HashMap<IVec3, Vec<usize>> = HashMap::new();
        let mut order = Vec::with_capacity(places.len());
        for (number, plant) in places.iter().enumerate() {
            // Cover::at reads the eight corners around this sample.
            let low = (plant.at / size - 0.5).floor().as_ivec3();
            let high = (low + 1).div_euclid(side);
            let low = low.div_euclid(side);
            for z in low.z..=high.z {
                for y in low.y..=high.y {
                    for x in low.x..=high.x {
                        bricks.entry(IVec3::new(x, y, z)).or_default().push(number);
                    }
                }
            }
            order.push((drawing_key(plant.at, metres), number));
        }
        order.sort_unstable();
        Self { placement, mesh, cells, places, bricks, order, size, metres }
    }

    fn has_positions(&self, placement: &Placement, cells: &Arc<OnceLock<Cells>>, mesh: &CollisionMesh) -> bool {
        self.placement == *placement
            && Arc::ptr_eq(&self.mesh.positions, &mesh.positions)
            && Arc::ptr_eq(&self.mesh.indices, &mesh.indices)
            && (!matches!(placement, Placement::Ivy(..)) || Arc::ptr_eq(&self.cells, cells))
    }

    fn affected(&self, changed: &BTreeSet<[i32; 3]>) -> Vec<usize> {
        let side = IVec3::splat(Cover::SIDE);
        let mut found: Vec<_> = changed.iter()
            .filter_map(|first| self.bricks.get(&IVec3::from_array(*first).div_euclid(side)))
            .flatten().copied().collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

fn picker<'a>(wanted: &'a Wanted, cover: &'a Cover, size: f32) -> impl Fn(usize, &Place) -> Picked + 'a {
    let sum: f32 = wanted.weights.iter().sum();
    move |number, place| {
        if !(sum > 0.0 && wanted.density > 0.0) {
            return None;
        }
        let much = cover.at(place.at, size);
        let [chance, own, kind] = shares(number, wanted.seed);
        // A strand ends where less grows than it has come along its way. A tuft stands where more grows than it asks for.
        let share = if wanted.climbing.is_some() {
            if much <= place.need { return None }
            chance / wanted.density
        } else {
            place.need / (much * wanted.density).max(1e-6)
        };
        if share >= MOST_AMOUNT {
            return None;
        }
        let mut left = kind * sum;
        let kind = wanted.weights.iter().position(|weight| { left -= weight; left < 0.0 }).unwrap_or(0);
        let placed = Placed { at: place.at, rotation: place.rotation, scale: place.scale * wanted.scale, need: share, own };
        Some((kind, placed))
    }
}

fn painted_rows(
    wanted: &Wanted, cover: &Cover, cells: &Arc<OnceLock<Cells>>, mesh: &CollisionMesh,
    before: Option<&Wanted>, paint: Option<&PaintRows>, changed: Option<&BTreeSet<[i32; 3]>>,
) -> (Vec<Rows>, PaintRows) {
    let ready = cells.get().expect("a cover has its cells");
    let size = ready.size();
    let placement = Placement::of(wanted);
    let matching = paint.filter(|paint| paint.sites.has_positions(&placement, cells, mesh));
    let sites = match matching.filter(|paint| paint.sites.size == size && paint.sites.metres == wanted.metres) {
        Some(paint) => paint.sites.clone(),
        None => {
            let places = matching.map_or_else(|| Arc::new(placement.positions(ready, mesh)), |paint| paint.sites.places.clone());
            Arc::new(Sites::new(placement, mesh.clone(), cells.clone(), places, size, wanted.metres))
        }
    };
    let pick = picker(wanted, cover, size);
    let same_look = before.is_some_and(|old| old.weights == wanted.weights && old.density == wanted.density && old.scale == wanted.scale);
    let previous = matching.filter(|paint| same_look && Arc::ptr_eq(&paint.sites, &sites));
    let picked = match previous.zip(changed) {
        Some((paint, changed)) => {
            let affected = sites.affected(changed);
            let mut picked = paint.picked.clone();
            if !affected.is_empty() {
                let values = Arc::make_mut(&mut picked);
                for number in affected {
                    values[number] = pick(number, &sites.places[number]);
                }
            }
            picked
        }
        None => Arc::new(sites.places.iter().enumerate().map(|(number, place)| pick(number, place)).collect()),
    };
    let mut rows: Vec<_> = wanted.weights.iter().map(|_| Rows::default()).collect();
    for &(key, number) in &sites.order {
        if let Some((kind, plant)) = picked[number] {
            rows[kind].push(key, plant);
        }
    }
    (rows, PaintRows { sites, picked })
}

fn rows_of(wanted: &Wanted, cover: &Cover, cells: &Cells, mesh: &CollisionMesh) -> Vec<Rows> {
    let mut found: Vec<Vec<(u64, Placed)>> = vec![vec![]; wanted.weights.len()];
    let pick = picker(wanted, cover, cells.size());
    let all = Placement::of(wanted).positions(cells, mesh);
    for (number, place) in all.iter().enumerate() {
        if let Some((kind, placed)) = pick(number, place) {
            found[kind].push((drawing_key(place.at, wanted.metres), placed));
        }
    }
    let rows = |mut plants: Vec<(u64, Placed)>| {
        plants.sort_by_key(|(key, _)| *key);
        let mut rows = Rows { places: Vec::with_capacity(plants.len()), blocks: Vec::new() };
        for (key, placed) in plants {
            rows.push(key, placed);
        }
        rows
    };
    found.into_iter().map(rows).collect()
}

impl Growth3D {
    /// How one of its [`plants`](Self::plants) is drawn, as a kind of plant in a field is.
    pub(crate) fn plant(&self, number: usize) -> Option<PlantKind3D> {
        let asset = self.plants.get(number).filter(|asset| !asset.is_empty())?;
        Some(PlantKind3D {
            asset: AssetPath::new(asset),
            scale: self.plant_scale,
            draw_distance: self.draw_distance,
            random_tilt: 0.0,
            // Shadows of leaves that lie on a wall are hardly seen, and there are very many of them.
            cast_shadows: false,
            ..PlantKind3D::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;
    use crate::surface::{Brush, Growth, Paint, Patch};

    /// A wall 4 metres wide and 3 high.
    fn wall() -> CollisionMesh {
        let positions = vec![[-2.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 3.0, 0.0], [-2.0, 3.0, 0.0]];
        CollisionMesh { positions: positions.into(), indices: vec![[0, 1, 2], [0, 2, 3]].into(), ..Default::default() }
    }

    fn cells() -> Cells {
        let mesh = wall();
        Cells::new(&mesh.positions.iter().map(|at| Vec3::from(*at)).collect::<Vec<_>>(), &mesh.indices, 0.08)
    }

    fn cover(cells: &Cells, amount: f32) -> Cover {
        let growth = Growth { amount, max_height: f32::INFINITY, damp_side: 0.0, patch_size: 0.0, ..Growth::default() };
        Cover::new(cells, &growth, &Paint::default())
    }

    fn wanted(climbing: bool) -> Wanted {
        let climbing = climbing.then(|| (vec![Vec3::ZERO], 2.0));
        Wanted { version: 1, climbing, weights: vec![1.0, 3.0], density: 1.0, scale: 1.0, up: Vec3::Y, metres: 1.0, seed: 4 }
    }

    #[test]
    fn plants_stand_where_it_grows_and_by_their_weights() {
        let cells = cells();
        let count = |rows: &[Rows]| rows.iter().map(|rows| rows.places.iter().filter(|placed| placed.need < 1.0).count()).collect::<Vec<_>>();
        let [some, all] = [0.4, 1.0].map(|amount| rows_of(&wanted(false), &cover(&cells, amount), &cells, &wall()));
        let (few, many) = (count(&some), count(&all));
        assert!(many[0] > 10 && many[1] > 2 * many[0], "{many:?}");
        assert!(few.iter().sum::<usize>() < many.iter().sum(), "{few:?} of {many:?}");
        assert!(rows_of(&wanted(false), &Cover::default(), &cells, &wall()).iter().all(|rows| rows.places.is_empty()));
        assert_eq!(all, rows_of(&wanted(false), &cover(&cells, 1.0), &cells, &wall()));
    }

    #[test]
    fn ivy_gets_shorter_with_less_of_it() {
        let cells = cells();
        let highest = |amount: f32| {
            let rows = rows_of(&wanted(true), &cover(&cells, amount), &cells, &wall());
            rows.iter().flat_map(|rows| &rows.places).map(|placed| placed.at.y).fold(0.0, f32::max)
        };
        assert!(highest(1.0) > 1.0 && highest(0.0) == 0.0, "{} {}", highest(1.0), highest(0.0));
    }

    #[test]
    fn another_stroke_reuses_the_places_and_chooses_only_nearby_plants() {
        for climbing in [false, true] {
            let mesh = wall();
            let cells = Arc::new(OnceLock::from(cells()));
            let ready = cells.get().unwrap();
            let wanted = wanted(climbing);
            let growth = Growth::default();
            let mut paint = Paint::default();
            let mut cover = Cover::new(ready, &growth, &paint);
            let (_, first) = painted_rows(&wanted, &cover, &cells, &mesh, None, None, None);
            let at = Vec3::new(0.0, 0.26, 0.0);
            let brush = Brush { radius: 0.25, strength: 1.0, ..Default::default() };
            let mut patch = Patch::default();
            paint.dab(&ready.reach(at, Vec3::Z, brush.radius), &brush, &mut patch);
            let changed = cover.follow(ready, &growth, &paint, &patch).into_iter().map(|brick| brick.to_array()).collect();
            let nearby = first.sites.affected(&changed).len();
            assert!(nearby > 0 && nearby < first.sites.places.len(), "selected {nearby} of {} samples", first.sites.places.len());
            let (incremental, second) = painted_rows(&wanted, &cover, &cells, &mesh, Some(&wanted), Some(&first), Some(&changed));
            assert!(Arc::ptr_eq(&first.sites.places, &second.sites.places));
            assert_eq!(incremental, rows_of(&wanted, &cover, ready, &mesh));
        }
    }

    #[test]
    fn ivy_does_not_get_sown_again_when_the_sun_turns() {
        let mesh = wall();
        let cells = Arc::new(OnceLock::from(cells()));
        let cover = Arc::new(cover(cells.get().unwrap(), 1.0));
        let look = Growth3D {
            plants: vec!["ivy_a.glb".into(), "ivy_b.glb".into()], weights: vec![1.0, 3.0], plant_density: 1.0,
            roots: vec![Vec3::ZERO], climbs: true, length: 2.0, seed: 4, ..Default::default()
        };
        let wanted = wanted(true);
        let prepared = rows_of(&wanted, &cover, cells.get().unwrap(), &mesh);
        let prepared = Prepared::new(prepared, Affine3::IDENTITY, Some(Vec3::Y), None);
        let mut ivy = Plants {
            coming: Some((wanted, Arc::new(OnceLock::from(prepared)))), light: Some(Vec3::Y), ..Default::default()
        };
        assert!(ivy.follow(&look, 1, &cover, &cells, &mesh, Vec3::Y, Affine3::IDENTITY, false, || Vec3::Y));
        let before = ivy.sown[0].clone();
        let turn = Quat::from_rotation_z(30f32.to_radians());
        assert!(!ivy.follow(&look, 1, &cover, &cells, &mesh, Vec3::Y, Affine3::IDENTITY, false, || turn * Vec3::Y));
        assert!(Arc::ptr_eq(&before, &ivy.sown[0]));
    }

    #[test]
    fn ivy_leaves_tilt_toward_the_light() {
        let rows = Rows {
            places: vec![Placed { at: Vec3::ZERO, rotation: Quat::IDENTITY, scale: 1.0, need: 0.0, own: 0.0 }],
            blocks: vec![(0, 0..1)],
        };
        let light = (Vec3::X + Vec3::Y).normalize();
        let sown = rows.stand(Affine3::IDENTITY, Some(light));
        let normal = sown.places[0].rotation * Vec3::Y;
        assert!(normal.dot(light) > Vec3::Y.dot(light));
        assert!(normal.x > 0.0);
    }

    #[test]
    fn plants_go_with_the_model() {
        let cells = cells();
        let rows = rows_of(&wanted(false), &cover(&cells, 1.0), &cells, &wall());
        let matrix = Affine3::from_scale_rotation_translation(Vec3::ONE, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::X * 10.0);
        let sown = rows[1].stand(matrix, None);
        assert!(!sown.blocks.is_empty() && sown.blocks.windows(2).all(|two| two[0].key < two[1].key));
        assert_eq!(sown.blocks.last().unwrap().places.end, sown.places.len());
        for (there, here) in sown.places.iter().zip(&rows[1].places) {
            assert!((there.at.x - 10.0).abs() < 1e-3 && (there.at.y - here.at.y).abs() < 1e-4, "{there:?}");
            assert!(there.at.cmpge(sown.low - 1e-4).all() && there.at.cmple(sown.high + 1e-4).all());
        }
    }
}
