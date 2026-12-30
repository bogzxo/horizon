//! Finds lost support in a closed shell after a region cut. It runs on the repaired solid, before the cutter hides the
//! temporary faces of an imported sheet.

use std::collections::{BTreeSet, HashMap};

use glam::{IVec3, Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh, primitives};
use horizon_mesh3d::convex::Volume;

use super::cells::Faces;
use super::region::{LEAST, bounds};
use super::repair::{self, Face};
use super::volume;
use crate::csg::{Carving, GRID};

const FLOOR_SLOP: f32 = 0.001;
const NEAR_CUT: f32 = 0.5;
const SUPPORT_SHARE: f32 = 1.0 / 3.0;
const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
const DIRECTIONS: [Vec2; 4] = [Vec2::X, Vec2::Y, Vec2::splat(DIAGONAL), Vec2::new(DIAGONAL, -DIAGONAL)];

#[derive(Clone, Copy)]
pub(super) struct Base {
    pub up: Vec3,
    pub height: f32,
}

impl Base {
    fn touches(self, point: Vec3) -> bool { point.dot(self.up) <= self.height + FLOOR_SLOP }
}

pub(super) struct Shell {
    triangles: Vec<u32>,
    low: Vec3,
    high: Vec3,
    volume: f64,
    grounded: bool,
}

impl Shell {
    fn new(faces: Vec<Face>, positions: &[Vec3], base: Base) -> Self {
        let points = |face: &Face| face.places.map(|at| positions[at as usize]);
        let mut volume = Volume::from(points(&faces[0])[0].as_dvec3());
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let mut grounded = false;
        for face in &faces {
            let points = points(face);
            volume.add(points.map(|point| point.as_dvec3()));
            low = low.min(points[0]).min(points[1]).min(points[2]);
            high = high.max(points[0]).max(points[1]).max(points[2]);
            grounded |= points.into_iter().any(|point| base.touches(point));
        }
        Self { triangles: faces.into_iter().map(|face| face.from).collect(), low, high, volume: volume.finish().0, grounded }
    }

    fn contains(&self, shell: &Self) -> bool {
        self.low.cmplt(shell.low).all() && self.high.cmpgt(shell.high).all()
    }
}

fn solids(mesh: &TriMesh, base: Base) -> Result<Vec<Shell>, ()> {
    let (positions, faces) = repair::weld(mesh, GRID * 2.0);
    let shells = repair::shells(faces);
    if shells.iter().any(|shell| !repair::open(shell).is_empty()) {
        return Err(());
    }
    let (mut solids, voids): (Vec<Shell>, Vec<Shell>) = shells
        .into_iter()
        .map(|faces| Shell::new(faces, &positions, base))
        .partition(|shell| shell.volume > 0.0);
    for cavity in voids {
        // An inner wall has negative signed volume and belongs with its outer wall.
        let solid = solids.iter_mut().filter(|solid| solid.contains(&cavity)).min_by(|a, b| a.volume.total_cmp(&b.volume)).ok_or(())?;
        solid.triangles.extend(cavity.triangles);
        solid.volume += cavity.volume;
    }
    Ok(solids)
}

/// A part still touching the old base stays. If none does, use the largest part as the anchor. This also lets a cut work
/// on a wall or trim high above the scene's ground. Originally separate shells are examined independently by the caller.
pub(super) fn detached(mesh: &TriMesh, base: Base) -> Result<Option<(Vec<u32>, Vec<Shell>)>, ()> {
    let solids = solids(mesh, base)?;
    if solids.len() < 2 {
        return Ok(None);
    }
    let grounded = |shell: &Shell| shell.grounded;
    let anchor = (!solids.iter().any(grounded))
        .then(|| solids.iter().enumerate().max_by(|(_, a), (_, b)| a.volume.total_cmp(&b.volume)).map(|(at, _)| at))
        .flatten();
    let (mut kept, mut loose) = (Vec::new(), Vec::new());
    for (at, shell) in solids.into_iter().enumerate() {
        if grounded(&shell) || anchor == Some(at) {
            kept.extend(shell.triangles);
        } else {
            loose.push(shell);
        }
    }
    kept.sort_unstable();
    Ok((!loose.is_empty()).then_some((kept, loose)))
}

impl Shell {
    pub(super) fn distance_to(&self, low: Vec3, high: Vec3) -> f32 {
        (self.low - high).max(low - self.high).max(Vec3::ZERO).length_squared()
    }

    pub(super) fn into_part(mut self) -> (Vec<u32>, f32) {
        self.triangles.sort_unstable();
        (self.triangles, self.volume as f32)
    }
}

pub(super) struct Neck {
    pub axis: usize,
    pub at: f32,
    relative_width: f32,
    limit: f32,
    direction: Vec2,
    local: [Vec3; 2],
}

impl Neck {
    /// Checks every contact of this lobe in the exact section, including contacts outside the region.
    fn gives_way(&self, mesh: &TriMesh, look: &MaterialSlot, clip: [Vec3; 2], holds_from_above: bool) -> bool {
        let (u, v) = ((self.axis + 1) % 3, (self.axis + 2) % 3);
        let on_plane = |point: Vec3| (point[self.axis] - self.at).abs() <= 2.0 / GRID as f32;
        let section = mesh.positions.iter().copied().filter(|point| on_plane(*point));
        let [low, high] = self.local;
        if section.clone().any(|point| point.cmplt(low).any() || point.cmpgt(high).any()) {
            return false;
        }
        let contact = projected_width(section, u, v, self.direction);
        if !contact.is_finite() {
            return false;
        }
        let (mut contact_area, mut contacts, mut projection, mut met_the_cut) = (0.0, Vec3::ZERO, Vec3::ZERO, false);
        let plane_slop = 2.0 / GRID as f32;
        for (corners, slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
            let [a, b, c] = corners.map(|corner| mesh.positions[corner as usize]);
            let double_area = (b - a).cross(c - a).abs();
            projection += double_area;
            let clip_face = (0..3).find(|&axis| {
                clip.iter().any(|edge| [a, b, c].into_iter().all(|point| (point[axis] - edge[axis]).abs() <= plane_slop))
            });
            if let Some(axis) = clip_face {
                contacts[axis] += double_area[axis] * 0.5;
            } else if mesh.slots.get(usize::from(*slot)) == Some(look) {
                met_the_cut = true;
            }
            if [a, b, c].into_iter().all(on_plane) {
                contact_area += double_area[self.axis] * 0.5;
            }
        }
        if contact_area <= 0.0 || !met_the_cut {
            return false;
        }
        let narrow = contact < self.limit
            && projected_width(mesh.positions.iter().copied(), u, v, self.direction) >= self.limit.max(contact * 1.25);
        // Compare each clip face to the solid's projection in that same direction. The two sides of the
        // solid each contribute the same projected area on an axis, and `projection` counts double areas.
        let face_areas = (projection * 0.25).max(Vec3::splat(f32::EPSILON));
        let weak = (contacts / face_areas).element_sum() < SUPPORT_SHARE;
        let one_connection = contacts.element_sum() <= contact_area * 1.05;
        weak || one_connection && (narrow || holds_from_above)
    }
}

fn projected_width(points: impl Iterator<Item = Vec3>, u: usize, v: usize, direction: Vec2) -> f32 {
    let (low, high) = points.map(|p| direction.dot(Vec2::new(p[u], p[v])))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)));
    high - low
}

/// Widths along four directions in each plane. A face only contributes to the planes that cross it.
fn sections(mesh: &TriMesh, axis: usize, depths: &[f32], window: Option<[Vec3; 2]>) -> Vec<Option<[f32; 4]>> {
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut planes: Vec<_> = depths.iter().copied().enumerate().collect();
    planes.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut widths = vec![([f32::INFINITY; 4], [f32::NEG_INFINITY; 4]); depths.len()];
    for corners in &mesh.indices {
        let [a, b, c] = corners.map(|corner| mesh.positions[corner as usize]);
        let low = a[axis].min(b[axis]).min(c[axis]);
        let high = a[axis].max(b[axis]).max(c[axis]);
        let first = planes.partition_point(|(_, plane)| *plane <= low);
        for &(number, at) in planes[first..].iter().take_while(|(_, plane)| *plane <= high) {
            let mut crossed = [(a, b), (b, c), (c, a)].into_iter()
                .filter(|(a, b)| (a[axis] < at) != (b[axis] < at))
                .map(|(a, b)| a.lerp(b, (at - a[axis]) / (b[axis] - a[axis])));
            let Some((a, b)) = crossed.next().zip(crossed.next()) else { continue };
            let segment = [a, b];
            let clipped = match window {
                Some(window) => clip_segment(segment, window, [u, v]),
                None => Some(segment),
            };
            let (low, high) = &mut widths[number];
            for p in clipped.into_iter().flatten() {
                let p = Vec2::new(p[u], p[v]);
                for (index, direction) in DIRECTIONS.into_iter().enumerate() {
                    let along = p.dot(direction);
                    low[index] = low[index].min(along);
                    high[index] = high[index].max(along);
                }
            }
        }
    }
    widths.into_iter().map(|(low, high)| low[0].is_finite().then(|| std::array::from_fn(|at| high[at] - low[at]))).collect()
}

fn clip_segment([a, b]: [Vec3; 2], [low, high]: [Vec3; 2], axes: [usize; 2]) -> Option<[Vec3; 2]> {
    let (mut first, mut last) = (0.0f32, 1.0f32);
    for axis in axes {
        let along = b[axis] - a[axis];
        if along.abs() < 1e-7 {
            if a[axis] < low[axis] || a[axis] > high[axis] {
                return None;
            }
        } else {
            let (from, to) = ((low[axis] - a[axis]) / along, (high[axis] - a[axis]) / along);
            first = first.max(from.min(to));
            last = last.min(from.max(to));
        }
    }
    (first <= last).then(|| [a.lerp(b, first), a.lerp(b, last)])
}

/// Probe around the cut only. A neck is a section narrowed by the cut and wider again on either side. The caller uses
/// the exact solid at the chosen section to close the break and measure the piece that comes off.
pub(super) fn necks(original: &TriMesh, rest: &TriMesh, low: Vec3, high: Vec3, width: f32) -> Vec<Neck> {
    if width <= 0.0 {
        return Vec::new();
    }
    let mut cuts = Vec::new();
    let local = [low - Vec3::splat(NEAR_CUT), high + Vec3::splat(NEAR_CUT)];
    let window = Some([low - Vec3::splat(width), high + Vec3::splat(width)]);
    for axis in 0..3 {
        let count = ((high[axis] - low[axis]) / (width * 0.25)).ceil().clamp(1.0, 64.0) as usize;
        let depths: Vec<_> = (0..count).map(|step| {
            let along = (step as f32 + 0.5) / count as f32;
            low[axis] + (high[axis] - low[axis]) * along
        }).collect();
        let now = sections(rest, axis, &depths, window);
        let before = sections(original, axis, &depths, window);
        let narrows = |before: f32, now: f32| before >= width && now < before * 0.75;
        let narrower: Vec<_> = depths.into_iter().zip(before.into_iter().zip(now)).filter_map(|(at, (before, now))| {
            let (before, now) = (before?, now?);
            (0..4).any(|i| narrows(before[i], now[i])).then_some((at, before, now))
        }).collect();
        if narrower.is_empty() {
            continue;
        }
        let flanks: Vec<_> = narrower.iter().flat_map(|(at, ..)| {
            [-1.0, 1.0].into_iter().flat_map(move |side| [0.5, 1.0, 2.0].map(|step| at + side * step * width))
        }).collect();
        let flanks = sections(rest, axis, &flanks, window);
        let widest = |side: &[Option<[f32; 4]>]| {
            side.iter().flatten().fold([0.0f32; 4], |prev, spans| std::array::from_fn(|i| prev[i].max(spans[i])))
        };
        for ((at, before, now), spans) in narrower.into_iter().zip(flanks.chunks_exact(6)) {
            let (left, right) = (widest(&spans[..3]), widest(&spans[3..]));
            if let Some(direction) = (0..4)
                .filter(|&i| narrows(before[i], now[i]) && left[i].min(right[i]) >= width.max(now[i] * 1.25))
                .min_by(|&i, &j| (now[i] / before[i]).total_cmp(&(now[j] / before[j])))
            {
                cuts.push(Neck { axis, at, relative_width: now[direction] / before[direction], limit: width, direction: DIRECTIONS[direction], local });
            }
        }
    }
    cuts.sort_by(|a, b| a.relative_width.total_cmp(&b.relative_width));
    cuts
}

/// Tests the chosen section on the closed solid. Keep the base, or the larger part if this shell is above the base.
pub(super) fn part_at_neck(
    mesh: &TriMesh, numbers: &[u32], look: &MaterialSlot, neck: &Neck, base: Base,
) -> Result<Option<((TriMesh, Vec<u32>), TriMesh, f32)>, ()> {
    let [low, high] = bounds(mesh.positions.iter().copied());
    if !(low[neck.axis] < neck.at && neck.at < high[neck.axis]) {
        return Ok(None);
    }
    let margin = Vec3::splat(0.01);
    let before = volume(mesh.positions.iter().map(|point| point.as_dvec3()), &mesh.indices).0;
    for (bounded, keep_high) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut from, mut to) = (low - margin, high + margin);
        if bounded {
            from = from.max(neck.local[0]);
            to = to.min(neck.local[1]);
        }
        if keep_high {
            to[neck.axis] = neck.at;
        } else {
            from[neck.axis] = neck.at;
        }
        let body = clip_box(from, to, look);
        let mut trial = Carving::new(mesh, numbers).map_err(|_| ())?;
        let Some(side) = trial.take(&body, true).map_err(|_| ())? else { continue };
        let parts = solids(&side, base)?;
        let split = parts.len() > 1;
        for (triangles, amount) in parts.into_iter().map(Shell::into_part) {
            let loose = super::part_of(&side, triangles.into_iter());
            let upward = base.up[neck.axis] * if keep_high { 1.0 } else { -1.0 };
            let holds_from_above = upward > 0.9;
            if amount <= LEAST || loose.positions.iter().any(|point| base.touches(*point))
                || !neck.gives_way(&loose, look, [from, to], holds_from_above)
            {
                continue;
            }
            let rest = if split || bounded {
                let mut single = Carving::new(mesh, numbers).map_err(|_| ())?;
                single.take(&loose, false).map_err(|_| ())?;
                single.finish().map_err(|_| ())?.ok_or(())?
            } else {
                trial.finish().map_err(|_| ())?.ok_or(())?
            };
            let rests_on_base = rest.0.positions.iter().any(|point| base.touches(*point));
            if !rests_on_base && f64::from(amount) * 2.0 >= before {
                continue;
            }
            let kept_volume = volume(rest.0.positions.iter().map(|point| point.as_dvec3()), &rest.0.indices).0;
            if (kept_volume + f64::from(amount) - before).abs() <= before * 0.002 {
                return Ok(Some((rest, loose, amount)));
            }
            return Err(());
        }
    }
    Ok(None)
}

fn clip_box(from: Vec3, to: Vec3, look: &MaterialSlot) -> TriMesh {
    let mut mesh = primitives::cuboid(to - from);
    mesh.slots[0] = look.clone();
    for ((point, normal), uv) in mesh.positions.iter_mut().zip(&mesh.normals).zip(&mut mesh.uvs) {
        *point += (from + to) * 0.5;
        let across = if normal.y.abs() > 0.5 { Vec3::X } else { Vec3::Y.cross(*normal) };
        *uv = Vec2::new(across.dot(*point), -normal.cross(across).dot(*point));
    }
    mesh
}

/// With no plane across a remnant, look at small cells beside the broken face. A cell can fall if most of the original
/// solid around it went away in the cut. Test all cells against the same solid so the effect can't spread along a wall.
pub(super) fn cut_exposed(
    original: &TriMesh, rest: &TriMesh, numbers: &[u32], [low, high]: [Vec3; 2], look: &MaterialSlot, width: f32, base: Base, wants: bool,
    previous: &mut Option<Carving>,
) -> Result<Option<((TriMesh, Vec<u32>), Vec<TriMesh>, f32, bool)>, ()> {
    if width <= 0.0 {
        return Ok(None);
    }
    let from = low - Vec3::splat(NEAR_CUT.min(width));
    let to = high + Vec3::splat(NEAR_CUT.min(width));
    let wanted_cell = (width * 0.5).clamp(0.035, 0.25);
    let count = ((to - from) / wanted_cell).ceil().as_ivec3().clamp(IVec3::ONE, IVec3::splat(48));
    let cell = (to - from) / count.as_vec3();
    let mesh_of = |mesh: &TriMesh| Faces::new(mesh.positions.iter().map(|point| point.as_dvec3()).collect(), mesh.indices.clone());
    let original_points = mesh_of(original);
    let kept_points = mesh_of(rest);
    let where_is = |index: IVec3| from + (index.as_vec3() + Vec3::splat(0.5)) * cell;
    let mut sample = HashMap::new();
    let mut occupied = |index| *sample.entry(index).or_insert_with(|| {
        let at = where_is(index).as_dvec3();
        let was = original_points.contains(at);
        (was, was && kept_points.contains(at))
    });
    let mut loose = BTreeSet::new();
    let foot = base.up.signum() * cell * 0.5;
    for z in 0..count.z {
        for y in 0..count.y {
            for x in 0..count.x {
                let at = IVec3::new(x, y, z);
                if base.touches(where_is(at) - foot) || occupied(at) != (true, true) {
                    continue;
                }
                let mut beside = [IVec3::X, IVec3::Y, IVec3::Z].into_iter().flat_map(|axis| [axis, -axis]);
                if !beside.any(|step| occupied(at + step) == (true, false)) {
                    continue;
                }
                let mut before = 0;
                let mut lost = 0;
                for dz in -1..=1 {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let (was, still) = occupied(at + IVec3::new(dx, dy, dz));
                            before += u32::from(was);
                            lost += u32::from(was && !still);
                        }
                    }
                }
                if lost >= 3 && lost * 2 > before - 1 {
                    loose.insert(at.to_array());
                }
            }
        }
    }
    if loose.is_empty() {
        return Ok(None);
    }
    // Keep the snapped mesh as the source of separate pieces. If nothing is kept from the break, the same solid can
    // go through the next subtraction without being exported and rebuilt.
    let mut carving = match if wants { None } else { previous.take() } {
        Some(carving) => carving,
        None => Carving::new(rest, numbers).map_err(|_| ())?,
    };
    let mut dropped = Vec::new();
    let mut removed = 0.0;
    // Neighbouring cells on a course can be cut together.
    while let Some([x, y, z]) = loose.pop_first() {
        let mut end = x + 1;
        while loose.remove(&[end, y, z]) {
            end += 1;
        }
        let low = from + IVec3::new(x, y, z).as_vec3() * cell;
        let high = from + IVec3::new(end, y + 1, z + 1).as_vec3() * cell;
        let probe = clip_box(low, high, look);
        if let Some(piece) = carving.take(&probe, wants).map_err(|_| ())? {
            removed += volume(piece.positions.iter().map(|point| point.as_dvec3()), &piece.indices).0;
            dropped.push(piece);
        }
    }
    let remainder = carving.finish().map_err(|_| ())?.ok_or(())?;
    let before = volume(rest.positions.iter().map(|point| point.as_dvec3()), &rest.indices).0;
    let after = volume(remainder.0.positions.iter().map(|point| point.as_dvec3()), &remainder.0.indices).0;
    if !wants {
        removed = before - after;
    } else if (before - after - removed).abs() > before * 0.002 {
        return Err(());
    }
    if removed <= f64::from(LEAST) {
        return Ok(None);
    }
    let one_shell = carving.one_shell();
    *previous = (!wants).then_some(carving);
    Ok(Some((remainder, dropped, removed as f32, one_shell)))
}
