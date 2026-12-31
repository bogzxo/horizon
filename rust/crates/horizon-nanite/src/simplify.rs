//! Halving the triangles of a group with its border locked (plan section 4.1), by meshoptimizer.
//!
//! meshoptimizer keeps locked vertices where they are, but it doesn't promise to keep the surface a
//! surface: a collapse can lay two edges onto each other. Inside a group that would do no harm. Between
//! two border vertices it can, because the next group may have the same edge. So every result is
//! checked, and made again with more vertices locked where it was torn.
#![cfg(not(target_arch = "wasm32"))]

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use glam::{DVec3, IVec3, Vec2, Vec3};
use meshopt::{SimplifyOptions, SimplifyVertex, simplify_with_attributes_and_locks};

use crate::cluster::{Face, Surface, Vertex, adapter, edge_key, edge_keys, own_numbers};
use crate::leaves::{Mean, probes};
use crate::near::{Found, Near};
use crate::stack::{Block, ready};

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
    /// By welded vertex: where its groups start in `groups`. One entry more than there are vertices.
    first: Vec<u32>,
    groups: Vec<u32>,
    /// By round: all edges there were.
    edges: Vec<Arc<Edges>>,
}

/// Edges by [`edge_key`], in order, and split by their first vertex so that several threads can make them.
pub(crate) struct Edges {
    /// How many first vertices each part has.
    pub size: usize,
    pub parts: Vec<Vec<u64>>,
}

impl Edges {
    /// The edges of one part, from lists that are in order.
    pub fn part<'a>(number: usize, size: usize, lists: impl Iterator<Item = &'a [u64]>) -> Vec<u64> {
        let from = |number: usize| ((number * size) as u64) << 32;
        let (first, last) = (from(number), from(number + 1));
        let own = |list: &'a [u64]| &list[list.partition_point(|e| *e < first)..list.partition_point(|e| *e < last)];
        let mut edges: Vec<u64> = lists.flat_map(own).copied().collect();
        edges.sort_unstable();
        edges.dedup();
        edges
    }
    fn has(&self, edge: u64) -> bool {
        self.parts.get((edge >> 32) as usize / self.size).is_some_and(|part| part.binary_search(&edge).is_ok())
    }
}

impl Locks {
    /// `users` has the number of each group with the welded vertices it uses, each of them once. The numbers go up.
    pub fn new<'a>(
        vertices: usize,
        users: impl Iterator<Item = (u32, &'a [u32])> + Clone,
        edges: Vec<Arc<Edges>>,
    ) -> Self {
        let mut first = vec![0; vertices + 1];
        users.clone().flat_map(|(_, used)| used).for_each(|v| first[*v as usize + 1] += 1);
        let mut sum = 0;
        first.iter_mut().for_each(|n| {
            sum += *n;
            *n = sum;
        });
        let (mut next, mut groups) = (first.clone(), vec![0; sum as usize]);
        for (group, used) in users {
            for v in used {
                let next = &mut next[*v as usize];
                groups[*next as usize] = group;
                *next += 1;
            }
        }
        Self { first, groups, edges }
    }
    /// More than one group uses it.
    pub fn holds(&self, welded: u32) -> bool {
        self.first[welded as usize + 1] - self.first[welded as usize] > 1
    }
    fn groups(&self, welded: u32) -> &[u32] {
        &self.groups[self.first[welded as usize] as usize..self.first[welded as usize + 1] as usize]
    }
    /// A new edge between two locked vertices would be there twice in a cut if it is or was somewhere else: in
    /// another group, or in a finer or coarser level of the surface next to it.
    fn has(&self, edge: u64) -> bool {
        self.edges.iter().any(|round| round.has(edge))
    }
    /// Another group could make the same edge, because it has both vertices as well.
    fn could_repeat(&self, edge: u64) -> bool {
        let [a, b] = ends(edge);
        self.groups(a).iter().filter(|g| self.groups(b).contains(g)).count() > 1
    }
}

/// Which new edges a group may not have between two of its locked vertices, besides those that are or were there.
#[derive(Clone)]
pub(crate) enum Banned {
    /// In order.
    These(Vec<u64>),
    /// All that another group could have too.
    Shared,
}

/// What [`simplify`] has to keep to.
#[derive(Clone, Copy)]
pub(crate) struct Rules<'a> {
    pub locks: &'a Locks,
    pub banned: &'a Banned,
    /// So many faces are enough.
    pub target: usize,
    /// More faces than this are of no use, not even without the shells that [`drop_shells`] takes away.
    pub most: usize,
    /// Scales the weights of normals, UVs and colours.
    pub attributes: f32,
}

/// Room for the edges of a group, which are counted again after each run of the simplifier.
#[derive(Default)]
pub(crate) struct EdgeLists {
    keys: Vec<u64>,
    before: Vec<(u64, u32)>,
    after: Vec<(u64, u32)>,
}

/// Collapses edges until as few faces are left as `rules` want or nothing more can go. The second list has the new edges
/// between locked vertices, by [`edge_key`]. No other group may have made one of them. `None` if no result was found that
/// keeps the surface whole.
pub(crate) fn simplify(
    surface: &Surface,
    channels: &[f32],
    faces: &[Face],
    rules: Rules,
    lists: &mut EdgeLists,
) -> Option<(Vec<Face>, Vec<u64>)> {
    let Rules { locks, banned, target, most, attributes } = rules;
    let EdgeLists { keys, before, after } = lists;
    let mut patch = Patch::new(surface, channels, faces, locks, attributes);
    patch.edges(&patch.faces, keys, before);
    let mut near = None;
    // Whether the seams of the UVs may go, once a run has shown it. A later one has more locks and nothing else that is new.
    let mut seams = None;
    for attempt in 0..ATTEMPTS {
        let mut best = patch.collapse(seams.unwrap_or(0), target);
        if best.len() > target * 3 && seams.is_none() {
            // The seams may be in the way.
            let freer = patch.collapse(1, target);
            seams = Some(usize::from(freer.len() < best.len()));
            if seams == Some(1) {
                best = freer;
            }
        }
        let best = best.as_chunks::<3>().0;
        patch.edges(best, keys, after);
        let (torn, new) = patch.torn(before, after, locks, banned);
        let whole = || best.iter().map(|face| face.map(|v| patch.vertices[v as usize])).collect::<Vec<Face>>();
        if torn.is_empty() {
            return Some((whole(), new));
        }
        // More locks never leave fewer faces, so all that is left to try is of no use either.
        if best.len() > most && drop_shells(surface, whole(), locks, target).len() > most {
            return None;
        }
        let near: &Neighbours = near.get_or_insert_with(|| Neighbours::new(before));
        let mut more: Vec<u32> = vec![];
        for [a, b] in torn {
            // A vertex next to both ends moved onto one of them, and took its edge to the other along.
            let between = || near.of(a).filter(|v| near.are(b, *v));
            let free = |v: &u32| !patch.is_locked(*v);
            if attempt < ATTEMPTS / 2 && between().any(|v| free(&v)) {
                more.extend(between().filter(free));
            } else {
                more.extend(near.of(a).chain(near.of(b)).chain([a, b]));
            }
        }
        patch.lock(&more);
    }
    None
}

/// A group by itself, with numbers of its own for its vertices. The simplifier runs several times for a group,
/// and this way none of the runs has to look at the rest of the mesh.
struct Patch {
    /// By own number: the vertex of the surface, in the order in which the faces have them.
    vertices: Vec<u32>,
    /// By own number: what the whole surface knows its place by.
    welded: Vec<u32>,
    /// By own number: the first of the group's vertices at the same place.
    first: Vec<u32>,
    faces: Vec<Face>,
    places: Vec<[f32; 3]>,
    channels: Vec<f32>,
    /// As in [`Locks`], with those that were locked since.
    flags: [Vec<SimplifyVertex>; 2],
    /// By own number: whether the group has to leave it alone from the start.
    held: Vec<bool>,
    weights: [f32; CHANNELS],
}

impl Patch {
    fn new(surface: &Surface, channels: &[f32], faces: &[Face], locks: &Locks, attributes: f32) -> Self {
        let (vertices, faces) = own_numbers(faces);
        // Those at one place come together, the lowest number first.
        let welded: Vec<u32> = vertices.iter().map(|v| surface.welded[*v as usize]).collect();
        let mut places: Vec<(u32, u32)> = welded.iter().copied().zip(0..).collect();
        places.sort_unstable();
        let mut first = vec![0; vertices.len()];
        for same in places.chunk_by(|a, b| a.0 == b.0) {
            same.iter().for_each(|(_, v)| first[*v as usize] = same[0].1);
        }
        let held: Vec<bool> = welded.iter().map(|v| locks.holds(*v)).collect();
        let all = || vertices.iter().map(|v| *v as usize);
        let uvs = || all().map(|v| surface.vertices[v].uv());
        let (lo, hi) = uvs().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), uv| (lo.min(uv), hi.max(uv)));
        let uv_size = (hi - lo).max_element();
        let uv = if uv_size > 0.0 { UV_WEIGHT * attributes / uv_size } else { 0.0 };
        let normal = NORMAL_WEIGHT * attributes;
        let color = if surface.colors { COLOR_WEIGHT * attributes } else { 0.0 };
        Self {
            places: all().map(|v| surface.places[v]).collect(),
            channels: all().flat_map(|v| &channels[v * CHANNELS..(v + 1) * CHANNELS]).copied().collect(),
            flags: surface.seams.each_ref().map(|seams| {
                let lock = |held: &bool| if *held { SimplifyVertex::Lock } else { SimplifyVertex::None };
                all().zip(&held).map(|(v, held)| seams[v] | lock(held)).collect()
            }),
            held,
            weights: [normal, normal, normal, uv, uv, color, color, color],
            vertices,
            welded,
            first,
            faces,
        }
    }

    /// One run of the simplifier, three numbers for each face that is left. Its own estimate of the error isn't used, because it mixes attributes with
    /// distances and is a mean over planes, so it can be more or less than the distance.
    /// [`Source`] and [`Coarse`] say what the result really is.
    fn collapse(&self, seams: usize, target: usize) -> Vec<u32> {
        ready();
        simplify_with_attributes_and_locks(
            self.faces.as_flattened(),
            &adapter(&self.places),
            &self.channels,
            &self.weights,
            CHANNELS * size_of::<f32>(),
            &self.flags[seams],
            target * 3,
            f32::MAX,
            SimplifyOptions::ErrorAbsolute | SimplifyOptions::ErrorClamped | SimplifyOptions::Permissive,
            None,
        )
    }

    /// All edges with how often they are there, in order. Vertices at one place count as the first of them.
    fn edges(&self, faces: &[Face], keys: &mut Vec<u64>, into: &mut Vec<(u64, u32)>) {
        let welded = |f: &Face| f.map(|v| self.first[v as usize]);
        keys.clear();
        keys.reserve(faces.len() * 3);
        keys.extend(faces.iter().flat_map(|f| edge_keys(welded(f))));
        keys.sort_unstable();
        into.clear();
        into.reserve(keys.len());
        into.extend(keys.chunk_by(|a, b| a == b).map(|same| (same[0], same.len() as u32)));
    }

    /// The edges at which `after` no longer fits together, or no longer fits its neighbours, and the new ones
    /// between locked vertices by the numbers of the whole surface.
    fn torn(
        &self,
        before: &[(u64, u32)],
        after: &[(u64, u32)],
        locks: &Locks,
        banned: &Banned,
    ) -> (Vec<[u32; 2]>, Vec<u64>) {
        // Two for a surface. The two sides of a leaf lie on each other and make it four.
        let most = before.iter().map(|(_, uses)| *uses).max().unwrap_or(0).max(2);
        // An edge between two locked vertices can be another group's as well.
        let shared = |edge: u64| ends(edge).iter().all(|v| self.held[*v as usize]);
        let closed = before.iter().all(|(edge, uses)| uses % 2 == 0 || shared(*edge));
        let taken = |edge: u64| {
            let banned = match banned {
                Banned::These(edges) => edges.binary_search(&edge).is_ok(),
                Banned::Shared => locks.could_repeat(edge),
            };
            banned || locks.has(edge)
        };
        let (mut torn, mut made) = (vec![], vec![]);
        let (mut old, mut new) = (before.iter().peekable(), after.iter().peekable());
        while let Some(edge) = old.peek().into_iter().chain(new.peek()).map(|(edge, _)| *edge).min() {
            let before = old.next_if(|(e, _)| *e == edge).map_or(0, |(_, uses)| *uses);
            let after = new.next_if(|(e, _)| *e == edge).map_or(0, |(_, uses)| *uses);
            let bad = if shared(edge) {
                let [a, b] = ends(edge).map(|v| self.welded[v as usize]);
                let new = (before == 0 && after > 0).then_some(edge_key(a, b));
                made.extend(new);
                before % 2 != after % 2 || new.is_some_and(taken)
            } else {
                closed && after % 2 != 0
            };
            if after > most || bad {
                torn.push(ends(edge));
            }
        }
        (torn, made)
    }

    fn is_locked(&self, first: u32) -> bool {
        self.flags[0][first as usize].contains(SimplifyVertex::Lock)
    }

    /// Locks everything at some places, which are given by the first vertex there.
    fn lock(&mut self, places: &[u32]) {
        let mut chosen = vec![false; self.first.len()];
        places.iter().for_each(|v| chosen[*v as usize] = true);
        for (v, _) in self.first.iter().enumerate().filter(|(_, first)| chosen[**first as usize]) {
            self.flags.iter_mut().for_each(|flags| flags[v] |= SimplifyVertex::Lock);
        }
    }
}

fn ends(edge: u64) -> [u32; 2] {
    [(edge >> 32) as u32, edge as u32]
}

/// Which vertices share an edge.
struct Neighbours(Vec<(u32, u32)>);

impl Neighbours {
    fn new(edges: &[(u64, u32)]) -> Self {
        let mut all: Vec<(u32, u32)> =
            edges.iter().map(|(edge, _)| ends(*edge)).flat_map(|[a, b]| [(a, b), (b, a)]).collect();
        all.sort_unstable();
        Self(all)
    }
    fn of(&self, v: u32) -> impl Iterator<Item = u32> {
        self.0[self.0.partition_point(|(a, _)| *a < v)..].iter().take_while(move |(a, _)| *a == v).map(|(_, b)| *b)
    }
    fn are(&self, a: u32, b: u32) -> bool {
        self.0.binary_search(&(a, b)).is_ok()
    }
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
pub(crate) struct Source {
    near: Near,
    /// Only for a mesh with shape keys.
    shaped: Option<Shaped>,
}

impl Source {
    pub fn new(near: Near, surface: &Arc<Surface>) -> Self {
        Self { near, shaped: Shaped::new(surface) }
    }

    /// How far some leaves are from the source, in grid steps.
    pub fn mean(&self, triangles: &[[Vec3; 3]]) -> Mean {
        let mut mean = Mean::default();
        for triangle in triangles {
            let (places, weight) = probes(*triangle);
            places.iter().for_each(|p| mean.add(self.near.find(*p, f32::MAX).away, weight));
        }
        mean
    }

    /// The farthest that any place on some triangles is from the source, in grid steps. The effort goes
    /// where the distance is large already, or where a triangle is so large that it can be larger still.
    pub fn farthest(&self, triangles: &[[Vec3; 3]], scratch: &mut Scratch) -> f64 {
        let mut effort = triangles.len() * EFFORT;
        let mut farthest: f64 = 0.0;
        let Scratch { open, parts: next, .. } = scratch;
        open.clear();
        open.reserve(effort);
        // The first ones have no place near them and take a corner, because the simplifier leaves vertices where they are.
        next.clear();
        next.extend(triangles.iter().map(|t| (*t, None)));
        loop {
            for (corners, near) in next.drain(..) {
                let middle = (corners[0] + corners[1] + corners[2]) / 3.0;
                let reaches = corners.map(|c| c.distance(middle));
                let known = match near {
                    Some((place, away)) => place.distance(middle) + away as f32,
                    None => reaches.into_iter().fold(f32::MAX, f32::min),
                };
                let away = self.near.find(middle, known).away;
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

/// The source of a mesh with shape keys. A coarser face that lies on the source at rest can be far from it once a key moves
/// the vertices that were left out, so each level is measured with the keys as well.
struct Shaped {
    surface: Arc<Surface>,
    /// By place on the source: a vertex there, or `None` where a key parts vertices that lie together at rest, as lips do.
    vertices: HashMap<[u32; 3], Option<u32>>,
}

impl Shaped {
    fn new(surface: &Arc<Surface>) -> Option<Self> {
        if surface.morphs.is_empty() {
            return None;
        }
        let mut vertices = HashMap::with_capacity(surface.places.len());
        for (v, place) in (0..).zip(&surface.places) {
            let there = vertices.entry(place.map(f32::to_bits)).or_insert(Some(v));
            // Vertices that are welded move alike.
            *there = there.filter(|other| surface.welded[*other as usize] == surface.welded[v as usize]);
        }
        Some(Self { surface: surface.clone(), vertices })
    }

    /// How far a place on the source and the place nearest to it on a coarser face are moved apart, in grid steps, by the
    /// key that does it most.
    fn apart(&self, place: Vec3, face: &Face) -> f64 {
        let Some(Some(vertex)) = self.vertices.get(&place.to_array().map(f32::to_bits)) else { return 0.0 };
        let shares = shares(place.as_dvec3(), face.map(|v| self.surface.at(v)));
        let mut moved: Vec<(u32, DVec3)> = vec![];
        for (v, share) in std::iter::once((*vertex, -1.0)).chain(face.iter().copied().zip(shares)) {
            for &[key, x, y, z, ..] in self.surface.shapes_at(v) {
                let way = IVec3::new(x as i32, y as i32, z as i32).as_dvec3() * share;
                match moved.iter_mut().find(|(other, _)| *other == key) {
                    Some((_, sum)) => *sum += way,
                    None => moved.push((key, way)),
                }
            }
        }
        moved.iter().map(|(_, way)| way.length()).fold(0.0, f64::max)
    }
}

/// How much each corner of a triangle has of the place on it that is nearest to `place`.
fn shares(place: DVec3, corners: [DVec3; 3]) -> [f64; 3] {
    let [a, b, c] = corners;
    let normal = (b - a).cross(c - a);
    let size = normal.length_squared();
    if size > 0.0 {
        let share = |from: DVec3, to: DVec3| (to - from).cross(place - from).dot(normal) / size;
        let inside = [share(b, c), share(c, a), share(a, b)];
        if inside.iter().all(|share| *share >= 0.0) {
            return inside;
        }
    }
    let edge = |i: usize| {
        let j = (i + 1) % 3;
        let way = corners[j] - corners[i];
        let along = ((place - corners[i]).dot(way) / way.length_squared().max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        let mut shares = [0.0; 3];
        (shares[i], shares[j]) = (1.0 - along, along);
        ((corners[i] + way * along).distance_squared(place), shares)
    };
    [edge(0), edge(1), edge(2)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
}

/// What a job needs only while it runs, and the next one uses again. Their lists are so large that each new one would
/// have to wait for the other threads.
#[derive(Default)]
pub(crate) struct Scratch {
    pub block: Block,
    pub edges: EdgeLists,
    /// For [`Coarse::samples`].
    pub samples: Vec<Sample>,
    /// Samples with the clusters they go on to.
    pub onto: Vec<(u32, Sample)>,
    open: BinaryHeap<Open>,
    parts: Vec<Part>,
}

/// A triangle with a place near it, and how far the source is from there.
type Part = ([Vec3; 3], Option<(Vec3, f64)>);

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
    /// By triangle: its vertices. Empty for a mesh without shape keys.
    faces: Vec<Face>,
    pub clusters: usize,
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
    pub fn new(surface: &Surface, faces: &[Face], samples: Vec<Sample>, clusters: &[Vec<Face>]) -> Option<Self> {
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
            faces: if surface.morphs.is_empty() { vec![] } else { clusters.iter().flatten().copied().collect() },
            clusters: clusters.len(),
            samples,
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
    pub fn follow(&self, source: &Source, sample: &Sample, before: &mut Option<(Vec3, f64)>) -> (f64, Option<(u32, Sample)>) {
        let known = before.map_or(f32::MAX, |(place, away)| place.distance(sample.place) + away as f32);
        let Found { away, face: triangle } = self.mesh.find(sample.place - self.origin, known);
        *before = Some((sample.place, away));
        // A shell that is gone was no larger than this, however far away the next one is.
        let most = self.gone[sample.face as usize];
        if away > most && !self.is_leaf(sample) {
            return (most, None);
        }
        let (cluster, face) = self.owner[triangle as usize];
        let shaped = source.shaped.as_ref();
        let apart = shaped.map_or(0.0, |shaped| shaped.apart(sample.place, &self.faces[triangle as usize]));
        (away + apart, Some((cluster, Sample { face, ..*sample })))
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
