//! The plants of a [`Growth3D`], which stand out of its cover: tufts and ferns in the joints of a wall, and the leaves of ivy.
//!
//! Where they can stand is worked out in the space of the model, on another thread. Only the last step, their places in the world, is
//! done with the frame, so they go with a model that moves.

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

type Coming = Arc<OnceLock<Vec<Rows>>>;

#[derive(Default)]
pub(super) struct Plants {
    wanted: Option<Wanted>,
    rows: Option<Coming>,
    coming: Option<(Wanted, Coming)>,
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

    /// Whether any of them is another one now, or stands in another place. `cells` are there as soon as there is a cover.
    pub fn follow(
        &mut self, look: &Growth3D, version: u64, cover: &Arc<Cover>, cells: &Arc<OnceLock<Cells>>, mesh: &CollisionMesh,
        up: Vec3, matrix: Affine3, light: impl FnOnce() -> Vec3,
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
        let mut is_new = false;
        if let Some((wanted, rows)) = self.coming.take_if(|(_, rows)| rows.get().is_some()) {
            (self.wanted, self.rows, is_new) = (Some(wanted), Some(rows), true);
        }
        // The one that is on its way comes first, or a stroke of a brush would show nothing until it ends.
        if self.coming.is_none() && self.wanted.as_ref() != Some(&wanted) {
            if wanted.climbing.is_some() && self.light.is_none() {
                let (_, turn, _) = matrix.to_scale_rotation_translation();
                self.light = Some(turn.inverse() * light());
            }
            let rows = Coming::default();
            let (to, cover, cells, mesh, of) = (rows.clone(), cover.clone(), cells.clone(), mesh.clone(), wanted.clone());
            super::growth::on_another_thread(move || _ = to.set(cells.get().map_or_else(Vec::new, |cells| rows_of(&of, &cover, cells, &mesh))));
            self.coming = Some((wanted, rows));
        }
        if !is_new && self.matrix == matrix {
            return false;
        }
        self.matrix = matrix;
        let Some(rows) = self.rows.as_ref().and_then(|rows| rows.get()) else { return false };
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

impl Rows {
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

fn rows_of(wanted: &Wanted, cover: &Cover, cells: &Cells, mesh: &CollisionMesh) -> Vec<Rows> {
    let apart = |usual: f32| usual * wanted.scale / wanted.metres;
    let all: Vec<Place> = match &wanted.climbing {
        Some((roots, length)) => {
            let climbing = Climbing { length: length.max(0.0) / wanted.metres, spacing: apart(LEAVES_APART), up: wanted.up, seed: wanted.seed, ..Default::default() };
            climb(cells, roots, &climbing)
        }
        None => {
            let points: Vec<Vec3> = mesh.positions.iter().map(|at| Vec3::from(*at)).collect();
            places(&points, &mesh.indices, &Sowing { spacing: apart(APART), up: wanted.up, seed: wanted.seed, ..Default::default() })
        }
    };
    let sum: f32 = wanted.weights.iter().sum();
    let mut found: Vec<Vec<(u64, Placed)>> = vec![vec![]; wanted.weights.len()];
    if !(sum > 0.0 && wanted.density > 0.0) {
        return found.into_iter().map(|_| Rows::default()).collect();
    }
    for (number, place) in all.into_iter().enumerate() {
        let much = cover.at(place.at, cells.size());
        let [chance, own, kind] = shares(number, wanted.seed);
        // A strand ends where less grows than it has come along its way. A tuft stands where more grows than it asks for.
        let share = if wanted.climbing.is_some() {
            if much <= place.need { continue }
            chance / wanted.density
        } else {
            place.need / (much * wanted.density).max(1e-6)
        };
        if share >= MOST_AMOUNT {
            continue;
        }
        let mut left = kind * sum;
        let kind = wanted.weights.iter().position(|weight| { left -= weight; left < 0.0 }).unwrap_or(0);
        let placed = Placed { at: place.at, rotation: place.rotation, scale: place.scale * wanted.scale, need: share, own };
        found[kind].push((key_of((place.at * wanted.metres / BLOCK).floor().as_ivec3()), placed));
    }
    let rows = |mut plants: Vec<(u64, Placed)>| {
        plants.sort_by_key(|(key, _)| *key);
        let (mut blocks, mut start) = (vec![], 0);
        for block in plants.chunk_by(|a, b| a.0 == b.0) {
            blocks.push((block[0].0, start..start + block.len()));
            start += block.len();
        }
        Rows { places: plants.into_iter().map(|(_, placed)| placed).collect(), blocks }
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
    use crate::surface::{Growth, Paint};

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
        let mut ivy = Plants {
            coming: Some((wanted, Arc::new(OnceLock::from(prepared)))), light: Some(Vec3::Y), ..Default::default()
        };
        assert!(ivy.follow(&look, 1, &cover, &cells, &mesh, Vec3::Y, Affine3::IDENTITY, || Vec3::Y));
        let before = ivy.sown[0].clone();
        let turn = Quat::from_rotation_z(30f32.to_radians());
        assert!(!ivy.follow(&look, 1, &cover, &cells, &mesh, Vec3::Y, Affine3::IDENTITY, || turn * Vec3::Y));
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
