//! Far plants from bricks: the coarse levels of a cooked mesh made of small cubes in place of triangles.
//!
//! Leaves don't simplify. At 80 metres a bush that is 36 pixels tall still has tens of thousands of triangles, so
//! beyond the distance where a cube as large as the allowed error costs less, the cubes take over. A brick is 4 x 4 x 4
//! cells, each full or empty. 16 bricks make a cluster like any other: it lies in a page, has bounds and errors, and
//! the same test picks it. Whole levels change at once, because the bricks don't follow the groups of the triangles.
//!
//! Every brick also has six triangles, two for each axis, one facing each way. The compute rasteriser fills the pixels
//! of the full cells and names the triangle that faces the camera most. So everything that reads the visibility buffer
//! finds a plane and a material, and doesn't need to know about bricks. Where nothing can draw the cells, the triangles
//! are drawn themselves, as three crossed cards as large as the cells they stand for.
//!
//! The corners of the cards don't have a normal, a UV and a colour of the card. They have those of four pieces of the
//! surface in the brick, each standing for a quarter of its area, and shading takes one of the four for each cell. A mean
//! would not do: leaves that face every way reflect about as much from all sides, while their mean normal makes one
//! side of a crown bright and the other dark.
//!
//! Each of the four can also have a material of its own. With one material for a brick, bark and needles lie in spots of
//! four cells beside each other, and a crown looks browner than its source.
//!
//! A full cell isn't always drawn in its whole size. A twig thinner than a voxel covers only a part of each voxel it goes
//! through. If as many of them were full as cover what it does, it would be a dashed line, and needles would be single squares,
//! which no antialiasing takes away, as they stand still on the tree. So all of them are full and drawn smaller, and the
//! antialiasing makes the same faint line of them as of the twig itself.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{DVec3, IVec2, IVec3, Quat, Vec2, Vec3};
use horizon_mesh3d::TriMesh;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::bvh::{self, Item, enclose_boxes};
use crate::cluster::morton;
use crate::dag::{collect, enclose};
use crate::format::parents_of;
use crate::gpu::{
    CLUSTER_BRICKS, CLUSTER_FADES, CLUSTER_NEAR_FADES, CLUSTER_SWAYS, GpuBvhChild, GpuClusterHeader, HMeshPage, NONE, PAGE_WORDS,
    ROOM_SHIFT, SWAY_SHIFT, bvh_leaf,
};
pub use crate::payload::BRICK_TRIANGLES;
use crate::payload::{
    ClusterReader, GRID_MAX, PayloadTriangle, PayloadVertex, SwayWord, brick_cluster_words, read_sway_word, sway_word, vertex_layout,
    write_cluster,
};
use crate::{CookError, CookOptions, Jobs, NaniteMesh, ROOT_ERROR};

mod refine;

/// Bricks of a cluster. Each takes 4 of its 64 vertices.
pub const BRICKS: usize = 16;
/// Clusters that share a leaf of the hierarchy.
const SET: usize = 8;
/// A level of bricks has to take fewer clusters than this share of those of the triangles it replaces.
const WORTH: f32 = 0.5;
/// The longest side of a mesh in cells of its finest level. A brick's place has 10 bits an axis.
const FINEST: f32 = 4_000.0;

/// A mesh with fewer triangles is done before others would have begun to help.
const ALONE: usize = 4_096;
/// Triangles whose holes one job looks at.
const HOLES_TOGETHER: usize = 4_096;
/// So many of the coarsest levels are made side by side. Each takes one look at nearly every triangle, whatever its cells are,
/// and has too few bricks to be shared out.
const COARSE: usize = 4;
/// Parts of a finer level that are made side by side. More than there are workers, as some take longer than others.
const SLABS: usize = 32;
/// Bricks that one job looks at for walls.
const WALLS_TOGETHER: usize = 1_024;

/// Who helps, `None` if it isn't worth it.
type Workers<'a> = Option<&'a dyn Jobs>;

/// What `job` returns for each number below `count`, in their order.
fn spread<T: Send + 'static>(
    workers: Workers,
    count: usize,
    job: impl Fn(usize) -> T + Send + Sync + 'static,
) -> Result<Vec<T>, CookError> {
    match workers {
        Some(jobs) => collect(jobs, count, job),
        None => Ok((0..count).map(job).collect()),
    }
}

/// What the surface inside a brick adds up to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sum {
    area: f32,
    normal: Vec3,
    place: Vec3,
}

impl Sum {
    fn add(&mut self, area: f32, normal: Vec3, place: Vec3) {
        self.area += area;
        self.normal += normal * area;
        self.place += place * area;
    }
}

/// The part of a triangle that lies in a brick.
#[derive(Clone, Copy)]
struct Piece {
    face: u32,
    slot: u8,
    area: f32,
    /// At one place in it, which is not in a hole.
    look: Look,
    /// UV a metre.
    density: f32,
    /// Of a branch only the half that faces the eye is seen, of a leaf all.
    has_inside: bool,
}

/// What shading takes from a place on the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    normal: Vec3,
    uv: Vec2,
    color: [u8; 4],
}

impl Look {
    const NONE: Self = Self { normal: Vec3::Y, uv: Vec2::ZERO, color: [255; 4] };
}

#[derive(Default)]
struct Building {
    sum: Sum,
    /// The part of `sum` that is not of a trunk.
    loose: Sum,
    /// Of what is loose, by cell.
    areas: Areas,
    /// The holes in what is loose, by cell. `None` without any.
    holes: Option<Box<[f32; 64]>>,
    /// Cells inside a trunk.
    filled: u64,
    /// How much of a cell a branch hides that is too thin to have a cell inside it.
    thin: Option<Box<[f32; 64]>>,
    pieces: Vec<Piece>,
}

/// By cell of a brick.
struct Areas([f32; 64]);

impl Default for Areas {
    fn default() -> Self {
        Self([0.0; 64])
    }
}

/// Pieces of its surface that a brick shows, one for each vertex it has.
const LOOKS: usize = 4;

#[derive(Debug, PartialEq)]
struct Brick {
    at: IVec3,
    full: Full,
    sum: Sum,
    /// Most of `look_slots`.
    slot: u8,
    looks: [Look; LOOKS],
    look_slots: [u8; LOOKS],
    /// UV a metre.
    density: f32,
}

/// The full cells of a brick and how large they are drawn. Those of each 2 x 2 x 2 cells have the same size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Full {
    cells: u64,
    /// For each octant 4 bits, one less than the side of its cells in [`STEPS`] parts of a cell. X goes first and then Y.
    sides: u32,
}

/// Steps of the side of a full cell.
const STEPS: f32 = 16.0;

/// The octant of a brick that a cell lies in.
const fn octant(index: u32) -> u32 {
    index >> 1 & 1 | (index >> 3 & 1) << 1 | (index >> 5 & 1) << 2
}

impl Full {
    /// The numbers of its cells and how large their sides are, 1 for a whole cell.
    fn each(self) -> impl Iterator<Item = (u32, f32)> {
        let full = (0..64).filter(move |index| self.cells >> index & 1 != 0);
        full.map(move |index| (index, ((self.sides >> (octant(index) * 4) & 15) + 1) as f32 / STEPS))
    }

    /// What they cover together, in faces of a cell.
    fn area(self) -> f32 {
        self.each().map(|(_, side)| side * side).sum()
    }
}

struct Level {
    cell: f32,
    origin: Vec3,
    bricks: Vec<Brick>,
}

/// Raise both when other bricks are made of the same mesh, so that caches make theirs anew, or only that of plants when nothing else
/// changes. A plant is what is cooked with a [`crate::PlantSway`].
const BRICK_VERSION: u32 = 12;
const PLANT_BRICK_VERSION: u32 = 13;
/// What caches put into the names of meshes that are cooked with these options.
pub fn brick_version(options: &CookOptions) -> u32 {
    if options.plant.is_some() { PLANT_BRICK_VERSION } else { BRICK_VERSION }
}
/// Slots from this one on don't fit beside others in a brick, so it has a single one then.
const MIXED_SLOTS: u8 = 16;

/// Says whether a material slot covers a place of its UV, or has a hole there.
pub type Covers = Arc<dyn Fn(u8, Vec2) -> bool + Send + Sync>;

/// Where the textures of a mesh have holes, one bit a texel, so that the pictures themselves can go before the cook.
#[derive(Default)]
pub struct Holes {
    /// By material slot. `None` for one without holes.
    slots: Vec<Option<Mask>>,
}

struct Mask {
    size: [u32; 2],
    /// Set where there is no hole.
    bits: Vec<u64>,
    uv_scale: Vec2,
}

impl Holes {
    /// Gives a slot the holes of an RGBA picture with 8 bits a channel, which are where its alpha is below `cutout`.
    /// A picture that is smaller than its size says leaves the slot without holes.
    pub fn cut(&mut self, slot: u8, rgba: &[u8], size: [u32; 2], cutout: f32, uv_scale: Vec2) {
        let texels = size[0] as usize * size[1] as usize;
        if texels == 0 || rgba.len() < texels * 4 {
            return;
        }
        let mut bits = vec![0u64; texels.div_ceil(64)];
        for (at, texel) in rgba.as_chunks::<4>().0[..texels].iter().enumerate() {
            bits[at / 64] |= u64::from(f32::from(texel[3]) >= cutout * 255.0) << (at % 64);
        }
        let slot = usize::from(slot);
        if self.slots.len() <= slot {
            self.slots.resize_with(slot + 1, || None);
        }
        self.slots[slot] = Some(Mask { size, bits, uv_scale });
    }

    /// Whether a slot covers a place of its UV, for [`far`]. Textures repeat.
    pub fn covers(&self, slot: u8, uv: Vec2) -> bool {
        let Some(Some(mask)) = self.slots.get(usize::from(slot)) else { return true };
        let at = |uv: f32, size: u32| ((uv.rem_euclid(1.0) * size as f32) as usize).min(size as usize - 1);
        let uv = uv * mask.uv_scale;
        let texel = at(uv.y, mask.size[1]) * mask.size[0] as usize + at(uv.x, mask.size[0]);
        mask.bits[texel / 64] >> (texel % 64) & 1 != 0
    }
}

/// Samples along a side of a triangle that show the pattern of its holes.
const PATTERN: u32 = 12;

/// The middles of the `steps`² equal triangles a triangle can be cut into, as weights of its corners.
fn middles(steps: u32) -> impl Iterator<Item = [f32; 3]> {
    // In each row those that point up, and between them those that point down.
    (0..steps).flat_map(move |row| {
        (0..(steps - row) * 2 - 1).map(move |column| {
            let third = if column % 2 == 0 { 1.0 / 3.0 } else { 2.0 / 3.0 };
            let v = (row as f32 + third) / steps as f32;
            let w = ((column / 2) as f32 + third) / steps as f32;
            [1.0 - v - w, v, w]
        })
    })
}

/// Places spread evenly over a triangle, at most half a cell apart both ways. Only the very tips of a triangle can be farther
/// than that from the nearest one. A sliver gets one row of them, so it costs as little as its area does.
struct Samples {
    /// The corner across from the longest side.
    tip: usize,
    /// Where the tip stands above the longest side, from 0 to 1.
    foot: f32,
    /// Strips across the longest side.
    columns: u32,
    /// Samples in a strip as high as the triangle.
    rows: u32,
}

impl Samples {
    fn of(corners: [Vec3; 3], cell: f32) -> Self {
        let side = |tip: usize| corners[(tip + 2) % 3] - corners[(tip + 1) % 3];
        let mut tip = 0;
        for other in 1..3 {
            if side(other).length_squared() > side(tip).length_squared() {
                tip = other;
            }
        }
        let (side, up) = (side(tip), corners[tip] - corners[(tip + 1) % 3]);
        let long = side.length();
        let count = |length: f32| ((length / cell * 2.0).ceil() as u32).clamp(1, 8_192);
        Self {
            tip,
            foot: (up.dot(side) / (long * long)).clamp(0.0, 1.0),
            columns: count(long),
            rows: count(side.cross(up).length() / long),
        }
    }

    /// About twice as many as there are.
    fn count(&self) -> u32 {
        self.columns * self.rows
    }

    /// Weights of the corners, and the share of the area that a sample stands for.
    fn each(&self) -> impl Iterator<Item = ([f32; 3], f32)> {
        let Self { tip, foot, columns, rows } = *self;
        // How high the triangle is above a place of its longest side, and its area up to there.
        let height = move |at: f32| if at < foot { at / foot } else { (1.0 - at) / (1.0 - foot).max(f32::MIN_POSITIVE) };
        let area = move |at: f32| if at < foot { at * height(at) } else { 1.0 - (1.0 - at) * height(at) };
        (0..columns).flat_map(move |column| {
            let [from, middle, to] = [0.0, 0.5, 1.0].map(|part| (column as f32 + part) / columns as f32);
            let high = height(middle);
            let count = ((high * rows as f32).ceil() as u32).max(1);
            let share = (area(to) - area(from)) / count as f32;
            (0..count).map(move |row| {
                let mut weights = [1.0 / 3.0; 3];
                if columns > 1 {
                    let up = (row as f32 + 0.5) / count as f32 * high;
                    let along = middle - up * foot;
                    weights[tip] = up;
                    weights[(tip + 1) % 3] = 1.0 - up - along;
                    weights[(tip + 2) % 3] = along;
                }
                (weights, share)
            })
        })
    }
}

fn uv_at(uv: [Vec2; 3], weights: [f32; 3]) -> Vec2 {
    uv[0] * weights[0] + uv[1] * weights[1] + uv[2] * weights[2]
}

/// How much of each triangle has no holes.
fn solid(mesh: &Arc<TriMesh>, covers: &Covers, workers: Workers) -> Result<Vec<f32>, CookError> {
    let count = mesh.indices.len();
    let (mesh, covers) = (mesh.clone(), covers.clone());
    let parts = spread(workers, count.div_ceil(HOLES_TOGETHER), move |part| {
        let own = part * HOLES_TOGETHER..((part + 1) * HOLES_TOGETHER).min(count);
        let faces = mesh.indices[own.clone()].iter().zip(&mesh.triangle_slots[own]);
        let shares = faces.map(|(face, slot)| {
            let uv = face.map(|v| mesh.uvs[v as usize]);
            let full = middles(PATTERN).filter(|weights| covers(*slot, uv_at(uv, *weights))).count();
            full as f32 / (PATTERN * PATTERN) as f32
        });
        shares.collect::<Vec<f32>>()
    })?;
    Ok(parts.concat())
}

/// Which triangles belong to a trunk, a branch or anything else with an inside, and not to leaves.
///
/// What has an inside is closed but for a few ends, while a leaf is open all around. So the open edges of each connected
/// part are held against its area: their length squared is 16 times the area for a square and more for longer leaves, and
/// for a tube that is open at both ends 25 times its radius over its length. In the fir of Poly Haven trunks and branches
/// have 0.1 to 2.3 and nearly all twigs 58 and more.
struct Parts {
    /// By triangle, and by nothing else: vertices at the same place count as one.
    part: Vec<u32>,
    /// By triangle.
    has_inside: Vec<bool>,
    /// All triangles, those of a part one after the other.
    order: Vec<u32>,
}

/// Open edges squared over the area, up to which a part has an inside.
const OPEN: f32 = 8.0;

impl Parts {
    fn of(mesh: &TriMesh, solid: &[f32]) -> Self {
        fn top(above: &mut [u32], mut at: u32) -> u32 {
            while above[at as usize] != at {
                above[at as usize] = above[above[at as usize] as usize];
                at = above[at as usize];
            }
            at
        }
        let mut first = FxHashMap::default();
        let same: Vec<u32> = (0..)
            .zip(&mesh.positions)
            .map(|(vertex, at)| *first.entry((*at + 0.0).to_array().map(f32::to_bits)).or_insert(vertex))
            .collect();
        let mut above: Vec<u32> = (0..mesh.positions.len() as u32).collect();
        // How many triangles have an edge.
        let mut edges: FxHashMap<[u32; 2], u32> = FxHashMap::default();
        for face in &mesh.indices {
            let [a, b, c] = face.map(|v| same[v as usize]);
            for [from, to] in [[a, b], [b, c], [c, a]] {
                *edges.entry([from.min(to), from.max(to)]).or_default() += 1;
                let (from, to) = (top(&mut above, from), top(&mut above, to));
                above[from as usize] = to;
            }
        }
        let part: Vec<u32> = mesh.indices.iter().map(|face| top(&mut above, same[face[0] as usize])).collect();
        let place = |vertex: u32| mesh.positions[vertex as usize];
        // The length of the open edges, the area, and whether there are holes.
        let mut sums: FxHashMap<u32, (f32, f32, bool)> = FxHashMap::default();
        for ((face, part), solid) in mesh.indices.iter().zip(&part).zip(solid) {
            let [a, b, c] = face.map(|v| same[v as usize]);
            let sum = sums.entry(*part).or_default();
            sum.1 += (place(b) - place(a)).cross(place(c) - place(a)).length() * 0.5;
            sum.2 |= *solid < 1.0;
            for [from, to] in [[a, b], [b, c], [c, a]] {
                if from != to && edges[&[from.min(to), from.max(to)]] == 1 {
                    sum.0 += place(from).distance(place(to));
                }
            }
        }
        let has_inside = part.iter().map(|part| sums[part]);
        let has_inside = has_inside.map(|(open, area, holes)| !holes && open * open <= OPEN * area).collect();
        let mut order: Vec<u32> = (0..part.len() as u32).collect();
        order.sort_by_key(|triangle| part[*triangle as usize]);
        Self { part, has_inside, order }
    }
}

/// The cells around the surface of one part that has an inside.
#[derive(Default)]
struct Trunk {
    /// By cell, what the surface is like where it is nearest to the middle of the cell.
    near: FxHashMap<IVec3, Nearest>,
    /// The area in each cell.
    areas: FxHashMap<IVec3, f32>,
}

struct Nearest {
    /// Squared, in cells.
    distance: f32,
    /// How far the middle is behind the surface, in cells, and not above 0 in front of it or past an open end.
    depth: f32,
    /// The way to the next cell further in.
    inwards: IVec3,
    place: Vec3,
    piece: Piece,
}

impl Trunk {
    /// A full cell is drawn as a square, so a trunk would come out thicker than it is if all cells inside were full.
    /// Those less deep than this are left out where the next one further in is deeper.
    const SHALLOW: f32 = 0.2;
    /// But only where that one is at least so deep. A branch about as thin as a cell needs all of its cells.
    const DEEP: f32 = 0.5;
    /// Of a branch about as thin as a cell only some cells have their middle inside. Those that have it are full only beside one
    /// that is so deep, and everywhere else the branch counts as thin.
    const CORE: f32 = 0.3;
    /// With so many full cells around it a surface is that of something thick, and nothing of it is left for thin cells.
    const THICK: usize = 9;

    /// The cell itself first, and then the 26 around it.
    fn beside(at: IVec3) -> impl Iterator<Item = IVec3> {
        (0..27).map(move |i| at + IVec3::new((i + 1) % 3, (i / 3 + 1) % 3, (i / 9 + 1) % 3) - 1)
    }

    fn is_core(&self, at: IVec3) -> bool {
        self.near.get(&at).is_some_and(|near| near.depth >= Self::CORE) && self.is_inside(at)
    }

    fn is_inside(&self, at: IVec3) -> bool {
        let Some(near) = self.near.get(&at).filter(|near| near.depth > 0.0) else { return false };
        // Cells further in than any that are known are deeper.
        let next = self.near.get(&(at + near.inwards));
        at.cmpge(IVec3::ZERO).all()
            && (near.depth >= Self::SHALLOW || next.is_some_and(|next| next.depth <= near.depth.max(Self::DEEP)))
    }

    /// Fills the cells whose middle is behind the surface. Each of them is at most a cell away from it, and those further
    /// in nobody sees. Only bricks of the slab get any. Leaves nothing for the next part.
    fn fill(&mut self, found: &mut FxHashMap<IVec3, Building>, slab: &Slab, full: f32) {
        let index = |at: IVec3| ((at.x & 3) + (at.y & 3) * 4 + (at.z & 3) * 16) as usize;
        let is_full = |at: &IVec3| self.is_inside(*at) && Self::beside(*at).any(|at| self.is_core(at));
        // Those beside the slab too, as they hide a part of a branch that goes on in it.
        let full_cells: FxHashSet<IVec3> = self.near.keys().copied().filter(is_full).collect();
        // Always in the same order, so that a mesh always gives the same bricks.
        let mut inside: Vec<IVec3> = full_cells.iter().copied().filter(|at| slab.has(*at >> 2)).collect();
        inside.sort_by_key(|at| at.to_array());
        for at in &inside {
            let near = &self.near[at];
            let brick = found.entry(*at >> 2).or_default();
            brick.filled |= 1 << index(*at);
            // The surface may lie in the next brick, and this one needs a look too.
            brick.add(Piece { area: 0.05 * full, ..near.piece }, near.place);
        }
        for (at, area) in self.areas.iter().filter(|(at, _)| slab.has(**at >> 2)) {
            // Seen from the side, a round branch hides its area over pi.
            let hides = |area: f32| area / (full * std::f32::consts::PI);
            let count = Self::beside(*at).filter(|at| full_cells.contains(at)).take(Self::THICK).count();
            let left = match count {
                0 => 1.0,
                Self::THICK => 0.0,
                // What the full cells around don't hide of the branch.
                _ => {
                    let around: f32 = Self::beside(*at).filter_map(|at| self.areas.get(&at)).sum();
                    1.0 - count as f32 / hides(around)
                }
            };
            if left > 0.0 {
                let thin = found.entry(*at >> 2).or_default().thin.get_or_insert_with(|| Box::new([0.0; 64]));
                thin[index(*at)] += hides(*area) * left;
            }
        }
        if self.near.capacity() > self.near.len() * 8 {
            // To go through a map takes as long as the largest part made it, and many parts are small.
            *self = Self::default();
        }
        self.near.clear();
        self.areas.clear();
    }
}

impl Building {
    /// The rest of the same triangle only adds its area.
    fn add(&mut self, piece: Piece, place: Vec3) {
        self.sum.add(piece.area, piece.look.normal, place);
        match self.pieces.last_mut().filter(|last| last.face == piece.face) {
            Some(last) => last.area += piece.area,
            None => self.pieces.push(piece),
        }
    }
}

/// A mesh, and what all of its levels need to know of it.
struct Source {
    mesh: Arc<TriMesh>,
    covers: Covers,
    /// How much of each triangle has no holes.
    solid: Vec<f32>,
    parts: Arc<Parts>,
    /// The one along which the mesh is longest.
    axis: usize,
    /// `None` without leaves.
    outline: Option<Outline>,
    /// A brick can have more than one material.
    mixed: bool,
}

impl Source {
    fn of(
        mesh: Arc<TriMesh>,
        covers: Covers,
        solid: Vec<f32>,
        mixed: bool,
        workers: Workers,
    ) -> Result<Self, CookError> {
        let parts = Arc::new(Parts::of(&mesh, &solid));
        let outline = Outline::of(&mesh, &parts, &covers, workers)?;
        let ends = mesh.positions.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), at| (lo.min(*at), hi.max(*at)));
        let axis = (ends.1 - ends.0).max_position();
        Ok(Self { mesh, covers, solid, parts, axis, outline, mixed })
    }

    /// The parts that a level is made in. Each has all triangles that reach into it, in the order of `parts`.
    fn slabs(&self, origin: Vec3, cell: f32, most: usize) -> Vec<Slab> {
        /// More than any level has.
        const LAST: i32 = 4_095;
        let axis = self.axis;
        if most <= 1 {
            return vec![Slab { axis, bricks: 0..i32::MAX, triangles: self.parts.order.clone() }];
        }
        // From the first to the last brick that a sample of the triangle can lie in. Rounding can take it a little out.
        let span = |number: u32| {
            let corners = self.mesh.indices[number as usize].map(|v| self.mesh.positions[v as usize][axis]);
            let (lo, hi) = corners.iter().fold((f32::MAX, f32::MIN), |(lo, hi), at| (lo.min(*at), hi.max(*at)));
            let spare = cell * 0.5 + lo.abs().max(hi.abs()) * 1e-6;
            let brick = |at: f32| (((at - origin[axis]) / (cell * 4.0)).floor() as i32).clamp(0, LAST);
            // What a trunk is like near the border depends on its surface behind it.
            let more = i32::from(self.parts.has_inside[number as usize]);
            ((brick(lo - spare) - more).max(0) as usize, (brick(hi + spare) + more).min(LAST) as usize)
        };
        let mut work = vec![0.0; LAST as usize + 1];
        for number in &self.parts.order {
            let (first, last) = span(*number);
            let corners = self.mesh.indices[*number as usize].map(|v| self.mesh.positions[v as usize]);
            let share = f64::from(Samples::of(corners, cell).count()) / (last + 1 - first) as f64;
            work[first..=last].iter_mut().for_each(|work| *work += share);
        }
        let wanted = work.iter().sum::<f64>() / most as f64;
        let mut slabs = vec![Slab { axis, bricks: 0..i32::MAX, triangles: vec![] }];
        let mut slab_of = Vec::with_capacity(work.len());
        let mut own = 0.0;
        for (brick, work) in (0..).zip(&work) {
            if own > 0.0 && own + work * 0.5 > wanted {
                let at = slabs.len() - 1;
                slabs[at].bricks.end = brick;
                slabs.push(Slab { axis, bricks: brick..i32::MAX, triangles: vec![] });
                own = 0.0;
            }
            own += work;
            slab_of.push(slabs.len() - 1);
        }
        for number in &self.parts.order {
            let (first, last) = span(*number);
            slabs[slab_of[first]..=slab_of[last]].iter_mut().for_each(|slab| slab.triangles.push(*number));
        }
        slabs
    }
}

/// A part of a level: bricks beside each other along one axis.
struct Slab {
    axis: usize,
    bricks: Range<i32>,
    triangles: Vec<u32>,
}

impl Slab {
    fn has(&self, brick: IVec3) -> bool {
        self.bricks.contains(&brick[self.axis])
    }

    /// Whether a brick is in the slab or beside it. A cell of a trunk depends on what is up to three cells away.
    fn is_near(&self, brick: IVec3) -> bool {
        let at = brick[self.axis];
        at >= self.bricks.start - 1 && at <= self.bricks.end
    }
}

/// How much the leaves of a mesh hide of what is behind them, seen from a few sides.
///
/// This doesn't follow from their area. Needles sit close together on their twig and hide each other, so those of a fir
/// hide only about two thirds of what as many would that are spread by chance.
#[derive(Clone, Copy)]
struct Outline {
    /// From the middle of the mesh to that of a picture, in pixels.
    turns: [Quat; 5],
    middle: Vec3,
    pixels: f32,
    /// In all of the pictures.
    wanted: usize,
}

impl Outline {
    /// Pixels of a picture along a side.
    const SIDE: i32 = 640;

    /// `None` without leaves.
    fn of(
        mesh: &Arc<TriMesh>,
        parts: &Arc<Parts>,
        covers: &Covers,
        workers: Workers,
    ) -> Result<Option<Self>, CookError> {
        let leaves = mesh.indices.iter().zip(&parts.has_inside).filter(|(_, inside)| !**inside);
        let corners = leaves.flat_map(|(face, _)| face.map(|v| mesh.positions[v as usize]));
        let (lo, hi) = corners.fold((Vec3::MAX, Vec3::MIN), |(lo, hi), at| (lo.min(at), hi.max(at)));
        let size = (hi - lo).length();
        if !(size > 0.0 && size.is_finite()) {
            return Ok(None);
        }
        // None of them looks along the lattice.
        let turns = [(0.4, 0.3), (1.2, -0.2), (1.8, 0.7), (2.4, -0.6), (3.0, 0.1)]
            .map(|(y, x)| Quat::from_rotation_x(x) * Quat::from_rotation_y(y));
        let mut outline = Self { turns, middle: (lo + hi) * 0.5, pixels: Self::SIDE as f32 / (size * 1.05), wanted: 0 };
        let (mesh, parts, covers) = (mesh.clone(), parts.clone(), covers.clone());
        let counts = spread(workers, turns.len(), move |turn| {
            let mut picture = Picture::new(Self::SIDE);
            let faces = mesh.indices.iter().zip(&mesh.triangle_slots).zip(&parts.has_inside);
            for ((face, slot), _) in faces.filter(|(_, inside)| !**inside) {
                let uv = face.map(|v| mesh.uvs[v as usize]);
                let corners = face.map(|v| outline.see(outline.turns[turn], mesh.positions[v as usize]));
                picture.triangle(corners, |weights| covers(*slot, uv_at(uv, weights)));
            }
            picture.count()
        })?;
        outline.wanted = counts.iter().sum();
        Ok((outline.wanted > 0).then_some(outline))
    }

    fn see(&self, turn: Quat, at: Vec3) -> Vec2 {
        (turn * (at - self.middle)).truncate() * self.pixels + Self::SIDE as f32 * 0.5
    }

    /// How much cells with these middles and sides hide, of what the leaves do.
    fn share(self, cell: f32, cells: Vec<(Vec3, f32)>, workers: Workers) -> Result<f32, CookError> {
        let reach = cell * CELL_GROWTH * 0.5 * self.pixels;
        let hidden = spread(workers, self.turns.len(), move |turn| {
            let mut picture = Picture::new(Self::SIDE);
            for (at, side) in &cells {
                let at = self.see(self.turns[turn], *at);
                picture.fill(at - reach * side, at + reach * side);
            }
            picture.count()
        })?;
        Ok(hidden.iter().sum::<usize>() as f32 / self.wanted as f32)
    }
}

/// Which pixels have something in them.
struct Picture {
    side: i32,
    /// One bit a pixel. Each row begins with a word of its own.
    seen: Vec<u64>,
}

impl Picture {
    fn new(side: i32) -> Self {
        Self { side, seen: vec![0; side as usize * Self::words(side)] }
    }

    /// Words of a row.
    fn words(side: i32) -> usize {
        (side as usize).div_ceil(64)
    }

    fn count(&self) -> usize {
        self.seen.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// The first pixel whose middle is not before a place.
    fn first(&self, at: Vec2) -> IVec2 {
        (at - 0.5).ceil().as_ivec2().clamp(IVec2::ZERO, IVec2::splat(self.side))
    }

    /// The words that hold the pixels from `lo` to before `hi` of a row, with the first pixel of each word and the bits of
    /// those pixels.
    fn row(&mut self, y: i32, lo: i32, hi: i32) -> impl Iterator<Item = (i32, &mut u64, u64)> {
        let words = Self::words(self.side);
        let row = &mut self.seen[y as usize * words..][..words];
        let range = if lo < hi { lo as usize / 64..(hi as usize).div_ceil(64) } else { 0..0 };
        let first = (range.start as i32..).map(|word| word * 64);
        row[range].iter_mut().zip(first).map(move |(word, first)| {
            let after = !0u64 << (lo - first).max(0);
            let before = !0u64 >> (first + 64 - hi).max(0);
            (first, word, after & before)
        })
    }

    /// The pixels whose middle lies in a rectangle.
    fn fill(&mut self, lo: Vec2, hi: Vec2) {
        let (lo, hi) = (self.first(lo), self.first(hi));
        for y in lo.y..hi.y {
            self.row(y, lo.x, hi.x).for_each(|(_, word, bits)| *word |= bits);
        }
    }

    /// The pixels whose middle lies in a triangle, where `covers` agrees, which gets the weights of the corners.
    fn triangle(&mut self, [a, b, c]: [Vec2; 3], covers: impl Fn([f32; 3]) -> bool) {
        let area = (b - a).perp_dot(c - a);
        if area == 0.0 || !area.is_finite() {
            return;
        }
        let sides = [(b, c), (c, a), (a, b)];
        let (lo, hi) = (self.first(a.min(b).min(c)), self.first(a.max(b).max(c)));
        for y in lo.y..hi.y {
            let middle = y as f32 + 0.5;
            // Where the sides cross the row, and a pixel more, since the weights decide.
            let (mut left, mut right) = (lo.x, hi.x);
            for (from, to) in sides {
                let along = to - from;
                let cross = from.x + along.x * ((middle - from.y) / along.y);
                if !cross.is_finite() {
                    continue;
                }
                if (along.y < 0.0) == (area > 0.0) {
                    left = left.max((cross.floor() - 1.0) as i32);
                } else {
                    right = right.min((cross.ceil() + 1.0) as i32);
                }
            }
            for (first, word, bits) in self.row(y, left, right) {
                let mut open = bits & !*word;
                while open != 0 {
                    let bit = open.trailing_zeros();
                    open &= open - 1;
                    let at = Vec2::new((first + bit as i32) as f32 + 0.5, middle);
                    let weights = sides.map(|(from, to)| (to - from).perp_dot(at - from) / area);
                    if weights.iter().all(|weight| *weight >= 0.0) && covers(weights) {
                        *word |= 1 << bit;
                    }
                }
            }
        }
    }
}

/// Puts bricks in place of the coarse levels of `cooked`, which was made from `mesh`. A mesh for which triangles stay
/// cheaper at every distance comes back as it was, and so does one with bones, which cells don't follow.
/// With any number of workers the same bricks come out.
pub fn far(
    mesh: &Arc<TriMesh>,
    cooked: NaniteMesh,
    covers: Covers,
    options: &CookOptions,
    jobs: &dyn Jobs,
) -> Result<NaniteMesh, CookError> {
    if cooked.rig.is_some() {
        return Ok(cooked);
    }
    let workers = (mesh.indices.len() >= ALONE).then_some(jobs);
    let solid = solid(mesh, &covers, workers)?;
    let sizes = sizes(mesh, &solid, &cooked);
    if sizes.is_empty() {
        return Ok(cooked);
    }
    let source = Arc::new(Source::of(mesh.clone(), covers, solid, options.mixed_bricks, workers)?);
    let mut levels = levels(&source, &cooked, &sizes, options.last_bricks, workers)?;
    if options.bricks != Default::default() {
        refine::apply(&source, &cooked, &mut levels, options.bricks, workers)?;
    }
    let Some(finest) = levels.last().map(|l| l.cell) else {
        return Ok(cooked);
    };
    join(cooked, &levels, finest, mesh.colors.is_some())
}

/// A level that may be worth it.
struct Size {
    cell: f32,
    /// Clusters of the triangles that it would replace.
    cut: usize,
    /// The most of them at this level or a finer one.
    most: usize,
}

impl Size {
    /// Whether no level from this one on is worth it if this one takes so many clusters. Finer ones take more.
    fn is_too_fine(&self, count: usize) -> bool {
        count.max(1) as f32 > self.most as f32 * WORTH
    }
}

/// The levels to make, coarsest first. The first one that is certainly not worth it is found by a rough look, since to make it
/// would take longer than all the others together.
fn sizes(mesh: &TriMesh, solid: &[f32], cooked: &NaniteMesh) -> Vec<Size> {
    let (lo, hi) = (Vec3::from(cooked.header.bounds_min), Vec3::from(cooked.header.bounds_max));
    let longest = (hi - lo).max_element();
    let halved = std::iter::successors(Some(longest / 4.0), |cell| Some(cell * 0.5));
    let cells = halved.take_while(|cell| *cell > longest / FINEST && *cell > 0.0);
    let cut = |cell: f32| cooked.clusters.iter().filter(|c| c.self_error <= cell && cell < c.parent_error).count();
    let mut sizes: Vec<Size> = cells.map(|cell| Size { cell, cut: cut(cell), most: 0 }).collect();
    let mut most = 0;
    for size in sizes.iter_mut().rev() {
        most = most.max(size.cut);
        size.most = most;
    }
    let few = |size: &Size| {
        let enough = (size.most as f32 * WORTH) as usize * BRICKS;
        !size.is_too_fine(sure_bricks(mesh, solid, lo, size.cell, enough).div_ceil(BRICKS))
    };
    let count = sizes.iter().take_while(|size| few(size)).count();
    sizes.truncate(count);
    sizes
}

/// Bricks with so much surface in them that some of their cells are full, counted up to a few more than `enough`.
fn sure_bricks(mesh: &TriMesh, solid: &[f32], origin: Vec3, cell: f32, enough: usize) -> usize {
    /// In faces of a cell.
    const SURE: f32 = 4.0;
    let brick = cell * 4.0;
    let mut areas: FxHashMap<IVec3, f32> = FxHashMap::default();
    let mut count = 0;
    for (face, solid) in mesh.indices.iter().zip(solid) {
        let corners = face.map(|v| mesh.positions[v as usize]);
        let [a, b, c] = corners;
        let area = (b - a).cross(c - a).length() * 0.5 * solid;
        if area.is_nan() || area <= 0.0 {
            continue;
        }
        for (weights, share) in Samples::of(corners, brick).each() {
            let place = a * weights[0] + b * weights[1] + c * weights[2];
            let own = areas.entry(((place - origin) / brick).floor().as_ivec3()).or_default();
            let before = *own;
            *own += area * share;
            count += usize::from(before < SURE * cell * cell && *own >= SURE * cell * cell);
        }
        if count > enough {
            break;
        }
    }
    count
}

/// Coarsest first. With `last` they go on below the first that fits a cluster. A meadow has a cluster for each clump of grass
/// anyway, but one with two bricks in it has far fewer cells to draw than one with sixteen.
fn levels(
    source: &Arc<Source>,
    cooked: &NaniteMesh,
    sizes: &[Size],
    last: bool,
    workers: Workers,
) -> Result<Vec<Level>, CookError> {
    let lo = Vec3::from(cooked.header.bounds_min);
    let mut levels: Vec<Level> = vec![];
    // Up to the finest level that is worth it. Very far away a few triangles cost as little, but once a mesh is made of
    // bricks it stays so.
    let mut wanted = 0;
    let coarse = if workers.is_some() { sizes.len().min(COARSE) } else { 0 };
    let first: Vec<f32> = sizes[..coarse].iter().map(|size| size.cell).collect();
    let own = source.clone();
    let first = spread(workers, coarse, move |number| voxelise(&own, lo, first[number], None))?;
    let mut first = first.into_iter();
    for size in sizes {
        let cell = size.cell;
        let bricks = match first.next() {
            Some(bricks) => bricks?,
            None => voxelise(source, lo, cell, workers)?,
        };
        let count = bricks.len().div_ceil(BRICKS);
        if size.is_too_fine(count) {
            break;
        }
        if last && bricks.is_empty() {
            // Nothing in a cell is enough to fill it, and the plant would be gone.
            continue;
        }
        // Coarser levels than one that fits a cluster save no clusters.
        if count <= 1 && !last {
            levels.clear();
            wanted = 0;
        }
        levels.push(Level { cell, origin: lo, bricks });
        if count as f32 <= size.cut as f32 * WORTH {
            wanted = levels.len();
        }
    }
    levels.truncate(wanted);
    let small = levels.iter().take_while(|level| level.bricks.len() <= BRICKS).count();
    for at in (1..small).rev() {
        // One that has hardly fewer bricks than the next finer one saves nothing.
        if levels[at - 1].bricks.len() * 3 > levels[at].bricks.len() * 2 {
            levels.remove(at - 1);
        }
    }
    Ok(levels)
}

/// A UV near `at` that is not in a hole, if a few tries on the triangle find one.
fn covered(slot: u8, uv: [Vec2; 3], at: Vec2, covers: &Covers) -> Vec2 {
    let tries = std::iter::once(at).chain(middles(PATTERN).step_by(7).map(|weights| uv_at(uv, weights)));
    tries.into_iter().find(|uv| covers(slot, *uv)).unwrap_or(at)
}

/// Fills `looks` with the pieces in the middle of each of as many equal parts of the area. Gives the mean of the UV a metre.
fn choose_looks<'a>(looks: &mut [Look], pieces: impl Iterator<Item = &'a Piece> + Clone) -> f32 {
    let area: f32 = pieces.clone().map(|piece| piece.area).sum();
    let (mut so_far, mut density, mut found) = (0.0, 0.0, 0);
    for piece in pieces {
        so_far += piece.area;
        density += piece.density * piece.area;
        // Up to the last one, which rounding could leave out otherwise.
        looks[found..].fill(piece.look);
        while found < looks.len() && so_far >= area * (found as f32 + 0.5) / looks.len() as f32 {
            found += 1;
        }
    }
    density / area
}

/// How much larger than its cell the shader draws a full one, see `brick.wgsl`.
/// Squares on a lattice that is turned leave gaps, and this much larger they leave few.
pub const CELL_GROWTH: f32 = 1.15;
/// The least part of a cell that its square covers. Of what covers less only some of the cells are full. For wood it is less,
/// since a line with gaps is seen before a needle that is missing, and there are far more needles.
const LEAST_WOOD: f32 = 0.1;
const LEAST_LEAF: f32 = 0.3;
/// Leaves with a larger part of holes than this are no wall.
const HOLES: f32 = 0.05;

/// The loose surface in a brick and the 26 around it.
fn around(found: &FxHashMap<IVec3, Building>, at: IVec3) -> Sum {
    let places = (0..27).map(|i| at + IVec3::new(i % 3, i / 3 % 3, i / 9) - 1);
    let mut all = Sum::default();
    for brick in places.filter_map(|place| found.get(&place)) {
        all.area += brick.loose.area;
        all.normal += brick.loose.normal;
        all.place += brick.loose.place;
    }
    all
}

/// 1 for a wall and 0 for leaves that face every way. A leaf alone in its brick is as flat as a wall, but fills little of
/// it, and seen from all sides it covers only half of its area. A cell always covers its whole face. A wall can fill as
/// little where it only grazes the brick, but it goes on in the bricks around.
fn wall(found: &FxHashMap<IVec3, Building>, at: IVec3, full: f32) -> f32 {
    let brick = &found[&at];
    let flat = |sum: &Sum| sum.normal.length() / sum.area.max(f32::MIN_POSITIVE);
    let own = (1.5 * brick.loose.normal.length() / (16.0 * full)).min(1.0);
    let around = around(found, at);
    let goes_on = flat(&around) * (2.5 * around.normal.length() / (144.0 * full)).min(1.0);
    flat(&brick.loose) * goes_on.max(own * own)
}

/// The full cells of each brick, for leaves that hide as much as if they had `thickness` times their area. `full` is the
/// area of a cell's face.
fn choose(found: &FxHashMap<IVec3, Building>, places: &[IVec3], walls: &[f32], full: f32, thickness: f32) -> Vec<Full> {
    // A leaf a few cells large is a wall too, but grows by all the cells that its edge touches. Where the leaves hide too
    // much, those go first. Straight through a wall one cell always has half of a face or more, so no hole comes of it.
    let touched = (0.02 + 0.64 * (1.0 - thickness).max(0.0)).min(0.5);
    let mut owed = 0.0;
    let bricks = places.iter().zip(walls).map(|(at, wall)| {
        let brick = &found[at];
        let seen = 0.5 + 0.5 * wall;
        // What each cell covers of its face, and those that are drawn in their whole size.
        let (mut shares, mut whole) = ([0.0f32; 64], brick.filled);
        // By octant: the sum of the shares, that of their squares, and how much of the sum is wood.
        let mut octants = [[0.0f32; 3]; 8];
        for (index, area) in brick.areas.0.iter().enumerate() {
            let thin = brick.thin.as_ref().map_or(0.0, |thin| thin[index]);
            if brick.filled >> index & 1 != 0 || *area <= 0.0 && thin <= 0.0 {
                continue;
            }
            // Every cell that a wall goes through is needed, or it gets holes. The rest are only touched. What has holes itself is
            // no wall: a broad leaf with half of its card empty would be a full square then, and a crown of them one lump.
            let holes = brick.holes.as_ref().map_or(0.0, |holes| holes[index]);
            let card = area + holes;
            if *wall > 0.7 && card >= full * touched && holes <= card * HOLES {
                whole |= 1 << index;
                continue;
            }
            let covers = area / full * seen * thickness;
            // Leaves hide each other by chance, and cells next to each other never do.
            let loose = 1.0 - (-covers).exp();
            let leaf = loose + (covers.min(1.0) - loose) * wall;
            // The shader draws them larger than they are.
            let share = (leaf + thin).min(1.0) / (CELL_GROWTH * CELL_GROWTH);
            shares[index] = share;
            let sums = &mut octants[octant(index as u32) as usize];
            let more = [share, share * share, share * thin / (leaf + thin).max(f32::MIN_POSITIVE)];
            sums.iter_mut().zip(more).for_each(|(sum, more)| *sum += more);
        }
        // Cells of an octant are as large as what most of its surface needs.
        let mut parts = [1.0f32; 8];
        let mut sides = 0;
        for (at, [sum, squares, wood]) in octants.into_iter().enumerate() {
            let is_whole = (0..64).any(|index| octant(index) as usize == at && whole >> index & 1 != 0);
            let mut side = STEPS;
            if !is_whole && sum > 0.0 {
                let least = if wood * 2.0 > sum { LEAST_WOOD } else { LEAST_LEAF };
                side = ((squares / sum).max(least).sqrt() * STEPS).ceil().clamp(1.0, STEPS);
            }
            parts[at] = (side / STEPS) * (side / STEPS);
            sides |= (side as u32 - 1) << (at * 4);
        }
        let mut cells = whole;
        for (index, share) in shares.iter().enumerate().filter(|(_, share)| **share > 0.0) {
            let part = parts[octant(index as u32) as usize];
            owed += share;
            if owed >= part * 0.5 {
                cells |= 1 << index;
                owed -= part;
            }
        }
        Full { cells, sides }
    });
    bricks.collect()
}

/// What lies in the bricks of a slab.
fn gather(source: &Source, slab: &Slab, origin: Vec3, cell: f32) -> FxHashMap<IVec3, Building> {
    let Source { mesh, covers, solid, parts, .. } = source;
    let mut found: FxHashMap<IVec3, Building> = FxHashMap::default();
    let mut trunk = Trunk::default();
    let mut last = None;
    for number in &slab.triangles {
        let at = *number as usize;
        let (face, slot, solid, has_inside) =
            (&mesh.indices[at], &mesh.triangle_slots[at], &solid[at], parts.has_inside[at]);
        if last.replace(parts.part[at]).is_some_and(|last| last != parts.part[at]) {
            trunk.fill(&mut found, slab, cell * cell);
        }
        if *solid <= 0.0 {
            continue;
        }
        let corner = face.map(|v| v as usize);
        let [a, b, c] = corner.map(|v| mesh.positions[v]);
        let area = (b - a).cross(c - a).length() * 0.5;
        if area.is_nan() || area <= 0.0 {
            continue;
        }
        let uv = corner.map(|v| mesh.uvs[v]);
        let uv_area = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs() * 0.5;
        let density = (uv_area / area).sqrt();
        let samples = Samples::of([a, b, c], cell);
        // Few samples would hit or miss the same holes on every leaf, so then all of them count for a part.
        let sees_holes = samples.count() >= PATTERN * PATTERN;
        let card = area;
        let area = area * if sees_holes { 1.0 } else { *solid };
        for (weights, share) in samples.each() {
            let piece = area * share;
            let blend = |of: &dyn Fn(usize) -> Vec3| (0..3).map(|i| of(corner[i]) * weights[i]).sum::<Vec3>();
            let place = blend(&|v| mesh.positions[v]);
            let at = (place - origin) / cell;
            let whole = at.floor().as_ivec3().max(IVec3::ZERO);
            let is_own = slab.has(whole >> 2);
            if !is_own && !(has_inside && slab.is_near(whole >> 2)) {
                continue;
            }
            let place_uv = uv_at(uv, weights);
            let is_hole = sees_holes && !covers(*slot, place_uv);
            let hole = if is_hole { piece } else { (card - area) * share };
            let inside = whole & 3;
            let index = (inside.x + inside.y * 4 + inside.z * 16) as usize;
            if hole > 0.0 && is_own {
                found.entry(whole >> 2).or_default().holes.get_or_insert_with(|| Box::new([0.0; 64]))[index] += hole;
            }
            if is_hole {
                continue;
            }
            let normal = blend(&|v| mesh.normals[v]).normalize_or_zero();
            let mut brick = is_own.then(|| found.entry(whole >> 2).or_default());
            if has_inside {
                // Beside the slab too, since what is there says how much of a branch full cells hide.
                *trunk.areas.entry(whole).or_default() += piece;
            } else if let Some(brick) = &mut brick {
                brick.loose.add(piece, normal, place);
                brick.areas.0[index] += piece;
            }
            let last = brick.as_ref().and_then(|brick| brick.pieces.last());
            let is_new = last.is_none_or(|last| last.face != *number);
            // A place in a hole has no colour of its own.
            let look = (is_new || has_inside).then(|| Look {
                normal,
                uv: if sees_holes { place_uv } else { covered(*slot, uv, place_uv, covers) },
                color: mesh.colors.as_ref().map_or([255; 4], |colors| {
                    [0, 1, 2, 3].map(|channel| {
                        (0..3).map(|i| f32::from(colors[corner[i]][channel]) * weights[i]).sum::<f32>().round() as u8
                    })
                }),
            });
            let look = look.or(last.map(|last| last.look)).unwrap_or(Look::NONE);
            let piece = Piece { face: *number, slot: *slot, area: piece, look, density, has_inside };
            if let Some(brick) = brick {
                brick.add(piece, place);
            }
            if !has_inside {
                continue;
            }
            // The eight cells with their middles around this place.
            let flat = (b - a).cross(c - a).normalize_or_zero();
            let outwards = flat * flat.dot(normal).signum();
            let inwards = (-outwards).round().as_ivec3();
            let corner = (at - 0.5).floor().as_ivec3();
            for cell in (0..8).map(|i| corner + IVec3::new(i & 1, i >> 1 & 1, i >> 2)) {
                let way = at - (cell.as_vec3() + 0.5);
                let distance = way.length_squared();
                if trunk.near.get(&cell).is_none_or(|near| distance < near.distance) {
                    // Samples are half a cell apart. Where the nearest is further to the side, the surface has ended.
                    let depth = way.dot(outwards);
                    let depth = if distance - depth * depth > 0.25 { 0.0 } else { depth };
                    trunk.near.insert(cell, Nearest { distance, depth, inwards, place, piece });
                }
            }
        }
    }
    trunk.fill(&mut found, slab, cell * cell);
    found
}

fn gather_all(
    source: &Arc<Source>, origin: Vec3, cell: f32, workers: Workers,
) -> Result<FxHashMap<IVec3, Building>, CookError> {
    let slabs = source.slabs(origin, cell, if workers.is_some() { SLABS } else { 1 });
    let own = source.clone();
    let made = spread(workers, slabs.len(), move |slab| gather(&own, &slabs[slab], origin, cell))?;
    let mut made = made.into_iter();
    let mut found = made.next().unwrap_or_default();
    made.for_each(|more| found.extend(more));
    Ok(found)
}

/// The cells the surface goes through. Where it covers only part of a cell, the cell is drawn that much smaller, so that a crown
/// is neither thinner nor thicker than its leaves and a twig stays one line.
///
/// A trunk or a branch is different: it has to be as thick as it is, without holes and with a straight outline. So the cells
/// are full whose middle is inside. A branch may be too thin to have any of those, and is treated like leaves then.
fn voxelise(source: &Arc<Source>, origin: Vec3, cell: f32, workers: Workers) -> Result<Vec<Brick>, CookError> {
    let found = Arc::new(gather_all(source, origin, cell, workers)?);
    let mut places: Vec<IVec3> = found.keys().copied().collect();
    places.sort_by_key(|at| morton(at.as_dvec3()));
    let places = Arc::new(places);
    let (own, own_places) = (found.clone(), places.clone());
    let walls = spread(workers, places.len().div_ceil(WALLS_TOGETHER), move |part| {
        let places = own_places.iter().skip(part * WALLS_TOGETHER).take(WALLS_TOGETHER);
        places.map(|at| wall(&own, *at, cell * cell)).collect::<Vec<f32>>()
    })?;
    let walls = walls.concat();
    let choose = |thickness: f32| choose(&found, &places, &walls, cell * cell, thickness);
    let mut thickness = 1.0;
    let mut chosen = choose(thickness);
    // A few rounds until the full cells hide as much as the leaves. Where walls hide more than their share, thinner leaves
    // would only get holes, so what barely helps is taken back.
    let mut before = None;
    for _ in 0..6 {
        let Some(outline) = source.outline else { break };
        let mut of_leaves = vec![];
        for (at, full) in places.iter().zip(&chosen) {
            let brick = &found[at];
            for (index, side) in full.each().filter(|(index, _)| brick.filled >> index & 1 == 0) {
                if brick.areas.0[index as usize] > 0.0 {
                    of_leaves.push((origin + (cell_at(*at, index).as_vec3() + 0.5) * cell, side));
                }
            }
        }
        let is_empty = of_leaves.is_empty();
        let share = outline.share(cell, of_leaves, workers)?;
        let wrong = (share - 1.0).abs();
        match before.take() {
            Some((last, cells)) if wrong > last * 0.75 => {
                chosen = cells;
                break;
            }
            _ if is_empty || wrong < 0.02 => break,
            _ => {}
        }
        thickness = (thickness * share.powf(-1.4)).clamp(0.1, 1.5);
        before = Some((wrong, std::mem::replace(&mut chosen, choose(thickness))));
    }
    Ok(shade_cells(source, &found, &places, chosen))
}

fn shade_cells(source: &Source, found: &FxHashMap<IVec3, Building>, places: &[IVec3], chosen: Vec<Full>) -> Vec<Brick> {
    let mut owed_slots = [0.0f32; 256];
    let mut bricks = Vec::with_capacity(places.len());
    for (at, full) in places.iter().zip(chosen) {
        let brick = &found[at];
        if full.cells == 0 {
            continue;
        }
        let mut slots = BTreeMap::<u8, f32>::new();
        for piece in &brick.pieces {
            *slots.entry(piece.slot).or_default() += piece.area * if piece.has_inside { 0.5 } else { 1.0 };
        }
        let sum: f32 = slots.values().sum();
        // Each material gets its share of the cells, or needles on their twigs would all look like bark. If a brick can't
        // have the right one of its own, the next ones make up for it.
        let count = full.area();
        for (slot, area) in &slots {
            owed_slots[usize::from(*slot)] += area / sum * count;
        }
        let mut owe = |cells: f32| {
            let owed = |slot: &u8| owed_slots[usize::from(*slot)];
            let slot = slots.keys().copied().max_by(|a, b| owed(a).total_cmp(&owed(b)))?;
            owed_slots[usize::from(slot)] -= cells;
            Some(slot)
        };
        let mut look_slots = [0; LOOKS];
        if source.mixed && slots.keys().all(|slot| *slot < MIXED_SLOTS) {
            look_slots.fill_with(|| owe(count / LOOKS as f32).unwrap_or(0));
            look_slots.sort_unstable();
        } else {
            let Some(slot) = owe(count) else { continue };
            look_slots.fill(slot);
        }
        let mut looks = [Look::NONE; LOOKS];
        let (mut density, mut from, mut slot, mut most) = (0.0, 0, 0, 0);
        for own in look_slots.chunk_by(|a, b| a == b) {
            let pieces = brick.pieces.iter().filter(|piece| piece.slot == own[0]);
            density += choose_looks(&mut looks[from..from + own.len()], pieces) * own.len() as f32 / LOOKS as f32;
            if own.len() > most {
                (slot, most) = (own[0], own.len());
            }
            from += own.len();
        }
        bricks.push(Brick { at: *at, full, sum: brick.sum, slot, looks, look_slots, density });
    }
    bricks
}

/// The place of a cell of a brick in the lattice.
fn cell_at(brick: IVec3, index: u32) -> IVec3 {
    let index = index as i32;
    brick * 4 + IVec3::new(index & 3, index >> 2 & 3, index >> 4)
}

/// How the wind moves the bricks of a plant: as it moves the triangles they stand for, but each brick as a whole, so its cells stay on
/// their grid. Leaves don't flutter in it, because at that distance the way they go is less than a pixel.
struct Winds {
    /// All places of the finest triangles, in the space of the mesh, with their words.
    places: Vec<(Vec3, u32)>,
    /// What the stem weighs in each slice of the height. It depends on the height alone, and so no brick of a trunk comes off the next.
    stems: [f32; Self::SLICES],
    low: f32,
    height: f32,
}

impl Winds {
    const SLICES: usize = 64;
    /// Rounds in which a brick without a place of its own asks the ones beside it. Bark has long triangles.
    const ROUNDS: usize = 12;

    fn of(cooked: &NaniteMesh) -> Option<Self> {
        (cooked.header.flags & CLUSTER_SWAYS != 0).then_some(())?;
        let (low, high) = (cooked.header.bounds_min[1], cooked.header.bounds_max[1]);
        let mut own = Self { places: vec![], stems: [0.0; Self::SLICES], low, height: (high - low).max(f32::MIN_POSITIVE) };
        for (id, header) in cooked.clusters.iter().enumerate().filter(|(_, c)| c.self_error <= 0.0) {
            let Some(cluster) = ClusterReader::new(cooked.cluster_words(id as u32), header) else { continue };
            own.places.extend((0..cluster.vertex_count()).filter_map(|v| Some((cluster.position(v), cluster.sway(v)?))));
        }
        let mut sums = [(0.0f32, 0.0f32); Self::SLICES];
        for (at, word) in &own.places {
            let sum = &mut sums[(own.slice(at.y) as usize).min(Self::SLICES - 1)];
            *sum = (sum.0 + read_sway_word(*word).stem as f32, sum.1 + 1.0);
        }
        // A slice without a place has the stem of what is between the ones below and above.
        let known: Vec<(usize, f32)> =
            sums.iter().enumerate().filter(|(_, sum)| sum.1 > 0.0).map(|(slice, sum)| (slice, sum.0 / sum.1)).collect();
        for (slice, stem) in own.stems.iter_mut().enumerate() {
            let after = known.partition_point(|(at, _)| *at < slice);
            *stem = match (after.checked_sub(1).and_then(|at| known.get(at)), known.get(after)) {
                (Some(below), Some(above)) => {
                    below.1 + (above.1 - below.1) * (slice - below.0) as f32 / (above.0 - below.0) as f32
                }
                (one, other) => one.or(other).map_or(0.0, |(_, stem)| *stem),
            };
        }
        Some(own)
    }

    fn slice(&self, y: f32) -> f32 {
        ((y - self.low) / self.height).clamp(0.0, 1.0) * Self::SLICES as f32
    }

    fn stem(&self, y: f32) -> u32 {
        let at = (self.slice(y) - 0.5).clamp(0.0, Self::SLICES as f32 - 1.0);
        let (below, above) = (self.stems[at as usize], self.stems[(at as usize + 1).min(Self::SLICES - 1)]);
        (below + (above - below) * at.fract()).round() as u32
    }

    /// The word of each brick of a level, whose lattice starts at `lo`.
    fn words(&self, level: &Level, lo: Vec3) -> Vec<u32> {
        let bricks = &level.bricks;
        let numbers: FxHashMap<IVec3, usize> = bricks.iter().enumerate().map(|(number, brick)| (brick.at, number)).collect();
        let middles: Vec<Vec3> = bricks.iter().map(|brick| brick.sum.place / brick.sum.area).collect();
        // That of the place nearest to the middle of its surface.
        let mut found: Vec<Option<(f32, u32)>> = vec![None; bricks.len()];
        for (at, word) in &self.places {
            let Some(number) = numbers.get(&((at - lo) / (level.cell * 4.0)).floor().as_ivec3()) else { continue };
            let away = at.distance_squared(middles[*number]);
            if found[*number].is_none_or(|(before, _)| away < before) {
                found[*number] = Some((away, *word));
            }
        }
        for _ in 0..Self::ROUNDS {
            let empty: Vec<usize> = (0..bricks.len()).filter(|number| found[*number].is_none()).collect();
            if empty.is_empty() {
                break;
            }
            let beside = |number: usize| {
                let places = (0..27).map(|i| bricks[number].at + IVec3::new(i % 3, i / 3 % 3, i / 9) - 1);
                let known = places.filter_map(|at| numbers.get(&at)).filter_map(|other| Some((*other, found[*other]?.1)));
                let away = |other: usize| middles[other].distance_squared(middles[number]);
                known.map(|(other, word)| (away(other), word)).min_by(|a, b| a.0.total_cmp(&b.0))
            };
            let more: Vec<_> = empty.iter().map(|number| beside(*number)).collect();
            for (number, more) in empty.into_iter().zip(more) {
                found[number] = more;
            }
        }
        let word = |(middle, found): (&Vec3, Option<(f32, u32)>)| {
            let SwayWord { branch, branch_phase, .. } = found.map_or(SwayWord::default(), |(_, word)| read_sway_word(word));
            sway_word(SwayWord { stem: self.stem(middle.y), branch, branch_phase, ..SwayWord::default() })
        };
        middles.iter().zip(found).map(word).collect()
    }
}

/// A cluster of bricks that has no page yet.
struct Made {
    header: GpuClusterHeader,
    words: Vec<u32>,
}

/// `winds` has a wind word for each brick, or nothing for what doesn't sway.
fn make(cooked: &NaniteMesh, level: &Level, bricks: &[Brick], winds: &[u32], colors: bool) -> Made {
    let cell = level.cell;
    let header = &cooked.header;
    let sway = if winds.is_empty() { 0 } else { header.flags & (CLUSTER_SWAYS | 31 << SWAY_SHIFT | 31 << ROOM_SHIFT) };
    let layout = vertex_layout(colors, sway != 0) | sway;
    let (lo, hi) = (Vec3::from(header.bounds_min), Vec3::from(header.bounds_max));
    let (grid_origin, step) = (Vec3::from(header.grid_origin), header.grid_step);
    let snap = |at: Vec3| ((at - grid_origin) / step).round().clamp(Vec3::ZERO, Vec3::splat(GRID_MAX as f32));
    let mut vertices = vec![];
    let mut triangles = vec![];
    for brick in bricks {
        let middle = brick.sum.place / brick.sum.area;
        // Each card has the area of the full cells seen along one axis, and lies with its middle on the surface.
        let side = cell * (2.0 * brick.full.area().min(16.0)).sqrt();
        let corner = middle - Vec3::splat(side * 0.25);
        let first = vertices.len() as u8;
        for (offset, look) in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].into_iter().zip(brick.looks) {
            let grid = snap(corner + offset * side).as_uvec3().into();
            vertices.push(PayloadVertex { grid, normal: look.normal, uv: look.uv, color: look.color });
        }
        for [a, b] in [[2, 3], [3, 1], [1, 2]] {
            for [b, c] in [[a, b], [b, a]] {
                let vertices = [first, first + b, first + c];
                triangles.push(PayloadTriangle { vertices, material_slot: brick.slot });
            }
        }
    }
    let mut words = vec![];
    let last: Vec<u32> = winds.iter().flat_map(|word| [*word; LOOKS]).collect();
    write_cluster(header.grid_origin, step, &vertices, &triangles, layout, &last, &mut words);
    words.extend(level.origin.extend(cell).to_array().map(f32::to_bits));
    for brick in bricks {
        let at = brick.at.as_uvec3();
        let place = at.x | at.y << 11 | at.z << 22;
        // Slots that are too large for this are those of the triangles, which the shader takes then.
        let slots = (0..).zip(brick.look_slots).map(|(at, slot)| u32::from(slot & 15) << (16 + at * 4)).sum::<u32>();
        let density = u32::from(half::f16::from_f32(brick.density).to_bits());
        let Full { cells, sides } = brick.full;
        words.extend([cells as u32, (cells >> 32) as u32, place, density | slots, sides]);
    }
    debug_assert_eq!(words.len(), brick_cluster_words(bricks.len(), layout & 255));

    // The cells of the border reach out of the mesh by less than a pixel, which no test has to know.
    let boxes = bricks.iter().map(|brick| {
        let from = level.origin + brick.at.as_vec3() * 4.0 * cell;
        (from.clamp(lo, hi).as_dvec3(), (from + 4.0 * cell).clamp(lo, hi).as_dvec3())
    });
    let (cull_center, half_extent) = enclose_boxes(boxes);
    Made {
        header: GpuClusterHeader {
            cull_center,
            half_extent,
            cull_radius: Vec3::from(half_extent).length().next_up(),
            // Seen from every side.
            cone: [0, 0, 0, 127],
            counts: [vertices.len() as u8, triangles.len() as u8, 0, 0],
            layout_bits: layout | CLUSTER_BRICKS,
            child_page: NONE,
            ..Zeroable::zeroed()
        },
        words,
    }
}

/// Gives every cluster the page of the finer cluster next to it to ask for, and every one of those pages somebody who
/// asks for it.
fn ask_for(clusters: &mut [GpuClusterHeader], finer: &[(Vec3, u32)]) {
    let place = |c: &GpuClusterHeader| Vec3::from(c.cull_center);
    let mut asked: BTreeMap<u32, (usize, Vec3, usize)> = BTreeMap::new();
    for (at, page) in finer {
        let entry = asked.entry(*page).or_default();
        (entry.1, entry.2) = (entry.1 + *at, entry.2 + 1);
    }
    for cluster in clusters.iter_mut() {
        let at = place(cluster);
        let near = finer.iter().min_by(|a, b| a.0.distance_squared(at).total_cmp(&b.0.distance_squared(at)));
        let Some((_, page)) = near else { continue };
        cluster.child_page = *page;
        asked.entry(*page).or_default().0 += 1;
    }
    let forgotten: Vec<(u32, Vec3)> =
        asked.iter().filter(|(_, a)| a.0 == 0).map(|(page, a)| (*page, a.1 / a.2 as f32)).collect();
    for (page, at) in forgotten {
        let free = clusters
            .iter_mut()
            .filter(|c| asked[&c.child_page].0 > 1)
            .min_by(|a, b| place(a).distance_squared(at).total_cmp(&place(b).distance_squared(at)));
        let Some(cluster) = free else { break };
        if let Some(entry) = asked.get_mut(&cluster.child_page) {
            entry.0 -= 1;
        }
        cluster.child_page = page;
    }
}

/// Clusters that share a leaf of the hierarchy: the first, how many, and how late they come off.
type Set = (usize, usize, u32);

fn join(cooked: NaniteMesh, levels: &[Level], finest: f32, colors: bool) -> Result<NaniteMesh, CookError> {
    let bounds = {
        let (lo, hi) = (Vec3::from(cooked.header.bounds_min), Vec3::from(cooked.header.bounds_max));
        ((lo + hi) * 0.5).extend((hi - lo).length() * 0.5).to_array()
    };
    // The errors of the triangles below belong to spheres of their own, which this one has to hold.
    let below = cooked.clusters.iter().filter(|c| c.self_error < finest).flat_map(|c| {
        let parent = if c.parent_error < finest { c.parent_sphere } else { c.lod_sphere };
        [c.lod_sphere, parent]
    });
    let sphere = enclose(&below.chain([bounds]).collect::<Vec<_>>());

    let winds = Winds::of(&cooked);
    // The bricks, coarsest first, on the first pages.
    let mut clusters: Vec<GpuClusterHeader> = vec![];
    let mut page_data: Vec<u32> = vec![];
    let mut used: Vec<usize> = vec![0];
    let mut sets: Vec<Set> = vec![];
    let mut spans = vec![];
    for (number, level) in levels.iter().enumerate() {
        let start = clusters.len();
        let parent_error = if number == 0 { ROOT_ERROR } else { levels[number - 1].cell };
        let fades = if number + 1 < levels.len() { CLUSTER_FADES } else { CLUSTER_NEAR_FADES };
        let words = winds.as_ref().map_or(vec![], |winds| winds.words(level, level.origin));
        for (set, bricks) in level.bricks.chunks(BRICKS * SET).enumerate() {
            let own = |at: usize| words.chunks(BRICKS).nth(set * SET + at).unwrap_or_default();
            let made: Vec<Made> =
                bricks.chunks(BRICKS).enumerate().map(|(at, b)| make(&cooked, level, b, own(at), colors)).collect();
            let size: usize = made.iter().map(|m| m.words.len()).sum();
            if used[used.len() - 1] + size > PAGE_WORDS as usize {
                page_data.resize(used.len() * PAGE_WORDS as usize, 0);
                used.push(0);
            }
            let page = used.len() - 1;
            sets.push((clusters.len(), made.len(), 1_000 - number as u32));
            for Made { header, words } in made {
                clusters.push(GpuClusterHeader {
                    lod_sphere: sphere,
                    parent_sphere: sphere,
                    self_error: level.cell,
                    parent_error,
                    page: page as u32,
                    data_offset: used[page] as u32,
                    counts: [header.counts[0], header.counts[1], 255 - number as u8, 0],
                    group: sets.len() as u32 - 1,
                    layout_bits: header.layout_bits | fades,
                    ..header
                });
                used[page] += words.len();
                page_data.extend(words);
            }
        }
        spans.push(start..clusters.len());
    }
    page_data.resize(used.len() * PAGE_WORDS as usize, 0);
    let brick_pages = used.len();

    // The triangles that are finer than the finest bricks. Their pages keep their words.
    let kept: Vec<bool> = cooked.clusters.iter().map(|c| c.self_error < finest).collect();
    let mut new_page = vec![NONE; cooked.pages.len()];
    let mut pages_kept = vec![];
    for (id, page) in cooked.pages.iter().enumerate() {
        let own = page.first_cluster as usize..(page.first_cluster + page.cluster_count) as usize;
        if kept[own].contains(&true) {
            new_page[id] = (brick_pages + pages_kept.len()) as u32;
            pages_kept.push(id);
        }
    }
    let mut cut = vec![];
    let mut old_set = NONE;
    for (cluster, _) in cooked.clusters.iter().zip(&kept).filter(|(_, kept)| **kept) {
        let mut cluster = *cluster;
        if old_set != cluster.group {
            old_set = cluster.group;
            sets.push((clusters.len(), 0, cluster.counts[2].into()));
        }
        let number = sets.len() - 1;
        sets[number].1 += 1;
        cluster.group = number as u32;
        cluster.page = new_page[cluster.page as usize];
        if cluster.child_page != NONE {
            cluster.child_page = new_page[cluster.child_page as usize];
        }
        if cluster.parent_error >= finest {
            (cluster.parent_error, cluster.parent_sphere) = (finest, sphere);
            cluster.layout_bits |= CLUSTER_NEAR_FADES;
            cut.push((Vec3::from(cluster.cull_center), cluster.page));
        }
        clusters.push(cluster);
    }
    for (number, span) in spans.iter().enumerate() {
        let finer = match spans.get(number + 1) {
            Some(next) => clusters[next.clone()].iter().map(|c| (Vec3::from(c.cull_center), c.page)).collect(),
            None => cut.clone(),
        };
        ask_for(&mut clusters[span.clone()], &finer);
    }

    // The tables of the pages.
    let mut pages: Vec<HMeshPage> = vec![];
    let mut page_parents = vec![];
    let mut first_cluster = 0;
    for page in 0..brick_pages + pages_kept.len() {
        let old = page.checked_sub(brick_pages).map(|at| &cooked.pages[pages_kept[at]]);
        let cluster_count = clusters.iter().filter(|c| c.page == page as u32).count() as u32;
        let mut parents: Vec<u32> = old
            .iter()
            .flat_map(|old| &cooked.page_parents[parents_of(old)])
            .map(|p| new_page[*p as usize])
            .filter(|p| *p != NONE)
            .collect();
        let from_bricks = clusters[..spans[spans.len() - 1].end].iter();
        parents.extend(from_bricks.filter(|c| c.child_page == page as u32 && c.page != page as u32).map(|c| c.page));
        parents.sort_unstable();
        parents.dedup();
        let digest = match old {
            Some(old) => old.digest,
            None => {
                let words = &page_data[page * PAGE_WORDS as usize..(page + 1) * PAGE_WORDS as usize];
                blake3::hash(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).into()
            }
        };
        pages.push(HMeshPage {
            bytes: old.map_or_else(|| used[page] as u32 * 4, |old| old.bytes),
            first_cluster,
            cluster_count,
            first_parent: page_parents.len() as u32,
            parent_count: parents.len() as u32,
            lod_level: old.map_or(255, |old| old.lod_level),
            digest,
            ..Zeroable::zeroed()
        });
        first_cluster += cluster_count;
        page_parents.extend(parents);
    }
    for old in &pages_kept {
        page_data.extend(cooked.page_words(*old as u32));
    }

    let items = sets.iter().map(|(first, count, round)| {
        let own = &clusters[*first..first + count];
        let (center, half_extent) = enclose_boxes(own.iter().map(|c| {
            let (center, half) = (Vec3::from(c.cull_center).as_dvec3(), Vec3::from(c.half_extent).as_dvec3());
            (center - half, center + half)
        }));
        let place: DVec3 = (Vec3::from(center) - Vec3::from(cooked.header.grid_origin)).as_dvec3();
        Item {
            bounds: GpuBvhChild {
                center,
                half_extent,
                max_parent_error: own[0].parent_error,
                lod_sphere: own[0].parent_sphere,
                child: bvh_leaf(*first as u32, *count as u32),
            },
            round: *round,
            morton: morton(place / f64::from(cooked.header.grid_step)),
        }
    });
    let bvh = bvh::build(items.collect())?;
    let mut header = cooked.header;
    header.cluster_count = clusters.len() as u32;
    header.bvh_node_count = bvh.len() as u32;
    header.page_count = pages.len() as u32;
    Ok(NaniteMesh { header, clusters, bvh, pages, page_parents, page_data, ..cooked })
}

#[cfg(test)]
impl Picture {
    fn pixels(&self) -> Vec<bool> {
        let row = Self::words(self.side) * 64;
        let is_seen = |at: usize| self.seen[at / 64] >> (at % 64) & 1 != 0;
        (0..self.side as usize).flat_map(|y| (0..self.side as usize).map(move |x| is_seen(y * row + x))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cook::shapes::Random;
    use crate::{SerialJobs, cook};
    use horizon_mesh3d::{MaterialSlot, RasterClass};

    /// A crown of loose leaves with the radius 1, each a quad.
    fn bush(leaves: u32) -> TriMesh {
        let mut random = Random(5);
        let slots = vec![MaterialSlot { name: "Leaves".into(), raster: RasterClass::Masked }];
        let mut mesh = TriMesh { slots, ..TriMesh::default() };
        for _ in 0..leaves {
            let middle = random.vector().normalize_or(Vec3::Y) * (0.5 + random.unit() * 0.5);
            let normal = random.vector().normalize_or(Vec3::Y);
            let along = normal.any_orthonormal_vector() * 0.03;
            let across = normal.cross(along) * 0.6;
            let first = mesh.positions.len() as u32;
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                mesh.positions.push(middle + along * u + across * v);
                mesh.normals.push(normal);
                mesh.uvs.push(Vec2::new(u, v) * 0.5 + 0.5);
            }
            mesh.indices.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
            mesh.triangle_slots.extend([0, 0]);
        }
        mesh
    }

    fn source_of(mesh: &TriMesh, covers: impl Fn(u8, Vec2) -> bool + Send + Sync + 'static) -> Arc<Source> {
        whole_source(&Arc::new(mesh.clone()), Arc::new(covers), None)
    }

    fn whole_source(mesh: &Arc<TriMesh>, covers: Covers, workers: Workers) -> Arc<Source> {
        let solid = solid(mesh, &covers, workers).unwrap();
        Arc::new(Source::of(mesh.clone(), covers, solid, false, workers).unwrap())
    }

    fn voxelise(source: &Arc<Source>, origin: Vec3, cell: f32) -> Vec<Brick> {
        super::voxelise(source, origin, cell, None).unwrap()
    }

    /// A tree whose branches go through the borders of all slabs, with leaves that have holes.
    #[test]
    fn a_level_made_in_parts_is_the_one_made_at_once() {
        let mut random = Random(8);
        let mut mesh = bush(12_000);
        for radius in [0.09f32, 0.05, 0.03, 0.012] {
            let turn = Quat::from_rotation_arc(Vec3::Y, random.vector().normalize_or(Vec3::Y));
            let branch = trunk(turn, |along| radius * (1.2 - along));
            let first = mesh.positions.len() as u32;
            mesh.positions.extend(branch.positions);
            mesh.normals.extend(branch.normals);
            mesh.uvs.extend(branch.uvs);
            mesh.indices.extend(branch.indices.iter().map(|face| face.map(|v| v + first)));
            mesh.triangle_slots.extend(branch.triangle_slots.iter().map(|_| 1));
        }
        mesh.slots.push(MaterialSlot { name: "Bark".into(), raster: RasterClass::Opaque });
        let covers = |slot: u8, uv: Vec2| slot == 1 || uv.x < 0.6;
        let scheduler = horizon_core::threading::WorkScheduler::new(4);
        for axis in 0..3 {
            let mut mesh = mesh.clone();
            mesh.positions.iter_mut().for_each(|at| at[axis] *= 1.5);
            let mesh = Arc::new(mesh);
            let alone = whole_source(&mesh, Arc::new(covers), None);
            let shared = whole_source(&mesh, Arc::new(covers), Some(&scheduler));
            assert!(alone.solid == shared.solid && alone.axis == axis);
            for cell in [0.004, 0.011, 0.03, 0.1] {
                let origin = Vec3::splat(-1.7);
                let parts = shared.slabs(origin, cell, SLABS).len();
                assert!(cell > 0.05 || parts > 12, "{parts} at {cell} m");
                let bricks = super::voxelise(&shared, origin, cell, Some(&scheduler)).unwrap();
                assert!(bricks == voxelise(&alone, origin, cell), "along axis {axis} at {cell} m");
            }
        }
    }

    #[test]
    fn extra_brick_sizes_keep_the_original_cut_and_round_trip() {
        let mesh = Arc::new(bush(4_000));
        let plain = cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap();
        let build = |bricks| {
            let options = CookOptions { bricks, ..Default::default() };
            far(&mesh, plain.clone(), Arc::new(|_, _| true), &options, &SerialJobs).unwrap()
        };
        let sizes = |mesh: &NaniteMesh| {
            let mut cells: Vec<_> = mesh.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0)
                .map(|c| c.self_error).collect();
            cells.sort_by(f32::total_cmp);
            cells.dedup();
            cells
        };
        let original = sizes(&build(Default::default()));
        assert!(original.len() >= 2);
        let fine_mm = (original[0] * 600.0) as u16;
        let refined = build(crate::BrickOptions { gaps: 1, fine_mm, offsets: true });
        let mut expected = original.clone();
        expected.insert(1, (original[0] * original[1]).sqrt());
        expected.insert(0, f32::from(fine_mm) * 0.001);
        assert_eq!(sizes(&refined), expected);
        let mut file = vec![];
        refined.write(&mut file).unwrap();
        assert_eq!(NaniteMesh::read(&file).unwrap().clusters, refined.clusters);
    }

    #[test]
    fn far_levels_of_a_bush_become_bricks() {
        let source = bush(20_000);
        let plain = cook(&source, &CookOptions::default(), &SerialJobs).unwrap();
        let mesh = far(&Arc::new(source), plain.clone(), Arc::new(|_, _| true), &CookOptions::default(), &SerialJobs).unwrap();
        let mut file = vec![];
        mesh.write(&mut file).unwrap();
        assert_eq!(NaniteMesh::read(&file).unwrap().clusters, mesh.clusters);

        let finest = mesh.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0).map(|c| c.self_error);
        let finest = finest.fold(f32::MAX, f32::min);
        let scale = 1_000.0;
        for away in [2.0, 5.0, 10.0, 20.0, 40.0, 80.0, 160.0, 1_000.0] {
            let (camera, near) = (Vec3::X * away, 0.1);
            let cut = mesh.cut(camera, near, scale, &|_| true);
            let bricks = cut.iter().filter(|c| mesh.clusters[**c as usize].layout_bits & CLUSTER_BRICKS != 0).count();
            assert!(!cut.is_empty() && (bricks == 0 || bricks == cut.len()), "{away} m: {bricks} of {}", cut.len());
            let before = plain.cut(camera, near, scale, &|_| true).len();
            println!("{away} m: {before} clusters before, {} now, {bricks} of them bricks", cut.len());
            if bricks == 0 {
                assert_eq!(before, cut.len());
            }
            // Coarser stand-ins cover what is not in memory.
            assert!(!mesh.cut(camera, near, scale, &|page| page == 0).is_empty());
        }
        assert!(finest < 0.1, "{finest}");
    }

    /// Bricks lean as the triangles they stand for: each as a whole, more the higher it is, and those of a trunk all alike.
    #[test]
    fn bricks_of_a_tree_lean_in_the_wind() {
        let source = Arc::new(bush(12_000));
        let [still, tree] = [None, Some(crate::PlantKind::Tree.into())].map(|plant| {
            let options = CookOptions { plant, last_bricks: true, ..CookOptions::default() };
            let plain = cook(&source, &options, &SerialJobs).unwrap();
            far(&source, plain, Arc::new(|_, _| true), &options, &SerialJobs).unwrap()
        });
        let bricks = |mesh: &NaniteMesh| -> Vec<(u32, GpuClusterHeader)> {
            (0u32..).zip(mesh.clusters.iter().copied()).filter(|(_, c)| c.layout_bits & CLUSTER_BRICKS != 0).collect()
        };
        assert!(bricks(&still).iter().all(|(_, c)| c.layout_bits & CLUSTER_SWAYS == 0));
        assert_eq!(bricks(&still).len(), bricks(&tree).len());
        let (low, high) = (tree.header.bounds_min[1], tree.header.bounds_max[1]);
        let stem_of = |id: u32, c: &GpuClusterHeader| {
            let cluster = ClusterReader::new(tree.cluster_words(id), c).unwrap();
            (0..cluster.vertex_count()).map(|v| read_sway_word(cluster.sway(v).unwrap()).stem).max().unwrap()
        };
        let top = (0u32..).zip(&tree.clusters).filter(|(_, c)| c.self_error <= 0.0).map(|(id, c)| stem_of(id, c)).max().unwrap() as f32;
        assert!(top > 50.0, "{top}");
        let mut branches = 0;
        for (id, header) in bricks(&tree) {
            // The culling makes room for the wind by these.
            assert_eq!(header.layout_bits & tree.header.flags, tree.header.flags);
            let cluster = ClusterReader::new(tree.cluster_words(id), &header).unwrap();
            for vertices in (0..cluster.vertex_count()).collect::<Vec<_>>().chunks(LOOKS) {
                let word = cluster.sway(vertices[0]).unwrap();
                assert!(vertices.iter().all(|v| cluster.sway(*v) == Some(word)), "a brick moves as a whole");
                let SwayWord { stem, branch, leaf, .. } = read_sway_word(word);
                let up = (cluster.position(vertices[0]).y - low) / (high - low);
                // The middle of a brick is up to four cells from its corners.
                let room = 4.0 * header.self_error / (high - low);
                let [least, most] = [up - room, up + room].map(|up| up.clamp(0.0, 1.0).powi(2) * top);
                assert!((least - 3.0..most + 3.0).contains(&(stem as f32)), "{stem} at {up}, cells of {} m", header.self_error);
                assert_eq!(leaf, 0);
                branches += u32::from(branch > 0);
            }
        }
        assert!(branches > 0, "branches swing too");
    }

    /// Close by nothing changes, and from far away a few bricks are left.
    #[test]
    fn a_small_plant_ends_in_a_few_bricks() {
        let source = Arc::new(bush(5_000));
        let plain = cook(&source, &CookOptions::default(), &SerialJobs).unwrap();
        let [before, now] = [false, true].map(|last_bricks| {
            let options = CookOptions { last_bricks, ..CookOptions::default() };
            let mesh = far(&source, plain.clone(), Arc::new(|_, _| true), &options, &SerialJobs).unwrap();
            let mut file = vec![];
            mesh.write(&mut file).unwrap();
            assert_eq!(NaniteMesh::read(&file).unwrap().clusters, mesh.clusters);
            mesh
        });
        let triangles = |mesh: &NaniteMesh, error: f32| {
            let cut = mesh.cut_ortho(1.0 / error, &|_| true);
            assert!(!cut.is_empty(), "nothing is left at an error of {error} m");
            cut.iter().map(|c| u32::from(mesh.clusters[*c as usize].counts[1])).sum::<u32>()
        };
        let roots = before.clusters.iter().filter(|c| c.parent_error == ROOT_ERROR);
        let first = roots.map(|c| c.self_error).fold(0.0, f32::max);
        assert!(before.clusters.iter().any(|c| c.layout_bits & CLUSTER_BRICKS != 0), "a bush this small has bricks");
        let mut last = u32::MAX;
        for step in -12..=16 {
            let error = first * (step as f32 / 4.0).exp2();
            let counts = [&before, &now].map(|mesh| triangles(mesh, error));
            println!("{error:.4} m: {counts:?} triangles");
            assert!(counts[1] <= last, "{counts:?} at {error} m, {last} before");
            assert!(step > 3 || counts[0] == counts[1], "{counts:?} at {error} m");
            last = counts[1];
        }
        let end = triangles(&before, first * 16.0);
        assert!(last * 4 <= end, "{last} triangles are left of {end}");
    }

    /// A twist of long thin strips, like a basket or a net.
    fn tangle(strips: u32) -> TriMesh {
        let mut random = Random(12);
        let mut mesh = bush(0);
        for _ in 0..strips {
            let from = random.vector().normalize_or(Vec3::Y) * 0.8;
            let along = from.cross(random.vector()).normalize_or(Vec3::X) * 0.05;
            let across = from.normalize().cross(along) * 0.03;
            let first = mesh.positions.len() as u32;
            for step in 0..=8 {
                let middle = (from + along * step as f32).normalize() * 0.8;
                mesh.positions.extend([middle - across, middle + across]);
                mesh.normals.extend([middle.normalize(); 2]);
                mesh.uvs.extend([Vec2::new(step as f32, 0.0), Vec2::new(step as f32, 1.0)]);
            }
            for at in (0..8).map(|step| first + step * 2) {
                mesh.indices.extend([[at, at + 1, at + 2], [at + 2, at + 1, at + 3]]);
                mesh.triangle_slots.extend([0, 0]);
            }
        }
        mesh
    }

    /// A sample is at most half a cell away, a little more at the tips, and a sliver doesn't take more than it needs.
    #[test]
    fn samples_lie_evenly_on_a_triangle() {
        let mut random = Random(21);
        for number in 0..2_000 {
            let size = [1.0, 3.0, 10.0, 30.0][number % 4];
            let [a, b, mut c] = [(); 3].map(|_| random.vector() * size);
            if number % 3 == 0 {
                c = a.lerp(b, random.unit()) + random.vector() * 0.1;
            }
            let samples = Samples::of([a, b, c], 1.0);
            let all: Vec<_> = samples.each().collect();
            let place = |[u, v, w]: [f32; 3]| a * u + b * v + c * w;
            let share: f32 = all.iter().map(|(_, share)| share).sum();
            let middle: Vec3 = all.iter().map(|(weights, share)| place(*weights) * *share).sum();
            assert!((share - 1.0).abs() < 1e-3, "{share} of the area");
            assert!(middle.distance((a + b + c) / 3.0) < 0.1, "their middle is off");
            assert!(all.iter().all(|(weights, _)| weights.iter().all(|weight| *weight >= -1e-5)));
            assert!(all.len() as u32 <= samples.count());
            let (area, longest) = ((b - a).cross(c - a).length() * 0.5, a.distance(b).max(b.distance(c)).max(c.distance(a)));
            assert!(all.len() as f32 <= area * 4.0 + longest * 8.0 + 4.0, "{} for {area} and {longest}", all.len());
            for _ in 0..20 {
                let (mut u, mut v) = (random.unit(), random.unit());
                if u + v > 1.0 {
                    (u, v) = (1.0 - u, 1.0 - v);
                }
                let at = place([1.0 - u - v, u, v]);
                let away = all.iter().map(|(weights, _)| place(*weights).distance(at)).fold(f32::MAX, f32::min);
                let from_tip = [a, b, c].map(|corner| corner.distance(at)).into_iter().fold(f32::MAX, f32::min);
                assert!(away < if from_tip < 0.5 { 0.75 } else { 0.55 }, "{away} cells to the next sample, {from_tip} to the tip");
            }
        }
    }

    /// The same levels are used as if all of them had been made first, and the finest of those isn't made at all.
    #[test]
    fn no_level_is_made_that_is_not_worth_it() {
        let quad = |size: f32| TriMesh {
            positions: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| Vec3::new(x, y, 0.0) * size).to_vec(),
            normals: vec![Vec3::Z; 4],
            uvs: vec![Vec2::ZERO; 4],
            indices: vec![[0, 1, 2], [0, 2, 3]],
            triangle_slots: vec![0, 0],
            ..bush(0)
        };
        let shapes =
            [("quad", quad(1.0)), ("small bush", bush(600)), ("bush", bush(5_000)), ("large bush", bush(30_000)), ("tangle", tangle(1_500))];
        for (name, mesh) in shapes {
            let cooked = cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap();
            let (lo, hi) = (Vec3::from(cooked.header.bounds_min), Vec3::from(cooked.header.bounds_max));
            let source = source_of(&mesh, |_, _| true);
            let start = std::time::Instant::now();
            let made = sizes(&mesh, &source.solid, &cooked);
            let looked = start.elapsed();
            let found = levels(&source, &cooked, &made, false, None).unwrap();
            let after = start.elapsed();
            let finest = cooked.clusters.iter().filter(|c| c.self_error <= 0.0).count();
            let (mut wanted, mut cell, mut tried) = (0.0, (hi - lo).max_element() / 4.0, 0);
            loop {
                let count = voxelise(&source, lo, cell).len().div_ceil(BRICKS);
                let cut = cooked.clusters.iter().filter(|c| c.self_error <= cell && cell < c.parent_error).count();
                if count > finest {
                    break;
                }
                if count as f32 <= cut as f32 * WORTH {
                    wanted = cell;
                }
                (cell, tried) = (cell * 0.5, tried + 1);
            }
            println!(
                "{name}: {} triangles, {} levels made of {}, {} used, {looked:?} to look and {after:?} in all, {:?} with the rest",
                mesh.indices.len(),
                made.len(),
                tried + 1,
                found.len(),
                start.elapsed() - after,
            );
            assert_eq!(found.last().map_or(0.0, |level| level.cell), wanted, "{name}");
            // The rough look may let one through that the full count then turns down.
            assert!(made.len() <= tried + 1, "{name}: {} made and {tried} could be worth it", made.len());
        }
    }

    fn parts_of(mesh: &TriMesh) -> Parts {
        Parts::of(mesh, &vec![1.0; mesh.indices.len()])
    }

    /// Pixels as large as a cell that have something in them, seen along Z after a turn: those whose middle a triangle
    /// covers, and those that `brick.wgsl` fills for the cells.
    fn covered_pixels(mesh: &TriMesh, bricks: &[Brick], cell: f32, turn: Quat) -> [usize; 2] {
        pictures(mesh, bricks, cell, turn, Vec2::ZERO).1.map(|pixels| pixels.iter().filter(|seen| **seen).count())
    }

    /// The pixels themselves, row after row, and how many a row has, with everything moved by a part of a pixel.
    fn pictures(mesh: &TriMesh, bricks: &[Brick], cell: f32, turn: Quat, shift: Vec2) -> (usize, [Vec<bool>; 2]) {
        let side = (2.6 / cell) as i32;
        let mut seen = [(); 2].map(|_| Picture::new(side));
        let on_screen = |at: Vec3| ((turn * at).truncate() + 1.3) / cell + shift;
        for face in &mesh.indices {
            seen[0].triangle(face.map(|v| on_screen(mesh.positions[v as usize])), |_| true);
        }
        for brick in bricks {
            for (index, side) in brick.full.each() {
                let at = on_screen((cell_at(brick.at, index).as_vec3() + 0.5) * cell - 1.1);
                seen[1].fill(at - CELL_GROWTH * 0.5 * side, at + CELL_GROWTH * 0.5 * side);
            }
        }
        (side as usize, seen.map(|picture| picture.pixels()))
    }

    /// How much the cells hide of what the mesh does, seen from some sides, in pixels far smaller than a cell. Few pixels as large as
    /// a cell would meet a needle or a twig.
    fn share_hidden(mesh: &TriMesh, bricks: &[Brick], cell: f32, turns: &[Quat], covers: impl Fn(Vec2) -> bool) -> f32 {
        let mut sums = [0; 2];
        for turn in turns {
            let on_screen = |at: Vec3| ((*turn * at).truncate() + 1.3) * 400.0;
            let mut seen = [(); 2].map(|_| Picture::new(1_040));
            for face in &mesh.indices {
                let uv = face.map(|v| mesh.uvs[v as usize]);
                seen[0].triangle(face.map(|v| on_screen(mesh.positions[v as usize])), |weights| covers(uv_at(uv, weights)));
            }
            for (at, side) in bricks.iter().flat_map(|brick| brick.full.each().map(|(index, side)| (cell_at(brick.at, index), side))) {
                let (at, reach) = (on_screen((at.as_vec3() + 0.5) * cell - 1.1), cell * CELL_GROWTH * 200.0 * side);
                seen[1].fill(at - reach, at + reach);
            }
            sums.iter_mut().zip(&seen).for_each(|(sum, seen)| *sum += seen.count());
        }
        sums[1] as f32 / sums[0] as f32
    }

    /// From a few leaves to a thick crown, near and far, from every side.
    #[test]
    fn full_cells_cover_what_the_leaves_cover() {
        let mut random = Random(9);
        let turns = [(); 4].map(|_| Quat::from_rotation_arc(Vec3::Z, random.vector().normalize_or(Vec3::Y)));
        let (mut sum, mut tries) = (0.0, 0.0);
        for (leaves, cell) in
            [1_500, 5_000, 20_000].iter().flat_map(|leaves| [0.02, 0.04, 0.08].map(|cell| (*leaves, cell)))
        {
            let source = bush(leaves);
            let bricks = voxelise(&source_of(&source, |_, _| true), Vec3::splat(-1.1), cell);
            let counts = turns.map(|turn| covered_pixels(&source, &bricks, cell, turn));
            let [wanted, got] = [0, 1].map(|which| counts.iter().map(|count| count[which]).sum::<usize>() as f32);
            println!("{leaves} leaves in cells of {cell} m: {:.3} of the pixels", got / wanted);
            assert!((0.92..1.08).contains(&(got / wanted)), "{} for {leaves} leaves at {cell} m", got / wanted);
            (sum, tries) = (sum + got / wanted, tries + 1.0);
        }
        println!("mean {:.3}", sum / tries);
        assert!((0.97..1.03).contains(&(sum / tries)));
    }

    /// Needles close to each other on their twigs hide much less than as many that are spread by chance.
    #[test]
    fn needles_on_twigs_are_no_thicker_as_cells() {
        let mut random = Random(4);
        let mut mesh = bush(0);
        for _ in 0..700 {
            let from = random.vector().normalize_or(Vec3::Y) * (0.3 + random.unit() * 0.6);
            let along = random.vector().normalize_or(Vec3::Y);
            for needle in 0..60 {
                let out = random.vector().normalize_or(Vec3::Y);
                let (at, wide) = (from + along * needle as f32 * 0.003, out.any_orthonormal_vector() * 0.0015);
                let first = mesh.positions.len() as u32;
                mesh.positions.extend([at - wide, at + wide, at + out * 0.03]);
                mesh.normals.extend([out.cross(wide).normalize_or(Vec3::Y); 3]);
                mesh.uvs.extend([Vec2::ZERO; 3]);
                mesh.indices.push([first, first + 1, first + 2]);
                mesh.triangle_slots.push(0);
            }
        }
        let source = source_of(&mesh, |_, _| true);
        let turns = [(); 3].map(|_| Quat::from_rotation_arc(Vec3::Z, random.vector().normalize_or(Vec3::Y)));
        let mut all = 0.0;
        for cell in [0.02, 0.04, 0.08] {
            let bricks = voxelise(&source, Vec3::splat(-1.1), cell);
            let share = share_hidden(&mesh, &bricks, cell, &turns, |_| true);
            println!("twigs in cells of {cell} m: {share:.3} of the pixels");
            // With large cells there are few of them, and each side looks a little different.
            assert!((0.9..1.1).contains(&share), "{share} at {cell} m");
            all += share / 3.0;
        }
        assert!((0.95..1.05).contains(&all), "{all} on average");
    }

    /// A twig much thinner than a cell stays one line. As every third cell of it in its whole size it was a row of dots.
    #[test]
    fn a_thin_twig_has_no_gaps() {
        let mut random = Random(14);
        let cell = 0.08;
        for radius in [0.2f32, 0.3, 0.45] {
            let (mut hidden, mut gaps, mut longest) = (0.0, 0, 0);
            for _ in 0..12 {
                let turn = Quat::from_rotation_arc(Vec3::Y, random.vector().normalize_or(Vec3::Y));
                let mesh = trunk(turn, |_| radius * cell);
                let bricks = voxelise(&source_of(&mesh, |_, _| true), Vec3::splat(-1.1), cell);
                hidden += share_hidden(&mesh, &bricks, cell, &[turn.inverse()], |_| true) / 12.0;
                // Along the twig, whether each piece as long as a cell has one that is full.
                let mut there = [false; 20];
                for at in bricks.iter().flat_map(|brick| brick.full.each().map(|(index, _)| cell_at(brick.at, index))) {
                    let along = (turn.inverse() * ((at.as_vec3() + 0.5) * cell - 1.1)).y;
                    let piece = ((along + 0.8) / cell).floor();
                    if (0.0..20.0).contains(&piece) {
                        there[piece as usize] = true;
                    }
                }
                gaps += there.iter().filter(|full| !**full).count();
                longest = longest.max(there.split(|full| *full).map(<[bool]>::len).max().unwrap());
            }
            println!("a twig with a radius of {radius} cells: {hidden:.3} of the pixels, {gaps} gaps in 240 pieces, {longest} at most in a row");
            assert!((0.8..1.2).contains(&hidden), "{hidden} at {radius}");
            // A line across the grid may go through two corners in one piece and through none in the next.
            assert!(gaps < 24 && longest <= 1, "{gaps} gaps, {longest} in a row at {radius}");
        }
    }

    /// Broad leaves whose cards are half empty. Each cell that such a card goes through was a whole one, and a crown got lumps.
    #[test]
    fn cards_with_holes_grow_no_lumps() {
        let mut random = Random(17);
        let mut source = bush(400);
        // Leaves of 0.45 x 0.27 m, several cells long, with an empty stripe beside each full one.
        for corners in source.positions.chunks_mut(4) {
            let middle = corners.iter().sum::<Vec3>() / 4.0;
            corners.iter_mut().for_each(|at| *at = middle * 0.75 + (*at - middle) * 7.5);
        }
        let covers = |uv: Vec2| (uv.x * 8.0).fract() < 0.5;
        let turns = [(); 4].map(|_| Quat::from_rotation_arc(Vec3::Z, random.vector().normalize_or(Vec3::Y)));
        for cell in [0.03, 0.06] {
            let bricks = voxelise(&source_of(&source, move |_, uv| covers(uv)), Vec3::splat(-1.1), cell);
            let share = share_hidden(&source, &bricks, cell, &turns, covers);
            println!("cards that are half empty in cells of {cell} m: {share:.3} of the pixels");
            assert!((0.88..1.12).contains(&share), "{share} at {cell} m");
        }
    }

    /// A trunk or a wall, whatever way it lies in the grid.
    #[test]
    fn a_wall_of_cells_has_no_holes() {
        let mut random = Random(3);
        for _ in 0..12 {
            let turn = Quat::from_rotation_arc(Vec3::Z, random.vector().normalize_or(Vec3::Y));
            let corners =
                [(-0.7, -0.7), (0.7, -0.7), (0.7, 0.7), (-0.7, 0.7)].map(|(x, y)| turn * Vec3::new(x, y, 0.0));
            let wall = TriMesh {
                positions: corners.to_vec(),
                normals: vec![turn * Vec3::Z; 4],
                uvs: vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y],
                indices: vec![[0, 1, 2], [0, 2, 3]],
                triangle_slots: vec![0, 0],
                ..bush(0)
            };
            let bricks = voxelise(&source_of(&wall, |_, _| true), Vec3::splat(-1.1), 0.04);
            let [wanted, got] = covered_pixels(&wall, &bricks, 0.04, turn.inverse());
            println!("{got} pixels for {wanted}");
            assert!((0.98..1.15).contains(&(got as f32 / wanted as f32)), "{got} for {wanted}");
        }
    }

    /// The side of a round trunk of 20 corners through the middle, open at its ends as the parts of trees often are.
    fn trunk(turn: Quat, radius: impl Fn(f32) -> f32) -> TriMesh {
        let mut mesh = bush(0);
        // 20 rings of quads.
        for (ring, at) in (0..=20).flat_map(|ring| (0..20).map(move |at| (ring, at))) {
            let normal = Quat::from_rotation_y(at as f32 * std::f32::consts::TAU / 20.0) * Vec3::X;
            let along = ring as f32 * 0.08 - 0.8;
            mesh.positions.push(turn * (normal * radius(along) + Vec3::Y * along));
            mesh.normals.push(turn * normal);
            mesh.uvs.push(Vec2::new(at as f32, along));
        }
        for (ring, at) in (0..20).flat_map(|ring| (0..20).map(move |at| (ring * 20, at))) {
            let [a, b] = [ring + at, ring + (at + 1) % 20];
            mesh.indices.extend([[a, a + 20, b], [b, a + 20, b + 20]]);
            mesh.triangle_slots.extend([0, 0]);
        }
        mesh
    }

    #[test]
    fn a_trunk_of_cells_is_as_thick_as_it_was_and_whole() {
        let mut random = Random(4);
        let cell = 0.04;
        let mut wrong = vec![];
        for radius in [0.4f32, 0.7, 1.0, 1.5, 2.5, 4.0, 8.0] {
            let mut sums = [0; 4];
            for _ in 0..12 {
                let turn = Quat::from_rotation_arc(Vec3::Y, random.vector().normalize_or(Vec3::Y));
                let mesh = trunk(turn, |_| radius * cell);
                let bricks = voxelise(&source_of(&mesh, |_, _| true), Vec3::splat(-1.1), cell);
                // Seen from the side. With its middle always at the same place in a pixel, its width would jump by whole pixels.
                let shift = Vec2::new(random.unit(), random.unit());
                let (row, [wanted, got]) = pictures(&mesh, &bricks, cell, turn.inverse(), shift);
                // Without the ends, where cells reach a little further.
                let rows = (0.6 / cell) as usize..(2.0 / cell) as usize;
                for at in rows.start * row..rows.end * row {
                    let inside = [at, at - 1, at + 1, at - row, at + row].iter().all(|at| wanted[*at]);
                    let count = [wanted[at], got[at], inside, inside && !got[at]];
                    sums.iter_mut().zip(count).for_each(|(sum, more)| *sum += usize::from(more));
                }
            }
            let [wanted, got, inside, holes] = sums;
            let thick = got as f32 / wanted as f32;
            let more = (thick - 1.0) * 2.0 * radius;
            println!(
                "radius {radius} cells: {thick:.3} of the pixels, {more:.2} cells too thick, {holes} holes in {inside}"
            );
            // Thinner than a cell it has gaps, which the antialiasing makes a fainter trunk of.
            let least = if radius < 0.5 { 0.7 } else { 0.9 };
            if holes * 200 > inside || thick < least || more > 0.4 {
                wrong.push(radius);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// As the firs of Poly Haven have it: the trunk gets thinner, and its foot and a mound of earth are one piece.
    #[test]
    fn a_trunk_on_a_mound_stays_whole() {
        let mut random = Random(6);
        let radius = |along: f32| if along < -0.7 { 0.5 } else { 0.1 - 0.05 * (along + 0.7) };
        for cell in [0.01, 0.02, 0.03, 0.05, 0.07] {
            let (mut wanted, mut got) = (0, 0);
            for _ in 0..8 {
                let turn = Quat::from_rotation_arc(Vec3::Y, random.vector().normalize_or(Vec3::Y));
                let mesh = trunk(turn, radius);
                let parts = parts_of(&mesh);
                assert!(parts.has_inside.iter().all(|has| *has));
                let bricks = voxelise(&source_of(&mesh, |_, _| true), Vec3::splat(-1.1), cell);
                let shift = Vec2::new(random.unit(), random.unit());
                let (row, seen) = pictures(&mesh, &bricks, cell, turn.inverse(), shift);
                // Without the ends, where cells reach a little further. The lower one is in the ground.
                let (first, last) = ((0.5 / cell) as usize + 1, (2.1 / cell) as usize);
                let rows = |which: usize| {
                    let rows = seen[which].chunks(row).take(last).skip(first);
                    rows.map(|row| row.iter().filter(|seen| **seen).count())
                };
                wanted += rows(0).sum::<usize>();
                got += rows(1).sum::<usize>();
                let empty = rows(0).zip(rows(1)).filter(|(wanted, got)| *wanted > 0 && *got == 0).count();
                // At its top it is 0.05 m wide, and what is thinner than a cell can't fill every row.
                let most = if cell > 0.05 { row / 5 } else { 1 };
                assert!(empty <= most, "{empty} of {row} rows are empty at {cell} m");
            }
            println!("{:.3} of the pixels at {cell} m", got as f32 / wanted as f32);
            let share = got as f32 / wanted as f32;
            assert!((0.9..1.15).contains(&share), "{share} at {cell} m");
        }
        assert!(parts_of(&bush(50)).has_inside.iter().all(|has| !has));
    }

    /// Bark under needles must not take their colour away.
    #[test]
    fn each_material_gets_its_share_of_the_bricks() {
        let mut source = bush(20_000);
        source.slots.push(MaterialSlot { name: "Bark".into(), raster: RasterClass::Opaque });
        // Three of ten leaves, each made of two triangles.
        let slots = source.triangle_slots.iter_mut().enumerate();
        slots.for_each(|(at, slot)| *slot = u8::from(at / 2 % 10 < 3));
        for cell in [0.01, 0.04] {
            let bricks = voxelise(&source_of(&source, |_, _| true), Vec3::splat(-1.1), cell);
            let cells = |slot: u8| bricks.iter().filter(|b| b.slot == slot).map(|b| b.full.area()).sum::<f32>();
            let share = cells(1) / (cells(0) + cells(1));
            println!("{share} of the cells are bark at {cell} m");
            assert!((0.27..0.33).contains(&share));

            // The same if each cell of a brick has its own.
            let whole = vec![1.0; source.indices.len()];
            let mixed = Source::of(Arc::new(source.clone()), Arc::new(|_, _| true), whole, true, None).unwrap();
            let bricks = voxelise(&Arc::new(mixed), Vec3::splat(-1.1), cell);
            let bark = |b: &Brick| b.look_slots.iter().filter(|slot| **slot == 1).count() as u32;
            let sum =
                |of: &dyn Fn(&Brick) -> u32| bricks.iter().map(|b| b.full.area() * of(b) as f32).sum::<f32>();
            let share = sum(&bark) / sum(&|_| LOOKS as u32);
            let both = bricks.iter().filter(|b| (1..LOOKS as u32).contains(&bark(b))).count();
            println!("{share} of the mixed cells are bark, and {both} of {} bricks have both", bricks.len());
            assert!((0.27..0.33).contains(&share));
            // With cells so large that a brick holds many leaves.
            assert!(cell < 0.04 || both * 2 > bricks.len());
        }
    }

    /// A crown of leaves that face every way reflects as much from each side, and has the colours of its leaves in their
    /// shares.
    #[test]
    fn bricks_look_like_their_leaves_on_average() {
        let mut source = bush(20_000);
        // Every fourth leaf is red, the others are green.
        let color = |leaf: usize| if leaf.is_multiple_of(4) { [200, 0, 0, 255] } else { [0, 200, 0, 255] };
        source.colors = Some((0..source.positions.len()).map(|vertex| color(vertex / 4)).collect());
        for cell in [0.005, 0.02, 0.04] {
            let bricks = voxelise(&source_of(&source, |_, _| true), Vec3::splat(-1.1), cell);
            let mean = |of: &dyn Fn(&Look) -> f32| {
                let sum = bricks.iter().map(|b| b.looks.iter().map(of).sum::<f32>() * b.sum.area).sum::<f32>();
                sum / LOOKS as f32 / bricks.iter().map(|b| b.sum.area).sum::<f32>()
            };
            for light in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ONE.normalize()] {
                let lit = mean(&|look| look.normal.dot(light).abs());
                assert!((0.47..0.53).contains(&lit), "{lit} from {light} at {cell} m");
            }
            let red = mean(&|look| f32::from(u8::from(look.color[0] > 100)));
            assert!((0.22..0.28).contains(&red), "{red} at {cell} m");
        }
    }

    #[test]
    fn a_full_cell_has_the_size_of_its_octant() {
        // Cells 0, 3 and 63, in the first, the second and the last octant.
        let full = Full { cells: 1 | 1 << 3 | 1 << 63, sides: 0x7 | 0x3 << 4 | 0xf << 28 };
        assert_eq!(full.each().collect::<Vec<_>>(), [(0, 0.5), (3, 0.25), (63, 1.0)]);
        assert_eq!(full.area(), 0.25 + 0.0625 + 1.0);
        for index in 0..64 {
            let at = cell_at(IVec3::ZERO, index) / 2;
            assert_eq!(octant(index) as i32, at.x + at.y * 2 + at.z * 4);
        }
    }

    #[test]
    fn a_mask_has_the_holes_of_its_picture() {
        // 10 x 7 texels, with holes where x + y is odd.
        let alpha = |x: u32, y: u32| if (x + y).is_multiple_of(2) { 200 } else { 100 };
        let rgba: Vec<u8> = (0..70).flat_map(|i| [255, 255, 255, alpha(i % 10, i / 10)]).collect();
        let mut holes = Holes::default();
        holes.cut(2, &rgba, [10, 7], 0.5, Vec2::splat(2.0));
        holes.cut(3, &rgba[..100], [10, 7], 0.5, Vec2::ONE);
        for (x, y) in (0..7).flat_map(|y| (0..10).map(move |x| (x, y))) {
            let uv = Vec2::new((x as f32 + 0.5) / 10.0, (y as f32 + 0.5) / 7.0);
            for turn in [Vec2::ZERO, Vec2::new(-1.0, 3.0)] {
                assert_eq!(holes.covers(2, (uv + turn) * 0.5), alpha(x, y) == 200, "{x}, {y}");
            }
            assert!(holes.covers(0, uv) && holes.covers(3, uv) && holes.covers(9, uv));
        }
        // Rounds to 1 and must not leave the picture.
        holes.covers(2, Vec2::splat(-1e-9));
    }

    /// How much the full cells cover, in faces of a cell.
    fn full(mesh: &TriMesh, cell: f32, covers: fn(u8, Vec2) -> bool) -> f32 {
        let bricks = voxelise(&source_of(mesh, covers), Vec3::splat(-1.1), cell);
        bricks.iter().map(|b| b.full.area()).sum()
    }

    #[test]
    fn holes_of_a_texture_fill_no_cells() {
        let source = bush(20_000);
        // Two thirds of each leaf are empty.
        let covers: fn(u8, Vec2) -> bool = |_, uv| uv.x < 1.0 / 3.0;
        for cell in [0.005, 0.04] {
            let part = full(&source, cell, covers) / full(&source, cell, |_, _| true);
            println!("a third of each leaf at {cell} m fills {part}");
            // The shader draws every cell larger by CELL_GROWTH. Cells with holes are made smaller for that, and those of a wall aren't.
            let least = 0.3 / (CELL_GROWTH * CELL_GROWTH);
            assert!((least..0.42).contains(&part), "{part} at {cell} m");
        }
        assert_eq!(full(&source, 0.04, |_, _| false), 0.0);
    }
}
