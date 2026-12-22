//! Retained 2D triangle mesh primitive and ordered batch submission,
//! ported from C# `Horizon.Rendering.Primitives.Mesh2D`.

use crate::{BlendMode, Canvas, Color, Image, Rect};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Vec2};

/// A 2D vertex with position, normalized texture coordinate, and color.
///
/// Mirrors C# `Horizon.Rendering.Spriting.Data.Vertex2D`.
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct Vertex2D {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Default for Vertex2D {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0],
            uv: [0.0, 0.0],
            color: Color::WHITE.to_array(),
        }
    }
}

impl Vertex2D {
    pub fn new(position: Vec2, uv: Vec2, color: Color) -> Self {
        Self {
            position: position.to_array(),
            uv: uv.to_array(),
            color: color.to_array(),
        }
    }

    pub fn colored(position: Vec2, color: Color) -> Self {
        Self::new(position, Vec2::ZERO, color)
    }

    pub fn pos(position: Vec2) -> Self {
        Self::new(position, Vec2::ZERO, Color::WHITE)
    }

    pub fn position_vec(self) -> Vec2 {
        Vec2::from_array(self.position)
    }

    pub fn uv_vec(self) -> Vec2 {
        Vec2::from_array(self.uv)
    }

    pub fn color_value(self) -> Color {
        Color::rgba(self.color[0], self.color[1], self.color[2], self.color[3])
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let p = self.position_vec().lerp(other.position_vec(), t);
        let u = self.uv_vec().lerp(other.uv_vec(), t);
        let ca = self.color_value();
        let cb = other.color_value();
        let c = Color::rgba(
            ca.r + (cb.r - ca.r) * t,
            ca.g + (cb.g - ca.g) * t,
            ca.b + (cb.b - ca.b) * t,
            ca.a + (cb.a - ca.a) * t,
        );
        Self::new(p, u, c)
    }
}

/// Retained indexed triangle mesh in 2D with local transform, tint/opacity,
/// blend mode, clip region, depth ordering, and optional texture image.
#[derive(Clone, Debug)]
pub struct Mesh2D {
    vertices: Vec<Vertex2D>,
    indices: Vec<u32>,
    pub image: Option<Image>,
    pub transform: Affine2,
    pub color: Color,
    pub blend: BlendMode,
    pub clip: Option<Rect>,
    pub depth: f32,
    pub visible: bool,
}

impl Default for Mesh2D {
    fn default() -> Self {
        Self::new()
    }
}

impl Mesh2D {
    pub fn new() -> Self {
        Self {
            vertices: Vec::new(),
            indices: Vec::new(),
            image: None,
            transform: Affine2::IDENTITY,
            color: Color::WHITE,
            blend: BlendMode::Alpha,
            clip: None,
            depth: 0.0,
            visible: true,
        }
    }

    pub fn from_parts(vertices: Vec<Vertex2D>, indices: Vec<u32>) -> Self {
        let mut mesh = Self::new();
        mesh.vertices = vertices;
        mesh.indices = indices;
        mesh
    }

    pub fn with_image(mut self, image: Image) -> Self {
        self.image = Some(image);
        self
    }

    pub fn with_transform(mut self, transform: Affine2) -> Self {
        self.transform = transform;
        self
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.color.a = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub fn with_clip(mut self, clip: Option<Rect>) -> Self {
        self.clip = clip;
        self
    }

    pub fn with_depth(mut self, depth: f32) -> Self {
        self.depth = if depth.is_finite() { depth } else { 0.0 };
        self
    }

    pub fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Replaces the uploaded vertex and index buffers (mirrors C# `Mesh2D.Upload`).
    pub fn upload(&mut self, vertices: &[Vertex2D], indices: &[u32]) {
        self.vertices.clear();
        self.vertices.extend_from_slice(vertices);
        self.indices.clear();
        self.indices.extend_from_slice(indices);
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
    }

    pub fn reserve(&mut self, vertices: usize, indices: usize) {
        self.vertices.reserve(vertices);
        self.indices.reserve(indices);
    }

    pub fn vertices(&self) -> &[Vertex2D] {
        &self.vertices
    }

    pub fn vertices_mut(&mut self) -> &mut Vec<Vertex2D> {
        &mut self.vertices
    }

    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub fn indices_mut(&mut self) -> &mut Vec<u32> {
        &mut self.indices
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn index_count(&self) -> usize {
        self.indices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn is_empty(&self) -> bool {
        self.indices.len() < 3 || self.vertices.is_empty()
    }

    pub fn push_vertex(&mut self, vertex: Vertex2D) -> u32 {
        let idx = self.vertices.len() as u32;
        self.vertices.push(vertex);
        idx
    }

    pub fn push_triangle(&mut self, i0: u32, i1: u32, i2: u32) {
        self.indices.extend_from_slice(&[i0, i1, i2]);
    }

    pub fn push_triangle_verts(&mut self, a: Vertex2D, b: Vertex2D, c: Vertex2D) {
        let i0 = self.push_vertex(a);
        let i1 = self.push_vertex(b);
        let i2 = self.push_vertex(c);
        self.push_triangle(i0, i1, i2);
    }

    /// Appends two triangles forming quad `(a, b, c, d)` in winding order.
    pub fn push_quad(&mut self, a: Vertex2D, b: Vertex2D, c: Vertex2D, d: Vertex2D) {
        let i0 = self.push_vertex(a);
        let i1 = self.push_vertex(b);
        let i2 = self.push_vertex(c);
        let i3 = self.push_vertex(d);
        self.push_triangle(i0, i1, i2);
        self.push_triangle(i0, i2, i3);
    }

    pub fn push_rect(&mut self, rect: Rect, uv: Rect, color: Color) {
        if rect.is_empty() {
            return;
        }
        let p0 = rect.min();
        let p1 = Vec2::new(rect.right(), rect.y);
        let p2 = rect.max();
        let p3 = Vec2::new(rect.x, rect.bottom());
        let u0 = uv.min();
        let u1 = Vec2::new(uv.right(), uv.y);
        let u2 = uv.max();
        let u3 = Vec2::new(uv.x, uv.bottom());
        self.push_quad(
            Vertex2D::new(p0, u0, color),
            Vertex2D::new(p1, u1, color),
            Vertex2D::new(p2, u2, color),
            Vertex2D::new(p3, u3, color),
        );
    }

    pub fn push_fan(&mut self, center: Vertex2D, ring: &[Vertex2D], closed: bool) {
        if ring.len() < 2 {
            return;
        }
        let hub = self.push_vertex(center);
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(ring);
        for i in 0..ring.len() - 1 {
            self.push_triangle(hub, base + i as u32, base + i as u32 + 1);
        }
        if closed && ring.len() >= 3 {
            self.push_triangle(hub, base + (ring.len() as u32 - 1), base);
        }
    }

    /// Computes axis-aligned bounds after applying `self.transform`.
    pub fn bounds(&self) -> Option<Rect> {
        let mut first = true;
        let mut min = Vec2::ZERO;
        let mut max = Vec2::ZERO;
        for v in &self.vertices {
            let p = self.transform.transform_point2(v.position_vec());
            if !p.is_finite() {
                continue;
            }
            if first {
                min = p;
                max = p;
                first = false;
            } else {
                min = min.min(p);
                max = max.max(p);
            }
        }
        (!first).then(|| Rect::from_corners(min, max))
    }

    /// Emits this mesh into `canvas`, preserving transform, blend mode, clip, tint/opacity and
    /// indexed triangle order.
    ///
    /// With an image, an axis-aligned two-triangle quad whose uvs map linearly and whose vertex colors
    /// agree goes out as one sprite quad. Any other geometry goes through
    /// [`Canvas::fill_textured_triangles`] with its uvs and per-vertex colors. Without an image the
    /// vertex colors are filled with [`Canvas::fill_triangles`]. Under [`BlendMode::Premultiplied`]
    /// the vertex colors are premultiplied already, so `color` is applied premultiplied as well.
    pub fn draw(&self, canvas: &mut Canvas) {
        if !self.visible || self.is_empty() || self.color.a <= 0.0 {
            return;
        }
        let tint = if self.blend == BlendMode::Premultiplied {
            self.color.premultiplied()
        } else {
            self.color
        };
        let emit = |c: &mut Canvas| {
            c.blended(self.blend, |bc| {
                bc.transformed(self.transform, |tc| match &self.image {
                    Some(image) => {
                        if let Some(quad) = self.as_textured_quad() {
                            let tint = modulate_color(quad.color, tint);
                            if tint.a > 0.0 || self.blend == BlendMode::Premultiplied {
                                tc.sprite_uv(image, quad.uv_min, quad.uv_max, quad.rect, tint);
                            }
                        } else {
                            tc.fill_textured_triangles(image, &self.vertices, &self.indices, tint);
                        }
                    }
                    None => tc.fill_triangles(&self.vertices, &self.indices, tint),
                });
            });
        };

        if let Some(clip) = self.clip {
            canvas.clipped(clip, emit);
        } else {
            emit(canvas);
        }
    }

    /// Recognizes four vertices and six indices that make an axis-aligned rectangle of two triangles
    /// split along a diagonal, with one color and uvs that map linearly across it (mirrored or not).
    fn as_textured_quad(&self) -> Option<TexturedQuad> {
        if self.vertices.len() != 4 || self.indices.len() != 6 {
            return None;
        }
        let mut pmin = Vec2::splat(f32::INFINITY);
        let mut pmax = Vec2::splat(f32::NEG_INFINITY);
        for v in &self.vertices {
            let (p, u) = (v.position_vec(), v.uv_vec());
            if !p.is_finite() || !u.is_finite() {
                return None;
            }
            pmin = pmin.min(p);
            pmax = pmax.max(p);
        }
        let size = pmax - pmin;
        if size.min_element() <= 0.0 {
            return None;
        }
        let tol = 1e-4 * size.max_element().max(1.0);
        // Corner bits: 1 is the max x side, 2 the max y side. Each corner holds exactly one vertex.
        let mut corner_of = [0u8; 4];
        let mut uv = [Vec2::ZERO; 4];
        let mut seen = 0u8;
        for (i, v) in self.vertices.iter().enumerate() {
            let p = v.position_vec();
            let side = |value: f32, lo: f32, hi: f32| {
                if (value - lo).abs() <= tol {
                    Some(0u8)
                } else if (value - hi).abs() <= tol {
                    Some(1u8)
                } else {
                    None
                }
            };
            let corner = side(p.x, pmin.x, pmax.x)? | side(p.y, pmin.y, pmax.y)? << 1;
            if seen & (1 << corner) != 0 || v.color != self.vertices[0].color {
                return None;
            }
            seen |= 1 << corner;
            corner_of[i] = corner;
            uv[corner as usize] = v.uv_vec();
        }
        let (tl, br) = (uv[0], uv[3]);
        let uv_tol = 1e-5 * (tl.abs().max(br.abs()).max_element()).max(1.0);
        if uv[1].distance(Vec2::new(br.x, tl.y)) > uv_tol
            || uv[2].distance(Vec2::new(tl.x, br.y)) > uv_tol
        {
            return None;
        }
        let mut sets = [0u8; 2];
        for (k, tri) in self.indices.chunks_exact(3).enumerate() {
            for &i in tri {
                if i >= 4 {
                    return None;
                }
                let bit = 1 << i;
                if sets[k] & bit != 0 {
                    return None;
                }
                sets[k] |= bit;
            }
        }
        // Two different triangles of four vertices share two, which must be opposite corners
        // or the triangles overlap instead of covering the rectangle.
        let shared = sets[0] & sets[1];
        if sets[0] == sets[1] || shared.count_ones() != 2 {
            return None;
        }
        let mut shared_corners = (0..4)
            .filter(|i| shared & (1 << i) != 0)
            .map(|i| corner_of[i]);
        if shared_corners.next()? ^ shared_corners.next()? != 3 {
            return None;
        }
        Some(TexturedQuad {
            rect: Rect::from_corners(pmin, pmax),
            uv_min: tl,
            uv_max: br,
            color: self.vertices[0].color_value(),
        })
    }
}

/// A mesh that is a single sprite: the rectangle, the uvs at its top left and bottom right, its color.
struct TexturedQuad {
    rect: Rect,
    uv_min: Vec2,
    uv_max: Vec2,
    color: Color,
}

/// Ordered 2D batch of [`Mesh2D`] draws supporting stable depth layering
/// (higher `depth` draws later/on top while preserving submission order per depth).
#[derive(Clone, Debug, Default)]
pub struct MeshBatch2D {
    items: Vec<Mesh2D>,
    order: Vec<usize>,
}

impl MeshBatch2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn push(&mut self, mesh: Mesh2D) {
        self.items.push(mesh);
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Mesh2D> {
        self.items.iter()
    }

    /// Emits all visible meshes into `canvas`, sorted stably by ascending `depth`.
    pub fn flush(&mut self, canvas: &mut Canvas) {
        if self.items.is_empty() {
            return;
        }
        self.order.clear();
        self.order.extend(0..self.items.len());
        self.order.sort_by(|&a, &b| {
            let da = self.items[a].depth;
            let db = self.items[b].depth;
            da.total_cmp(&db).then_with(|| a.cmp(&b))
        });
        for &idx in &self.order {
            self.items[idx].draw(canvas);
        }
    }
}

fn modulate_color(a: Color, b: Color) -> Color {
    Color::rgba(a.r * b.r, a.g * b.g, a.b * b.b, a.a * b.a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_upload_builds_and_draws_into_canvas() {
        let mut mesh = Mesh2D::new()
            .with_depth(1.0)
            .with_opacity(0.5)
            .with_transform(Affine2::from_translation(Vec2::new(10.0, 20.0)));
        mesh.upload(
            &[
                Vertex2D::colored(Vec2::new(0.0, 0.0), Color::RED),
                Vertex2D::colored(Vec2::new(40.0, 0.0), Color::GREEN),
                Vertex2D::colored(Vec2::new(20.0, 30.0), Color::BLUE),
            ],
            &[0, 1, 2],
        );
        assert_eq!(mesh.triangle_count(), 1);
        let b = mesh.bounds().unwrap();
        assert!((b.min() - Vec2::new(10.0, 20.0)).length() < 1e-4);

        let mut canvas = Canvas::new();
        mesh.draw(&mut canvas);
        assert_eq!(canvas.mesh_vertex_count(), 3);
    }

    #[test]
    fn mesh_batch_preserves_stable_depth_order() {
        let mut batch = MeshBatch2D::new();
        let mut a = Mesh2D::new().with_depth(5.0);
        a.push_triangle_verts(
            Vertex2D::pos(Vec2::ZERO),
            Vertex2D::pos(Vec2::new(10.0, 0.0)),
            Vertex2D::pos(Vec2::new(0.0, 10.0)),
        );
        let mut b = Mesh2D::new().with_depth(-2.0);
        b.push_quad(
            Vertex2D::pos(Vec2::ZERO),
            Vertex2D::pos(Vec2::new(10.0, 0.0)),
            Vertex2D::pos(Vec2::new(10.0, 10.0)),
            Vertex2D::pos(Vec2::new(0.0, 10.0)),
        );
        batch.push(a);
        batch.push(b);

        let mut canvas = Canvas::new();
        batch.flush(&mut canvas);
        assert_eq!(canvas.mesh_vertex_count(), 9);
    }
}
