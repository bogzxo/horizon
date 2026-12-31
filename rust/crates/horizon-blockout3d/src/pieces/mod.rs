//! Pieces of things that break. A closed model is cut into them when it is cooked, never in the game.
//!
//! Points are strewn in the model, and each piece is what lies nearer to its own point than to any other. So the pieces fill
//! the model, and each has a convex cell that no other piece reaches into. What physics gets of a piece never leaves its
//! cell: that is why pieces that touch don't begin inside each other and throw each other apart.
//!
//! What is seen of a cut is rough. The whole space is bent a little before it is cut, so a face goes along with the face on
//! the other side of the crack.
//!
//! Equal input gives equal pieces to the last bit. Everything goes in the order of the points, by a seed.

mod cells;
mod hull;
mod masonry;
mod region;
#[cfg(test)]
mod region_tests;
mod repair;
mod rough;
mod support;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, PoisonError};

use glam::{Affine3A, DVec3, Mat3, Vec3};
use horizon_mesh3d::convex::{Plane, Volume};
use horizon_mesh3d::{MaterialSlot, TriMesh};

use crate::csg::{CsgError, Stock};
use cells::Cell;
pub use hull::Hull;
pub use masonry::{MASONRY_MAX, MASONRY_MIN, Masonry};
pub use region::{Carved, DEFAULT_SUPPORT_WIDTH, MasonrySkipped, Region, RegionShape, Removed, carve, carve_upright};
pub use repair::open_edges;

/// Nothing is cut into more.
pub const MOST_PIECES: usize = 256;
/// Name of the material slot that the faces of the cracks have.
pub const INTERIOR: &str = "interior";
/// Pieces with less than this share of a usual one are left out. Nobody sees them, and physics would only suffer.
const LEAST: f64 = 0.01;
/// The volume of the pieces may be this much off that of the whole.
const OFF: f64 = 0.01;

/// Runs so many jobs and returns when all have ended, in any order and on any threads. Without a job that didn't run, because
/// somebody has given up, there is no result.
pub type Run<'a> = dyn Fn(usize, Arc<dyn Fn(usize) + Send + Sync>) + 'a;

/// One job after the other on the caller's thread.
pub fn serial(count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
    (0..count).for_each(|at| job(at));
}

/// What each job gives, in their order.
fn each<T: Send + 'static>(run: &Run, count: usize, job: impl Fn(usize) -> T + Send + Sync + 'static) -> Result<Vec<T>, PiecesError> {
    let given: Arc<Vec<Mutex<Option<T>>>> = Arc::new((0..count).map(|_| Mutex::new(None)).collect());
    let into = given.clone();
    run(count, Arc::new(move |at| {
        let gives = job(at);
        *into[at].lock().unwrap_or_else(PoisonError::into_inner) = Some(gives);
    }));
    let take = |one: &Mutex<Option<T>>| one.lock().unwrap_or_else(PoisonError::into_inner).take();
    given.iter().map(take).collect::<Option<_>>().ok_or(PiecesError::Cancelled)
}

/// How something parts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Pattern {
    /// Into lumps with rough faces, such as stone.
    #[default]
    Lumps,
    /// Into long pieces along its longest side, with jagged ends, such as wood.
    Splinters,
    /// Into pieces with smooth faces. What is flat gets rings and rays, such as a pane.
    Shards,
    /// Into lumps of very different sizes with very rough faces, such as earth.
    Crumbs,
}

/// Where the cuts go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Spread {
    /// As the [`Pattern`] has it.
    #[default]
    Auto,
    /// Pieces of about the same size everywhere.
    Even,
    /// Small pieces around [`Cutting::center`], and larger ones further away.
    Point,
    /// Long pieces along the longest side.
    Grain,
    /// Flat pieces that lie on each other. In something that lies flat itself they stand side by side.
    Slabs,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cutting {
    /// About how many pieces. Hollow things and those with thin parts give some more.
    pub pieces: u32,
    /// Another number gives other pieces.
    pub seed: u32,
    pub pattern: Pattern,
    pub spread: Spread,
    /// For [`Spread::Point`], in the model's space.
    pub center: Vec3,
    /// Closes a model that isn't closed, and then gives what is only a sheet so many metres of thickness.
    pub repair: Option<f32>,
    /// How large the model stands in the world, by each axis. A pane that is a flat box pulled long has to break as the
    /// long pane that it is. A mirrored one breaks as the other one does.
    pub scale: Vec3,
}

impl Default for Cutting {
    fn default() -> Self {
        Self {
            pieces: 32,
            seed: 0,
            pattern: Pattern::Lumps,
            spread: Spread::Auto,
            center: Vec3::ZERO,
            repair: None,
            scale: Vec3::ONE,
        }
    }
}

/// Lengths, areas and volumes are those in the world, at the scale it was cut for. Everything else is in the model's space.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// Its slots are those of the model, and [`INTERIOR`] after them.
    pub mesh: TriMesh,
    /// What physics takes for it.
    pub hull: Hull,
    /// The middle of its volume.
    pub middle: Vec3,
    /// Cubic metres.
    pub volume: f32,
    /// Metres across, where it is longest.
    pub length: f32,
}

/// Two pieces that hold on to each other as long as the thing is whole.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bond {
    /// The first is the lower number.
    pub pieces: [u16; 2],
    /// Square metres in which they touch.
    pub area: f32,
    /// The middle of that.
    pub middle: Vec3,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pieces {
    pub pieces: Vec<Piece>,
    /// By their pieces.
    pub bonds: Vec<Bond>,
    /// Cubic metres of the whole.
    pub volume: f32,
}

/// Why something can't be cut. The words are for whoever made the model.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PiecesError {
    #[error("the model isn't closed: {0} open edges. Set `repair` to close it")]
    Open(usize),
    /// Every edge has two sides, and still there is no inside.
    #[error("the model has no inside: its faces point inward or intersect. Set `repair` to correct it")]
    Inverted,
    #[error("the model can't be repaired: {0} % of its surface can't be closed")]
    Unrepaired(i32),
    /// Closed and still not a body, such as a face that three others share an edge with.
    #[error("the model can't be repaired: some of its faces share an edge with more than one other")]
    Tangled,
    /// For whoever reads the models.
    #[error("the model is cooked. Use its source model to break it into pieces")]
    Cooked,
    #[error("models with bones can't be broken into pieces")]
    Bones,
    #[error("the model has no volume at this size")]
    Flat,
    #[error("the model has {0} materials. With the materials of the cracks it exceeds the limit of 256")]
    TooManySlots(usize),
    #[error("can't break the model: the pieces have {0} % of its volume")]
    Volume(i32),
    #[error("can't break the model: one of the pieces isn't closed")]
    Torn,
    #[error("can't break masonry rubble: the {:.2} x {:.2} x {:.2} m region with {:.3} x {:.3} x {:.3} m bricks exceeds the 4,096-brick limit. Increase the brick size or shrink the cut region", size.x, size.y, size.z, unit.x, unit.y, unit.z)]
    TooManyBricks { unit: Vec3, size: Vec3 },
    #[error("canceled")]
    Cancelled,
}

/// Cuts a model into pieces. The result doesn't depend on how `run` shares out the work.
pub fn cut(mesh: &TriMesh, cutting: &Cutting, run: &Run) -> Result<Pieces, PiecesError> {
    let scale = cutting.scale.abs();
    let done = cut_closed(mesh, cutting, scale, run);
    // A sheet is flat and open. Something squeezed to nothing is only flat, and a thickness doesn't help it.
    let done = match done {
        Err(PiecesError::Flat) if scale.is_finite() && scale.min_element() > 0.0 => match repair::open_edges(mesh) {
            0 => Err(PiecesError::Flat),
            open => Err(PiecesError::Open(open)),
        },
        other => other,
    };
    let Some(thick) = cutting.repair.filter(|_| matches!(done, Err(PiecesError::Open(_) | PiecesError::Inverted))) else {
        return done;
    };
    // At its real size, so that a thickness in metres is one.
    let mut real = mesh.clone();
    real.positions.iter_mut().for_each(|p| *p *= scale);
    real.normals.iter_mut().for_each(|n| *n = (*n / scale).try_normalize().unwrap_or(*n));
    let mended = repair::repair(&real, if thick.is_finite() { thick.max(1e-3) } else { 0.02 })?;
    let mended = cut_closed(&mended, &Cutting { center: cutting.center * scale, ..*cutting }, Vec3::ONE, run);
    let mut pieces = mended.map_err(|error| match error {
        PiecesError::Open(_) | PiecesError::Inverted => PiecesError::Tangled,
        other => other,
    })?;
    pieces.stretch(scale.recip());
    Ok(pieces)
}

fn cut_closed(mesh: &TriMesh, cutting: &Cutting, scale: Vec3, run: &Run) -> Result<Pieces, PiecesError> {
    if mesh.rig.is_some() || !mesh.influences.is_empty() {
        return Err(PiecesError::Bones);
    }
    if !(scale.is_finite() && scale.min_element() > 0.0) || mesh.is_empty() {
        return Err(PiecesError::Flat);
    }
    // Thinner than the grid on which it is cut.
    let places: Vec<DVec3> = mesh.positions.iter().map(|p| (*p * scale).as_dvec3()).collect();
    let (low, high) = places.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), p| (low.min(*p), high.max(*p)));
    if (high - low).min_element() <= 4.0 / crate::csg::GRID {
        return Err(PiecesError::Flat);
    }
    // At its real size, so that metres are metres.
    let stock = Stock::new(mesh, &Affine3A::from_mat3(Mat3::from_diagonal(scale))).map_err(|error| match error {
        CsgError::Flat { .. } => PiecesError::Flat,
        CsgError::TooManySlots { .. } => PiecesError::TooManySlots(mesh.slots.len()),
        _ => match open_edges(mesh) {
            0 => PiecesError::Inverted,
            open => PiecesError::Open(open),
        },
    })?;
    let slots = stock.slots();
    let (low, high) = stock.bounds();
    // On the grid like its pieces, which makes a sheet of a millimetre up to a tenth thinner or thicker.
    let whole = volume(places.iter().map(|at| crate::csg::snapped(*at)), &mesh.indices).0;
    // Inside out.
    if !(whole.is_finite() && whole > 0.0) {
        return Err(PiecesError::Inverted);
    }

    let wanted = cutting.pieces.clamp(2, MOST_PIECES as u32) as usize;
    let model = Arc::new(cells::Faces::new(places, mesh.indices.clone()));
    let strewn = cells::strew(&model, (low, high), wanted, cutting, scale, run)?;
    let look = rough::Look::new(cutting, &strewn);
    let all = strewn.cells((low, high), look.reach());
    // The cells have at most one side for each other cell, but a slot is a byte.
    let sides = all.iter().map(|cell| cell.body.sides.len()).max().unwrap_or(0);
    if slots + sides + 1 > 256 {
        return Err(PiecesError::TooManySlots(slots));
    }

    let usual = whole / strewn.len().max(1) as f64;
    let done = each(run, all.len(), move |at| {
        let cell = &all[at];
        // Where the rough cell can't be cut, a flat one can.
        let part = match stock.inside(&look.mesh(cell, true)) {
            Ok(part) => Ok(part),
            Err(_) => stock.inside(&look.mesh(cell, false)),
        };
        let parts = part.map_err(|_| PiecesError::Torn)?.map_or(Vec::new(), |part| apart(part, cell.clone(), slots));
        let with_hull = |part: Part| {
            let hull = if part.volume > usual * LEAST { hull::of(&part, slots) } else { None };
            (part, hull)
        };
        Ok(parts.into_iter().map(with_hull).collect::<Vec<_>>())
    })?;
    let mut cut = Vec::new();
    for (at, parts) in done.into_iter().enumerate() {
        cut.extend(parts?.into_iter().map(|(part, hull)| (at, part, hull)));
    }
    let parts: f64 = cut.iter().map(|(_, part, _)| part.volume).sum();
    if !((parts - whole).abs() <= OFF * whole) {
        return Err(PiecesError::Volume((parts / whole * 100.0).round() as i32));
    }
    let (cut, hulls): (Vec<_>, Vec<_>) =
        cut.into_iter().filter_map(|(at, part, hull)| Some(((at, part), hull?))).take(MOST_PIECES).unzip();
    let bonds = bonds(&cut, scale);
    let back = scale.recip();
    let pieces = cut.into_iter().zip(hulls).map(|((_, part), hull)| part.finish(hull, slots, back)).collect();
    Ok(Pieces { pieces, bonds, volume: whole as f32 })
}

impl Pieces {
    /// Brings what was cut at its real size into the space of the model.
    fn stretch(&mut self, by: Vec3) {
        for piece in &mut self.pieces {
            piece.mesh.positions.iter_mut().for_each(|p| *p *= by);
            piece.mesh.normals.iter_mut().for_each(|n| *n = (*n / by).try_normalize().unwrap_or(*n));
            piece.hull.points.iter_mut().for_each(|p| *p *= by);
            piece.middle *= by;
        }
        self.bonds.iter_mut().for_each(|bond| bond.middle *= by);
    }
}

/// Something that was cut out in one go, at its real size.
struct Part {
    mesh: TriMesh,
    cell: Cell,
    volume: f64,
    middle: DVec3,
    /// Where it meets other cells: the other one, the area, its middle, and the corners of the box around it.
    meets: Vec<Meeting>,
}

struct Meeting {
    cell: u32,
    area: f64,
    middle: DVec3,
    low: DVec3,
    high: DVec3,
}

impl Part {
    fn new(mesh: TriMesh, cell: Cell, slots: usize) -> Self {
        let (volume, middle) = volume(mesh.positions.iter().map(|p| p.as_dvec3()), &mesh.indices);
        let mut meets: Vec<Meeting> = Vec::new();
        for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
            let tag = usize::from(*slot).checked_sub(slots).and_then(|side| cell.tags.get(side)).copied();
            let Some(tag) = tag.filter(|tag| !Cell::is_rim(*tag)) else { continue };
            let [a, b, c] = corners.map(|corner| mesh.positions[corner as usize].as_dvec3());
            let area = (b - a).cross(c - a).length() * 0.5;
            let at = meets.iter().position(|one| one.cell == tag).unwrap_or_else(|| {
                let none = (DVec3::ZERO, DVec3::INFINITY, DVec3::NEG_INFINITY);
                meets.push(Meeting { cell: tag, area: 0.0, middle: none.0, low: none.1, high: none.2 });
                meets.len() - 1
            });
            let one = &mut meets[at];
            one.area += area;
            one.middle += (a + b + c) / 3.0 * area;
            (one.low, one.high) = (one.low.min(a).min(b).min(c), one.high.max(a).max(b).max(c));
        }
        meets.retain(|one| one.area > 0.0);
        meets.iter_mut().for_each(|one| one.middle /= one.area);
        Self { mesh, cell, volume, middle, meets }
    }

    /// Back to the model's space, with one slot for all cracks.
    fn finish(self, hull: Hull, slots: usize, back: Vec3) -> Piece {
        let mut mesh = self.mesh;
        mesh.slots.truncate(slots);
        mesh.slots.push(MaterialSlot::opaque(INTERIOR));
        mesh.triangle_slots.iter_mut().for_each(|slot| *slot = (*slot).min(slots as u8));
        mesh.positions.iter_mut().for_each(|p| *p *= back);
        mesh.normals.iter_mut().for_each(|n| *n = (*n / back).try_normalize().unwrap_or(*n));
        let length = hull.length();
        Piece {
            mesh,
            hull: hull.scaled(back),
            middle: self.middle.as_vec3() * back,
            volume: self.volume as f32,
            length: length as f32,
        }
    }
}

/// What hangs together is one part. A cell can reach through both walls of a pot, and then it holds two of them. Each gets a
/// cell of its own if a plane goes between them. If none does, as with two links of a chain, they stay one.
fn apart(mesh: TriMesh, cell: Cell, slots: usize) -> Vec<Part> {
    let lumps = lumps(&mesh);
    if lumps.len() < 2 {
        return vec![Part::new(mesh, cell, slots)];
    }
    let mut done = Vec::new();
    let mut open = vec![(lumps, cell)];
    while let Some((lumps, cell)) = open.pop() {
        match between(&mesh, &lumps) {
            Some((plane, below)) => {
                let (under, over): (Vec<_>, Vec<_>) = lumps.into_iter().zip(below).partition(|(_, below)| *below);
                let other = Plane { normal: -plane.normal, distance: -plane.distance };
                let lumps = |of: Vec<(Vec<u32>, bool)>| of.into_iter().map(|(lump, _)| lump).collect::<Vec<_>>();
                open.push((lumps(over), cell.with(other)));
                open.push((lumps(under), cell.with(plane)));
            }
            None => done.push(Part::new(part_of(&mesh, lumps.into_iter().flatten()), cell, slots)),
        }
    }
    done
}

/// The triangles of each lump, by the lowest of them.
fn lumps(mesh: &TriMesh) -> Vec<Vec<u32>> {
    // Corners in one place have a number each when their normals differ.
    let mut places = std::collections::HashMap::new();
    let mut over: Vec<u32> = Vec::new();
    let ids: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            *places.entry(p.to_array().map(f32::to_bits)).or_insert_with(|| {
                over.push(over.len() as u32);
                over.len() as u32 - 1
            })
        })
        .collect();
    fn top(over: &mut [u32], mut of: u32) -> u32 {
        while over[of as usize] != of {
            over[of as usize] = over[over[of as usize] as usize];
            of = over[of as usize];
        }
        of
    }
    for [a, b, c] in &mesh.indices {
        for (a, b) in [(a, b), (b, c)] {
            let (a, b) = (top(&mut over, ids[*a as usize]), top(&mut over, ids[*b as usize]));
            over[a.max(b) as usize] = a.min(b);
        }
    }
    let mut lumps: Vec<(u32, Vec<u32>)> = Vec::new();
    let mut known = std::collections::HashMap::new();
    for (at, [a, ..]) in mesh.indices.iter().enumerate() {
        let top = top(&mut over, ids[*a as usize]);
        let lump = *known.entry(top).or_insert_with(|| {
            lumps.push((top, Vec::new()));
            lumps.len() - 1
        });
        lumps[lump].1.push(at as u32);
    }
    lumps.into_iter().map(|(_, triangles)| triangles).collect()
}

/// A plane with some lumps on one side and the others on the other, and which are below it.
fn between(mesh: &TriMesh, lumps: &[Vec<u32>]) -> Option<(Plane, Vec<bool>)> {
    if lumps.len() < 2 {
        return None;
    }
    let mut best: Option<(f64, Plane, Vec<bool>)> = None;
    for direction in hull::directions() {
        let mut spans: Vec<(f64, f64, usize)> = lumps
            .iter()
            .enumerate()
            .map(|(at, lump)| {
                let corners = lump.iter().flat_map(|triangle| mesh.indices[*triangle as usize]);
                let along = corners.map(|corner| direction.dot(mesh.positions[corner as usize].as_dvec3()));
                let (low, high) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), d| (l.min(d), h.max(d)));
                (low, high, at)
            })
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut high = spans[0].1;
        for at in 1..spans.len() {
            let gap = spans[at].0 - high;
            if gap > 0.0 && best.as_ref().is_none_or(|(known, ..)| gap > *known) {
                let mut below = vec![false; lumps.len()];
                spans[..at].iter().for_each(|(.., lump)| below[*lump] = true);
                if let Some(plane) = Plane::new(direction, high + gap * 0.5) {
                    best = Some((gap, plane, below));
                }
            }
            high = high.max(spans[at].1);
        }
    }
    best.map(|(_, plane, below)| (plane, below))
}

/// A mesh of some of the triangles.
fn part_of(mesh: &TriMesh, triangles: impl Iterator<Item = u32>) -> TriMesh {
    let mut part = TriMesh { slots: mesh.slots.clone(), colors: mesh.colors.as_ref().map(|_| Vec::new()), ..TriMesh::default() };
    let mut places = vec![u32::MAX; mesh.positions.len()];
    for triangle in triangles {
        let corners = mesh.indices[triangle as usize].map(|corner| {
            let corner = corner as usize;
            if places[corner] == u32::MAX {
                places[corner] = part.positions.len() as u32;
                part.positions.push(mesh.positions[corner]);
                part.normals.push(mesh.normals[corner]);
                part.uvs.push(mesh.uvs[corner]);
                if let (Some(colors), Some(all)) = (&mut part.colors, &mesh.colors) {
                    colors.push(all[corner]);
                }
            }
            places[corner]
        });
        part.indices.push(corners);
        part.triangle_slots.push(mesh.triangle_slots[triangle as usize]);
    }
    part
}

fn volume(positions: impl Iterator<Item = DVec3>, indices: &[[u32; 3]]) -> (f64, DVec3) {
    let positions: Vec<DVec3> = positions.collect();
    let mut sum = Volume::from(positions.first().copied().unwrap_or_default());
    for corners in indices {
        sum.add(corners.map(|corner| positions[corner as usize]));
    }
    sum.finish()
}

/// Who holds on to whom.
fn bonds(parts: &[(usize, Part)], scale: Vec3) -> Vec<Bond> {
    let mut bonds = Vec::new();
    for (a, (cell, part)) in parts.iter().enumerate() {
        for (b, (other, beside)) in parts.iter().enumerate().skip(a + 1) {
            let here = part.meets.iter().find(|one| one.cell as usize == *other);
            let there = beside.meets.iter().find(|one| one.cell as usize == *cell);
            let Some((here, there)) = here.zip(there).filter(|_| cell != other) else { continue };
            // Of two that a cell holds only one may be there. A crack is rough, so its two sides are a little apart.
            let near = DVec3::splat(1e-3);
            if (here.low - near).cmpgt(there.high).any() || (there.low - near).cmpgt(here.high).any() {
                continue;
            }
            let less = if here.area <= there.area { here } else { there };
            let middle = less.middle.as_vec3() / scale;
            bonds.push(Bond { pieces: [a as u16, b as u16], area: less.area as f32, middle });
        }
    }
    bonds
}
