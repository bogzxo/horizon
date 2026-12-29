//! An open rock scan has its back in the hill and its exposed side along
//! local +Z. Only the cell containing the centre draws and collides with it.
//! Neighbours see the same footprint when clearing roots and grass.
use super::super::{CELL, Detail, Placement, Site, World, plants::noise};
use super::{Tile, smooth};
use crate::physics3d::{ShapeData, ShapeKey};
use glam::{Affine3, Mat3, Vec2, Vec3, Vec3Swizzles};
use serde::Deserialize;
use std::ops::Range;
use std::sync::Arc;

// Long faces are present in the near and distant cells alike. A tier
// changes the threshold for small fragments, never the size of a scan.
pub(super) const CLIFF_REACH: f32 = 80.0;

#[derive(Clone, Copy)]
struct Band {
    seed: u32,
    spacing: f32,
    shortest: f32,
    longest: f32,
}

const WALL: Band = Band { seed: 0x8271, spacing: 32.0, shortest: 40.0, longest: CLIFF_REACH };
const BROKEN: Band = Band { seed: 0xc510, spacing: 22.0, shortest: 13.0, longest: 25.0 };

/// Simplified collision triangles in the template's frame. The longer
/// side of the face spans one unit. Its embedding plane lies at z = 0.
#[derive(Clone, Deserialize)]
#[serde(from = "Mesh")]
pub struct Cliff {
    pub(in crate::scene3d::streaming) template: usize,
    positions: Arc<[Vec3]>,
    indices: Arc<[[u32; 3]]>,
    extent: Vec3,
}

#[derive(Deserialize)]
struct Mesh {
    template: usize,
    positions: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
}

impl From<Mesh> for Cliff {
    fn from(mesh: Mesh) -> Self {
        let extent = mesh.positions.iter().fold(Vec3::ZERO, |r, v| r.max(v.abs()));
        Self { template: mesh.template, positions: mesh.positions.into(), indices: mesh.indices.into(), extent }
    }
}

impl Cliff {
    pub(super) fn valid(&self, templates: usize) -> bool {
        self.template < templates
            && self.extent.length_squared() <= 1.0
            && self.positions.iter().all(|v| v.is_finite())
            && !self.indices.is_empty()
            && self.indices.iter().all(|tri| tri.iter().all(|&i| (i as usize) < self.positions.len()))
    }
}

#[derive(Clone, Copy)]
struct Foot {
    p: Vec2,
    along: Vec2,
    half: Vec2,
}

impl Foot {
    fn covers(&self, p: Vec2, margin: f32) -> bool {
        let d = p - self.p;
        d.dot(self.along).abs() < self.half.x + margin && d.perp_dot(self.along).abs() < self.half.y + margin
    }

    fn inside(&self, p: Vec2) -> bool {
        let d = p - self.p;
        d.dot(self.along).abs() < 0.55 * self.half.x && d.perp_dot(self.along).abs() < 0.55 * self.half.y
    }
}

struct Face<'a> {
    scan: &'a Cliff,
    foot: Foot,
    axes: Mat3,
    down: f32,
}

fn frame(slope: Vec2) -> Mat3 {
    let normal = Vec3::new(-slope.x, 1.0, -slope.y).normalize();
    // Strike of the same dipping beds that determine the mineral colours.
    let side = Vec3::new(0.105, 1.0, -0.14).cross(normal).normalize();
    Mat3::from_cols(side, normal.cross(side), normal)
}

fn exposed(site: Site) -> bool {
    site.slope.length_squared() > 1.19 * 1.19 && site.bank > 4.0 && site.trees == 0.0
}

impl Tile {
    fn gather<'a>(&self, scans: &'a [Cliff], world: &World, band: Band, faces: &mut Vec<Face<'a>>) {
        let lo = self.key.min();
        let large = band.shortest > BROKEN.longest;
        // A group can start outside the cell. Include the offset of either
        // shoulder, the projected footprint and a grass sample's border.
        let reach = 1.6 * band.longest + 8.0;
        let start = ((lo - reach) / band.spacing).floor().as_ivec2();
        let end = ((lo + CELL + reach) / band.spacing).ceil().as_ivec2();
        for z in start.y..end.y {
            for x in start.x..end.x {
                let q = Vec2::new(x as f32, z as f32) * band.spacing;
                let rand = |salt: u32| noise(q, band.spacing, world.seed ^ (band.seed + salt));
                let anchor = q + Vec2::new(rand(0), rand(1)) * band.spacing;
                if self.key.distance(anchor) > reach {
                    continue;
                }
                let site = world.sample(anchor);
                if !exposed(site) {
                    continue;
                }
                let weathering = noise(anchor, 76.0, world.seed ^ 0x2019);
                let strength = smooth(1.19, 1.64, site.slope.length());
                if rand(2) >= 0.38 + 0.39 * strength + 0.23 * weathering - 0.31 * site.scree {
                    continue;
                }
                let basis = frame(site.slope);
                let width = band.shortest + (band.longest - band.shortest) * rand(3);
                // The steepest faces expose the core alone. On less abrupt
                // walls more of the neighbouring beds survives erosion.
                let sheer = smooth(1.72, 2.25, site.slope.length());
                // Adjacent shoulders share the same bed. Keep the central
                // member as the smaller fragments disappear in the distance.
                for j in 0..=2u32 {
                    let pick = |i: u32| rand(10 + j * 6 + i);
                    let scale = if j == 0 {
                        width
                    } else if large {
                        if pick(4) < sheer {
                            continue;
                        }
                        band.shortest + (width - band.shortest) * pick(0)
                    } else {
                        4.0 + (width * 0.81 - 4.0) * pick(0)
                    };
                    if !self.detail.undergrowth() && scale < 13.0 {
                        continue;
                    }
                    let p = if j == 0 {
                        anchor
                    } else {
                        let along = (0.37 + 0.16 * pick(1)) * if j == 1 { -1.0 } else { 1.0 };
                        anchor + (basis.x_axis * along + basis.y_axis * (0.44 * pick(2) - 0.22)).xz() * width
                    };
                    if self.key.distance(p) > scale + 8.0 {
                        continue;
                    }
                    let here = if j == 0 { site } else { world.sample(p) };
                    if !exposed(here) {
                        continue;
                    }
                    let scan = &scans[(pick(3) * scans.len() as f32) as usize];
                    let axes = frame(here.slope) * scale;
                    let along = axes.x_axis.xz().normalize();
                    let projection = |d: Vec2| {
                        let axis = Vec3::new(d.x, 0.0, d.y);
                        (axes.transpose() * axis).abs().dot(scan.extent)
                    };
                    let half = Vec2::new(projection(along), projection(along.perp()));
                    // At the bank, clearance is across the bed. The length
                    // of a slab running along the water need not fit inland.
                    let clearance = if large { half.y + 3.0 } else { half.length() + 1.0 };
                    if here.bank <= clearance || self.key.distance(p) > half.length() + 8.0 {
                        continue;
                    }
                    // Set a sheer face a little deeper along the normal.
                    // Drop it vertically so its centre stays in its own cell.
                    let down = if large {
                        let normal = axes.z_axis.y / scale;
                        0.0075 * scale * smooth(1.72, 2.25, here.slope.length()) / normal
                    } else {
                        0.0
                    };
                    faces.push(Face { scan, foot: Foot { p, along, half }, axes, down });
                }
            }
        }
    }

    pub(in crate::scene3d::streaming) fn add_cliffs(
        &mut self,
        scans: &[Cliff],
        world: &World,
        cover: usize,
        plants: &mut Vec<Placement>,
        trunks: impl FnOnce(Vec2, Vec2) -> Vec<Vec2>,
    ) {
        if scans.is_empty() {
            return;
        }
        let mut faces = Vec::new();
        self.gather(scans, world, WALL, &mut faces);
        self.gather(scans, world, BROKEN, &mut faces);
        if faces.is_empty() {
            return;
        }
        // Leave the cores exposed. Smaller fragments overlap the shoulders
        // and feet or stand alone where a whole slab cannot fit.
        let walls: Vec<_> = faces.iter().filter(|f| f.axes.x_axis.length() > BROKEN.longest).map(|f| f.foot).collect();
        faces.retain(|face| {
            face.axes.x_axis.length() > BROKEN.longest || !walls.iter().any(|wall| wall.inside(face.foot.p))
        });
        // Preserve exact populations and locations, even when a mixed
        // crown is represented by a single group or by the canopy.
        let mut low = Vec2::splat(f32::INFINITY);
        let mut high = Vec2::splat(f32::NEG_INFINITY);
        for face in &faces {
            let r = face.foot.half.length() + 1.0;
            low = low.min(face.foot.p - r);
            high = high.max(face.foot.p + r);
        }
        let roots = trunks(low, high);
        faces.retain(|face| !roots.iter().any(|&p| face.foot.covers(p, 0.55)));
        if faces.is_empty() {
            return;
        }
        let mut i = 0;
        plants.retain(|item| {
            i += 1;
            i > cover || !faces.iter().any(|f| f.foot.covers(item.transform.translation.xz(), 0.35))
        });
        let lo = self.key.min();
        if let Some(field) = &mut self.grass {
            let samples = Arc::make_mut(&mut field.samples);
            let n = field.size[0] as usize;
            for face in &faces {
                let center = face.foot.p - lo;
                let radius = face.foot.half.length() + field.spacing;
                let first = ((center - radius) / field.spacing).max(Vec2::ZERO).as_uvec2();
                let end = ((center + radius) / field.spacing).ceil().min(Vec2::splat(n as f32 - 1.0)).as_ivec2();
                for z in first.y as i32..=end.y {
                    for x in first.x as i32..=end.x {
                        let p = lo + Vec2::new(x as f32, z as f32) * field.spacing;
                        if face.foot.covers(p, field.spacing * 0.72) {
                            let at = z as usize * n + x as usize;
                            samples[at] &= 0xff00_ffff;
                            self.paint[at][3] = 0;
                        }
                    }
                }
            }
        }
        let mut hits = Vec::new();
        for face in faces {
            let p = face.foot.p;
            if p.cmplt(lo).any() || p.cmpge(lo + CELL).any() {
                continue;
            }
            let Some((height, _)) = self.part.surface_at(p) else { continue };
            let transform = Affine3 { matrix3: face.axes, translation: Vec3::new(p.x, height - face.down, p.y) };
            plants.push(Placement { template: face.scan.template, transform, tint: u32::MAX });
            if self.detail == Detail::Trees {
                hits.push((transform, face.scan));
            }
        }
        if !hits.is_empty() {
            self.attach(&hits);
        }
    }

    // One local shape per tile, without the skirts used to draw the seams.
    // Build it once on the streaming worker, never on a physics tick.
    fn attach(&mut self, hits: &[(Affine3, &Cliff)]) {
        let center = self.key.min() + Vec2::splat(CELL * 0.5);
        let local = |v: Vec3| [v.x - center.x, v.y, v.z - center.y];
        let surface = self.part.surface();
        let mut vertices: Vec<_> = surface.positions.into_iter().map(local).collect();
        let mut triangles = surface.triangles;
        let mut ranges = Vec::new();
        let mut hash = blake3::Hasher::new();
        hash.update(b"streamed terrain with rock faces");
        hash.update(&self.shape.0);
        for &(transform, scan) in hits {
            let first = triangles.len();
            let base = vertices.len() as u32;
            let mut lo = Vec2::splat(f32::INFINITY);
            let mut hi = Vec2::splat(f32::NEG_INFINITY);
            for &p in scan.positions.iter() {
                let v = transform.transform_point3(p);
                lo = lo.min(v.xz());
                hi = hi.max(v.xz());
                vertices.push(local(v));
            }
            triangles.extend(scan.indices.iter().map(|face| face.map(|i| base + i)));
            ranges.push((lo, hi, first..triangles.len()));
            hash.update(bytemuck::cast_slice(&vertices[base as usize..]));
            hash.update(bytemuck::cast_slice(&triangles[first..]));
        }
        let shape = ShapeData::Mesh { positions: vertices.into(), indices: triangles.into() };
        self.shape = ShapeKey(hash.finalize().into());
        self.faces = Some(Box::new(Faces { center, shape, ranges }));
    }

    pub(crate) fn collider(&self) -> ShapeData {
        self.faces.as_ref().map(|faces| faces.shape.clone()).unwrap_or_else(|| ShapeData::Heights(self.part.clone()))
    }
}

#[derive(Debug)]
pub(super) struct Faces {
    center: Vec2,
    shape: ShapeData,
    ranges: Vec<(Vec2, Vec2, Range<usize>)>,
}

impl Faces {
    pub(super) fn above(&self, p: Vec2, mut height: f32) -> Option<(f32, Vec2)> {
        let ShapeData::Mesh { positions, indices } = &self.shape else { return None };
        let mut found = None;
        for (lo, hi, range) in &self.ranges {
            if p.cmplt(*lo).any() || p.cmpgt(*hi).any() {
                continue;
            }
            let at = p - self.center;
            for face in &indices[range.clone()] {
                let [a, b, c] = face.map(|i| Vec3::from(positions[i as usize]));
                let normal = (b - a).cross(c - a);
                if normal.y.abs() < 1.0e-7 {
                    continue;
                }
                let inside = |u: Vec3, v: Vec3| (v - u).xz().perp_dot(at - u.xz()) * normal.y <= 0.0;
                if inside(a, b) && inside(b, c) && inside(c, a) {
                    let slope = -normal.xz() / normal.y;
                    let top = a.y + slope.dot(at - a.xz());
                    if top > height {
                        found = Some((top, slope));
                        height = top;
                    }
                }
            }
        }
        found
    }
}
