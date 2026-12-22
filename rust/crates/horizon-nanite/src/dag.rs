//! Levels, errors and spheres (plan section 4.2).
//!
//! Each round joins the clusters nothing has replaced yet into groups, halves the triangles of every
//! group and splits the result into the clusters of the next round. All children of a group get the
//! group's sphere and error as their `parent_*`, and all its parents get the same bits as their own.
//! That is what makes a cut change over from the one to the other in all of them at once.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use glam::{DVec3, Vec3};
use meshopt::{PositionDataAdapter, RadiusDataAdapter};

use crate::cluster::{self, Face, Surface, adapter, edge_keys};
use crate::gpu::NONE;
use crate::leaves::{self, Mean, Moved};
use crate::simplify::{CHANNELS, Coarse, Locks, Sample, Source, channels, drop_shells, simplify};
use crate::{CookError, Jobs, ROOT_ERROR, group};

/// A group is stuck when it keeps more than this share of its triangles.
const STUCK: f64 = 0.85;
/// A cluster becomes a root when its groups got stuck this often. Section 4.2 says 2. That leaves meshes
/// with much border, like flat-shaded ones, with dozens of roots, though most of those groups come loose
/// once the ones around them have changed.
const STRIKES: u8 = 8;
/// After every so many rounds the attributes count half as much for the choice of collapses.
/// `u32::MAX` keeps them at full strength; nothing else has to change, but meshes must be cooked again.
///
/// Measured at a threshold of 1 pixel with 1080 lines, for 2 against full strength:
/// - Bought: the normals of a rock 30 radii away are off by 22.2 instead of 29.7 degrees (95th
///   percentile), and the UVs of a sphere there by 1.15 instead of 2.04 pixels (99th percentile).
/// - Paid: that rock takes 3,278 instead of 2,525 triangles, and a mesh of a million triangles 3 radii
///   away takes 70,902 instead of 51,189.
const HALVE_WEIGHTS: u32 = 2;
const CLUSTERS_PER_JOB: usize = 256;
/// The last groups have a whole mesh of samples each, so those are measured in parts.
const SAMPLES_PER_JOB: usize = 4096;
/// The rounds in which the middles of edges are measured as well as the vertices. Later the new faces
/// are so much larger than those of the source that the vertices are close enough together.
const MIDDLES: u32 = 2;
/// The farthest place can lie between those that were measured. With 40,000 random places on each of the
/// test meshes the distance was at most 1.09 times the measured one.
const SAFETY: f64 = 1.1;

pub(crate) struct Node {
    pub faces: Vec<Face>,
    pub bounds: Bounds,
    /// 0 for the finest.
    pub level: u8,
    pub masked: bool,
    /// The group this cluster was simplified from.
    pub from: Option<u32>,
    /// The group it was simplified into. `None` for a root.
    pub into: Option<u32>,
    pub lod_sphere: [f32; 4],
    pub self_error: f32,
    pub parent_sphere: [f32; 4],
    pub parent_error: f32,
    strikes: u8,
    /// The vertices of the source that this cluster stands for, until something replaces it.
    samples: Vec<Sample>,
}

/// Clusters that are replaced together, and what replaces them.
pub(crate) struct Group {
    pub children: Vec<u32>,
    pub parents: Vec<u32>,
    pub round: u32,
}

pub(crate) struct Dag {
    pub nodes: Vec<Node>,
    /// The parents of a group always belong to later groups than the group itself.
    pub groups: Vec<Group>,
    pub roots: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub center: [f32; 3],
    pub half_extent: [f32; 3],
    /// Around `center`.
    pub radius: f32,
    pub sphere: [f32; 4],
    /// `GpuClusterHeader::cone`.
    pub cone: [i8; 4],
}

/// Runs jobs and collects what they return, in the order of their numbers. A job that never ran means
/// that `jobs` gave up.
pub(crate) fn collect<T: Send + 'static>(
    jobs: &dyn Jobs,
    count: usize,
    job: impl Fn(usize) -> T + Send + Sync + 'static,
) -> Result<Vec<T>, CookError> {
    let results: Arc<Vec<Mutex<Option<T>>>> = Arc::new((0..count).map(|_| Mutex::new(None)).collect());
    let into = results.clone();
    jobs.run(
        count,
        Arc::new(move |i| {
            let result = job(i);
            *into[i].lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
        }),
    );
    let take = |slot: &Mutex<Option<T>>| slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    results.iter().map(|slot| take(slot).ok_or(CookError::Cancelled)).collect()
}

/// A cluster as a job leaves it.
struct Made {
    bounds: Bounds,
    masked: bool,
    faces: Vec<Face>,
}

fn make(surface: &Surface, faces: Vec<Face>) -> Made {
    Made { bounds: bounds(surface, &faces), masked: surface.is_masked(&faces[0]), faces }
}

/// The middles of a leaf cluster's edges, each once. Turning an edge moves its middle and nothing else, so
/// vertices alone would not notice.
fn middles(surface: &Surface, faces: &[Face]) -> Vec<Sample> {
    let edges = |f: &Face| {
        let [a, b, c] = surface.welded(f);
        [(a, b), (b, c), (c, a)]
    };
    let all: HashSet<(u32, u32)> = faces.iter().flat_map(edges).collect();
    let own = (0..).zip(faces).flat_map(|(face, f)| edges(f).map(|e| (face, e)));
    let once = own.filter(|(_, (a, b))| a < b || !all.contains(&(*b, *a)));
    let middle = |(a, b): (u32, u32)| ((surface.at(a) + surface.at(b)) * 0.5).as_vec3();
    once.map(|(face, edge)| Sample { place: middle(edge), middle: true, face }).collect()
}

struct Reduced {
    parents: Vec<Made>,
    coarse: Coarse,
}

/// The surface comes back with the vertices that coarser levels needed besides those of the source.
pub(crate) fn build(surface: Surface, faces: &[Face], jobs: &dyn Jobs) -> Result<(Arc<Surface>, Dag), CookError> {
    let surface = Arc::new(surface);
    enum Start {
        Source(Option<Box<Source>>),
        Clusters(Vec<Vec<Face>>),
    }
    let (shared, all) = (surface.clone(), faces.to_vec());
    let start = collect(jobs, 2, move |job| match job {
        0 => Start::Source(Source::new(&shared, &all).map(Box::new)),
        _ => Start::Clusters(cluster::split(&shared, &all)),
    })?;
    let Ok([Start::Source(Some(source)), Start::Clusters(clusters)]) = <[Start; 2]>::try_from(start) else {
        return Err(CookError::Empty);
    };
    // Every vertex counts for the first cluster that has it.
    let mut seen = vec![false; surface.vertices.len()];
    let mut samples: Vec<Vec<Sample>> = clusters
        .iter()
        .map(|faces| {
            let corners = (0..).zip(faces).flat_map(|(i, f)| surface.welded(f).map(|v| (i, v as usize)));
            let new = corners.filter(|(_, v)| !std::mem::replace(&mut seen[*v], true));
            new.map(|(face, v)| Sample { place: surface.places[v].into(), middle: false, face }).collect()
        })
        .collect();
    let shared = surface.clone();
    let count = clusters.len().div_ceil(CLUSTERS_PER_JOB);
    let leaves = collect(jobs, count, move |job| {
        let own = clusters.iter().skip(job * CLUSTERS_PER_JOB).take(CLUSTERS_PER_JOB);
        own.map(|faces| (make(&shared, faces.clone()), middles(&shared, faces))).collect::<Vec<_>>()
    })?;
    let channels = Arc::new(channels(&surface));
    let mut input = Input { surface, source: Arc::from(source), channels };
    let mut dag = Dag { nodes: vec![], groups: vec![], roots: vec![] };
    for ((made, middles), samples) in leaves.into_iter().flatten().zip(&mut samples) {
        samples.extend(middles);
        let samples = std::mem::take(samples);
        let sphere = made.bounds.sphere;
        dag.add(made, samples, 0, None, sphere, 0.0);
    }
    let mut pool: Vec<u32> = (0..dag.nodes.len() as u32).collect();
    let mut edges = vec![];
    let mut round = 0;
    while pool.len() > 1 {
        pool = dag.reduce(&mut input, &mut edges, &pool, round, jobs)?;
        round += 1;
    }
    dag.roots.extend(pool);
    dag.roots.sort_unstable();
    for root in &dag.roots {
        let node = &mut dag.nodes[*root as usize];
        (node.parent_sphere, node.parent_error) = (node.lod_sphere, ROOT_ERROR);
    }
    Ok((input.surface, dag))
}

impl Dag {
    fn add(
        &mut self,
        made: Made,
        samples: Vec<Sample>,
        level: u8,
        from: Option<u32>,
        lod_sphere: [f32; 4],
        self_error: f32,
    ) -> u32 {
        let Made { faces, bounds, masked } = made;
        self.nodes.push(Node {
            faces,
            bounds,
            level,
            masked,
            from,
            into: None,
            lod_sphere,
            self_error,
            parent_sphere: lod_sphere,
            parent_error: ROOT_ERROR,
            strikes: 0,
            samples,
        });
        self.nodes.len() as u32 - 1
    }

    /// One round. Returns the clusters of the next one.
    fn reduce(
        &mut self,
        input: &mut Input,
        edges: &mut Vec<Arc<Vec<u64>>>,
        pool: &[u32],
        round: u32,
        jobs: &dyn Jobs,
    ) -> Result<Vec<u32>, CookError> {
        let surface = input.surface.clone();
        let clusters: Vec<&[Face]> = pool.iter().map(|n| &self.nodes[*n as usize].faces[..]).collect();
        let groups = group::group(&surface, &clusters);
        let groups: Vec<Vec<u32>> =
            groups.into_iter().map(|g| g.into_iter().map(|c| pool[c as usize]).collect()).collect();
        // One cluster by itself would only become an emptier one. It waits for others to join.
        let middles = round < MIDDLES;
        let work: Vec<Option<(Vec<Face>, Vec<Sample>)>> =
            groups.iter().map(|g| (g.len() > 1).then(|| self.together(g, middles))).collect();
        let mut new: Vec<u64> =
            clusters.iter().flat_map(|c| c.iter()).flat_map(|f| edge_keys(surface.welded(f))).collect();
        new.sort_unstable();
        new.dedup();
        edges.push(Arc::new(new));
        let users = self.users(&surface, &groups);
        let locks = Locks::new(&surface, &users, edges.clone());
        let step = surface.step;
        let attributes = 1.0 / (1u32 << (round / HALVE_WEIGHTS).min(30)) as f32;
        let has_leaves = |faces: &[Face]| surface.leaves.is_some() && faces.iter().any(|f| surface.is_leaf(f));
        let leafy: Vec<bool> = work.iter().map(|w| w.as_ref().is_some_and(|(faces, _)| has_leaves(faces))).collect();
        drop(surface);
        let work = Arc::new(Round { work, locks, attributes });

        let halved = (0..groups.len()).map(|g| (g, Way::Half));
        let thinned = leafy.iter().enumerate().filter(|(_, leafy)| **leafy).map(|(g, _)| (g, Way::Thin));
        let ways: Vec<(usize, Way)> = halved.chain(thinned).collect();
        let mut measured: Vec<Option<Measured>> = groups.iter().map(|_| None).collect();
        for ((group, _), new) in ways.iter().zip(input.reduce(&work, &ways, jobs)?) {
            let best = &mut measured[*group];
            if new.as_ref().is_some_and(|new| best.as_ref().is_none_or(|old| new.is_better(old))) {
                *best = new;
            }
        }

        let moved = measured.iter().any(Option::is_some);
        let mut next = vec![];
        for (children, measured) in groups.into_iter().zip(measured) {
            let Some(Measured { parents, farthest, samples, .. }) = measured else {
                let alone = children.len() == 1;
                for child in children {
                    let node = &mut self.nodes[child as usize];
                    // If nothing moved, the next round would be the same again.
                    node.strikes = if moved { node.strikes + u8::from(!alone) } else { STRIKES };
                    if node.strikes < STRIKES { next.push(child) } else { self.roots.push(child) }
                }
                continue;
            };
            let nodes = || children.iter().map(|c| &self.nodes[*c as usize]);
            let below = nodes().map(|n| n.self_error).fold(0.0, f32::max);
            // What is coarser is never nearer, or a cut could pick both. The step makes up for rounding.
            let error = (below * 1.0001).max(above(farthest * SAFETY * f64::from(step)));
            let error = (error + step).next_up();
            let sphere = enclose(&nodes().map(|n| n.lod_sphere).collect::<Vec<_>>());
            let level = nodes().map(|n| n.level).max().unwrap_or(0).saturating_add(1);
            let id = self.groups.len() as u32;
            for child in &children {
                let node = &mut self.nodes[*child as usize];
                node.samples = vec![];
                (node.into, node.parent_sphere, node.parent_error) = (Some(id), sphere, error);
            }
            let parents: Vec<u32> = parents
                .into_iter()
                .zip(samples)
                .map(|(made, samples)| self.add(made, samples, level, Some(id), sphere, error))
                .collect();
            next.extend(&parents);
            self.groups.push(Group { children, parents, round });
        }
        Ok(next)
    }

    /// The faces and samples of some clusters.
    fn together(&self, clusters: &[u32], middles: bool) -> (Vec<Face>, Vec<Sample>) {
        let (mut faces, mut samples) = (vec![], vec![]);
        for node in clusters.iter().map(|n| &self.nodes[*n as usize]) {
            let first = faces.len() as u32;
            let own = node.samples.iter().filter(|s| middles || !s.middle);
            samples.extend(own.map(|s| Sample { face: first + s.face, ..*s }));
            faces.extend(&node.faces);
        }
        (faces, samples)
    }

    /// Every welded vertex with each group that uses it, in order. All roots count as one more group: they
    /// stay as they are, so whatever touches them has to.
    fn users(&self, surface: &Surface, groups: &[Vec<u32>]) -> Vec<(u32, u32)> {
        let nodes = (0u32..).zip(groups).flat_map(|(g, nodes)| nodes.iter().map(move |n| (g, *n)));
        // The last group plus one, so that zero is none.
        let mut last = vec![0; surface.vertices.len()];
        let mut users = vec![];
        for (group, node) in nodes.chain(self.roots.iter().map(|n| (NONE - 1, *n))) {
            for v in self.nodes[node as usize].faces.iter().flat_map(|f| surface.welded(f)) {
                if std::mem::replace(&mut last[v as usize], group + 1) != group + 1 {
                    users.push((v, group));
                }
            }
        }
        users.sort_unstable();
        users
    }
}

/// How the triangles of a group become fewer.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The simplifier takes half.
    Half,
    /// Whole leaves go, and nothing else.
    Thin,
}

/// What stays the same over one round. The work is by group, and `None` for one that waits.
struct Round {
    work: Vec<Option<(Vec<Face>, Vec<Sample>)>>,
    locks: Locks,
    attributes: f32,
}

/// What stays the same over all rounds, but for the vertices that are added to the surface.
struct Input {
    surface: Arc<Surface>,
    source: Arc<Source>,
    channels: Arc<Vec<f32>>,
}

impl Input {
    /// Reduces the groups in the given ways and measures what they became.
    fn reduce(
        &mut self,
        round: &Arc<Round>,
        ways: &[(usize, Way)],
        jobs: &dyn Jobs,
    ) -> Result<Vec<Option<Measured>>, CookError> {
        let (surface, channels) = (self.surface.clone(), self.channels.clone());
        let (own, work) = (round.clone(), ways.to_vec());
        // From here on the numbers are those of the lists that the jobs return.
        let known = surface.vertices.len() as u32;
        let mut fewer = collect(jobs, ways.len(), move |i| fewer(&surface, &channels, &own, work[i]))?;
        for (faces, moved) in fewer.iter_mut().flatten().filter(|(_, moved)| !moved.is_empty()) {
            let more = self.surface.vertices.len() as u32 - known;
            faces.as_flattened_mut().iter_mut().filter(|v| **v >= known).for_each(|v| *v += more);
            Arc::make_mut(&mut self.surface).append(moved);
            let channels = Arc::make_mut(&mut self.channels);
            for from in moved.iter().map(|m| m.from as usize * CHANNELS) {
                channels.extend_from_within(from..from + CHANNELS);
            }
            moved.clear();
        }
        let (surface, own, work) = (self.surface.clone(), round.clone(), ways.to_vec());
        let reduced = collect(jobs, ways.len(), move |i| {
            let ((left, _), (before, samples)) = (fewer[i].as_ref()?, own.work[work[i].0].as_ref()?);
            let clusters = cluster::split(&surface, left);
            let coarse = Coarse::new(&surface, before, samples, &clusters)?;
            Some(Reduced { parents: clusters.into_iter().map(|faces| make(&surface, faces)).collect(), coarse })
        })?;
        measure(&self.source, reduced, jobs)
    }
}

/// The faces that are left of a group, and the vertices they need that the surface doesn't have yet.
fn fewer(
    surface: &Surface,
    channels: &[f32],
    round: &Round,
    (group, way): (usize, Way),
) -> Option<(Vec<Face>, Vec<Moved>)> {
    let (faces, _) = round.work[group].as_ref()?;
    let target = faces.len() / 2;
    let left = match way {
        Way::Thin => faces.clone(),
        Way::Half => simplify(surface, channels, faces, &round.locks, target, round.attributes)?,
    };
    let (left, moved) = if surface.leaves.is_some() && faces.iter().any(|f| surface.is_leaf(f)) {
        leaves::thin(surface, faces, left, &round.locks, target)
    } else {
        (drop_shells(surface, left, &round.locks, target), vec![])
    };
    let stuck = left.is_empty() || left.len() as f64 > faces.len() as f64 * STUCK;
    (!stuck).then_some((left, moved))
}

/// What a group became.
struct Measured {
    parents: Vec<Made>,
    /// How far apart they and the source are, in grid steps and in both directions. For leaves it is the
    /// mean and for everything else the farthest place.
    farthest: f64,
    leaves: [Mean; 2],
    /// By parent.
    samples: Vec<Vec<Sample>>,
}

impl Measured {
    /// Fewer triangles can be worth a larger error.
    fn is_better(&self, other: &Self) -> bool {
        let cost = |m: &Self| {
            let triangles = m.parents.iter().map(|p| p.faces.len()).sum::<usize>() as f64;
            m.farthest.max(1.0) * triangles * triangles
        };
        cost(self) < cost(other)
    }
}

/// Measures what the groups became against the source.
fn measure(
    source: &Arc<Source>,
    reduced: Vec<Option<Reduced>>,
    jobs: &dyn Jobs,
) -> Result<Vec<Option<Measured>>, CookError> {
    let mut measured: Vec<Option<Measured>> = vec![];
    // The groups' new shapes with the numbers of their groups.
    let mut shapes: Vec<(usize, Coarse)> = vec![];
    // Parts of a shape's samples, and one part without any for the way back.
    let mut parts = vec![];
    for (group, reduced) in reduced.into_iter().enumerate() {
        measured.push(reduced.map(|Reduced { parents, coarse }| {
            let count = coarse.samples.len();
            let split = (0..count).step_by(SAMPLES_PER_JOB).map(|s| s..count.min(s + SAMPLES_PER_JOB));
            parts.extend(std::iter::once(0..0).chain(split).map(|part| (shapes.len(), part)));
            shapes.push((group, coarse));
            let samples = vec![vec![]; parents.len()];
            Measured { farthest: 0.0, leaves: [Mean::default(); 2], samples, parents }
        }));
    }
    let source = source.clone();
    let results = collect(jobs, parts.len(), move |i| {
        let (shape, part) = &parts[i];
        let (group, coarse) = &shapes[*shape];
        let mut leaves = [Mean::default(); 2];
        if part.is_empty() {
            leaves[0] = source.mean(&coarse.leaves);
            return (*group, source.farthest(&coarse.triangles), leaves, vec![]);
        }
        let (mut farthest, mut next, mut before) = (0.0f64, vec![], None);
        for sample in &coarse.samples[part.clone()] {
            let (away, onto) = coarse.follow(sample, &mut before);
            if coarse.is_leaf(sample) {
                leaves[1].add(away, 1.0)
            } else {
                farthest = farthest.max(away)
            }
            next.extend(onto);
        }
        (*group, farthest, leaves, next)
    })?;
    for (group, farthest, leaves, samples) in results {
        let Some(measured) = &mut measured[group] else {
            continue;
        };
        measured.farthest = measured.farthest.max(farthest);
        measured.leaves.iter_mut().zip(leaves).for_each(|(all, part)| all.join(part));
        samples.into_iter().for_each(|(parent, sample)| measured.samples[parent as usize].push(sample));
    }
    for measured in measured.iter_mut().flatten() {
        let leaves = measured.leaves.into_iter().map(Mean::get).fold(0.0, f64::max);
        measured.farthest = measured.farthest.max(leaves);
    }
    Ok(measured)
}

/// From metres back to grid steps, for ordering only.
pub(crate) fn grid_place(surface: &Surface, at: [f32; 3]) -> DVec3 {
    (Vec3::from(at).as_dvec3() - surface.origin.as_dvec3()) / f64::from(surface.step)
}

fn bounds(surface: &Surface, faces: &[Face]) -> Bounds {
    let round = meshopt::compute_cluster_bounds(faces.as_flattened(), &adapter(&surface.places));
    let at: Vec<DVec3> = faces.iter().flatten().map(|v| surface.decoded(*v).as_dvec3()).collect();
    let lo = at.iter().copied().fold(DVec3::MAX, DVec3::min);
    let hi = at.iter().copied().fold(DVec3::MIN, DVec3::max);
    let center = ((lo + hi) * 0.5).as_vec3();
    let far =
        |from: Vec3, size: fn(DVec3) -> f64| at.iter().map(|p| size((*p - from.as_dvec3()).abs())).fold(0.0, f64::max);
    // Half a step more, so the rounding of a shader can't leave a vertex outside.
    let pad = f64::from(surface.step) * 0.5;
    let middle = surface.origin + Vec3::from(round.center) * surface.step;
    let [x, y, z] = round.cone_axis_s8;
    Bounds {
        center: center.into(),
        half_extent: [far(center, |d| d.x), far(center, |d| d.y), far(center, |d| d.z)].map(|v| above(v + pad)),
        radius: above(far(center, DVec3::length) * GROW),
        sphere: middle.extend(above(far(middle, DVec3::length) * GROW)).into(),
        // What is seen from both sides is never hidden by where it faces.
        cone: if surface.is_masked(&faces[0]) { [0, 0, 127, 127] } else { [x, y, z, round.cone_cutoff_s8] },
    }
}

/// How much larger than measured a sphere is made, for the rounding of whoever uses it.
const GROW: f64 = 1.00001;

/// The next `f32` that is not less.
pub(crate) fn above(value: f64) -> f32 {
    let near = value as f32;
    if f64::from(near) < value { near.next_up() } else { near }
}

/// A sphere around spheres. The centre is meshoptimizer's. The radius is measured again from the centre
/// as it is stored, because the cut relies on the sphere holding the others completely.
pub(crate) fn enclose(spheres: &[[f32; 4]]) -> [f32; 4] {
    let (data, stride) = (bytemuck::cast_slice(spheres), size_of::<[f32; 4]>());
    let count = spheres.len();
    let positions = PositionDataAdapter { data, position_count: count, position_stride: stride, position_offset: 0 };
    let radii = RadiusDataAdapter { data, radius_count: count, radius_stride: stride, radius_offset: 12 };
    let center = Vec3::from(meshopt::compute_sphere_bounds(positions, Some(radii)).center);
    let reach = |s: &[f32; 4]| Vec3::new(s[0], s[1], s[2]).as_dvec3().distance(center.as_dvec3()) + f64::from(s[3]);
    center.extend(above(spheres.iter().map(reach).fold(0.0, f64::max) * GROW)).into()
}
