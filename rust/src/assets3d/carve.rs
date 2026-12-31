//! Models from which parts are taken: a corner of a wall, a hole, the top of a column. What is left and the rubble below it go into
//! one `.glb` file, which is a model like any other and costs no more to draw than the one it was made from. Its first node is
//! what still stands, and the second one is the rubble.

use std::path::Path;

use glam::{Affine3A, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::bake::{Source, append, digest_of, failure, fragment, source_of, spread, used_images};
use super::{AssetPath, Bake, BakeState, CookFailure, CookId, Whole};
use crate::blockout3d::pieces::{Carved, INTERIOR, MasonrySkipped, Region, Removed, Run, carve_upright};
use crate::components3d::Ruin3D;
use crate::physics3d::{Fragment3D, Ground3D, settle_cut};
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::export::{Export, extras_of, glb_with};
use crate::render3d::nanite::mesh3d::import::{FolderFiles, ImportFiles, ImportedImage, ImportedMaterial, read_image};

/// Goes up when files from before can't be read any more.
const VERSION: u32 = 1;
/// Names of the two nodes.
const RUIN: &str = "ruin";
const RUBBLE: &str = "rubble";

/// A region to take out, and the look of the break.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    /// Its slot doesn't count. Cuts with the same texture share one.
    pub region: Region,
    /// The texture on the faces of the break, one repeat to a metre. If there is a file beside it whose name ends in `_normal`,
    /// that is its relief. Without a texture the break looks like the model.
    pub interior: AssetPath,
}

/// What is taken from what.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CutsOf {
    pub of: Whole,
    /// Where two of them overlap the first one counts.
    pub cuts: Vec<Cut>,
    /// The thickness in metres that sheets without an inside get where they break. Without it only closed models can be cut.
    pub repair: Option<f32>,
    /// How large the model is in the world.
    pub scale: Vec3,
    /// Opposite gravity in the space of the scaled model.
    #[serde(default = "level_up")]
    pub support_up: Vec3,
}

fn level_up() -> Vec3 { Vec3::Y }

/// What a file says besides its meshes.
#[derive(Serialize, Deserialize)]
struct About {
    version: u32,
    of: CutsOf,
    /// Of the model file, to see later whether it has changed.
    content: CookId,
}

/// A model with parts taken out. It is worked out once, and then somebody can look at it, let the rubble fall and write the file.
pub struct CutModel {
    of: CutsOf,
    source: Source,
    carved: Carved,
    /// Where each piece of the rubble goes, in the space of the model. `None` for one that is gone.
    falls: Vec<Option<Affine3A>>,
    materials: Vec<ImportedMaterial>,
    images: Vec<ImportedImage>,
}

impl CutModel {
    /// Reads the model and cuts it. It works on many threads and still takes seconds for a large model, so nobody calls it who has
    /// to draw.
    pub fn new(root: &Path, of: &CutsOf) -> Result<Self, CookFailure> {
        Self::with_run(root, of, &spread)
    }

    /// Applies manual cuts first, then the seeded ruin to the same original mesh. A preview uses fewer rubble fragments.
    pub fn with_ruin(root: &Path, of: &CutsOf, ruin: &Ruin3D, preview: bool) -> Result<Self, CookFailure> {
        Self::with_ruin_run(root, of, ruin, preview, &spread)
    }

    /// Same as [`Self::with_ruin`], using the caller's parallel work runner.
    pub(super) fn with_ruin_run(root: &Path, of: &CutsOf, ruin: &Ruin3D, preview: bool, run: &Run<'_>) -> Result<Self, CookFailure> {
        let source = source_of(root, &of.of)?;
        let cuts = combine_ruin(of, &source, ruin, preview);
        Self::from_source(root, &cuts, source, run)
    }

    /// Complete cut recipe for an entity with a [`Ruin3D`], used to check whether its bake is up to date.
    pub fn ruin_cuts_of(root: &Path, of: &CutsOf, ruin: &Ruin3D) -> Result<CutsOf, CookFailure> {
        let source = source_of(root, &of.of)?;
        Ok(combine_ruin(of, &source, ruin, false))
    }

    pub(super) fn with_run(root: &Path, of: &CutsOf, run: &Run<'_>) -> Result<Self, CookFailure> {
        let source = source_of(root, &of.of)?;
        Self::from_source(root, of, source, run)
    }

    fn from_source(root: &Path, of: &CutsOf, source: Source, run: &Run<'_>) -> Result<Self, CookFailure> {
        let mut textures: Vec<&AssetPath> = vec![];
        let regions: Vec<Region> = of
            .cuts
            .iter()
            .map(|cut| {
                let at = textures.iter().position(|known| **known == cut.interior).unwrap_or_else(|| {
                    textures.push(&cut.interior);
                    textures.len() - 1
                });
                Region { slot: slot_name(at), ..cut.region.clone() }
            })
            .collect();
        let carved = carve_upright(&source.mesh, &regions, of.repair, of.scale, of.support_up, run)?;

        let mut images = source.images.clone();
        let mut looks = Vec::with_capacity(textures.len());
        for texture in &textures {
            looks.push(broken_look(root, texture, &source, &mut images)?);
        }
        let own = source.mesh.slots.len();
        let slots = carved.rest.slots.iter().enumerate();
        let materials = slots.map(|(at, slot)| {
            let look = if at < own { source.materials.get(at) } else { looks.get(at - own) };
            ImportedMaterial { name: slot.name.clone(), ..look.cloned().unwrap_or_default() }
        });
        let materials = materials.collect();
        let falls = vec![Some(Affine3A::IDENTITY); carved.rubble.len()];
        Ok(Self { of: of.clone(), source, carved, falls, materials, images })
    }

    /// What still stands, in the space of the model.
    pub fn rest(&self) -> &TriMesh {
        &self.carved.rest
    }

    /// The result a viewport can draw before the rubble settles. Its maps still refer to the imported images.
    pub(super) fn into_draft(self) -> (TriMesh, Vec<ImportedMaterial>, Vec<ImportedImage>) {
        (self.carved.rest, self.materials, self.images)
    }

    /// Cubic metres that each cut took. One with 0 has missed the model.
    pub fn taken(&self) -> &[f32] {
        &self.carved.taken
    }

    /// Parts of the model that a cut reaches and that couldn't be cut. They are still whole.
    pub fn whole(&self) -> usize {
        self.carved.whole
    }

    /// Shells where a support check couldn't be completed, even though the region cut succeeded.
    pub fn unchecked_support(&self) -> usize {
        self.carved.unchecked_support
    }

    /// Regions where masonry was requested but fell back to the rough fracture, with the reason.
    pub fn masonry_skipped(&self) -> &[(usize, MasonrySkipped)] {
        &self.carved.masonry_skipped
    }

    /// Pieces of rubble that are there.
    pub fn pieces(&self) -> usize {
        self.falls.iter().flatten().count()
    }

    /// Lets the rubble fall, once. The model is at `place` in the world, and `grounds` are what is around it there. The rubble lies on
    /// them and on what still stands. `goes_on` is asked before each step, and with a no the pieces stay where they are then.
    pub fn settle(&mut self, place: &Affine3A, mut grounds: Vec<Ground3D>, gravity: Vec3, goes_on: impl FnMut() -> bool) {
        if self.carved.rubble.is_empty() || !place.is_finite() || place.matrix3.determinant() == 0.0 {
            return;
        }
        let rest = &self.carved.rest;
        let positions = rest.positions.iter().map(|p| place.transform_point3(*p)).collect();
        grounds.push(Ground3D { positions, indices: rest.indices.clone() });
        let pieces: Vec<Fragment3D> = self.carved.rubble.iter().map(fragment).collect();
        let up = (-gravity).normalize_or(Vec3::Y);
        let original_slots = self.source.mesh.slots.len();
        let outward: Vec<_> = self.carved.rubble.iter().map(|piece| release_along(&piece.mesh, original_slots, place, up)).collect();
        let back = place.inverse();
        let ways = settle_cut(&pieces, place, &grounds, gravity, &outward, goes_on);
        self.falls = ways.into_iter().map(|way| way.map(|way| back * way * *place)).collect();
    }

    /// The rubble where it lies, in the space of the model.
    pub fn rubble(&self) -> TriMesh {
        let mut all = TriMesh { slots: self.carved.rest.slots.clone(), ..TriMesh::default() };
        for (piece, way) in self.carved.rubble.iter().zip(&self.falls) {
            if let Some(way) = way {
                append(&mut all, &piece.mesh, Some(way));
            }
        }
        all
    }

    /// The file.
    pub fn bake(&self) -> Result<Bake, CookFailure> {
        let (mut rest, rubble) = (self.carved.rest.clone(), self.rubble());
        let mut beside = Some(rubble).filter(|mesh| !mesh.is_empty());
        if rest.is_empty() {
            // The first node can't be empty, and nothing but rubble is left.
            rest = beside.take().ok_or_else(|| failure(RUIN, "the cuts leave nothing of the model"))?;
        }
        let used: Vec<bool> = (0..self.materials.len())
            .map(|slot| rest.triangle_slots.iter().chain(beside.iter().flat_map(|mesh| &mesh.triangle_slots)).any(|own| usize::from(*own) == slot))
            .collect();
        let mut materials = self.materials.clone();
        let images = used_images(&mut materials, &used, &self.images);
        let about = About { version: VERSION, of: self.of.clone(), content: self.source.content };
        let about = serde_json::to_value(about).map_err(|error| failure(RUIN, error.to_string()))?;
        let extras = serde_json::json!({ "horizon_cuts": about });
        let export = Export { name: RUIN, mesh: &rest, materials: &materials, images: &images, extras: Some(&extras) };
        let others: Vec<(&str, &TriMesh)> = beside.iter().map(|mesh| (RUBBLE, mesh)).collect();
        let bytes = glb_with(&export, &others).map_err(|error| failure(RUIN, error.to_string()))?;
        let triangles = rest.indices.len() + beside.map_or(0, |mesh| mesh.indices.len());
        Ok(Bake { bytes, chunks: self.pieces(), triangles })
    }
}

/// The original faces of a shard point out of the hollow. A fracture face is a contact with the model or the next shard.
fn release_along(mesh: &TriMesh, original_slots: usize, place: &Affine3A, up: Vec3) -> Vec3 {
    let sign = place.matrix3.determinant().signum();
    let normals = mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, slot)| usize::from(**slot) < original_slots).map(|(triangle, _)| {
        let [a, b, c] = triangle.map(|at| mesh.positions[at as usize]);
        let normal = place.transform_vector3(b - a).cross(place.transform_vector3(c - a)) * sign;
        normal.reject_from_normalized(up)
    });
    let (sum, largest) = normals.fold((Vec3::ZERO, Vec3::ZERO), |(sum, largest), next| {
        (sum + next, if next.length_squared() > largest.length_squared() { next } else { largest })
    });
    // On a pane, opposite sides can cancel. Use the largest open face when neither side predominates.
    let way = if sum.length_squared() > largest.length_squared() * 0.01 { sum } else { largest };
    way.normalize_or_zero()
}

/// Appends the ruin recipe regions after any manual cuts. Preview halves rubble piece counts.
fn combine_ruin(of: &CutsOf, source: &Source, ruin: &Ruin3D, preview: bool) -> CutsOf {
    let mut cuts = of.clone();
    let mut regions = ruin.cuts(&source.mesh, of.scale);
    if preview {
        for cut in &mut regions {
            if let Removed::Rubble { pieces } = &mut cut.region.removed {
                *pieces = (*pieces).div_ceil(2).max(2);
            }
        }
    }
    cuts.cuts.extend(regions);
    cuts
}

/// The first one has the name that a [`Material3D`](crate::components3d::Material3D) for a break has everywhere.
fn slot_name(at: usize) -> String {
    if at == 0 { INTERIOR.into() } else { format!("{INTERIOR}_{}", at + 1) }
}

/// The material of a break.
fn broken_look(root: &Path, texture: &AssetPath, source: &Source, images: &mut Vec<ImportedImage>) -> Result<ImportedMaterial, CookFailure> {
    if texture.is_empty() {
        // The one that most of the model has.
        let mut count = vec![0usize; source.materials.len()];
        for &slot in &source.mesh.triangle_slots {
            if let Some(count) = count.get_mut(usize::from(slot)) {
                *count += 1;
            }
        }
        let most = (0..count.len()).rev().max_by_key(|at| count[*at]);
        return Ok(most.map(|at| source.materials[at].clone()).unwrap_or_default());
    }
    let path = texture.as_str();
    let files = FolderFiles::in_project(root, path).map_err(|why| failure(path, why.to_string()))?;
    let mut read = |path: &str| -> Result<usize, CookFailure> {
        let bytes = files.read(path).map_err(|why| failure(path, why.to_string()))?;
        images.push(read_image(path, &bytes).map_err(|why| failure(path, why.to_string()))?);
        Ok(images.len() - 1)
    };
    let color = read(path)?;
    let relief = path.rsplit_once('.').map(|(name, ending)| format!("{name}_normal.{ending}"));
    let relief = relief.filter(|path| files.resolve(path).is_ok()).map(|path| read(&path)).transpose()?;
    Ok(ImportedMaterial {
        base_color: Vec4::ONE,
        base_color_map: Some(color),
        normal_map: relief,
        metallic: 0.0,
        roughness: 0.95,
        ..Default::default()
    })
}

/// What was taken from what to get the file with these bytes. `None` for any other file.
pub fn cuts_in(bytes: &[u8]) -> Option<CutsOf> {
    about_of(bytes).map(|about| about.of)
}

fn about_of(bytes: &[u8]) -> Option<About> {
    let mut extras = extras_of(bytes)?;
    serde_json::from_value(extras.get_mut("horizon_cuts")?.take()).ok().filter(|about: &About| about.version == VERSION)
}

/// Whether a file is what these cuts give now. It reads the model, so it takes as long as that. Where the rubble lies doesn't count.
pub fn cut_state(root: &Path, cuts: &CutsOf, file: &AssetPath) -> BakeState {
    let bytes = FolderFiles::in_project(root, file.as_str()).and_then(|files| files.read(file.as_str())).ok();
    let Some(about) = bytes.and_then(|bytes| about_of(&bytes)) else { return BakeState::Missing };
    if same_recipe(&about.of, cuts) && digest_of(root, &cuts.of) == Some(about.content) { BakeState::UpToDate } else { BakeState::Outdated }
}

fn same_recipe(a: &CutsOf, b: &CutsOf) -> bool {
    a.of == b.of && a.repair == b.repair && a.scale == b.scale && a.support_up.abs_diff_eq(b.support_up, 1e-6)
        && a.cuts.len() == b.cuts.len() && a.cuts.iter().zip(&b.cuts).all(|(a, b)| {
        let (turn_a, turn_b) = (a.region.rotation, b.region.rotation);
        if a.interior != b.interior || !(turn_a.abs_diff_eq(turn_b, 1e-6) || turn_a.abs_diff_eq(-turn_b, 1e-6)) {
            return false;
        }
        let mut region = a.region.clone();
        region.rotation = turn_b;
        region == b.region
    })
}

#[cfg(test)]
mod tests {
    use rapier3d::geometry::{SharedShape, TriMeshFlags};
    use rapier3d::math::{Pose, Vector};
    use rapier3d::parry::query::contact;
    use rapier3d::parry::shape::{ConvexPolyhedron, Shape};

    use super::*;
    use crate::blockout3d::csg::BlockTree;
    use crate::blockout3d::pieces::Removed;
    use crate::blockout3d::{BlockShape, BlockSpec};
    use crate::render3d::nanite::mesh3d::import::{NoFiles, import};

    const DOWN: Vec3 = Vec3::new(0.0, -9.81, 0.0);

    /// A wall on the ground whose corner comes off.
    fn cuts() -> CutsOf {
        let wall = BlockTree::new(BlockSpec { shape: BlockShape::Box, size: Vec3::new(3.0, 2.0, 0.3) }, "brick");
        let region = Region { center: Vec3::new(1.5, 1.0, 0.0), size: Vec3::splat(1.4), seed: 4, removed: Removed::Rubble { pieces: 12 }, ..Region::default() };
        CutsOf { of: Whole::Block(wall), cuts: vec![Cut { region, ..Cut::default() }], repair: None, scale: Vec3::ONE, support_up: Vec3::Y }
    }

    fn floor() -> Ground3D {
        let positions = [(-9.0, -9.0), (9.0, -9.0), (9.0, 9.0), (-9.0, 9.0)].map(|(x, z)| Vec3::new(x, 0.0, z)).to_vec();
        Ground3D { positions, indices: vec![[0, 2, 1], [0, 3, 2]] }
    }

    fn has_support(model: &CutModel, place: Affine3A, floor: &Ground3D) {
        let vector = |point: Vec3| Vector::from_array(point.to_array());
        let wall = model.rest();
        let standing = SharedShape::trimesh_with_flags(
            wall.positions.iter().map(|point| vector(place.transform_point3(*point))).collect(),
            wall.indices.clone(),
            TriMeshFlags::FIX_INTERNAL_EDGES,
        ).unwrap();
        let ground = SharedShape::trimesh(floor.positions.iter().copied().map(vector).collect(), floor.indices.clone()).unwrap();
        let pieces: Vec<_> = model.carved.rubble.iter().zip(&model.falls).map(|(piece, way)| {
            let to = place * way.expect("a piece was lost");
            let middle = to.transform_point3(piece.middle);
            let points = || piece.hull.points.iter().map(|point| to.transform_point3(*point) - middle);
            let radius = points().map(Vec3::length).fold(0.0, f32::max);
            let inset = 1.0 - (0.02 / radius).min(0.2);
            let points: Vec<_> = points().map(|point| vector(middle + point * inset)).collect();
            let hull = ConvexPolyhedron::from_convex_mesh(points.clone(), &piece.hull.triangles)
                .or_else(|| ConvexPolyhedron::from_convex_hull(&points)).unwrap();
            (hull, middle)
        }).collect();
        let mut on_floor = 0;
        for (number, (piece, middle)) in pieces.iter().enumerate() {
            let touches = |surface: &dyn Shape| {
                contact(&Pose::IDENTITY, piece, &Pose::IDENTITY, surface, 0.005).unwrap()
                    .is_some_and(|hit| hit.point2.y < middle.y && hit.normal2.y > 0.1)
            };
            if touches(ground.as_ref()) {
                on_floor += 1;
                continue;
            }
            assert!(touches(standing.as_ref()) || pieces.iter().any(|(other, at)| at.y < middle.y && touches(other)),
                "piece {number} at {middle} has no support below it");
        }
        assert!(on_floor * 2 > pieces.len(), "{on_floor} of {} pieces are on the floor", pieces.len());
    }

    #[test]
    fn a_broken_corner_lies_below_the_wall_in_the_file() {
        let folder = std::env::temp_dir();
        let mut model = CutModel::new(&folder, &cuts()).unwrap();
        assert!(model.taken()[0] > 0.05 && model.whole() == 0, "{:?}", model.taken());
        let place = Affine3A::from_translation(Vec3::Y);
        model.settle(&place, vec![floor()], DOWN, || true);
        let rubble = model.rubble();
        let (low, _) = rubble.bounds().unwrap();
        // The model starts a metre above the ground.
        assert!((-1.05..-0.95).contains(&low.y), "{low}");
        has_support(&model, place, &floor());

        let bake = model.bake().unwrap();
        assert_eq!(cuts_in(&bake.bytes), Some(cuts()));
        let read = import("wall.glb", &bake.bytes, &NoFiles).unwrap();
        assert_eq!(read.warnings, Vec::<String>::new());
        let nodes: Vec<_> = read.nodes.iter().map(|node| (node.name.as_str(), read.meshes[node.mesh.unwrap()].mesh.indices.len())).collect();
        assert_eq!(nodes, [(RUIN, model.rest().indices.len()), (RUBBLE, rubble.indices.len())]);
        assert!(read.materials.iter().any(|material| material.name == INTERIOR));

        let mut again = CutModel::new(&folder, &cuts()).unwrap();
        again.settle(&place, vec![floor()], DOWN, || true);
        assert!(again.bake().unwrap() == bake, "the same cuts give another file");
    }

    #[test]
    fn a_ruin_extends_the_manual_cutter_and_preview_uses_fewer_fragments() {
        let root = std::env::temp_dir();
        let base = cuts();
        let ruin = Ruin3D { amount: 1.0, growth: 0.6, lean: 0.5, seed: 21, ..Default::default() };
        let final_build = CutModel::with_ruin(&root, &base, &ruin, false).unwrap();
        let preview = CutModel::with_ruin(&root, &base, &ruin, true).unwrap();
        assert_eq!(&final_build.of.cuts[..base.cuts.len()], &base.cuts);
        assert!(final_build.of.cuts.iter().any(|cut| matches!(cut.region.removed, Removed::Moved(_))));
        assert_eq!(final_build.taken(), preview.taken());
        assert!(preview.pieces() < final_build.pieces(), "preview {} should be fewer than final {}", preview.pieces(), final_build.pieces());
        assert_eq!(final_build.of, CutModel::with_ruin(&root, &base, &ruin, false).unwrap().of);
        assert_ne!(final_build.of, CutModel::with_ruin(&root, &base, &Ruin3D { seed: 22, ..ruin.clone() }, false).unwrap().of);
        assert_eq!(ruin.growth(Default::default()).unwrap().amount, 0.6);
    }

    #[test]
    fn a_file_knows_what_it_was_made_from() {
        let folder = std::env::temp_dir().join(format!("horizon-cuts-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let original = AssetPath::new("original.glb");
        let mesh = BlockSpec { shape: BlockShape::Box, size: Vec3::new(3.0, 2.0, 0.3) }.mesh();
        let materials = [ImportedMaterial { name: mesh.slots[0].name.clone(), ..Default::default() }];
        let export = Export { name: "wall", mesh: &mesh, materials: &materials, images: &[], extras: None };
        let bytes = glb_with(&export, &[]).unwrap();
        let path = folder.join(original.as_str());
        std::fs::write(&path, &bytes).unwrap();
        let recipe = CutsOf { of: Whole::Model(original), ..cuts() };

        let file = AssetPath::new("wall.glb");
        assert_eq!(cut_state(&folder, &recipe, &file), BakeState::Missing);
        let baked = CutModel::new(&folder, &recipe).unwrap().bake().unwrap();
        std::fs::write(folder.join(file.as_str()), baked.bytes).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "baking cannot write the original");
        assert_eq!(cut_state(&folder, &recipe, &file), BakeState::UpToDate);
        let mut equivalent = recipe.clone();
        equivalent.cuts[0].region.rotation = -equivalent.cuts[0].region.rotation;
        assert_eq!(cut_state(&folder, &equivalent, &file), BakeState::UpToDate);
        let mut other = recipe;
        other.cuts[0].region.seed += 1;
        assert_eq!(cut_state(&folder, &other, &file), BakeState::Outdated);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
