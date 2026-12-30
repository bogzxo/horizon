use std::collections::{BTreeMap, HashMap};

use glam::{Affine3A, Mat3, Quat, Vec2, Vec3};
use horizon_blockout3d::{
    BlockShape, BlockSpec,
    csg::{self, CsgOperand, CsgOperation},
};

use super::{
    EPS, EditError, Polygon, PolygonMesh, Selection, basis, edges, join_faces, normal, single_ring,
};

impl PolygonMesh {
    pub fn move_selection(&mut self, selection: Selection, offset: Vec3) -> Result<(), EditError> {
        let mut result = self.clone();
        for vertex in result.selection(selection)? {
            result.vertices[vertex as usize] += offset;
        }
        let mut faces = Vec::new();
        for face in &self.faces {
            let (_, triangles) = self.triangulate_face(face)?;
            let points = face
                .corners
                .iter()
                .map(|&i| result.vertices[i as usize])
                .collect::<Vec<_>>();
            let n = normal(&face.corners, &result.vertices).ok_or(EditError::Face)?;
            if points.iter().any(|p| (*p - points[0]).dot(n).abs() > EPS) {
                faces.extend(
                    triangles
                        .into_iter()
                        .map(|t| face.with_corners(t.map(|i| face.corners[i as usize]).to_vec())),
                );
            } else {
                faces.push(face.clone());
            }
        }
        result.faces = faces;
        self.commit(result)
    }

    /// Move a new cap along the normal, keeping the join to each neighbouring face.
    pub fn extrude(&mut self, face: usize, metres: f32) -> Result<(), EditError> {
        let n = self.face_normal(face).ok_or(EditError::Selection)?;
        if !metres.is_finite() || metres.abs() <= EPS {
            return Err(EditError::Distance);
        }
        let points = self.faces[face]
            .corners
            .iter()
            .map(|&i| self.vertices[i as usize] + n * metres)
            .collect::<Vec<_>>();
        self.extend_face(face, points)
    }

    pub fn inset(&mut self, index: usize, metres: f32) -> Result<(), EditError> {
        let n = self.face_normal(index).ok_or(EditError::Selection)?;
        if !metres.is_finite() || metres <= EPS {
            return Err(EditError::Distance);
        }
        let face = &self.faces[index];
        let points = face
            .corners
            .iter()
            .map(|&i| self.vertices[i as usize])
            .collect::<Vec<_>>();
        let mut inset = Vec::new();
        for (i, &b) in points.iter().enumerate() {
            let a = points[(i + points.len() - 1) % points.len()];
            let c = points[(i + 1) % points.len()];
            let left = n.cross((b - a).normalize());
            let right = n.cross((c - b).normalize());
            let bisector = (left + right).try_normalize().ok_or(EditError::Face)?;
            inset.push(b + bisector * (metres / bisector.dot(left)));
        }
        self.extend_face(index, inset)
    }

    fn extend_face(&mut self, index: usize, cap: Vec<Vec3>) -> Result<(), EditError> {
        let mut result = self.clone();
        let first = result.vertices.len() as u32;
        result.vertices.extend(cap);
        let polygon = &self.faces[index];
        let count = polygon.corners.len();
        result.faces[index].corners = (first..first + count as u32).collect();
        for (i, (&a, &b)) in edges(&polygon.corners).enumerate() {
            let ca = first + i as u32;
            let cb = first + ((i + 1) % count) as u32;
            result.faces.push(polygon.with_corners(vec![a, b, cb, ca]));
        }
        self.commit(result)
    }

    pub fn bevel(&mut self, a: u32, b: u32, metres: f32) -> Result<(), EditError> {
        if !metres.is_finite() || metres <= EPS {
            return Err(EditError::Distance);
        }
        let first = self.edge_face(a, b).ok_or(EditError::Selection)?;
        let second = self.edge_face(b, a).ok_or(EditError::Bevel)?;
        let at = |i: u32| self.vertices[i as usize];
        let n = |index| self.face_normal(index).ok_or(EditError::Bevel);
        if (at(b) - at(a))
            .normalize_or_zero()
            .cross(n(first)?)
            .dot(n(second)?)
            <= EPS
        {
            return Err(EditError::Bevel);
        }
        let a_faces = self.corner_faces(a);
        let b_faces = self.corner_faces(b);
        if a_faces.len() != 3 || b_faces.len() != 3 {
            return Err(EditError::Bevel);
        }
        let mut result = self.clone();
        let mut new_corner = |from, toward| {
            let edge: Vec3 = at(toward) - at(from);
            if metres >= edge.length() - EPS {
                return Err(EditError::Bevel);
            }
            let index = result.vertices.len() as u32;
            result.vertices.push(at(from) + edge.normalize() * metres);
            Ok(index)
        };
        let near = |face: usize, at, skip| {
            let (a, b) = neighbours(&self.faces[face].corners, at).ok_or(EditError::Bevel)?;
            if b == skip {
                Ok(a)
            } else if a == skip {
                Ok(b)
            } else {
                Err(EditError::Bevel)
            }
        };
        let a_first = near(first, a, b)?;
        let b_first = near(first, b, a)?;
        let a_second = near(second, a, b)?;
        let b_second = near(second, b, a)?;
        let af = new_corner(a, a_first)?;
        let bf = new_corner(b, b_first)?;
        let as_ = new_corner(a, a_second)?;
        let bs = new_corner(b, b_second)?;
        for (i, face) in result.faces.iter_mut().enumerate() {
            let source = &self.faces[i].corners;
            face.corners.clear();
            for &corner in source {
                match (i, corner) {
                    (i, at) if i == first && at == a => face.corners.push(af),
                    (i, at) if i == first && at == b => face.corners.push(bf),
                    (i, at) if i == second && at == a => face.corners.push(as_),
                    (i, at) if i == second && at == b => face.corners.push(bs),
                    (_, at) if at == a => {
                        let (previous, next) = neighbours(source, a).ok_or(EditError::Bevel)?;
                        face.corners.extend([
                            pick(previous, a_first, af, a_second, as_)?,
                            pick(next, a_first, af, a_second, as_)?,
                        ]);
                    }
                    (_, at) if at == b => {
                        let (previous, next) = neighbours(source, b).ok_or(EditError::Bevel)?;
                        face.corners.extend([
                            pick(previous, b_first, bf, b_second, bs)?,
                            pick(next, b_first, bf, b_second, bs)?,
                        ]);
                    }
                    _ => face.corners.push(corner),
                }
            }
        }
        let chamfer = self.faces[first].with_corners(vec![bf, af, as_, bs]);
        // Sometimes the chamfer's two ends are at different angles. Split that face along a diagonal.
        let n = normal(&chamfer.corners, &result.vertices).ok_or(EditError::Bevel)?;
        let origin = result.vertices[bf as usize];
        if chamfer
            .corners
            .iter()
            .any(|&i| (result.vertices[i as usize] - origin).dot(n).abs() > EPS)
        {
            result.faces.push(chamfer.with_corners(vec![bf, af, as_]));
            result.faces.push(chamfer.with_corners(vec![bf, as_, bs]));
        } else {
            result.faces.push(chamfer);
        }
        self.commit(result)
    }

    /// Keep the part on the opposite side of the given normal. The plane passes through `point`.
    pub fn cut(&mut self, point: Vec3, normal: Vec3, material: u8) -> Result<(), EditError> {
        let normal = normal.try_normalize().ok_or(EditError::Cut)?;
        let stock = self.triangulate()?;
        let radius = self
            .vertices
            .iter()
            .map(|p| p.distance(point))
            .fold(0.0_f32, f32::max)
            * 2.0;
        if !radius.is_finite()
            || !point.is_finite()
            || self
                .vertices
                .iter()
                .all(|p| (*p - point).dot(normal) <= EPS)
        {
            return Err(EditError::Cut);
        }
        let name = self
            .materials
            .get(material as usize)
            .ok_or(EditError::Material)?;
        let mut cube = BlockSpec {
            shape: BlockShape::Box,
            size: Vec3::splat(radius * 2.0),
        }
        .mesh();
        for slot in &mut cube.slots {
            slot.name.clone_from(name);
        }
        let frame = basis(normal);
        let rotation = Quat::from_mat3(&Mat3::from_cols(frame.u, frame.v, normal));
        let result = csg::combine(
            &stock,
            &[CsgOperand {
                name: "cut plane".into(),
                operation: CsgOperation::Subtract,
                mesh: cube,
                transform: Affine3A::from_rotation_translation(rotation, point + normal * radius),
            }],
        )
        .map_err(|_| EditError::Cut)?;
        let mut result = Self::from_triangles(&result)?;
        self.copy_uvs_to(&mut result);
        self.commit(result)
    }

    pub fn delete(&mut self, selection: Selection) -> Result<(), EditError> {
        let mut result = self.clone();
        match selection {
            Selection::Face(index) => {
                let face = result.faces.get(index).ok_or(EditError::Selection)?;
                let pair = edges(&face.corners)
                    .find_map(|(&a, &b)| {
                        let other = result.edge_face(b, a)?;
                        result
                            .dissolved(other, index)
                            .map(|polygon| (other, polygon))
                    })
                    .ok_or(EditError::Delete)?;
                result.faces[pair.0] = pair.1;
                result.faces.remove(index);
            }
            Selection::Edge(a, b) => {
                let first = self.edge_face(a, b).ok_or(EditError::Selection)?;
                let second = self.edge_face(b, a).ok_or(EditError::Delete)?;
                result.faces[first] = result.dissolved(first, second).ok_or(EditError::Delete)?;
                result.faces.remove(second);
            }
            Selection::Corner(at) => {
                let faces = self.corner_faces(at);
                if faces.len() < 3 || faces.iter().any(|&i| self.faces[i].corners.len() < 4) {
                    return Err(EditError::Delete);
                }
                let mut ring = BTreeMap::new();
                for &index in &faces {
                    let face = &mut result.faces[index];
                    let (before, after) = neighbours(&face.corners, at).ok_or(EditError::Delete)?;
                    face.corners.retain(|&i| i != at);
                    ring.insert(after, before);
                }
                if !single_ring(
                    &ring
                        .iter()
                        .map(|(&a, &b)| (a, b))
                        .collect::<HashMap<_, _>>(),
                ) {
                    return Err(EditError::Delete);
                }
                let start = *ring.first_key_value().ok_or(EditError::Delete)?.0;
                let mut cap = vec![start];
                let mut next = ring[&start];
                while next != start {
                    cap.push(next);
                    next = ring[&next];
                }
                result.faces.push(self.faces[faces[0]].with_corners(cap));
            }
        }
        self.commit(result)
    }

    pub fn material(
        &mut self,
        face: usize,
        material: u8,
        uv_size: Vec2,
        uv_turn: f32,
    ) -> Result<(), EditError> {
        if material as usize >= self.materials.len()
            || !uv_size.is_finite()
            || uv_size.min_element() <= EPS
            || !uv_turn.is_finite()
        {
            return Err(EditError::Material);
        }
        let target = self.faces.get_mut(face).ok_or(EditError::Selection)?;
        target.material = material;
        target.uv_size = uv_size;
        target.uv_turn = uv_turn.rem_euclid(360.0);
        Ok(())
    }

    pub fn selection(&self, selection: Selection) -> Result<Vec<u32>, EditError> {
        match selection {
            Selection::Face(index) => self
                .faces
                .get(index)
                .map(|f| f.corners.clone())
                .ok_or(EditError::Selection),
            Selection::Edge(a, b) if self.edge_face(a, b).is_some() => Ok(vec![a, b]),
            Selection::Corner(at) if self.vertices.get(at as usize).is_some() => Ok(vec![at]),
            _ => Err(EditError::Selection),
        }
    }

    fn dissolved(&self, a: usize, b: usize) -> Option<Polygon> {
        let face = &self.faces[a];
        let other = &self.faces[b];
        if face.material != other.material
            || face.uv_size != other.uv_size
            || face.uv_turn != other.uv_turn
        {
            return None;
        }
        let joined = face.with_corners(join_faces(&face.corners, &other.corners)?);
        self.triangulate_face(&joined).ok()?;
        Some(joined)
    }

    fn edge_face(&self, a: u32, b: u32) -> Option<usize> {
        self.faces
            .iter()
            .position(|face| edges(&face.corners).any(|(&x, &y)| (x, y) == (a, b)))
    }

    fn corner_faces(&self, at: u32) -> Vec<usize> {
        self.faces
            .iter()
            .enumerate()
            .filter_map(|(i, face)| face.corners.contains(&at).then_some(i))
            .collect()
    }

    fn commit(&mut self, mut result: Self) -> Result<(), EditError> {
        result.validate()?;
        result.compact();
        *self = result;
        Ok(())
    }

    fn copy_uvs_to(&self, result: &mut Self) {
        for index in 0..result.faces.len() {
            let Some(n) = result.face_normal(index) else {
                continue;
            };
            let face = &mut result.faces[index];
            let point = result.vertices[face.corners[0] as usize];
            let slot = &result.materials[face.material as usize];
            if let Some(source) = self.faces.iter().enumerate().find_map(|(i, original)| {
                let from = self.vertices[original.corners[0] as usize];
                (self.materials[original.material as usize] == *slot
                    && (point - from).dot(n).abs() <= EPS
                    && self
                        .face_normal(i)
                        .is_some_and(|normal| n.dot(normal) > 1.0 - EPS))
                .then_some(original)
            }) {
                face.uv_size = source.uv_size;
                face.uv_turn = source.uv_turn;
            }
        }
    }
}

fn neighbours(polygon: &[u32], corner: u32) -> Option<(u32, u32)> {
    let index = polygon.iter().position(|&v| v == corner)?;
    let count = polygon.len();
    Some((
        polygon[(index + count - 1) % count],
        polygon[(index + 1) % count],
    ))
}

fn pick(at: u32, a: u32, chosen_a: u32, b: u32, chosen_b: u32) -> Result<u32, EditError> {
    if at == a {
        Ok(chosen_a)
    } else if at == b {
        Ok(chosen_b)
    } else {
        Err(EditError::Bevel)
    }
}
