//! Parts that are taken out of a model before the game: a corner of a wall, a hole, the top of a column.

use super::*;
#[cfg(not(target_arch = "wasm32"))]
use crate::assets3d::{Cut, CutModel, CutsOf};
use crate::blockout3d::pieces::{DEFAULT_SUPPORT_WIDTH, RegionShape};
use crate::components3d::{PrototypeBlock3D, Ruin3D};
use crate::scene::Entity;

/// Takes a part out of the model or block beside it. Whoever builds the scene cuts it once and stores what is left in a file, so
/// this component does nothing in the game. An entity has one for each part, and all of them go into the same file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cut3D {
    /// What shape to take from the model.
    pub shape: RegionShape,
    /// In the space of the model.
    pub center: Vec3,
    /// Metres in the world. A stroke is as wide as `x`.
    pub size: Vec3,
    /// Pitch, yaw and roll in degrees.
    pub rotation: Vec3,
    /// Of a stroke, in the space of the model.
    pub points: Vec<Vec3>,
    /// From 0 for a smooth break to 1.
    pub jaggedness: f32,
    /// The texture on the faces of the break, one repeat to a metre.
    pub interior: AssetPath,
    /// Metres that a sheet without an inside gets where it breaks. The largest of an entity counts.
    pub thickness: f32,
    /// Minimum width in metres for support at the break. Zero still detaches disconnected pieces.
    pub support_width: f32,
    /// The repeating masonry joint spacing in metres along x, y (course height), and z. Zero keeps a rough cut.
    #[serde(default)]
    pub masonry: Vec3,
    /// The start of an even course in model space, used to align the fracture with the visible joint pattern.
    #[serde(default)]
    pub masonry_origin: Vec3,
    /// What becomes of the part that was cut out.
    pub removed: CutRemoved3D,
    /// About how many pieces of rubble.
    pub chunks: u32,
    /// Another value gives a different fracture and pieces of rubble.
    pub seed: u32,
    /// The model from before the cuts. It only counts while the mesh beside it shows `baked`. Whoever sets another model there has a
    /// new one to cut.
    pub model: AssetPath,
    /// The file with what is left.
    pub baked: AssetPath,
}

/// What becomes of the part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CutRemoved3D {
    #[default]
    Vanish,
    Rubble,
}

impl Default for Cut3D {
    fn default() -> Self {
        Self {
            shape: RegionShape::Sphere,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            rotation: Vec3::ZERO,
            points: vec![],
            jaggedness: 0.5,
            interior: AssetPath::default(),
            thickness: 0.2,
            support_width: DEFAULT_SUPPORT_WIDTH,
            masonry: Vec3::ZERO,
            masonry_origin: Vec3::ZERO,
            removed: CutRemoved3D::Vanish,
            chunks: 24,
            seed: 0,
            model: AssetPath::default(),
            baked: AssetPath::default(),
        }
    }
}

impl Component for Cut3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cut3D {
    /// The same for the cutter.
    pub fn cut(&self) -> Cut {
        use crate::blockout3d::pieces::{Masonry, Region, Removed};
        let finite = |at: Vec3| if at.is_finite() { at } else { Vec3::ZERO };
        let turn = finite(self.rotation).map(f32::to_radians);
        let pieces = self.chunks.clamp(2, MOST_PIECES as u32);
        let region = Region {
            shape: self.shape,
            center: finite(self.center),
            size: finite(self.size),
            rotation: Quat::from_euler(glam::EulerRot::YXZ, turn.y, turn.x, turn.z).normalize(),
            points: self.points.iter().copied().filter(|p| p.is_finite()).collect(),
            jaggedness: self.jaggedness,
            support_width: Some(if self.support_width.is_finite() { self.support_width.max(0.0) } else { DEFAULT_SUPPORT_WIDTH }),
            masonry: (self.masonry.min_element() > 0.0 && self.masonry.is_finite()).then(|| Masonry {
                unit: self.masonry,
                origin: finite(self.masonry_origin),
            }),
            seed: self.seed,
            removed: if self.removed == CutRemoved3D::Rubble { Removed::Rubble { pieces } } else { Removed::Vanish },
            ..Region::default()
        };
        Cut { region, interior: self.interior.clone() }
    }
}

/// The model of an entity as it was before anything was taken from it. `shown` is what its mesh shows, and `kept` are the original
/// and the bake as each of its components has them. `None` if nobody knows the original of a bake any more.
pub fn model_before_cuts<'a>(shown: &'a AssetPath, mut kept: impl Iterator<Item = (&'a AssetPath, &'a AssetPath)>) -> Option<&'a AssetPath> {
    let mut is_bake = false;
    let known = kept.find_map(|(model, baked)| {
        let of_this = !baked.is_empty() && baked == shown;
        is_bake |= of_this;
        (of_this && !model.is_empty() && model != baked).then_some(model)
    });
    known.or_else(|| (!is_bake).then_some(shown))
}

/// What the cuts of an entity take from what. It is always the model from before the first cut, however often somebody has cut
/// since. `None` for an entity without any cut that is switched on, or with nothing to cut.
#[cfg(not(target_arch = "wasm32"))]
pub fn cuts_of(world: &World, id: EntityId) -> Option<CutsOf> {
    let entity = world.entity(id)?;
    let cuts: Vec<&Cut3D> = entity.enabled_components::<Cut3D>().collect();
    if cuts.is_empty() {
        return None;
    }
    base_cuts_of(world, id, entity, &cuts)
}

/// The base cut recipe and active [`Ruin3D`] of an entity, including any manual cuts on it.
#[cfg(not(target_arch = "wasm32"))]
pub fn ruin_of(world: &World, id: EntityId) -> Option<(CutsOf, Ruin3D)> {
    let entity = world.entity(id)?;
    let ruin = entity.enabled_components::<Ruin3D>().next()?.clone();
    let cuts: Vec<&Cut3D> = entity.enabled_components::<Cut3D>().collect();
    let base = base_cuts_of(world, id, entity, &cuts)?;
    Some((base, ruin))
}

/// Builds the base [`CutsOf`] from the entity's original geometry and any active manual cuts.
#[cfg(not(target_arch = "wasm32"))]
pub fn base_cuts_of(world: &World, id: EntityId, entity: &Entity, cuts: &[&Cut3D]) -> Option<CutsOf> {
    let of = match source_mesh(entity) {
        Some(shown) if !cut_replaces_block(entity) => {
            let cut_pairs = entity.components::<Cut3D>().map(|cut| (&cut.model, &cut.baked));
            let ruin_pairs = entity.components::<Ruin3D>().map(|ruin| (&ruin.model, &ruin.baked));
            Whole::Model(model_before_cuts(shown, cut_pairs.chain(ruin_pairs))?.clone())
        }
        _ => Whole::Block(block_tree(world, id)?),
    };
    let thick = if cuts.is_empty() {
        0.2
    } else {
        cuts.iter().map(|cut| cut.thickness).filter(|thick| thick.is_finite()).fold(0.001, f32::max)
    };
    // As for what breaks: the last digits are noise.
    let pose = world_pose(world, id)?;
    let scale = pose.scale.abs().map(|along| (along * 1e3).round().max(1.0) / 1e3);
    let world_up = world.resources.get::<Physics3D>().and_then(|physics| (-physics.gravity()).try_normalize()).unwrap_or(Vec3::Y);
    let matrix = world.world_matrix(id)?;
    let support_up = ((matrix.matrix3.transpose() * world_up) / scale).normalize_or(Vec3::Y);
    Some(CutsOf { of, cuts: cuts.iter().copied().map(Cut3D::cut).collect(), repair: Some(thick.min(10.0)), scale, support_up })
}

fn source_mesh(entity: &Entity) -> Option<&AssetPath> {
    entity.enabled_components::<Mesh3D>().map(|mesh| &mesh.asset).find(|asset| !asset.is_empty())
}

/// A baked mesh can stand in for a procedural block while the editable block remains in the scene.
pub fn cut_replaces_block(entity: &Entity) -> bool {
    if entity.enabled_components::<PrototypeBlock3D>().next().is_none() {
        return false;
    }
    source_mesh(entity).is_some_and(|asset| {
        entity.enabled_components::<Cut3D>().any(|cut| cut.model.is_empty() && cut.baked == *asset)
            || entity.enabled_components::<Ruin3D>().any(|ruin| ruin.model.is_empty() && ruin.baked == *asset)
    })
}

/// Why the model that an entity shows isn't what its cuts or ruin give, for whoever publishes the game. `None` if all is well. It reads the
/// model and the bake.
#[cfg(not(target_arch = "wasm32"))]
pub fn cut_problem(root: &std::path::Path, world: &World, id: EntityId) -> Option<String> {
    use crate::assets3d::{BakeState, cut_state};
    let entity = world.entity(id)?;
    let name = &entity.name;
    if entity.enabled_components::<Ruin3D>().next().is_some() {
        let Some((base, ruin)) = ruin_of(world, id) else {
            return Some(format!("the ruin of `{name}` has no model to cut. Set its original model again"));
        };
        let shows = entity.enabled_components::<Mesh3D>().any(|mesh| !ruin.baked.is_empty() && mesh.asset == ruin.baked);
        let state = if shows {
            CutModel::ruin_cuts_of(root, &base, &ruin)
                .map_or(BakeState::Missing, |complete| cut_state(root, &complete, &ruin.baked))
        } else {
            BakeState::Missing
        };
        return match state {
            BakeState::UpToDate => None,
            BakeState::Outdated => Some(format!("`{name}` or its ruin has changed since `{}` was baked. Apply the ruin again", ruin.baked.as_str())),
            BakeState::Missing => Some(format!("the ruin of `{name}` isn't applied. Apply it, or remove the `Ruin3D`")),
        };
    }
    let cut = entity.enabled_components::<Cut3D>().next()?;
    let Some(cuts) = cuts_of(world, id) else {
        return Some(format!("the cuts of `{name}` have no model to cut. Set its original model again"));
    };
    let shows = entity.enabled_components::<Mesh3D>().any(|mesh| !cut.baked.is_empty() && mesh.asset == cut.baked);
    match if shows { cut_state(root, &cuts, &cut.baked) } else { BakeState::Missing } {
        BakeState::UpToDate => None,
        BakeState::Outdated => Some(format!("`{name}` or its cuts have changed since `{}` was baked. Apply the cuts again", cut.baked.as_str())),
        BakeState::Missing => Some(format!("the cuts of `{name}` aren't applied. Apply them, or remove the `Cut3D`")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::blockout3d::pieces::Removed;
    use crate::scene::{Spatial, Transform3D};

    #[test]
    fn a_baked_block_still_has_its_original_tree_for_later_cuts() {
        let mut world = World::new();
        let block = world.spawn("Block");
        world.set_spatial(block, Spatial::D3(Transform3D::default()));
        world.add(block, PrototypeBlock3D::default());
        world.add(block, Cut3D::default());
        let original = cuts_of(&world, block).unwrap();
        let baked = AssetPath::new("ruins/block.glb");
        world.add(block, Mesh3D { asset: baked.clone(), ..Default::default() });
        world.get_mut::<Cut3D>(block).unwrap().baked = baked;
        assert!(cut_replaces_block(world.entity(block).unwrap()));
        assert_eq!(cuts_of(&world, block), Some(original));
        world.get_mut::<Mesh3D>(block).unwrap().asset = AssetPath::new("models/another.glb");
        assert!(!cut_replaces_block(world.entity(block).unwrap()));
        assert!(matches!(cuts_of(&world, block).unwrap().of, Whole::Model(_)));
    }

    #[test]
    fn an_entity_on_its_side_uses_gravity_in_model_space() {
        let mut world = World::new();
        let column = world.spawn("Column");
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        world.set_spatial(column, Spatial::D3(Transform3D { rotation, ..Default::default() }));
        world.add(column, PrototypeBlock3D::default());
        world.add(column, Cut3D::default());
        assert!(cuts_of(&world, column).unwrap().support_up.abs_diff_eq(Vec3::X, 1e-6));
    }

    #[test]
    fn a_second_cut_starts_from_the_first_model() {
        let mut world = World::new();
        let wall = world.spawn("Wall");
        world.set_spatial(wall, Spatial::D3(Transform3D { scale: Vec3::splat(2.0), ..Default::default() }));
        world.add(wall, Mesh3D { asset: AssetPath::new("models/wall.glb"), ..Default::default() });
        assert_eq!(cuts_of(&world, wall), None);
        world.add(wall, Cut3D { removed: CutRemoved3D::Rubble, chunks: 9, ..Default::default() });
        let first = cuts_of(&world, wall).unwrap();
        assert_eq!((&first.of, first.scale), (&Whole::Model(AssetPath::new("models/wall.glb")), Vec3::splat(2.0)));
        assert_eq!(first.cuts[0].region.removed, Removed::Rubble { pieces: 9 });

        // The tool has shown the baked file since.
        world.get_mut::<Mesh3D>(wall).unwrap().asset = AssetPath::new("ruins/Street_Wall.glb");
        assert_eq!(cuts_of(&world, wall).unwrap().of, Whole::Model(AssetPath::new("ruins/Street_Wall.glb")));
        let cut = world.get_mut::<Cut3D>(wall).unwrap();
        cut.baked = AssetPath::new("ruins/Street_Wall.glb");
        assert_eq!(cuts_of(&world, wall), None, "a bake is no original");
        world.get_mut::<Cut3D>(wall).unwrap().model = AssetPath::new("models/wall.glb");
        assert_eq!(cuts_of(&world, wall), Some(first));
        world.add(wall, Cut3D { center: Vec3::X, thickness: 0.4, ..Default::default() });
        let both = cuts_of(&world, wall).unwrap();
        assert_eq!((both.cuts.len(), both.repair), (2, Some(0.4)));
        assert_eq!(both.of, Whole::Model(AssetPath::new("models/wall.glb")));

        // Somebody has given it another model.
        world.get_mut::<Mesh3D>(wall).unwrap().asset = AssetPath::new("models/tower.glb");
        assert_eq!(cuts_of(&world, wall).unwrap().of, Whole::Model(AssetPath::new("models/tower.glb")));
        assert!(cut_problem(&std::env::temp_dir(), &world, wall).unwrap().contains("aren't applied"));
    }

    #[test]
    fn a_ruin_shares_original_model_tracking_and_checks_its_bake() {
        let folder = std::env::temp_dir().join(format!("horizon-ruin-check-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut world = World::new();
        let pillar = world.spawn("Pillar");
        world.set_spatial(pillar, Spatial::D3(Transform3D::default()));
        world.add(pillar, PrototypeBlock3D::default());
        world.add(pillar, Ruin3D { amount: 0.65, seed: 7, ..Default::default() });
        assert!(cut_problem(&folder, &world, pillar).unwrap().contains("isn't applied"));

        let (base, ruin) = ruin_of(&world, pillar).unwrap();
        let baked = CutModel::with_ruin(&folder, &base, &ruin, false).unwrap().bake().unwrap();
        let file = AssetPath::new("ruins/Square_Pillar.glb");
        std::fs::create_dir_all(folder.join("ruins")).unwrap();
        std::fs::write(folder.join(file.as_str()), baked.bytes).unwrap();
        world.add(pillar, Mesh3D { asset: file.clone(), ..Default::default() });
        world.get_mut::<Ruin3D>(pillar).unwrap().baked = file;
        assert!(cut_replaces_block(world.entity(pillar).unwrap()));
        assert_eq!(cut_problem(&folder, &world, pillar), None);

        world.get_mut::<Ruin3D>(pillar).unwrap().seed = 8;
        assert!(cut_problem(&folder, &world, pillar).unwrap().contains("has changed"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
