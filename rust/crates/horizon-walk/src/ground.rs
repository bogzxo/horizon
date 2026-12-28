//! The ground: a box of the world in tiles, each made of the triangles around it.
use std::sync::Arc;

use glam::{Vec2, Vec3};
use horizon_core::shelf;
use navmesh_rs::bake::{BakeConfig, BakeJob, GeometrySource, GridLayout, JobOptions, OffMeshSink, TileKey, TriangleSink, VolumeSink};
use navmesh_rs::detour::{NavMesh, NavMeshParams, RefLayout, SlotPolicy, prepare_tile_with_layout};
use navmesh_rs::{Budget, Error, Limits, Progress};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};

use crate::WalkError;

/// A ground has at most so many tiles, about 800 by 800 metres for a grown person.
pub(crate) const MOST_TILES: u32 = 4096;
/// Cells along the side of a tile. A tile is what is made at once, so a smaller one takes less time in one tick, and more of
/// them take longer together.
const CELLS: i32 = 48;
/// Metres of a cell, for the thinnest and the widest figure. Otherwise a figure is four of them wide.
const CELL: [f32; 2] = [0.1, 0.5];
/// Metres of a step in height, unless the box is so tall that there would be too many.
const RISE: f32 = 0.1;
const MOST_RISES: f32 = 8000.0;
/// So many units of work may go into one tile. A usual one takes some hundred thousand.
const MOST_WORK: u64 = 100_000_000;
/// Those whose ground is made over and over, as by a gate that never rests, would run out of names for their tiles with fewer.
const NAMES: RefLayout = RefLayout::WIDE_SALT;

/// Who walks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    /// Metres.
    pub radius: f32,
    pub height: f32,
    /// Metres of the highest step.
    pub step_height: f32,
    /// Degrees of the steepest ground.
    pub slope_limit: f32,
}

impl Default for Figure {
    fn default() -> Self {
        Self { radius: 0.4, height: 1.8, step_height: 0.35, slope_limit: 46.0 }
    }
}

/// A tile of a [`Ground`], counted from its lowest corner along x and z.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Tile {
    pub z: u32,
    pub x: u32,
}

/// Ground that nobody walks on although it isn't steep, such as that under deep water.
#[derive(Clone, Debug, PartialEq)]
pub struct Flood {
    /// The corners of a shape without dents, along x and z.
    pub corners: Vec<Vec2>,
    /// Ground between these heights is meant.
    pub low: f32,
    pub high: f32,
}

/// What came of [`Ground::make`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// Whether the tile is another one now.
    pub changed: bool,
    /// How much there was to do, the same in each run.
    pub work: u64,
    /// The ground had to begin anew, and each of its tiles has to be made again. That happens after millions of changes.
    pub begins_anew: bool,
}

/// What clones of a ground and snapshots share.
#[derive(Clone)]
struct Mesh {
    nav: NavMesh,
    /// The lowest and the highest place of what isn't too steep, for each tile that was made.
    heights: Vec<Option<[f32; 2]>>,
}

/// Where somebody of one size can walk in a box of the world. The box lies along the axes of the world.
#[derive(Clone)]
pub struct Ground {
    low: Vec3,
    high: Vec3,
    figure: Figure,
    config: BakeConfig,
    grid: GridLayout,
    mesh: Arc<Mesh>,
}

impl std::fmt::Debug for Ground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ground from {} to {} for {:?}", self.low, self.high, self.figure)
    }
}

/// Bounds for one tile.
fn limits() -> Limits {
    Limits { max_bytes: 64 << 20, max_work: MOST_WORK, max_tile_bytes: 16 << 20, ..Limits::default() }
}

fn config(low: Vec3, high: Vec3, figure: &Figure) -> BakeConfig {
    let cell = (figure.radius * 0.5).clamp(CELL[0], CELL[1]);
    let rise = RISE.max((high.y - low.y) / MOST_RISES);
    let cells = |metres: f32, size: f32| (metres / size).min(8000.0);
    let mut config = BakeConfig::default();
    let recast = &mut config.recast;
    (recast.cs, recast.ch, recast.tile_size) = (cell, rise, CELLS);
    recast.walkable_slope_angle = figure.slope_limit.clamp(0.0, 89.0);
    // A little less than a whole cell too much must not count as one more, or a radius of 0.4 has three cells of 0.2.
    recast.walkable_height = (cells(figure.height, rise) - 0.01).ceil().max(1.0) as i32;
    recast.walkable_radius = (cells(figure.radius, cell) - 0.01).ceil().max(1.0) as i32;
    recast.walkable_climb = (cells(figure.step_height, rise) + 0.01).floor().max(0.0) as i32;
    recast.max_edge_len = (12.0 / cell) as i32;
    (recast.detail_sample_dist, recast.detail_sample_max_error) = (cell * 6.0, rise);
    (config.walkable_height, config.walkable_radius, config.walkable_climb) = (figure.height, figure.radius, figure.step_height);
    // This filter takes a cell away that has a step up on one side and a step down on the other, if both together are more than one
    // step, and so every flight of stairs whose steps are not much deeper than a cell. The radius keeps everybody away from edges.
    config.filter_ledge = false;
    config.tile_limits = limits();
    config
}

impl Mesh {
    fn new(grid: &GridLayout) -> Result<Self, WalkError> {
        let count = grid.tiles_x * grid.tiles_z;
        let place = SlotPolicy::Keyed { origin: [0, 0], width: grid.tiles_x as u32, height: grid.tiles_z as u32, max_layers: 1 };
        let nav = NavMesh::with_layout(&params(grid), limits(), place, NAMES)?;
        Ok(Self { nav, heights: vec![None; count as usize] })
    }
}

fn params(grid: &GridLayout) -> NavMeshParams {
    grid.nav_mesh_params(grid.tiles_x * grid.tiles_z, 1 << NAMES.poly_bits)
}

impl Ground {
    /// A ground without any tile between two corners of the world.
    pub fn new(low: Vec3, high: Vec3, figure: Figure) -> Result<Self, WalkError> {
        let sizes = [figure.radius, figure.height, figure.step_height, figure.slope_limit];
        if !(sizes.iter().all(|size| size.is_finite()) && figure.radius > 0.0 && figure.height > 0.0 && figure.step_height >= 0.0) {
            return Err(WalkError::Figure);
        }
        let size = high - low;
        if !(low.is_finite() && high.is_finite() && size.is_finite() && size.min_element() > 0.0) {
            return Err(WalkError::Size);
        }
        let config = config(low, high, &figure);
        let across = config.recast.cs * CELLS as f32;
        let [x, z] = [size.x, size.z].map(|metres| (metres / across - 0.001).ceil().max(1.0));
        if x * z > MOST_TILES as f32 {
            return Err(WalkError::Size);
        }
        let grid = GridLayout::new(low.to_array(), high.y, x as i32, z as i32, &config)?;
        let mesh = Arc::new(Mesh::new(&grid)?);
        Ok(Self { low, high, figure, config, grid, mesh })
    }

    pub fn figure(&self) -> &Figure {
        &self.figure
    }

    /// Its two corners, as they were given.
    pub fn corners(&self) -> (Vec3, Vec3) {
        (self.low, self.high)
    }

    pub fn holds(&self, place: Vec3) -> bool {
        place.cmpge(self.low).all() && place.cmple(self.high).all()
    }

    /// Whether both share all their tiles in memory.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.mesh, &other.mesh)
    }

    /// All tiles, whether they were made or not, in their order.
    pub fn tiles(&self) -> impl Iterator<Item = Tile> + use<> {
        let [x, z] = [self.grid.tiles_x as u32, self.grid.tiles_z as u32];
        (0..z).flat_map(move |z| (0..x).map(move |x| Tile { z, x }))
    }

    /// The tiles for which it matters what happens between two corners, in their order.
    pub fn touched(&self, low: Vec3, high: Vec3) -> impl Iterator<Item = Tile> + use<> {
        let (across, halo, from) = (self.grid.tile_extent, self.grid.halo, self.low);
        let there = high.y >= self.low.y && low.y <= self.high.y;
        // What isn't a number becomes 0, and what is too far away the end of the box.
        let first = |at: f32, from: f32, count: i32| ((at - halo - from) / across).floor().clamp(0.0, count as f32) as u32;
        let last = |at: f32, from: f32, count: i32| ((at + halo - from) / across).floor().clamp(-1.0, count as f32 - 1.0) as i32;
        let x = (first(low.x, from.x, self.grid.tiles_x), last(high.x, from.x, self.grid.tiles_x));
        let z = (first(low.z, from.z, self.grid.tiles_z), last(high.z, from.z, self.grid.tiles_z));
        let range = move |(first, last): (u32, i32)| first..if there { (last + 1).max(0) as u32 } else { first };
        range(z).flat_map(move |z| range(x).map(move |x| Tile { z, x }))
    }

    /// The box whose triangles [`make`](Self::make) needs for a tile. It is wider than the tile, because a wall beside it is in
    /// the way in it too.
    pub fn around(&self, tile: Tile) -> (Vec3, Vec3) {
        let (low, high) = self.grid.tile_bounds(key(tile));
        (Vec3::from_array(low), Vec3::from_array(high))
    }

    /// The lowest and the highest place that isn't too steep in what a tile was made of. `None` when there was none, or when
    /// it was never made.
    pub fn heights(&self, tile: Tile) -> Option<[f32; 2]> {
        *self.mesh.heights.get(self.number(tile)?)?
    }

    fn number(&self, tile: Tile) -> Option<usize> {
        let is_there = tile.x < self.grid.tiles_x as u32 && tile.z < self.grid.tiles_z as u32;
        is_there.then(|| tile.z as usize * self.grid.tiles_x as usize + tile.x as usize)
    }

    /// Makes a tile of the triangles in the box that [`around`](Self::around) gives. Their corners go around counter-clockwise
    /// as seen from outside. After an error the tile is as it was.
    pub fn make(&mut self, tile: Tile, triangles: &[[Vec3; 3]], floods: &[Flood]) -> Result<Made, WalkError> {
        let Some(number) = self.number(tile) else { return Ok(Made::default()) };
        let source = Source { triangles, floods };
        let job = BakeJob::new(&source, &self.config, &self.grid, vec![key(tile)], JobOptions::default());
        let mut job = job.map_err(|error| WalkError::from(error.error))?;
        let mut budget = Budget::new(MOST_WORK);
        if job.step(&mut budget).map_err(|error| WalkError::from(error.error))? != Progress::Done {
            return Err(WalkError::TooMuch);
        }
        let work = budget.used();
        let data = job.next_ready().and_then(|tile| tile.data);
        let steepest = self.config.recast.walkable_slope_angle.to_radians();
        let heights = heights(triangles, steepest);
        let mut changed = heights != self.mesh.heights[number];
        if changed {
            Arc::make_mut(&mut self.mesh).heights[number] = heights;
        }
        let known = self.mesh.nav.tile_index_at(tile.x as i32, tile.z as i32, 0);
        let result = match (data, known) {
            (None, None) => Ok(()),
            (None, Some(known)) => {
                changed = true;
                let nav = &mut Arc::make_mut(&mut self.mesh).nav;
                let known = nav.tile_ref(known);
                nav.remove_tile(known).map(drop)
            }
            (Some(data), _) => {
                let tile = prepare_tile_with_layout(&params(&self.grid), limits(), NAMES, data)?;
                // One unit is the price of a tile with the same content. The others share theirs with it still.
                if known.is_some() && self.mesh.nav.replace_cost(&tile) == 1 {
                    return Ok(Made { changed: false, work, begins_anew: false });
                }
                changed = true;
                Arc::make_mut(&mut self.mesh).nav.replace_tile(tile).map(drop)
            }
        };
        match result {
            Err(Error::SaltExhausted) => {
                self.mesh = Arc::new(Mesh::new(&self.grid)?);
                Ok(Made { changed: true, work, begins_anew: true })
            }
            result => {
                result?;
                Ok(Made { changed, work, begins_anew: false })
            }
        }
    }

    /// The surface on which somebody can stand, for an editor to draw: triangles for each tile that was made.
    pub fn surface(&self, mut each: impl FnMut(Tile, [Vec3; 3])) {
        for tile in self.tiles() {
            let Some(made) = self.nav().tile_index_at(tile.x as i32, tile.z as i32, 0).and_then(|at| self.nav().tile(at)) else { continue };
            let corner = |number: usize| made.verts.get(number * 3..number * 3 + 3).map_or(Vec3::ZERO, Vec3::from_slice);
            for poly in &made.polys {
                let count = usize::from(poly.vert_count);
                for at in 2..count {
                    each(tile, [0, at - 1, at].map(|at| corner(usize::from(poly.verts[at]))));
                }
            }
        }
    }

    pub(crate) fn nav(&self) -> &NavMesh {
        &self.mesh.nav
    }
}

fn key(tile: Tile) -> TileKey {
    TileKey { x: tile.x as i32, z: tile.z as i32 }
}

fn heights(triangles: &[[Vec3; 3]], steepest: f32) -> Option<[f32; 2]> {
    // Only to know which water matters, so the last bit of the cosine doesn't.
    let least = steepest.cos() - 0.01;
    let flat = triangles.iter().filter(|[a, b, c]| (*b - *a).cross(*c - *a).try_normalize().is_some_and(|normal| normal.y >= least));
    flat.flatten().map(|corner| corner.y).fold(None, |range, y| {
        let [low, high] = range.unwrap_or([y, y]);
        Some([y.min(low), y.max(high)])
    })
}

struct Source<'a> {
    triangles: &'a [[Vec3; 3]],
    floods: &'a [Flood],
}

impl GeometrySource for Source<'_> {
    fn triangles(&self, _: [f32; 3], _: [f32; 3], out: &mut TriangleSink) -> Result<(), Error> {
        // What isn't a number is no ground, instead of an end of the whole tile.
        let mut real = self.triangles.iter().enumerate().filter(|(_, corners)| corners.iter().all(|corner| corner.is_finite()));
        real.try_for_each(|(number, corners)| out.push(number as u64, corners.map(|corner| corner.to_array()), None))
    }

    fn volumes(&self, _: [f32; 3], _: [f32; 3], out: &mut VolumeSink) -> Result<(), Error> {
        for (number, flood) in self.floods.iter().enumerate() {
            let corners: Vec<f32> = flood.corners.iter().flat_map(|corner| [corner.x, flood.low, corner.y]).collect();
            let is_real = corners.iter().chain([&flood.low, &flood.high]).all(|value| value.is_finite());
            if is_real && flood.corners.len() >= 3 && flood.low <= flood.high {
                // Area 0 is that of ground nobody can walk on.
                out.push(number as u64, &corners, flood.low, flood.high, 0)?;
            }
        }
        Ok(())
    }

    fn off_mesh(&self, _: [f32; 3], _: [f32; 3], _: &mut OffMeshSink) -> Result<(), Error> {
        Ok(())
    }
}

/// A ground that stands on its own, without a shelf.
#[derive(Serialize, Deserialize)]
struct Full {
    /// Each tile with its name, so that whoever is on a way over it goes on.
    tiles: Vec<(u64, Vec<u8>)>,
    heights: Vec<Option<[f32; 2]>>,
}

impl Full {
    fn of(mesh: &Mesh) -> Result<Self, Error> {
        let mut nav = mesh.nav.clone();
        let mut tiles = Vec::new();
        for at in 0..nav.max_tiles() as usize {
            let name = nav.tile_ref(at);
            if name != 0 {
                tiles.push((name, nav.remove_tile(name)?));
            }
        }
        Ok(Self { tiles, heights: mesh.heights.clone() })
    }

    fn mesh(self, grid: &GridLayout) -> Result<Mesh, WalkError> {
        let mut mesh = Mesh::new(grid)?;
        if self.heights.len() != mesh.heights.len() {
            return Err(WalkError::Size);
        }
        mesh.heights = self.heights;
        for (name, data) in self.tiles {
            mesh.nav.restore_tile(data, name)?;
        }
        Ok(mesh)
    }
}

type Box3 = (Vec3, Vec3, Figure);

impl Serialize for Ground {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let place: Box3 = (self.low, self.high, self.figure);
        // The mesh lives as long as the shelf does, so nothing else can come to be where it is.
        match shelf::put(Arc::as_ptr(&self.mesh).addr(), || self.mesh.clone()) {
            Some(number) => (place, number).serialize(to),
            None => (place, Full::of(&self.mesh).map_err(S::Error::custom)?).serialize(to),
        }
    }
}

impl<'de> Deserialize<'de> for Ground {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        if shelf::is_read() {
            let ((low, high, figure), number) = <(Box3, u32)>::deserialize(from)?;
            let mut ground = Self::new(low, high, figure).map_err(D::Error::custom)?;
            ground.mesh = shelf::get(number).ok_or_else(|| D::Error::custom("the tiles of the navigation mesh are missing"))?;
            return Ok(ground);
        }
        let ((low, high, figure), full) = <(Box3, Full)>::deserialize(from)?;
        let mut ground = Self::new(low, high, figure).map_err(D::Error::custom)?;
        ground.mesh = Arc::new(full.mesh(&ground.grid).map_err(D::Error::custom)?);
        Ok(ground)
    }
}
