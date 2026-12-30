//! Levels, errors and spheres (plan section 4.2).
//!
//! Each round joins the clusters nothing has replaced yet into groups, halves the triangles of every
//! group and splits the result into the clusters of the next round. All children of a group get the
//! group's sphere and error as their `parent_*`, and all its parents get the same bits as their own.
//! That is what makes a cut change over from the one to the other in all of them at once.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use glam::{DVec3, Vec3};
use meshopt::{PositionDataAdapter, RadiusDataAdapter};

use crate::cluster::{self, Face, Surface, adapter, edge_keys};
use crate::gpu::NONE;
use crate::jobs::Kept;
use crate::leaves::{self, Mean, Moved};
use crate::near::{Pieces, Share, middle};
use crate::simplify::{
    Banned, CHANNELS, Coarse, EdgeLists, Edges, Locks, Rules, Sample, Scratch, Source, channels, drop_shells, simplify,
};
use crate::stack::{lend, ready};
use crate::{CookError, CookOptions, Jobs, ROOT_ERROR, group};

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
/// A larger mesh is cut into pieces of so many triangles, and each is split into clusters by itself.
const PIECE: usize = 1 << 16;
/// So many pieces are split into clusters together. The border between them costs triangles.
const PIECES_TOGETHER: usize = 4;
/// The last groups have a whole mesh of samples each, so those are measured in parts.
const SAMPLES_PER_JOB: usize = 4096;
/// A group with no more parts than this is measured by the job that reduced it.
const PARTS_TOGETHER: usize = 4;
/// How often groups that made the same edge try again without it before they may make none that another could make.
const RETRIES: usize = 4;
/// The rounds in which the middles of edges are measured as well as the vertices. Later the new faces
/// are so much larger than those of the source that the vertices are close enough together.
const MIDDLES: u32 = 3;
/// With `CookOptions::last_triangles`, the last cluster of a mesh is halved for as long as it has more triangles than this.
/// Eight to sixteen are left, about as many as a box has.
const LAST: usize = 16;
/// With [`CookOptions::whole_shells`] no shell has fewer triangles than this, unless it came with fewer.
const LEAST: usize = 8;
/// The part of a shell that has to be left from one level to the next, and of the shell as it came.
const BULK: [f64; 2] = [0.7, 0.5];
/// A shell is tiny if it is this small beside the largest one.
const TINY: f64 = 0.02;
/// The farthest place can lie between those that were measured. With 40,000 random places on each of the
/// test meshes the distance was at most 1.09 times the measured one.
const SAFETY: f64 = 1.1;

pub(crate) struct Node {
    pub faces: Arc<Vec<Face>>,
    /// How many vertices the faces have.
    pub vertices: usize,
    /// The welded ones of them, until something replaces the cluster.
    welded: Arc<Vec<u32>>,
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
    samples: Arc<Vec<Sample>>,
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
    vertices: usize,
    welded: Vec<u32>,
    faces: Vec<Face>,
}

fn make(surface: &Surface, faces: Vec<Face>) -> Made {
    let vertices = in_order(faces.as_flattened().to_vec()).len();
    let mut welded = Vec::with_capacity(vertices);
    for corner in faces.iter().flat_map(|f| surface.welded(f)) {
        // There are 64 at most.
        if !welded.contains(&corner) {
            welded.push(corner);
        }
    }
    Made { bounds: bounds(surface, &faces), masked: surface.is_masked(&faces[0]), vertices, welded, faces }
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

/// A group after its reduction.
enum Reduced {
    /// Most are measured by the job that made them, so that their shapes don't all have to be kept until then.
    Done(Measured),
    /// This one has more samples than one job should measure.
    Open(Vec<Made>, Coarse),
}

/// The surface comes back with the vertices that coarser levels needed besides those of the source.
pub(crate) fn build(
    surface: Surface,
    faces: Vec<Face>,
    options: &CookOptions,
    jobs: &dyn Jobs,
) -> Result<(Arc<Surface>, Dag), CookError> {
    let surface = Arc::new(surface);
    let triangles = faces.len();
    let corners = |surface: &Surface, face: &Face| face.map(|v| Vec3::from(surface.places[v as usize]));
    let shells = options.whole_shells.then(|| Arc::new(Shells::new(&surface, &faces)));
    let order = faces.iter().map(|f| middle(corners(&surface, f))).zip(0..).collect();
    let pieces = Arc::new(Pieces::new(order, PIECE, jobs)?);
    enum Start {
        Source(Share),
        Clusters(Vec<Vec<Face>>),
    }
    let kept = Arc::<Kept<Scratch>>::default();
    let (shared, own, all, scratch) = (surface.clone(), pieces.clone(), Arc::new(faces), kept.clone());
    let count = pieces.lists.len();
    jobs.reaches(0.1);
    let start = collect(jobs, count + count.div_ceil(PIECES_TOGETHER), move |job| {
        let face = |face: u32| all[face as usize];
        if job < count {
            return Start::Source(own.share(job, |f| corners(&shared, &face(f))));
        }
        // In the order of the file, which the splitting follows where it has a choice.
        let some = own.lists.iter().skip((job - count) * PIECES_TOGETHER).take(PIECES_TOGETHER);
        let numbers = in_order(some.flatten().map(|(_, face)| *face).collect());
        let some: Vec<Face> = numbers.into_iter().map(face).collect();
        Start::Clusters(scratch.with(|scratch| lend(&mut scratch.block, || cluster::split(&shared, &some))))
    })?;
    let (mut shares, mut clusters) = (vec![], vec![]);
    for start in start {
        match start {
            Start::Source(share) => shares.push(share),
            Start::Clusters(some) => clusters.extend(some),
        }
    }
    jobs.reached(0.1);
    let source = Source::new(pieces.join(shares).ok_or(CookError::Empty)?);
    drop(pieces);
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
    let mut left = clusters.into_iter();
    let shares: Vec<_> = std::iter::from_fn(|| {
        let share: Vec<Vec<Face>> = left.by_ref().take(CLUSTERS_PER_JOB).collect();
        (!share.is_empty()).then(|| Mutex::new(share))
    })
    .collect();
    // Where the first round begins.
    jobs.reaches(0.2);
    let leaves = collect(jobs, shares.len(), move |job| {
        let own = std::mem::take(&mut *shares[job].lock().unwrap_or_else(PoisonError::into_inner));
        let leaf = |faces: Vec<Face>| {
            let middles = middles(&shared, &faces);
            (make(&shared, faces), middles)
        };
        own.into_iter().map(leaf).collect::<Vec<_>>()
    })?;
    let channels = Arc::new(channels(&surface));
    let mut input = Input { shells, surface, source: Arc::new(source), channels, kept };
    let mut dag = Dag { nodes: vec![], groups: vec![], roots: vec![] };
    for ((made, middles), samples) in leaves.into_iter().flatten().zip(&mut samples) {
        samples.reserve_exact(middles.len());
        samples.extend(middles);
        let samples = std::mem::take(samples);
        let sphere = made.bounds.sphere;
        dag.add(made, samples, 0, None, sphere, 0.0);
    }
    let mut pool: Vec<u32> = (0..dag.nodes.len() as u32).collect();
    if !input.surface.morphs.is_empty() {
        // Keep the original triangles where shape keys move vertices. Reduction locks neighbouring
        // edges against existing roots, so the untouched surface can still change level without a gap.
        pool.retain(|node| {
            let changes = dag.nodes[*node as usize].faces.iter().flatten()
                .any(|vertex| !input.surface.shapes_at(*vertex).is_empty());
            if changes {
                dag.roots.push(*node);
            }
            !changes
        });
    }
    let mut edges = vec![];
    let mut round = 0;
    // A picture of a leaf doesn't get simpler, only fewer of them do, and one alone would vanish.
    let last = options.last_triangles && input.surface.leaves.is_none();
    loop {
        let more = match pool[..] {
            _ if options.finest_only => false,
            [] => false,
            // No other cluster is left that it could come apart from.
            [one] => last && dag.roots.is_empty() && dag.nodes[one as usize].faces.len() > LAST,
            _ => true,
        };
        if !more {
            break;
        }
        // What a round takes goes by its triangles, and all rounds together have about twice those of the source.
        let left: usize = pool.iter().map(|n| dag.nodes[*n as usize].faces.len()).sum();
        let share = 0.7 * left as f32 / triangles as f32;
        jobs.reached(0.9 - share);
        // The next one has half as many.
        pool = dag.reduce(&mut input, &mut edges, &pool, round, [0.9 - share, 0.9 - 0.5 * share], jobs)?;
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
        let Made { faces, vertices, welded, bounds, masked } = made;
        self.nodes.push(Node {
            faces: Arc::new(faces),
            vertices,
            welded: Arc::new(welded),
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
            samples: Arc::new(samples),
        });
        self.nodes.len() as u32 - 1
    }

    /// One round. Returns the clusters of the next one. `shares` are how much of the cook is done before and after it.
    #[allow(clippy::too_many_arguments)]
    fn reduce(
        &mut self,
        input: &mut Input,
        edges: &mut Vec<Arc<Edges>>,
        pool: &[u32],
        round: u32,
        shares: [f32; 2],
        jobs: &dyn Jobs,
    ) -> Result<Vec<u32>, CookError> {
        let surface = input.surface.clone();
        let clusters: Vec<&[u32]> = pool.iter().map(|n| &self.nodes[*n as usize].welded[..]).collect();
        let groups = group::group(&surface, &clusters);
        let groups: Vec<Vec<u32>> =
            groups.into_iter().map(|g| g.into_iter().map(|c| pool[c as usize]).collect()).collect();
        let parts = |g: &Vec<u32>| g.iter().map(|n| &self.nodes[*n as usize]).map(Part::of).collect::<Vec<_>>();
        let parts: Vec<Vec<Part>> = groups.iter().map(parts).collect();
        let (shared, last) = (surface.clone(), pool.len() == 1);
        let work = Arc::new(collect(jobs, groups.len(), move |g| Work::new(&shared, &parts[g], round < MIDDLES, last))?);
        let shared = work.clone();
        // So many first vertices that no thread waits long for the last one.
        let size = (surface.vertices.len() / 64).max(1 << 14);
        let count = surface.vertices.len().div_ceil(size);
        let part = move |number| Edges::part(number, size, shared.iter().map(|w| &w.edges[..]));
        edges.push(Arc::new(Edges { size, parts: collect(jobs, count, part)? }));
        let roots = self.roots.iter().flat_map(|n| self.nodes[*n as usize].faces.iter());
        let roots = in_order(roots.flat_map(|f| surface.welded(f)).collect());
        // All roots count as one more group: they stay as they are, so whatever touches them has to.
        let users = (0..).zip(work.iter().map(|w| &w.vertices[..])).chain([(NONE, &roots[..])]);
        let locks = Locks::new(surface.vertices.len(), users, edges.clone());
        let step = surface.step;
        let attributes = 1.0 / (1u32 << (round / HALVE_WEIGHTS).min(30)) as f32;
        let leafy: Vec<bool> = work.iter().map(|w| w.leafy && w.whole.is_some()).collect();
        drop(surface);
        let work = Arc::new(Round { work, locks, attributes, last: pool.len() == 1, shells: input.shells.clone() });

        let halved = (0..groups.len()).map(|g| (g, Way::Half));
        let thinned = leafy.iter().enumerate().filter(|(_, leafy)| **leafy).map(|(g, _)| (g, Way::Thin));
        let ways: Vec<(usize, Way)> = halved.chain(thinned).collect();
        let mut measured: Vec<Option<Measured>> = groups.iter().map(|_| None).collect();
        for ((group, _), new) in ways.iter().zip(input.reduce(&work, &ways, shares, jobs)?) {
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
                (node.samples, node.welded) = Default::default();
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
}

/// What a job needs of a cluster.
struct Part {
    faces: Arc<Vec<Face>>,
    samples: Arc<Vec<Sample>>,
    welded: Arc<Vec<u32>>,
}

impl Part {
    fn of(node: &Node) -> Self {
        Self { faces: node.faces.clone(), samples: node.samples.clone(), welded: node.welded.clone() }
    }
}

/// A group before it becomes coarser.
struct Work {
    /// The faces of its clusters. `None` for one cluster by itself, which would only become an emptier one. It waits
    /// for others to join, unless it is the last one of all.
    whole: Option<Vec<Face>>,
    /// By cluster: its samples, and its first face in `whole`.
    samples: Vec<(u32, Arc<Vec<Sample>>)>,
    /// The middles of edges are measured as well.
    middles: bool,
    leafy: bool,
    /// The welded vertices and the edges, in order and each once.
    vertices: Vec<u32>,
    edges: Vec<u64>,
}

impl Work {
    fn new(surface: &Surface, parts: &[Part], middles: bool, last: bool) -> Self {
        let faces = || parts.iter().flat_map(|p| p.faces.iter());
        let firsts = parts.iter().scan(0, |next, part| {
            let first = *next;
            *next += part.faces.len() as u32;
            Some(first)
        });
        Self {
            whole: (parts.len() > 1 || last).then(|| parts.iter().flat_map(|p| p.faces.iter().copied()).collect()),
            samples: firsts.zip(parts).map(|(first, part)| (first, part.samples.clone())).collect(),
            middles,
            leafy: surface.leaves.is_some() && faces().any(|f| surface.is_leaf(f)),
            vertices: in_order(parts.iter().flat_map(|p| p.welded.iter().copied()).collect()),
            edges: in_order(faces().flat_map(|f| edge_keys(surface.welded(f))).collect()),
        }
    }

    /// The samples of all clusters, with the faces of the group. They are most of what a large mesh needs, so only the
    /// jobs at work have them twice. `all` is a list from before, for its memory.
    fn samples(&self, mut all: Vec<Sample>) -> Vec<Sample> {
        all.clear();
        all.reserve(self.samples.iter().map(|(_, samples)| samples.len()).sum());
        for (first, samples) in &self.samples {
            let own = samples.iter().filter(|s| self.middles || !s.middle);
            all.extend(own.map(|s| Sample { face: first + s.face, ..*s }));
        }
        all
    }
}

fn in_order<T: Ord>(mut list: Vec<T>) -> Vec<T> {
    list.sort_unstable();
    list.dedup();
    list
}

/// How the triangles of a group become fewer.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The simplifier takes half.
    Half,
    /// Whole leaves go, and nothing else.
    Thin,
}

/// What stays the same over one round.
struct Round {
    /// By group.
    work: Arc<Vec<Work>>,
    locks: Locks,
    attributes: f32,
    /// There is only one cluster left.
    last: bool,
    /// Only with [`CookOptions::whole_shells`].
    shells: Option<Arc<Shells>>,
}

/// The share of a round until its groups have fewer triangles. Measuring what became of them takes the rest.
const SIMPLIFIED: f32 = 0.4;

/// What stays the same over all rounds, but for the vertices that are added to the surface.
struct Input {
    /// See [`Round::shells`].
    shells: Option<Arc<Shells>>,
    surface: Arc<Surface>,
    source: Arc<Source>,
    channels: Arc<Vec<f32>>,
    kept: Arc<Kept<Scratch>>,
}

impl Input {
    /// Reduces the groups in the given ways and measures what they became.
    fn reduce(
        &mut self,
        round: &Arc<Round>,
        ways: &[(usize, Way)],
        [from, to]: [f32; 2],
        jobs: &dyn Jobs,
    ) -> Result<Vec<Option<Measured>>, CookError> {
        let (surface, channels) = (self.surface.clone(), self.channels.clone());
        // From here on the numbers are those of the lists that the jobs return.
        let known = surface.vertices.len() as u32;
        let mut fewer: Vec<Option<Fewer>> = ways.iter().map(|_| None).collect();
        let mut banned: Vec<Banned> = ways.iter().map(|_| Banned::These(vec![])).collect();
        // Groups don't wait for each other, so two of them can make the same edge on their border. Then all but the
        // first try again without it. That happens rarely, and forbidding all such edges costs many more tries.
        let mut open: Vec<usize> = (0..ways.len()).collect();
        for again in 0.. {
            let work: Vec<_> = open.iter().map(|i| (ways[*i], banned[*i].clone())).collect();
            let (surface, channels, own, kept) = (surface.clone(), channels.clone(), round.clone(), self.kept.clone());
            if again == 0 {
                jobs.reaches(from + (to - from) * SIMPLIFIED);
            }
            let made = collect(jobs, open.len(), move |i| {
                let (way, banned) = &work[i];
                kept.with(|Scratch { block, edges, .. }| {
                    lend(block, || self::fewer(&surface, &channels, &own, *way, banned, edges))
                })
            })?;
            open.iter().zip(made).for_each(|(i, made)| fewer[*i] = made);
            open = repeated(ways, &fewer, &mut banned, again >= RETRIES);
            if open.is_empty() {
                break;
            }
        }
        drop(surface);
        drop(channels);
        for Fewer { faces, moved, .. } in fewer.iter_mut().flatten().filter(|fewer| !fewer.moved.is_empty()) {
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
        let (source, kept) = (self.source.clone(), self.kept.clone());
        let reduce = move |i: usize, scratch: &mut Scratch| {
            let work = &own.work[work[i].0];
            let (Fewer { faces: left, .. }, before) = (fewer[i].as_ref()?, work.whole.as_ref()?);
            let clusters = lend(&mut scratch.block, || cluster::split(&surface, left));
            let samples = work.samples(std::mem::take(&mut scratch.samples));
            let coarse = Coarse::new(&surface, before, samples, &clusters)?;
            let parents = clusters.into_iter().map(|faces| make(&surface, faces)).collect();
            let parts = parts(&coarse);
            if parts.len() > PARTS_TOGETHER + 1 {
                return Some(Reduced::Open(parents, coarse));
            }
            let mut measured = Measured::new(parents);
            parts.into_iter().for_each(|part| measured.join(measure_part(&source, &coarse, part, scratch)));
            scratch.samples = coarse.samples;
            Some(Reduced::Done(measured))
        };
        jobs.reached(from + (to - from) * SIMPLIFIED);
        jobs.reaches(to);
        let reduced = collect(jobs, ways.len(), move |i| kept.with(|scratch| reduce(i, scratch)))?;
        measure(&self.source, reduced, &self.kept, jobs)
    }
}

/// What is left of a group.
struct Fewer {
    faces: Vec<Face>,
    /// The vertices that the surface doesn't have yet.
    moved: Vec<Moved>,
    /// The new edges on its border.
    edges: Vec<u64>,
}

/// Bans the edges that two groups made for all but the first of them, and says which have to try again.
fn repeated(ways: &[(usize, Way)], fewer: &[Option<Fewer>], banned: &mut [Banned], last: bool) -> Vec<usize> {
    let edges = |i: usize| fewer[i].iter().flat_map(|fewer| &fewer.edges);
    let mut all: Vec<(u64, usize, usize)> =
        ways.iter().enumerate().flat_map(|(i, (group, _))| edges(i).map(move |edge| (*edge, *group, i))).collect();
    all.sort_unstable();
    let mut again = vec![];
    for same in all.chunk_by(|a, b| a.0 == b.0) {
        for (edge, _, i) in same.iter().filter(|(_, group, _)| *group != same[0].1) {
            match &mut banned[*i] {
                Banned::These(edges) => edges.push(*edge),
                Banned::Shared => {}
            }
            again.push(*i);
        }
    }
    let again = in_order(again);
    for i in &again {
        match &mut banned[*i] {
            Banned::These(edges) if !last => edges.sort_unstable(),
            banned => *banned = Banned::Shared,
        }
    }
    again
}

/// Leaves out part of a group's faces.
fn fewer(
    surface: &Surface,
    channels: &[f32],
    round: &Round,
    (group, way): (usize, Way),
    banned: &Banned,
    lists: &mut EdgeLists,
) -> Option<Fewer> {
    let faces = round.work[group].whole.as_ref()?;
    let target = faces.len() / 2;
    let leafy = surface.leaves.is_some() && faces.iter().any(|f| surface.is_leaf(f));
    let most = (faces.len() as f64 * STUCK) as usize;
    if let Some(shells) = round.shells.as_ref().filter(|_| !leafy) {
        let (left, edges) = fewer_in_each(surface, channels, round, shells, faces, banned, lists);
        return (left.len() <= most).then_some(Fewer { faces: left, moved: vec![], edges });
    }
    let (left, edges) = match way {
        Way::Thin => (faces.clone(), vec![]),
        Way::Half => {
            // How many leaves stay is only known in the end.
            let most = if leafy { usize::MAX } else { most };
            let rules = Rules { locks: &round.locks, banned, target, most, attributes: round.attributes };
            simplify(surface, channels, faces, rules, lists)?
        }
    };
    let (left, moved) = if leafy {
        leaves::thin(surface, faces, left, &round.locks, target)
    } else {
        (drop_shells(surface, left, &round.locks, target), vec![])
    };
    // With so few triangles a small part of another material may go as a whole, and the thing would change its color.
    let slots = |faces: &[Face]| in_order(faces.iter().map(|face| surface.slot(face)).collect());
    if round.last && slots(&left) != slots(faces) {
        return None;
    }
    (!left.is_empty() && left.len() <= most).then_some(Fewer { faces: left, moved, edges })
}

/// Halves every shell of a group by itself, and leaves one as it is if there would be too little of it. Only tiny ones may go.
fn fewer_in_each(
    surface: &Surface,
    channels: &[f32],
    round: &Round,
    whole: &Shells,
    faces: &[Face],
    banned: &Banned,
    lists: &mut EdgeLists,
) -> (Vec<Face>, Vec<u64>) {
    let mut shells: BTreeMap<u32, Vec<Face>> = BTreeMap::new();
    for face in faces {
        let shell = surface.shell(face);
        let is_tiny = surface.shell_sizes[shell as usize] < whole.largest * TINY;
        shells.entry(if is_tiny { NONE } else { shell }).or_default().push(*face);
    }
    let (mut left, mut edges) = (vec![], vec![]);
    for (shell, faces) in shells {
        let target = (faces.len() / 2).max(LEAST);
        let rules = Rules { locks: &round.locks, banned, target, most: usize::MAX, attributes: round.attributes };
        let less = (faces.len() > LEAST).then(|| simplify(surface, channels, &faces, rules, lists)).flatten();
        let Some((mut less, new)) = less else {
            left.extend(faces);
            continue;
        };
        if shell == NONE {
            less = drop_shells(surface, less, &round.locks, target);
        } else {
            let [before, after] = [&faces, &less].map(|faces| {
                let mut bulk = Bulk::default();
                faces.iter().for_each(|face| bulk.add(surface, face));
                bulk
            });
            // What has a part in another group isn't closed here, so that says nothing about all of it.
            let is_enough = match before.is_closed() {
                true => after.volume >= (before.volume * BULK[0]).max(whole.volumes[shell as usize] * BULK[1]),
                false => after.area >= before.area * BULK[0],
            };
            if !is_enough {
                left.extend(faces);
                continue;
            }
        }
        left.extend(less);
        edges.extend(new);
    }
    (left, edges)
}

/// All shells as they came.
struct Shells {
    /// By shell, as in [`Bulk`]. 0 for an open one.
    volumes: Vec<f64>,
    /// The diagonal of the largest one, in grid steps.
    largest: f64,
}

impl Shells {
    fn new(surface: &Surface, faces: &[Face]) -> Self {
        let mut own = vec![Bulk::default(); surface.shells.len()];
        let mut largest: f64 = 0.0;
        for face in faces {
            let shell = surface.shell(face) as usize;
            own[shell].add(surface, face);
            largest = largest.max(surface.shell_sizes[shell]);
        }
        Self { volumes: own.iter().map(|bulk| if bulk.is_closed() { bulk.volume } else { 0.0 }).collect(), largest }
    }
}

/// How much there is of a shell, in grid steps and twice or six times too much.
#[derive(Clone, Copy, Default)]
struct Bulk {
    start: Option<DVec3>,
    area: f64,
    sum: DVec3,
    volume: f64,
}

impl Bulk {
    fn add(&mut self, surface: &Surface, face: &Face) {
        let start = *self.start.get_or_insert_with(|| surface.at(face[0]));
        let [a, b, c] = face.map(|v| surface.at(v) - start);
        let normal = (b - a).cross(c - a);
        self.area += normal.length();
        self.sum += normal;
        self.volume += a.dot(normal);
    }

    /// The directions of a closed one cancel each other out. One that is inside out doesn't count.
    fn is_closed(&self) -> bool {
        self.volume > 0.0 && self.sum.length() < self.area * 1.0e-6
    }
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

/// What one part of a group's samples says.
struct Measure {
    farthest: f64,
    leaves: [Mean; 2],
    /// By parent.
    samples: Vec<Vec<Sample>>,
}

/// Parts of a shape's samples, and before them one without any for the way back.
fn parts(coarse: &Coarse) -> Vec<Range<usize>> {
    let count = coarse.samples.len();
    let split = (0..count).step_by(SAMPLES_PER_JOB).map(|s| s..count.min(s + SAMPLES_PER_JOB));
    std::iter::once(0..0).chain(split).collect()
}

fn measure_part(source: &Source, coarse: &Coarse, part: Range<usize>, scratch: &mut Scratch) -> Measure {
    let mut leaves = [Mean::default(); 2];
    if part.is_empty() {
        leaves[0] = source.mean(&coarse.leaves);
        return Measure { farthest: source.farthest(&coarse.triangles, scratch), leaves, samples: vec![] };
    }
    let (mut farthest, mut before) = (0.0f64, None);
    let (all, mut counts) = (&mut scratch.onto, vec![0; coarse.clusters]);
    all.clear();
    for sample in &coarse.samples[part] {
        let (away, onto) = coarse.follow(sample, &mut before);
        if coarse.is_leaf(sample) {
            leaves[1].add(away, 1.0)
        } else {
            farthest = farthest.max(away)
        }
        if let Some((cluster, sample)) = onto {
            counts[cluster as usize] += 1;
            all.push((cluster, sample));
        }
    }
    // They stay until the next round, and most of the cooker's memory is samples.
    let mut samples: Vec<Vec<Sample>> = counts.into_iter().map(Vec::with_capacity).collect();
    all.iter().for_each(|(cluster, sample)| samples[*cluster as usize].push(*sample));
    Measure { farthest, leaves, samples }
}

impl Measured {
    fn new(parents: Vec<Made>) -> Self {
        Self { farthest: 0.0, leaves: [Mean::default(); 2], samples: vec![vec![]; parents.len()], parents }
    }

    fn join(&mut self, part: Measure) {
        self.farthest = self.farthest.max(part.farthest);
        self.leaves.iter_mut().zip(part.leaves).for_each(|(all, part)| all.join(part));
        for (all, part) in self.samples.iter_mut().zip(part.samples) {
            // Mostly there is one part.
            if all.is_empty() { *all = part } else { all.extend(part) }
        }
    }

    /// Fewer triangles can be worth a larger error.
    fn is_better(&self, other: &Self) -> bool {
        let cost = |m: &Self| {
            let triangles = m.parents.iter().map(|p| p.faces.len()).sum::<usize>() as f64;
            m.farthest.max(1.0) * triangles * triangles
        };
        cost(self) < cost(other)
    }
}

/// Measures against the source what is still open of the groups.
fn measure(
    source: &Arc<Source>,
    reduced: Vec<Option<Reduced>>,
    kept: &Arc<Kept<Scratch>>,
    jobs: &dyn Jobs,
) -> Result<Vec<Option<Measured>>, CookError> {
    let mut measured: Vec<Option<Measured>> = vec![];
    // The open groups' new shapes with the numbers of their groups.
    let mut shapes: Vec<(usize, Coarse)> = vec![];
    let mut open = vec![];
    for (group, reduced) in reduced.into_iter().enumerate() {
        measured.push(reduced.map(|reduced| match reduced {
            Reduced::Done(measured) => measured,
            Reduced::Open(parents, coarse) => {
                open.extend(parts(&coarse).into_iter().map(|part| (shapes.len(), part)));
                shapes.push((group, coarse));
                Measured::new(parents)
            }
        }));
    }
    let (source, kept) = (source.clone(), kept.clone());
    let results = collect(jobs, open.len(), move |i| {
        let (shape, part) = &open[i];
        let (group, coarse) = &shapes[*shape];
        (*group, kept.with(|scratch| measure_part(&source, coarse, part.clone(), scratch)))
    })?;
    for (group, part) in results {
        if let Some(measured) = &mut measured[group] {
            measured.join(part);
        }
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
    ready();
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
    ready();
    let center = Vec3::from(meshopt::compute_sphere_bounds(positions, Some(radii)).center);
    let reach = |s: &[f32; 4]| Vec3::new(s[0], s[1], s[2]).as_dvec3().distance(center.as_dvec3()) + f64::from(s[3]);
    center.extend(above(spheres.iter().map(reach).fold(0.0, f64::max) * GROW)).into()
}
