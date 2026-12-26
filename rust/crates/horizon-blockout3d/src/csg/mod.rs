//! Boolean operations between closed meshes, and blocks that are cut out of each other.
//!
//! The operation itself comes from [`boolmesh`], a Rust take on the Manifold library. Here is what goes in and
//! comes out: positions go in on the 2⁻¹⁴ m grid, so that faces that are meant to touch really do, and every
//! corner takes its normal, UV, colour and material slot along.

use std::collections::HashMap;
use std::ops::{Add, Mul};
use std::panic::{AssertUnwindSafe, catch_unwind};

use boolmesh::prelude::{Manifold, OpType, compute_boolean};
use glam::{Affine3A, DAffine3, DVec3, Mat3A, Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};

use crate::BlockSpec;
use crate::shape::{self, ShapeError};

/// Steps of the grid in a metre.
pub(crate) const GRID: f64 = 16_384.0;
/// A slot is a byte in a triangle.
const MOST_SLOTS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CsgOperation {
    Subtract,
    Union,
}

/// One child block that acts on its parent. Operands apply in the order they are given.
#[derive(Clone, Debug)]
pub struct CsgOperand {
    /// For messages.
    pub name: String,
    pub operation: CsgOperation,
    pub mesh: TriMesh,
    /// From the operand's space to the parent's.
    pub transform: Affine3A,
}

/// A block together with the blocks that act on it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlockTree {
    pub spec: BlockSpec,
    /// Name of the material slot its faces get, also the ones it leaves where it is cut out of another block.
    pub slot: String,
    /// In document order.
    pub parts: Vec<BlockPart>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlockPart {
    /// For messages.
    pub name: String,
    pub operation: CsgOperation,
    /// From the part's space to that of the block it acts on.
    pub transform: Affine3A,
    pub block: BlockTree,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CsgError {
    /// The last good mesh stays in use.
    #[error("{operand}: the result is not a closed surface")]
    NotClosed { operand: String },
    /// Also for a part that is itself put together of blocks which meet in a line only.
    #[error("{operand}: only a closed mesh that touches itself nowhere can be cut or joined")]
    Open { operand: String },
    #[error("{operand}: its scale or position leaves it no volume")]
    Flat { operand: String },
    #[error("{operand}: nothing is left after it is cut out")]
    NothingLeft { operand: String },
    #[error("{operand}: the result needs more than 256 materials")]
    TooManySlots { operand: String },
    #[error("{operand}: {source}")]
    Shape { operand: String, source: ShapeError },
}

impl BlockTree {
    /// A block that nothing acts on.
    pub fn new(spec: BlockSpec, slot: impl Into<String>) -> Self {
        Self { spec, slot: slot.into(), parts: vec![] }
    }

    /// Whether it makes the same mesh to a tenth of a millimetre. Another processor may work out the last digit of where a
    /// part is in another way.
    pub fn is_like(&self, other: &Self) -> bool {
        let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        let same_part = |(a, b): (&BlockPart, &BlockPart)| {
            a.operation == b.operation
                && near(&a.transform.to_cols_array(), &b.transform.to_cols_array())
                && a.block.is_like(&b.block)
        };
        self.slot == other.slot
            && self.spec.shape == other.spec.shape
            && near(&self.spec.size.to_array(), &other.spec.size.to_array())
            && self.parts.len() == other.parts.len()
            && self.parts.iter().zip(&other.parts).all(same_part)
    }

    /// One closed mesh in the block's own space and real size.
    pub fn mesh(&self) -> Result<TriMesh, CsgError> {
        self.mesh_of("the block")
    }

    fn mesh_of(&self, name: &str) -> Result<TriMesh, CsgError> {
        shape::check(&self.spec).map_err(|source| CsgError::Shape { operand: name.into(), source })?;
        let mut mesh = self.spec.mesh();
        mesh.slots.iter_mut().for_each(|slot| slot.name.clone_from(&self.slot));
        let operand = |part: &BlockPart| {
            let BlockPart { name, operation, transform, block } = part;
            let mesh = block.mesh_of(name)?;
            Ok(CsgOperand { name: name.clone(), operation: *operation, mesh, transform: *transform })
        };
        combine(&mesh, &self.parts.iter().map(operand).collect::<Result<Vec<_>, _>>()?)
    }
}

/// Applies `operands` to `base` and returns one closed mesh.
///
/// Slots of the same name and raster class become one. Faces that a cut leaves have the slot, and the UVs, of the
/// mesh that was cut out.
pub fn combine(base: &TriMesh, operands: &[CsgOperand]) -> Result<TriMesh, CsgError> {
    if operands.is_empty() {
        return Ok(base.clone());
    }
    let mut slots = Vec::new();
    let part = Part::new(base, &Affine3A::IDENTITY, false, &mut slots);
    let base = part.map_err(|problem| problem("the block"))?;
    let colors = operands.iter().any(|operand| operand.mesh.colors.is_some()) || base.colors;
    let mut solid = base.solid().ok_or_else(|| CsgError::Open { operand: "the block".into() })?;
    let mut parts = Vec::with_capacity(operands.len());
    for operand in operands.iter().filter(|operand| !operand.mesh.is_empty()) {
        let inside_out = operand.operation == CsgOperation::Subtract;
        let part = Part::new(&operand.mesh, &operand.transform, inside_out, &mut slots);
        parts.push((operand, part.map_err(|problem| problem(&operand.name))?));
    }
    let uncut = solid.clone();

    let mut rest = parts.as_slice();
    while let Some(((first, _), _)) = rest.split_first() {
        // Operands in a row that keep apart make one step, which is what makes a wall with many windows fast.
        let together = rest.iter().enumerate().take_while(|(at, (operand, part))| {
            operand.operation == first.operation && rest[..*at].iter().all(|(_, other)| part.is_apart(other))
        });
        let (step, after) = rest.split_at(together.count());
        solid = match apply(&solid, step) {
            Ok(solid) => solid,
            Err(error) if step.len() == 1 => return Err(error),
            // One after the other, to find out which it is.
            Err(_) => step.iter().try_fold(solid, |solid, one| apply(&solid, std::slice::from_ref(one)))?,
        };
        rest = after;
    }
    if let Some(mesh) = finish(&solid, &slots, colors) {
        return Ok(mesh);
    }
    // Rounding has torn it. Go through them again to find the one where that starts.
    let mut solid = uncut;
    for part in &parts {
        solid = apply(&solid, std::slice::from_ref(part))?;
        if finish(&solid, &slots, colors).is_none() {
            return Err(CsgError::NotClosed { operand: part.0.name.clone() });
        }
    }
    Err(CsgError::NotClosed { operand: "all together".into() })
}

/// What is wrong with a mesh, once told its name.
type Problem = fn(&str) -> CsgError;

type Solid = Manifold<Corner>;

/// A closed mesh from which many parts are taken, each by itself.
pub(crate) struct Stock {
    solid: Solid,
    slots: Vec<MaterialSlot>,
    colors: bool,
    low: DVec3,
    high: DVec3,
}

impl Stock {
    pub fn new(mesh: &TriMesh, place: &Affine3A) -> Result<Self, CsgError> {
        let mut slots = Vec::new();
        let part = Part::new(mesh, place, false, &mut slots).map_err(|problem| problem("the model"))?;
        let solid = part.solid().ok_or_else(|| CsgError::Open { operand: "the model".into() })?;
        Ok(Self { solid, slots, colors: part.colors, low: part.low, high: part.high })
    }

    /// The slots of the mesh. Those of what is cut out come after them.
    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// Lowest and highest corner.
    pub fn bounds(&self) -> (DVec3, DVec3) {
        (self.low, self.high)
    }

    /// What of it lies inside of `body`, `None` if nothing does. Faces where `body` cuts through it have the slot, the
    /// normals and the UVs of `body`.
    pub fn inside(&self, body: &TriMesh) -> Result<Option<TriMesh>, CsgError> {
        let operand = || String::from("the model");
        let mut slots = self.slots.clone();
        let part = Part::new(body, &Affine3A::IDENTITY, false, &mut slots).map_err(|problem| problem("the piece"))?;
        if self.high.cmplt(part.low).any() || part.high.cmplt(self.low).any() {
            return Ok(None);
        }
        let other = part.solid().ok_or_else(|| CsgError::Open { operand: "the piece".into() })?;
        let run = || compute_boolean(&self.solid, &other, OpType::Intersect);
        match catch_unwind(AssertUnwindSafe(run)) {
            Ok(Ok(solid)) => {
                let mesh = finish(&solid, &slots, self.colors).ok_or_else(|| CsgError::NotClosed { operand: operand() })?;
                Ok((!mesh.is_empty()).then_some(mesh))
            }
            Ok(Err(message)) if message == "empty pos matrix" => Ok(None),
            _ => Err(CsgError::NotClosed { operand: operand() }),
        }
    }
}

fn apply(solid: &Solid, step: &[(&CsgOperand, Part)]) -> Result<Solid, CsgError> {
    let operand = || step[0].0.name.clone();
    let mut all = Part::default();
    step.iter().for_each(|(_, part)| all.append(part));
    let other = all.solid().ok_or_else(|| CsgError::Open { operand: operand() })?;
    let operation = match step[0].0.operation {
        CsgOperation::Subtract => OpType::Subtract,
        CsgOperation::Union => OpType::Add,
    };
    // A bug in there must not take the editor or a game with it.
    match catch_unwind(AssertUnwindSafe(|| compute_boolean(solid, &other, operation))) {
        Ok(Ok(solid)) => Ok(split_charts(solid)),
        Ok(Err(message)) if message == "empty pos matrix" => Err(CsgError::NothingLeft { operand: operand() }),
        _ => Err(CsgError::NotClosed { operand: operand() }),
    }
}

/// What a corner of a triangle has besides its place, in the order normal, UV, colour, slot. On a cut it is
/// interpolated. The slot is the same at all corners of a triangle and so stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Corner([f64; 10]);

impl Add for Corner {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + other.0[i]))
    }
}

impl Mul<f64> for Corner {
    type Output = Self;
    fn mul(self, by: f64) -> Self {
        Self(self.0.map(|v| v * by))
    }
}

/// A mesh on its way into the operation.
#[derive(Default)]
struct Part {
    positions: Vec<f64>,
    indices: Vec<usize>,
    corners: Vec<Corner>,
    low: DVec3,
    high: DVec3,
    colors: bool,
}

/// Points count as one if their bits are the same, so there is no -0.
pub(crate) fn snapped(at: DVec3) -> DVec3 {
    (at * GRID).round() / GRID + 0.0
}

impl Part {
    fn new(mesh: &TriMesh, place: &Affine3A, inside_out: bool, slots: &mut Vec<MaterialSlot>) -> Result<Self, Problem> {
        if mesh.validate().is_err() {
            return Err(|operand| CsgError::Open { operand: operand.into() });
        }
        let size = place.matrix3.determinant().abs();
        if !(size > 0.0 && size.is_finite() && place.translation.is_finite()) {
            return Err(|operand| CsgError::Flat { operand: operand.into() });
        }
        let slot_of: Vec<usize> = mesh
            .slots
            .iter()
            .map(|slot| {
                slots.iter().position(|known| known == slot).unwrap_or_else(|| {
                    slots.push(slot.clone());
                    slots.len() - 1
                })
            })
            .collect();
        if slots.len() > MOST_SLOTS {
            return Err(|operand| CsgError::TooManySlots { operand: operand.into() });
        }
        let to =
            DAffine3::from_mat3_translation(glam::Mat3::from(place.matrix3).as_dmat3(), place.translation.as_dvec3());
        let normals = Mat3A::inverse(&place.matrix3).transpose() * if inside_out { -1.0 } else { 1.0 };
        let mirrored = place.matrix3.determinant() < 0.0;
        let places = mesh.positions.iter().map(|p| snapped(to.transform_point3(p.as_dvec3())));
        let mut part = Self {
            positions: places.flat_map(|p| p.to_array()).collect(),
            indices: Vec::with_capacity(mesh.indices.len() * 3),
            corners: Vec::with_capacity(mesh.indices.len() * 3),
            low: DVec3::INFINITY,
            high: DVec3::NEG_INFINITY,
            colors: mesh.colors.is_some(),
        };
        for p in part.positions.as_chunks::<3>().0 {
            (part.low, part.high) = (part.low.min(DVec3::from(*p)), part.high.max(DVec3::from(*p)));
        }
        for ([a, b, c], slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
            for v in if mirrored { [*a, *c, *b] } else { [*a, *b, *c] } {
                let v = v as usize;
                let [x, y, z] = (normals * mesh.normals[v]).normalize_or_zero().to_array().map(f64::from);
                let [u, w] = mesh.uvs[v].to_array().map(f64::from);
                let [r, g, b, a] = mesh.colors.as_ref().map_or([255; 4], |colors| colors[v]).map(f64::from);
                let slot = slot_of.get(usize::from(*slot)).map_or(0.0, |slot| *slot as f64);
                part.indices.push(v);
                part.corners.push(Corner([x, y, z, u, w, r, g, b, a, slot]));
            }
        }
        Ok(part)
    }

    /// Whether the two can neither overlap nor touch.
    fn is_apart(&self, other: &Self) -> bool {
        let gap = DVec3::splat(2.0 / GRID);
        (self.high + gap).cmplt(other.low).any() || (other.high + gap).cmplt(self.low).any()
    }

    fn append(&mut self, other: &Self) {
        let first = self.positions.len() / 3;
        self.positions.extend(&other.positions);
        self.indices.extend(other.indices.iter().map(|index| index + first));
        self.corners.extend(&other.corners);
    }

    /// `None` if it isn't closed.
    fn solid(&self) -> Option<Solid> {
        let solid = catch_unwind(|| Manifold::new_with_values(&self.positions, &self.indices, &self.corners).ok());
        solid.ok()?.map(split_charts)
    }
}

/// The operation removes corners it doesn't need inside a flat face, and takes neighbouring triangles in one plane
/// for one face. Here such a face ends where the material changes or a UV, normal or colour makes a step, so that
/// none of them is smeared over the seam.
fn split_charts(mut solid: Solid) -> Solid {
    const UNSET: i32 = i32::MIN;
    let mut faces = vec![UNSET; solid.coplanar.len()];
    let mut open = Vec::new();
    for first in 0..faces.len() {
        if faces[first] != UNSET {
            continue;
        }
        faces[first] = first as i32;
        open.push(first);
        while let Some(triangle) = open.pop() {
            for half in triangle * 3..triangle * 3 + 3 {
                let Some(pair) = solid.hs.get(half).map(|half| half.pair).filter(|pair| *pair < solid.hs.len()) else {
                    continue;
                };
                let other = pair / 3;
                let one_plane = solid.coplanar[triangle] == solid.coplanar[other];
                if faces[other] == UNSET && one_plane && is_one_chart(&solid, half, pair) {
                    faces[other] = first as i32;
                    open.push(other);
                }
            }
        }
    }
    solid.coplanar = faces;
    solid
}

/// Whether what the triangle of `half` has at its corners goes on evenly in the triangle on the other side.
fn is_one_chart(solid: &Solid, half: usize, pair: usize) -> bool {
    let turned = |half: usize, by: usize| half / 3 * 3 + (half + by) % 3;
    let at = |half: usize| {
        let p = solid.ps[solid.hs[half].tail];
        DVec3::new(p.x, p.y, p.z)
    };
    let close = |a: Corner, b: Corner| a.0.iter().zip(b.0).all(|(a, b)| (a - b).abs() < 1e-3);
    let [a, b, c] = [half, turned(half, 1), turned(half, 2)];
    let [va, vb, vc] = [a, b, c].map(|half| solid.vals[half]);
    if !close(va, solid.vals[turned(pair, 1)]) || !close(vb, solid.vals[pair]) {
        return false;
    }
    let across = turned(pair, 2);
    let (pa, pb, pc, p) = (at(a), at(b), at(c), at(across));
    let normal = (pb - pa).cross(pc - pa);
    let double = normal.length_squared();
    if double == 0.0 {
        return va.0[9] == solid.vals[across].0[9];
    }
    let of_b = (p - pa).cross(pc - pa).dot(normal) / double;
    let of_c = (pb - pa).cross(p - pa).dot(normal) / double;
    close(va * (1.0 - of_b - of_c) + vb * of_b + vc * of_c, solid.vals[across])
}

/// `None` if some edge doesn't have as many triangles on one side as on the other.
fn finish(solid: &Solid, slots: &[MaterialSlot], colors: bool) -> Option<TriMesh> {
    let mut mesh = TriMesh { colors: colors.then(Vec::new), slots: slots.to_vec(), ..TriMesh::default() };
    let places: Vec<Vec3> = solid.ps.iter().map(|p| DVec3::new(p.x, p.y, p.z).as_vec3() + 0.0).collect();
    let mut vertices: HashMap<[u32; 9], u32> = HashMap::new();
    let mut edges: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
    let bits = |v: Vec3| v.to_array().map(f32::to_bits);
    for (halves, corners) in solid.hs.as_chunks::<3>().0.iter().zip(solid.vals.as_chunks::<3>().0) {
        let corner_places: [Vec3; 3] = std::array::from_fn(|i| places[halves[i].tail]);
        let [a, b, c] = corner_places;
        // In fewer digits the smallest ones shrink to a line, and their neighbours meet without them.
        if a == b || b == c || c == a {
            continue;
        }
        for (from, to) in [(a, b), (b, c), (c, a)].map(|(from, to)| (bits(from), bits(to))) {
            *edges.entry([from.min(to), from.max(to)]).or_default() += if from < to { 1 } else { -1 };
        }
        let flat = (b - a).cross(c - a).normalize_or(Vec3::Y);
        let mut triangle = [0; 3];
        for ((index, place), Corner(values)) in triangle.iter_mut().zip(corner_places).zip(corners) {
            let [x, y, z, u, v, color @ .., _] = *values;
            let normal = DVec3::new(x, y, z).as_vec3().try_normalize().unwrap_or(flat) + 0.0;
            let uv = Vec2::new(u as f32, v as f32) + 0.0;
            let color = color.map(|v| v.round().clamp(0.0, 255.0) as u8);
            let [px, py, pz] = bits(place);
            let [nx, ny, nz] = bits(normal);
            let key = [px, py, pz, nx, ny, nz, uv.x.to_bits(), uv.y.to_bits(), u32::from_le_bytes(color)];
            *index = *vertices.entry(key).or_insert_with(|| {
                mesh.positions.push(place);
                mesh.normals.push(normal);
                mesh.uvs.push(uv);
                if let Some(colors) = &mut mesh.colors {
                    colors.push(color);
                }
                mesh.positions.len() as u32 - 1
            });
        }
        mesh.indices.push(triangle);
        mesh.triangle_slots.push(corners[0].0[9].round() as u8);
    }
    edges.values().all(|sides| *sides == 0).then_some(mesh)
}

#[cfg(test)]
mod tests;
