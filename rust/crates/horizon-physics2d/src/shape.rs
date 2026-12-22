use glam::Vec2;

use crate::body::BodyHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ColliderHandle {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl ColliderHandle {
    pub fn index(self) -> u32 {
        self.index
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Circle,
    Polygon,
    Capsule,
    Edge,
    Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ColliderRole {
    /// Solid collider participating in dynamic resolution.
    Solid,
    /// Sensor/trigger collider (overlap events, no solid response).
    Sensor,
    /// Shape used only for particle collision.
    Particle,
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ColliderShape {
    Rectangle {
        min: Vec2,
        max: Vec2,
    },
    Circle {
        center: Vec2,
        radius: f32,
    },
    Polygon {
        vertices: Vec<Vec2>,
        normals: Vec<Vec2>,
        min: Vec2,
        max: Vec2,
    },
    Capsule {
        a: Vec2,
        b: Vec2,
        radius: f32,
    },
    Edge {
        vertices: Vec<Vec2>,
        closed: bool,
        half_thickness: f32,
    },
    Outline {
        points: Vec<Vec2>,
    },
}

impl ColliderShape {
    pub fn rectangle(position: Vec2, size: Vec2) -> Self {
        let min = position;
        let max = position + size;
        Self::Rectangle { min, max }
    }

    pub fn circle(center: Vec2, radius: f32) -> Self {
        Self::Circle {
            center,
            radius: radius.max(0.0),
        }
    }

    pub fn capsule(a: Vec2, b: Vec2, radius: f32) -> Self {
        Self::Capsule {
            a,
            b,
            radius: radius.max(0.001),
        }
    }

    pub fn capsule_vertical(center: Vec2, width: f32, height: f32) -> Self {
        let radius = (width * 0.5).max(0.001);
        let half_seg = (height * 0.5 - radius).max(0.0);
        Self::Capsule {
            a: Vec2::new(center.x, center.y - half_seg),
            b: Vec2::new(center.x, center.y + half_seg),
            radius,
        }
    }

    pub fn edge(vertices: Vec<Vec2>, closed: bool, thickness: f32) -> Self {
        Self::Edge {
            vertices,
            closed,
            half_thickness: (thickness * 0.5).max(0.0),
        }
    }

    pub fn polygon(vertices: Vec<Vec2>) -> Option<Self> {
        if vertices.len() < 3 {
            return None;
        }
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        let mut signed_area2 = 0.0f32;
        for i in 0..vertices.len() {
            let a = vertices[i];
            let b = vertices[(i + 1) % vertices.len()];
            signed_area2 += a.x * b.y - b.x * a.y;
            min = min.min(a);
            max = max.max(a);
        }
        let sign = if signed_area2 >= 0.0 { 1.0 } else { -1.0 };
        let mut normals = Vec::with_capacity(vertices.len());
        for i in 0..vertices.len() {
            let edge = vertices[(i + 1) % vertices.len()] - vertices[i];
            let n = Vec2::new(edge.y * sign, -edge.x * sign);
            let len = n.length();
            normals.push(if len > 1e-6 { n / len } else { Vec2::Y });
        }
        Some(Self::Polygon {
            vertices,
            normals,
            min,
            max,
        })
    }

    pub fn polygon_box(center: Vec2, size: Vec2, rotation_radians: f32) -> Self {
        let half = size * 0.5;
        let (sin, cos) = rotation_radians.sin_cos();
        let rx = Vec2::new(cos * half.x, sin * half.x);
        let ry = Vec2::new(-sin * half.y, cos * half.y);
        let pts = vec![
            center - rx - ry,
            center + rx - ry,
            center + rx + ry,
            center - rx + ry,
        ];
        Self::polygon(pts).expect("box has 4 vertices")
    }

    pub fn slope(origin: Vec2, width: f32, height: f32, rises_right: bool) -> Self {
        let pts = if rises_right {
            vec![
                origin,
                Vec2::new(origin.x + width, origin.y),
                Vec2::new(origin.x + width, origin.y + height),
            ]
        } else {
            vec![
                origin,
                Vec2::new(origin.x + width, origin.y),
                Vec2::new(origin.x, origin.y + height),
            ]
        };
        Self::polygon(pts).expect("triangle has 3 vertices")
    }

    pub fn outline(points: Vec<Vec2>) -> Self {
        Self::Outline { points }
    }

    pub fn kind(&self) -> ShapeKind {
        match self {
            Self::Rectangle { .. } => ShapeKind::Rectangle,
            Self::Circle { .. } => ShapeKind::Circle,
            Self::Polygon { .. } => ShapeKind::Polygon,
            Self::Capsule { .. } => ShapeKind::Capsule,
            Self::Edge { .. } => ShapeKind::Edge,
            Self::Outline { .. } => ShapeKind::Outline,
        }
    }

    pub fn local_bounds(&self) -> Option<(Vec2, Vec2)> {
        match self {
            Self::Rectangle { min, max } => Some((*min, *max)),
            Self::Circle { center, radius } => Some((
                *center - Vec2::splat(*radius),
                *center + Vec2::splat(*radius),
            )),
            Self::Polygon { min, max, .. } => Some((*min, *max)),
            Self::Capsule { a, b, radius } => {
                let pad = Vec2::splat(*radius);
                Some((a.min(*b) - pad, a.max(*b) + pad))
            }
            Self::Edge {
                vertices,
                half_thickness,
                ..
            } => {
                if vertices.is_empty() {
                    return None;
                }
                let mut min = Vec2::splat(f32::MAX);
                let mut max = Vec2::splat(f32::MIN);
                for v in vertices {
                    min = min.min(*v);
                    max = max.max(*v);
                }
                let pad = Vec2::splat(*half_thickness);
                Some((min - pad, max + pad))
            }
            Self::Outline { points } => {
                let mut min = Vec2::splat(f32::MAX);
                let mut max = Vec2::splat(f32::MIN);
                let count = points.len() & !1;
                if count == 0 {
                    return None;
                }
                for p in &points[..count] {
                    min = min.min(*p);
                    max = max.max(*p);
                }
                Some((min, max))
            }
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Collider {
    pub(crate) handle: ColliderHandle,
    pub(crate) body: BodyHandle,
    pub(crate) shape: ColliderShape,
    pub(crate) role: ColliderRole,
    pub(crate) tag: String,
    pub(crate) one_way: bool,
    pub(crate) is_touching: bool,
    pub(crate) active_contacts: Vec<ColliderHandle>,
    pub(crate) serial: u64,
    /// Its convex pieces in rapier.
    pub(crate) parts: Vec<rapier2d::geometry::ColliderHandle>,
    /// The shape changed since rapier last heard of it.
    pub(crate) touched: bool,
}

impl Collider {
    pub fn handle(&self) -> ColliderHandle {
        self.handle
    }
    pub fn body(&self) -> BodyHandle {
        self.body
    }
    pub fn shape(&self) -> &ColliderShape {
        &self.shape
    }
    pub fn shape_mut(&mut self) -> &mut ColliderShape {
        &mut self.shape
    }
    pub fn role(&self) -> ColliderRole {
        self.role
    }
    pub fn tag(&self) -> &str {
        &self.tag
    }
    pub fn is_one_way(&self) -> bool {
        self.one_way
    }
    pub fn is_touching(&self) -> bool {
        self.is_touching
    }
    pub fn active_contacts(&self) -> &[ColliderHandle] {
        &self.active_contacts
    }
}

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Contact2D {
    pub other_body: BodyHandle,
    pub local_collider: ColliderHandle,
    pub other_collider: ColliderHandle,
    pub point: Vec2,
    pub normal: Vec2,
    pub is_trigger: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RaycastHit2D {
    pub body: BodyHandle,
    pub collider: ColliderHandle,
    pub point: Vec2,
    pub normal: Vec2,
    pub distance: f32,
    pub fraction: f32,
}
