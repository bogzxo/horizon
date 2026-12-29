//! A landscape that the engine makes and streams by itself, and the parts of the prefab that says what grows in it.

use super::{AssetPath, Deserialize, Serialize};

/// Metres along one side of a cell. A landscape has a whole, even number of them.
const CELL: f32 = 128.0;
/// Cells along one side, at least and at most.
const CELLS: [i32; 2] = [2, 4096];
const SQUARE_METRES_A_HECTARE: f64 = 10_000.0;

/// Hills, rivers, forest and meadows around the origin, made from a seed and loaded in cells around the camera. What grows
/// there is in the `biome`, a prefab with a [`TreeStand3D`] for each group of trees, a [`GroundCover3D`] for each plant or
/// stone on the ground, and one entity with a `Terrain3D` and its layers. The first one in a scene counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Landscape3D {
    /// The prefab of the plants and the ground, from the folder of the project.
    pub biome: AssetPath,
    /// Another number is another landscape. The same one is the same landscape on every computer.
    pub seed: u32,
    /// Metres along one side, rounded to pairs of cells of 128 m.
    pub size: f32,
    /// Trees per hectare on average, water and meadows included. Another density leaves the places of those that stay.
    pub tree_density: f32,
    /// Bushes per hectare on average, water and meadows included.
    pub bush_density: f32,
    /// Folder with what was changed by hand, such as `landscape/Valley`: painted ground, and plants that were removed or added.
    pub edits: AssetPath,
}

impl Default for Landscape3D {
    fn default() -> Self {
        Self { biome: AssetPath::default(), seed: 1, size: 4096.0, tree_density: 480.0, bush_density: 48.0, edits: AssetPath::default() }
    }
}

impl Landscape3D {
    /// Cells along one side.
    pub fn cells(&self) -> i32 {
        let pairs = (self.size / (2.0 * CELL)).round();
        // A number that isn't one becomes 0.
        (pairs as i32).saturating_mul(2).clamp(CELLS[0], CELLS[1])
    }

    /// Stands in the whole landscape, at least one, if each has `trees` on average.
    pub fn stands(&self, trees: f64) -> u64 {
        ((self.count(self.tree_density) as f64 / trees.max(1.0)) as u64).max(1)
    }

    pub fn bushes(&self) -> u64 {
        self.count(self.bush_density)
    }

    fn count(&self, a_hectare: f32) -> u64 {
        let side = f64::from(self.cells()) * f64::from(CELL);
        (f64::from(a_hectare.max(0.0)) * side * side / SQUARE_METRES_A_HECTARE).round() as u64
    }
}

/// Where a [`TreeStand3D`] grows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StandHabitat3D {
    /// In the forest. Every biome needs at least one of these.
    #[default]
    Mixed,
    /// On the banks of rivers and lakes.
    Bank,
    /// Where the forest meets a meadow.
    Edge,
    /// In the forest, now and then, for a stand with dead trees.
    Snag,
}

/// A group of trees that a [`Landscape3D`] repeats, turned and scaled. The trees are the entities with a `Mesh3D` below it.
/// They stand around its origin as they do in the landscape. From some distance on all of them are one mesh, which costs less to
/// draw. The engine makes it, as long as the trees differ in nothing but their model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreeStand3D {
    /// Where it grows. A biome needs a mixed one.
    pub habitat: StandHabitat3D,
}

/// What a [`GroundCover3D`] is. That decides where it lies, how dense, and how it is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CoverKind3D {
    /// Tufts on meadows and in clearings.
    #[default]
    Grass,
    Flower,
    Fern,
    SmallFern,
    /// Low woody growth between the trees.
    Scrub,
    /// A bush of its own, at the density of the landscape.
    Bush,
    Sapling,
    /// Roots around the foot of a large tree.
    Roots,
    /// Leaves, twigs and pebbles on the forest floor.
    Debris,
    /// Fallen branches.
    Branch,
    /// A fallen trunk.
    Deadwood,
    Rock,
    /// Stones along the water.
    Gravel,
    Reed,
    Cattail,
    Sedge,
}

impl CoverKind3D {
    /// Whether a biome can have several of the kind. Of the others there is one.
    pub fn can_be_several(self) -> bool {
        matches!(self, Self::Flower | Self::Bush | Self::Debris | Self::Rock)
    }
}

/// A plant or a stone on the ground of a [`Landscape3D`], with the `Mesh3D` beside it. The same model twice makes it twice
/// as frequent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroundCover3D {
    /// What it is, which decides where it lies and how dense.
    pub kind: CoverKind3D,
    /// How wet the ground is where a `bush` grows best, from 0 to 1. The other kinds have no use for it.
    pub moisture: f32,
}

impl Default for GroundCover3D {
    fn default() -> Self {
        Self { kind: CoverKind3D::Grass, moisture: 0.5 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_landscape_has_an_even_number_of_cells() {
        let cells = |size| Landscape3D { size, ..Default::default() }.cells();
        assert_eq!([256.0, 300.0, 400.0, 4096.0, 14_336.0].map(cells), [2, 2, 4, 32, 112]);
        assert_eq!([0.0, -5.0, f32::NAN, f32::INFINITY, 1e9].map(cells), [2, 2, 2, 4096, 4096]);
    }

    #[test]
    fn density_counts_trees_of_whole_stands_per_area() {
        let of = |size, tree_density| Landscape3D { size, tree_density, bush_density: 50.0, ..Default::default() };
        // 1,024 m are 104.86 hectares.
        assert_eq!(of(1024.0, 100.0).stands(10.0), 1048);
        assert_eq!(of(2048.0, 100.0).stands(10.0), 4194);
        assert_eq!(of(1024.0, 100.0).stands(7.5), 1398);
        assert_eq!(of(1024.0, 100.0).bushes(), 5243);
        assert_eq!(of(1024.0, 0.0).stands(10.0), 1);
        assert_eq!(of(1024.0, f32::NAN).stands(7.0), 1);
    }
}
