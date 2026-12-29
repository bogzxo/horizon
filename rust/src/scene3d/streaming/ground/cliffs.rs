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

const WALL: Band = Band { seed: 0x8271, spacing: 28.0, shortest: 40.0, longest: CLIFF_REACH };
const BROKEN: Band = Band { seed: 0xc510, spacing: 22.0, shortest: 13.0, longest: 25.0 };

/// Simplified collision triangles in the template's frame. The longer
/// side of the face spans one unit. Its embedding plane lies at z = 0.
#[derive(Clone, Deserialize)]
#[serde(from = "Mesh")]
pub struct Cliff {
    pub(in crate::scene3d::streaming) template: usize,
    positions: Arc<[Vec3]>,
    indices: Arc<[[u32; 3]]>,
    /// Support points on the open rim, in the same frame as the mesh.
    rim: Arc<[Vec3]>,
    /// Rounded debris belongs on the apron below a wall.
    talus: bool,
    extent: Vec3,
}

#[derive(Deserialize)]
struct Mesh {
    template: usize,
    positions: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
    #[serde(default)]
    rim: Vec<Vec3>,
    #[serde(default)]
    talus: bool,
}

impl From<Mesh> for Cliff {
    fn from(mesh: Mesh) -> Self {
        let extent = mesh.positions.iter().chain(&mesh.rim).fold(Vec3::ZERO, |r, v| r.max(v.abs()));
        Self {
            template: mesh.template, positions: mesh.positions.into(), indices: mesh.indices.into(),
            rim: mesh.rim.into(), talus: mesh.talus, extent,
        }
    }
}

impl Cliff {
    pub(super) fn valid(&self, templates: usize) -> bool {
        self.template < templates
            && self.extent.length_squared() <= 1.0
            && self.positions.iter().chain(self.rim.iter()).all(|v| v.is_finite())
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

// Warp the contact between neighbouring formations. One broad bed and
// one narrower course share the same strike for roughly two hundred metres.
fn beds(p: Vec2, seed: u32, count: usize) -> [usize; 2] {
    let bends = Vec2::new(noise(p, 124.0, seed ^ 0x531), noise(p, 124.0, seed ^ 0x532));
    let region = ((p + bends * 72.0) / 208.0).floor();
    let index = |salt: u32, n: usize| ((noise(region, 1.0, seed ^ salt) * n as f32) as usize).min(n - 1);
    let first = index(0x533, count);
    let second = if count > 1 { (first + 1 + index(0x534, count - 1)) % count } else { first };
    [first, second]
}

fn apron(p: Vec2, site: Site, world: &World) -> bool {
    let grade = site.slope.length();
    if !(0.25..0.70).contains(&grade) || site.bank < 9.0 || site.trees > 0.18 {
        return false;
    }
    let wall = world.sample(p + site.slope * (26.0 / grade));
    exposed(wall) && wall.height > site.height + 14.0
}

impl Face<'_> {
    fn seat(&self, height: f32, surface: impl Fn(Vec2) -> f32) -> Affine3 {
        let p = self.foot.p;
        let mut y = height - self.down;
        // The tangent plane alone leaves a flap in the air where a wall
        // bends. Lower the entire rigid scan, including its collision mesh.
        let margin = 0.10 + 0.009 * self.axes.x_axis.length();
        for &point in self.scan.rim.iter() {
            let delta = self.axes * point;
            y = y.min(surface(p + delta.xz()) - delta.y - margin);
        }
        Affine3 { matrix3: self.axes, translation: Vec3::new(p.x, y, p.y) }
    }
}

impl Tile {
    fn gather<'a>(&self, scans: &[&'a Cliff], debris: &[&'a Cliff], world: &World, band: Band, faces: &mut Vec<Face<'a>>) {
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
                let toe = !large && !debris.is_empty() && apron(anchor, site, world);
                if !toe && (scans.is_empty() || !exposed(site)) {
                    continue;
                }
                let choices = if toe { debris } else { scans };
                let [main, other] = beds(anchor, world.seed, choices.len());
                let weathering = noise(anchor, 76.0, world.seed ^ 0x2019);
                let strength = smooth(1.19, 1.64, site.slope.length());
                if rand(2) >= 0.49 + 0.35 * strength + 0.22 * weathering - 0.20 * site.scree {
                    continue;
                }
                let basis = frame(site.slope);
                let width = if toe { 4.0 + 8.0 * rand(3) } else { band.shortest + (band.longest - band.shortest) * rand(3) };
                // The steepest faces expose the core alone. On less abrupt
                // walls more of the neighbouring beds survives erosion.
                let sheer = smooth(1.72, 2.25, site.slope.length());
                // Adjacent shoulders share the same bed. Keep the central
                // member as the smaller fragments disappear in the distance.
                let shoulders = if toe { 0u32 } else { 2 };
                for j in 0..=shoulders {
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
                        let along = (0.49 + 0.14 * pick(1)) * if j == 1 { -1.0 } else { 1.0 };
                        anchor + (basis.x_axis * along + basis.y_axis * (0.20 * pick(2) - 0.10)).xz() * width
                    };
                    if self.key.distance(p) > scale + 8.0 {
                        continue;
                    }
                    let here = if j == 0 { site } else { world.sample(p) };
                    if !toe && !exposed(here) {
                        continue;
                    }
                    let scan = choices[if pick(3) < 0.72 { main } else { other }];
                    // Fit the exposed strata across the span of the slab.
                    // A one-metre gradient can follow a narrow ledge instead.
                    let mut slope = here.slope;
                    if large {
                        let radius = scale * 0.18;
                        let diff = |axis: Vec2| (world.height(p + axis * radius) - world.height(p - axis * radius)) / (2.0 * radius);
                        let broad = Vec2::new(diff(Vec2::X), diff(Vec2::Y));
                        if broad.dot(slope) > 0.0 && broad.length_squared() > 0.49 {
                            slope = broad;
                        }
                    }
                    let axes = frame(slope) * scale;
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
                    let down = if toe {
                        scale * 0.045
                    } else if large {
                        let normal = axes.z_axis.y / scale;
                        (0.004 + 0.006 * smooth(1.72, 2.25, here.slope.length())) * scale / normal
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
        let (debris, walls): (Vec<_>, Vec<_>) = scans.iter().partition(|scan| scan.talus);
        if !walls.is_empty() {
            self.gather(&walls, &debris, world, WALL, &mut faces);
        }
        self.gather(&walls, &debris, world, BROKEN, &mut faces);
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
            let transform = face.seat(height, |q| {
                self.part.surface_at(q).unwrap_or_else(|| world.surface(q, self.detail)).0
            });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_courses_share_a_pair_across_a_cell_border() {
        for seed in 0..32 {
            for count in 1..8 {
                let pair = beds(Vec2::new(120.0, 30.0), seed, count);
                assert_eq!(pair, beds(Vec2::new(133.0, 40.0), seed, count));
                assert!(pair.iter().all(|&i| i < count));
                assert_eq!(pair[0] == pair[1], count == 1);
            }
        }
    }

    #[test]
    fn a_receding_wall_hides_the_open_edge_without_bending_the_scan() {
        let scan: Cliff = serde_json::from_str(r#"{
            "template":2, "positions":[[-0.4,-0.2,0.02],[0.4,-0.2,0.02],[0.0,0.35,0.08]],
            "indices":[[0,1,2]], "rim":[[-0.4,0.0,-0.1],[0.4,0.0,-0.1]]
        }"#).unwrap();
        let foot = Foot { p: Vec2::new(124.0, 64.0), along: Vec2::X, half: Vec2::splat(20.0) };
        let face = Face { scan: &scan, foot, axes: frame(Vec2::new(0.0, -2.0)) * 50.0, down: 0.0 };
        let surface = |p: Vec2| 80.0 - 2.0 * (p.y - foot.p.y) - 0.043 * (p.x - foot.p.x).powi(2);
        let placed = face.seat(80.0, surface);
        assert_eq!(placed.matrix3, face.axes);
        assert_eq!(placed.translation.xz(), foot.p);
        assert!(placed.translation.y < 80.0);
        for &point in scan.rim.iter() {
            let at = placed.transform_point3(point);
            assert!(at.y < surface(at.xz()));
        }
    }
}
