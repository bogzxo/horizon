//! Takes a part out of a model: a corner of a wall, a hole, the top of a column. Only what lies in a region is worked out. Every
//! triangle that no region reaches stays as it is to the last bit, with its corners, texture and material, unless the cut
//! removes its support.
//!
//! A model consists of shells, such as a wall, a frame and a pane. Each is cut by itself, so one that can't be cut doesn't keep the
//! others from it. Shells that aren't closed are closed for the calculation, and of what closes them only that is kept which can be
//! seen in the break.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::{Affine3A, DQuat, DVec3, Mat3A, Quat, Vec2, Vec3};
use horizon_mesh3d::{MaterialSlot, TriMesh};

use super::repair::{self, Corner, Face, NEW};
use super::masonry::Courses;
use super::rough::noise;
use super::{Cutting, INTERIOR, Masonry, Pattern, Piece, Pieces, PiecesError, Run, cut_closed, each, serial, support, volume};
use crate::csg::{Carving, CsgError, GRID, snapped};

/// Corners of a region's surface along the shorter half of it, and the most and the least metres between two of them.
const FINE: f64 = 10.0;
const STEPS: [f64; 2] = [0.004, 0.15];
/// No side of a region is divided into more parts.
const MOST: i64 = 64;
/// How far the surface goes in and out at a jaggedness of 1, as a share of the shorter half.
const JAGGED: f64 = 0.35;
/// Where a surface can't be cut, one with other bumps often can.
const TRIES: u32 = 3;
/// Cubic metres that a part needs to become rubble.
pub(super) const LEAST: f32 = 1e-6;

/// Minimum width of a connection left by an authored cut, in metres.
pub const DEFAULT_SUPPORT_WIDTH: f32 = 0.25;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum RegionShape {
    #[default]
    Sphere,
    Box,
    /// Along `points`, as wide as `size.x`.
    Stroke,
}

/// What becomes of the part in a region.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Removed {
    #[default]
    Vanish,
    /// It breaks into about so many pieces, for physics to let them fall.
    Rubble { pieces: u32 },
    /// It stays in one piece somewhere else, as the leaning part of a column does. From its place in the model to the new one.
    Moved(Affine3A),
}

/// A part of a model that breaks.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Region {
    pub shape: RegionShape,
    /// In the model's space.
    pub center: Vec3,
    /// Metres from one side to the other.
    pub size: Vec3,
    pub rotation: Quat,
    /// Of a stroke, in the model's space.
    pub points: Vec<Vec3>,
    /// From 0 for a smooth surface to 1.
    pub jaggedness: f32,
    /// Another number gives another surface and other pieces.
    pub seed: u32,
    pub removed: Removed,
    /// Name of the material slot that the faces of the break get.
    pub slot: String,
    /// Drop newly unsupported remnants. This is the minimum neck width at the cut in metres. A wider connection can still
    /// give way if it carries too much of the remnant. Zero checks separation alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_width: Option<f32>,
    /// A joint grid in metres. When omitted, the cut keeps the usual rough fracture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masonry: Option<Masonry>,
}

impl Default for Region {
    fn default() -> Self {
        Self {
            shape: RegionShape::Sphere,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            rotation: Quat::IDENTITY,
            points: vec![],
            jaggedness: 0.5,
            seed: 0,
            removed: Removed::Vanish,
            slot: INTERIOR.into(),
            support_width: None,
            masonry: None,
        }
    }
}

/// Why a region requested masonry courses but fell back to the rough fracture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MasonrySkipped {
    /// Strokes cannot follow a brick course grid.
    Stroke,
    /// The region or its entity is tilted away from gravity.
    Tilted,
    /// Brick dimensions lie outside `0.025..=0.6` m or the origin is not finite.
    UnitRange,
    /// The region spans more than 64 courses or 150,000 brick grid cells.
    GridTooLarge,
}

impl std::fmt::Display for MasonrySkipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stroke => write!(f, "Follow Bricks requires a Sphere or Box region; used rough fracture."),
            Self::Tilted => write!(f, "Follow Bricks requires an upright region aligned with gravity; used rough fracture."),
            Self::UnitRange => write!(
                f,
                "Follow Bricks requires brick dimensions between {} and {} m; used rough fracture.",
                super::MASONRY_MIN,
                super::MASONRY_MAX
            ),
            Self::GridTooLarge => write!(f, "Follow Bricks exceeds the grid size limit for this cut region; used rough fracture."),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carved {
    /// The model without what was taken out, and with what was moved. Its slots are those of the model and then those of the breaks.
    pub rest: TriMesh,
    /// What falls down, with the slots of `rest`.
    pub rubble: Vec<Piece>,
    /// Cubic metres that each region took. Where two of them overlap the first has it.
    pub taken: Vec<f32>,
    /// Shells that a region reaches and that couldn't be cut, so they are still whole.
    pub whole: usize,
    /// Shells left in place because some part of the support check couldn't be completed.
    pub unchecked_support: usize,
    /// Regions where masonry was requested but fell back to the rough fracture, with the reason.
    pub masonry_skipped: Vec<(usize, MasonrySkipped)>,
}

/// Takes the regions out of a model that stands in the world at `scale`. `repair` is the thickness in metres that sheets get.
/// Without it a model has to be closed where it is cut. The result doesn't depend on how `run` shares out the work.
pub fn carve(mesh: &TriMesh, regions: &[Region], repair: Option<f32>, scale: Vec3, run: &Run) -> Result<Carved, PiecesError> {
    carve_upright(mesh, regions, repair, scale, Vec3::Y, run)
}

/// The same cut with an explicit direction opposite gravity in the scaled model's space.
pub fn carve_upright(mesh: &TriMesh, regions: &[Region], repair: Option<f32>, scale: Vec3, up: Vec3, run: &Run) -> Result<Carved, PiecesError> {
    if mesh.rig.is_some() || !mesh.influences.is_empty() {
        return Err(PiecesError::Bones);
    }
    let scale = scale.abs();
    if !(scale.is_finite() && scale.min_element() > 0.0) || mesh.is_empty() || mesh.validate().is_err() {
        return Err(PiecesError::Flat);
    }
    let mut slots = mesh.slots.clone();
    let slot_of: Vec<u8> = regions
        .iter()
        .map(|region| {
            let slot = MaterialSlot::opaque(region.slot.clone());
            let first = mesh.slots.len();
            let at = slots[first..].iter().position(|known| *known == slot).unwrap_or_else(|| {
                slots.push(slot);
                slots.len() - 1 - first
            });
            (first + at).min(255) as u8
        })
        .collect();
    // The cracks of the rubble have one more while it is cut.
    if slots.len() >= 256 {
        return Err(PiecesError::TooManySlots(mesh.slots.len()));
    }
    let up = up.normalize_or(Vec3::Y);
    let mut masonry_skipped = Vec::new();
    let courses: Vec<_> = regions
        .iter()
        .enumerate()
        .map(|(at, region)| {
            let masonry = region.masonry?;
            if region.shape == RegionShape::Stroke {
                masonry_skipped.push((at, MasonrySkipped::Stroke));
                return None;
            }
            if (region.rotation * Vec3::Y).dot(up) <= 0.9999 {
                masonry_skipped.push((at, MasonrySkipped::Tilted));
                return None;
            }
            let Some(courses) = Courses::new(masonry, scale, region.rotation * Vec3::X, up) else {
                masonry_skipped.push((at, MasonrySkipped::UnitRange));
                return None;
            };
            if !courses.fits((region.center * scale).as_dvec3(), (region.size.abs() * 0.5).as_dvec3()) {
                masonry_skipped.push((at, MasonrySkipped::GridTooLarge));
                return None;
            }
            Some(courses)
        })
        .collect();
    let places = regions.iter().zip(&slot_of).zip(&courses).enumerate();
    let bodies: Vec<Body> = places.flat_map(|(at, ((region, slot), courses))| bodies(at, region, *slot, slots.len(), scale, *courses)).collect();

    let (groups, lone) = groups(mesh, &bodies, scale);
    let (groups, bodies) = (Arc::new(groups), Arc::new(bodies));
    let how = (repair.map(|thick| if thick.is_finite() { thick.max(1e-3) } else { 0.02 }), slots.len(), mesh.colors.is_some());
    let wants: Vec<bool> = regions.iter().map(|region| region.removed != Removed::Vanish).collect();
    let support_widths: Vec<Option<f32>> = regions
        .iter()
        .map(|region| match region.removed {
            Removed::Moved(_) => None,
            _ => region.support_width.filter(|width| width.is_finite()).map(|width| width.clamp(0.0, 10.0)),
        })
        .collect();
    let base = support::Base { up, height: mesh.positions.iter().map(|point| (*point * scale).dot(up)).fold(f32::INFINITY, f32::min) };
    let done = each(run, groups.len(), {
        let (groups, bodies) = (groups.clone(), bodies.clone());
        move |at| groups[at].carve(&bodies, &wants, &support_widths, base, how)
    })?;

    let mut keeps = vec![true; mesh.indices.len()];
    // What the calculation can't use, such as a triangle that is there twice, goes along with what is around it.
    for triangle in lone {
        let corners = mesh.indices[triangle as usize].map(|corner| mesh.positions[corner as usize] * scale);
        keeps[triangle as usize] = !bodies.iter().any(|body| body.reaches(bounds(corners.into_iter())));
    }
    let (mut whole, mut unchecked_support, mut why, mut parts, mut taken) = (0, 0, None, Vec::new(), vec![0.0; regions.len()]);
    let mut inside: Vec<(usize, TriMesh, f32)> = Vec::new();
    for (group, done) in groups.iter().zip(done) {
        match done {
            Ok(Some(done)) => {
                unchecked_support += usize::from(done.unchecked_support);
                group.faces.iter().for_each(|face| keeps[face.from as usize] = false);
                done.kept.iter().for_each(|triangle| keeps[*triangle as usize] = true);
                parts.push(done.new);
                for (region, mesh) in done.inside {
                    let volume = volume(mesh.positions.iter().map(|p| p.as_dvec3()), &mesh.indices).0 as f32;
                    inside.push((region, mesh, volume));
                }
                taken.iter_mut().zip(done.taken).for_each(|(sum, part)| *sum += part);
            }
            Ok(None) => {}
            Err(error) => {
                whole += 1;
                why = why.or(Some(error));
            }
        }
    }
    if let Some(error) = why.filter(|_| whole == groups.len()) {
        return Err(error);
    }

    let mut rest = Rest::new(mesh, slots, &keeps, scale);
    parts.iter().flatten().for_each(|new| rest.add(new, &Affine3A::IDENTITY));
    let mut falls = Vec::new();
    for (region, part, volume) in inside {
        match regions[region].removed {
            Removed::Moved(to) => triangles(&part).for_each(|new| rest.add(&new, &to)),
            Removed::Rubble { pieces } if volume > LEAST => falls.push((region, part, volume, pieces)),
            _ => {}
        }
    }
    // Each part gets as many pieces as it has of the volume.
    let whole_of = |region: usize| falls.iter().filter(|(of, ..)| *of == region).map(|(.., volume, _)| volume).sum::<f32>();
    let cuttings: Vec<Cutting> = falls
        .iter()
        .map(|(region, _, volume, pieces)| {
            let pieces = (*pieces as f32 * volume / whole_of(*region)).round() as u32;
            Cutting { pieces, seed: regions[*region].seed, pattern: Pattern::Lumps, ..Cutting::default() }
        })
        .collect();
    let of: Vec<u8> = falls.iter().map(|(region, ..)| slot_of[*region]).collect();
    let mortar: Vec<_> = falls.iter().map(|(region, ..)| courses[*region]).collect();
    let falls: Vec<TriMesh> = falls.into_iter().map(|(_, part, ..)| part).collect();
    let broken = match falls.as_slice() {
        [part] => vec![split_rubble(part, &cuttings[0], mortar[0], run)],
        _ => {
            let mortar = mortar.clone();
            each(run, falls.len(), move |at| split_rubble(&falls[at], &cuttings[at], mortar[at], &serial))?
        }
    };
    let mut rubble = Vec::new();
    let mut masonry_error = None;
    let mut masonry_parts = 0usize;
    let mut masonry_broken = 0usize;
    for ((pieces, slot), masonry) in broken.into_iter().zip(of).zip(mortar) {
        if matches!(pieces, Err(PiecesError::Cancelled)) {
            return Err(PiecesError::Cancelled);
        }
        if matches!(pieces, Err(PiecesError::TooManyBricks { .. })) {
            return Err(pieces.unwrap_err());
        }
        if masonry.is_some() {
            masonry_parts += 1;
        }
        // A splinter that can't be cut isn't missed; fail masonry only if none of its parts could be broken.
        let Ok(mut pieces) = pieces else {
            if masonry.is_some() {
                masonry_error = masonry_error.or_else(|| pieces.err());
            }
            continue;
        };
        if masonry.is_some() && !pieces.pieces.is_empty() {
            masonry_broken += 1;
        }
        pieces.stretch(scale.recip());
        rubble.extend(pieces.pieces.into_iter().map(|mut piece| {
            let cracks = piece.mesh.slots.len() as u8 - 1;
            piece.mesh.triangle_slots.iter_mut().filter(|of| **of == cracks).for_each(|of| *of = slot);
            piece.mesh.slots.clone_from(&rest.mesh.slots);
            piece
        }));
    }
    if masonry_parts > 0 && masonry_broken == 0
        && let Some(error) = masonry_error
    {
        return Err(error);
    }
    Ok(Carved { rest: rest.mesh, rubble, taken, whole, unchecked_support, masonry_skipped })
}

fn split_rubble(part: &TriMesh, cutting: &Cutting, masonry: Option<Courses>, run: &Run) -> Result<Pieces, PiecesError> {
    if let Some(masonry) = masonry {
        masonry.break_out(part, cutting.pieces, cutting.seed, run).map(|pieces| Pieces { pieces, ..Pieces::default() })
    } else {
        cut_closed(part, cutting, Vec3::ONE, run)
    }
}

pub(super) fn bounds(points: impl Iterator<Item = Vec3>) -> [Vec3; 2] {
    points.fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[low, high], p| [low.min(p), high.max(p)])
}

/// Names that no two slots share, so that they keep their numbers.
fn numbered(count: usize) -> Vec<MaterialSlot> {
    (0..count).map(|at| MaterialSlot::opaque(format!("\u{0}{at}"))).collect()
}

/// A closed mesh to take away, at real size. A stroke has one for each two of its points.
struct Body {
    region: usize,
    tries: Vec<TriMesh>,
    low: Vec3,
    high: Vec3,
}

impl Body {
    fn reaches(&self, [low, high]: [Vec3; 2]) -> bool {
        let near = Vec3::splat(4.0 / GRID as f32);
        (self.low - near).cmple(high).all() && (self.high + near).cmpge(low).all()
    }
}

/// How the surface of a region runs. Around its middle, or around the line of a stroke, each way out meets it once, and bumps go
/// along that way. So it never goes through itself.
enum Form {
    Sphere(DVec3),
    Box(DVec3),
    /// Metres from the middle to the ends of the line, along z, and the radius.
    Line(f64, f64),
}

impl Form {
    /// Half the size of the box around it.
    fn half(&self) -> DVec3 {
        match self {
            Self::Sphere(half) | Self::Box(half) => *half,
            Self::Line(far, radius) => DVec3::new(*radius, *radius, far + radius),
        }
    }

    /// For a point on that box the one on the surface, and the way out.
    fn at(&self, on: DVec3) -> [DVec3; 2] {
        match self {
            Self::Sphere(half) => {
                let to = (on / *half).normalize() * *half;
                [to, to.normalize()]
            }
            Self::Box(_) => [on, on.normalize()],
            Self::Line(far, radius) => {
                let core = DVec3::Z * on.z.clamp(-far, *far);
                let out = (on - core).normalize();
                [core + out * *radius, out]
            }
        }
    }
}

fn bodies(at: usize, region: &Region, slot: u8, slots: usize, scale: Vec3, courses: Option<Courses>) -> Vec<Body> {
    let size = region.size.abs().as_dvec3() * 0.5;
    let turned = region.rotation.as_dquat();
    let real = |p: Vec3| (p * scale).as_dvec3();
    let forms: Vec<(Form, DVec3, DQuat)> = match region.shape {
        RegionShape::Sphere => vec![(Form::Sphere(size), real(region.center), turned)],
        RegionShape::Box => vec![(Form::Box(size), real(region.center), turned)],
        RegionShape::Stroke => {
            let mut points: Vec<DVec3> = region.points.iter().map(|p| real(*p)).collect();
            points.dedup_by(|a, b| a.distance(*b) < size.x * 0.1);
            if points.len() == 1 {
                points.push(points[0]);
            }
            let line = |pair: &[DVec3]| {
                let along = pair[1] - pair[0];
                let turned = DQuat::from_rotation_arc(DVec3::Z, along.try_normalize().unwrap_or(DVec3::Z));
                (Form::Line(along.length() * 0.5, size.x), (pair[0] + pair[1]) * 0.5, turned)
            };
            points.windows(2).map(line).collect()
        }
    };
    let body = |(form, center, turned): (Form, DVec3, DQuat)| {
        let is_one = form.half().is_finite() && form.half().min_element() > 4.0 / GRID && center.is_finite() && turned.is_normalized();
        let surface = |go| {
            courses.map(|courses| courses.envelope(
                center, form.half(), matches!(form, Form::Sphere(_)), region.jaggedness, region.seed.wrapping_add(go), slot, numbered(slots),
            )).unwrap_or_else(|| surface(&form, center, turned, region, go, slot, slots))
        };
        let tries: Vec<TriMesh> = if is_one { (0..TRIES).map(surface).collect() } else { return None };
        let [low, high] = bounds(tries.iter().flat_map(|mesh| mesh.positions.iter().copied()));
        Some(Body { region: at, tries, low, high })
    };
    forms.into_iter().filter_map(body).collect()
}

/// The surface of a region as a closed mesh. It is a box with a grid on each side whose points are moved to where they belong.
fn surface(form: &Form, center: DVec3, turned: DQuat, region: &Region, go: u32, slot: u8, slots: usize) -> TriMesh {
    let half = form.half();
    let short = half.min_element();
    let step = (short / FINE).clamp(STEPS[0].min(short * 0.5), STEPS[1]);
    let counts = (half * 2.0 / step).ceil().to_array().map(|count| (count as i64).clamp(2, MOST));
    let jagged = if region.jaggedness.is_finite() { f64::from(region.jaggedness.clamp(0.0, 1.0)) } else { 0.0 };
    let (height, width) = (jagged * JAGGED * short, short * 0.7);
    let seed = (u64::from(region.seed) << 32) | (0x7265 + u64::from(go));

    // By their number along each axis, so the sides of the box share the points on its edges.
    let mut known: HashMap<[i64; 3], u32> = HashMap::new();
    let mut points: Vec<DVec3> = Vec::new();
    let mut point = |key: [i64; 3]| {
        *known.entry(key).or_insert_with(|| {
            let part = |axis: usize| 2.0 * key[axis] as f64 / counts[axis] as f64 - 1.0;
            let [on, out] = form.at(half * DVec3::new(part(0), part(1), part(2)));
            let at = center + turned * on;
            // Large bumps, and smaller ones on them.
            let bump = [(1.0, 0.6), (2.6, 0.28), (6.1, 0.12)].into_iter().zip(0..);
            let bump: f64 = bump.map(|((fine, high), channel)| noise(seed, at / width * fine, channel) * high).sum();
            points.push(snapped(at + turned * out * (bump * height)));
            points.len() as u32 - 1
        })
    };
    let mut corners: Vec<[u32; 3]> = Vec::new();
    for axis in 0..3 {
        let [u, v] = [(axis + 1) % 3, (axis + 2) % 3];
        for is_far in [false, true] {
            for i in 0..counts[u] {
                for j in 0..counts[v] {
                    let mut at = |i: i64, j: i64| {
                        let mut key = [0; 3];
                        (key[axis], key[u], key[v]) = (if is_far { counts[axis] } else { 0 }, i, j);
                        point(key)
                    };
                    let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    // Another way from one square to the next, so that no lines run through all of them.
                    let two = if (i + j) % 2 == 0 { [[a, b, c], [a, c, d]] } else { [[a, b, d], [b, c, d]] };
                    corners.extend(two.map(|[a, b, c]| if is_far { [a, b, c] } else { [a, c, b] }));
                }
            }
        }
    }
    let normal = |[a, b, c]: [u32; 3]| {
        let [a, b, c] = [a, b, c].map(|at| points[at as usize]);
        (b - a).cross(c - a)
    };
    let mut normals = vec![DVec3::ZERO; points.len()];
    corners.iter().for_each(|three| three.iter().for_each(|at| normals[*at as usize] += normal(*three)));

    let mut mesh = TriMesh { slots: numbered(slots), ..TriMesh::default() };
    let mut vertices: HashMap<(u32, usize, bool), u32> = HashMap::new();
    for three in corners {
        let [a, b, c] = three.map(|at| points[at as usize]);
        // On the grid the thinnest shrink to a line, and their neighbours meet without them.
        if a == b || b == c || c == a {
            continue;
        }
        // The texture lies on it from the side that it faces the most.
        let flat = normal(three).to_array();
        let axis = (0..3).max_by(|a, b| flat[*a].abs().total_cmp(&flat[*b].abs())).unwrap_or(0);
        let faces = DVec3::AXES[axis] * flat[axis].signum();
        let across = if axis == 1 { DVec3::X } else { DVec3::Y.cross(faces) };
        let up = faces.cross(across);
        let corners = three.map(|at| {
            *vertices.entry((at, axis, flat[axis] > 0.0)).or_insert_with(|| {
                let p = points[at as usize];
                mesh.positions.push(p.as_vec3());
                mesh.normals.push(normals[at as usize].normalize_or(faces).as_vec3());
                mesh.uvs.push(Vec2::new(across.dot(p) as f32, -up.dot(p) as f32));
                mesh.positions.len() as u32 - 1
            })
        });
        mesh.indices.push(corners);
        mesh.triangle_slots.push(slot);
    }
    mesh
}

/// Shells that are one body: one, and the rooms in it.
struct Group {
    /// The first is the body.
    shells: Vec<Vec<Face>>,
    /// All of them, for whoever only wants to know which triangles they are.
    faces: Vec<Face>,
    places: Vec<Vec3>,
    /// What the corners of each face are in the model, in the order of `faces`.
    corners: Vec<[u32; 3]>,
    /// Where a place of the calculation is in the model.
    exact: HashMap<[u32; 3], Vec3>,
    triangles: u32,
}

/// The shells that a region reaches, and the triangles that belong to none.
fn groups(mesh: &TriMesh, bodies: &[Body], scale: Vec3) -> (Vec<Group>, Vec<u32>) {
    let mut real = mesh.clone();
    real.positions.iter_mut().for_each(|p| *p *= scale);
    real.normals.iter_mut().for_each(|n| *n = (*n / scale).try_normalize().unwrap_or(*n));
    let (places, faces) = repair::weld(&real, repair::WELD);
    let mut lone = vec![true; mesh.indices.len()];
    faces.iter().for_each(|face| lone[face.from as usize] = false);
    let lone = (0u32..).zip(lone).filter(|(_, is)| *is).map(|(at, _)| at).collect();

    let shells = repair::shells(faces);
    let around: Vec<[Vec3; 2]> =
        shells.iter().map(|faces| bounds(faces.iter().flat_map(|face| face.places).map(|at| places[at as usize]))).collect();
    let reached: Vec<bool> = around.iter().map(|around| bodies.iter().any(|body| body.reaches(*around))).collect();
    let holds = |outer: usize, inner: usize| {
        let ([low, high], [from, to]) = (around[outer], around[inner]);
        outer != inner && low.cmplt(from).all() && high.cmpgt(to).all()
    };
    // A room has a wall around it that is a shell too. Its faces look into the room, so its volume is negative.
    let all = 0..shells.len();
    let near = all.clone().filter(|at| reached[*at] || all.clone().any(|outer| reached[outer] && holds(outer, *at)));
    let closed = near.filter(|at| repair::open(&shells[*at]).is_empty());
    let volumes: HashMap<usize, f64> = closed.map(|at| (at, repair::volume(&shells[at], &places))).collect();
    let mut rooms: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut is_room = HashSet::new();
    for at in all.clone().filter(|at| volumes.get(at).is_some_and(|volume| *volume < 0.0)) {
        let bodies = all.clone().filter(|outer| volumes.get(outer).is_some_and(|volume| *volume > 0.0) && holds(*outer, at));
        if let Some(body) = bodies.min_by(|a, b| volumes[a].total_cmp(&volumes[b])) {
            rooms.entry(body).or_default().push(at);
            is_room.insert(at);
        }
    }
    let group = |at: usize| {
        let mut own: HashMap<u32, u32> = HashMap::new();
        let mut group = Group {
            shells: vec![],
            faces: vec![],
            places: vec![],
            corners: vec![],
            exact: HashMap::new(),
            triangles: mesh.indices.len() as u32,
        };
        for shell in std::iter::once(&at).chain(rooms.get(&at).into_iter().flatten()) {
            let mut faces = shells[*shell].clone();
            for face in &mut faces {
                let corners = mesh.indices[face.from as usize];
                for (at, corner) in face.places.iter_mut().zip(corners) {
                    *at = *own.entry(*at).or_insert_with(|| {
                        let place = on_grid(places[*at as usize]);
                        group.exact.entry(bits(place)).or_insert(mesh.positions[corner as usize]);
                        group.places.push(place);
                        group.places.len() as u32 - 1
                    });
                }
                group.corners.push(corners);
            }
            group.faces.extend(&faces);
            group.shells.push(faces);
        }
        group
    };
    (all.filter(|at| reached[*at] && !is_room.contains(at)).map(group).collect(), lone)
}

/// Where the calculation has a point.
fn on_grid(p: Vec3) -> Vec3 {
    snapped(p.as_dvec3()).as_vec3() + 0.0
}

fn bits(p: Vec3) -> [u32; 3] {
    p.to_array().map(f32::to_bits)
}

/// A triangle that the model doesn't have.
struct NewFace {
    corners: [NewCorner; 3],
    slot: u8,
}

/// A corner that the model has too keeps everything it has there.
enum NewCorner {
    Known(u32),
    /// At real size, and where it is in the model if a corner of it is there.
    New(Vec3, Option<Vec3>, Corner),
}

/// What became of a group.
struct Done {
    /// The triangles of the model that are as they were.
    kept: Vec<u32>,
    new: Vec<NewFace>,
    /// By region, at real size.
    inside: Vec<(usize, TriMesh)>,
    taken: Vec<f32>,
    unchecked_support: bool,
}

impl Group {
    /// `None` if nothing changes.
    fn carve(
        &self, bodies: &[Body], wants: &[bool], support_widths: &[Option<f32>], base: support::Base, (thick, slots, colors): (Option<f32>, usize, bool),
    ) -> Result<Option<Done>, PiecesError> {
        let mut places = self.places.clone();
        let mut faces: Vec<Face> = Vec::new();
        for (number, shell) in self.shells.iter().enumerate() {
            let open = repair::open(shell).len();
            // A room is closed and faces inward, as it should.
            let is_good = open == 0 && (number > 0 || repair::volume(shell, &places) > 0.0);
            match thick {
                _ if is_good => faces.extend(shell),
                Some(thick) => faces.extend(repair::close(shell.clone(), thick, &mut places).ok_or(PiecesError::Unrepaired(100))?),
                None if open == 0 => return Err(PiecesError::Inverted),
                None => return Err(PiecesError::Open(open)),
            }
        }
        places.iter_mut().for_each(|p| *p = on_grid(*p));
        let mut mesh = TriMesh { slots: numbered(slots), colors: colors.then(Vec::new), ..TriMesh::default() };
        let mut numbers = Vec::with_capacity(faces.len());
        for (at, face) in (self.triangles + 1..).zip(&faces) {
            let first = mesh.positions.len() as u32;
            for (place, corner) in face.places.iter().zip(face.corners) {
                mesh.positions.push(places[*place as usize]);
                mesh.normals.push(corner.normal);
                mesh.uvs.push(corner.uv);
                if let Some(colors) = &mut mesh.colors {
                    colors.push(corner.color);
                }
            }
            mesh.indices.push([first, first + 1, first + 2]);
            mesh.triangle_slots.push(face.slot);
            numbers.push(if face.from == NEW { at } else { face.from + 1 });
        }
        let around = bounds(self.places.iter().copied());
        let near: Vec<&Body> = bodies.iter().filter(|body| body.reaches(around)).collect();
        let whole = volume(mesh.positions.iter().map(|p| p.as_dvec3()), &mesh.indices).0;
        let mut last = PiecesError::Tangled;
        for go in 0..TRIES as usize {
            match Self::take(&mesh, &numbers, &near, wants, support_widths, go, whole) {
                Ok((mut cut, supports, carving)) => {
                    if !supports.is_empty() {
                        cut.drop_unsupported(&mesh, &supports, base, wants, carving);
                    }
                    return Ok(self.read(cut, &faces, &places, &numbers));
                }
                Err(CsgError::Open { .. }) => return Err(PiecesError::Tangled),
                Err(CsgError::Flat { .. }) => return Err(PiecesError::Flat),
                Err(_) => last = PiecesError::Torn,
            }
        }
        Err(last)
    }

    fn take<'a>(
        mesh: &TriMesh, numbers: &[u32], near: &[&'a Body], wants: &[bool], support_widths: &[Option<f32>], go: usize, whole: f64,
    ) -> Result<(Cut, Vec<(&'a Body, f32)>, Carving), CsgError> {
        let mut carving = Carving::new(mesh, numbers)?;
        let (mut inside, mut taken, mut supports, mut before) = (Vec::new(), vec![0.0; wants.len()], Vec::new(), whole);
        let mut left = None;
        for &body in near {
            let part = carving.take(&body.tries[go], wants[body.region])?;
            inside.extend(part.map(|part| (body.region, part)));
            left = carving.finish()?;
            let remaining = left.as_ref().map_or(0.0, |(mesh, _)| volume(mesh.positions.iter().map(|p| p.as_dvec3()), &mesh.indices).0);
            let removed = (before - remaining) as f32;
            if let Some(width) = support_widths[body.region].filter(|_| removed > LEAST) {
                supports.push((body, width));
            }
            taken[body.region] += removed;
            before = remaining;
        }
        if near.is_empty() {
            left = carving.finish()?;
        }
        Ok((Cut { left, inside, taken, unchecked_support: false }, supports, carving))
    }

    /// Finds out what is still as it was. Each triangle that is left knows which one it was a part of.
    fn read(&self, cut: Cut, faces: &[Face], places: &[Vec3], numbers: &[u32]) -> Option<Done> {
        let (left, of) = cut.left.unwrap_or_default();
        let mut parts: HashMap<u32, Vec<u32>> = HashMap::new();
        (0u32..).zip(&of).for_each(|(triangle, number)| parts.entry(*number).or_default().push(triangle));
        let at = |triangle: u32| left.indices[triangle as usize].map(|corner| left.positions[corner as usize]);
        let new = |triangle: u32, own: &dyn Fn(Vec3) -> Option<u32>| {
            let corners = left.indices[triangle as usize].map(|corner| {
                let corner = corner as usize;
                let p = left.positions[corner];
                own(p).map_or_else(
                    || {
                        let color = left.colors.as_ref().map_or([255; 4], |colors| colors[corner]);
                        let has = Corner { normal: left.normals[corner], uv: left.uvs[corner], color };
                        NewCorner::New(p, self.exact.get(&bits(p)).copied(), has)
                    },
                    NewCorner::Known,
                )
            });
            NewFace { corners, slot: left.triangle_slots[triangle as usize] }
        };
        let (mut kept, mut news, mut lost) = (Vec::new(), Vec::new(), false);
        let corners_of: HashMap<u32, [u32; 3]> = self.faces.iter().map(|face| face.from).zip(self.corners.iter().copied()).collect();
        for (face, number) in faces.iter().zip(numbers) {
            let parts = parts.get(number).map_or(&[][..], Vec::as_slice);
            let was = face.places.map(|at| places[at as usize]);
            let is_same = matches!(parts, [one] if at(*one).iter().all(|p| was.contains(p)));
            match corners_of.get(&face.from) {
                Some(_) if is_same => kept.push(face.from),
                Some(corners) => {
                    lost = true;
                    let own = |p: Vec3| was.iter().position(|at| *at == p).map(|at| corners[at]);
                    news.extend(parts.iter().map(|part| new(*part, &own)));
                }
                // What only closes the shell is seen where it is broken, and nowhere else.
                None if is_same => {}
                None => news.extend(parts.iter().map(|part| new(*part, &|_| None))),
            }
        }
        // A hole deep inside that nobody can look into is none.
        if !lost {
            return None;
        }
        news.extend(parts.get(&0).into_iter().flatten().map(|part| new(*part, &|_| None)));
        Some(Done { kept, new: news, inside: cut.inside, taken: cut.taken, unchecked_support: cut.unchecked_support })
    }
}

struct Cut {
    left: Option<(TriMesh, Vec<u32>)>,
    inside: Vec<(usize, TriMesh)>,
    taken: Vec<f32>,
    unchecked_support: bool,
}

impl Cut {
    fn drop_unsupported(&mut self, original: &TriMesh, bodies: &[(&Body, f32)], base: support::Base, wants: &[bool], carving: Carving) {
        let Some((left, numbers)) = &mut self.left else { return };
        let mut dropped = Dropped { taken: &mut self.taken, inside: &mut self.inside, wants };
        let mut one_shell = carving.one_shell();
        let mut previous = one_shell.then_some(carving);
        if !one_shell {
            self.unchecked_support |= dropped.detach(left, numbers, bodies, base).is_err();
        }
        let mut changed = false;
        for (body, width) in bodies {
            let cap = &body.tries[0];
            let look = &cap.slots[usize::from(cap.triangle_slots[0])];
            let neck = support::necks(original, left, body.low, body.high, *width).into_iter().take(12)
                .find_map(|neck| match support::part_at_neck(left, numbers, look, &neck, base) {
                    Ok(found) => found,
                    Err(()) => {
                        self.unchecked_support = true;
                        None
                    }
                })
                .map(|(rest, loose, amount)| (rest, vec![loose], amount, false));
            if neck.is_some() {
                previous = None;
            }
            let Some((rest, loose, amount, connected)) = neck.or_else(|| match support::cut_exposed(
                original, left, numbers, [body.low, body.high], look, *width, base, wants[body.region], &mut previous,
            ) {
                Ok(found) => found,
                Err(()) => {
                    self.unchecked_support = true;
                    None
                }
            }) else { continue };
            (*left, *numbers) = rest;
            one_shell = connected;
            dropped.taken[body.region] += amount;
            if dropped.wants[body.region] {
                dropped.inside.extend(loose.into_iter().map(|piece| (body.region, piece)));
            }
            changed = true;
        }
        if changed && !one_shell {
            self.unchecked_support |= dropped.detach(left, numbers, bodies, base).is_err();
        }
    }
}

struct Dropped<'a> {
    taken: &'a mut [f32],
    inside: &'a mut Vec<(usize, TriMesh)>,
    wants: &'a [bool],
}

impl Dropped<'_> {
    fn detach(&mut self, mesh: &mut TriMesh, numbers: &mut Vec<u32>, bodies: &[(&Body, f32)], base: support::Base) -> Result<(), ()> {
        let Some((kept, loose)) = support::detached(mesh, base)? else { return Ok(()) };
        for shell in loose {
            let region = bodies.iter().map(|(body, _)| (body.region, shell.distance_to(body.low, body.high)))
                .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).map_or(bodies[0].0.region, |closest| closest.0);
            let (triangles, volume) = shell.into_part();
            self.taken[region] += volume;
            if self.wants[region] {
                self.inside.push((region, super::part_of(mesh, triangles.into_iter())));
            }
        }
        *mesh = super::part_of(mesh, kept.iter().copied());
        *numbers = kept.into_iter().map(|triangle| numbers[triangle as usize]).collect();
        Ok(())
    }
}

/// A mesh as faces to add to another.
fn triangles(mesh: &TriMesh) -> impl Iterator<Item = NewFace> + '_ {
    mesh.indices.iter().zip(&mesh.triangle_slots).map(|(corners, slot)| {
        let corners = corners.map(|corner| {
            let corner = corner as usize;
            let color = mesh.colors.as_ref().map_or([255; 4], |colors| colors[corner]);
            NewCorner::New(mesh.positions[corner], None, Corner { normal: mesh.normals[corner], uv: mesh.uvs[corner], color })
        });
        NewFace { corners, slot: *slot }
    })
}

/// The model without what is gone, to which the faces of the breaks are added.
struct Rest<'a> {
    from: &'a TriMesh,
    mesh: TriMesh,
    /// Where each corner of the model is in it.
    places: Vec<u32>,
    new: HashMap<[u32; 9], u32>,
    scale: Vec3,
}

impl<'a> Rest<'a> {
    fn new(from: &'a TriMesh, slots: Vec<MaterialSlot>, keeps: &[bool], scale: Vec3) -> Self {
        let mesh = TriMesh { slots, colors: from.colors.as_ref().map(|_| Vec::new()), ..TriMesh::default() };
        let mut rest = Self { from, mesh, places: vec![u32::MAX; from.positions.len()], new: HashMap::new(), scale };
        for ((corners, slot), _) in from.indices.iter().zip(&from.triangle_slots).zip(keeps).filter(|(_, keeps)| **keeps) {
            let corners = corners.map(|corner| rest.known(corner));
            rest.mesh.indices.push(corners);
            rest.mesh.triangle_slots.push(*slot);
        }
        rest
    }

    fn push(&mut self, p: Vec3, Corner { normal, uv, color }: Corner) -> u32 {
        self.mesh.positions.push(p);
        self.mesh.normals.push(normal);
        self.mesh.uvs.push(uv);
        if let Some(colors) = &mut self.mesh.colors {
            colors.push(color);
        }
        self.mesh.positions.len() as u32 - 1
    }

    fn known(&mut self, corner: u32) -> u32 {
        let at = corner as usize;
        if self.places[at] == u32::MAX {
            let color = self.from.colors.as_ref().map_or([255; 4], |colors| colors[at]);
            let has = Corner { normal: self.from.normals[at], uv: self.from.uvs[at], color };
            self.places[at] = self.push(self.from.positions[at], has);
        }
        self.places[at]
    }

    fn add(&mut self, face: &NewFace, to: &Affine3A) {
        let turned = Mat3A::inverse(&to.matrix3).transpose();
        let is_moved = *to != Affine3A::IDENTITY;
        let corners = [0, 1, 2].map(|at| match &face.corners[at] {
            NewCorner::Known(corner) => self.known(*corner),
            NewCorner::New(p, exact, has) => {
                let (mut p, mut has) = (exact.unwrap_or(*p / self.scale), *has);
                has.normal = (has.normal * self.scale).try_normalize().unwrap_or(has.normal);
                if is_moved {
                    p = to.transform_point3(p);
                    has.normal = (turned * has.normal).try_normalize().unwrap_or(has.normal);
                }
                let ([x, y, z], [nx, ny, nz]) = (bits(p), bits(has.normal));
                let key = [x, y, z, nx, ny, nz, has.uv.x.to_bits(), has.uv.y.to_bits(), u32::from_le_bytes(has.color)];
                match self.new.get(&key) {
                    Some(known) => *known,
                    None => {
                        let at = self.push(p, has);
                        self.new.insert(key, at);
                        at
                    }
                }
            }
        });
        self.mesh.indices.push(corners);
        self.mesh.triangle_slots.push(face.slot);
    }
}
