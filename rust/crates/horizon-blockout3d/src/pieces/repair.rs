//! Closes models that aren't, so that they can be cut. Corners that nearly meet become one, holes get a lid, and what is only a
//! sheet gets a thickness. Every face keeps its texture, colour and material, and what is new takes those from its neighbours.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{DVec3, Vec2, Vec3};
use horizon_mesh3d::TriMesh;

use super::PiecesError;
use crate::csg::{GRID, snapped};

/// Corners closer than this many to a metre become one.
pub(super) const WELD: f64 = 8192.0;
/// A hole whose lid is larger than this share of the faces around it means that they are a sheet and not a body.
const LID: f32 = 0.45;
/// Of the faces, at most this share may be left out because nothing closes them.
const LOST: f32 = 0.05;

/// The triangle of a face that the model doesn't have.
pub(super) const NEW: u32 = u32::MAX;

/// A triangle by the places of its corners, and what it has there.
#[derive(Clone, Copy)]
pub(super) struct Face {
    pub places: [u32; 3],
    pub corners: [Corner; 3],
    pub slot: u8,
    /// Its number in the model, or [`NEW`].
    pub from: u32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Corner {
    pub normal: Vec3,
    pub uv: Vec2,
    pub color: [u8; 4],
}

impl Face {
    fn edges(&self) -> [[u32; 2]; 3] {
        let [a, b, c] = self.places;
        [[a, b], [b, c], [c, a]]
    }

    fn turn_over(&mut self) {
        self.places.swap(1, 2);
        self.corners.swap(1, 2);
        self.corners.iter_mut().for_each(|corner| corner.normal = -corner.normal);
    }
}

fn normal(places: &[Vec3], corners: [u32; 3]) -> Vec3 {
    let [a, b, c] = corners.map(|at| places[at as usize]);
    (b - a).cross(c - a)
}

/// The places of a mesh, and its triangles without those that are a line or there twice. Corners become one if they are closer
/// than `step` to a metre, wherever they lie.
pub(super) fn weld(mesh: &TriMesh, step: f64) -> (Vec<Vec3>, Vec<Face>) {
    let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut places: Vec<Vec3> = Vec::new();
    let near = 1.0 / step;
    let at: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            let point = p.as_dvec3();
            let cell = |at: DVec3| (at * step).floor().to_array().map(|v| v as i64);
            // At most two along each axis lie within reach.
            let (low, high) = (cell(point - near), cell(point + near));
            let mut known: Option<(f64, u32)> = None;
            for x in low[0]..=high[0] {
                for y in low[1]..=high[1] {
                    for z in low[2]..=high[2] {
                        for id in cells.get(&[x, y, z]).into_iter().flatten() {
                            let far = places[*id as usize].as_dvec3().distance(point);
                            if far < near && known.is_none_or(|(least, _)| far < least) {
                                known = Some((far, *id));
                            }
                        }
                    }
                }
            }
            known.map_or_else(
                || {
                    places.push(*p);
                    let id = places.len() as u32 - 1;
                    cells.entry(cell(point)).or_default().push(id);
                    id
                },
                |(_, id)| id,
            )
        })
        .collect();
    let mut seen = HashSet::new();
    let corner = |vertex: u32| {
        let vertex = vertex as usize;
        let color = mesh.colors.as_ref().map_or([255; 4], |colors| colors[vertex]);
        Corner { normal: mesh.normals[vertex], uv: mesh.uvs[vertex], color }
    };
    let faces = (0u32..).zip(mesh.indices.iter().zip(&mesh.triangle_slots)).filter_map(|(from, (corners, slot))| {
        let places @ [a, b, c] = corners.map(|corner| at[corner as usize]);
        let mut key = places;
        key.sort_unstable();
        (a != b && b != c && c != a && seen.insert(key)).then(|| Face { places, corners: corners.map(corner), slot: *slot, from })
    });
    let faces = faces.collect();
    (places, faces)
}

/// The edges that lack a face on the other side, each the way that one would go along it.
pub(super) fn open(faces: &[Face]) -> Vec<[u32; 2]> {
    let mut edges: HashMap<[u32; 2], i32> = HashMap::new();
    for [a, b] in faces.iter().flat_map(Face::edges) {
        *edges.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
    }
    let missing = |([a, b], sum): ([u32; 2], i32)| {
        std::iter::repeat_n(if sum > 0 { [b, a] } else { [a, b] }, sum.unsigned_abs() as usize)
    };
    let mut open: Vec<_> = edges.into_iter().flat_map(missing).collect();
    open.sort_unstable();
    open
}

/// How many edges of a mesh lack a face on the other side.
pub fn open_edges(mesh: &TriMesh) -> usize {
    if mesh.validate().is_err() {
        return mesh.indices.len() * 3;
    }
    // The cut only takes corners for one that are at the same place of its grid.
    let mut on_grid = mesh.clone();
    on_grid.positions.iter_mut().for_each(|p| *p = snapped(p.as_dvec3()).as_vec3());
    open(&weld(&on_grid, GRID * 2.0).1).len()
}

/// The rings that some edges make. Where two of them touch, each is one of its own.
fn rings(edges: &[[u32; 2]]) -> Option<Vec<Vec<u32>>> {
    let mut ways: HashMap<u32, Vec<u32>> = HashMap::new();
    edges.iter().rev().for_each(|[from, to]| ways.entry(*from).or_default().push(*to));
    let mut all = Vec::new();
    for [first, _] in edges {
        while let Some(mut at) = ways.get_mut(first).and_then(Vec::pop) {
            let mut ring = vec![*first];
            let mut known = HashMap::from([(*first, 0)]);
            loop {
                if let Some(from) = known.get(&at).copied() {
                    let done = ring.split_off(from);
                    done.iter().for_each(|place| _ = known.remove(place));
                    all.push(done);
                    if from == 0 {
                        break;
                    }
                }
                known.insert(at, ring.len());
                ring.push(at);
                at = ways.get_mut(&at)?.pop()?;
            }
        }
    }
    Some(all)
}

/// Faces that hang together by edges which belong to two of them, so that a wall on a wall doesn't make one of both.
pub(super) fn shells(faces: Vec<Face>) -> Vec<Vec<Face>> {
    let mut beside: HashMap<[u32; 2], (u32, [u32; 2])> = HashMap::new();
    for (number, face) in (0u32..).zip(&faces) {
        for [a, b] in face.edges() {
            let (count, two) = beside.entry([a.min(b), a.max(b)]).or_default();
            if let Some(one) = two.get_mut(*count as usize) {
                *one = number;
            }
            *count += 1;
        }
    }
    let mut over: Vec<u32> = (0..faces.len() as u32).collect();
    fn top(over: &mut [u32], mut of: u32) -> u32 {
        while over[of as usize] != of {
            over[of as usize] = over[over[of as usize] as usize];
            of = over[of as usize];
        }
        of
    }
    for (_, [a, b]) in beside.into_values().filter(|(count, _)| *count == 2) {
        let (a, b) = (top(&mut over, a), top(&mut over, b));
        over[a.max(b) as usize] = a.min(b);
    }
    let mut shells: BTreeMap<u32, Vec<Face>> = BTreeMap::new();
    for (number, face) in (0u32..).zip(faces) {
        shells.entry(top(&mut over, number)).or_default().push(face);
    }
    shells.into_values().collect()
}

/// A triangle for each edge of the ring, all to a place in its middle.
fn lid(ring: &[u32], places: &mut Vec<Vec3>, at_edge: &HashMap<[u32; 2], (Corner, Corner, u8)>) -> Vec<Face> {
    let count = ring.len() as f32;
    let middle = places.len() as u32;
    places.push(ring.iter().map(|at| places[*at as usize]).sum::<Vec3>() / count);
    let edges = || ring.iter().enumerate().map(|(number, a)| [*a, ring[(number + 1) % ring.len()]]);
    let up = edges().map(|[a, b]| normal(places, [a, b, middle])).sum::<Vec3>().normalize_or(Vec3::Y);
    // The face at an open edge goes along it the other way.
    let known = |[a, b]: [u32; 2]| at_edge.get(&[b, a]).map(|(at_b, at_a, slot)| (*at_a, *at_b, *slot)).unwrap_or_default();
    let uv = edges().map(|edge| known(edge).0.uv).sum::<Vec2>() / count;
    let mut color = [0.0; 4];
    edges().for_each(|edge| color.iter_mut().zip(known(edge).0.color).for_each(|(sum, part)| *sum += f32::from(part) / count));
    let center = Corner { normal: up, uv, color: color.map(|part| part.round() as u8) };
    edges()
        .map(|edge| {
            let (at_a, at_b, slot) = known(edge);
            let flat = |corner| Corner { normal: up, ..corner };
            Face { places: [edge[0], edge[1], middle], corners: [flat(at_a), flat(at_b), center], slot, from: NEW }
        })
        .collect()
}

/// What makes a sheet a body: its back, and a rim along the open edges.
fn back(shell: &[Face], edges: &[[u32; 2]], thick: f32, places: &mut Vec<Vec3>, at_edge: &HashMap<[u32; 2], (Corner, Corner, u8)>) -> Vec<Face> {
    let mut normals: BTreeMap<u32, Vec3> = BTreeMap::new();
    for face in shell {
        let normal = normal(places, face.places);
        face.places.iter().for_each(|at| *normals.entry(*at).or_default() += normal);
    }
    let behind: HashMap<u32, u32> = normals
        .into_iter()
        .map(|(at, normal)| {
            places.push(places[at as usize] - normal.normalize_or_zero() * thick);
            (at, places.len() as u32 - 1)
        })
        .collect();
    let mut faces: Vec<Face> = shell
        .iter()
        .map(|face| {
            let mut face = *face;
            face.places = face.places.map(|at| behind[&at]);
            face.from = NEW;
            face.turn_over();
            face
        })
        .collect();
    for [a, b] in edges {
        let (at_b, at_a, slot) = at_edge.get(&[*b, *a]).copied().unwrap_or_default();
        let (c, d) = (behind[b], behind[a]);
        let normal = normal(places, [*a, *b, c]).normalize_or(Vec3::Y);
        let [a_, b_] = [at_a, at_b].map(|corner| Corner { normal, ..corner });
        faces.push(Face { places: [*a, *b, c], corners: [a_, b_, b_], slot, from: NEW });
        faces.push(Face { places: [*a, c, d], corners: [a_, b_, a_], slot, from: NEW });
    }
    faces
}

/// Closes the holes at `edges` with lids. Where those would be too large it does nothing, because it is a sheet.
fn with_lids(faces: &mut Vec<Face>, edges: &[[u32; 2]], places: &mut Vec<Vec3>) -> bool {
    let area: f32 = faces.iter().map(|face| normal(places, face.places).length()).sum();
    let (at_edge, before) = (at_edges(faces), places.len());
    let lids = rings(edges).and_then(|rings| {
        let mut lids = Vec::new();
        for ring in rings {
            let lid = lid(&ring, places, &at_edge);
            let wide: f32 = lid.iter().map(|face| normal(places, face.places).length()).sum();
            if wide > area * LID {
                return None;
            }
            lids.extend(lid);
        }
        Some(lids)
    });
    match lids {
        Some(lids) => faces.extend(lids),
        None => {
            places.truncate(before);
            return false;
        }
    }
    true
}

/// Gives a sheet its thickness.
fn with_back(faces: &mut Vec<Face>, edges: &[[u32; 2]], thick: f32, places: &mut Vec<Vec3>) {
    let more = back(faces, edges, thick, places, &at_edges(faces));
    faces.extend(more);
}

/// What the faces have at both ends of each of their edges.
fn at_edges(faces: &[Face]) -> HashMap<[u32; 2], (Corner, Corner, u8)> {
    let ends = |face: &Face| {
        let face = *face;
        (0..3).map(move |number| (face.edges()[number], (face.corners[number], face.corners[(number + 1) % 3], face.slot)))
    };
    faces.iter().flat_map(ends).collect()
}

/// Six times the volume within some faces. It is negative if they face inward.
pub(super) fn volume(faces: &[Face], places: &[Vec3]) -> f64 {
    let Some(first) = faces.first().map(|face| places[face.places[0] as usize]) else { return 0.0 };
    let corners = |face: &Face| face.places.map(|at| (places[at as usize] - first).as_dvec3());
    faces.iter().map(corners).map(|[a, b, c]| a.dot(b.cross(c))).sum()
}

/// Closes a shell without turning it over: what is open and faces inward, as the walls of a room do, is a sheet and gets its
/// thickness behind it. `None` if it can't be closed.
pub(super) fn close(mut faces: Vec<Face>, thick: f32, places: &mut Vec<Vec3>) -> Option<Vec<Face>> {
    /// A box a tenth of a millimetre wide would be more.
    const LEAST: f64 = 6e-12;
    let edges = open(&faces);
    if edges.is_empty() && volume(&faces, places) > LEAST {
        return Some(faces);
    }
    let (own, before) = (faces.len(), places.len());
    if edges.is_empty() || !with_lids(&mut faces, &edges, places) || volume(&faces, places) <= LEAST {
        faces.truncate(own);
        places.truncate(before);
        with_back(&mut faces, &edges, thick, places);
    }
    (open(&faces).is_empty() && volume(&faces, places) > LEAST).then_some(faces)
}

struct Shell {
    faces: Vec<Face>,
    volume: f64,
    low: Vec3,
    high: Vec3,
}

/// How far to move each shell so that no two of them have an edge at the same place. Boards that touch would be one body there,
/// with four faces at an edge, which can't be cut. A step is a sixteenth of a millimetre.
fn apart(shells: &[Shell], places: &[Vec3]) -> Vec<DVec3> {
    let grid = |at: u32| (places[at as usize].as_dvec3() * GRID).round().to_array().map(|v| v as i64);
    let mut taken: HashSet<[[i64; 3]; 2]> = HashSet::new();
    let edges = |shell: &Shell, by: [i64; 3]| -> Vec<[[i64; 3]; 2]> {
        let place = |at: u32| {
            let at = grid(at);
            [at[0] + by[0], at[1] + by[1], at[2] + by[2]]
        };
        shell.faces.iter().flat_map(Face::edges).map(|edge| edge.map(place)).collect()
    };
    shells
        .iter()
        .map(|shell| {
            // Each step goes another way, so that a row of boards doesn't move into the next one.
            let by = |step: i64| [step % 3 - step % 2, step % 5 - step % 3, step % 7 - step % 5];
            let free = (0..32).map(by).find(|by| edges(shell, *by).iter().all(|edge| !taken.contains(edge))).unwrap_or_default();
            taken.extend(edges(shell, free));
            DVec3::from(free.map(|steps| steps as f64)) / GRID
        })
        .collect()
}

/// A closed mesh of a model that isn't. Lengths are those in the world, and `thick` is what a sheet gets.
pub fn repair(mesh: &TriMesh, thick: f32) -> Result<TriMesh, PiecesError> {
    mesh.validate().map_err(|_| PiecesError::Flat)?;
    let (mut places, faces) = weld(mesh, WELD);
    let (mut all, mut lost, mut good) = (0.0f32, 0.0f32, Vec::<Shell>::new());
    for mut faces in shells(faces) {
        let area: f32 = faces.iter().map(|face| normal(&places, face.places).length()).sum();
        all += area;
        let mut edges = open(&faces);
        let whole = edges.is_empty();
        if !whole {
            if !with_lids(&mut faces, &edges, &mut places) {
                with_back(&mut faces, &edges, thick, &mut places);
            }
            edges = open(&faces);
        }
        let volume = volume(&faces, &places) / 6.0;
        // A box a tenth of a millimetre wide would be more.
        if !edges.is_empty() || !(volume.abs() > 1e-12) {
            lost += area;
            continue;
        }
        let corners = || faces.iter().flat_map(|face| face.places).map(|at| places[at as usize]);
        let (low, high) = corners().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)));
        if volume < 0.0 && !whole {
            faces.iter_mut().for_each(Face::turn_over);
        }
        good.push(Shell { faces, volume: if whole { volume } else { volume.abs() }, low, high });
    }
    if good.is_empty() || lost > all * LOST {
        let share = if all > 0.0 { (lost / all * 100.0).round() as i32 } else { 100 };
        return Err(PiecesError::Unrepaired(share));
    }
    // What is inside out is a room in a body around it, or was made the wrong way round.
    let rooms: Vec<bool> = good
        .iter()
        .map(|room| {
            let around = |body: &Shell| body.volume > 0.0 && body.low.cmplt(room.low).all() && body.high.cmpgt(room.high).all();
            room.volume < 0.0 && good.iter().any(around)
        })
        .collect();
    for (shell, _) in good.iter_mut().zip(rooms).filter(|(shell, is_room)| shell.volume < 0.0 && !is_room) {
        shell.faces.iter_mut().for_each(Face::turn_over);
    }

    let moved = apart(&good, &places);
    let mut out = TriMesh { slots: mesh.slots.clone(), colors: mesh.colors.as_ref().map(|_| Vec::new()), ..TriMesh::default() };
    let mut vertices = HashMap::new();
    for (shell, face) in good.iter().enumerate().flat_map(|(number, shell)| shell.faces.iter().map(move |face| (number, face))) {
        let mut triangle = [0; 3];
        for ((index, at), corner) in triangle.iter_mut().zip(face.places).zip(face.corners) {
            let key = (shell, at, corner.normal.to_array().map(f32::to_bits), corner.uv.to_array().map(f32::to_bits), corner.color);
            *index = *vertices.entry(key).or_insert_with(|| {
                out.positions.push((snapped(places[at as usize].as_dvec3()) + moved[shell]).as_vec3());
                out.normals.push(corner.normal);
                out.uvs.push(corner.uv);
                if let Some(colors) = &mut out.colors {
                    colors.push(corner.color);
                }
                out.positions.len() as u32 - 1
            });
        }
        out.indices.push(triangle);
        out.triangle_slots.push(face.slot);
    }
    Ok(out)
}
