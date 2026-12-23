//! How much the wind moves each place of a plant, from the shape alone.
//!
//! Three things move: the stem bends more the higher a place is, a branch swings more the farther out it is, and a
//! leaf flutters around the place it hangs on. Every place gets one word with how much it takes part in each and
//! with the phases of its branch and its leaf. The word belongs to the place and not to the vertex, so no seam opens,
//! and coarser levels take it along with the vertices. The phase of a branch changes only where the branch doesn't
//! swing, or triangles would be stretched there.
#![cfg(not(target_arch = "wasm32"))]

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
/// A piece of wood smaller than this share of the plant's height is no branch of its own.
const SMALL: f64 = 0.2;

/// The middle of the trunk and its thickness by height, in grid steps.
struct Trunk {
    low: f64,
    height: f64,
    slices: Vec<(DVec2, f64)>,
    /// How far out the plant reaches.
    reach: f64,
}

impl Trunk {
    fn new(surface: &Surface, wood: &[u32], all: &[u32]) -> Self {
        let [lo, hi] = surface.room;
        let height = (hi.y - lo.y).max(1.0);
        let flat = |v: &u32| (surface.at(*v), DVec2::new(surface.at(*v).x, surface.at(*v).z));
        let mut slices: Vec<Vec<DVec2>> = vec![vec![]; SLICES];
        for (at, flat) in wood.iter().map(flat) {
            slices[(((at.y - lo.y) / height * SLICES as f64) as usize).min(SLICES - 1)].push(flat);
        }
        // From the ground up, always what is close to the slice below. The first one takes everything.
        let middle = |places: &[DVec2]| places.iter().sum::<DVec2>() / places.len() as f64;
        let mut last = (DVec2::new((lo.x + hi.x) * 0.5, (lo.z + hi.z) * 0.5), f64::MAX);
        let slices = slices.into_iter().map(|places| {
            let near: Vec<DVec2> = places.into_iter().filter(|p| p.distance(last.0) <= last.1 * 2.0).collect();
            if !near.is_empty() {
                let at = middle(&near);
                let mut away: Vec<f64> = near.iter().map(|p| p.distance(at)).collect();
                away.sort_unstable_by(f64::total_cmp);
                last = (at, away[away.len() / 2].min(last.1));
            } else if last.1 == f64::MAX {
                return (last.0, 0.0);
            }
            last
        });
        let mut trunk = Self { low: lo.y, height, slices: slices.collect(), reach: 0.0 };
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
    let trunk = Trunk::new(surface, &wood, &all);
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
        for (a, b) in [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])] {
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
        hang_small(surface, &welded, &trunk, &mut words, jobs)?;
    }

    let leaf = hang_leaves(surface, &welded, &trunk, &mut words, jobs)?;
    let words = surface.welded.iter().map(|v| sway_word(words[*v as usize])).collect();
    Ok((Arc::try_unwrap(owned).unwrap_or_else(|shared| Surface::clone(&shared)), words, leaf))
}

/// The vertices of every piece for which `wanted` is true, each with its shell. Sorted by shell.
fn pieces(surface: &Surface, welded: &[Face], wanted: impl Fn(&Face) -> bool) -> Arc<Vec<Vec<(u32, u32)>>> {
    let mut all: Vec<(u32, u32)> = vec![];
    for face in welded.iter().filter(|f| wanted(f)) {
        all.extend(face.map(|v| (surface.shell(face), v)));
    }
    all.sort_unstable();
    all.dedup();
    Arc::new(all.chunk_by(|a, b| a.0 == b.0).map(<[_]>::to_vec).collect())
}

/// Where a piece hangs: its vertex there, the face of what it hangs on, and how far it reaches from there.
type Hook = (u32, Option<u32>, f64);

/// The hook of each piece on the nearest of the faces `on`, or on `foot` if there are none.
fn hooks(
    surface: &Arc<Surface>,
    pieces: &Arc<Vec<Vec<(u32, u32)>>>,
    on: &[Face],
    foot: Vec3,
    jobs: &dyn Jobs,
) -> Result<Vec<Hook>, CookError> {
    let near = Near::new(&on.iter().map(|f| f.map(|v| surface.at(v).as_vec3())).collect::<Vec<_>>());
    let (shared, own) = (surface.clone(), pieces.clone());
    let hung = collect(jobs, pieces.len().div_ceil(LEAVES_PER_JOB), move |job| {
        let mut last: Option<(Vec3, f32)> = None;
        let own = own.iter().skip(job * LEAVES_PER_JOB).take(LEAVES_PER_JOB);
        own.map(|piece| {
            let mut best = (f64::MAX, 0, None);
            for (_, v) in piece {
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
            let reach = piece.iter().map(|(_, v)| shared.at(*v).distance(from)).fold(0.0, f64::max);
            (best.1, best.2, reach)
        })
        .collect::<Vec<_>>()
    })?;
    Ok(hung.into_iter().flatten().collect())
}

/// The vertex of a face that swings most.
fn swinging(words: &[SwayWord], face: &Face) -> SwayWord {
    face.iter().map(|v| words[*v as usize]).max_by_key(|word| word.branch).unwrap_or_default()
}

/// Many plants have one material for their stems and their leaves, and then nothing says which pieces are leaves. A small
/// piece swings as a whole with the place of the larger one that it hangs on, or it would come off.
fn hang_small(
    surface: &Arc<Surface>,
    welded: &[Face],
    trunk: &Trunk,
    words: &mut [SwayWord],
    jobs: &dyn Jobs,
) -> Result<(), CookError> {
    let wood = pieces(surface, welded, |f| !surface.is_leaf(f));
    let is_small = |piece: &Vec<(u32, u32)>| {
        let places = || piece.iter().map(|(_, v)| surface.at(*v));
        let low = places().fold(DVec3::MAX, DVec3::min);
        (places().fold(DVec3::MIN, DVec3::max) - low).length() < trunk.height * SMALL
    };
    let (small, large): (Vec<_>, Vec<_>) = wood.iter().cloned().partition(is_small);
    if small.is_empty() || large.is_empty() {
        return Ok(());
    }
    let large: Vec<u32> = large.iter().map(|piece| piece[0].0).collect();
    let is_large = |f: &&Face| !surface.is_leaf(f) && large.binary_search(&surface.shell(f)).is_ok();
    let on: Vec<Face> = welded.iter().filter(is_large).copied().collect();
    let small = Arc::new(small);
    let hung = hooks(surface, &small, &on, Vec3::ZERO, jobs)?;
    for (piece, (_, face, _)) in small.iter().zip(hung) {
        let Some(face) = face else { continue };
        let there = swinging(words, &on[face as usize]);
        for (_, v) in piece {
            let word = &mut words[*v as usize];
            (word.branch, word.branch_phase) = (there.branch, there.branch_phase);
        }
    }
    Ok(())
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
    let leaves = pieces(surface, welded, |f| surface.is_leaf(f));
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
        let shell = leaf[0].0;
        let branch_phase = match face {
            Some(face) => swinging(words, &wood[face as usize]).branch_phase,
            None => phase(shell),
        };
        let from = surface.at(hook);
        for (_, v) in leaf {
            let word = &mut words[*v as usize];
            word.leaf = share(surface.at(*v).distance(from) / large, 63);
            (word.branch_phase, word.leaf_phase) = (branch_phase, phase(shell.wrapping_add(7)));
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
                    words
                        .iter()
                        .any(|(_, at, w)| arm(*at) && (w.branch, w.branch_phase) == (first.branch, first.branch_phase))
                );
            }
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
