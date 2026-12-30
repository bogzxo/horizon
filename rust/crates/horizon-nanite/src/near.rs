//! Finds the place on a mesh that is nearest to a point. More than half of the cooker's time goes into this, and
//! the search of parry3d looks at one box and one triangle at a time. This one looks at eight.
//!
//! Every step is a plain operation on numbers of 32 bits, in a fixed order, so all machines find the same.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::{Mutex, PoisonError};

use glam::Vec3;
use wide::f32x8;

use crate::dag::collect;
use crate::{CookError, Jobs};

const WIDE: usize = 8;

#[derive(Clone, Copy)]
struct Places([f32x8; 3]);

impl Places {
    fn new(places: [Vec3; WIDE]) -> Self {
        Self(std::array::from_fn(|axis| f32x8::from(places.map(|p| p[axis]))))
    }
    fn splat(place: Vec3) -> Self {
        Self(place.to_array().map(f32x8::splat))
    }
    fn dot(self, other: Self) -> f32x8 {
        let ([a, b, c], [x, y, z]) = (self.0, other.0);
        a * x + b * y + c * z
    }
    fn minus(self, other: Self) -> Self {
        Self(std::array::from_fn(|axis| self.0[axis] - other.0[axis]))
    }
    fn times(self, by: f32x8) -> Self {
        Self(self.0.map(|axis| axis * by))
    }
}

/// Eight boxes.
struct Boxes {
    low: Places,
    high: Places,
}

/// Eight triangles, with a corner and the two edges that start there.
struct Triangles {
    a: Places,
    ab: Places,
    ac: Places,
    faces: [u32; WIDE],
}

/// A tree in which every node has eight children. The nodes of a level lie behind each other, so the children of
/// node `n` are the eight from `8 * n` on, one level further down.
pub struct Near {
    /// The root first. The last level has the boxes of the `leaves`.
    levels: Vec<Vec<Boxes>>,
    leaves: Vec<Triangles>,
}

/// What is nearest to a place.
#[derive(Clone, Copy, Debug)]
pub struct Found {
    pub away: f64,
    /// The number of the triangle.
    pub face: u32,
}

/// A triangle's middle and its number.
pub(crate) type Middle = (Vec3, u32);

pub(crate) fn middle([a, b, c]: [Vec3; 3]) -> Vec3 {
    (a + b + c) / 3.0
}

/// How many levels a tree over some triangles has, and how many of them it has room for. A power of two.
fn size_for(triangles: usize) -> (u32, usize) {
    let (mut depth, mut room) = (1, WIDE * WIDE);
    while room < triangles {
        (depth, room) = (depth + 1, room * WIDE);
    }
    (depth, room)
}

/// A share of a tree that one thread makes.
pub(crate) struct Share {
    leaves: Vec<Triangles>,
    bounds: Vec<(Vec3, Vec3)>,
}

impl Share {
    fn new(mut order: Vec<Middle>, room: usize, corners: impl Fn(u32) -> [Vec3; 3]) -> Self {
        arrange(&mut order, room);
        let leaf = |chunk: &[Middle]| {
            // The last one stands for those that are missing.
            let faces: [u32; WIDE] = std::array::from_fn(|i| chunk[i.min(chunk.len() - 1)].1);
            let all = faces.map(&corners);
            let corner = |k: usize| all.map(|corners| corners[k]);
            let a = Places::new(corner(0));
            Triangles { a, ab: Places::new(corner(1)).minus(a), ac: Places::new(corner(2)).minus(a), faces }
        };
        let bounds = |chunk: &[Middle]| {
            let places = chunk.iter().flat_map(|(_, face)| corners(*face));
            places.fold((Vec3::MAX, Vec3::MIN), |(low, high), p| (low.min(p), high.max(p)))
        };
        Self { leaves: order.chunks(WIDE).map(leaf).collect(), bounds: order.chunks(WIDE).map(bounds).collect() }
    }
}

/// Triangles in compact pieces for several threads.
pub(crate) struct Pieces {
    pub lists: Vec<Vec<Middle>>,
    count: usize,
    /// How many triangles each of them has room for. All but the last are full.
    room: usize,
}

impl Pieces {
    /// Pieces of `most` triangles, which is a power of two, or fewer.
    pub fn new(order: Vec<Middle>, most: usize, jobs: &dyn Jobs) -> Result<Self, CookError> {
        let count = order.len();
        let (mut lists, mut room) = (vec![order], size_for(count).1);
        while room > most {
            room /= 2;
            let before: Vec<Mutex<Vec<Middle>>> = lists.into_iter().map(Mutex::new).collect();
            let count = before.len();
            let halve = move |list: usize| {
                let mut first = std::mem::take(&mut *before[list].lock().unwrap_or_else(PoisonError::into_inner));
                if first.len() <= room {
                    return vec![first];
                }
                halve(&mut first, room);
                let second = first.split_off(room);
                vec![first, second]
            };
            lists = collect(jobs, count, halve)?.into_iter().flatten().collect();
        }
        Ok(Self { lists, count, room })
    }
    pub fn share(&self, list: usize, corners: impl Fn(u32) -> [Vec3; 3]) -> Share {
        Share::new(self.lists[list].clone(), self.room, corners)
    }
    /// The tree over all of them. `None` without any triangles.
    pub fn join(&self, shares: Vec<Share>) -> Option<Near> {
        Near::join(self.count, shares)
    }
}

impl Near {
    /// `None` if there is no triangle.
    pub fn new(triangles: &[[Vec3; 3]]) -> Option<Self> {
        let order = triangles.iter().map(|t| middle(*t)).zip(0..).collect();
        let room = size_for(triangles.len()).1;
        Self::join(triangles.len(), vec![Share::new(order, room, |face| triangles[face as usize])])
    }

    fn join(triangles: usize, shares: Vec<Share>) -> Option<Self> {
        if triangles == 0 {
            return None;
        }
        let (mut leaves, mut below) = (vec![], vec![]);
        for share in shares {
            leaves.extend(share.leaves);
            below.extend(share.bounds);
        }
        let mut levels = vec![];
        for _ in 0..size_for(triangles).0 {
            let whole = |chunk: &[(Vec3, Vec3)]| {
                chunk.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), (l, h)| (low.min(*l), high.max(*h)))
            };
            let above = below.chunks(WIDE).map(whole).collect();
            let boxes = |chunk: &[(Vec3, Vec3)]| {
                // No place is near to a box that is missing.
                let of = |i: usize| chunk.get(i).copied().unwrap_or((Vec3::INFINITY, Vec3::INFINITY));
                Boxes {
                    low: Places::new(std::array::from_fn(|i| of(i).0)),
                    high: Places::new(std::array::from_fn(|i| of(i).1)),
                }
            };
            levels.push(below.chunks(WIDE).map(boxes).collect());
            below = above;
        }
        levels.reverse();
        Some(Self { levels, leaves })
    }

    /// The nearest triangle and how far it is. `known` is a distance at which there is something for sure, which
    /// makes the search shorter, or `f32::MAX`.
    pub fn find(&self, place: Vec3, known: f32) -> Found {
        // What rounding can do to a distance is far less than a thousandth and a tenth of a step of the grid.
        let known = known * 1.001 + 0.1;
        let mut best = (known * known, None);
        self.look(place, &mut best);
        if best.1.is_none() {
            best.0 = f32::INFINITY;
            self.look(place, &mut best);
        }
        Found { away: f64::from(best.0).sqrt(), face: best.1.unwrap_or(0) }
    }

    fn look(&self, place: Vec3, best: &mut (f32, Option<u32>)) {
        let places = Places::splat(place);
        // Seven are left over at most from each level, and ten levels hold more triangles than a `u32` can count.
        let mut open = [(0.0f32, 0u32, 0u32); 80];
        let mut count = 1;
        while count > 0 {
            count -= 1;
            let (away, level, node) = open[count];
            if away >= best.0 {
                continue;
            }
            if level as usize == self.levels.len() {
                self.leaves[node as usize].nearest(places, best);
                continue;
            }
            let away = self.levels[level as usize][node as usize].away(places).to_array();
            let first = count;
            for (child, away) in (node * WIDE as u32..).zip(away) {
                if away < best.0 {
                    // The nearest one last, because that is taken first.
                    let mut at = count;
                    while at > first && open[at - 1].0 < away {
                        open[at] = open[at - 1];
                        at -= 1;
                    }
                    open[at] = (away, level + 1, child);
                    count += 1;
                }
            }
        }
    }
}

/// Puts what is near together, so that each eighth of `room`, each eighth of that and so on is a compact piece.
fn arrange(order: &mut [Middle], room: usize) {
    if order.len() <= WIDE {
        return;
    }
    let half = room / 2;
    if order.len() <= half {
        return arrange(order, half);
    }
    halve(order, half);
    let (left, right) = order.split_at_mut(half);
    arrange(left, half);
    arrange(right, half);
}

/// Puts the first `half` along the longest side of the box around them all in front.
fn halve(order: &mut [Middle], half: usize) {
    let (low, high) = order.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), (p, _)| (low.min(*p), high.max(*p)));
    let axis = (high - low).max_position();
    order.select_nth_unstable_by(half, |(p, m), (q, n)| p[axis].total_cmp(&q[axis]).then(m.cmp(n)));
}

impl Boxes {
    /// Squares of the distances.
    fn away(&self, place: Places) -> f32x8 {
        let zero = f32x8::ZERO;
        let out = |axis: usize| {
            let (p, low, high) = (place.0[axis], self.low.0[axis], self.high.0[axis]);
            let out = (low - p).fast_max(p - high).fast_max(zero);
            out * out
        };
        out(0) + out(1) + out(2)
    }
}

impl Triangles {
    /// Every distance that is looked at belongs to a place on the triangle, also where rounding has picked a bad
    /// one. So none is too small.
    fn nearest(&self, place: Places, best: &mut (f32, Option<u32>)) {
        let (zero, one) = (f32x8::ZERO, f32x8::ONE);
        let (ab, ac) = (self.ab, self.ac);
        let ap = place.minus(self.a);
        let bp = ap.minus(ab);
        let bc = ac.minus(ab);
        // The distance to a side. One without length is a corner.
        let side = |from: Places, along: Places, square: f32x8, dot: f32x8| {
            let t = (dot / square.fast_max(f32x8::splat(f32::MIN_POSITIVE))).fast_max(zero).fast_min(one);
            let left = from.minus(along.times(t));
            left.dot(left)
        };
        let (bb, cc, bc_square) = (ab.dot(ab), ac.dot(ac), bc.dot(bc));
        let (pb, pc) = (ap.dot(ab), ap.dot(ac));
        let sides = side(ap, ab, bb, pb).fast_min(side(ap, ac, cc, pc)).fast_min(side(bp, bc, bc_square, bp.dot(bc)));
        // The foot on the plane, if it lies inside.
        let cross = ab.dot(ac);
        let all = bb * cc - cross * cross;
        let (v, w) = (cc * pb - cross * pc, bb * pc - cross * pb);
        let part = one / all.fast_max(f32x8::splat(f32::MIN_POSITIVE));
        let left = ap.minus(ab.times(v * part)).minus(ac.times(w * part));
        let inside = v.simd_ge(zero) & w.simd_ge(zero) & (v + w).simd_le(all) & all.simd_gt(zero);
        let away = inside.select(left.dot(left).fast_min(sides), sides).to_array();
        for (away, face) in away.into_iter().zip(self.faces) {
            if away < best.0 {
                *best = (away, Some(face));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use parry3d::shape::{CompositeShapeRef, TriMesh};

    use super::*;

    /// Numbers from 0 to 1 that look random.
    fn dice() -> impl FnMut() -> f32 {
        let mut state = 1u32;
        move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32
        }
    }

    fn parry(triangles: &[[Vec3; 3]]) -> impl Fn(Vec3) -> f64 {
        let corners = triangles.iter().flatten().map(|p| p.to_array().into()).collect();
        let faces = (0..triangles.len() as u32).map(|f| [f * 3, f * 3 + 1, f * 3 + 2]).collect();
        let mesh = TriMesh::new(corners, faces).unwrap();
        move |place| {
            let place = place.to_array().into();
            let found = CompositeShapeRef(&mesh).project_local_point(place, f32::MAX, false).unwrap();
            f64::from((found.1.point - place).length())
        }
    }

    #[test]
    fn it_finds_what_parry3d_finds() {
        let mut dice = dice();
        let mut place = |size: f32| Vec3::new(dice(), dice(), dice()) * size;
        // One triangle, a leaf that is not full, whole ones, and more levels.
        for count in [1, 5, 8, 9, 64, 65, 700, 5000] {
            // Every third is a needle and every fifth has no area at all.
            let triangles: Vec<[Vec3; 3]> = (0..count)
                .map(|i| {
                    let a = place(1000.0);
                    let b = a + place(40.0);
                    let c = if i % 5 == 4 {
                        a
                    } else if i % 3 == 2 {
                        b + place(0.01)
                    } else {
                        a + place(40.0)
                    };
                    [a, b, c]
                })
                .collect();
            let (near, parry) = (Near::new(&triangles).unwrap(), parry(&triangles));
            for _ in 0..500 {
                let at = place(1400.0) - 200.0;
                let (found, wanted) = (near.find(at, f32::MAX), parry(at));
                assert!((found.away - wanted).abs() < 0.001 + wanted * 1e-5, "{count}: {found:?} and not {wanted}");
                // The face is one that is as near, and a bound changes nothing, not even one that is too small.
                let own = super::tests::parry(&[triangles[found.face as usize]])(at);
                assert!((own - wanted).abs() < 0.001 + wanted * 1e-5, "{count}: face {} is {own} away", found.face);
                for known in [wanted as f32, wanted as f32 * 3.0, 0.0] {
                    let again = near.find(at, known);
                    assert_eq!((again.away, again.face), (found.away, found.face), "{count}, within {known}");
                }
            }
        }
        assert!(Near::new(&[]).is_none());
    }

    /// Shares of several threads make the same tree.
    #[test]
    fn pieces_make_the_same_tree() {
        let mut dice = dice();
        let mut place = || Vec3::new(dice(), dice() * 3.0, dice()) * 100.0;
        for count in [3, 64, 500, 4097] {
            let triangles: Vec<[Vec3; 3]> =
                (0..count).map(|_| place()).map(|p| [p, p + Vec3::X, p + Vec3::Y]).collect();
            let order = triangles.iter().map(|t| middle(*t)).zip(0..).collect();
            let pieces = Pieces::new(order, 256, &crate::SerialJobs).unwrap();
            assert!(pieces.lists.len() >= count / 256 && pieces.lists.iter().all(|l| l.len() <= 512));
            let shares = (0..pieces.lists.len()).map(|l| pieces.share(l, |face| triangles[face as usize])).collect();
            let (whole, joined) = (Near::new(&triangles).unwrap(), pieces.join(shares).unwrap());
            for _ in 0..200 {
                let at = place();
                let (a, b) = (whole.find(at, f32::MAX), joined.find(at, f32::MAX));
                assert_eq!((a.away, a.face), (b.away, b.face));
            }
        }
    }
}
