//! Works out on the processor how coarse a view has to be so that no list of the culling can overflow, for a frame
//! that the counts of the frames before say nothing about: the first one, one after a cut, and one after a quick turn.
//!
//! The answer is an upper bound. It counts everything in view, hidden or not, and each mesh as if all of it were as
//! near as its nearest point. In a frame like that little is known to be hidden, so the bound isn't far off.
//!
//! The triangles are counted the same way, for the triangle budget. That is an estimate and not a bound.

use glam::{Vec3, Vec4};
use horizon_nanite::gpu::*;
use horizon_nanite::{MAX_BVH_LEVELS, MeshAsset};

use crate::budget::{Curve, STEPS};
use crate::{Camera, Projection3D, RenderWorld3D, View3D, view};

/// Errors in metres are sorted into bins, four to a doubling, from 2^-24 m on.
const BINS: usize = 160;
pub(crate) const PER_DOUBLING: f32 = 4.0;
const FIRST: f32 = -24.0;

/// The bin of an error. Everything in it is at least [`edge`] of it.
fn bin(error: f32) -> usize {
    // Of nothing and of what isn't a number, the finest.
    (((error.log2() - FIRST) * PER_DOUBLING).floor().max(0.0) as usize).min(BINS - 1)
}
fn edge(bin: usize) -> f32 {
    ((bin as f32) / PER_DOUBLING + FIRST).exp2()
}

/// For each bin, how many there are when a mesh may be off by its edge.
type Counts = [u32; BINS];

/// Of one mesh.
struct Cuts {
    /// Clusters that are looked at, and the most that are drawn of them.
    tested: Counts,
    drawn: Counts,
    /// The triangles that are drawn.
    triangles: Counts,
    /// Nodes of each level.
    nodes: Vec<Counts>,
    /// Whether its coarse levels are cubes, see `brick.rs` of `horizon-nanite`.
    bricks: bool,
    /// Round everything whose distance decides about its detail, from the middle of the mesh.
    reach: f32,
}

/// Adds one to every bin whose edge is less than `error`.
fn until(counts: &mut Counts, error: f32) {
    counts[..bins_below(error)].iter_mut().for_each(|count| *count += 1);
}
fn bins_below(error: f32) -> usize {
    if error <= edge(0) {
        return 0;
    }
    let last = bin(error);
    // Rounding of the logarithm must not lose a bin.
    let last = if last + 1 < BINS && edge(last + 1) < error { last + 1 } else { last };
    if edge(last) < error { last + 1 } else { last }
}

impl Cuts {
    fn new(mesh: &dyn MeshAsset) -> Self {
        let middle = Vec3::from(gpu_mesh_center(mesh));
        let mut cuts = Self { tested: [0; BINS], drawn: [0; BINS], triangles: [0; BINS], nodes: vec![], bricks: false, reach: 0.0 };
        cuts.bricks = mesh.clusters().iter().any(|cluster| cluster.layout_bits & CLUSTER_BRICKS != 0);
        let mut grow = |sphere: [f32; 4]| {
            let sphere = Vec4::from(sphere);
            if sphere.is_finite() {
                cuts.reach = cuts.reach.max(sphere.truncate().distance(middle) + sphere.w);
            }
        };
        let mut change = [0i32; BINS + 1];
        let mut triangles = [0i64; BINS + 1];
        for cluster in mesh.clusters() {
            grow(cluster.lod_sphere);
            grow(cluster.parent_sphere);
            until(&mut cuts.tested, cluster.parent_error);
            // From its own error up to its parent's. The bin its own error lies in counts, because finer meshes in it
            // may still draw it.
            let first = bins_below(cluster.self_error).saturating_sub(1);
            let end = bins_below(cluster.parent_error).max(first);
            change[first] += 1;
            change[end] -= 1;
            // The one cut at the bin's edge, without what else may be drawn in it.
            let (first, end) = (bins_below(cluster.self_error), bins_below(cluster.parent_error));
            if first < end {
                triangles[first] += i64::from(cluster.counts[1]);
                triangles[end] -= i64::from(cluster.counts[1]);
            }
        }
        let mut now = 0;
        for (count, change) in cuts.triangles.iter_mut().zip(triangles) {
            now += change;
            *count = now as u32;
        }
        let mut now = 0;
        for (count, change) in cuts.drawn.iter_mut().zip(change) {
            now += change;
            *count = now as u32;
        }
        // Coarser never draws more, whatever the bins say.
        for at in (0..BINS - 1).rev() {
            cuts.drawn[at] = cuts.drawn[at].max(cuts.drawn[at + 1]);
        }
        // Finer than the first bin is all there is.
        cuts.drawn[0] = cuts.drawn[0].max(mesh.clusters().iter().filter(|c| c.self_error <= edge(0)).count() as u32);
        let mut level = vec![(0u32, f32::INFINITY)];
        while !level.is_empty() && cuts.nodes.len() < MAX_BVH_LEVELS as usize {
            let mut counts = [0; BINS];
            let mut next = vec![];
            for (node, error) in &level {
                until(&mut counts, *error);
                let Some(node) = mesh.bvh().get(*node as usize) else { continue };
                next.extend(
                    node.children
                        .iter()
                        .filter(|child| child.child != NONE && child.child >> 31 == 0)
                        .map(|child| (child.child, child.max_parent_error.min(*error))),
                );
            }
            cuts.nodes.push(counts);
            level = next;
        }
        cuts
    }
}

fn gpu_mesh_center(mesh: &dyn MeshAsset) -> [f32; 3] {
    horizon_nanite::gpu_mesh(mesh.header(), 0, 0).bounds_center
}

/// How full the lists get at most.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Bound {
    pub nodes: u64,
    /// The nodes below the first of each mesh. A larger error makes them fewer, and never the first ones.
    pub deeper: u64,
    pub tested: u64,
    pub drawn: u64,
}

impl Bound {
    /// The share of the fullest list that a larger error can help, which has all its room at 1.
    pub fn share(self) -> f32 {
        let share = |count: u64, room: u32| count as f32 / room as f32;
        share(self.deeper, QUEUE_CAP).max(share(self.tested, CLUSTER_CAP)).max(share(self.drawn, VISIBLE_CAP))
    }
}

#[derive(Default)]
pub(crate) struct Forecast {
    /// By handle, with the middle and the half size of each.
    meshes: Vec<Option<(GpuMesh, Box<Cuts>)>>,
    /// Whether any of them gets made of cubes further away.
    bricks: bool,
    /// Instances in view by mesh and bin.
    seen: Vec<u32>,
}

impl Forecast {
    /// A turn or a way in one frame after which the lists of the last one say little.
    const TURN: f32 = 0.12;
    const WAY: f32 = 2.0;
    /// What it leaves free, because it takes the camera's place and the GPU rounds.
    const FULL: f32 = 0.98;

    pub fn learn(&mut self, world: &RenderWorld3D) {
        for (handle, mesh) in &world.meshes {
            let at = handle.0 as usize;
            if self.meshes.len() <= at {
                self.meshes.resize_with(at + 1, || None);
            }
            self.meshes[at] = Some((horizon_nanite::gpu_mesh(mesh.header(), 0, 0), Box::new(Cuts::new(mesh.as_ref()))));
        }
        if !world.meshes.is_empty() {
            self.bricks = self.meshes.iter().flatten().any(|(_, cuts)| cuts.bricks);
        }
    }

    pub fn forget(&mut self) {
        self.meshes.clear();
        self.bricks = false;
    }

    /// Whether a view shows something else than in the frame before.
    pub fn is_sudden(view: &View3D) -> bool {
        let (now, before): (&Camera, &Camera) = (&view.camera, &view.previous);
        view.cut
            || now.projection != before.projection
            || now.rotation.angle_between(before.rotation) > Self::TURN
            || now.position.distance(before.position) > Self::WAY
    }

    /// Whether any shape that is there gets made of cubes further away.
    pub fn has_bricks(&self) -> bool {
        self.bricks
    }

    /// By how much the error of a view has to grow so that no list can overflow, up to `most`.
    #[cfg(test)]
    pub fn coarser(&mut self, world: &RenderWorld3D, view: &View3D, size: [u32; 2], most: f32) -> f32 {
        self.look(world, view, size);
        self.lists(most)
    }

    /// The same for the view of the last [`look`](Self::look).
    pub fn lists(&self, most: f32) -> f32 {
        let steps = (most.log2() * PER_DOUBLING) as usize;
        let step = (0..steps).find(|step| self.bound(*step).share() <= Self::FULL).unwrap_or(steps);
        (step as f32 / PER_DOUBLING).exp2()
    }

    /// The triangles in the view of the last [`look`](Self::look), hidden ones too, for every step of its error.
    pub fn triangles(&self) -> Curve {
        let mut curve = [0u64; STEPS];
        for (seen, mesh) in self.seen.chunks_exact(BINS).zip(&self.meshes) {
            let Some((_, cuts)) = mesh else { continue };
            for (at, count) in seen.iter().enumerate().filter(|(_, count)| **count > 0) {
                for (step, sum) in curve.iter_mut().enumerate() {
                    *sum += u64::from(*count) * u64::from(cuts.triangles[(at + step).min(BINS - 1)]);
                }
            }
        }
        Curve(curve.map(|count| count as f32))
    }

    /// The bound for a view as it is.
    #[cfg(test)]
    pub fn of(&mut self, world: &RenderWorld3D, view: &View3D, size: [u32; 2]) -> Bound {
        self.look(world, view, size);
        self.bound(0)
    }

    /// Sorts what is in view.
    pub fn look(&mut self, world: &RenderWorld3D, view: &View3D, size: [u32; 2]) {
        self.seen.clear();
        self.seen.resize(self.meshes.len() * BINS, 0);
        let camera = &view.camera;
        let planes = view::planes(camera, size).map(Vec4::from);
        let lod_scale = view::lod_scale(camera, size[1], view.settings.threshold_px);
        let far = view.settings.detail_distance;
        let grows = if far > 0.0 { 1.0 / far.max(1e-3) } else { 0.0 };
        let ortho = matches!(camera.projection, Projection3D::Orthographic { .. });
        for instance in &world.instances {
            let at = instance.mesh as usize;
            let Some(Some((mesh, cuts))) = self.meshes.get(at) else { continue };
            if instance.flags & INSTANCE_VISIBLE == 0 {
                continue;
            }
            // With bones, the sphere round the pose stands for all of it, and the errors grow with the bones.
            let pose = (instance.pose != 0).then(|| world.instances.get(instance.pose as usize)).flatten();
            let (middle, radius, reach, stretch) = match pose.map(|pose| pose.world) {
                Some([[x, y, z, radius], [.., stretch], _]) => (Vec3::new(x, y, z), radius, radius, stretch),
                None => (mesh.bounds_center.into(), mesh.bounds_radius, cuts.reach, 1.0),
            };
            let middle = middle.extend(1.0);
            let middle = Vec3::from(instance.world.map(|row| Vec4::from(row).dot(middle))) - camera.position;
            let radius = radius * instance.max_scale;
            if planes.iter().any(|plane| plane.dot(middle.extend(1.0)) < -radius * 1.001 - 1e-3) {
                continue;
            }
            let nearest = (middle.length() - reach * instance.max_scale).max(camera.near) * 0.999;
            let leaves = instance.flags & INSTANCE_LEAVES != 0 && !view.settings.coarser_leaves;
            let grows = if leaves { 0.0 } else { grows };
            let limit = if ortho { 1.0 } else { nearest * (nearest * grows).max(1.0) };
            let error = limit * instance_coarser(instance.flags) / (instance.max_scale * stretch.max(1e-6) * lod_scale);
            self.seen[at * BINS + bin(error)] += 1;
        }
    }

    /// The lists when the error is 2^(steps / 4) times as large as it was for [`look`](Self::look).
    fn bound(&self, steps: usize) -> Bound {
        let mut nodes = [0u64; MAX_BVH_LEVELS as usize];
        let mut sum = Bound::default();
        for (seen, mesh) in self.seen.chunks_exact(BINS).zip(&self.meshes) {
            let Some((_, cuts)) = mesh else { continue };
            for (at, count) in seen.iter().enumerate().filter(|(_, count)| **count > 0) {
                let at = (at + steps).min(BINS - 1);
                let times = |counts: &Counts| u64::from(*count) * u64::from(counts[at]);
                sum.tested += times(&cuts.tested);
                sum.drawn += times(&cuts.drawn);
                nodes.iter_mut().zip(&cuts.nodes).for_each(|(sum, level)| *sum += times(level));
            }
        }
        sum.nodes = nodes.into_iter().max().unwrap_or(0);
        sum.deeper = nodes.into_iter().skip(1).max().unwrap_or(0);
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bin_holds_what_is_not_below_its_edge() {
        for step in 0..4000 {
            let error = ((step as f32 / 100.0) - 25.0).exp2();
            let at = bin(error);
            assert!(at == 0 || edge(at) <= error * 1.0001, "{error}");
            assert_eq!(bins_below(error), (0..BINS).filter(|bin| edge(*bin) < error).count(), "{error}");
        }
        assert_eq!([bin(0.0), bin(f32::NAN), bin(f32::INFINITY)], [0, 0, BINS - 1]);
        assert_eq!([bins_below(0.0), bins_below(f32::INFINITY)], [0, BINS]);
    }

    /// The triangles of the cut through a mesh, counted cluster by cluster.
    fn cut(mesh: &dyn MeshAsset, error: f32) -> u64 {
        let drawn = |cluster: &&GpuClusterHeader| cluster.self_error <= error && error < cluster.parent_error;
        mesh.clusters().iter().filter(drawn).map(|cluster| u64::from(cluster.counts[1])).sum()
    }

    #[test]
    fn the_triangles_of_a_view_are_those_of_the_cuts_of_its_meshes() {
        let mesh = std::sync::Arc::new(crate::cull::tests::shapes::cooked().swap_remove(0));
        let mut world = RenderWorld3D { meshes: vec![(crate::MeshHandle(0), mesh.clone() as _)], ..Default::default() };
        let mut forecast = Forecast::default();
        forecast.learn(&world);
        let view = View3D { extent: [1920, 1080], ..Default::default() };
        let reach = forecast.meshes[0].as_ref().unwrap().1.reach;
        let mut spread = 0;
        for away in [10.0f32, 40.0, 160.0] {
            let place = view.camera.position + view.camera.rotation * Vec3::NEG_Z * (away + reach);
            let middle = Vec3::from(gpu_mesh_center(mesh.as_ref()));
            let mut instance = crate::cull::tests::shapes::instance(0, place - middle, glam::Quat::IDENTITY, Vec3::ONE);
            instance.flags |= INSTANCE_VISIBLE;
            world.instances = vec![instance; 3];
            forecast.look(&world, &view, view.extent);
            let curve = forecast.triangles();
            let nearest = away * 0.999;
            let error = nearest / view::lod_scale(&view.camera, 1080, view.settings.threshold_px);
            for (step, triangles) in curve.0.iter().enumerate() {
                let coarser = (step as f32 / PER_DOUBLING).exp2();
                // The bin's edge is finer by up to a step.
                let (fine, coarse) =
                    (cut(mesh.as_ref(), edge(bin(error * coarser))), cut(mesh.as_ref(), error * coarser));
                assert_eq!(*triangles, 3.0 * fine as f32, "{away} m, step {step}, exact {coarse}");
            }
            spread += usize::from(curve.0[0] > curve.0[STEPS - 1]);
        }
        assert!(spread > 0, "no view got coarser");
    }
}
