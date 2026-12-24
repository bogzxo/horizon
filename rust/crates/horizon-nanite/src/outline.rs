//! Leaves with holes, cut out along their outline. A leaf is often a picture on a card, and most of the card is empty. Where
//! it is seen, a pixel shader has to read the picture for each pixel of the card only to throw most of them away, and the
//! compute raster can't draw it at all. Here the card gets the outline of what is on it, as triangles.
#![cfg(not(target_arch = "wasm32"))]

use contour::ContourBuilder;
use earcut::Earcut;
use glam::{DVec2, Vec2, Vec3};
use horizon_mesh3d::{RasterClass, TriMesh};
use rustc_hash::FxHashMap;

/// Part of the cache key of a mesh whose leaves are cut out. Raise it whenever the same mesh comes out otherwise.
pub const OUTLINE_VERSION: u32 = 1;
/// How far an outline may be from that of the picture, in pixels of it. The next one is tried while there are too many triangles.
const DOUBTS: [f64; 4] = [0.7, 1.4, 2.8, 5.0];
/// So many triangles may take the place of one, on average over a slot. Of few there may be more.
const MOST: usize = 24;
const FEW: usize = 4_096;
/// A spot or a hole with less than so many pixels is left out.
const SMALLEST: f64 = 6.0;
/// Squares along each side of a picture, by which the triangles of an outline are found.
const SQUARES: i32 = 32;
/// A slot with a triangle that takes in more repeats of its picture than this stays as it is.
const REPEATS: i32 = 16;

/// The picture on a slot, RGBA with 8 bits a channel, and where its holes are: at an alpha below `cutout`.
pub struct Picture<'a> {
    pub slot: u8,
    pub rgba: &'a [u8],
    pub size: [u32; 2],
    pub cutout: f32,
    pub uv_scale: Vec2,
}

/// The mesh with the leaves of these slots cut out, or `None` where nothing is worth it. The slots that are cut out say so
/// with [`RasterClass::Outlined`]. A slot stays as it is if it would need too many triangles, and so does a mesh with bones.
pub fn cut(mesh: &TriMesh, pictures: &[Picture]) -> Option<TriMesh> {
    if !mesh.influences.is_empty() {
        return None;
    }
    let mut out = TriMesh { indices: vec![], triangle_slots: vec![], ..mesh.clone() };
    let mut is_cut = vec![false; mesh.slots.len()];
    for picture in pictures {
        let slot = usize::from(picture.slot);
        if mesh.slots.get(slot).is_none_or(|slot| slot.raster != RasterClass::Masked) || is_cut[slot] {
            continue;
        }
        let cards: Vec<[u32; 3]> = of_slot(mesh, picture.slot).collect();
        let most = FEW.max(cards.len() * MOST);
        let vertices = out.positions.len();
        let fits = DOUBTS.iter().any(|doubt| {
            let made = Tile::trace(picture, *doubt).and_then(|tile| tile.cut(&mut out, &cards, picture.uv_scale, most));
            let Some(made) = made else {
                shorten(&mut out, vertices);
                return false;
            };
            out.triangle_slots.extend(std::iter::repeat_n(picture.slot, made.len()));
            out.indices.extend(made);
            true
        });
        if fits {
            (is_cut[slot], out.slots[slot].raster) = (true, RasterClass::Outlined);
        }
    }
    if !is_cut.contains(&true) {
        return None;
    }
    for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
        if !is_cut[usize::from(*slot)] {
            out.indices.push(*corners);
            out.triangle_slots.push(*slot);
        }
    }
    Some(without_unused(out))
}

fn of_slot(mesh: &TriMesh, slot: u8) -> impl Iterator<Item = [u32; 3]> {
    mesh.indices.iter().zip(&mesh.triangle_slots).filter(move |(_, of)| **of == slot).map(|(corners, _)| *corners)
}

fn shorten(mesh: &mut TriMesh, vertices: usize) {
    mesh.positions.truncate(vertices);
    mesh.normals.truncate(vertices);
    mesh.uvs.truncate(vertices);
    mesh.colors.iter_mut().for_each(|colors| colors.truncate(vertices));
}

/// The corners of the cards are used by nobody any more.
fn without_unused(mesh: TriMesh) -> TriMesh {
    let mut place = vec![u32::MAX; mesh.positions.len()];
    let mut out = TriMesh { positions: vec![], normals: vec![], uvs: vec![], colors: mesh.colors.as_ref().map(|_| vec![]), ..mesh };
    for corner in out.indices.iter_mut().flatten() {
        let vertex = *corner as usize;
        if place[vertex] == u32::MAX {
            place[vertex] = out.positions.len() as u32;
            out.positions.push(mesh.positions[vertex]);
            out.normals.push(mesh.normals[vertex]);
            out.uvs.push(mesh.uvs[vertex]);
            if let (Some(to), Some(from)) = (&mut out.colors, &mesh.colors) {
                to.push(from[vertex]);
            }
        }
        *corner = place[vertex];
    }
    out
}

/// What is there on one repeat of a picture, from 0 to 1.
struct Tile {
    triangles: Vec<[DVec2; 3]>,
    /// By square, those that touch it.
    by_square: Vec<Vec<u32>>,
}

impl Tile {
    /// `None` if the picture has nothing on it, or can't be read.
    fn trace(picture: &Picture, doubt: f64) -> Option<Self> {
        let [width, height] = picture.size.map(|side| side as usize);
        let texels = width * height;
        if texels == 0 || picture.rgba.len() < texels * 4 {
            return None;
        }
        let alpha: Vec<f64> = picture.rgba.as_chunks::<4>().0[..texels].iter().map(|texel| f64::from(texel[3])).collect();
        let cutout = (f64::from(picture.cutout) * 255.0).clamp(0.5, 255.0);
        let shapes = ContourBuilder::new(width, height, true).contours(&alpha, &[cutout]).ok()?;
        let size = DVec2::new(width as f64, height as f64);
        let mut triangles = vec![];
        let (mut earcut, mut corners, mut made) = (Earcut::new(), vec![], Vec::<u32>::new());
        for shape in shapes.iter().flat_map(|shapes| shapes.geometry()) {
            let outer: Vec<_> = shape.exterior().coords().map(|at| DVec2::new(at.x, at.y)).collect();
            let Some(outer) = straightened(&outer, doubt) else { continue };
            corners.clear();
            corners.extend(outer);
            let mut holes = vec![];
            for hole in shape.interiors() {
                let hole: Vec<_> = hole.coords().map(|at| DVec2::new(at.x, at.y)).collect();
                let Some(hole) = straightened(&hole, doubt) else { continue };
                holes.push(corners.len() as u32);
                corners.extend(hole);
            }
            earcut.earcut(corners.iter().map(DVec2::to_array), &holes, &mut made);
            triangles.extend(made.as_chunks::<3>().0.iter().map(|t| t.map(|at| corners[at as usize] / size)));
        }
        if triangles.is_empty() {
            return None;
        }
        let mut by_square = vec![vec![]; (SQUARES * SQUARES) as usize];
        for (number, triangle) in (0u32..).zip(&triangles) {
            for square in squares(low(triangle), high(triangle)) {
                by_square[square].push(number);
            }
        }
        Some(Self { triangles, by_square })
    }

    /// The triangles that take the place of these cards. Their vertices go behind those of `mesh`. `None` if there are more than `most`,
    /// or if one of the cards can't be cut.
    fn cut(&self, mesh: &mut TriMesh, cards: &[[u32; 3]], uv_scale: Vec2, most: usize) -> Option<Vec<[u32; 3]>> {
        let mut out = vec![];
        let mut known = FxHashMap::default();
        let mut near = vec![];
        for card in cards {
            let uv = card.map(|v| (mesh.uvs[v as usize] * uv_scale).as_dvec2());
            let area = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]);
            let (lo, hi) = (low(&uv).floor().as_ivec2(), high(&uv).ceil().as_ivec2());
            let repeats = hi.saturating_sub(lo).max(glam::IVec2::ONE);
            if !area.is_finite() || repeats.x.saturating_mul(repeats.y) > REPEATS {
                return None;
            }
            if area.abs() < 1e-14 {
                // It has one colour everywhere, and nobody gives a card that of a hole.
                out.push(*card);
                continue;
            }
            for (x, y) in (0..repeats.y).flat_map(|y| (0..repeats.x).map(move |x| (x, y))) {
                let repeat = DVec2::new(f64::from(lo.x + x), f64::from(lo.y + y));
                near.clear();
                let here = squares(low(&uv) - repeat, high(&uv) - repeat);
                near.extend(here.flat_map(|square| self.by_square[square].iter().copied()));
                near.sort_unstable();
                near.dedup();
                for number in &near {
                    let piece = clipped(self.triangles[*number as usize].map(|at| at + repeat), &uv, area.signum());
                    let corners: Vec<u32> = piece.iter().map(|at| vertex(mesh, &mut known, card, &uv, area, *at)).collect();
                    // Triangles turn as the card does. Those of the outline may turn the other way in the picture.
                    let turned = piece.len() > 2 && turn_of(&piece) * area < 0.0;
                    for at in 1..corners.len().saturating_sub(1) {
                        let [b, c] = if turned { [at + 1, at] } else { [at, at + 1] };
                        let new = [corners[0], corners[b], corners[c]];
                        if new[0] != new[1] && new[1] != new[2] && new[0] != new[2] {
                            out.push(new);
                        }
                    }
                }
                if out.len() > most {
                    return None;
                }
            }
        }
        Some(out)
    }
}

fn low(of: &[DVec2; 3]) -> DVec2 {
    of[0].min(of[1]).min(of[2])
}

fn high(of: &[DVec2; 3]) -> DVec2 {
    of[0].max(of[1]).max(of[2])
}

/// The numbers of the squares between two corners. Nothing outside the picture has one.
fn squares(lo: DVec2, hi: DVec2) -> impl Iterator<Item = usize> {
    let [lo, hi] = [lo, hi].map(|at| (at * f64::from(SQUARES)).floor().as_ivec2());
    let (from, to) = (lo.max(glam::IVec2::ZERO), hi.min(glam::IVec2::splat(SQUARES - 1)));
    (from.y..=to.y).flat_map(move |y| (from.x..=to.x).map(move |x| (y * SQUARES + x) as usize))
}

/// Twice the area, positive for one that turns like the axes.
fn turn_of(ring: &[DVec2]) -> f64 {
    (1..ring.len().saturating_sub(1)).map(|at| (ring[at] - ring[0]).perp_dot(ring[at + 1] - ring[0])).sum()
}

/// A closed line with as few corners as it can have without being further off than `doubt`, after Douglas and Peucker. `None`
/// if there is hardly anything in it.
fn straightened(ring: &[DVec2], doubt: f64) -> Option<Vec<DVec2>> {
    let ring = if ring.len() > 1 && ring.first() == ring.last() { &ring[1..] } else { ring };
    if ring.len() < 3 || turn_of(ring).abs() < SMALLEST * 2.0 {
        return None;
    }
    let at = |i: usize| ring[i % ring.len()];
    // Two corners stay in any case: the first, and the one farthest from it.
    let far = |i: &usize| ring[*i].distance_squared(ring[0]);
    let farthest = (1..ring.len()).max_by(|a, b| far(a).total_cmp(&far(b)))?;
    let mut keep = vec![false; ring.len()];
    (keep[0], keep[farthest]) = (true, true);
    let mut spans = vec![(0, farthest), (farthest, ring.len())];
    while let Some((from, to)) = spans.pop() {
        let (a, b) = (at(from), at(to));
        let along = b - a;
        let off = |i: usize| {
            let share = ((at(i) - a).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
            at(i).distance(a + along * share)
        };
        let Some(most) = (from + 1..to).max_by(|i, j| off(*i).total_cmp(&off(*j))) else { continue };
        if off(most) > doubt {
            keep[most] = true;
            spans.extend([(from, most), (most, to)]);
        }
    }
    let kept: Vec<DVec2> = ring.iter().zip(&keep).filter(|(_, keep)| **keep).map(|(at, _)| *at).collect();
    (kept.len() > 2 && turn_of(&kept).abs() >= SMALLEST * 2.0).then_some(kept)
}

/// What of a triangle lies in a card, after Sutherland and Hodgman. `turn` is the sign of the card's area.
fn clipped(triangle: [DVec2; 3], card: &[DVec2; 3], turn: f64) -> Vec<DVec2> {
    let mut piece = triangle.to_vec();
    for side in 0..3 {
        let (a, b) = (card[side], card[(side + 1) % 3]);
        // Two cards that share a side go along it in opposite directions, and have to find the same places on it.
        let (first, last) = if (a.x, a.y) <= (b.x, b.y) { (a, b) } else { (b, a) };
        let sign = if first == a { turn } else { -turn };
        let inside = |at: DVec2| (last - first).perp_dot(at - first) * sign;
        let before = std::mem::take(&mut piece);
        for (i, now) in before.iter().enumerate() {
            let next = before[(i + 1) % before.len()];
            let (here, there) = (inside(*now), inside(next));
            if here >= 0.0 {
                piece.push(*now);
            }
            if (here > 0.0 && there < 0.0) || (here < 0.0 && there > 0.0) {
                // From the same end of a line of the outline, whichever way round it is walked.
                let same_way = (now.x, now.y) <= (next.x, next.y);
                let (from, to, start, end) = if same_way { (*now, next, here, there) } else { (next, *now, there, here) };
                piece.push(from + (to - from) * (start / (start - end)));
            }
        }
        if piece.len() < 3 {
            return vec![];
        }
    }
    piece
}

/// The vertex of a card at a place of its picture. Cards that share a corner or a side share those on it too.
fn vertex(mesh: &mut TriMesh, known: &mut FxHashMap<[i64; 8], u32>, card: &[u32; 3], uv: &[DVec2; 3], area: f64, at: DVec2) -> u32 {
    let b = (at - uv[0]).perp_dot(uv[2] - uv[0]) / area;
    let c = (uv[1] - uv[0]).perp_dot(at - uv[0]) / area;
    let shares = [1.0 - b - c, b, c].map(|share| share.clamp(0.0, 1.0));
    let [i, j, k] = card.map(|v| v as usize);
    let mix = |of: &[Vec3]| (of[i].as_dvec3() * shares[0] + of[j].as_dvec3() * shares[1] + of[k].as_dvec3() * shares[2]).as_vec3();
    let position = mix(&mesh.positions);
    let normal = mix(&mesh.normals).try_normalize().unwrap_or(mesh.normals[i]);
    let place = (mesh.uvs[i].as_dvec2() * shares[0] + mesh.uvs[j].as_dvec2() * shares[1] + mesh.uvs[k].as_dvec2() * shares[2]).as_vec2();
    // Finer than the finest grid of a mesh, a sixteenth of a pixel of a large picture, and a hundredth of a normal.
    let [px, py, pz] = position.to_array().map(|at| (f64::from(at) * 65_536.0).round() as i64);
    let [nx, ny, nz] = normal.to_array().map(|at| (f64::from(at) * 100.0).round() as i64);
    let [u, v] = place.to_array().map(|at| (f64::from(at) * 65_536.0).round() as i64);
    *known.entry([px, py, pz, nx, ny, nz, u, v]).or_insert_with(|| {
        mesh.positions.push(position);
        mesh.normals.push(normal);
        mesh.uvs.push(place);
        if let Some(colors) = &mut mesh.colors {
            let of = [colors[i], colors[j], colors[k]];
            let mixed = |channel: usize| (0..3).map(|corner| f64::from(of[corner][channel]) * shares[corner]).sum::<f64>();
            colors.push(std::array::from_fn(|channel| mixed(channel).round() as u8));
        }
        mesh.positions.len() as u32 - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_mesh3d::MaterialSlot;

    const SIDE: u32 = 128;

    /// A picture of which these places, from 0 to 1, are there.
    fn painted(is_there: impl Fn(Vec2) -> bool) -> Vec<u8> {
        let at = |i: u32| Vec2::new((i % SIDE) as f32 + 0.5, (i / SIDE) as f32 + 0.5) / SIDE as f32;
        (0..SIDE * SIDE).flat_map(|i| [90, 160, 60, if is_there(at(i)) { 255 } else { 0 }]).collect()
    }

    fn picture(rgba: &[u8]) -> Picture<'_> {
        Picture { slot: 0, rgba, size: [SIDE; 2], cutout: 0.5, uv_scale: Vec2::ONE }
    }

    /// A card of 2 by 1 m, whose picture is repeated so many times along it.
    fn card(repeats: f32) -> TriMesh {
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| Vec2::new(x, y));
        TriMesh {
            positions: corners.map(|at| Vec3::new(at.x * 2.0, at.y, 0.0)).to_vec(),
            normals: vec![Vec3::Z; 4],
            uvs: corners.map(|at| at * Vec2::new(repeats, 1.0)).to_vec(),
            colors: Some(corners.map(|at| [(at.x * 200.0) as u8, 0, 0, 255]).to_vec()),
            indices: vec![[0, 1, 2], [0, 2, 3]],
            triangle_slots: vec![0, 0],
            slots: vec![MaterialSlot { name: "Leaf".into(), raster: RasterClass::Masked }, MaterialSlot::opaque("Wood")],
            ..Default::default()
        }
    }

    fn areas(mesh: &TriMesh) -> Vec<f32> {
        let side = |t: &[u32; 3]| t.map(|v| mesh.positions[v as usize]);
        mesh.indices.iter().map(side).map(|[a, b, c]| (b - a).cross(c - a).z * 0.5).collect()
    }

    #[test]
    fn a_leaf_gets_its_outline() {
        let round = painted(|at| at.distance(Vec2::splat(0.5)) < 0.4);
        let leaf = cut(&card(1.0), &[picture(&round)]).unwrap();
        leaf.validate().unwrap();
        assert_eq!(leaf.slots[0].raster, RasterClass::Outlined);
        assert_eq!(leaf.slots[1].raster, RasterClass::Opaque);
        let areas = areas(&leaf);
        assert!(areas.iter().all(|area| *area > -1e-7), "no triangle has turned round");
        let (all, wanted) = (areas.iter().sum::<f32>(), std::f32::consts::PI * 0.16 * 2.0);
        assert!((all / wanted - 1.0).abs() < 0.03, "{all} of {wanted}");
        assert!(leaf.indices.len() < 60, "{} triangles", leaf.indices.len());
        for (at, uv) in leaf.positions.iter().zip(&leaf.uvs) {
            assert!((at.x - uv.x * 2.0).abs() < 1e-4 && (at.y - uv.y).abs() < 1e-4, "the picture stays where it was");
        }
        for (at, color) in leaf.positions.iter().zip(leaf.colors.as_ref().unwrap()) {
            assert!((at.x * 100.0 - f32::from(color[0])).abs() <= 1.0);
        }
    }

    /// Every side of a triangle belongs to two of them or to the outline, also along the middle of the card, where two meet.
    #[test]
    fn nothing_gapes_where_two_cards_meet() {
        let ring = painted(|at| (0.2..0.4).contains(&at.distance(Vec2::splat(0.5))));
        let leaf = cut(&card(1.0), &[picture(&ring)]).unwrap();
        let mut sides = FxHashMap::<(u32, u32), i32>::default();
        for [a, b, c] in &leaf.indices {
            for (from, to) in [(a, b), (b, c), (c, a)] {
                *sides.entry((*from.min(to), *from.max(to))).or_default() += if from < to { 1 } else { -1 };
            }
        }
        // The middle of the card goes from one corner to the other.
        let on_middle = |v: u32| (leaf.uvs[v as usize].x - leaf.uvs[v as usize].y).abs() < 1e-4;
        let open = sides.iter().filter(|((a, b), turns)| **turns != 0 && on_middle(*a) && on_middle(*b)).count();
        assert_eq!(open, 0);
        let (all, wanted) = (areas(&leaf).iter().sum::<f32>(), std::f32::consts::PI * (0.16 - 0.04) * 2.0);
        assert!((all / wanted - 1.0).abs() < 0.05, "{all} of {wanted}, with its hole");
    }

    #[test]
    fn a_picture_may_repeat() {
        let half = painted(|at| (0.25..0.75).contains(&at.x));
        let leaf = cut(&card(3.0), &[picture(&half)]).unwrap();
        let all = areas(&leaf).iter().sum::<f32>();
        assert!((all - 1.0).abs() < 0.02, "{all} of 1");
        let mut many = card(3.0);
        many.uvs.iter_mut().for_each(|uv| uv.x *= 10.0);
        assert!(cut(&many, &[picture(&half)]).is_none(), "too many repeats stay a card");
    }

    #[test]
    fn what_would_need_too_many_triangles_stays_a_card() {
        let dots = painted(|at| (at * 16.0).fract().distance(Vec2::splat(0.5)) < 0.35);
        let mut many = card(1.0);
        many.indices = many.indices.repeat(200);
        many.triangle_slots = many.triangle_slots.repeat(200);
        assert!(cut(&many, &[picture(&dots)]).is_none());
        assert!(cut(&card(1.0), &[]).is_none());
        assert!(cut(&card(1.0), &[picture(&painted(|_| false))]).is_none(), "a picture of nothing");
        assert!(cut(&card(1.0), &[picture(&[0; 8])]).is_none(), "a picture that isn't whole");
    }
}
