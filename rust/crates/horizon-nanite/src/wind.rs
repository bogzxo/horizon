//! How much the wind moves each place of a plant, from the shape alone.
//!
//! Three things move: the stem bends more the higher a place is, a branch swings more the farther out it is, and a
//! leaf flutters around the place it hangs on. Every place gets one word with how much it takes part in each and
//! with the phases of its branch and its leaf. The word belongs to the place and not to the vertex, so no seam opens,
//! and coarser levels take it along with the vertices. The phase of a branch changes only where the branch doesn't
//! swing, or triangles would be stretched there.
//!
//! Many plants are made of thousands of pieces that only touch. Each piece hangs on another one, all the way to the trunk,
//! and moves as that one does where the two meet.
#![cfg(not(target_arch = "wasm32"))]

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};

use crate::cluster::{Face, Surface};
use crate::dag::collect;
use crate::near::Near;
use crate::payload::{SwayWord, sway_word};
use crate::{CookError, Jobs, PlantKind};

/// Slices of the height in which the trunk is looked for.
const SLICES: usize = 32;
/// Jobs of this many leaves.
const LEAVES_PER_JOB: usize = 512;
/// Pieces of wood from this share of the plant's height on are held against each other, and hang in a row from the trunk
/// outwards. Smaller ones hang on whatever larger one is nearest.
const LARGE: f64 = 0.04;
/// The most of them. The time grows with the square.
const MOST_LARGE: usize = 2048;
/// Two large pieces that are as close as this touch, as a share of the height.
const TOUCHES: f64 = 0.01;
/// A piece that begins below this share of the height may stand on the ground by itself.
const GROUND: f64 = 0.05;

/// The middle of the trunk and its thickness by height, in grid steps.
struct Trunk {
    low: f64,
    height: f64,
    slices: Vec<(DVec2, f64)>,
    /// How far out the plant reaches.
    reach: f64,
}

impl Trunk {
    /// `wood` is what the trunk is looked for in, and `all` the places of the whole plant.
    fn new<'a>(surface: &Surface, wood: impl Iterator<Item = &'a Face>, all: &[u32]) -> Self {
        let [lo, hi] = surface.room;
        let height = (hi.y - lo.y).max(1.0);
        // Where the edges go through the middle of each slice. A trunk may have no vertices for a long way.
        let mut slices: Vec<Vec<DVec2>> = vec![vec![]; SLICES];
        for face in wood {
            for (a, b) in edges(face) {
                let (a, b) = (surface.at(a), surface.at(b));
                let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
                let slice = |y: f64| ((y - lo.y) / height * SLICES as f64 - 0.5).ceil().clamp(0.0, SLICES as f64) as usize;
                for (number, places) in slices.iter_mut().enumerate().take(slice(b.y)).skip(slice(a.y)) {
                    let y = lo.y + (number as f64 + 0.5) / SLICES as f64 * height;
                    let at = a.lerp(b, (y - a.y) / (b.y - a.y));
                    places.push(DVec2::new(at.x, at.z));
                }
            }
        }
        // From the ground up, always what is close to the slice below. The first one takes everything.
        let middle = |places: &[DVec2]| places.iter().sum::<DVec2>() / places.len() as f64;
        let mut last = (DVec2::new((lo.x + hi.x) * 0.5, (lo.z + hi.z) * 0.5), f64::MAX);
        let mut below = 0;
        let mut slices: Vec<(DVec2, f64)> = slices
            .into_iter()
            .map(|places| {
                let near: Vec<DVec2> = places.into_iter().filter(|p| p.distance(last.0) <= last.1 * 2.0).collect();
                if !near.is_empty() {
                    let at = middle(&near);
                    let mut away: Vec<f64> = near.iter().map(|p| p.distance(at)).collect();
                    away.sort_unstable_by(f64::total_cmp);
                    last = (at, away[away.len() / 2].min(last.1));
                } else if last.1 == f64::MAX {
                    below += 1;
                    return (last.0, 0.0);
                }
                last
            })
            .collect();
        // Below its lowest slice the trunk goes straight down.
        if let Some(first) = slices.get(below).copied() {
            slices[..below].fill(first);
        }
        let mut trunk = Self { low: lo.y, height, slices, reach: 0.0 };
        trunk.reach = all.iter().map(|v| trunk.outside(surface.at(*v))).fold(0.0, f64::max);
        trunk
    }

    /// From 0 on the ground to 1 at the top.
    fn up(&self, at: DVec3) -> f64 {
        ((at.y - self.low) / self.height).clamp(0.0, 1.0)
    }

    /// How far from the trunk's bark.
    fn outside(&self, at: DVec3) -> f64 {
        // Between the middles of two slices, so nothing jumps from one to the next.
        let slice = (self.up(at) * SLICES as f64 - 0.5).clamp(0.0, SLICES as f64 - 1.0);
        let (below, share) = (slice as usize, slice.fract());
        let (a, b) = (self.slices[below], self.slices[(below + 1).min(SLICES - 1)]);
        let (middle, thick) = (a.0.lerp(b.0, share), a.1 + (b.1 - a.1) * share);
        (DVec2::new(at.x, at.z).distance(middle) - thick * 1.5).max(0.0)
    }

    /// How much a place swings with its branch, from 0 to 1.
    fn out(&self, at: DVec3) -> f64 {
        (self.outside(at) / self.reach.max(1.0)).powf(1.25)
    }
}

/// The surface as it came, and the word of every vertex, see [`SwayWord`].
pub(crate) fn weigh(
    surface: Surface,
    faces: &[Face],
    kind: PlantKind,
    jobs: &dyn Jobs,
) -> Result<(Surface, Vec<u32>, f64), CookError> {
    let owned = Arc::new(surface);
    let surface = &owned;
    let welded: Vec<Face> = faces.iter().map(|f| surface.welded(f)).collect();
    let used = |leaf: bool| {
        let own = welded.iter().filter(|f| surface.is_leaf(f) == leaf);
        let mut used: Vec<u32> = own.flatten().copied().collect();
        used.sort_unstable();
        used.dedup();
        used
    };
    let (wood, leaves) = (used(false), used(true));
    let all: Vec<u32> = wood.iter().chain(&leaves).copied().collect();
    let mut large = pieces(surface, &welded, |f| !surface.is_leaf(f));
    // The largest first, and the trunk before all others.
    large.sort_by(|a, b| b.size().total_cmp(&a.size()));
    let tallest = large.iter().enumerate().max_by(|(_, a), (_, b)| a.height().total_cmp(&b.height()));
    if let Some(tallest) = tallest.map(|(number, _)| number) {
        large[..=tallest].rotate_right(1);
    }
    let trunk = match large.first() {
        // A tree may have branches that hang down to the ground beside its trunk.
        Some(trunk) if kind == PlantKind::Tree => Trunk::new(surface, trunk.faces.iter(), &all),
        _ => Trunk::new(surface, large.iter().flat_map(|piece| &piece.faces), &all),
    };
    let mut words = vec![SwayWord::default(); surface.vertices.len()];
    for v in all {
        let at = surface.at(v);
        let up = trunk.up(at);
        words[v as usize] = match kind {
            PlantKind::Grass => SwayWord { stem: share(up.powf(1.5), 127), ..SwayWord::default() },
            PlantKind::Bush => SwayWord {
                stem: share(up.powf(1.5), 127),
                branch: share(trunk.out(at) * up.sqrt(), 127),
                ..SwayWord::default()
            },
            // A trunk hardly moves near the ground.
            PlantKind::Tree => {
                SwayWord { stem: share(up * up, 127), branch: share(trunk.out(at), 127), ..SwayWord::default() }
            }
        };
    }

    // A branch is all the wood that hangs together without passing a place that doesn't swing.
    let mut branch: Vec<u32> = (0..words.len() as u32).collect();
    let swings = |words: &[SwayWord], v: u32| words[v as usize].branch > 0;
    for face in welded.iter().filter(|f| !surface.is_leaf(f)) {
        for (a, b) in edges(face) {
            if swings(&words, a) && swings(&words, b) {
                let (a, b) = (first(&mut branch, a), first(&mut branch, b));
                branch[a.max(b) as usize] = a.min(b);
            }
        }
    }
    for v in wood.iter().copied().filter(|v| swings(&words, *v)).collect::<Vec<_>>() {
        words[v as usize].branch_phase = phase(first(&mut branch, v));
    }
    if kind != PlantKind::Grass {
        hang_wood(surface, large, &trunk, &mut words, jobs)?;
    }

    let leaf = hang_leaves(surface, &welded, &trunk, &mut words, jobs)?;
    let words = surface.welded.iter().map(|v| sway_word(words[*v as usize])).collect();
    Ok((Arc::try_unwrap(owned).unwrap_or_else(|shared| Surface::clone(&shared)), words, leaf))
}

fn edges(face: &Face) -> [(u32, u32); 3] {
    [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])]
}

/// What hangs together, without a gap.
#[derive(Clone)]
struct Piece {
    shell: u32,
    places: Vec<u32>,
    faces: Vec<Face>,
    low: DVec3,
    high: DVec3,
}

impl Piece {
    fn size(&self) -> f64 {
        self.low.distance(self.high)
    }
    fn height(&self) -> f64 {
        self.high.y - self.low.y
    }
    fn near(&self, surface: &Surface) -> Option<Near> {
        near(surface, &self.faces)
    }
    /// Whether a place is in the box around it, or no farther than `by` from that.
    fn has_near(&self, at: DVec3, by: f64) -> bool {
        at.cmpge(self.low - by).all() && at.cmple(self.high + by).all()
    }
}

fn near(surface: &Surface, faces: &[Face]) -> Option<Near> {
    Near::new(&faces.iter().map(|f| f.map(|v| surface.at(v).as_vec3())).collect::<Vec<_>>())
}

/// The pieces of the faces for which `wanted` is true, sorted by shell.
fn pieces(surface: &Surface, welded: &[Face], wanted: impl Fn(&Face) -> bool) -> Vec<Piece> {
    let mut all: Vec<(u32, Face)> = welded.iter().filter(|f| wanted(f)).map(|f| (surface.shell(f), *f)).collect();
    all.sort_unstable();
    let piece = |own: &[(u32, Face)]| {
        let faces: Vec<Face> = own.iter().map(|(_, face)| *face).collect();
        let mut places: Vec<u32> = faces.iter().flatten().copied().collect();
        places.sort_unstable();
        places.dedup();
        let low = places.iter().map(|v| surface.at(*v)).fold(DVec3::MAX, DVec3::min);
        let high = places.iter().map(|v| surface.at(*v)).fold(DVec3::MIN, DVec3::max);
        Piece { shell: own[0].0, places, faces, low, high }
    };
    all.chunk_by(|a, b| a.0 == b.0).map(piece).collect()
}

/// How a place moves with the stem and with its branch, not rounded, and the phase of that branch.
#[derive(Clone, Copy)]
struct Moves {
    stem: f64,
    branch: f64,
    phase: u32,
}

impl Moves {
    fn of(word: SwayWord) -> Self {
        Self { stem: word.stem.into(), branch: word.branch.into(), phase: word.branch_phase }
    }
    /// At the place of a face that is nearest to `at`, between its vertices as the card puts it there.
    fn on(surface: &Surface, words: &[SwayWord], face: &Face, at: DVec3) -> Self {
        let share = nearest_on(at, face.map(|v| surface.at(v)));
        let own = face.map(|v| words[v as usize]);
        let blend = |of: fn(&SwayWord) -> u32| own.iter().zip(share.to_array()).map(|(w, s)| f64::from(of(w)) * s).sum();
        // Where one of them doesn't swing it has no phase.
        let phase = own.iter().max_by_key(|word| word.branch).map_or(0, |word| word.branch_phase);
        Self { stem: blend(|w| w.stem), branch: blend(|w| w.branch), phase }
    }
}

/// The place on a triangle that is nearest to `at`, as shares of its corners.
fn nearest_on(at: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let normal = (b - a).cross(c - a);
    let twice = normal.length_squared();
    if twice > 0.0 {
        let across = |from: DVec3, to: DVec3| (to - from).cross(at - from).dot(normal) / twice;
        let inside = DVec3::new(across(b, c), across(c, a), across(a, b));
        if inside.min_element() >= 0.0 {
            return inside / inside.element_sum();
        }
    }
    // Otherwise it is on one of the edges.
    let on = |from: DVec3, to: DVec3| {
        let way = to - from;
        let along = ((at - from).dot(way) / way.length_squared().max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        (from.lerp(to, along).distance_squared(at), along)
    };
    let ((ab, s), (bc, t), (ca, u)) = (on(a, b), on(b, c), on(c, a));
    if ab <= bc && ab <= ca {
        DVec3::new(1.0 - s, s, 0.0)
    } else if bc <= ca {
        DVec3::new(0.0, 1.0 - t, t)
    } else {
        DVec3::new(u, 0.0, 1.0 - u)
    }
}

/// Lets a piece take part in every movement by so much more or less that it moves `there` as what it hangs on, and not as
/// it would `here`.
fn carry(words: &mut [SwayWord], places: &[u32], here: Moves, there: Moves) {
    let more = |word: u32, by: f64| (f64::from(word) + by).round().clamp(0.0, 127.0) as u32;
    for v in places {
        let word = &mut words[*v as usize];
        word.stem = more(word.stem, there.stem - here.stem);
        word.branch = more(word.branch, there.branch - here.branch);
        word.branch_phase = there.phase;
    }
}

/// Where two pieces touch: a vertex of the one, and a face of the other.
#[derive(Clone, Copy)]
struct Touch {
    away: f64,
    vertex: u32,
    face: Face,
}

/// Where the vertices of a piece come closest to another, if that is within `most`.
fn touch(surface: &Surface, piece: &Piece, other: &Piece, near: &Near, most: f64) -> Option<Touch> {
    let mut best: Option<Touch> = None;
    for v in &piece.places {
        let at = surface.at(*v);
        let known = best.map_or(most, |touch| touch.away);
        if other.has_near(at, known) {
            let found = near.find(at.as_vec3(), f32::MAX);
            if found.away <= most && best.is_none_or(|touch| found.away < touch.away) {
                best = Some(Touch { away: found.away, vertex: *v, face: other.faces[found.face as usize] });
            }
        }
    }
    best
}

/// Where each two of the pieces touch, as the number of the one that has the vertex, that of the one that has the face, and
/// the place.
fn touching(
    surface: &Arc<Surface>,
    pieces: &Arc<Vec<Piece>>,
    most: f64,
    jobs: &dyn Jobs,
) -> Result<Vec<(usize, usize, Touch)>, CookError> {
    let (shared, own) = (surface.clone(), pieces.clone());
    let trees: Arc<Vec<Option<Near>>> = Arc::new(collect(jobs, pieces.len(), move |i| own[i].near(&shared))?);
    let (shared, own) = (surface.clone(), pieces.clone());
    let found = collect(jobs, pieces.len(), move |i| {
        let one = &own[i];
        let mut found = vec![];
        for (j, other) in own[..i].iter().enumerate() {
            if one.low.cmpgt(other.high + most).any() || other.low.cmpgt(one.high + most).any() {
                continue;
            }
            let (Some(to_one), Some(to_other)) = (&trees[i], &trees[j]) else { continue };
            let mut best = touch(&shared, one, other, to_other, most).map(|touch| (i, j, touch));
            // Where a thin piece goes through a wide face, or the other way round, only one of them has a vertex close by.
            if best.is_none_or(|(.., touch)| touch.away > most * 0.05) {
                let back = touch(&shared, other, one, to_one, most).map(|touch| (j, i, touch));
                best = [best, back].into_iter().flatten().min_by(|(.., a), (.., b)| a.away.total_cmp(&b.away));
            }
            found.extend(best);
        }
        found
    })?;
    Ok(found.into_iter().flatten().collect())
}

/// Hangs every piece of wood on another one, `all` being sorted with the trunk first and then by size. A branch that comes
/// out of the trunk swings by itself, and what grows on it goes along.
fn hang_wood(
    surface: &Arc<Surface>,
    mut all: Vec<Piece>,
    trunk: &Trunk,
    words: &mut [SwayWord],
    jobs: &dyn Jobs,
) -> Result<(), CookError> {
    if all.len() < 2 {
        return Ok(());
    }
    let is_large = |piece: &&Piece| piece.size() >= trunk.height * LARGE;
    let count = 1 + all[1..].iter().take(MOST_LARGE - 1).take_while(is_large).count();
    let small = all.split_off(count);
    let large = Arc::new(all);
    let touches = touching(surface, &large, trunk.height * TOUCHES, jobs)?;
    let mut of: Vec<Vec<usize>> = vec![vec![]; large.len()];
    for (number, (one, other, _)) in touches.iter().enumerate() {
        of[*one].push(number);
        of[*other].push(number);
    }

    // The trunk stands first, and then what else comes out of the ground, the lowest first. From each of them outwards, always
    // over the closest touch.
    let mut stand: Vec<usize> = (1..large.len()).filter(|i| large[*i].low.y <= trunk.low + trunk.height * GROUND).collect();
    stand.sort_by(|a, b| large[*a].low.y.total_cmp(&large[*b].low.y));
    let mut hangs = vec![false; large.len()];
    for root in std::iter::once(0).chain(stand) {
        if hangs[root] {
            continue;
        }
        let mut next = BinaryHeap::from([Reverse((0, root, None))]);
        while let Some(Reverse((_, piece, over))) = next.pop() {
            if std::mem::replace(&mut hangs[piece], true) {
                continue;
            }
            if let Some(over) = over {
                let (with_vertex, _, Touch { vertex, face, .. }) = touches[over];
                let on_face = Moves::on(surface, words, &face, surface.at(vertex));
                let at_vertex = Moves::of(words[vertex as usize]);
                let (here, mut there) = if with_vertex == piece { (at_vertex, on_face) } else { (on_face, at_vertex) };
                // Here begins a branch.
                if there.branch < 0.5 {
                    there.phase = phase(large[piece].places[0]);
                }
                carry(words, &large[piece].places, here, there);
            }
            for number in &of[piece] {
                let (one, other, touch) = touches[*number];
                let other = if one == piece { other } else { one };
                if !hangs[other] {
                    // Numbers from 0 on are in the order of their bits.
                    next.push(Reverse((touch.away.to_bits(), other, Some(*number))));
                }
            }
        }
    }

    // The rest swings as a whole, or needles would be bent. Each round may hang on what the last one has hung.
    let mut on: Vec<Face> = vec![];
    let mut rest = vec![];
    for (piece, hangs) in large.iter().zip(hangs) {
        if hangs { on.extend(&piece.faces) } else { rest.push(piece.clone()) }
    }
    rest.extend(small);
    for least in [LARGE * 0.5, LARGE * 0.25, 0.0] {
        let after = rest.split_off(rest.partition_point(|piece| piece.size() >= trunk.height * least));
        let own = Arc::new(std::mem::replace(&mut rest, after));
        if own.is_empty() {
            continue;
        }
        for (piece, (hook, face, _)) in own.iter().zip(hooks(surface, &own, &on, Vec3::ZERO, jobs)?) {
            let Some(face) = face else { continue };
            let there = Moves::on(surface, words, &on[face as usize], surface.at(hook));
            carry(words, &piece.places, Moves::of(words[hook as usize]), there);
            piece.places.iter().for_each(|v| words[*v as usize].branch = there.branch.round() as u32);
        }
        on.extend(own.iter().flat_map(|piece| &piece.faces));
    }
    Ok(())
}

/// Where a piece hangs: its vertex there, the face of what it hangs on, and how far it reaches from there.
type Hook = (u32, Option<u32>, f64);

/// The hook of each piece on the nearest of the faces `on`, or on `foot` if there are none.
fn hooks(
    surface: &Arc<Surface>,
    pieces: &Arc<Vec<Piece>>,
    on: &[Face],
    foot: Vec3,
    jobs: &dyn Jobs,
) -> Result<Vec<Hook>, CookError> {
    let near = near(surface, on);
    let (shared, own) = (surface.clone(), pieces.clone());
    let hung = collect(jobs, pieces.len().div_ceil(LEAVES_PER_JOB), move |job| {
        let mut last: Option<(Vec3, f32)> = None;
        let own = own.iter().skip(job * LEAVES_PER_JOB).take(LEAVES_PER_JOB);
        own.map(|piece| {
            let mut best = (f64::MAX, 0, None);
            for v in &piece.places {
                let at = shared.at(*v).as_vec3();
                let (away, face) = match &near {
                    Some(near) => {
                        let known = last.map_or(f32::MAX, |(place, away)| place.distance(at) + away);
                        let found = near.find(at, known);
                        last = Some((at, found.away as f32));
                        (found.away, Some(found.face))
                    }
                    None => (f64::from(at.distance(foot)), None),
                };
                if away < best.0 {
                    best = (away, *v, face);
                }
            }
            let from = shared.at(best.1);
            let reach = piece.places.iter().map(|v| shared.at(*v).distance(from)).fold(0.0, f64::max);
            (best.1, best.2, reach)
        })
        .collect::<Vec<_>>()
    })?;
    Ok(hung.into_iter().flatten().collect())
}

/// A leaf turns around the place where it is nearest to the wood, and swings with the branch there. Without any wood
/// it is the place nearest to the foot of the plant, and every leaf is a branch of its own. Gives how long a large leaf is.
fn hang_leaves(
    surface: &Arc<Surface>,
    welded: &[Face],
    trunk: &Trunk,
    words: &mut [SwayWord],
    jobs: &dyn Jobs,
) -> Result<f64, CookError> {
    let leaves = Arc::new(pieces(surface, welded, |f| surface.is_leaf(f)));
    let wood: Vec<Face> = welded.iter().filter(|f| !surface.is_leaf(f)).copied().collect();
    let [lo, _] = surface.room;
    let foot = trunk.slices[0].0;
    let foot = Vec3::new(foot.x as f32, lo.y as f32, foot.y as f32);
    let hung = hooks(surface, &leaves, &wood, foot, jobs)?;
    // Only a large leaf flutters with all its strength. Against the largest but for one in twenty.
    let mut sizes: Vec<f64> = hung.iter().map(|(_, _, reach)| *reach).collect();
    sizes.sort_unstable_by(f64::total_cmp);
    let large = sizes.get(sizes.len() * 19 / 20).copied().unwrap_or(1.0).max(1.0);
    for (leaf, (hook, face, _)) in leaves.iter().zip(hung) {
        let from = surface.at(hook);
        let here = Moves::of(words[hook as usize]);
        let there = match face {
            Some(face) => Moves::on(surface, words, &wood[face as usize], from),
            None => Moves { phase: phase(leaf.shell), ..here },
        };
        carry(words, &leaf.places, here, there);
        for v in &leaf.places {
            let word = &mut words[*v as usize];
            word.leaf = share(surface.at(*v).distance(from) / large, 63);
            word.leaf_phase = phase(leaf.shell.wrapping_add(7));
        }
    }
    Ok(large)
}

fn share(value: f64, most: u32) -> u32 {
    (value.clamp(0.0, 1.0) * f64::from(most)).round() as u32
}

/// One of 64 that looks random and is the same on every run.
fn phase(number: u32) -> u32 {
    let v = (u64::from(number) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((v ^ v >> 31).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 58) as u32
}

fn first(of: &mut [u32], mut v: u32) -> u32 {
    while of[v as usize] != v {
        of[v as usize] = of[of[v as usize] as usize];
        v = of[v as usize];
    }
    v
}

#[cfg(test)]
mod tests {
    use horizon_mesh3d::{MaterialSlot, RasterClass, TriMesh, primitives};

    use super::*;
    use crate::cook::shapes::append;
    use crate::payload::read_sway_word;
    use crate::{CookOptions, NaniteMesh, PlantSway, SerialJobs, cook};

    /// A trunk of 8 m with two arms and leaves along them.
    fn tree() -> TriMesh {
        let masked = MaterialSlot { name: "leaves".into(), raster: RasterClass::Masked };
        let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("wood"), masked], ..TriMesh::default() };
        let mut bar = |half: Vec3, at: Vec3, slot: u8| {
            let mut part = primitives::cuboid(half * 2.0);
            part.triangle_slots = vec![slot.into(); part.indices.len()];
            append(&mut mesh, &part, at);
        };
        bar(Vec3::new(0.2, 4.0, 0.2), Vec3::Y * 4.0, 0);
        for side in [-1.0, 1.0] {
            // In pieces, or an arm would have no vertices along its length.
            bar(Vec3::new(1.5, 0.05, 0.05), Vec3::new(side * 1.7, 5.0 + side, 0.0), 0);
            for leaf in 0..20 {
                let along = 0.6 + leaf as f32 * 0.12;
                bar(Vec3::new(0.03, 0.1, 0.03), Vec3::new(side * along, 5.16 + side, 0.0), 1);
            }
        }
        mesh
    }

    fn words(mesh: &NaniteMesh) -> Vec<(u32, Vec3, SwayWord)> {
        let mut all = vec![];
        for (id, header) in mesh.clusters.iter().enumerate() {
            let cluster = crate::payload::ClusterReader::new(mesh.cluster_words(id as u32), header).unwrap();
            for v in 0..cluster.vertex_count() {
                all.push((id as u32, cluster.position(v), read_sway_word(cluster.sway(v).unwrap())));
            }
        }
        all
    }

    #[test]
    fn small_pieces_of_the_same_material_stay_on_their_branch() {
        // One material for everything, so nothing in it counts as a leaf.
        let mut mesh = tree();
        mesh.slots.truncate(1);
        mesh.triangle_slots.fill(0);
        let options = CookOptions { plant: Some(PlantKind::Bush.into()), ..CookOptions::default() };
        let words = words(&cook(&mesh, &options, &SerialJobs).unwrap());
        for side in [-1.0f32, 1.0] {
            let arm = |at: Vec3| at.x * side > 0.8 && (at.y - 5.0 - side).abs() < 0.055;
            for leaf in 2..20 {
                let along = 0.6 + leaf as f32 * 0.12;
                let of_leaf = |at: Vec3| at.y > 5.0 + side + 0.055 && (at.x * side - along).abs() < 0.035;
                let own: Vec<SwayWord> =
                    words.iter().filter(|(_, at, _)| of_leaf(*at) && !arm(*at)).map(|w| w.2).collect();
                assert!(!own.is_empty(), "leaf {leaf}");
                let first = own[0];
                assert!(own.iter().all(|w| (w.branch, w.branch_phase) == (first.branch, first.branch_phase)));
                assert!(
                    words.iter().any(|(_, at, w)| arm(*at) && w.branch > 0 && w.branch_phase == first.branch_phase),
                    "leaf {leaf} has another phase than its arm"
                );
                // The arm has vertices only at its ends, and the leaf is somewhere between them.
                let end = |x: f32| {
                    let there = |at: Vec3| arm(at) && (at.x * side - x).abs() < 0.05;
                    words.iter().find(|(_, at, _)| there(*at)).map(|w| f32::from(w.2.branch as u16)).unwrap()
                };
                let (inner, outer) = ((along - 0.2) / 3.0, end(3.2));
                assert!((first.branch as f32 - outer * inner).abs() <= 3.0, "leaf {leaf}: {first:?} of {outer}");
            }
        }
    }

    /// A trunk, a branch on it, a long twig on the middle of the branch that hangs down to the ground, and needles on the twig,
    /// all of one material and none of them welded to another.
    #[test]
    fn what_touches_moves_together() {
        let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("wood")], ..TriMesh::default() };
        let mut bar = |half: Vec3, at: Vec3| {
            let mut part = primitives::cuboid(half * 2.0);
            part.triangle_slots = vec![0; part.indices.len()];
            append(&mut mesh, &part, at);
        };
        bar(Vec3::new(0.1, 4.0, 0.1), Vec3::Y * 4.0);
        // 3 m long, from the trunk on.
        bar(Vec3::new(1.5, 0.04, 0.04), Vec3::new(1.6, 4.0, 0.0));
        // Beside the branch at 1.6 m, from its lower side down to 0.1 m above the ground.
        bar(Vec3::new(0.02, 1.93, 0.02), Vec3::new(1.6, 2.03, 0.0));
        for needle in 0..12 {
            bar(Vec3::new(0.06, 0.005, 0.005), Vec3::new(1.68, 0.4 + needle as f32 * 0.25, 0.0));
        }
        let options = CookOptions { plant: Some(PlantKind::Tree.into()), ..CookOptions::default() };
        let words = words(&cook(&mesh, &options, &SerialJobs).unwrap());
        let of = |wanted: &dyn Fn(Vec3) -> bool| -> Vec<SwayWord> {
            let own: Vec<_> = words.iter().filter(|(_, at, _)| wanted(*at)).map(|(.., word)| *word).collect();
            assert!(!own.is_empty());
            own
        };
        let trunk = of(&|at| at.x.abs() < 0.15 && at.z.abs() > 0.09);
        assert!(trunk.iter().all(|w| w.branch == 0), "the trunk swings: {trunk:?}");
        let mean = |own: &[SwayWord], of: fn(&SwayWord) -> u32| {
            own.iter().map(|w| f64::from(of(w))).sum::<f64>() / own.len() as f64
        };
        let branch = |x: f32| of(&|at| (at.y - 4.0).abs() < 0.05 && at.z.abs() > 0.03 && (at.x - x).abs() < 0.01);
        let (inner, outer) = (branch(0.1), branch(3.1));
        // The end of a branch goes 0.05 heights far, and the whole range is an eighth of one here. So 51 of 127 is all it has.
        assert!(mean(&inner, |w| w.branch) <= 1.0 && mean(&outer, |w| w.branch) > 48.0, "{inner:?} {outer:?}");
        let twig = |y: f32| of(&|at| (at.x - 1.6).abs() < 0.025 && (at.y - y).abs() < 0.01 && at.z.abs() > 0.015);
        let (top, foot) = (twig(3.96), twig(0.1));
        for weight in [(|w| w.branch) as fn(&SwayWord) -> u32, |w| w.stem] {
            let there = (mean(&inner, weight) + mean(&outer, weight)) * 0.5;
            assert!((mean(&top, weight) - there).abs() <= 1.5, "{top:?} hangs on {there}");
        }
        let phase = outer[0].branch_phase;
        assert!(top.iter().chain(&foot).all(|w| w.branch_phase == phase), "{top:?} {foot:?} hang on {phase}");
        for needle in 0..12 {
            let y = 0.4 + needle as f32 * 0.25;
            let own = of(&|at| at.x > 1.7 && (at.y - y).abs() < 0.01);
            let share = f64::from((y - 0.1) / 3.86);
            let there = mean(&foot, |w| w.branch) * (1.0 - share) + mean(&top, |w| w.branch) * share;
            assert!(own.iter().all(|w| w.branch_phase == phase), "needle {needle}: {own:?}");
            assert!((mean(&own, |w| w.branch) - there).abs() <= 1.5, "needle {needle}: {own:?} hangs on {there}");
        }
    }

    #[test]
    fn the_nearest_place_on_a_triangle() {
        let corners = [DVec3::ZERO, DVec3::X * 4.0, DVec3::Z * 2.0];
        for (at, wanted) in [
            (DVec3::new(1.0, 5.0, 0.5), DVec3::new(0.5, 0.25, 0.25)),
            (DVec3::new(1.0, 0.0, -3.0), DVec3::new(0.75, 0.25, 0.0)),
            (DVec3::new(-1.0, 1.0, 0.5), DVec3::new(0.75, 0.0, 0.25)),
            (DVec3::new(9.0, 0.0, 0.0), DVec3::Y),
            (DVec3::new(-1.0, 0.0, -1.0), DVec3::X),
        ] {
            assert!(nearest_on(at, corners).distance(wanted) < 1e-12, "{at}: {}", nearest_on(at, corners));
        }
    }

    #[test]
    fn a_place_has_one_word_and_leaves_swing_with_their_branch() {
        let options = CookOptions { plant: Some(PlantKind::Tree.into()), ..CookOptions::default() };
        let mesh = cook(&tree(), &options, &SerialJobs).unwrap();
        let words = words(&mesh);
        let mut places = std::collections::HashMap::new();
        for (_, at, word) in &words {
            let known = places.entry(at.to_array().map(f32::to_bits)).or_insert(*word);
            assert_eq!(known, word, "at {at}");
        }
        // Whatever goes the farthest fills its weight, and the others have less of theirs.
        let most = |of: fn(&SwayWord) -> u32| words.iter().map(|(_, _, word)| of(word)).max().unwrap();
        let (stem, branch, leaf) = (most(|w| w.stem), most(|w| w.branch), most(|w| w.leaf));
        assert!(stem > 63 && branch > 0 && leaf > 0, "{stem} {branch} {leaf}");
        for (cluster, at, word) in &words {
            assert!(at.y > 0.5 || word.stem <= 1, "{at}: {word:?}");
            assert!(at.y < 7.9 || word.stem * 127 >= stem * 120, "{at}: {word:?}");
            let total = f64::from(word.stem) / 127.0 + f64::from(word.branch) / 127.0 + f64::from(word.leaf) / 63.0;
            assert!(f64::from(mesh.clusters[*cluster as usize].counts[3]) >= total * 85.0 - 1e-6);
            // Each arm and all that hangs on it has one phase.
            if at.x.abs() > 0.8 {
                let same = words.iter().filter(|(_, p, _)| p.x * at.x > 0.0 && p.x.abs() > 0.8);
                same.for_each(|(_, _, other)| assert_eq!(other.branch_phase, word.branch_phase));
            }
        }
        assert!(words.iter().any(|(_, at, w)| at.x > 2.5 && w.leaf * 63 > leaf * 50 && w.branch * 127 > branch * 90));
        // Twice as far is one step more in the powers of two, with the same words.
        let far = PlantSway::new(PlantKind::Tree, 2.0);
        let far = cook(&tree(), &CookOptions { plant: far, ..CookOptions::default() }, &SerialJobs).unwrap();
        let steps = |mesh: &NaniteMesh| mesh.clusters[0].layout_bits >> crate::gpu::SWAY_SHIFT & 31;
        assert_eq!(steps(&far), steps(&mesh) + 1);
        assert_eq!(far.page_data.len(), mesh.page_data.len());
        // None has no words at all.
        let plain = cook(&tree(), &CookOptions::default(), &SerialJobs).unwrap();
        assert!(plain.clusters.iter().all(|c| c.layout_bits & crate::gpu::CLUSTER_SWAYS == 0 && c.counts[3] == 0));
        assert!(plain.page_data.len() <= mesh.page_data.len());
    }
}
