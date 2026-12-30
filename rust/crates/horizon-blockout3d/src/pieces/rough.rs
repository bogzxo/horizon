//! What the faces of a crack look like.

use std::collections::HashMap;

use glam::{DVec3, Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};

use super::cells::{Cell, Strewn, mix};
use super::{Cutting, Pattern};
use crate::csg::GRID;

/// A side is divided into so many parts of a usual piece.
const PARTS: f64 = 5.0;
/// An edge is divided into no more than so many, and a side into no more rings.
const MOST: f64 = 8.0;

/// How the space is bent before it is cut. It is the same for both sides of a crack.
pub struct Look {
    seed: u64,
    /// Metres by which it is bent at most, in all directions.
    height: f64,
    /// The same along the grain only.
    jagged: f64,
    grain: Option<DVec3>,
    /// Metres from one bump to the next.
    width: f64,
    /// Metres between two corners.
    step: f64,
}

impl Look {
    pub fn new(cutting: &Cutting, strewn: &Strewn) -> Self {
        let usual = strewn.usual;
        let (height, jagged) = match cutting.pattern {
            Pattern::Lumps => (0.07, 0.0),
            Pattern::Splinters => (0.015, 0.35),
            Pattern::Shards => (0.0, 0.0),
            Pattern::Crumbs => (0.11, 0.0),
        };
        Self {
            seed: u64::from(cutting.seed) << 32 | 0x6b43,
            height: height * usual,
            jagged: jagged * usual,
            grain: strewn.grain,
            width: usual * 0.55,
            step: usual / PARTS,
        }
    }

    /// Metres by which a cell may come out larger than it is, with some more.
    pub fn reach(&self) -> f64 {
        (self.height + self.jagged) * 2.0 + self.step + 0.01
    }

    fn is_flat(&self) -> bool {
        self.height == 0.0 && self.jagged == 0.0
    }

    fn bent(&self, p: DVec3) -> DVec3 {
        let mut to = p;
        if self.height > 0.0 {
            // Large bumps, and small ones on them.
            let bump = |channel| self.noise(p / self.width, channel) * 0.7 + self.noise(p / self.width * 2.7, channel + 3) * 0.3;
            to += DVec3::new(bump(0), bump(1), bump(2)) * self.height;
        }
        if let Some(grain) = self.grain {
            // Across the grain it goes up and down quickly, and along it hardly changes, so fibres stand out.
            let along = grain.dot(p);
            let across = (p - grain * along) / (self.width * 0.45) + grain * along / (self.width * 4.0);
            to += grain * (self.noise(across, 6) * self.jagged);
        }
        to
    }

    fn noise(&self, p: DVec3, channel: u64) -> f64 {
        noise(self.seed, p, channel)
    }

    /// The cell as a closed mesh with a slot for each side, in their order. With `rough` its sides are bent.
    pub fn mesh(&self, cell: &Cell, rough: bool) -> TriMesh {
        let rough = rough && !self.is_flat();
        let body = &cell.body;
        let mut mesh = TriMesh::default();
        for (number, side) in body.sides.iter().enumerate() {
            mesh.slots.push(MaterialSlot::opaque(format!("\u{0}side {number}")));
            let corners: Vec<DVec3> = side.corners.iter().map(|corner| body.points[*corner as usize]).collect();
            let normal = side.plane.normal;
            // The way the texture lies on it, from whichever side it is seen.
            let across = if normal.y.abs() > 0.9 { DVec3::X } else { DVec3::Y.cross(normal).normalize_or(DVec3::X) };
            let up = normal.cross(across);
            let mut patch = Patch::default();
            let rim = if rough { self.rim(&corners) } else { corners.clone() };
            if rough {
                let middle = body.area(side).1;
                let far = corners.iter().map(|p| p.distance(middle)).fold(0.0, f64::max);
                let rings = (far / self.step).ceil().clamp(1.0, MOST) as usize;
                patch.fan(&rim, middle, rings, |p| on_grid(self.bent(p)));
            } else {
                let first = rim[0];
                let points: Vec<u32> = rim.iter().map(|p| patch.point(on_grid(*p))).collect();
                debug_assert!(first.is_finite());
                points.windows(2).skip(1).for_each(|pair| patch.triangle([points[0], pair[0], pair[1]]));
            }
            patch.into(&mut mesh, number as u8, normal, |p| Vec2::new(across.dot(p) as f32, -up.dot(p) as f32));
        }
        mesh
    }

    /// The corners of a side with points between them. An edge has the same ones whichever side it is looked at from.
    fn rim(&self, corners: &[DVec3]) -> Vec<DVec3> {
        let mut rim = Vec::new();
        for (at, a) in corners.iter().enumerate() {
            let b = &corners[(at + 1) % corners.len()];
            rim.push(*a);
            let count = (a.distance(*b) / self.step).ceil().clamp(1.0, MOST) as usize;
            let first = a.to_array() < b.to_array();
            let (from, to) = if first { (*a, *b) } else { (*b, *a) };
            for i in 1..count {
                let i = if first { i } else { count - i };
                rim.push(from + (to - from) * (i as f64 / count as f64));
            }
        }
        rim
    }
}

/// From -1 to 1, smooth, and the same at the same place.
pub fn noise(seed: u64, p: DVec3, channel: u64) -> f64 {
    let cell = p.floor();
    let t = p - cell;
    let t = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let [x, y, z] = cell.to_array().map(|v| v as i64 as u64);
    let corner = |i: u64| {
        let at = mix(x.wrapping_add(i & 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed.wrapping_add(channel << 17));
        let at = mix(at ^ y.wrapping_add(i >> 1 & 1).wrapping_mul(0xc2b2_ae3d_27d4_eb4f));
        let at = mix(at ^ z.wrapping_add(i >> 2).wrapping_mul(0x1656_67b1_9e37_79f9));
        (at >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    };
    let line = |i: u64| corner(i) + (corner(i + 1) - corner(i)) * t.x;
    let sheet = |i: u64| line(i) + (line(i + 2) - line(i)) * t.y;
    sheet(0) + (sheet(4) - sheet(0)) * t.z
}

/// Where the cutting takes points for one.
fn on_grid(p: DVec3) -> DVec3 {
    (p * GRID).round() / GRID + 0.0
}

/// The triangles of one side.
#[derive(Default)]
struct Patch {
    points: Vec<DVec3>,
    known: HashMap<[u64; 3], u32>,
    triangles: Vec<[u32; 3]>,
}

impl Patch {
    fn point(&mut self, p: DVec3) -> u32 {
        *self.known.entry(p.to_array().map(f64::to_bits)).or_insert_with(|| {
            self.points.push(p);
            self.points.len() as u32 - 1
        })
    }

    fn triangle(&mut self, [a, b, c]: [u32; 3]) {
        // On the grid the thinnest shrink to a line, and their neighbours meet without them.
        if a != b && b != c && c != a {
            self.triangles.push([a, b, c]);
        }
    }

    /// Rings of the shape of the rim, from the middle outwards.
    fn fan(&mut self, rim: &[DVec3], middle: DVec3, rings: usize, bent: impl Fn(DVec3) -> DVec3) {
        let center = self.point(bent(middle));
        let mut inner: Vec<u32> = vec![center; rim.len()];
        for ring in 1..=rings {
            let part = ring as f64 / rings as f64;
            let at = |p: &DVec3| if ring == rings { *p } else { middle + (*p - middle) * part };
            let outer: Vec<u32> = rim.iter().map(|p| self.point(bent(at(p)))).collect();
            for i in 0..rim.len() {
                let next = (i + 1) % rim.len();
                let [a, b, c, d] = [inner[i], outer[i], outer[next], inner[next]];
                let long = |a: u32, b: u32| self.points[a as usize].distance_squared(self.points[b as usize]);
                // The shorter way across, which is the same as seen from behind.
                if long(a, c) <= long(b, d) {
                    self.triangle([a, b, c]);
                    self.triangle([a, c, d]);
                } else {
                    self.triangle([a, b, d]);
                    self.triangle([b, c, d]);
                }
            }
            inner = outer;
        }
    }

    fn into(self, mesh: &mut TriMesh, slot: u8, flat: DVec3, uv: impl Fn(DVec3) -> Vec2) {
        let mut normals = vec![DVec3::ZERO; self.points.len()];
        for corners in &self.triangles {
            let [a, b, c] = corners.map(|corner| self.points[corner as usize]);
            let normal = (b - a).cross(c - a);
            corners.iter().for_each(|corner| normals[*corner as usize] += normal);
        }
        let first = mesh.positions.len() as u32;
        for (p, normal) in self.points.iter().zip(normals) {
            mesh.positions.push(p.as_vec3());
            mesh.normals.push(normal.try_normalize().unwrap_or(flat).as_vec3() + Vec3::ZERO);
            mesh.uvs.push(uv(*p));
        }
        for corners in self.triangles {
            mesh.indices.push(corners.map(|corner| first + corner));
            mesh.triangle_slots.push(slot);
        }
    }
}
