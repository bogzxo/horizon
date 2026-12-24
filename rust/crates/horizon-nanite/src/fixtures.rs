//! A cooked mesh made by hand, for the slots that need clusters before the cooker exists.

use std::collections::BTreeMap;

use bytemuck::Zeroable;
use glam::{Vec2, Vec3};

use crate::gpu::{GpuBvhChild, GpuBvhNode, GpuClusterHeader, HMeshHeader, HMeshPage, NONE, PAGE_WORDS, bvh_leaf};
use crate::payload::{PayloadTriangle, PayloadVertex, vertex_layout, write_cluster};
use crate::{CollisionMesh, CookedSlot, HMESH_MAGIC, HMESH_VERSION, MIN_GRID_STEP, NaniteMesh, ROOT_ERROR, SdfVolume};

/// Quads of the finest level along X and Z.
const WIDE: i32 = 28;
const DEEP: i32 = 14;
/// Grid steps between two neighbouring vertices of the finest level: 25 cm.
const SPACING: i32 = 4096;

type Point = (i32, i32);
type Face = [Point; 3];

/// A sheet of 7 by 3.5 metres with a 1.17 m bump, facing up and open underneath, in 3 levels and 14
/// clusters on 4 pages:
///
/// | Clusters | Level | Page | Covers | Simplified from | Simplified into |
/// |---|---|---|---|---|---|
/// | 0..2 | 2 | 0 | all | group 2 | nothing, they are the roots |
/// | 2..4 | 1 | 1 | x < 0 | group 0 | group 2 |
/// | 4..6 | 1 | 1 | x > 0 | group 1 | group 2 |
/// | 6..10 | 0 | 2 | x < 0 | nothing | group 0 |
/// | 10..14 | 0 | 3 | x > 0 | nothing | group 1 |
///
/// The errors are upper bounds of the real distance between the levels, and every cut is watertight
/// except for the sheet's own border, which is the same in all of them. Material slot 0 is the half
/// with x < 0 and slot 1 the other. The hierarchy has two levels. It has no distance field.
pub fn three_levels() -> NaniteMesh {
    let fine = [grid_faces(0, 14), grid_faces(14, 28)];
    // Interior rings of vertices every second and every fourth quad. The borders keep every vertex.
    let middle = [
        ring_and_core((0, 14), &[2, 4, 6, 8, 10, 12], &[2, 4, 6, 8, 10, 12]),
        ring_and_core((14, 28), &[16, 18, 20, 22, 24, 26], &[2, 4, 6, 8, 10, 12]),
    ];
    let coarse = ring_and_core((0, WIDE), &[4, 8, 12, 16, 20, 24], &[4, 10]);

    // Leaves come first, because every sphere and error above them is made from theirs.
    let mut leaves = vec![];
    for (half, faces) in fine.iter().enumerate() {
        for cell in 0..4 {
            let origin = (half as i32 * 14 + cell % 2 * 7, cell / 2 * 7);
            let inside = |f: &&Face| {
                let c = center3(f);
                c.0 > origin.0 * 3 && c.0 < (origin.0 + 7) * 3 && c.1 > origin.1 * 3 && c.1 < (origin.1 + 7) * 3
            };
            leaves.push(make_cluster(faces.iter().filter(inside).copied().collect(), 0, None, NONE));
        }
    }
    let groups = [0, 1].map(|half| {
        let children = &mut leaves[half * 4..half * 4 + 4];
        close_group(children, half as u32, worst_gap(&fine[half], &middle[half]))
    });
    let mut middles = vec![];
    for half in 0..2 {
        for faces in halves(&middle[half]) {
            middles.push(make_cluster(faces, 1, Some(groups[half]), 2 + half as u32));
        }
    }
    let both: Vec<Face> = middle.concat();
    let top = close_group(&mut middles, 2, worst_gap(&both, &coarse));
    let mut roots: Vec<_> = halves(&coarse).into_iter().map(|faces| make_cluster(faces, 2, Some(top), 1)).collect();
    for root in &mut roots {
        root.header.parent_sphere = root.header.lod_sphere;
        root.header.parent_error = ROOT_ERROR;
        root.header.group = 3;
    }

    let leaf = |clusters: &[Made], first: u32| GpuBvhChild {
        child: bvh_leaf(first, clusters.len() as u32),
        ..bvh_child(clusters)
    };
    let halves = [leaf(&leaves[..4], 6), leaf(&leaves[4..], 10)];
    let below = GpuBvhChild {
        child: 1,
        max_parent_error: halves[0].max_parent_error.max(halves[1].max_parent_error),
        lod_sphere: enclose(&halves.map(|c| c.lod_sphere)),
        ..bvh_child(&leaves)
    };
    let bvh = vec![node(&[leaf(&roots, 0), leaf(&middles, 2), below]), node(&halves)];

    // Coarsest first, one page a group and level.
    let (left, right) = leaves.split_at(4);
    let contents: [(&[Made], &[u32]); 4] = [(&roots, &[]), (&middles, &[0]), (left, &[1]), (right, &[1])];
    let mut clusters = vec![];
    let mut pages = vec![];
    let mut page_parents = vec![];
    let mut page_data = vec![];
    for (page, (made, parents)) in contents.into_iter().enumerate() {
        let mut words = vec![];
        let first_cluster = clusters.len() as u32;
        for cluster in made {
            let data_offset = words.len() as u32;
            clusters.push(GpuClusterHeader { page: page as u32, data_offset, ..cluster.header });
            words.extend_from_slice(&cluster.words);
        }
        let bytes = words.len() as u32 * 4;
        words.resize(PAGE_WORDS as usize, 0);
        pages.push(HMeshPage {
            offset: 0,
            bytes,
            first_cluster,
            cluster_count: made.len() as u32,
            first_parent: page_parents.len() as u32,
            parent_count: parents.len() as u32,
            lod_level: u32::from(made[0].header.counts[2]),
            digest: digest(&words),
        });
        page_parents.extend_from_slice(parents);
        page_data.extend(words);
    }

    let collision = collision(&fine.concat());
    let bounds = |pick: fn(f32, f32) -> f32| {
        let all = collision.positions.iter().copied();
        all.reduce(|a, b| [0, 1, 2].map(|i| pick(a[i], b[i]))).unwrap_or_default()
    };
    NaniteMesh {
        rig: None,
        header: HMeshHeader {
            magic: HMESH_MAGIC,
            version: HMESH_VERSION,
            grid_origin: grid_origin().into(),
            grid_step: MIN_GRID_STEP,
            bounds_min: bounds(f32::min),
            bounds_max: bounds(f32::max),
            cluster_count: clusters.len() as u32,
            bvh_node_count: bvh.len() as u32,
            page_count: pages.len() as u32,
            material_slot_count: 2,
            source_triangles: collision.indices.len() as u64,
            ..Zeroable::zeroed()
        },
        clusters,
        bvh,
        pages,
        page_parents,
        page_data,
        collision,
        sdf: SdfVolume::default(),
        slots: ["Left", "Right"].map(|name| CookedSlot { name: name.into(), ..Default::default() }).into(),
        source: "fixture.glb".into(),
    }
}

/// Height in grid steps. Whole numbers, so every platform makes the same bytes.
fn height((x, z): Point) -> i32 {
    2 * x * (WIDE - x) * z * (DEEP - z)
}

fn grid_origin() -> Vec3 {
    Vec3::new((WIDE * SPACING) as f32 * -0.5, 0.0, (DEEP * SPACING) as f32 * -0.5) * MIN_GRID_STEP
}

fn grid(p: Point) -> [u32; 3] {
    [p.0 * SPACING, height(p), p.1 * SPACING].map(|v| v as u32)
}

fn position(p: Point) -> Vec3 {
    grid_origin() + Vec3::from(grid(p).map(|v| v as f32)) * MIN_GRID_STEP
}

fn normal((x, z): Point) -> Vec3 {
    let dx = 2 * (WIDE - 2 * x) * z * (DEEP - z);
    let dz = 2 * x * (WIDE - x) * (DEEP - 2 * z);
    Vec3::new(-dx as f32, SPACING as f32, -dz as f32).normalize()
}

/// Three times the centre of a face, which is a whole number.
fn center3(f: &Face) -> Point {
    (f[0].0 + f[1].0 + f[2].0, f[0].1 + f[1].1 + f[2].1)
}

fn grid_faces(from: i32, to: i32) -> Vec<Face> {
    let mut faces = vec![];
    for z in 0..DEEP {
        for x in from..to {
            quad((x, z), (x + 1, z + 1), &mut faces);
        }
    }
    faces
}

/// Two faces that look up.
fn quad(lo: Point, hi: Point, into: &mut Vec<Face>) {
    into.push([lo, (lo.0, hi.1), hi]);
    into.push([lo, hi, (hi.0, lo.1)]);
}

/// A coarse grid on the lines `xs` and `zs`, and around it a ring that keeps every border vertex.
fn ring_and_core((left, right): (i32, i32), xs: &[i32], zs: &[i32]) -> Vec<Face> {
    let mut faces = vec![];
    for z in zs.windows(2) {
        for x in xs.windows(2) {
            quad((x[0], z[0]), (x[1], z[1]), &mut faces);
        }
    }
    let (x0, x1) = (xs[0], xs[xs.len() - 1]);
    let (z0, z1) = (zs[0], zs[zs.len() - 1]);
    let along_x = |z: i32| (left..=right).map(|x| (x, z)).collect::<Vec<_>>();
    let along_z = |x: i32| (0..=DEEP).map(|z| (x, z)).collect::<Vec<_>>();
    let core_x = |z: i32| xs.iter().map(|x| (*x, z)).collect::<Vec<_>>();
    let core_z = |x: i32| zs.iter().map(|z| (x, *z)).collect::<Vec<_>>();
    stitch(&along_x(0), &core_x(z0), &mut faces);
    stitch(&along_x(DEEP), &core_x(z1), &mut faces);
    stitch(&along_z(left), &core_z(x0), &mut faces);
    stitch(&along_z(right), &core_z(x1), &mut faces);
    faces
}

/// Fills the strip between two parallel rows of points that run the same way.
fn stitch(outer: &[Point], inner: &[Point], into: &mut Vec<Face>) {
    let along = |p: Point| p.0 + p.1;
    let offset = |row: &[Point], p: Point| along(p) * 2 - along(row[0]) - along(row[row.len() - 1]);
    let (mut o, mut i) = (0, 0);
    while o + 1 < outer.len() || i + 1 < inner.len() {
        let take_outer =
            i + 1 == inner.len() || (o + 1 < outer.len() && offset(outer, outer[o + 1]) <= offset(inner, inner[i + 1]));
        let next = if take_outer { outer[o + 1] } else { inner[i + 1] };
        let face = [outer[o], inner[i], next];
        into.push(if area2(&face) < 0 { face } else { [face[0], face[2], face[1]] });
        if take_outer { o += 1 } else { i += 1 }
    }
}

/// Twice the area seen from above. Negative for a face that looks up, because Z points down the page.
fn area2(f: &Face) -> i32 {
    (f[1].0 - f[0].0) * (f[2].1 - f[0].1) - (f[1].1 - f[0].1) * (f[2].0 - f[0].0)
}

/// Splits faces into a left and a right half of equal size.
fn halves(faces: &[Face]) -> [Vec<Face>; 2] {
    let mut sorted = faces.to_vec();
    sorted.sort_by_key(|f| (center3(f), *f));
    let right = sorted.split_off(sorted.len() / 2);
    [sorted, right]
}

/// The largest height difference, in metres, between the vertices of `fine` and the faces of `coarse`.
/// The real distance is never larger.
fn worst_gap(fine: &[Face], coarse: &[Face]) -> f32 {
    let mut worst = 0.0f32;
    for p in fine.iter().flatten() {
        let gap = coarse.iter().find_map(|f| {
            let all = area2(f);
            let a = area2(&[*p, f[1], f[2]]);
            let b = area2(&[f[0], *p, f[2]]);
            let c = all - a - b;
            (a <= 0 && b <= 0 && c <= 0).then(|| {
                let sum = [(a, f[0]), (b, f[1]), (c, f[2])].map(|(w, q)| i64::from(w) * i64::from(height(q)));
                (sum.iter().sum::<i64>() as f64 / f64::from(all) - f64::from(height(*p))).abs() as f32
            })
        });
        worst = worst.max(gap.expect("both levels cover the same area"));
    }
    worst * MIN_GRID_STEP
}

fn collision(faces: &[Face]) -> CollisionMesh {
    let mut places = BTreeMap::new();
    let (mut positions, mut indices) = (vec![], vec![]);
    for face in faces {
        indices.push(face.map(|p| {
            *places.entry(p).or_insert_with(|| {
                positions.push(position(p).into());
                positions.len() as u32 - 1
            })
        }));
    }
    CollisionMesh { positions: positions.into(), indices: indices.into(), ..Default::default() }
}

struct Made {
    header: GpuClusterHeader,
    words: Vec<u32>,
}

fn digest(words: &[u32]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    words.iter().for_each(|w| _ = hash.update(&w.to_le_bytes()));
    hash.finalize().into()
}

/// [`three_levels`] with a page of its own for each of the two roots, as in a mesh whose coarsest level is too large
/// for one page. The other pages come one later.
pub fn roots_on_two_pages() -> NaniteMesh {
    let mut mesh = three_levels();
    let split = mesh.clusters[1].data_offset as usize;
    let size = PAGE_WORDS as usize;
    let mut second = vec![0; size];
    second[..size - split].copy_from_slice(&mesh.page_data[split..size]);
    mesh.page_data[split..size].fill(0);
    mesh.page_data = [&mesh.page_data[..size], &second, &mesh.page_data[size..]].concat();
    for (id, cluster) in mesh.clusters.iter_mut().enumerate() {
        cluster.page += u32::from(id > 0);
        cluster.child_page += u32::from(cluster.child_page != NONE);
    }
    mesh.clusters[1].data_offset = 0;

    let both = mesh.pages[0];
    let bytes = split as u32 * 4;
    mesh.pages[0] = HMeshPage { bytes, cluster_count: 1, digest: digest(mesh.page_words(0)), ..both };
    let digest = digest(mesh.page_words(1));
    mesh.pages.insert(1, HMeshPage { bytes: both.bytes - bytes, first_cluster: 1, cluster_count: 1, digest, ..both });
    // The page of the middle level depends on both, and those of the leaves on that one.
    mesh.page_parents = vec![0, 1, 2, 2];
    for (page, (first_parent, parent_count)) in mesh.pages[2..].iter_mut().zip([(0, 2), (2, 1), (3, 1)]) {
        (page.first_parent, page.parent_count) = (first_parent, parent_count);
    }
    mesh.header.page_count += 1;
    mesh
}

/// `from` is the sphere and error of the group the cluster was simplified from.
fn make_cluster(faces: Vec<Face>, level: u8, from: Option<([f32; 4], f32)>, child_page: u32) -> Made {
    let mut places = BTreeMap::new();
    let mut points = vec![];
    let mut triangles = vec![];
    let mut axis = Vec3::ZERO;
    let mut normals = vec![];
    for face in &faces {
        let vertices = face.map(|p| {
            *places.entry(p).or_insert_with(|| {
                points.push(p);
                points.len() as u8 - 1
            })
        });
        triangles.push(PayloadTriangle { vertices, material_slot: u8::from(center3(face).0 > WIDE / 2 * 3) });
        let [a, b, c] = face.map(position);
        let n = (b - a).cross(c - a).normalize();
        normals.push(n);
        axis += n;
    }
    let vertices: Vec<_> = points
        .iter()
        .map(|p| PayloadVertex {
            grid: grid(*p),
            normal: normal(*p),
            uv: Vec2::new(p.0 as f32 / WIDE as f32, p.1 as f32 / DEEP as f32),
            color: [255; 4],
        })
        .collect();
    let mut words = vec![];
    write_cluster(grid_origin().into(), MIN_GRID_STEP, &vertices, &triangles, vertex_layout(false, false), &[], &mut words);

    let at: Vec<Vec3> = points.iter().map(|p| position(*p)).collect();
    let lo = at.iter().copied().fold(Vec3::MAX, Vec3::min);
    let hi = at.iter().copied().fold(Vec3::MIN, Vec3::max);
    let center = (lo + hi) * 0.5;
    let radius = at.iter().map(|p| p.distance(center)).fold(0.0, f32::max) * 1.00001;
    let (lod_sphere, self_error) = from.unwrap_or((center.extend(radius).into(), 0.0));
    Made {
        header: GpuClusterHeader {
            lod_sphere,
            self_error,
            cull_center: center.into(),
            // Half a step more, so rounding can't leave a vertex outside.
            half_extent: ((hi - lo) * 0.5 + MIN_GRID_STEP * 0.5).into(),
            cull_radius: radius,
            cone: cone(axis.normalize(), &normals),
            child_page,
            counts: [vertices.len() as u8, triangles.len() as u8, level, 0],
            layout_bits: vertex_layout(false, false),
            ..Zeroable::zeroed()
        },
        words,
    }
}

/// The normal cone as the culling shader tests it. Rounded so that it never hides a visible triangle.
fn cone(axis: Vec3, normals: &[Vec3]) -> [i8; 4] {
    let stored = axis.to_array().map(|v| (v * 127.0).round() as i8);
    let read = Vec3::from(stored.map(|v| f32::from(v) / 127.0)).normalize();
    let narrowest = normals.iter().map(|n| n.dot(read)).fold(1.0, f32::min);
    let cutoff = if narrowest <= 0.1 { 127 } else { ((1.0 - narrowest * narrowest).sqrt() * 127.0).ceil() as i8 + 1 };
    [stored[0], stored[1], stored[2], cutoff]
}

/// Gives a group's children their shared sphere and error, and returns both for the parents.
fn close_group(children: &mut [Made], group: u32, simplify_error: f32) -> ([f32; 4], f32) {
    let sphere = enclose(&children.iter().map(|c| c.header.lod_sphere).collect::<Vec<_>>());
    let below = children.iter().map(|c| c.header.self_error).fold(0.0, f32::max);
    let error = below * 1.0001 + simplify_error + MIN_GRID_STEP;
    for child in children {
        child.header.parent_sphere = sphere;
        child.header.parent_error = error;
        child.header.group = group;
    }
    (sphere, error)
}

/// A sphere around spheres. Not always the smallest one.
fn enclose(spheres: &[[f32; 4]]) -> [f32; 4] {
    let parts = || spheres.iter().map(|s| (Vec3::new(s[0], s[1], s[2]), s[3]));
    let lo = parts().map(|(c, r)| c - r).fold(Vec3::MAX, Vec3::min);
    let hi = parts().map(|(c, r)| c + r).fold(Vec3::MIN, Vec3::max);
    let center = (lo + hi) * 0.5;
    let radius = parts().map(|(c, r)| c.distance(center) + r).fold(0.0, f32::max);
    center.extend(radius * 1.00001).into()
}

/// Bounds, sphere and error of one child of a node. The caller says what it points to.
fn bvh_child(clusters: &[Made]) -> GpuBvhChild {
    let corners = |sign: f32| {
        clusters.iter().map(move |c| Vec3::from(c.header.cull_center) + Vec3::from(c.header.half_extent) * sign)
    };
    let lo = corners(-1.0).fold(Vec3::MAX, Vec3::min);
    let hi = corners(1.0).fold(Vec3::MIN, Vec3::max);
    GpuBvhChild {
        center: ((lo + hi) * 0.5).into(),
        half_extent: ((hi - lo) * 0.5 + MIN_GRID_STEP * 0.5).into(),
        max_parent_error: clusters[0].header.parent_error,
        lod_sphere: clusters[0].header.parent_sphere,
        child: NONE,
    }
}

fn node(children: &[GpuBvhChild]) -> GpuBvhNode {
    let empty = GpuBvhChild { child: NONE, ..Zeroable::zeroed() };
    GpuBvhNode { children: std::array::from_fn(|i| children.get(i).copied().unwrap_or(empty)) }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::gpu::{BVH_LEAF, PAGE_BYTES};
    use crate::payload::ClusterReader;
    use crate::{PageSource, bvh_levels, gpu_mesh};

    /// The clusters drawn when these groups are refined.
    fn cut(mesh: &NaniteMesh, refined: [bool; 3]) -> Vec<u32> {
        let from = [2, 2, 0, 0, 1, 1];
        (0..mesh.clusters.len())
            .filter(|&i| {
                let into = mesh.clusters[i].group as usize;
                refined.get(into).copied().unwrap_or(true) && !from.get(i).is_some_and(|g: &usize| refined[*g])
            })
            .map(|i| i as u32)
            .collect()
    }

    #[test]
    fn fixture_has_three_levels_and_fourteen_clusters() {
        let mesh = three_levels();
        assert_eq!(mesh, three_levels(), "the same bytes every time");
        let levels = mesh.clusters.iter().map(|c| c.counts[2]).collect::<Vec<_>>();
        assert_eq!(levels, [2, 2, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(bvh_levels(&mesh.bvh), 2);
        assert_eq!(mesh.header.source_triangles, 784);
        for level in 0..3 {
            let triangles: u32 =
                mesh.clusters.iter().filter(|c| c.counts[2] == level).map(|c| u32::from(c.counts[1])).sum();
            println!("level {level}: {triangles} triangles");
        }
        let record = gpu_mesh(&mesh.header, 5, 7);
        assert_eq!((record.cluster_base, record.bvh_base, record.half_extent[0]), (5, 7, 3.5));
    }

    #[test]
    fn a_mesh_with_roots_on_two_pages_is_the_same_mesh() {
        let (whole, mesh) = (three_levels(), roots_on_two_pages());
        crate::format::check_tables(&mesh).unwrap();
        assert_eq!(mesh.clusters.iter().map(|c| c.page).collect::<Vec<_>>()[..4], [0, 1, 2, 2]);
        for (id, header) in (0..).zip(&mesh.clusters) {
            let words = |mesh: &NaniteMesh| mesh.cluster_words(id)[..crate::payload::words_of(header)].to_vec();
            assert_eq!(words(&mesh), words(&whole), "cluster {id}");
        }
    }

    #[test]
    fn fixture_errors_and_spheres_follow_the_rules_of_the_dag() {
        let mesh = three_levels();
        let sphere = |s: [f32; 4]| (Vec3::new(s[0], s[1], s[2]), s[3]);
        for (i, c) in mesh.clusters.iter().enumerate() {
            assert!(c.parent_error > c.self_error, "cluster {i}");
            let ((a, r), (b, s)) = (sphere(c.lod_sphere), sphere(c.parent_sphere));
            assert!(a.distance(b) + r <= s * 1.0001, "cluster {i}: the parent's sphere holds its own");
            assert_eq!(c.child_page == NONE, c.counts[2] == 0);
            assert_eq!(c.counts[2] == 2, c.parent_error == ROOT_ERROR);
            if c.child_page != NONE {
                // Parents and children hold the same twenty bytes.
                let page = mesh.pages[c.child_page as usize];
                let children = &mesh.clusters[page.first_cluster as usize..][..page.cluster_count as usize];
                assert!(children.iter().all(|k| k.parent_error == c.self_error && k.parent_sphere == c.lod_sphere));
                assert!(
                    mesh.page_parents[page.first_parent as usize..][..page.parent_count as usize].contains(&c.page)
                );
            }
        }
    }

    #[test]
    fn fixture_hierarchy_reaches_every_cluster_once_and_holds_it() {
        let mesh = three_levels();
        let mut seen = vec![0; mesh.clusters.len()];
        for node in &mesh.bvh {
            for child in node.children.iter().filter(|c| c.child != NONE && c.child & BVH_LEAF != 0) {
                let first = child.child & 0x3ff_ffff;
                for at in first..=first + (child.child >> 26 & 31) {
                    let c = mesh.clusters[at as usize];
                    seen[at as usize] += 1;
                    assert_eq!((c.parent_sphere, c.parent_error), (child.lod_sphere, child.max_parent_error));
                    for axis in 0..3 {
                        let gap = (c.cull_center[axis] - child.center[axis]).abs() + c.half_extent[axis];
                        assert!(gap <= child.half_extent[axis], "cluster {at}");
                    }
                }
            }
        }
        assert_eq!(seen, [1; 14]);
    }

    #[test]
    fn every_cut_of_the_fixture_is_watertight() {
        let mesh = three_levels();
        for refined in [[false; 3], [false, false, true], [true, false, true], [false, true, true], [true; 3]] {
            let mut edges: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
            let mut area = 0i64;
            for id in cut(&mesh, refined) {
                let header = &mesh.clusters[id as usize];
                let cluster = ClusterReader::new(mesh.cluster_words(id), header).unwrap();
                for t in 0..cluster.triangle_count() {
                    let v = cluster.triangle(t).vertices.map(|v| cluster.grid(v as usize));
                    for i in 0..3 {
                        let (a, b) = (v[i], v[(i + 1) % 3]);
                        *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { 1000 };
                    }
                    let [a, b, c] = v.map(|p| p.map(i64::from));
                    let up = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
                    assert!(up > 0, "every face looks up");
                    area += up;
                }
            }
            let step = i64::from(SPACING);
            assert_eq!(area, 2 * i64::from(WIDE * DEEP) * step * step, "{refined:?}");
            // 1001 is one use in each direction. Only the sheet's border is used once.
            assert!(edges.values().all(|uses| matches!(uses, 1 | 1000 | 1001)), "{refined:?}");
            assert_eq!(edges.values().filter(|uses| **uses != 1001).count() as i32, 2 * (WIDE + DEEP), "{refined:?}");
        }
    }

    #[test]
    fn fixture_bounds_and_cones_hold_every_triangle() {
        let mesh = three_levels();
        for (id, header) in mesh.clusters.iter().enumerate() {
            let cluster = ClusterReader::new(mesh.cluster_words(id as u32), header).unwrap();
            let center = Vec3::from(header.cull_center);
            for v in 0..cluster.vertex_count() {
                let d = cluster.position(v) - center;
                assert!(d.abs().cmple(Vec3::from(header.half_extent)).all() && d.length() <= header.cull_radius);
            }
            let axis = Vec3::new(header.cone[0] as f32, header.cone[1] as f32, header.cone[2] as f32).normalize();
            let sine = f32::from(header.cone[3]) / 127.0;
            assert!(header.cone[3] < 127, "cluster {id} has a usable cone");
            for t in 0..cluster.triangle_count() {
                let [a, b, c] = cluster.triangle(t).vertices.map(|v| cluster.position(v as usize));
                let normal = (b - a).cross(c - a).normalize();
                assert!(normal.dot(axis) >= (1.0 - sine * sine).sqrt());
            }
        }
    }

    #[test]
    fn fixture_pages_match_their_hashes() {
        let mesh = three_levels();
        let mut bytes = vec![0; PAGE_BYTES];
        for (i, page) in mesh.pages.iter().enumerate() {
            mesh.read_page(i as u32, &mut bytes).unwrap();
            assert_eq!(*blake3::hash(&bytes).as_bytes(), page.digest);
        }
        assert!(mesh.read_page(4, &mut bytes).is_err());
        assert!(mesh.read_page(0, &mut bytes[1..]).is_err());
    }
}
