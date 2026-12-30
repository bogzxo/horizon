use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use glam::{DVec3, Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};
use serde::{Deserialize, Serialize};

use crate::mesh::{coordinate_precision, edges, face};

mod tools;

const EPS: f32 = 0.0001;
const MAX_VERTICES: usize = 16_384;
const MAX_CORNERS: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolygonMesh {
    pub vertices: Vec<Vec3>,
    pub faces: Vec<Polygon>,
    pub materials: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Polygon {
    /// Ordered around the face, counterclockwise as seen from outside the block.
    pub corners: Vec<u32>,
    pub material: u8,
    /// Metres covered by one repeat.
    pub uv_size: Vec2,
    /// Texture rotation in degrees.
    pub uv_turn: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Face(usize),
    Edge(u32, u32),
    Corner(u32),
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error("a block must be a closed shape without gaps")]
    Open,
    #[error("the edit makes faces cross each other")]
    Intersection,
    #[error("a face needs three or more corners on a plane")]
    Face,
    #[error("the selected face, edge or corner is missing")]
    Selection,
    #[error("this tool needs a positive distance")]
    Distance,
    #[error("only a convex edge with three faces at each end can be bevelled")]
    Bevel,
    #[error("Delete needs a corner that can be closed or coplanar faces that can be joined")]
    Delete,
    #[error("the cut does not leave a closed block")]
    Cut,
    #[error("the block exceeds the limit of 16384 vertices or 65536 face corners")]
    Limit,
    #[error("the material or its UV settings are invalid")]
    Material,
}

impl Polygon {
    fn new(corners: Vec<u32>, material: u8) -> Self {
        Self {
            corners,
            material,
            uv_size: Vec2::ONE,
            uv_turn: 0.0,
        }
    }

    fn with_corners(&self, corners: Vec<u32>) -> Self {
        Self {
            corners,
            ..self.clone()
        }
    }
}

impl PolygonMesh {
    pub fn from_triangles(source: &TriMesh) -> Result<Self, EditError> {
        source.validate().map_err(|_| EditError::Face)?;
        let mut key = HashMap::new();
        let mut vertices = Vec::new();
        let weld = source
            .positions
            .iter()
            .map(|&p| {
                let key_point = ((p.as_dvec3() / f64::from(EPS)).round()).as_i64vec3();
                *key.entry(key_point).or_insert_with(|| {
                    let index = vertices.len() as u32;
                    vertices.push(p);
                    index
                })
            })
            .collect::<Vec<_>>();
        let faces = source
            .indices
            .iter()
            .zip(&source.triangle_slots)
            .filter_map(|(t, &material)| {
                let [a, b, c] = t.map(|i| weld[i as usize]);
                (a != b && a != c && b != c).then(|| Polygon::new(vec![a, b, c], material))
            })
            .collect::<Vec<_>>();
        let materials = source.slots.iter().map(|slot| slot.name.clone()).collect();
        let mut mesh = Self {
            vertices,
            faces,
            materials,
        };
        mesh.merge_planes();
        mesh.compact();
        if let Err(why) = mesh.validate() {
            if !matches!(why, EditError::Intersection | EditError::Open)
                || !mesh.split_joined_edges()
                || mesh.validate().is_err()
            {
                return Err(why);
            }
        }
        Ok(mesh)
    }

    pub fn triangulate(&self) -> Result<TriMesh, EditError> {
        self.validate()?;
        let mut mesh = TriMesh {
            slots: self
                .materials
                .iter()
                .cloned()
                .map(MaterialSlot::opaque)
                .collect(),
            ..TriMesh::default()
        };
        for polygon in &self.faces {
            let (normal, triangles) = self.triangulate_face(polygon)?;
            let points = polygon
                .corners
                .iter()
                .map(|&i| self.vertices[i as usize])
                .collect::<Vec<_>>();
            let uv_basis = basis(normal);
            let uv = |p| {
                let uv = uv_basis.project(p);
                let (sin, cos) = polygon.uv_turn.to_radians().sin_cos();
                Vec2::new(cos * uv.x - sin * uv.y, sin * uv.x + cos * uv.y) / polygon.uv_size
            };
            face(&mut mesh, &points, normal, uv, triangles, polygon.material);
        }
        Ok(mesh)
    }

    pub fn validate(&self) -> Result<(), EditError> {
        if self.vertices.len() > MAX_VERTICES
            || self
                .faces
                .iter()
                .map(|face| face.corners.len())
                .sum::<usize>()
                > MAX_CORNERS
        {
            return Err(EditError::Limit);
        }
        if self.faces.is_empty()
            || self
                .vertices
                .iter()
                .any(|p| !p.is_finite() || p.abs().max_element() > 100_000.0)
        {
            return Err(EditError::Open);
        }
        let mut incidence = HashMap::new();
        let mut links = HashMap::<u32, HashMap<u32, u32>>::new();
        let mut triangles = Vec::new();
        let mut order = Vec::new();
        let mut volume = 0.0f64;
        let origin = self
            .vertices
            .first()
            .copied()
            .unwrap_or_default()
            .as_dvec3();
        for (index, face) in self.faces.iter().enumerate() {
            if face.material as usize >= self.materials.len()
                || self.materials.len() > 256
                || !face.uv_size.is_finite()
                || face.uv_size.min_element() <= EPS
                || !face.uv_turn.is_finite()
            {
                return Err(EditError::Material);
            }
            let (_, local) = self.triangulate_face(face)?;
            for (&a, &b) in edges(&face.corners) {
                if incidence.insert((a, b), index).is_some() {
                    return Err(EditError::Open);
                }
            }
            let count = face.corners.len();
            for (i, &a) in face.corners.iter().enumerate() {
                let b = face.corners[(i + 1) % count];
                let c = face.corners[(i + 2) % count];
                if links.entry(b).or_default().insert(a, c).is_some() {
                    return Err(EditError::Open);
                }
            }
            for tri in local {
                let ids = tri.map(|i| face.corners[i as usize]);
                let points = ids.map(|i| self.vertices[i as usize]);
                let [a, b, c] = points.map(|p| p.as_dvec3() - origin);
                volume += a.dot(b.cross(c));
                let [a, b, c] = points;
                let low = a.min(b).min(c);
                let high = a.max(b).max(c);
                order.push((low, high, triangles.len()));
                triangles.push(FaceTriangle {
                    face: index,
                    ids,
                    points,
                });
            }
        }
        if volume <= f64::from(EPS).powi(3)
            || incidence
                .keys()
                .any(|&(a, b)| !incidence.contains_key(&(b, a)))
            || links.values().any(|ring| !single_ring(ring))
        {
            return Err(EditError::Open);
        }
        order.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        for (index, &(low, high, a)) in order.iter().enumerate() {
            for &(next_low, next_high, b) in order[index + 1..]
                .iter()
                .take_while(|(p, ..)| p.x <= high.x + EPS)
            {
                let a = &triangles[a];
                let b = &triangles[b];
                if a.face != b.face
                    && (next_low - high).max_element() <= EPS
                    && (low - next_high).max_element() <= EPS
                    && a.crosses(b)
                {
                    return Err(EditError::Intersection);
                }
            }
        }
        Ok(())
    }

    pub fn face_normal(&self, index: usize) -> Option<Vec3> {
        normal(&self.faces.get(index)?.corners, &self.vertices)
    }

    fn triangulate_face(&self, polygon: &Polygon) -> Result<(Vec3, Vec<[u32; 3]>), EditError> {
        let ids = &polygon.corners;
        let unshared = ids.iter().copied().collect::<HashSet<_>>();
        if ids.len() < 3 || ids.len() != unshared.len() {
            return Err(EditError::Face);
        }
        let origin = *self.vertices.get(ids[0] as usize).ok_or(EditError::Face)?;
        let normal = normal(ids, &self.vertices).ok_or(EditError::Face)?;
        let basis = basis(normal);
        let mut flat = Vec::with_capacity(ids.len());
        for &i in ids {
            let p = self.vertices[i as usize] - origin;
            if normal.dot(p).abs() > EPS {
                return Err(EditError::Face);
            }
            flat.push(basis.project(p));
        }
        if !simple_polygon(&flat) {
            return Err(EditError::Intersection);
        }
        let mut indices = Vec::<u32>::new();
        earcut::Earcut::new().earcut(flat.iter().map(|p| p.to_array()), &[], &mut indices);
        let mut triangles = indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]];
                let cross = (flat[b as usize] - flat[a as usize])
                    .perp_dot(flat[c as usize] - flat[a as usize]);
                if cross > 0.0 { [a, b, c] } else { [a, c, b] }
            })
            .collect::<Vec<_>>();
        // Earcut may skip a collinear point. Put it back so a face next to this one shares its edges.
        split_collinear(&flat, &mut triangles);
        if triangles.len() != flat.len() - 2 {
            return Err(EditError::Face);
        }
        Ok((normal, triangles))
    }

    fn merge_planes(&mut self) {
        let mut index = 0;
        while index < self.faces.len() {
            let face = &self.faces[index];
            let Some(n) = self.face_normal(index) else {
                index += 1;
                continue;
            };
            let origin = self.vertices[face.corners[0] as usize];
            let pair = self
                .faces
                .iter()
                .enumerate()
                .skip(index + 1)
                .find_map(|(j, candidate)| {
                    if candidate.material != face.material
                        || candidate
                            .corners
                            .iter()
                            .any(|&v| (self.vertices[v as usize] - origin).dot(n).abs() > EPS)
                    {
                        return None;
                    }
                    let combined = join_faces(&face.corners, &candidate.corners)?;
                    let polygon = face.with_corners(combined);
                    self.triangulate_face(&polygon)
                        .is_ok()
                        .then_some((j, polygon))
                });
            if let Some((j, polygon)) = pair {
                self.faces[index] = polygon;
                self.faces.remove(j);
            } else {
                index += 1;
            }
        }
    }

    fn compact(&mut self) {
        let mut ids = vec![u32::MAX; self.vertices.len()];
        let mut vertices = Vec::new();
        for face in &mut self.faces {
            for id in &mut face.corners {
                let index = &mut ids[*id as usize];
                if *index == u32::MAX {
                    *index = vertices.len() as u32;
                    vertices.push(self.vertices[*id as usize]);
                }
                *id = *index;
            }
        }
        self.vertices = vertices;
    }

    /// A cut may leave a short edge ending partway along another edge of the same surface.
    /// Only vertices already connected to an endpoint are candidates. The normal topology
    /// and contact tests still have to accept the result.
    fn split_joined_edges(&mut self) -> bool {
        let mut joined = vec![Vec::new(); self.vertices.len()];
        for face in &self.faces {
            for (&a, &b) in edges(&face.corners) {
                joined[a as usize].push(b);
                joined[b as usize].push(a);
            }
        }
        for neighbours in &mut joined {
            neighbours.sort_unstable();
            neighbours.dedup();
        }
        let mut added = false;
        let mut between = Vec::new();
        for face in &mut self.faces {
            let mut boundary = Vec::with_capacity(face.corners.len());
            for (&a, &b) in edges(&face.corners) {
                boundary.push(a);
                let p = self.vertices[a as usize].as_dvec3();
                let q = self.vertices[b as usize].as_dvec3();
                let edge = q - p;
                let length = edge.length();
                let direction = edge / length;
                for &i in joined[a as usize].iter().chain(&joined[b as usize]) {
                    if face.corners.contains(&i) {
                        continue;
                    }
                    let r = self.vertices[i as usize].as_dvec3();
                    let scale = p.abs().max(q.abs()).max(r.abs()).max_element() as f32;
                    let tolerance = coordinate_precision(scale);
                    let distance = direction.dot(r - p);
                    if distance > tolerance && distance < length - tolerance
                        && direction.cross(r - p).length() <= tolerance
                    {
                        between.push((distance, i));
                    }
                }
                between.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                between.dedup_by_key(|entry| entry.1);
                boundary.extend(between.drain(..).map(|(_, i)| i));
            }
            if boundary.len() > face.corners.len() {
                face.corners = boundary;
                added = true;
            }
        }
        added
    }
}

fn join_faces(a: &[u32], b: &[u32]) -> Option<Vec<u32>> {
    let mut edge_set = BTreeSet::new();
    let mut joined = false;
    for (&a, &b) in edges(a).chain(edges(b)) {
        if edge_set.remove(&(b, a)) {
            joined = true;
        } else if !edge_set.insert((a, b)) {
            return None;
        }
    }
    let boundary = edge_set.iter().copied().collect::<BTreeMap<_, _>>();
    if boundary.len() != edge_set.len() {
        return None;
    }
    let start = *boundary.first_key_value()?.0;
    if !joined || !single_ring(&boundary.iter().map(|(&a, &b)| (a, b)).collect()) {
        return None;
    }
    let mut face = vec![start];
    let mut next = boundary[&start];
    while next != start {
        face.push(next);
        next = boundary[&next];
    }
    Some(face)
}

fn single_ring(ring: &HashMap<u32, u32>) -> bool {
    let Some(&first) = ring.keys().next() else {
        return false;
    };
    let mut next = first;
    for i in 0..ring.len() {
        let Some(&found) = ring.get(&next) else {
            return false;
        };
        next = found;
        if next == first {
            return i + 1 == ring.len();
        }
    }
    false
}

fn normal(ids: &[u32], vertices: &[Vec3]) -> Option<Vec3> {
    let origin = *vertices.get(*ids.first()? as usize)?;
    edges(ids)
        .try_fold(Vec3::ZERO, |sum, (&a, &b)| {
            Some(
                sum + (*vertices.get(a as usize)? - origin)
                    .cross(*vertices.get(b as usize)? - origin),
            )
        })?
        .try_normalize()
}

struct Basis {
    u: Vec3,
    v: Vec3,
}

impl Basis {
    fn project(&self, p: Vec3) -> Vec2 {
        Vec2::new(p.dot(self.u), p.dot(self.v))
    }
}

fn basis(normal: Vec3) -> Basis {
    let abs = normal.abs();
    let axis = if abs.y >= abs.x.max(abs.z) {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let u = axis.cross(normal).normalize_or_zero();
    Basis {
        u,
        v: normal.cross(u),
    }
}

fn simple_polygon(flat: &[Vec2]) -> bool {
    let segments = edges(flat).collect::<Vec<_>>();
    segments.iter().enumerate().all(|(i, &(&a, &b))| {
        a.distance_squared(b) > EPS * EPS
            && segments
                .iter()
                .enumerate()
                .skip(i + 2)
                .filter(|&(j, _)| i != 0 || j + 1 != segments.len())
                .all(|(_, &(&c, &d))| !crossing_2d(a, b, c, d))
    })
}

fn crossing_2d(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    if (a.min(b).max(c.min(d)) - a.max(b).min(c.max(d))).max_element() > EPS {
        return false;
    }
    let side = |a: Vec2, b: Vec2, p: Vec2| (b - a).normalize_or_zero().perp_dot(p - a);
    let sides = |a, b, c, d| {
        let x = side(a, b, c);
        let y = side(a, b, d);
        (x <= EPS && y >= -EPS) || (y <= EPS && x >= -EPS)
    };
    sides(a, b, c, d) && sides(c, d, a, b)
}

fn split_collinear(flat: &[Vec2], triangles: &mut Vec<[u32; 3]>) {
    let present = triangles.iter().flatten().copied().collect::<HashSet<_>>();
    for at in (0..flat.len() as u32).filter(|i| !present.contains(i)) {
        let p = flat[at as usize];
        let edge = triangles.iter().enumerate().find_map(|(index, tri)| {
            (0..3).find_map(|i| {
                let [a, b, c] = [tri[i], tri[(i + 1) % 3], tri[(i + 2) % 3]];
                let (u, v) = (flat[a as usize], flat[b as usize]);
                let along = (v - u).normalize_or_zero();
                let distance = along.dot(p - u);
                (distance > EPS
                    && distance < u.distance(v) - EPS
                    && along.perp_dot(p - u).abs() < EPS)
                    .then_some((index, a, b, c))
            })
        });
        if let Some((index, a, b, c)) = edge {
            triangles[index] = [a, at, c];
            triangles.push([at, b, c]);
        }
    }
}

struct FaceTriangle {
    face: usize,
    ids: [u32; 3],
    points: [Vec3; 3],
}

impl FaceTriangle {
    fn crosses(&self, other: &Self) -> bool {
        if self.ids.iter().all(|id| other.ids.contains(id)) {
            return true;
        }
        self.edge_crosses(other) || other.edge_crosses(self)
    }

    fn edge_crosses(&self, other: &Self) -> bool {
        // Test actual contact in double precision. The coarser weld tolerance can
        // reach across the empty space next to a thin triangle.
        let scale = self.points.iter().chain(&other.points)
            .map(|p| p.abs().max_element())
            .fold(0.0, f32::max);
        let contact = coordinate_precision(scale);
        let triangle = other.points.map(|p| p.as_dvec3());
        let [a, b, c] = triangle;
        let n = (b - a).cross(c - a).normalize_or_zero();
        let side = |u: DVec3, v: DVec3, p: DVec3| n.dot((v - u).normalize_or_zero().cross(p - u));
        let sides = |p| [(a, b), (b, c), (c, a)].map(|(u, v)| side(u, v, p));
        let opposite = |p, q| (p < -contact && q > contact) || (p > contact && q < -contact);
        for ((&p, &q), (&pi, &qi)) in edges(&self.points).zip(edges(&self.ids)) {
            if other.ids.contains(&pi) && other.ids.contains(&qi) {
                continue;
            }
            let (p, q) = (p.as_dvec3(), q.as_dvec3());
            let p_side = (p - a).dot(n);
            let q_side = (q - a).dot(n);
            if p_side.abs() <= contact && q_side.abs() <= contact {
                let proper_crossing = edges(&triangle).any(|(&u, &v)| {
                    opposite(side(p, q, u), side(p, q, v))
                        && opposite(side(u, v, p), side(u, v, q))
                });
                let inside = |point| sides(point).into_iter().all(|value| value >= -contact);
                if proper_crossing
                    || (!other.ids.contains(&pi) && inside(p))
                    || (!other.ids.contains(&qi) && inside(q))
                    || sides((p + q) * 0.5).into_iter().all(|value| value > contact)
                {
                    return true;
                }
            } else if p_side.signum() != q_side.signum() || p_side == 0.0 || q_side == 0.0 {
                let hit = p.lerp(q, p_side / (p_side - q_side));
                let shared = self.ids.iter().zip(self.points).any(|(id, common)| {
                    other.ids.contains(id) && hit.distance(common.as_dvec3()) <= contact
                });
                if !shared && sides(hit).into_iter().all(|value| value >= -contact) {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use glam::{Vec2, Vec3};
    use horizon_blockout3d::{BlockShape, BlockSpec};

    use super::{PolygonMesh, Selection};

    fn cube() -> PolygonMesh {
        let cube = BlockSpec {
            shape: BlockShape::Box,
            size: Vec3::splat(2.0),
        }
        .mesh();
        PolygonMesh::from_triangles(&cube).unwrap()
    }

    #[test]
    fn a_known_corner_on_a_shared_edge_is_inserted_on_both_sides() {
        let mut mesh = cube();
        let [a, b, ..] = mesh.faces[0].corners.as_slice() else { panic!("the face has an edge") };
        let (a, b) = (*a, *b);
        let midpoint = mesh.vertices.len() as u32;
        mesh.vertices.push(mesh.vertices[a as usize].lerp(mesh.vertices[b as usize], 0.5));
        mesh.faces[0].corners.insert(1, midpoint);
        assert_eq!(mesh.validate(), Err(super::EditError::Open));
        assert!(mesh.split_joined_edges());
        mesh.validate().unwrap();
        assert!(mesh.faces.iter().filter(|face| face.corners.contains(&midpoint)).count() == 2);
    }

    #[test]
    fn coplanar_triangles_become_six_quads_and_edit_as_a_solid() {
        let mut mesh = cube();
        assert_eq!(mesh.faces.len(), 6);
        assert!(mesh.faces.iter().all(|face| face.corners.len() == 4));
        let front = (0..mesh.faces.len())
            .find(|&i| mesh.face_normal(i) == Some(Vec3::Z))
            .unwrap();
        mesh.inset(front, 0.2).unwrap();
        mesh.extrude(front, 0.5).unwrap();
        let [corner, ..] = mesh.faces[front].corners.as_slice() else {
            unreachable!()
        };
        mesh.move_selection(Selection::Corner(*corner), Vec3::new(0.0, 0.1, 0.1))
            .unwrap();
        mesh.triangulate().unwrap().validate().unwrap();
        assert!(mesh.faces.len() > 10);
    }

    #[test]
    fn two_convex_edges_bevel_and_invalid_edit_leaves_the_previous_shape_intact() {
        let mut mesh = cube();
        for _ in 0..2 {
            let live = mesh
                .faces
                .iter()
                .flat_map(|face| super::edges(&face.corners))
                .map(|(&a, &b)| (a, b))
                .collect::<Vec<_>>();
            assert!(live.into_iter().any(|(a, b)| mesh.bevel(a, b, 0.2).is_ok()));
        }
        let old = mesh.clone();
        assert!(
            mesh.move_selection(Selection::Corner(0), Vec3::splat(f32::NAN))
                .is_err()
        );
        assert_eq!(mesh, old);
    }

    #[test]
    fn cut_keeps_the_closed_side_and_delete_corner_caps_the_hole() {
        let mut mesh = cube();
        mesh.delete(Selection::Corner(0)).unwrap();
        assert_eq!(mesh.vertices.len(), 7);
        mesh.cut(Vec3::ZERO, Vec3::X, 0).unwrap();
        mesh.material(0, 0, Vec2::splat(2.0), 45.0).unwrap();
        let result = mesh.triangulate().unwrap();
        assert!(result.bounds().unwrap().1.x < 0.001);
    }

    #[test]
    fn overlapping_closed_shells_fail_validation() {
        let mut mesh = cube();
        let b = cube();
        let start = mesh.vertices.len() as u32;
        mesh.vertices
            .extend(b.vertices.into_iter().map(|p| p + Vec3::splat(0.5)));
        mesh.faces.extend(b.faces.into_iter().map(|f| {
            let corners = f.corners.iter().map(|v| v + start).collect();
            f.with_corners(corners)
        }));
        assert_eq!(mesh.validate(), Err(super::EditError::Intersection));
    }
}
