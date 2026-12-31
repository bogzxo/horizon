//! The welded surface that every step of the cooker works on, and its clusters of at most 64 vertices
//! and 124 triangles (plan section 4.1). The clusters are meshoptimizer's.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashMap;

use bytemuck::{NoUninit, Zeroable};
use glam::{DVec3, Vec2, Vec3};
use horizon_mesh3d::{RasterClass, TriMesh};
use meshopt::{SimplifyVertex, VertexDataAdapter};

use crate::gpu::{MAX_TRIANGLES, MAX_VERTICES, PAGE_WORDS};
use crate::group::MAX_GROUP;
use crate::payload::{GRID_MAX, SHAPE_WORDS, ShapeDelta, bone_words, from_octahedral, octahedral};
use crate::stack::ready;
use crate::{CookError, CookOptions, Jobs, MIN_GRID_STEP, leaves, same};

/// Positions further out than this, in metres, leave no room between real errors and
/// [`ROOT_ERROR`](crate::ROOT_ERROR).
const FARTHEST: f32 = 1.0e12;

/// Three places in the vertex tables of a [`Surface`].
pub(crate) type Face = [u32; 3];

/// Everything that makes two vertices different, as `repr(C)` words, so equal vertices have equal bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Zeroable, NoUninit)]
pub(crate) struct Vertex {
    pub grid: [u32; 3],
    /// Octahedral, as in the payload.
    normal: u32,
    uv: [f32; 2],
    pub color: [u8; 4],
    /// A vertex belongs to one material slot. So a border between materials is a seam like any other,
    /// and a face's slot is that of its vertices.
    pub slot: u32,
    /// From [`bone_words`](crate::payload::bone_words), or zeros.
    pub bones: [u32; 2],
}

const VERTEX_WORDS: usize = size_of::<Vertex>() / 4;

impl Vertex {
    pub fn normal(&self) -> Vec3 {
        from_octahedral(self.normal)
    }
    pub fn uv(&self) -> Vec2 {
        self.uv.into()
    }
}

/// What all levels of a mesh share. Simplifying only picks other entries of these tables, so no vertex
/// of any level is off the grid.
#[derive(Clone)]
pub(crate) struct Surface {
    pub origin: Vec3,
    pub step: f32,
    pub vertices: Vec<Vertex>,
    /// Places in grid steps from the origin. They are whole numbers below 2²¹, so `f32` holds them exactly.
    pub places: Vec<[f32; 3]>,
    /// The first vertex at the same place. Two vertices with the same one are welded.
    pub welded: Vec<u32>,
    /// Which seams the simplifier has to keep: those of UVs and materials, or of materials only.
    pub seams: [Vec<SimplifyVertex>; 2],
    /// By material slot: alpha-tested or two-sided.
    pub masked: Vec<bool>,
    /// The vertices have colours of their own.
    pub colors: bool,
    /// By welded vertex: the part of the mesh it belongs to that hangs together.
    pub shells: Vec<u32>,
    /// By shell: the diagonal of the box around it, in grid steps.
    pub shell_sizes: Vec<f64>,
    /// By shell: whether it is a leaf. `None` if there are none.
    pub leaves: Option<Vec<bool>>,
    /// By vertex: how the wind moves it, see [`sway_word`](crate::payload::sway_word). Empty if it is no plant.
    pub sways: Vec<u32>,
    /// Sparse shape deltas by vertex. The table itself is empty for ordinary meshes.
    pub morphs: Vec<Vec<ShapeDelta>>,
    /// The two corners of the box around the source, in grid steps. No level leaves it.
    pub room: [DVec3; 2],
}

/// A view of places for meshoptimizer.
pub(crate) fn adapter(places: &[[f32; 3]]) -> VertexDataAdapter<'_> {
    VertexDataAdapter::new(bytemuck::cast_slice(places), size_of::<[f32; 3]>(), 0)
        .expect("a list of places is a whole number of places long")
}

impl Surface {
    /// In grid steps from the origin.
    pub fn at(&self, vertex: u32) -> DVec3 {
        Vec3::from(self.places[vertex as usize]).as_dvec3()
    }

    /// In metres, with the arithmetic of `ClusterReader::position` and of the shaders.
    pub fn decoded(&self, vertex: u32) -> Vec3 {
        self.origin + Vec3::from(self.places[vertex as usize]) * self.step
    }

    pub fn shapes_at(&self, vertex: u32) -> &[ShapeDelta] {
        self.morphs.get(vertex as usize).map_or(&[], Vec::as_slice)
    }

    pub fn is_masked(&self, face: &Face) -> bool {
        self.masked[self.vertices[face[0] as usize].slot as usize]
    }

    pub fn slot(&self, face: &Face) -> u32 {
        self.vertices[face[0] as usize].slot
    }

    pub fn shell(&self, face: &Face) -> u32 {
        self.shells[self.welded[face[0] as usize] as usize]
    }

    pub fn welded(&self, face: &Face) -> Face {
        face.map(|v| self.welded[v as usize])
    }

    /// Twice the area of a face along its normal, in grid steps. Exact, because the products stay below 2⁵³.
    pub fn cross(&self, face: &Face) -> DVec3 {
        let [a, b, c] = face.map(|v| self.at(v));
        (b - a).cross(c - a)
    }
}

/// One number for an edge between two welded vertices, the same from both sides.
pub(crate) fn edge_key(a: u32, b: u32) -> u64 {
    u64::from(a.min(b)) << 32 | u64::from(a.max(b))
}

pub(crate) fn edge_keys([a, b, c]: Face) -> [u64; 3] {
    [edge_key(a, b), edge_key(b, c), edge_key(c, a)]
}

/// The Morton code of a place on the grid. Each coordinate has 21 bits.
pub(crate) fn morton(at: DVec3) -> u64 {
    let spread = |v: f64| {
        let mut v = v.max(0.0) as u64 & 0x1f_ffff;
        v = (v | v << 32) & 0x001f_0000_0000_ffff;
        v = (v | v << 16) & 0x001f_0000_ff00_00ff;
        v = (v | v << 8) & 0x100f_00f0_0f00_f00f;
        v = (v | v << 4) & 0x10c3_0c30_c30c_30c3;
        (v | v << 2) & 0x1249_2492_4924_9249
    };
    spread(at.x) | spread(at.y) << 1 | spread(at.z) << 2
}

/// Splits faces into clusters. Every face lands in exactly one, and no cluster mixes raster classes.
pub(crate) fn split(surface: &Surface, faces: &[Face]) -> Vec<Vec<Face>> {
    let (masked, opaque): (Vec<Face>, Vec<Face>) = faces.iter().partition(|f| surface.is_masked(f));
    let mut clusters = vec![];
    for faces in [opaque, masked].into_iter().filter(|f| !f.is_empty()) {
        if vertex_count(&faces) * 2 < faces.len() * 3 {
            clusters.extend(meshlets(surface, &faces, MAX_TRIANGLES as usize));
        } else {
            split_flat(surface, faces, &mut clusters);
        }
    }
    if surface.morphs.is_empty() {
        clusters
    } else {
        clusters.into_iter().flat_map(|faces| fit_shapes_in_page(surface, faces)).collect()
    }
}

/// Keep even dense shape rows within the page shared by all the clusters of a refinement group.
fn fit_shapes_in_page(surface: &Surface, faces: Vec<Face>) -> Vec<Vec<Face>> {
    let budget = PAGE_WORDS as usize / MAX_GROUP;
    let mut fit = Vec::new();
    let mut cluster = Vec::new();
    let mut vertices = Vec::with_capacity(MAX_VERTICES as usize);
    let mut words = 0;
    for face in faces {
        // Two words for the place, at most five attributes, and one directory entry.
        let vertex_words = |vertex: u32| 8 + surface.shapes_at(vertex).len() * SHAPE_WORDS;
        let extra: usize = face.iter().copied().filter(|v| !vertices.contains(v)).map(vertex_words).sum();
        if 8 + cluster.len() + 1 + words + extra > budget {
            fit.push(std::mem::take(&mut cluster));
            vertices.clear();
            words = 0;
        }
        for vertex in face {
            if !vertices.contains(&vertex) {
                vertices.push(vertex);
                words += vertex_words(vertex);
            }
        }
        cluster.push(face);
    }
    if !cluster.is_empty() {
        fit.push(cluster);
    }
    fit
}

/// For flat shading, where triangles share hardly any vertices. meshoptimizer would see loose pieces and
/// make ragged clusters of them, whose long borders then can't be simplified. So it gets the welded
/// faces, and only about as many for a cluster as have vertices enough.
fn split_flat(surface: &Surface, mut faces: Vec<Face>, clusters: &mut Vec<Vec<Face>>) {
    // An eighth less than would fit on average, because a cut through a flat polygon costs vertices.
    let triangles = MAX_VERTICES as usize * faces.len() * 7 / (vertex_count(&faces) * 8);
    let key = |mut face: Face| {
        face.sort_unstable();
        face
    };
    faces.sort_by_cached_key(|f| key(surface.welded(f)));
    let welded: Vec<Face> = faces.iter().map(|f| surface.welded(f)).collect();
    let mut taken = vec![0; faces.len()];
    let mut original = |face: Face| {
        let first = welded.partition_point(|f| key(*f) < key(face));
        // Faces at the same place take turns.
        taken[first] += 1;
        faces[first + taken[first] - 1]
    };
    for cluster in meshlets(surface, &welded, triangles) {
        let cluster: Vec<Face> = cluster.into_iter().map(&mut original).collect();
        if vertex_count(&cluster) <= MAX_VERTICES as usize {
            clusters.push(cluster);
        } else {
            clusters.extend(meshlets(surface, &cluster, MAX_TRIANGLES as usize));
        }
    }
}

fn vertex_count(faces: &[Face]) -> usize {
    let mut vertices = faces.as_flattened().to_vec();
    vertices.sort_unstable();
    vertices.dedup();
    vertices.len()
}

fn meshlets(surface: &Surface, faces: &[Face], triangles: usize) -> Vec<Vec<Face>> {
    let (vertices, faces) = own_numbers(faces);
    let places: Vec<[f32; 3]> = vertices.iter().map(|v| surface.places[*v as usize]).collect();
    let most = MAX_VERTICES as usize;
    ready();
    let meshlets = meshopt::build_meshlets(faces.as_flattened(), &adapter(&places), most, triangles, 0.0);
    let faces = |m: meshopt::Meshlet| {
        m.triangles.as_chunks::<3>().0.iter().map(|t| t.map(|v| vertices[m.vertices[v as usize] as usize])).collect()
    };
    meshlets.iter().map(faces).collect()
}

/// Some faces with numbers of their own for their vertices, in the order in which they come, and what the numbers
/// stand for. meshoptimizer asks for memory for every vertex there is, and this way that is only those of the faces.
pub(crate) fn own_numbers(faces: &[Face]) -> (Vec<u32>, Vec<Face>) {
    const NEW: u32 = u32::MAX;
    let mut sorted = faces.as_flattened().to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut numbers = vec![NEW; sorted.len()];
    let mut vertices = Vec::with_capacity(sorted.len());
    let mut number = |v: u32| {
        let number = &mut numbers[sorted.partition_point(|s| *s < v)];
        if *number == NEW {
            *number = vertices.len() as u32;
            vertices.push(v);
        }
        *number
    };
    let faces = faces.iter().map(|f| f.map(&mut number)).collect();
    (vertices, faces)
}

/// The origin and step of the mesh's grid. The step is the smallest power of two that the mesh fits, and
/// the origin a multiple of it, so decoding adds no rounding near the world's origin.
fn grid_for(lo: Vec3, hi: Vec3, finest: f32) -> Result<(Vec3, f32), CookError> {
    let reach = lo.abs().max(hi.abs()).max_element();
    if reach > FARTHEST {
        return Err(CookError::TooLarge { what: format!("a grid out to {reach} metres") });
    }
    let (lo, hi) = (lo.as_dvec3(), hi.as_dvec3());
    let mut step = f64::from(MIN_GRID_STEP);
    while step < f64::from(finest) && step < f64::from(FARTHEST) {
        step *= 2.0;
    }
    loop {
        let origin = (lo / step).floor() * step;
        if ((hi - origin) / step).round().max_element() <= f64::from(GRID_MAX) {
            return Ok((origin.as_vec3(), step as f32));
        }
        step *= 2.0;
    }
}

fn shape_rows(mesh: &TriMesh, step: f32) -> Result<Vec<Vec<ShapeDelta>>, CookError> {
    if mesh.morphs.is_empty() {
        return Ok(Vec::new());
    }
    if mesh.morphs.len() > horizon_mesh3d::morph::MAX_TARGETS {
        return Err(CookError::TooLarge { what: format!("{} shape keys", mesh.morphs.len()) });
    }
    let mut rows = vec![Vec::new(); mesh.positions.len()];
    for (target, shape) in mesh.morphs.iter().enumerate() {
        for &(vertex, delta) in &shape.vertices {
            let grid = (delta.position.as_dvec3() / f64::from(step)).round();
            if grid.abs().max_element() > f64::from(i32::MAX) {
                return Err(CookError::TooLarge { what: format!("shape key {:?} exceeds the signed mesh grid", shape.name) });
            }
            let [x, y, z] = grid.to_array().map(|part| part as i32 as u32);
            let [nx, ny, nz] = delta.normal.to_array().map(|part| (part + 0.0).to_bits());
            let [tx, ty, tz] = delta.tangent.to_array().map(|part| (part + 0.0).to_bits());
            if [x, y, z, nx, ny, nz, tx, ty, tz] != [0; 9] {
                rows[vertex as usize].push([target as u32, x, y, z, nx, ny, nz, tx, ty, tz]);
            }
        }
    }
    Ok(rows)
}

/// Equal rows must agree before either shading-preserving or position-only welds.
fn shape_ids<const N: usize>(rows: &[Vec<ShapeDelta>], key: impl Fn(&ShapeDelta) -> Option<[u32; N]>) -> Vec<u32> {
    let mut names = HashMap::new();
    rows.iter().map(|row| {
        let row: Vec<_> = row.iter().filter_map(&key).collect();
        let next = names.len() as u32;
        *names.entry(row).or_insert(next)
    }).collect()
}

/// Snaps a mesh to its grid, joins equal vertices, and leaves out the triangles that have nothing to show.
pub(crate) fn weld(mesh: &TriMesh, options: &CookOptions, jobs: &dyn Jobs) -> Result<(Surface, Vec<Face>), CookError> {
    if mesh.is_empty() {
        return Err(CookError::Empty);
    }
    let used = || mesh.indices.iter().flatten().map(|v| mesh.positions[*v as usize]);
    let (lo, hi) = used().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
    let (origin, step) = grid_for(lo, hi, options.min_grid_step)?;

    const UNUSED: u32 = u32::MAX;
    let shapes = shape_rows(mesh, step)?;
    let shape_ids_by_source = shape_ids(&shapes, |delta| Some(*delta));
    let mut source: Vec<_> = (0..shapes.len()).collect();
    let mut vertices = vec![Vertex { slot: UNUSED, ..Vertex::zeroed() }; mesh.positions.len()];
    // A vertex that several materials share gets a copy for each.
    let mut copies: HashMap<(u32, u32), u32> = HashMap::new();
    let mut faces = mesh.indices.clone();
    for (face, slot) in faces.iter_mut().zip(&mesh.triangle_slots) {
        let slot = u32::from(*slot);
        let corners = face.map(|v| mesh.positions[v as usize]);
        for corner in face {
            let v = *corner as usize;
            let known = vertices[v].slot;
            if known == slot {
                continue;
            }
            let grid = ((mesh.positions[v].as_dvec3() - origin.as_dvec3()) / f64::from(step)).round();
            let vertex = Vertex {
                grid: grid.to_array().map(|v| v as u32),
                normal: octahedral(usable_normal(mesh.normals[v], corners)),
                uv: usable_uv(mesh.uvs[v]).into(),
                color: mesh.colors.as_ref().map_or([255; 4], |c| c[v]),
                slot,
                bones: mesh.influences.get(v).map_or([0; 2], |influence| bone_words(*influence)),
            };
            if known == UNUSED {
                vertices[v] = vertex;
            } else {
                *corner = *copies.entry((*corner, slot)).or_insert_with(|| {
                    vertices.push(vertex);
                    if !source.is_empty() {
                        source.push(v);
                    }
                    vertices.len() as u32 - 1
                });
            }
        }
    }
    // Each vertex once, in the order in which the faces need them.
    let vertex_words = |vertex| bytemuck::cast::<Vertex, [u32; VERTEX_WORDS]>(vertex);
    let firsts = if source.is_empty() {
        same::firsts(vertices.iter().copied().map(vertex_words).collect(), jobs)?
    } else {
        same::firsts(vertices.iter().copied().zip(&source).map(|(vertex, source)| {
            let mut words = [0; VERTEX_WORDS + 1];
            words[..VERTEX_WORDS].copy_from_slice(&vertex_words(vertex));
            words[VERTEX_WORDS] = shape_ids_by_source[*source];
            words
        }).collect(), jobs)?
    };
    let mut numbers = vec![UNUSED; vertices.len()];
    let mut needed = Vec::with_capacity(vertices.len());
    let mut morphs = Vec::new();
    for corner in faces.as_flattened_mut() {
        let first = firsts[*corner as usize] as usize;
        if numbers[first] == UNUSED {
            numbers[first] = needed.len() as u32;
            needed.push(vertices[first]);
            if !source.is_empty() {
                morphs.push(shapes[source[first]].clone());
            }
        }
        *corner = numbers[first];
    }
    let vertices = needed;

    // Faces with two corners at one place, and second copies of a face in the same material.
    let by_position = shape_ids(&morphs, |delta| {
        let [target, x, y, z, ..] = *delta;
        ([x, y, z] != [0; 3]).then_some([target, x, y, z])
    });
    let alike = if by_position.is_empty() {
        same::firsts(vertices.iter().map(|v| [v.grid[0], v.grid[1], v.grid[2], v.slot]).collect(), jobs)?
    } else {
        same::firsts(vertices.iter().zip(&by_position).map(|(v, &id)| [v.grid[0], v.grid[1], v.grid[2], v.slot, id]).collect(), jobs)?
    };
    faces.retain(|f| {
        let [a, b, c] = f.map(|v| alike[v as usize]);
        a != b && b != c && c != a
    });
    let turned = |f: &Face| {
        let mut corners = f.map(|v| alike[v as usize]);
        // The lowest one first, which leaves the side that the face shows.
        let lowest = (0..3).min_by_key(|i| corners[*i]).unwrap_or(0);
        corners.rotate_left(lowest);
        corners
    };
    let mut copies = (0..).zip(same::firsts(faces.iter().map(turned).collect(), jobs)?);
    faces.retain(|_| copies.next().is_none_or(|(face, first): (u32, u32)| face == first));

    let places: Vec<[f32; 3]> = vertices.iter().map(|v| v.grid.map(|g| g as f32)).collect();
    let welded = if by_position.is_empty() {
        same::firsts(vertices.iter().map(|v| v.grid).collect(), jobs)?
    } else {
        same::firsts(vertices.iter().zip(&by_position).map(|(v, &id)| [v.grid[0], v.grid[1], v.grid[2], id]).collect(), jobs)?
    };
    let seams = [true, false].map(|uvs| {
        let mut protect = vec![SimplifyVertex::None; vertices.len()];
        for (vertex, first) in vertices.iter().zip(&welded) {
            let other = &vertices[*first as usize];
            if vertex.slot != other.slot || uvs && vertex.uv != other.uv {
                // The simplifier asks every vertex at a place, so telling one is enough.
                protect[*first as usize] = SimplifyVertex::Protect;
            }
        }
        protect
    });
    let masked = mesh.slots.iter().map(|s| s.raster != RasterClass::Opaque).collect();
    let colors = mesh.colors.is_some();
    let (shells, shell_sizes) = (vec![], vec![]);
    let mut surface = Surface {
        origin,
        step,
        vertices,
        places,
        welded,
        seams,
        masked,
        colors,
        shells,
        shell_sizes,
        leaves: None,
        sways: vec![],
        morphs,
        room: [DVec3::ZERO; 2],
    };
    let faces = without_loose_slivers(&surface, faces);
    find_shells(&mut surface, &faces);
    surface.leaves = leaves::find(&surface, &faces);
    surface.room = faces
        .iter()
        .flatten()
        .map(|v| surface.at(*v))
        .fold([DVec3::MAX, DVec3::MIN], |[lo, hi], p| [lo.min(p), hi.max(p)]);
    if faces.iter().all(|f| surface.cross(f) == DVec3::ZERO) {
        return Err(CookError::Empty);
    }
    Ok((surface, faces))
}

/// Every vertex points to one of its shell with a lower number or to itself, until the whole shell has the
/// same one.
fn find_shells(surface: &mut Surface, faces: &[Face]) {
    fn first(shells: &mut [u32], mut v: u32) -> u32 {
        while shells[v as usize] != v {
            shells[v as usize] = shells[shells[v as usize] as usize];
            v = shells[v as usize];
        }
        v
    }
    let mut shells: Vec<u32> = (0..surface.vertices.len() as u32).collect();
    for [a, b, c] in faces.iter().map(|f| surface.welded(f)) {
        for other in [b, c] {
            let (x, y) = (first(&mut shells, a), first(&mut shells, other));
            shells[x.max(y) as usize] = x.min(y);
        }
    }
    let mut boxes = vec![(DVec3::MAX, DVec3::MIN); shells.len()];
    for v in faces.iter().flat_map(|f| surface.welded(f)) {
        let (lo, hi) = &mut boxes[first(&mut shells, v) as usize];
        (*lo, *hi) = (lo.min(surface.at(v)), hi.max(surface.at(v)));
    }
    (0..shells.len() as u32).for_each(|v| shells[v as usize] = first(&mut shells, v));
    surface.shells = shells;
    surface.shell_sizes = boxes.into_iter().map(|(lo, hi)| (hi - lo).length()).collect();
}

/// Files have normals that are zero or not numbers. The face's own direction is the best guess then.
fn usable_normal(normal: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let unit = |v: DVec3| v.try_normalize().map(DVec3::as_vec3);
    let [a, b, c] = [a, b, c].map(Vec3::as_dvec3);
    unit(normal.as_dvec3()).or_else(|| unit((b - a).cross(c - a))).unwrap_or(Vec3::Y)
}

fn usable_uv(uv: Vec2) -> Vec2 {
    // Adding zero turns -0 into 0, so the two have the same bytes.
    if uv.is_finite() { uv.clamp(Vec2::splat(-1.0e9), Vec2::splat(1.0e9)) + 0.0 } else { Vec2::ZERO }
}

/// Leaves out faces without an area, except those that lie between other faces. They draw nothing, but
/// without them the faces on their sides would no longer be connected, and could move apart in coarser
/// levels.
fn without_loose_slivers(surface: &Surface, mut faces: Vec<Face>) -> Vec<Face> {
    let mut slivers: Vec<usize> = (0..faces.len()).filter(|f| surface.cross(&faces[*f]) == DVec3::ZERO).collect();
    if slivers.is_empty() {
        return faces;
    }
    let edges = |f: &Face| edge_keys(surface.welded(f));
    let mut uses: HashMap<u64, u32> = HashMap::new();
    faces.iter().flat_map(edges).for_each(|e| *uses.entry(e).or_default() += 1);
    let mut keep = vec![true; faces.len()];
    // Taking one out can leave the next with an open edge.
    loop {
        let before = slivers.len();
        slivers.retain(|f| {
            let edges = edges(&faces[*f]);
            keep[*f] = edges.iter().all(|e| uses[e] >= 2);
            if !keep[*f] {
                edges.iter().for_each(|e| *uses.entry(*e).or_default() -= 1);
            }
            keep[*f]
        });
        if slivers.len() == before {
            break;
        }
    }
    let mut keep = keep.into_iter();
    faces.retain(|_| keep.next().unwrap_or(false));
    faces
}
