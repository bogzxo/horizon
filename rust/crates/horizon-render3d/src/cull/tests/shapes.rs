//! Meshes, scenes and the reference cut of the culling tests.

use std::collections::HashMap;

use glam::{Quat, Vec2, Vec3, Vec4};
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::{MaterialSlot, RasterClass, TriMesh, primitives};
use horizon_nanite::payload::{PayloadTriangle, PayloadVertex, vertex_layout, write_cluster};
use horizon_nanite::{HMESH_MAGIC, HMESH_VERSION, NaniteMesh, ROOT_ERROR};

use crate::view::instance_rows;

/// The cut that `horizon-nanite` takes on the CPU, which the shaders have to match.
pub fn reference_cut(
    mesh: &NaniteMesh,
    camera: Vec3,
    near: f32,
    [lod_scale, falloff]: [f32; 2],
    resident: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    mesh.cut_with(camera, near, lod_scale, falloff, resident)
}

/// What decides over the detail of an instance, in its own space: the scale of its errors, and 1 over the distance
/// from which on more error is allowed.
pub fn detail_of(uniform: &GpuView, instance: &GpuInstance) -> [f32; 2] {
    let leaves = instance.flags & INSTANCE_LEAVES != 0 && uniform.flags & VIEW_COARSER_LEAVES == 0;
    let falloff = if leaves { 0.0 } else { uniform.detail[0] };
    [scale_of(uniform, instance), falloff * instance.max_scale]
}

/// `error_scale` of detail.wgsl for a view with no preset of its own for plants, without the scale of the instance.
fn scale_of(uniform: &GpuView, instance: &GpuInstance) -> f32 {
    let scale = uniform.lod_scale / instance_coarser(instance.flags);
    let is_plant = matches!(instance.user >> 12 & 3, 1 | 2) && instance.flags & (INSTANCE_WHOLE | INSTANCE_PART) == 0;
    if !is_plant || uniform.flags & VIEW_ORTHO != 0 {
        return scale;
    }
    let away = Vec3::from(instance.world.map(|row| row[3])) - Vec3::from(uniform.camera_pos);
    let depth = Vec4::from(uniform.view_proj.map(|column| column[3])).dot(away.extend(1.0));
    let distance = away.length();
    let step = ((distance - 24.0) / 24.0).clamp(0.0, 1.0);
    let near = if uniform.detail[1] > 0.0 { uniform.weather.reserved[2] * (1.0 - step * step * (3.0 - 2.0 * step)) } else { 0.0 };
    scale.max(near) * (distance / depth.max(uniform.near)).clamp(1.0, 1.6)
}

/// Repeatable numbers.
pub struct Random(pub u64);

impl Random {
    pub fn bits(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }
    pub fn below(&mut self, end: u32) -> u32 {
        self.bits() % end
    }
    pub fn float(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * (self.bits() >> 8) as f32 / (1 << 24) as f32
    }
    pub fn point(&mut self, lo: Vec3, hi: Vec3) -> Vec3 {
        Vec3::new(self.float(lo.x, hi.x), self.float(lo.y, hi.y), self.float(lo.z, hi.z))
    }
    pub fn rotation(&mut self) -> Quat {
        let mut part = || self.float(-1.0, 1.0);
        Quat::from_xyzw(part(), part(), part(), part() + 1e-3).normalize()
    }
}

pub type Triangle = [Vec3; 3];

const STEP: f32 = 1.0 / 4096.0;

/// A mesh of one level: every list of triangles becomes one cluster, and `group` of them one BVH leaf.
/// `fan` children go into each node, so a small fan makes a deep hierarchy.
pub fn one_level(clusters: &[Vec<Triangle>], group: usize, fan: usize, masked: bool) -> NaniteMesh {
    let points = || clusters.iter().flatten().flatten().copied();
    let snap = |p: Vec3| (p / STEP).round() * STEP;
    let lo = snap(points().fold(Vec3::MAX, Vec3::min));
    let hi = snap(points().fold(Vec3::MIN, Vec3::max));
    let mut headers = vec![];
    let mut words = vec![];
    for triangles in clusters {
        let mut places = HashMap::new();
        let mut vertices: Vec<PayloadVertex> = vec![];
        let mut at = vec![];
        let mut normals = vec![];
        let mut faces = vec![];
        for t in triangles {
            let t = t.map(snap);
            let normal = (t[1] - t[0]).cross(t[2] - t[0]).normalize();
            normals.push(normal);
            let corners = t.map(|p| {
                let grid = ((p - lo) / STEP).round().to_array().map(|v| v as u32);
                *places.entry(grid).or_insert_with(|| {
                    vertices.push(PayloadVertex { grid, normal, uv: Vec2::ZERO, color: [255; 4] });
                    at.push(p);
                    vertices.len() as u8 - 1
                })
            });
            faces.push(PayloadTriangle { vertices: corners, material_slot: 0 });
        }
        let page_left = PAGE_WORDS as usize - words.len() % PAGE_WORDS as usize;
        let start = words.len();
        write_cluster(lo.into(), STEP, &vertices, &faces, vertex_layout(false, false), &[], &mut words);
        if words.len() - start > page_left {
            // Doesn't fit any more, so it starts the next page.
            let cluster = words.split_off(start);
            words.resize(start + page_left, 0);
            words.extend(cluster);
        }
        let start = words.len() - horizon_nanite::payload::cluster_words(vertices.len(), faces.len(), 2);
        let low = at.iter().copied().fold(Vec3::MAX, Vec3::min);
        let high = at.iter().copied().fold(Vec3::MIN, Vec3::max);
        let center = (low + high) * 0.5;
        let radius = at.iter().map(|p| p.distance(center)).fold(0.0, f32::max) * 1.00001;
        let sphere: [f32; 4] = center.extend(radius).into();
        headers.push(GpuClusterHeader {
            lod_sphere: sphere,
            parent_sphere: sphere,
            cull_center: center.into(),
            self_error: 0.0,
            half_extent: ((high - low) * 0.5 + STEP * 0.5).into(),
            parent_error: ROOT_ERROR,
            cull_radius: radius,
            cone: cone(&normals),
            page: (start / PAGE_WORDS as usize) as u32,
            child_page: NONE,
            data_offset: (start % PAGE_WORDS as usize) as u32,
            counts: [vertices.len() as u8, faces.len() as u8, 0, 0],
            group: 0,
            layout_bits: vertex_layout(false, false) | if masked { CLUSTER_MASKED } else { 0 },
        });
    }
    let pages = words.len().div_ceil(PAGE_WORDS as usize);
    words.resize(pages * PAGE_WORDS as usize, 0);
    NaniteMesh {
        header: HMeshHeader {
            magic: HMESH_MAGIC,
            version: HMESH_VERSION,
            grid_origin: lo.into(),
            grid_step: STEP,
            bounds_min: lo.into(),
            bounds_max: hi.into(),
            cluster_count: headers.len() as u32,
            page_count: pages as u32,
            material_slot_count: 1,
            ..bytemuck::Zeroable::zeroed()
        },
        bvh: hierarchy(&headers, group, fan),
        pages: vec![bytemuck::Zeroable::zeroed(); pages],
        clusters: headers,
        page_parents: vec![],
        page_data: words,
        collision: Default::default(),
        sdf: Default::default(),
        slots: vec![],
        rig: None,
        source: String::new(),
    }
}

/// The normal cone, rounded so that it never hides a visible triangle.
fn cone(normals: &[Vec3]) -> [i8; 4] {
    let axis = normals.iter().copied().sum::<Vec3>().normalize_or(Vec3::Y);
    let stored = axis.to_array().map(|v| (v * 127.0).round() as i8);
    let read = Vec3::from(stored.map(|v| f32::from(v) / 127.0)).normalize();
    let narrowest = normals.iter().map(|n| n.dot(read)).fold(1.0, f32::min);
    let cutoff = if narrowest <= 0.1 { 127 } else { ((1.0 - narrowest * narrowest).sqrt() * 127.0).ceil() as i8 + 1 };
    [stored[0], stored[1], stored[2], cutoff]
}

fn hierarchy(headers: &[GpuClusterHeader], group: usize, fan: usize) -> Vec<GpuBvhNode> {
    let join = |parts: &[GpuBvhChild], child: u32| {
        let corner = |sign: f32| parts.iter().map(move |p| Vec3::from(p.center) + Vec3::from(p.half_extent) * sign);
        let lo = corner(-1.0).fold(Vec3::MAX, Vec3::min);
        let hi = corner(1.0).fold(Vec3::MIN, Vec3::max);
        let center = (lo + hi) * 0.5;
        let half = (hi - lo) * 0.5 + STEP * 0.5;
        GpuBvhChild {
            center: center.into(),
            half_extent: half.into(),
            max_parent_error: ROOT_ERROR,
            lod_sphere: center.extend(half.length() * 1.001).into(),
            child,
        }
    };
    let single = |c: &GpuClusterHeader| GpuBvhChild {
        center: c.cull_center,
        half_extent: c.half_extent,
        max_parent_error: c.parent_error,
        lod_sphere: c.parent_sphere,
        child: NONE,
    };
    let mut level: Vec<GpuBvhChild> = headers
        .chunks(group)
        .enumerate()
        .map(|(i, part)| {
            let parts: Vec<_> = part.iter().map(single).collect();
            join(&parts, bvh_leaf((i * group) as u32, part.len() as u32))
        })
        .collect();
    // Children are made before their parents, and the list is turned around at the end to put the root first.
    let mut nodes: Vec<Vec<GpuBvhChild>> = vec![];
    loop {
        let next: Vec<_> = level
            .chunks(fan)
            .map(|part| {
                nodes.push(part.to_vec());
                join(part, nodes.len() as u32 - 1)
            })
            .collect();
        if next.len() == 1 {
            break;
        }
        level = next;
    }
    let last = nodes.len() as u32 - 1;
    let empty = GpuBvhChild { child: NONE, ..bytemuck::Zeroable::zeroed() };
    let turned = |c: &GpuBvhChild| GpuBvhChild { child: if c.child & BVH_LEAF == 0 { last - c.child } else { c.child }, ..*c };
    let node = |part: &Vec<GpuBvhChild>| GpuBvhNode {
        children: std::array::from_fn(|i| part.get(i).map_or(empty, turned)),
    };
    nodes.iter().rev().map(node).collect()
}

/// A patch of quads between four corners, counter-clockwise seen from its front.
fn patch(corners: [Vec3; 4], quads: usize, shape: impl Fn(Vec3) -> Vec3) -> Vec<Triangle> {
    let at = |x: usize, y: usize| {
        let (u, v) = (x as f32 / quads as f32, y as f32 / quads as f32);
        shape(corners[0].lerp(corners[1], u).lerp(corners[3].lerp(corners[2], u), v))
    };
    let mut all = vec![];
    for y in 0..quads {
        for x in 0..quads {
            let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
            all.extend([[a, b, c], [a, c, d]]);
        }
    }
    all
}

/// The corners of the six sides of a cube from -1 to 1.
fn sides() -> [[Vec3; 4]; 6] {
    [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z].map(|n| {
        let u = if n.y.abs() > 0.5 { Vec3::X } else { Vec3::Y.cross(n) };
        let v = n.cross(u);
        [n - u - v, n + u - v, n + u + v, n - u + v]
    })
}

/// A cube of one metre in one cluster, for walls of every size.
pub fn cube() -> NaniteMesh {
    let triangles = sides().iter().flat_map(|corners| patch(*corners, 1, |p| p * 0.5)).collect();
    one_level(&[triangles], 1, 8, false)
}

/// A ball of one metre across in 24 clusters with useful cones.
pub fn ball(masked: bool) -> NaniteMesh {
    let mut clusters = vec![];
    for c in sides() {
        let middle = |a: usize, b: usize| (c[a] + c[b]) * 0.5;
        let center = (c[0] + c[2]) * 0.5;
        let quarters = [
            [c[0], middle(0, 1), center, middle(3, 0)],
            [middle(0, 1), c[1], middle(1, 2), center],
            [center, middle(1, 2), c[2], middle(2, 3)],
            [middle(3, 0), center, middle(2, 3), c[3]],
        ];
        clusters.extend(quarters.map(|q| patch(q, 7, |p| p.normalize() * 0.5)));
    }
    one_level(&clusters, 4, 3, masked)
}

/// `count` clusters of one triangle each, all within a metre.
pub fn shards(count: usize, group: usize, fan: usize) -> NaniteMesh {
    let clusters: Vec<_> = (0..count)
        .map(|i| {
            let at = Vec3::new((i % 16) as f32, (i / 16 % 16) as f32, (i / 256) as f32) / 16.0 - 0.5;
            vec![[at, at + Vec3::X * 0.06, at + Vec3::Y * 0.06]]
        })
        .collect();
    one_level(&clusters, group, fan, false)
}

/// A curved panel of 8 full clusters in one group, which is a typical leaf of the hierarchy.
pub fn panel() -> NaniteMesh {
    let bend = |p: Vec3| Vec3::new(p.x, p.y, 0.2 * (1.0 - p.x * p.x));
    let clusters: Vec<_> = (0..8)
        .map(|i| {
            let lo = Vec3::new((i % 4) as f32 * 0.5 - 1.0, (i / 4) as f32 * 0.5 - 0.5, 0.0);
            patch([lo, lo + Vec3::X * 0.5, lo + Vec3::new(0.5, 0.5, 0.0), lo + Vec3::Y * 0.5], 7, bend)
        })
        .collect();
    one_level(&clusters, 8, 8, false)
}

/// The same mesh with weights for the wind, every cluster in a page of its own. A full weight and the strongest wind move
/// a vertex by `power` as a power of two of steps on the grid.
pub fn in_the_wind(mut mesh: NaniteMesh, power: u32) -> NaniteMesh {
    let mut words = vec![];
    for (page, cluster) in mesh.clusters.iter_mut().enumerate() {
        let from = &mesh.page_data[cluster.page as usize * PAGE_WORDS as usize + cluster.data_offset as usize..];
        words.extend(crate::wind::tests::with_weights(from, cluster, power));
        (cluster.page, cluster.data_offset) = (page as u32, 0);
        words.resize((page + 1) * PAGE_WORDS as usize, 0);
    }
    mesh.header.flags = horizon_nanite::sway_bits(power, mesh.header.grid_step);
    mesh.header.page_count = mesh.clusters.len() as u32;
    mesh.pages = vec![bytemuck::Zeroable::zeroed(); mesh.clusters.len()];
    mesh.page_data = words;
    mesh
}

pub fn instance(mesh: u32, position: Vec3, rotation: Quat, scale: Vec3) -> GpuInstance {
    let (world, max_scale) = instance_rows(position, rotation, scale);
    let mirrored = if scale.x * scale.y * scale.z < 0.0 { INSTANCE_MIRRORED } else { 0 };
    GpuInstance {
        world,
        prev_world: world,
        mesh,
        material_base: 0,
        flags: INSTANCE_VISIBLE | mirrored,
        entity: 0,
        max_scale,
        pose: 0,
        tint: 0,
        user: 0,
    }
}

/// Mesh numbers of [`rooms`].
pub const CUBE: u32 = 0;
pub const BALL: u32 = 1;
pub const LEAVES: u32 = 2;
pub const SHEET: u32 = 3;
/// Instances of [`rooms`] that the tests move.
pub const DOOR: usize = 0;
pub const CLOSET_FRONT: usize = 1;

/// Two rooms, 3 m high, that share the wall x = 0, and a corridor along both. In plan, with X to the right
/// and Z down:
///
/// ```text
///  z=-6 +----------+-----------+
///       |  left    |  right    |
///       |          D           |     D is a doorway at z -2.5 to -1.5, H one at x 1 to 2 with a door
///  z= 0 +----------+--H--------+
///       |  corridor            |
///  z= 2 +----------------------+
///      x=-6        0           6
/// ```
///
/// Each room is full of small things, the right one also has a closed closet, and nothing in it can be seen
/// from the left room except through the doorway.
pub fn rooms(detail: u32) -> Vec<GpuInstance> {
    let mut random = Random(0x51ab_1e55);
    let mut all = vec![];
    // Every wall sticks a different distance out of its neighbours, so no two surfaces lie in one plane.
    let mut wall = |lo: [f32; 3], hi: [f32; 3]| {
        let out = 0.0011 * (all.len() + 1) as f32;
        let (lo, hi) = (Vec3::from(lo) - out, Vec3::from(hi) + out);
        all.push(instance(CUBE, (lo + hi) * 0.5, Quat::IDENTITY, hi - lo));
    };
    wall([1.0, 0.0, 0.0], [2.0, 2.1, 0.1]); // the door
    wall([4.0, 0.0, -5.0], [4.1, 2.5, -4.0]); // the closet's front
    wall([4.0, 0.0, -4.0], [5.9, 2.5, -3.9]);
    wall([4.0, 0.0, -5.1], [5.9, 2.5, -5.0]);
    wall([4.0, 2.5, -5.0], [5.9, 2.6, -4.0]);
    wall([-6.2, -0.2, -6.2], [6.2, 0.0, 2.2]); // floor and ceiling
    wall([-6.2, 3.0, -6.2], [6.2, 3.2, 2.2]);
    wall([-6.2, 0.0, -6.2], [-6.0, 3.0, 2.2]); // outside
    wall([6.0, 0.0, -6.2], [6.2, 3.0, 2.2]);
    wall([-6.0, 0.0, -6.2], [6.0, 3.0, -6.0]);
    wall([-6.0, 0.0, 2.0], [6.0, 3.0, 2.2]);
    wall([0.0, 0.0, -6.0], [0.1, 3.0, -2.5]); // between the rooms
    wall([0.0, 0.0, -1.5], [0.1, 3.0, 0.1]);
    wall([0.0, 2.1, -2.5], [0.1, 3.0, -1.5]);
    wall([-6.0, 0.0, 0.0], [1.0, 3.0, 0.1]); // to the corridor
    wall([2.0, 0.0, 0.0], [6.0, 3.0, 0.1]);
    wall([1.0, 2.1, 0.0], [2.0, 3.0, 0.1]);

    // A carpet whose box holds a camera at knee height, and a ball that is larger than a person.
    all.push(instance(SHEET, Vec3::new(-3.0, 0.02, -3.0), Quat::IDENTITY, Vec3::splat(0.8)));
    all.push(instance(BALL, Vec3::new(3.0, 1.0, -2.0), Quat::from_rotation_y(0.4), Vec3::splat(2.0)));
    for i in 0..detail {
        let (lo, hi) = match i % 4 {
            0 => (Vec3::new(-5.9, 0.1, -5.9), Vec3::new(-0.2, 2.9, -0.2)),
            1 | 2 => (Vec3::new(0.3, 0.1, -5.9), Vec3::new(5.9, 2.9, -0.2)),
            _ => (Vec3::new(-5.9, 0.1, 0.2), Vec3::new(5.9, 2.9, 1.9)),
        };
        let at = random.point(lo, hi);
        let turn = random.rotation();
        let size = random.float(0.04, 0.3);
        // Stretched, mirrored, masked and two-sided things among the plain ones.
        let made = match i % 9 {
            0 => instance(CUBE, at, turn, Vec3::new(size, size * 0.2, size * 2.0)),
            1 | 2 => instance(SHEET, at, turn, Vec3::splat(size * 0.25)),
            3 => instance(SHEET, at, turn, Vec3::new(-size, size, size) * 0.25),
            4 => instance(LEAVES, at, turn, Vec3::splat(size)),
            5 => instance(BALL, at, turn, Vec3::new(size, size * 0.1, size * 1.5)),
            6 => instance(BALL, at, turn, Vec3::new(size, -size * 0.4, size)),
            _ => instance(BALL, at, turn, Vec3::splat(size)),
        };
        all.push(made);
    }
    let closet = |random: &mut Random| random.point(Vec3::new(4.2, 0.1, -4.9), Vec3::new(5.8, 2.4, -4.1));
    for _ in 0..24 {
        let at = closet(&mut random);
        all.push(instance(BALL, at, random.rotation(), Vec3::splat(0.15)));
    }
    for (i, made) in all.iter_mut().enumerate() {
        made.entity = i as u32 + 1;
    }
    all
}

/// The meshes [`rooms`] names, in order.
pub fn room_meshes() -> Vec<NaniteMesh> {
    vec![cube(), ball(false), ball(true), horizon_nanite::fixtures::three_levels()]
}

/// What the cooker makes of a smooth ball, a rock, hills, and a sheet that is masked on one half, which
/// has a root for each half. They have many levels and groups of every size.
pub fn cooked() -> Vec<NaniteMesh> {
    let bumpy = |mesh: &mut TriMesh, bump: fn(Vec3) -> Vec3| {
        mesh.positions.iter_mut().for_each(|p| *p += bump(*p));
        horizon_nanite::mesh3d::weld::fill_normals(mesh);
    };
    fn waves(p: Vec3, often: f32) -> f32 {
        (p.x * often).sin() * (p.y * often + 1.0).sin() * (p.z * often + 2.0).sin()
    }
    let mut rock = primitives::sphere(1.0, 160);
    bumpy(&mut rock, |p| p * (0.2 * waves(p, 5.0) + 0.05 * waves(p, 23.0)));
    let mut hills = primitives::plane(4.0, 100);
    bumpy(&mut hills, |p| Vec3::Y * (0.3 * waves(p, 3.0) + 0.04 * waves(p, 17.0)));
    let mut sheet = primitives::plane(2.0, 60);
    sheet.slots = vec![MaterialSlot::opaque("wall"), MaterialSlot { name: "leaf".into(), raster: RasterClass::Masked }];
    let half = sheet.triangle_slots.len() / 2;
    sheet.triangle_slots[half..].fill(1);
    let jobs = horizon_core::threading::WorkScheduler::new(4);
    [primitives::sphere(1.0, 120), rock, hills, sheet]
        .iter()
        .map(|mesh| horizon_nanite::cook(mesh, &Default::default(), &jobs).unwrap())
        .collect()
}
