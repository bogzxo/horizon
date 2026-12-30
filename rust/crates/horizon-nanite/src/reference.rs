//! The cut on the CPU, for tests. It looks at every cluster, one after the other, and knows nothing of
//! the hierarchy, so there is nothing in it that could go wrong in the same way as on the GPU.

use glam::Vec3;

use crate::NaniteMesh;
use crate::gpu::NONE;
use crate::rooms::List;

/// `refine` of `cull.wgsl` for an instance without a transform. The allowed error never falls with the distance, so
/// what is coarser and has a sphere around that of the finer is never refined later.
pub(crate) fn refine(sphere: [f32; 4], error: f32, camera: Vec3, near: f32, lod_scale: f32, falloff: f32) -> bool {
    let center = Vec3::new(sphere[0], sphere[1], sphere[2]) - camera;
    let nearest = (center.length() - sphere[3]).max(near);
    error * lod_scale > nearest * (nearest * falloff).max(1.0)
}

pub(crate) fn cut(
    mesh: &NaniteMesh,
    camera: Vec3,
    near: f32,
    lod_scale: f32,
    falloff: f32,
    resident: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    cut_where(mesh, &|sphere, error| refine(sphere, error, camera, near, lod_scale, falloff), resident)
}

/// The cut for any question about a group's sphere and error whose answer never turns from no to yes on the
/// way to something finer.
pub(crate) fn cut_where(
    mesh: &NaniteMesh,
    refined: &dyn Fn([f32; 4], f32) -> bool,
    resident: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    let refined = |cluster: u32, group: List, error: f32| {
        let c = &mesh.clusters[cluster as usize];
        refined(if group == List::Into { c.parent_sphere } else { c.lod_sphere }, error)
    };
    cut_by(mesh, &refined, resident)
}

/// The same for a question that names the group by one of its clusters: the one that cluster was simplified into, or the one it is
/// from.
pub(crate) fn cut_by(
    mesh: &NaniteMesh,
    refined: &dyn Fn(u32, List, f32) -> bool,
    resident: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    let drawn = |cluster: &u32| {
        let c = &mesh.clusters[*cluster as usize];
        // Something coarser is good enough, or this is not here yet and something coarser stands in.
        if !refined(*cluster, List::Into, c.parent_error) || !resident(c.page) {
            return false;
        }
        // Something finer is needed, and it is here.
        let finer = c.child_page != NONE && refined(*cluster, List::From, c.self_error) && resident(c.child_page);
        !finer
    };
    (0..mesh.clusters.len() as u32).filter(drawn).collect()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests {
    use std::collections::{HashMap, HashSet};

    use horizon_core::threading::WorkScheduler;

    use super::*;
    use crate::cook::shapes::{Random, broken, twelve};
    use crate::gpu::{BVH_LEAF, GpuBvhNode};
    use crate::payload::ClusterReader;
    use crate::{CookOptions, cook};

    const NEAR: f32 = 0.1;

    fn cooked(closed_only: bool) -> Vec<(&'static str, NaniteMesh)> {
        let jobs = WorkScheduler::new(4);
        let shapes = twelve().into_iter().filter(|s| s.closed || !closed_only);
        shapes.map(|s| (s.name, cook(&s.mesh, &CookOptions::default(), &jobs).unwrap())).collect()
    }

    /// A camera somewhere around or inside the mesh, and the scale for a screen of 1080 lines at a
    /// threshold from a tenth of a pixel to a thousand pixels, evenly over the powers of ten.
    fn view(mesh: &NaniteMesh, random: &mut Random) -> (Vec3, f32) {
        let (lo, hi) = (Vec3::from(mesh.header.bounds_min), Vec3::from(mesh.header.bounds_max));
        let far = (hi - lo).length() * 10.0f32.powf(random.unit() * 2.0 - 1.0);
        let camera = (lo + hi) * 0.5 + random.vector() * far;
        (camera, 935.0 / 10.0f32.powf(random.unit() * 4.0 - 1.0))
    }

    /// Where the allowed error begins to grow with the distance: nowhere for every third camera, and else from close
    /// up to far behind the mesh.
    fn falloff(mesh: &NaniteMesh, turn: usize, random: &mut Random) -> f32 {
        let size = (Vec3::from(mesh.header.bounds_max) - Vec3::from(mesh.header.bounds_min)).length();
        if turn.is_multiple_of(3) { 0.0 } else { 1.0 / (size * 10.0f32.powf(random.unit() * 3.0 - 2.0)) }
    }

    /// Pages loaded in a random order that keeps the streamer's promise: parents first.
    fn residency(mesh: &NaniteMesh, random: &mut Random) -> Vec<bool> {
        let share = random.unit() * 1.2;
        let mut resident = vec![false; mesh.pages.len()];
        for (i, page) in mesh.pages.iter().enumerate() {
            let parents = &mesh.page_parents[page.first_parent as usize..][..page.parent_count as usize];
            let clusters = &mesh.clusters[page.first_cluster as usize..][..page.cluster_count as usize];
            let root = clusters.iter().any(|c| c.parent_error == crate::ROOT_ERROR);
            resident[i] = root || parents.iter().all(|p| resident[*p as usize]) && random.unit() < share;
        }
        resident
    }

    /// How often each welded edge is used, once for each direction.
    pub(crate) fn edges(mesh: &NaniteMesh, cut: &[u32]) -> HashMap<([u32; 3], [u32; 3]), [u32; 2]> {
        let mut edges: HashMap<_, [u32; 2]> = HashMap::new();
        for id in cut {
            let cluster = ClusterReader::new(mesh.cluster_words(*id), &mesh.clusters[*id as usize]).unwrap();
            for t in 0..cluster.triangle_count() {
                let v = cluster.triangle(t).vertices.map(|v| cluster.grid(v as usize));
                for i in 0..3 {
                    let (a, b) = (v[i], v[(i + 1) % 3]);
                    edges.entry((a.min(b), a.max(b))).or_default()[usize::from(a < b)] += 1;
                }
            }
        }
        edges
    }

    #[test]
    fn every_cut_is_watertight() {
        let mut random = Random(3);
        for (name, mesh) in cooked(true) {
            let mut seen = HashSet::new();
            for turn in 0..500 {
                let (camera, scale) = view(&mesh, &mut random);
                // Every other camera sees a mesh that is still being streamed in.
                let resident = if turn % 2 == 0 { vec![true; mesh.pages.len()] } else { residency(&mesh, &mut random) };
                let falloff = falloff(&mesh, turn, &mut random);
                let cut = mesh.cut_with(camera, NEAR, scale, falloff, &|p| resident[p as usize]);
                assert!(!cut.is_empty(), "{name}: camera {turn}");
                if seen.insert(cut.clone()) {
                    let open = edges(&mesh, &cut).values().filter(|uses| **uses != [1, 1]).count();
                    assert_eq!(open, 0, "{name}: camera {turn} at {camera} with scale {scale}");
                }
            }
            println!("{name:<20} 500 cameras, {} different cuts", seen.len());
        }
    }

    /// The sun's cut. It goes from the leaves to the roots with the scale, and never gets finer on the way.
    #[test]
    fn every_orthographic_cut_is_watertight() {
        let mut random = Random(11);
        for (name, mesh) in cooked(true) {
            let size = (Vec3::from(mesh.header.bounds_max) - Vec3::from(mesh.header.bounds_min)).length();
            let mut last = usize::MAX;
            for step in 0..60 {
                // One texel from a millionth of the mesh to ten times its size.
                let scale = 1.0 / (size * 10.0f32.powf(step as f32 * 7.0 / 59.0 - 6.0));
                let cut = mesh.cut_ortho(scale, &|_| true);
                assert!(!cut.is_empty() && cut.len() <= last, "{name}: {} clusters after {last}", cut.len());
                last = cut.len();
                let resident = residency(&mesh, &mut random);
                for cut in [cut, mesh.cut_ortho(scale, &|p| resident[p as usize])] {
                    let open = edges(&mesh, &cut).values().filter(|uses| **uses != [1, 1]).count();
                    assert_eq!(open, 0, "{name}: scale {scale}");
                }
            }
            let leaves = mesh.clusters.iter().filter(|c| c.child_page == NONE).count();
            assert_eq!(mesh.cut_ortho(f32::MAX, &|_| true).len(), leaves, "{name}");
        }
    }

    #[test]
    fn cut_covers_each_leaf_once() {
        let mut random = Random(5);
        let jobs = WorkScheduler::new(4);
        let odd = broken().into_iter().map(|s| (s.name, cook(&s.mesh, &CookOptions::default(), &jobs).unwrap()));
        for (name, mesh) in cooked(false).into_iter().chain(odd) {
            // By the bits that parents and children share.
            let key = |sphere: [f32; 4], error: f32, page: u32| (sphere.map(f32::to_bits), error.to_bits(), page);
            let mut parents: HashMap<_, Vec<usize>> = HashMap::new();
            for (i, c) in mesh.clusters.iter().enumerate().filter(|(_, c)| c.child_page != NONE) {
                parents.entry(key(c.lod_sphere, c.self_error, c.child_page)).or_default().push(i);
            }
            for turn in 0..100 {
                let (camera, scale) = view(&mesh, &mut random);
                let resident = if turn % 2 == 0 { vec![true; mesh.pages.len()] } else { residency(&mesh, &mut random) };
                let falloff = falloff(&mesh, turn, &mut random);
                let cut = mesh.cut_with(camera, NEAR, scale, falloff, &|p| resident[p as usize]);
                let mut drawn = vec![0; mesh.clusters.len()];
                cut.iter().for_each(|c| drawn[*c as usize] = 1);
                // The fewest and the most drawn clusters on any way up from here. Coarse clusters come
                // first, so whatever is above is known already.
                let mut ways: Vec<(u32, u32)> = vec![];
                for (i, c) in mesh.clusters.iter().enumerate() {
                    let above = parents.get(&key(c.parent_sphere, c.parent_error, c.page));
                    let above = above.into_iter().flatten().map(|p| ways[*p]);
                    let (lo, hi) = above.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or((0, 0));
                    ways.push((lo + drawn[i], hi + drawn[i]));
                    if c.child_page == NONE {
                        assert_eq!(ways[i], (1, 1), "{name}: leaf {i}, camera {turn}");
                    }
                }
            }
        }
    }

    /// The clusters the shader's walk through the hierarchy finds, and the nodes it looks at.
    fn walk(mesh: &NaniteMesh, camera: Vec3, scale: f32, falloff: f32) -> (Vec<u32>, usize) {
        let (mut found, mut queue, mut visited) = (vec![], vec![0u32], 0);
        while let Some(at) = queue.pop() {
            visited += 1;
            let node: &GpuBvhNode = &mesh.bvh[at as usize];
            for child in node.children.iter().filter(|c| c.child != NONE) {
                if !refine(child.lod_sphere, child.max_parent_error, camera, NEAR, scale, falloff) {
                    continue;
                }
                if child.child & BVH_LEAF == 0 {
                    queue.push(child.child);
                } else {
                    let first = child.child & 0x3ff_ffff;
                    found.extend(first..=first + (child.child >> 26 & 31));
                }
            }
        }
        found.sort_unstable();
        (found, visited)
    }

    #[test]
    fn the_hierarchy_never_hides_a_cluster_of_the_cut() {
        let mut random = Random(9);
        for (name, mesh) in cooked(false) {
            let mut most = 0;
            for turn in 0..200 {
                let (camera, scale) = view(&mesh, &mut random);
                let falloff = falloff(&mesh, turn, &mut random);
                let (found, visited) = walk(&mesh, camera, scale, falloff);
                most = most.max(visited);
                let cut = mesh.cut_with(camera, NEAR, scale, falloff, &|_| true);
                assert!(found.windows(2).all(|w| w[0] < w[1]), "{name}: every cluster is found once");
                assert!(cut.iter().all(|c| found.binary_search(c).is_ok()), "{name} from {camera}");
                // Leaves hold exactly what their clusters hold, so nothing is found that isn't refined.
                assert!(found.iter().all(|c| {
                    let c = &mesh.clusters[*c as usize];
                    refine(c.parent_sphere, c.parent_error, camera, NEAR, scale, falloff)
                }));
            }
            assert_eq!(
                walk(&mesh, Vec3::from(mesh.header.bounds_min), 1e6, 0.0).0.len(),
                mesh.clusters.len(),
                "{name}"
            );
            println!("{name:<20} at most {most} of {} nodes", mesh.bvh.len());
        }
    }

    #[test]
    fn far_away_only_the_roots_are_drawn_and_close_up_only_the_leaves() {
        for (name, mesh) in cooked(false) {
            let far = mesh.cut(Vec3::splat(1.0e7), NEAR, 935.0, &|_| true);
            assert!(far.iter().all(|c| mesh.clusters[*c as usize].parent_error == crate::ROOT_ERROR), "{name}");
            let near = mesh.cut(Vec3::from(mesh.header.bounds_min), NEAR, 1.0e9, &|_| true);
            assert!(near.iter().all(|c| mesh.clusters[*c as usize].child_page == NONE), "{name}");
        }
    }
}
