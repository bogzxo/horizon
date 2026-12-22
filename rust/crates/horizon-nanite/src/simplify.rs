//! Halving the triangles of a group with its border locked (plan section 4.1), by meshoptimizer.
//!
//! meshoptimizer keeps locked vertices where they are, but it doesn't promise to keep the surface a
//! surface: a collapse can lay two edges onto each other. Inside a group that would do no harm. Between
//! two border vertices it can, because the next group may have the same edge. So every result is
//! checked, and made again with more vertices locked where it was torn.
#![cfg(not(target_arch = "wasm32"))]

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use glam::{Vec2, Vec3};
use meshopt::{SimplifyOptions, SimplifyVertex, simplify_with_attributes_and_locks};

use crate::cluster::{Face, Surface, Vertex, adapter, edge_keys};
use crate::leaves::{Mean, probes};
use crate::near::{Found, Near};

/// Weights against a position error of the group's size.
const NORMAL_WEIGHT: f32 = 0.5;
const UV_WEIGHT: f32 = 1.0;
const COLOR_WEIGHT: f32 = 0.5;
/// How many places are looked at for each triangle, on average.
const EFFORT: usize = 4;
/// How often a torn result is tried again.
const ATTEMPTS: usize = 16;

/// Normal, UV and colour.
pub(crate) const CHANNELS: usize = 8;

/// The attributes of all vertices as the simplifier takes them.
pub(crate) fn channels(surface: &Surface) -> Vec<f32> {
    let of = |v: &Vertex| {
        let (n, uv) = (v.normal(), v.uv());
        let [r, g, b, _] = v.color.map(|c| f32::from(c) / 255.0);
        [n.x, n.y, n.z, uv.x, uv.y, r, g, b]
    };
    surface.vertices.iter().flat_map(of).collect()
}

/// What a group has to leave alone, for the whole surface.
pub(crate) struct Locks {
    /// The seams of [`Surface::seams`] together with the borders of the groups.
    flags: [Vec<SimplifyVertex>; 2],
    /// By welded vertex: where its groups start in `groups`. One entry more than there are vertices.
    first: Vec<u32>,
    groups: Vec<u32>,
    /// By round: all edges there were, by [`edge_key`](crate::cluster::edge_key), sorted.
    edges: Vec<Arc<Vec<u64>>>,
}

impl Locks {
    /// `users` has every welded vertex with each group that uses it, in order and without repeats.
    pub fn new(surface: &Surface, users: &[(u32, u32)], edges: Vec<Arc<Vec<u64>>>) -> Self {
        let mut first = vec![0; surface.vertices.len() + 1];
        users.iter().for_each(|(v, _)| first[*v as usize + 1] += 1);
        let mut sum = 0;
        first.iter_mut().for_each(|n| {
            sum += *n;
            *n = sum;
        });
        let lock = |flags: &Vec<SimplifyVertex>| {
            let mut flags = flags.clone();
            for (flag, welded) in flags.iter_mut().zip(&surface.welded) {
                if first[*welded as usize + 1] - first[*welded as usize] > 1 {
                    *flag |= SimplifyVertex::Lock;
                }
            }
            flags
        };
        let flags = surface.seams.each_ref().map(lock);
        Self { flags, first, groups: users.iter().map(|(_, group)| *group).collect(), edges }
    }
    pub fn holds(&self, welded: u32) -> bool {
        self.flags[0][welded as usize].contains(SimplifyVertex::Lock)
    }
    fn groups(&self, welded: u32) -> &[u32] {
        &self.groups[self.first[welded as usize] as usize..self.first[welded as usize + 1] as usize]
    }
    /// A new edge between two locked vertices could be there twice in a cut: once in this group, and once
    /// in another that has both vertices, or in a finer or coarser level of the surface next to it.
    fn could_repeat(&self, edge: u64, [a, b]: [u32; 2]) -> bool {
        self.groups(a).iter().filter(|g| self.groups(b).contains(g)).count() > 1
            || self.edges.iter().any(|round| round.binary_search(&edge).is_ok())
    }
}

/// Collapses edges until `target` faces are left or nothing more can go. `attributes` scales the weights
/// of normals, UVs and colours. `None` if no result was found that keeps the surface whole.
pub(crate) fn simplify(
    surface: &Surface,
    channels: &[f32],
    faces: &[Face],
    locks: &Locks,
    target: usize,
    attributes: f32,
) -> Option<Vec<Face>> {
    let mut extra: Vec<u32> = vec![];
    let mut more: Vec<u32> = vec![];
    let mut near = None;
    for attempt in 0..ATTEMPTS {
        let mut best = collapse(surface, channels, faces, &locks.flags[0], &extra, target, attributes);
        if best.len() > target {
            // The seams of the UVs are in the way.
            let freer = collapse(surface, channels, faces, &locks.flags[1], &extra, target, attributes);
            if freer.len() < best.len() {
                best = freer;
            }
        }
        let torn = torn(surface, faces, &best, locks);
        if torn.is_empty() {
            return Some(best);
        }
        let near = near.get_or_insert_with(|| neighbours(surface, faces));
        for [a, b] in torn {
            let around = |v: u32| near.range((v, 0)..=(v, u32::MAX)).map(|(_, n)| *n);
            // A vertex next to both ends moved onto one of them, and took its edge to the other along.
            let between = || around(a).filter(|v| near.contains(&(b, *v)));
            let free = |v: &u32| !locks.holds(*v) && extra.binary_search(v).is_err();
            if attempt < ATTEMPTS / 2 && between().any(|v| free(&v)) {
                between().filter(free).for_each(|v| more.push(v));
            } else {
                more.extend(around(a).chain(around(b)).chain([a, b]));
            }
        }
        extra.append(&mut more);
        extra.sort_unstable();
        extra.dedup();
    }
    None
}

/// One run of the simplifier. Its own estimate of the error isn't used, because it mixes attributes with
/// distances and is a mean over planes, so it can be more or less than the distance.
/// [`Source`] and [`Coarse`] say what the result really is.
fn collapse(
    surface: &Surface,
    channels: &[f32],
    faces: &[Face],
    flags: &[SimplifyVertex],
    extra: &[u32],
    target: usize,
    attributes: f32,
) -> Vec<Face> {
    let corners = || faces.iter().flatten().map(|v| &surface.vertices[*v as usize]);
    let (lo, hi) = corners().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), v| (lo.min(v.uv()), hi.max(v.uv())));
    let uv_size = (hi - lo).max_element();
    let uv = if uv_size > 0.0 { UV_WEIGHT * attributes / uv_size } else { 0.0 };
    let normal = NORMAL_WEIGHT * attributes;
    let color = if surface.colors { COLOR_WEIGHT * attributes } else { 0.0 };

    let mut owned;
    let mut flags = flags;
    if !extra.is_empty() {
        owned = flags.to_vec();
        extra.iter().for_each(|v| owned[*v as usize] |= SimplifyVertex::Lock);
        flags = &owned;
    }
    let out = simplify_with_attributes_and_locks(
        faces.as_flattened(),
        // The surface can have grown since the locks were made. A group has none of the new vertices.
        &adapter(&surface.places[..flags.len()]),
        &channels[..flags.len() * CHANNELS],
        &[normal, normal, normal, uv, uv, color, color, color],
        CHANNELS * size_of::<f32>(),
        flags,
        target * 3,
        f32::MAX,
        SimplifyOptions::Sparse
            | SimplifyOptions::ErrorAbsolute
            | SimplifyOptions::ErrorClamped
            | SimplifyOptions::Permissive,
        None,
    );
    out.as_chunks::<3>().0.to_vec()
}

/// Every welded vertex with each of those it shares an edge with.
fn neighbours(surface: &Surface, faces: &[Face]) -> BTreeSet<(u32, u32)> {
    let edges = faces.iter().map(|f| surface.welded(f)).flat_map(|[a, b, c]| [(a, b), (b, c), (c, a)]);
    edges.flat_map(|(a, b)| [(a, b), (b, a)]).collect()
}

/// The edges at which `after` no longer fits together, or no longer fits its neighbours.
fn torn(surface: &Surface, before: &[Face], after: &[Face], locks: &Locks) -> Vec<[u32; 2]> {
    let mut uses: HashMap<u64, [u32; 2]> = HashMap::with_capacity(before.len() * 2);
    for (side, faces) in [before, after].into_iter().enumerate() {
        for edge in faces.iter().flat_map(|f| edge_keys(surface.welded(f))) {
            uses.entry(edge).or_default()[side] += 1;
        }
    }
    let ends = |edge: u64| [(edge >> 32) as u32, edge as u32];
    // Two for a surface. The two sides of a leaf lie on each other and make it four.
    let most = uses.values().map(|[before, _]| *before).max().unwrap_or(0).max(2);
    // An edge between two locked vertices can be another group's as well.
    let shared = |edge: u64| ends(edge).iter().all(|v| locks.holds(*v));
    let closed = uses.iter().all(|(edge, [before, _])| before % 2 == 0 || shared(*edge));
    let mut torn: Vec<[u32; 2]> = uses
        .iter()
        .filter(|(edge, [before, after])| {
            let new = shared(**edge)
                && (before % 2 != after % 2 || *before == 0 && *after > 0 && locks.could_repeat(**edge, ends(**edge)));
            *after > most || new || closed && !shared(**edge) && after % 2 != 0
        })
        .map(|(edge, _)| ends(*edge))
        .collect();
    torn.sort_unstable();
    torn
}

/// A place on the source and the face that is nearest to it on the current level.
#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub place: Vec3,
    /// The middle of an edge and not a vertex.
    pub middle: bool,
    /// Its place in the faces of whatever holds the sample.
    pub face: u32,
}

/// The mesh as it came. Every level is measured against it and not against the level below. Adding up
/// the steps from level to level would count every movement there and back.
pub(crate) struct Source(Near);

impl Source {
    pub fn new(surface: &Surface, faces: &[Face]) -> Option<Self> {
        let places = |f: &Face| f.map(|v| Vec3::from(surface.places[v as usize]));
        Near::new(&faces.iter().map(places).collect::<Vec<_>>()).map(Self)
    }

    /// How far some leaves are from the source, in grid steps.
    pub fn mean(&self, triangles: &[[Vec3; 3]]) -> Mean {
        let mut mean = Mean::default();
        for triangle in triangles {
            let (places, weight) = probes(*triangle);
            places.iter().for_each(|p| mean.add(self.0.find(*p, f32::MAX).away, weight));
        }
        mean
    }

    /// The farthest that any place on some triangles is from the source, in grid steps. The effort goes
    /// where the distance is large already, or where a triangle is so large that it can be larger still.
    pub fn farthest(&self, triangles: &[[Vec3; 3]]) -> f64 {
        let mut effort = triangles.len() * EFFORT;
        let mut farthest: f64 = 0.0;
        let mut open = BinaryHeap::with_capacity(effort);
        // Each triangle with a place near it, and how far the source is from there. The first ones have none and
        // take a corner, because the simplifier leaves vertices where they are.
        let mut next: Vec<([Vec3; 3], Option<(Vec3, f64)>)> = triangles.iter().map(|t| (*t, None)).collect();
        loop {
            for (corners, near) in next.drain(..) {
                let middle = (corners[0] + corners[1] + corners[2]) / 3.0;
                let reaches = corners.map(|c| c.distance(middle));
                let known = match near {
                    Some((place, away)) => place.distance(middle) + away as f32,
                    None => reaches.into_iter().fold(f32::MAX, f32::min),
                };
                let away = self.0.find(middle, known).away;
                farthest = farthest.max(away);
                let reach = f64::from(reaches.into_iter().fold(0.0, f32::max));
                let order = open.len();
                open.push(Open { hope: away + reach * 0.3, most: away + reach, order, corners, middle, away });
            }
            let Some(Open { most, corners: [a, b, c], middle, away, .. }) = open.pop() else {
                return farthest;
            };
            if effort < 4 {
                return farthest;
            }
            if most > farthest {
                effort -= 4;
                let [ab, bc, ca] = [(a + b) / 2.0, (b + c) / 2.0, (c + a) / 2.0];
                let parts = [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]];
                next.extend(parts.map(|part| (part, Some((middle, away)))));
            }
        }
    }
}

/// A triangle that [`Source::farthest`] may still look into.
struct Open {
    /// How far a place on it may well be.
    hope: f64,
    /// No place on it is farther than the middle plus the way from there.
    most: f64,
    /// Settles ties.
    order: usize,
    corners: [Vec3; 3],
    middle: Vec3,
    /// How far the middle is.
    away: f64,
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        self.hope.total_cmp(&other.hope).then(self.order.cmp(&other.order))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Open {}

/// What a group became, ready to be looked things up on.
pub(crate) struct Coarse {
    mesh: Near,
    origin: Vec3,
    /// Those that are no leaves, and those that are.
    pub triangles: Vec<[Vec3; 3]>,
    pub leaves: Vec<[Vec3; 3]>,
    /// By triangle: which of the clusters has it, and where.
    owner: Vec<(u32, u32)>,
    /// The samples of the group before, whose faces are still those before.
    pub samples: Vec<Sample>,
    /// By face of the group before: how large its shell is on the source, if nothing is left of that here,
    /// and otherwise more than any distance.
    gone: Vec<f64>,
    /// By face of the group before: whether it is a leaf. Empty if none is.
    leaf: Vec<bool>,
}

impl Coarse {
    /// `faces` and `samples` are those of the group, and `clusters` what replaces them.
    pub fn new(surface: &Surface, faces: &[Face], samples: &[Sample], clusters: &[Vec<Face>]) -> Option<Self> {
        let places = |f: &Face| f.map(|v| Vec3::from(surface.places[v as usize]));
        let triangles: Vec<[Vec3; 3]> = clusters.iter().flatten().map(places).collect();
        let origin = triangles.first()?[0];
        let local: Vec<[Vec3; 3]> = triangles.iter().map(|corners| corners.map(|p| p - origin)).collect();
        let left: HashSet<u32> = clusters.iter().flatten().map(|f| surface.shell(f)).collect();
        let has_leaves = surface.leaves.is_some();
        let (leaves, rigid) = if has_leaves {
            let (leaves, rigid): (Vec<Face>, Vec<Face>) = clusters.iter().flatten().partition(|f| surface.is_leaf(f));
            (leaves.iter().map(places).collect(), rigid.iter().map(places).collect())
        } else {
            (vec![], triangles.clone())
        };
        let gone = |shell: u32| {
            if left.contains(&shell) { f64::MAX } else { surface.shell_sizes[shell as usize] }
        };
        let faces_of = |(c, faces): (u32, &Vec<Face>)| (0..faces.len() as u32).map(move |f| (c, f));
        Some(Self {
            mesh: Near::new(&local)?,
            origin,
            triangles: rigid,
            leaves,
            owner: (0..).zip(clusters).flat_map(faces_of).collect(),
            samples: samples.to_vec(),
            gone: faces.iter().map(|f| gone(surface.shell(f))).collect(),
            leaf: if has_leaves { faces.iter().map(|f| surface.is_leaf(f)).collect() } else { vec![] },
        })
    }

    pub fn is_leaf(&self, sample: &Sample) -> bool {
        self.leaf.get(sample.face as usize).is_some_and(|l| *l)
    }

    /// Finds how far a sample is from what is left, in grid steps, and which cluster it goes
    /// on to.
    ///
    /// Between them the clusters of a level have every sample once, and each goes to the
    /// cluster that is nearest. So whichever clusters a cut picks, every sample has one among them that
    /// knows how far away it is.
    ///
    /// `before` keeps the last sample and its answer. The next one is mostly close to that, and so is its answer,
    /// which makes the search shorter.
    pub fn follow(&self, sample: &Sample, before: &mut Option<(Vec3, f64)>) -> (f64, Option<(u32, Sample)>) {
        let known = before.map_or(f32::MAX, |(place, away)| place.distance(sample.place) + away as f32);
        let Found { away, face: triangle } = self.mesh.find(sample.place - self.origin, known);
        *before = Some((sample.place, away));
        // A shell that is gone was no larger than this, however far away the next one is.
        let most = self.gone[sample.face as usize];
        if away > most && !self.is_leaf(sample) {
            return (most, None);
        }
        let (cluster, face) = self.owner[triangle as usize];
        (away, Some((cluster, Sample { face, ..*sample })))
    }
}

/// Takes away whole shells that touch nothing outside the group, the smallest first, until the target is
/// met. The largest one always stays if there is nothing else.
pub(crate) fn drop_shells(surface: &Surface, mut faces: Vec<Face>, locks: &Locks, target: usize) -> Vec<Face> {
    struct Shell {
        id: u32,
        faces: usize,
        held: bool,
    }
    let mut shells: BTreeMap<u32, Shell> = BTreeMap::new();
    for face in &faces {
        let id = surface.shell(face);
        let shell = shells.entry(id).or_insert(Shell { id, faces: 0, held: false });
        shell.faces += 1;
        shell.held |= surface.welded(face).iter().any(|v| locks.holds(*v));
    }
    let mut shells: Vec<Shell> = shells.into_values().collect();
    let size = |shell: &Shell| surface.shell_sizes[shell.id as usize];
    // Locked ones first, then the largest.
    shells.sort_by(|a, b| b.held.cmp(&a.held).then(size(b).total_cmp(&size(a))).then(a.id.cmp(&b.id)));
    let mut left = faces.len();
    while shells.len() > 1 {
        let Some(shell) = shells.pop_if(|s| !s.held && left > target) else {
            break;
        };
        left -= shell.faces;
    }
    let left: HashSet<u32> = shells.iter().map(|s| s.id).collect();
    faces.retain(|f| left.contains(&surface.shell(f)));
    faces
}
