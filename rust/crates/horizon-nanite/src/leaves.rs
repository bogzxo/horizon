//! Leaves. A plant is thousands of small separate pieces, and once each has only a triangle or two, nothing
//! is left to collapse. So whole pieces go, and those that stay grow until the plant covers as much as
//! before. After Cook, Halstead, Planck and Ryu, "Stochastic Simplification of Aggregate Detail" (2007).
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashMap;

use glam::{DVec3, Vec3};

use crate::cluster::{Face, Surface, morton};
use crate::simplify::Locks;

/// From this many separate alpha-tested or two-sided pieces on, a mesh has leaves.
const PIECES: usize = 16;
/// A leaf has no more triangles than this, on average over the mesh.
const TRIANGLES: usize = 32;
/// A leaf that touches another group can't grow, so it stays as it was if the simplifier left less of it than this.
const KEPT: f64 = 0.95;
/// How much larger one step can make a piece. A step takes away half, and that needs the root of two.
const GROWTH: f64 = 2.0;

/// By shell: whether it is a leaf. `None` if the mesh has none.
///
/// Each material decides for itself. The wood of a tree is often two-sided as well, but it is a few large pieces, and if
/// those counted as leaves they would take on the area of the needles around them and grow into dark blades.
pub(crate) fn find(surface: &Surface, faces: &[Face]) -> Option<Vec<bool>> {
    let masked = || faces.iter().filter(|f| surface.is_masked(f));
    let shells = surface.shell_sizes.len();
    let leafy: Vec<bool> = (0..surface.masked.len() as u32)
        .map(|slot| {
            let mut has = vec![false; shells];
            let mut count = 0;
            for face in masked().filter(|f| surface.slot(f) == slot) {
                has[surface.shell(face) as usize] = true;
                count += 1;
            }
            let pieces = has.iter().filter(|has| **has).count();
            pieces >= PIECES && count <= pieces * TRIANGLES
        })
        .collect();
    let is_leafy = |f: &Face| leafy[surface.slot(f) as usize];
    let mut leaves = vec![false; shells];
    masked().filter(|f| is_leafy(f)).for_each(|f| leaves[surface.shell(f) as usize] = true);
    // What hangs together with two-sided wood is wood.
    masked().filter(|f| !is_leafy(f)).for_each(|f| leaves[surface.shell(f) as usize] = false);
    leaves.contains(&true).then_some(leaves)
}

/// A vertex that is where no vertex of the source is.
#[derive(Clone, Copy)]
pub(crate) struct Moved {
    /// It has everything else from this one.
    pub from: u32,
    pub grid: [u32; 3],
}

/// All that a group has of one leaf.
struct Piece {
    shell: u32,
    slot: u32,
    faces: Vec<Face>,
    /// What it covers, and what it covered before together with those it stands for.
    area: f64,
    wanted: f64,
    at: u64,
}

/// Takes away leaves that touch nothing outside the group until `target` faces are left, and gives what
/// they covered to their neighbours. `before` are the faces of the group, and `after` what the simplifier
/// left of them. Vertices behind the last one of `surface` are in the list that comes back.
pub(crate) fn thin(
    surface: &Surface,
    before: &[Face],
    after: Vec<Face>,
    locks: &Locks,
    target: usize,
) -> (Vec<Face>, Vec<Moved>) {
    let is_leaf = |f: &Face| surface.is_leaf(f);
    let area = |f: &Face| surface.cross(f).length();
    let mut pieces: HashMap<u32, (Piece, bool)> = HashMap::new();
    for face in before.iter().filter(|f| is_leaf(f)) {
        let shell = surface.shell(face);
        let new = || {
            (
                Piece {
                    shell,
                    slot: surface.slot(face),
                    faces: vec![],
                    area: 0.0,
                    wanted: 0.0,
                    at: morton(surface.at(face[0])),
                },
                false,
            )
        };
        let (piece, held) = pieces.entry(shell).or_insert_with(new);
        piece.wanted += area(face);
        *held |= surface.welded(face).iter().any(|v| locks.holds(*v));
    }
    let mut out = vec![];
    for face in after {
        match pieces.get_mut(&surface.shell(&face)) {
            Some((piece, _)) if is_leaf(&face) => {
                piece.area += area(&face);
                piece.faces.push(face);
            }
            _ => out.push(face),
        }
    }
    let is_cut = |(piece, held): &(Piece, bool)| *held && piece.area < piece.wanted * KEPT;
    for face in before.iter().filter(|f| is_leaf(f)) {
        if pieces.get(&surface.shell(face)).is_some_and(is_cut) {
            out.push(*face);
        }
    }
    let (held, free): (Vec<_>, Vec<_>) = pieces.into_values().partition(|(_, held)| *held);
    let mut held: Vec<Piece> = held.into_iter().filter(|piece| !is_cut(piece)).map(|(piece, _)| piece).collect();
    held.sort_by_key(|piece| piece.shell);
    held.into_iter().for_each(|piece| out.extend(piece.faces));
    let mut pieces: Vec<Piece> = free.into_iter().map(|(piece, _)| piece).collect();
    let mut left = out.len() + pieces.iter().map(|piece| piece.faces.len()).sum::<usize>();
    // Along this curve the next one is close by. A flower does not stand for a leaf.
    pieces.sort_by_key(|p| (p.slot, p.at, p.shell));
    while left > target && pieces.len() > 1 {
        // Every other one goes at most, and the order is mixed so that no side of the group gets thinner.
        let mut pairs: Vec<usize> =
            (0..pieces.len() / 2).filter(|p| pieces[p * 2].slot == pieces[p * 2 + 1].slot).collect();
        if pairs.is_empty() {
            break;
        }
        pairs.sort_by_key(|p| mix(pieces[p * 2].shell));
        for pair in pairs.into_iter().map(|p| p * 2) {
            if left <= target {
                break;
            }
            let [a, b] = [&pieces[pair], &pieces[pair + 1]];
            // A piece without faces has been taken already, by the simplifier.
            let first = a.area < b.area || a.area == b.area && mix(a.shell) < mix(b.shell);
            let (gone, stays) = if first { (pair, pair + 1) } else { (pair + 1, pair) };
            left -= pieces[gone].faces.len();
            pieces[stays].wanted += std::mem::take(&mut pieces[gone].wanted);
        }
        pieces.retain(|p| p.wanted > 0.0);
    }
    // What the simplifier took away whole covered something too.
    for of_slot in pieces.chunk_by_mut(|a, b| a.slot == b.slot) {
        let Some(mut stays) = of_slot.iter().position(|p| p.area > 0.0) else { continue };
        for i in 0..of_slot.len() {
            if of_slot[i].area > 0.0 {
                stays = i;
            } else {
                of_slot[stays].wanted += std::mem::take(&mut of_slot[i].wanted);
            }
        }
    }

    let mut moved = vec![];
    for piece in pieces.into_iter().filter(|p| p.area > 0.0) {
        let grown = (piece.wanted / piece.area).sqrt().min(GROWTH);
        if grown <= 1.0 {
            out.extend(piece.faces);
            continue;
        }
        let corners = piece.faces.iter().flatten().map(|v| surface.at(*v));
        let (lo, hi) = corners.fold((DVec3::MAX, DVec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let middle = (lo + hi) * 0.5;
        let mut places: HashMap<u32, u32> = HashMap::new();
        let mut place = |v: u32| {
            *places.entry(v).or_insert_with(|| {
                let at = middle + (surface.at(v) - middle) * grown;
                let grid = at.round().clamp(surface.room[0], surface.room[1]).to_array().map(|v| v as u32);
                moved.push(Moved { from: v, grid });
                (surface.vertices.len() + moved.len() - 1) as u32
            })
        };
        for face in &piece.faces {
            // The first one at a place has to come along, because the others point to it.
            surface.welded(face).into_iter().for_each(|v| _ = place(v));
            out.push(face.map(&mut place));
        }
    }
    (out, moved)
}

/// The same order on every run, and not the order of the file, in which neighbours stand together.
fn mix(shell: u32) -> u64 {
    let v = (u64::from(shell) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (v ^ v >> 31).wrapping_mul(0xbf58_476d_1ce4_e5b9)
}

impl Surface {
    pub fn is_leaf(&self, face: &Face) -> bool {
        self.leaves.as_ref().is_some_and(|l| l[self.shell(face) as usize]) && self.is_masked(face)
    }

    /// Adds the vertices that [`thin`] made.
    pub fn append(&mut self, moved: &[Moved]) {
        let first = self.vertices.len() as u32;
        let own: HashMap<u32, u32> = (first..).zip(moved).map(|(new, m)| (m.from, new)).collect();
        for m in moved {
            let from = m.from as usize;
            let place = m.grid.map(|g| g as f32);
            let mut vertex = self.vertices[from];
            vertex.grid = m.grid;
            self.vertices.push(vertex);
            self.places.push(place);
            if !self.sways.is_empty() {
                self.sways.push(self.sways[from]);
            }
            if !self.morphs.is_empty() {
                self.morphs.push(self.morphs[from].clone());
            }
            self.shells.push(self.shells[from]);
            self.seams.iter_mut().for_each(|s| s.push(s[from]));
            self.welded.push(own[&self.welded[from]]);
        }
    }
}

/// How far leaves have moved, as the root of the mean square. The farthest place says nothing about a
/// plant, because with every leaf that goes one is missing somewhere, and what is seen is the crowd.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mean {
    sum: f64,
    weight: f64,
}

impl Mean {
    pub fn add(&mut self, away: f64, weight: f64) {
        self.sum += away * away * weight;
        self.weight += weight;
    }
    pub fn join(&mut self, other: Self) {
        self.sum += other.sum;
        self.weight += other.weight;
    }
    pub fn get(self) -> f64 {
        if self.weight > 0.0 { (self.sum / self.weight).sqrt() } else { 0.0 }
    }
}

/// The places at which a triangle of a leaf is measured, and how much each of them counts.
pub(crate) fn probes([a, b, c]: [Vec3; 3]) -> ([Vec3; 4], f64) {
    let middle = (a + b + c) / 3.0;
    let part = |v: Vec3| v.lerp(middle, 0.25);
    ([middle, part(a), part(b), part(c)], f64::from((b - a).cross(c - a).length()))
}
