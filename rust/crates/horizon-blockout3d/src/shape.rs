//! The meshes of the block shapes, their keys, and the rules for their parameters.
//!
//! A block faces -Z. Stairs climb and wedges rise towards -Z, corridors run along Z, and walls and
//! archways are walked through along Z. What a size and an opening mean for each shape:
//!
//! - An opening's `x` is its middle and `y` its lower edge. In a room they count on the inner face of
//!   the side, so `y` of 0 is a doorway level with the floor inside. On the left and right side `x` runs
//!   along +Z. In the floor and ceiling `x` runs along +X, and `y` along +Z from the front inner edge.
//! - An archway is a block of `size` with an arched opening. `thickness` is what is left of it beside and
//!   above the opening, and `sides` counts the segments of the arch, rounded up to an even number.
//! - Curved stairs are `size.x` wide and `size.y` high, and `size.z` means nothing. A positive angle
//!   turns left on the way up.
//! - Stairs begin at their origin, with the lower edge of the first step. Open ones have room below, so a flight
//!   can stand over another one.
//! - A pillar has square plates of `size` at its ends, and a round shaft of [`SHAFT`] times their smaller
//!   side. A plate with a height of 0 is left out.
//!
//! [`BlockSpec::mesh`] can't return an error. It gives an empty mesh for parameters that make no closed
//! solid, and [`check`] says what is wrong with them.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use glam::{DVec2, DVec3, Vec2, Vec3, Vec4};
use horizon_mesh3d::{MaterialSlot, TriMesh};

use crate::{BlockKey, BlockShape, BlockSpec, RoomSide};

/// Metres. No side, wall, step or gap of a block may be smaller.
pub const SMALLEST: f32 = 0.01;
/// Metres.
pub const LARGEST: f32 = 10_000.0;
pub const SIDES: std::ops::RangeInclusive<u16> = 3..=256;
pub const MOST_STEPS: u16 = 512;
pub const MOST_OPENINGS: usize = 32;
/// Degrees. A whole turn would run into its own first step.
pub const LARGEST_ANGLE: f32 = 350.0;
/// The shaft of a pillar, as a part of its plates.
pub const SHAFT: f32 = 0.75;

/// Edges closer than this are one edge.
const SNAP: f64 = 0.0006;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ShapeError {
    #[error("{what} is not a finite number")]
    NotFinite { what: &'static str },
    #[error("{what} is {value} m, and must be from {smallest} to {largest} m")]
    Length { what: &'static str, value: f32, smallest: f32, largest: f32 },
    #[error("{sides} sides, and a round block takes {} to {}", SIDES.start(), SIDES.end())]
    Sides { sides: u16 },
    #[error("{steps} steps, and stairs take 1 to {MOST_STEPS}")]
    Steps { steps: u16 },
    #[error("the angle is {angle}°, and curved stairs turn by 1° to {LARGEST_ANGLE}° either way")]
    Angle { angle: f32 },
    #[error("walls of {thickness} m leave no room inside a block of {across} m")]
    Thickness { thickness: f32, across: f32 },
    #[error("a base and a capital of {plates} m leave no shaft in a pillar of {height} m")]
    Plates { plates: f32, height: f32 },
    #[error("opening {index} is {width} × {height} m and reaches outside its wall of {wall_width} × {wall_height} m")]
    OpeningOutside { index: usize, width: f32, height: f32, wall_width: f32, wall_height: f32 },
    #[error("the openings leave nothing of the wall")]
    NothingLeft,
    #[error("two openings meet at a corner only, which leaves an edge without thickness")]
    OpeningsTouch,
    #[error("{count} openings, and a room takes at most {MOST_OPENINGS}")]
    TooManyOpenings { count: usize },
}

/// Whether the block makes a closed solid. Rules hold for the lengths in whole millimetres, so a block and
/// its [`canonical_spec`] always get the same answer.
pub fn check(spec: &BlockSpec) -> Result<(), ShapeError> {
    let (sizes, flat) = (spec.size.to_array(), matches!(spec.shape, BlockShape::CurvedStairs { .. }));
    for (what, value) in ["the width", "the height", "the depth"].into_iter().zip(sizes).take(3 - flat as usize) {
        length(what, value, SMALLEST)?;
    }
    finite_parameters(&spec.shape)?;
    let rounded = canonical_spec(spec);
    let size = rounded.size;
    let inside = |thickness: f32, across: f32, walls: i32| {
        length("the thickness", thickness, SMALLEST)?;
        if to_mm(across) - walls * to_mm(thickness) < to_mm(SMALLEST) {
            return Err(ShapeError::Thickness { thickness, across });
        }
        Ok(())
    };
    match &rounded.shape {
        BlockShape::Box | BlockShape::Wedge => Ok(()),
        BlockShape::Sphere { sides } | BlockShape::Cylinder { sides } | BlockShape::Capsule { sides } => {
            check_sides(*sides)
        }
        BlockShape::LinearStairs { steps, .. } => {
            check_steps(*steps, size.y)?;
            length("the depth of a step", size.z / *steps as f32, SMALLEST)
        }
        BlockShape::CurvedStairs { steps, angle, inner_radius, .. } => {
            check_steps(*steps, size.y)?;
            if !(1.0..=LARGEST_ANGLE).contains(&angle.abs()) {
                return Err(ShapeError::Angle { angle: *angle });
            }
            length("the inner radius", *inner_radius, SMALLEST)?;
            let run = (angle.abs() / *steps as f32).to_radians() * inner_radius;
            length("the depth of a step at the inner radius", run, SMALLEST / 10.0)
        }
        BlockShape::Archway { thickness, sides } => {
            check_sides(*sides)?;
            inside(*thickness, size.x, 2)?;
            inside(*thickness, size.y, 1)
        }
        BlockShape::DoorwayWall { opening } | BlockShape::WindowWall { opening } => {
            check_opening(0, *opening, size.x, size.y)?;
            check_carved(spec, &rounded)
        }
        BlockShape::HollowRoom { thickness, openings } => {
            for across in size.to_array() {
                inside(*thickness, across, 2)?;
            }
            if openings.len() > MOST_OPENINGS {
                return Err(ShapeError::TooManyOpenings { count: openings.len() });
            }
            let BlockShape::HollowRoom { openings, .. } = &spec.shape else { unreachable!("the shape stays") };
            let inner = size - Vec3::splat(2.0 * thickness);
            for (index, hole) in openings.iter().enumerate() {
                let (width, height) = match hole.side {
                    RoomSide::Front | RoomSide::Back => (inner.x, inner.y),
                    RoomSide::Left | RoomSide::Right => (inner.z, inner.y),
                    RoomSide::Floor | RoomSide::Ceiling => (inner.x, inner.z),
                };
                check_opening(index, hole.opening, width, height)?;
            }
            check_carved(spec, &rounded)
        }
        BlockShape::Corridor { thickness } => {
            inside(*thickness, size.x, 2)?;
            inside(*thickness, size.y, 2)
        }
        BlockShape::Pillar { sides, base, capital } => {
            check_sides(*sides)?;
            for (what, value) in [("the base", *base), ("the capital", *capital)] {
                if value != 0.0 {
                    length(what, value, SMALLEST)?;
                }
            }
            if to_mm(size.y) - to_mm(*base) - to_mm(*capital) < to_mm(SMALLEST) {
                return Err(ShapeError::Plates { plates: base + capital, height: size.y });
            }
            Ok(())
        }
    }
}

fn finite_parameters(shape: &BlockShape) -> Result<(), ShapeError> {
    let finite = |what: &'static str, ok: bool| if ok { Ok(()) } else { Err(ShapeError::NotFinite { what }) };
    match shape {
        BlockShape::CurvedStairs { angle, inner_radius, .. } => {
            finite("the angle", angle.is_finite())?;
            finite("the inner radius", inner_radius.is_finite())
        }
        BlockShape::Archway { thickness, .. } | BlockShape::Corridor { thickness } => {
            finite("the thickness", thickness.is_finite())
        }
        BlockShape::DoorwayWall { opening } | BlockShape::WindowWall { opening } => {
            finite("an opening", opening.is_finite())
        }
        BlockShape::HollowRoom { thickness, openings } => {
            finite("the thickness", thickness.is_finite())?;
            finite("an opening", openings.iter().all(|o| o.opening.is_finite()))
        }
        BlockShape::Pillar { base, capital, .. } => {
            finite("the base", base.is_finite())?;
            finite("the capital", capital.is_finite())
        }
        _ => Ok(()),
    }
}

fn length(what: &'static str, value: f32, smallest: f32) -> Result<(), ShapeError> {
    if !value.is_finite() {
        return Err(ShapeError::NotFinite { what });
    }
    if !(smallest * 0.999..=LARGEST).contains(&value) {
        return Err(ShapeError::Length { what, value, smallest, largest: LARGEST });
    }
    Ok(())
}

fn check_sides(sides: u16) -> Result<(), ShapeError> {
    if SIDES.contains(&sides) { Ok(()) } else { Err(ShapeError::Sides { sides }) }
}

fn check_steps(steps: u16, height: f32) -> Result<(), ShapeError> {
    if !(1..=MOST_STEPS).contains(&steps) {
        return Err(ShapeError::Steps { steps });
    }
    length("the height of a step", height / steps as f32, SMALLEST)
}

fn check_opening(index: usize, opening: Vec4, wall_width: f32, wall_height: f32) -> Result<(), ShapeError> {
    let [x, y, width, height] = opening.to_array().map(|v| to_mm(v) as i64);
    length("the width of an opening", from_mm(width as i32), SMALLEST)?;
    length("the height of an opening", from_mm(height as i32), SMALLEST)?;
    // One millimetre more is the rounding of an opening that ends exactly where its wall does.
    let (across, up) = (to_mm(wall_width) as i64, to_mm(wall_height) as i64);
    if 2 * x.abs() + width > across + 1 || y < 0 || y + height > up + 1 {
        return Err(ShapeError::OpeningOutside {
            index,
            width: opening.z,
            height: opening.w,
            wall_width,
            wall_height,
        });
    }
    Ok(())
}

fn check_carved(exact: &BlockSpec, rounded: &BlockSpec) -> Result<(), ShapeError> {
    carved(rounded).expect("walls and rooms are carved").check()?;
    carved(exact).expect("walls and rooms are carved").check()
}

/// The spec whose mesh [`BlockSpec::canonical`] names: its lengths are whole millimetres, and its size is
/// one metre where the instance scale does the rest. Cook `canonical_spec(spec).mesh()` under the key.
pub fn canonical_spec(spec: &BlockSpec) -> BlockSpec {
    let (mut base, _) = base(spec);
    let mm = |v: &mut f32| *v = from_mm(to_mm(*v));
    let mm4 = |v: &mut Vec4| *v = Vec4::from_array(v.to_array().map(|x| from_mm(to_mm(x))));
    base.size = Vec3::from_array(base.size.to_array().map(|x| from_mm(to_mm(x))));
    match &mut base.shape {
        BlockShape::CurvedStairs { angle, inner_radius, .. } => {
            mm(angle);
            mm(inner_radius);
        }
        BlockShape::Archway { thickness, .. } | BlockShape::Corridor { thickness } => mm(thickness),
        BlockShape::DoorwayWall { opening } | BlockShape::WindowWall { opening } => mm4(opening),
        BlockShape::HollowRoom { thickness, openings } => {
            mm(thickness);
            openings.iter_mut().for_each(|o| mm4(&mut o.opening));
            openings.sort_by_key(|o| (o.side as u8, o.opening.to_array().map(to_mm)));
        }
        BlockShape::Pillar { base, capital, .. } => {
            mm(base);
            mm(capital);
        }
        _ => {}
    }
    base
}

fn to_mm(value: f32) -> i32 {
    (value as f64 * 1000.0).round() as i32
}

fn from_mm(value: i32) -> f32 {
    (value as f64 / 1000.0) as f32
}

/// The key of a block that makes no solid is the default key, which no other block has.
pub(crate) fn canonical(spec: &BlockSpec) -> (BlockKey, Vec3) {
    if check(spec).is_err() {
        return (BlockKey::default(), Vec3::ONE);
    }
    let cooked = canonical_spec(spec);
    // How much a rounded size is off goes into the scale too, so that blocks still meet exactly.
    let (exact, scale) = base(spec);
    let mut rest = exact.size / cooked.size;
    if matches!(spec.shape, BlockShape::CurvedStairs { .. }) {
        // Its width doesn't say how far the block reaches along X.
        rest.x = 1.0;
    }
    let scale = scale * rest;
    let mut parameters = Vec::new();
    let mut lengths = |values: &[f32]| parameters.extend(values.iter().map(|v| to_mm(*v)));
    let shape = match &cooked.shape {
        BlockShape::Box => 0,
        BlockShape::Sphere { sides } => {
            parameters.push(*sides as i32);
            1
        }
        BlockShape::Cylinder { sides } => {
            parameters.push(*sides as i32);
            2
        }
        BlockShape::Capsule { sides } => {
            parameters.push(*sides as i32);
            3
        }
        BlockShape::Wedge => 4,
        BlockShape::LinearStairs { steps, open } => {
            parameters.push(*steps as i32);
            parameters.extend(open.then_some(1));
            5
        }
        BlockShape::CurvedStairs { steps, angle, inner_radius, open } => {
            lengths(&[*angle, *inner_radius]);
            parameters.insert(0, *steps as i32);
            parameters.extend(open.then_some(1));
            6
        }
        BlockShape::Archway { thickness, sides } => {
            lengths(&[*thickness]);
            parameters.push(*sides as i32);
            7
        }
        BlockShape::DoorwayWall { opening } => {
            lengths(&opening.to_array());
            8
        }
        BlockShape::WindowWall { opening } => {
            lengths(&opening.to_array());
            9
        }
        BlockShape::HollowRoom { thickness, openings } => {
            lengths(&[*thickness]);
            for hole in openings {
                parameters.push(hole.side as i32);
                parameters.extend(hole.opening.to_array().map(to_mm));
            }
            10
        }
        BlockShape::Corridor { thickness } => {
            lengths(&[*thickness]);
            11
        }
        BlockShape::Pillar { sides, base, capital } => {
            lengths(&[*base, *capital]);
            parameters.insert(0, *sides as i32);
            12
        }
    };
    (BlockKey { shape, size: cooked.size.to_array().map(to_mm), parameters }, scale)
}

/// The spec a block's mesh is built from, and the scale that makes it the size that was asked for.
fn base(spec: &BlockSpec) -> (BlockSpec, Vec3) {
    let mut base = spec.clone();
    let mut scale = Vec3::ONE;
    match &mut base.shape {
        BlockShape::Box | BlockShape::Wedge | BlockShape::Sphere { .. } | BlockShape::Cylinder { .. } => {
            scale = spec.size;
            base.size = Vec3::ONE;
        }
        BlockShape::Capsule { .. } => {
            // Round from above. The scale makes it oval and leaves its height alone.
            let across = spec.size.x.min(spec.size.z);
            scale = Vec3::new(spec.size.x / across, 1.0, spec.size.z / across);
            base.size = Vec3::new(across, spec.size.y, across);
        }
        BlockShape::CurvedStairs { .. } => base.size.z = 1.0,
        BlockShape::Archway { sides, .. } => *sides = sides.next_multiple_of(2),
        _ => {}
    }
    (base, scale)
}

pub(crate) fn mesh(spec: &BlockSpec) -> TriMesh {
    if check(spec).is_err() {
        return TriMesh::default();
    }
    let (base, scale) = base(spec);
    let mut mesh = build(&base);
    if scale != Vec3::ONE {
        mesh.positions.iter_mut().for_each(|p| *p *= scale);
        mesh.normals.iter_mut().for_each(|n| *n = (*n / scale).normalize());
    }
    mesh
}

fn build(spec: &BlockSpec) -> TriMesh {
    let size = spec.size.as_dvec3();
    let half = size * 0.5;
    let mut out = Surface::default();
    match &spec.shape {
        BlockShape::Wedge => wedge(&mut out, half),
        BlockShape::Sphere { sides } => {
            let quarter = (*sides as usize / 4).max(1);
            round(&mut out, *sides, &dome(half.x, half.y, 0.0, quarter));
        }
        BlockShape::Cylinder { sides } => {
            cylinder(&mut out, *sides, half.x, -half.y, half.y, [None, None]);
        }
        BlockShape::Capsule { sides } => {
            let cap = half.x.min(half.y);
            let quarter = (*sides as usize / 4).max(1);
            round(&mut out, *sides, &dome(half.x, cap, half.y - cap, quarter));
        }
        BlockShape::LinearStairs { .. } | BlockShape::CurvedStairs { .. } => stairs(&mut out, &Flight::new(spec)),
        BlockShape::Archway { .. } => archway(&mut out, &Arch::new(spec)),
        BlockShape::Pillar { sides, base, capital } => {
            let shaft = (half.x.min(half.z)) * SHAFT as f64;
            let plate = |height: f32| (height > 0.0).then_some(DVec2::new(half.x, half.z));
            let (foot, head) = (-half.y, half.y);
            let (low, high) = (foot + *base as f64, head - *capital as f64);
            cylinder(&mut out, *sides, shaft, low, high, [plate(*base), plate(*capital)]);
            for (from, to, open) in [(foot, low, 1.0), (high, head, -1.0)] {
                if to - from > SNAP {
                    slab(&mut out, half, from, to, open);
                }
            }
        }
        _ => carved(spec).expect("every other shape is carved").surface(&mut out),
    }
    out.finish()
}

/// Collects faces, joins equal vertices and lays UVs over them in metres.
#[derive(Default)]
struct Surface {
    mesh: TriMesh,
    seen: HashMap<[u32; 8], u32>,
}

impl Surface {
    fn vertex(&mut self, position: DVec3, normal: DVec3, uv: DVec2) -> u32 {
        // Adding zero turns -0 into 0, so that equal places have equal bits.
        let position = position.as_vec3() + Vec3::ZERO;
        let normal = normal.normalize().as_vec3() + Vec3::ZERO;
        let uv = uv.as_vec2() + Vec2::ZERO;
        let [a, b, c] = position.to_array().map(f32::to_bits);
        let [d, e, f] = normal.to_array().map(f32::to_bits);
        let [g, h] = uv.to_array().map(f32::to_bits);
        let mesh = &mut self.mesh;
        *self.seen.entry([a, b, c, d, e, f, g, h]).or_insert_with(|| {
            mesh.positions.push(position);
            mesh.normals.push(normal);
            mesh.uvs.push(uv);
            mesh.positions.len() as u32 - 1
        })
    }

    fn triangle(&mut self, corners: [u32; 3]) {
        self.mesh.indices.push(corners);
        self.mesh.triangle_slots.push(0);
    }

    /// A flat convex face, as a fan from its first corner. Counter-clockwise from outside.
    fn face(&mut self, corners: &[DVec3], normal: DVec3) {
        let up = if normal.y.abs() > 0.9 { DVec3::NEG_Z } else { DVec3::Y };
        let right = up.cross(normal).normalize();
        let up = normal.cross(right);
        let ids: Vec<u32> =
            corners.iter().map(|p| self.vertex(*p, normal, DVec2::new(p.dot(right), p.dot(up)))).collect();
        for i in 1..ids.len() - 1 {
            self.triangle([ids[0], ids[i], ids[i + 1]]);
        }
    }

    /// A fan over corners that bring their own normals and UVs.
    fn smooth(&mut self, corners: &[(DVec3, DVec3, DVec2)]) {
        let ids: Vec<u32> = corners.iter().map(|(p, n, uv)| self.vertex(*p, *n, *uv)).collect();
        for i in 1..ids.len() - 1 {
            self.triangle([ids[0], ids[i], ids[i + 1]]);
        }
    }

    fn finish(mut self) -> TriMesh {
        self.mesh.slots = vec![MaterialSlot::opaque("Default")];
        self.mesh
    }
}

fn wedge(out: &mut Surface, h: DVec3) {
    let p = |x: f64, y: f64, z: f64| DVec3::new(x * h.x, y * h.y, z * h.z);
    // The slope starts at +Z and is highest at -Z.
    out.face(&[p(-1., -1., 1.), p(1., -1., 1.), p(1., 1., -1.), p(-1., 1., -1.)], DVec3::new(0.0, h.z, h.y).normalize());
    out.face(&[p(1., -1., -1.), p(-1., -1., -1.), p(-1., 1., -1.), p(1., 1., -1.)], DVec3::NEG_Z);
    out.face(&[p(-1., -1., -1.), p(1., -1., -1.), p(1., -1., 1.), p(-1., -1., 1.)], DVec3::NEG_Y);
    out.face(&[p(1., -1., 1.), p(1., -1., -1.), p(1., 1., -1.)], DVec3::X);
    out.face(&[p(-1., -1., -1.), p(-1., -1., 1.), p(-1., 1., -1.)], DVec3::NEG_X);
}

/// The unit circle in XZ, counter-clockwise seen from above. Its last point is its first.
pub(crate) fn circle(sides: u16) -> Vec<DVec2> {
    let clean = |v: f64| if v.abs() < 1e-12 { 0.0 } else { v };
    (0..=sides)
        .map(|i| {
            let angle = TAU * (i % sides) as f64 / sides as f64;
            // Z runs backwards, because +Y is the axis of a right-handed turn from +Z to +X.
            DVec2::new(clean(angle.cos()), clean(-angle.sin()))
        })
        .collect()
}

/// One ring of a round body: its radius, height, and the outward direction of its profile.
struct Ring {
    radius: f64,
    height: f64,
    normal: DVec2,
}

/// A profile from the lower to the upper pole, with a straight part of `2 * straight` in the middle.
fn dome(radius: f64, cap: f64, straight: f64, quarter: usize) -> Vec<Ring> {
    let mut rings = Vec::new();
    for upper in [false, true] {
        for i in 0..=quarter {
            if upper && i == 0 && straight * 2.0 < SNAP {
                continue;
            }
            let angle = PI * 0.5 * i as f64 / quarter as f64;
            let (sin, cos) = if i == quarter { (1.0, 0.0) } else { angle.sin_cos() };
            let (sin, center) = if upper { (sin, straight) } else { (-sin, -straight) };
            let ring = Ring {
                radius: radius * cos,
                height: center + cap * sin,
                normal: DVec2::new(cos / radius, sin / cap).normalize(),
            };
            if upper { rings.push(ring) } else { rings.insert(0, ring) }
        }
    }
    rings
}

/// A body of revolution. The first and last ring are poles.
fn round(out: &mut Surface, sides: u16, rings: &[Ring]) {
    let circle = circle(sides);
    let mut travelled = 0.0;
    for pair in rings.windows(2) {
        let [low, high] = pair else { continue };
        let next = travelled + DVec2::new(high.radius - low.radius, high.height - low.height).length();
        let around = rings.iter().map(|r| r.radius).fold(0.0, f64::max) * TAU / sides as f64;
        for i in 0..sides as usize {
            let corner = |ring: &Ring, side: usize, v: f64| {
                let at = circle[side];
                // The pole's normal is straight, and its texture coordinate is in the middle of the triangle.
                let u = if ring.radius == 0.0 { i as f64 + 0.5 } else { side as f64 };
                (
                    DVec3::new(at.x * ring.radius, ring.height, at.y * ring.radius),
                    DVec3::new(at.x * ring.normal.x, ring.normal.y, at.y * ring.normal.x),
                    DVec2::new(u * around, v),
                )
            };
            let (a, b) = (corner(low, i, travelled), corner(low, i + 1, travelled));
            let (c, d) = (corner(high, i + 1, next), corner(high, i, next));
            if low.radius == 0.0 {
                out.smooth(&[a, c, d]);
            } else if high.radius == 0.0 {
                out.smooth(&[a, b, c]);
            } else {
                out.smooth(&[a, b, c, d]);
            }
        }
        travelled = next;
    }
}

/// The side of a cylinder from `low` to `high`, and at each end a lid, or a plate's face around it.
fn cylinder(out: &mut Surface, sides: u16, radius: f64, low: f64, high: f64, plates: [Option<DVec2>; 2]) {
    let circle = circle(sides);
    let n = sides as usize;
    let around = radius * TAU / sides as f64;
    let at = |side: usize, y: f64| DVec3::new(circle[side].x * radius, y, circle[side].y * radius);
    for i in 0..n {
        let corner = |side: usize, y: f64| {
            (at(side, y), DVec3::new(circle[side].x, 0.0, circle[side].y), DVec2::new(side as f64 * around, y))
        };
        out.smooth(&[corner(i, low), corner(i + 1, low), corner(i + 1, high), corner(i, high)]);
    }
    for (plate, y, up) in [(plates[0], low, false), (plates[1], high, true)] {
        // A lid looks away from the shaft and a plate's face towards it.
        let mut emit = |mut corners: [DVec3; 3], looks_up: bool| {
            if !looks_up {
                corners.reverse();
            }
            out.face(&corners, if looks_up { DVec3::Y } else { DVec3::NEG_Y });
        };
        let Some(half) = plate else {
            for i in 0..n {
                emit([DVec3::new(0.0, y, 0.0), at(i, y), at(i + 1, y)], up);
            }
            continue;
        };
        // Each side of the shaft belongs to the corner of the plate in its own quarter. Where the corner
        // changes, a triangle fills up to the plate's edge.
        let corner = |q: usize| {
            let (x, z) = [(1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)][q % 4];
            DVec3::new(x * half.x, y, z * half.y)
        };
        // The turn is (i + 1/2) / n, and a quarter of it is a corner.
        let quarter = |i: usize| (4 * (2 * i + 1)) / (2 * n);
        for i in 0..n {
            emit([at(i + 1, y), at(i, y), corner(quarter(i))], !up);
            let next = if i + 1 == n { quarter(0) + 4 } else { quarter(i + 1) };
            for q in quarter(i)..next {
                emit([at(i + 1, y), corner(q), corner(q + 1)], !up);
            }
        }
    }
}

/// The plate of a pillar, without the face the shaft stands on.
fn slab(out: &mut Surface, half: DVec3, low: f64, high: f64, open: f64) {
    let grid = Carved {
        outer: (DVec3::new(-half.x, low, -half.z), DVec3::new(half.x, high, half.z)),
        holes: Vec::new(),
        slabs: Vec::new(),
    };
    grid.surface_without(out, Some(open));
}

/// Stairs as a strip of segments that are solid down to the ground, or open below.
pub(crate) struct Flight {
    pub steps: usize,
    /// Pieces of the arc in each step.
    pub segments: usize,
    pub rise: f64,
    open: bool,
    half_width: f64,
    path: Path,
}

enum Path {
    Straight { depth: f64 },
    /// `middle` is the radius of the middle of the tread. A turn to the right has a negative angle.
    Curved { angle: f64, middle: f64 },
}

impl Flight {
    pub fn new(spec: &BlockSpec) -> Self {
        let size = spec.size.as_dvec3();
        match spec.shape {
            BlockShape::LinearStairs { steps, open } => Self {
                steps: steps as usize,
                segments: 1,
                rise: size.y / steps as f64,
                open,
                half_width: size.x * 0.5,
                path: Path::Straight { depth: size.z },
            },
            BlockShape::CurvedStairs { steps, angle, inner_radius, open } => {
                let angle = angle as f64;
                Self {
                    steps: steps as usize,
                    segments: (angle.abs() / steps as f64 / 10.0).ceil().max(1.0) as usize,
                    rise: size.y / steps as f64,
                    open,
                    half_width: size.x * 0.5,
                    path: Path::Curved {
                        angle: angle.to_radians(),
                        middle: inner_radius as f64 + size.x * 0.5,
                    },
                }
            }
            _ => unreachable!("only stairs have flights"),
        }
    }

    pub fn len(&self) -> usize {
        self.steps * self.segments
    }

    /// The height of the tread over segment `i`.
    pub fn top(&self, i: usize) -> f64 {
        self.rise * (i / self.segments + 1) as f64
    }

    /// The height of the underside of segment `i`. Two steps' height below its tread, so that each step holds on to
    /// the ones beside it.
    pub fn bottom(&self, i: usize) -> f64 {
        if self.open { self.rise * (i / self.segments).saturating_sub(1) as f64 } else { 0.0 }
    }

    /// Boxes whose union are straight stairs, as segments from and to, and heights from and to. They overlap, so that
    /// none ends inside of the stairs.
    pub fn boxes(&self) -> Vec<(usize, usize, f64, f64)> {
        let count = self.len();
        if !self.open {
            return (0..count).map(|i| (i, count, 0.0, self.top(i))).collect();
        }
        let mut out = Vec::new();
        for i in 0..count {
            let last = i + 1 == count;
            if !last {
                out.push((i, i + 2, self.bottom(i + 1), self.top(i)));
            }
            if last || self.bottom(i + 1) > self.bottom(i) {
                out.push((i, i + 1, self.bottom(i), self.top(i)));
            }
        }
        out
    }

    /// Seen from the way up, the left or right end of line `i` across the stairs.
    pub fn point(&self, i: usize, right: bool, y: f64) -> DVec3 {
        let part = i as f64 / self.len() as f64;
        let across = if right { self.half_width } else { -self.half_width };
        match self.path {
            Path::Straight { depth } => DVec3::new(across, y, -part * depth),
            Path::Curved { angle, middle } => {
                // The centre is on the left for a positive angle.
                let side = angle.signum();
                let (sin, cos) = (angle.abs() * part).sin_cos();
                let radius = middle + side * across;
                DVec3::new(side * (radius * cos - middle), y, -radius * sin)
            }
        }
    }

    /// Up the stairs along line `i`.
    pub fn forward(&self, i: usize) -> DVec3 {
        let part = i as f64 / self.len() as f64;
        match self.path {
            Path::Straight { .. } => DVec3::NEG_Z,
            Path::Curved { angle, .. } => {
                let (sin, cos) = (angle.abs() * part).sin_cos();
                DVec3::new(-angle.signum() * sin, 0.0, -cos)
            }
        }
    }

    /// Whether the walls at the sides are straight, and one box a step fits exactly.
    pub fn is_straight(&self) -> bool {
        matches!(self.path, Path::Straight { .. })
    }
}

fn stairs(out: &mut Surface, flight: &Flight) {
    let count = flight.len();
    for i in 0..count {
        let top = flight.top(i);
        let below = if i == 0 { 0.0 } else { flight.top(i - 1) };
        let rises = top - below > SNAP;
        let bottom = flight.bottom(i);
        let p = |line: usize, right: bool, y: f64| flight.point(line, right, y);
        out.face(&[p(i, false, top), p(i, true, top), p(i + 1, true, top), p(i + 1, false, top)], DVec3::Y);
        let under = [p(i, true, bottom), p(i, false, bottom), p(i + 1, false, bottom), p(i + 1, true, bottom)];
        out.face(&under, DVec3::NEG_Y);
        let before = flight.bottom(i.saturating_sub(1));
        if bottom - before > SNAP {
            let back = [p(i, true, before), p(i, false, before), p(i, false, bottom), p(i, true, bottom)];
            out.face(&back, flight.forward(i));
        }
        if rises {
            let front = [p(i, false, below), p(i, true, below), p(i, true, top), p(i, false, top)];
            out.face(&front, -flight.forward(i));
        }
        for right in [false, true] {
            // The wall has a corner where the step before it ends, or the riser would meet it halfway.
            let mut wall = vec![(i + 1, top), (i, top)];
            if rises && i > 0 {
                wall.push((i, below));
            }
            wall.push((i, bottom));
            // So has the underside, where the next step begins. The fan starts there, or it would begin with a
            // triangle without any area.
            let next = if i + 1 < count { flight.bottom(i + 1) } else { bottom };
            if next - bottom > SNAP {
                wall.push((i + 1, bottom));
                wall.insert(0, (i + 1, next));
            } else {
                wall.insert(0, (i + 1, bottom));
            }
            if !right {
                wall[1..].reverse();
            }
            let corners: Vec<_> = wall
                .iter()
                .map(|&(line, y)| {
                    let forward = flight.forward(line);
                    let outward = if right { forward.cross(DVec3::Y) } else { DVec3::Y.cross(forward) };
                    let across = p(line, right, 0.0) - p(i, right, 0.0);
                    // The next segment starts at u = 0 again, which the grid material never sees.
                    (p(line, right, y), outward, DVec2::new(across.length(), y))
                })
                .collect();
            out.smooth(&corners);
        }
    }
    let p = |right: bool, y: f64| flight.point(count, right, y);
    let (bottom, top) = (flight.bottom(count - 1), flight.top(count - 1));
    out.face(&[p(true, bottom), p(false, bottom), p(false, top), p(true, top)], flight.forward(count));
}

/// The outline of an archway in XY, with its middle at the origin.
pub(crate) struct Arch {
    pub half: DVec3,
    /// Half the width of the opening.
    pub reach: f64,
    /// Where the arch starts, from left to right.
    pub curve: Vec<DVec2>,
    centre_y: f64,
    /// The height of the round part.
    rise: f64,
}

impl Arch {
    pub fn new(spec: &BlockSpec) -> Self {
        let BlockShape::Archway { thickness, sides } = spec.shape else { unreachable!("only archways have an arch") };
        let half = spec.size.as_dvec3() * 0.5;
        let reach = half.x - thickness as f64;
        let crown = half.y - thickness as f64;
        // A low archway gets a flat arch instead of a half circle, and no straight legs.
        let mut rise = reach.min(crown + half.y);
        if crown + half.y - rise < SNAP {
            rise = crown + half.y;
        }
        let centre_y = if rise == crown + half.y { -half.y } else { crown - rise };
        let n = sides.next_multiple_of(2) as usize;
        let curve = (0..=n)
            .map(|i| match i {
                0 => DVec2::new(-reach, centre_y),
                i if i == n => DVec2::new(reach, centre_y),
                i if i == n / 2 => DVec2::new(0.0, crown),
                i => {
                    // Mirrored, so that both halves have the same bits.
                    let (sin, cos) = (PI * i.min(n - i) as f64 / n as f64).sin_cos();
                    let x = if i < n / 2 { -cos } else { cos };
                    DVec2::new(x * reach, centre_y + sin * rise)
                }
            })
            .collect();
        Self { half, reach, curve, centre_y, rise }
    }

    pub fn has_legs(&self) -> bool {
        self.centre_y > -self.half.y
    }

    /// Into the opening.
    fn normal(&self, at: DVec2) -> DVec3 {
        let n = DVec2::new(at.x / (self.reach * self.reach), (at.y - self.centre_y) / (self.rise * self.rise));
        (-n.normalize()).extend(0.0)
    }
}

fn archway(out: &mut Surface, arch: &Arch) {
    let h = arch.half;
    let curve = &arch.curve;
    let middle = curve.len() / 2;
    let (left, right) = (curve[0], curve[curve.len() - 1]);
    let corner = |x: f64, y: f64| DVec2::new(x * h.x, y * h.y);
    let mut flat: Vec<[DVec2; 3]> = Vec::new();
    // The legs with their foot, then a fan from each upper corner to its half of the arch.
    for (outer, top, end) in [(corner(-1., -1.), corner(-1., 1.), left), (corner(1., -1.), corner(1., 1.), right)] {
        if arch.has_legs() {
            flat.push([outer, DVec2::new(end.x, -h.y), end]);
        }
        flat.push([outer, end, top]);
    }
    for i in 0..curve.len() - 1 {
        flat.push([curve[i], curve[i + 1], corner(if i < middle { -1. } else { 1. }, 1.)]);
    }
    flat.push([curve[middle], corner(1., 1.), corner(-1., 1.)]);
    for mut triangle in flat {
        if (triangle[1] - triangle[0]).perp_dot(triangle[2] - triangle[0]) < 0.0 {
            triangle.swap(1, 2);
        }
        out.face(&triangle.map(|p| p.extend(h.z)), DVec3::Z);
        triangle.swap(1, 2);
        out.face(&triangle.map(|p| p.extend(-h.z)), DVec3::NEG_Z);
    }
    // Everything along Z, counter-clockwise around the outline.
    let mut strip = |a: DVec2, b: DVec2, normals: Option<[DVec3; 2]>| {
        let corners = [a.extend(h.z), a.extend(-h.z), b.extend(-h.z), b.extend(h.z)];
        match normals {
            None => out.face(&corners, (b - a).perp().extend(0.0).normalize() * -1.0),
            Some([na, nb]) => {
                let length = (b - a).length();
                let uv = [(0.0, h.z), (0.0, -h.z), (length, -h.z), (length, h.z)].map(DVec2::from);
                out.smooth(&[
                    (corners[0], na, uv[0]),
                    (corners[1], na, uv[1]),
                    (corners[2], nb, uv[2]),
                    (corners[3], nb, uv[3]),
                ]);
            }
        }
    };
    let (foot_left, foot_right) = (DVec2::new(left.x, -h.y), DVec2::new(right.x, -h.y));
    strip(corner(-1., -1.), foot_left, None);
    if arch.has_legs() {
        strip(foot_left, left, None);
        strip(right, foot_right, None);
    }
    for pair in curve.windows(2) {
        strip(pair[0], pair[1], Some([arch.normal(pair[0]), arch.normal(pair[1])]));
    }
    strip(foot_right, corner(1., -1.), None);
    strip(corner(1., -1.), corner(1., 1.), None);
    strip(corner(1., 1.), corner(-1., 1.), None);
    strip(corner(-1., 1.), corner(-1., -1.), None);
}

/// A flat wall with rectangular holes, as part of a [`Carved`] block.
pub(crate) struct Slab {
    /// The axes along the wall. The third is its thickness.
    axes: [usize; 2],
    low: DVec3,
    high: DVec3,
    /// Smallest and largest corner along `axes`.
    holes: Vec<(DVec2, DVec2)>,
}

/// A box with boxes cut out of it.
pub(crate) struct Carved {
    outer: (DVec3, DVec3),
    holes: Vec<(DVec3, DVec3)>,
    pub slabs: Vec<Slab>,
}

/// A box, a wall with an opening, a room or a corridor. `None` for the other shapes.
pub(crate) fn carved(spec: &BlockSpec) -> Option<Carved> {
    let half = spec.size.as_dvec3() * 0.5;
    let (low, high) = (-half, half);
    let mut out = Carved { outer: (low, high), holes: Vec::new(), slabs: Vec::new() };
    // `middle` is where x is 0, and `floor` where y is.
    let rect = |opening: Vec4, middle: f64, floor: f64| {
        let [x, y, width, height] = opening.to_array().map(f64::from);
        (DVec2::new(middle + x - width * 0.5, floor + y), DVec2::new(middle + x + width * 0.5, floor + y + height))
    };
    match &spec.shape {
        BlockShape::Box => out.slabs.push(Slab { axes: [0, 1], low, high, holes: Vec::new() }),
        BlockShape::DoorwayWall { opening } | BlockShape::WindowWall { opening } => {
            let hole = rect(*opening, 0.0, low.y);
            out.holes.push((hole.0.extend(low.z), hole.1.extend(high.z)));
            out.slabs.push(Slab { axes: [0, 1], low, high, holes: vec![hole] });
        }
        BlockShape::HollowRoom { thickness, openings } => {
            let t = DVec3::splat(*thickness as f64);
            let inner = (low + t, high - t);
            out.holes.push(inner);
            for side in [
                RoomSide::Front,
                RoomSide::Back,
                RoomSide::Left,
                RoomSide::Right,
                RoomSide::Floor,
                RoomSide::Ceiling,
            ] {
                let (across, axes, at_low) = match side {
                    RoomSide::Front => (2, [0, 1], true),
                    RoomSide::Back => (2, [0, 1], false),
                    RoomSide::Left => (0, [2, 1], true),
                    RoomSide::Right => (0, [2, 1], false),
                    RoomSide::Floor => (1, [0, 2], true),
                    RoomSide::Ceiling => (1, [0, 2], false),
                };
                let mut slab = Slab { axes, low, high, holes: Vec::new() };
                if at_low {
                    slab.high[across] = inner.0[across];
                } else {
                    slab.low[across] = inner.1[across];
                }
                for hole in openings.iter().filter(|o| o.side == side) {
                    let (from, to) = rect(hole.opening, 0.0, inner.0[axes[1]]);
                    let (mut a, mut b) = (slab.low, slab.high);
                    (a[axes[0]], a[axes[1]]) = (from.x, from.y);
                    (b[axes[0]], b[axes[1]]) = (to.x, to.y);
                    out.holes.push((a, b));
                    slab.holes.push((from, to));
                }
                out.slabs.push(slab);
            }
        }
        BlockShape::Corridor { thickness } => {
            let t = *thickness as f64;
            out.holes.push((DVec3::new(low.x + t, low.y + t, low.z), DVec3::new(high.x - t, high.y - t, high.z)));
            for (axes, across) in [([2, 1], 0), ([0, 2], 1)] {
                let (mut first, mut second) = (high, low);
                first[across] = low[across] + t;
                second[across] = high[across] - t;
                out.slabs.push(Slab { axes, low, high: first, holes: Vec::new() });
                out.slabs.push(Slab { axes, low: second, high, holes: Vec::new() });
            }
        }
        _ => return None,
    }
    Some(out)
}

/// Sorted edges from `low` to `high`, with those that nearly meet joined into one.
fn lines(low: f64, high: f64, between: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut all: Vec<f64> = between.filter(|v| *v > low + SNAP && *v < high - SNAP).collect();
    all.sort_by(f64::total_cmp);
    let mut out = vec![low];
    for v in all {
        if v - out[out.len() - 1] > SNAP {
            out.push(v);
        }
    }
    out.push(high);
    out
}

impl Carved {
    /// The edges along each axis, and whether a cell between them is solid.
    fn grid(&self) -> ([Vec<f64>; 3], Vec<bool>) {
        let axes = [0, 1, 2]
            .map(|a| lines(self.outer.0[a], self.outer.1[a], self.holes.iter().flat_map(|h| [h.0[a], h.1[a]])));
        let mut solid = Vec::new();
        for z in axes[2].windows(2) {
            for y in axes[1].windows(2) {
                for x in axes[0].windows(2) {
                    let middle = DVec3::new(x[0] + x[1], y[0] + y[1], z[0] + z[1]) * 0.5;
                    solid.push(!self.holes.iter().any(|h| middle.cmpgt(h.0).all() && middle.cmplt(h.1).all()));
                }
            }
        }
        (axes, solid)
    }

    /// Holes may not leave an edge or a corner where the solid only touches itself.
    fn check(&self) -> Result<(), ShapeError> {
        let (axes, solid) = self.grid();
        if !solid.contains(&true) {
            return Err(ShapeError::NothingLeft);
        }
        let n = [0, 1, 2].map(|a| axes[a].len() - 1);
        let at = |c: [usize; 3]| (0..3).all(|a| (1..=n[a]).contains(&c[a])) && solid[index(c.map(|v| v - 1), n)];
        for z in 0..=n[2] {
            for y in 0..=n[1] {
                for x in 0..=n[0] {
                    // The eight cells around a corner: the solid ones hang together by their faces, and so
                    // do the empty ones, exactly when the surface is one sheet there.
                    let mask = (0..8)
                        .filter(|i| at([x + (i & 1), y + (i >> 1 & 1), z + (i >> 2 & 1)]))
                        .fold(0u8, |mask, i| mask | 1 << i);
                    if !hangs_together(mask) || !hangs_together(!mask) {
                        return Err(ShapeError::OpeningsTouch);
                    }
                }
            }
        }
        Ok(())
    }

    fn surface(&self, out: &mut Surface) {
        self.surface_without(out, None);
    }

    /// Leaves out the outer faces towards ±Y when `open` is ±1.
    fn surface_without(&self, out: &mut Surface, open: Option<f64>) {
        let (axes, solid) = self.grid();
        let n = [0, 1, 2].map(|a| axes[a].len() - 1);
        for (i, _) in solid.iter().enumerate().filter(|(_, s)| **s) {
            let cell = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
            for axis in 0..3 {
                for up in [false, true] {
                    let edge = if up { n[axis] - 1 } else { 0 };
                    if cell[axis] != edge {
                        let mut next = cell;
                        next[axis] = if up { cell[axis] + 1 } else { cell[axis] - 1 };
                        if solid[index(next, n)] {
                            continue;
                        }
                    } else if axis == 1 && open == Some(if up { 1.0 } else { -1.0 }) {
                        continue;
                    }
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let mut corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(du, dv)| {
                        let mut p = DVec3::ZERO;
                        p[axis] = axes[axis][cell[axis] + up as usize];
                        p[u] = axes[u][cell[u] + du];
                        p[v] = axes[v][cell[v] + dv];
                        p
                    });
                    let mut normal = DVec3::ZERO;
                    normal[axis] = 1.0;
                    if !up {
                        corners.reverse();
                        normal = -normal;
                    }
                    out.face(&corners, normal);
                }
            }
        }
    }

    /// The largest boxes that fit into the walls. They overlap, and together they are the solid.
    pub fn boxes(&self) -> Vec<(DVec3, DVec3)> {
        let mut out = Vec::new();
        for slab in &self.slabs {
            let [u, v] = slab.axes;
            let us = lines(slab.low[u], slab.high[u], slab.holes.iter().flat_map(|h| [h.0.x, h.1.x]));
            let vs = lines(slab.low[v], slab.high[v], slab.holes.iter().flat_map(|h| [h.0.y, h.1.y]));
            // Which rows a hole blocks in each column. At most 32 holes make 65 rows.
            let blocked: Vec<u128> = us
                .windows(2)
                .map(|x| {
                    let x = (x[0] + x[1]) * 0.5;
                    vs.windows(2).enumerate().fold(0, |mask, (row, y)| {
                        let y = (y[0] + y[1]) * 0.5;
                        let hit = slab.holes.iter().any(|h| x > h.0.x && x < h.1.x && y > h.0.y && y < h.1.y);
                        mask | (hit as u128) << row
                    })
                })
                .collect();
            for from in 0..blocked.len() {
                let mut mask = 0;
                for to in from..blocked.len() {
                    mask |= blocked[to];
                    let mut row = 0;
                    while row < vs.len() - 1 {
                        if mask >> row & 1 == 1 {
                            row += 1;
                            continue;
                        }
                        let first = row;
                        while row < vs.len() - 1 && mask >> row & 1 == 0 {
                            row += 1;
                        }
                        let run = (1u128 << row) - (1u128 << first);
                        let grows = (from > 0 && blocked[from - 1] & run == 0)
                            || (to + 1 < blocked.len() && blocked[to + 1] & run == 0);
                        if !grows {
                            let (mut low, mut high) = (slab.low, slab.high);
                            (low[u], high[u]) = (us[from], us[to + 1]);
                            (low[v], high[v]) = (vs[first], vs[row]);
                            out.push((low, high));
                        }
                    }
                }
            }
        }
        out
    }
}

fn index(cell: [usize; 3], n: [usize; 3]) -> usize {
    cell[0] + n[0] * (cell[1] + n[1] * cell[2])
}

/// Whether the cells of a 2 × 2 × 2 block are one piece, joined by faces.
fn hangs_together(mask: u8) -> bool {
    let mut seen = mask.isolate_lowest_one();
    loop {
        let x = (seen & 0x55) << 1 | (seen & 0xaa) >> 1;
        let y = (seen & 0x33) << 2 | (seen & 0xcc) >> 2;
        let z = seen.rotate_left(4);
        let next = seen | (x | y | z) & mask;
        if next == seen {
            return seen == mask;
        }
        seen = next;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::RoomOpening;

    /// The same numbers on every machine.
    pub(crate) struct Random(pub u64);

    impl Random {
        pub fn unit(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 40) as f32) / (1u64 << 24) as f32
        }
        pub fn from(&mut self, low: f32, high: f32) -> f32 {
            low + (high - low) * self.unit()
        }
        pub fn whole(&mut self, low: u16, high: u16) -> u16 {
            low + (self.unit() * (high - low + 1) as f32) as u16
        }
        fn size(&mut self) -> Vec3 {
            // From centimetres to a large hall, evenly over the orders of magnitude.
            Vec3::from_array([0; 3].map(|_| 0.06 * 800f32.powf(self.unit())))
        }
    }

    pub(crate) fn spec(shape: BlockShape, size: [f32; 3]) -> BlockSpec {
        BlockSpec { shape, size: Vec3::from_array(size) }
    }

    fn opening_in(random: &mut Random, width: f32, height: f32) -> Vec4 {
        let (w, h) = (random.from(0.2, 1.0) * width, random.from(0.2, 1.0) * height);
        let (w, h) = (w.max(0.012), h.max(0.012));
        let x = random.from(-0.5, 0.5) * (width - w);
        let y = if random.unit() < 0.5 { 0.0 } else { random.unit() * (height - h) };
        Vec4::new(x, y, w, h)
    }

    /// The `i`-th of the 13 shapes with random parameters.
    pub(crate) fn random_spec(kind: usize, random: &mut Random) -> BlockSpec {
        let size = random.size();
        let sides = random.whole(3, 64);
        let smallest = size.min_element();
        let shape = match kind {
            0 => BlockShape::Box,
            1 => BlockShape::Sphere { sides },
            2 => BlockShape::Cylinder { sides },
            3 => BlockShape::Capsule { sides },
            4 => BlockShape::Wedge,
            5 => BlockShape::LinearStairs {
                steps: random.whole(1, ((size.y.min(size.z) / 0.011) as u16).clamp(1, 60)),
                open: random.unit() < 0.5,
            },
            6 => {
                let steps = random.whole(1, ((size.y / 0.011) as u16).clamp(1, 40));
                let sign = if random.unit() < 0.5 { -1.0 } else { 1.0 };
                BlockShape::CurvedStairs {
                    steps,
                    angle: sign * random.from(5.0, LARGEST_ANGLE),
                    inner_radius: random.from(0.6, 3.0),
                    open: random.unit() < 0.5,
                }
            }
            7 => BlockShape::Archway { thickness: size.x.min(size.y) * random.from(0.17, 0.4), sides },
            8 => BlockShape::DoorwayWall { opening: opening_in(random, size.x, size.y) },
            9 => BlockShape::WindowWall { opening: opening_in(random, size.x, size.y) },
            10 => {
                let thickness = smallest * random.from(0.17, 0.35);
                let inner = size - Vec3::splat(2.0 * thickness);
                let openings = [
                    (RoomSide::Front, inner.x, inner.y),
                    (RoomSide::Back, inner.x, inner.y),
                    (RoomSide::Left, inner.z, inner.y),
                    (RoomSide::Right, inner.z, inner.y),
                    (RoomSide::Floor, inner.x, inner.z),
                    (RoomSide::Ceiling, inner.x, inner.z),
                ];
                let openings = openings
                    .into_iter()
                    .filter(|(_, w, h)| random.unit() < 0.4 && w.min(*h) > 0.07)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|(side, w, h)| {
                        // Not up to every edge at once, or nothing is left between two sides.
                        let opening = opening_in(random, w * 0.9, h * 0.9);
                        RoomOpening { side, opening }
                    })
                    .collect();
                BlockShape::HollowRoom { thickness, openings }
            }
            11 => BlockShape::Corridor { thickness: size.x.min(size.y) * random.from(0.17, 0.4) },
            _ => BlockShape::Pillar {
                sides,
                base: if random.unit() < 0.3 { 0.0 } else { size.y * random.from(0.17, 0.4) },
                capital: if random.unit() < 0.3 { 0.0 } else { size.y * random.from(0.17, 0.4) },
            },
        };
        BlockSpec { shape, size }
    }

    /// Checks the surface after joining equal positions: each edge has one triangle on either side, each
    /// vertex has one fan, normals look out, and the enclosed volume is positive. Returns the volume.
    pub(crate) fn assert_closed(spec: &BlockSpec) -> f64 {
        let mesh = spec.mesh();
        assert_eq!(check(spec), Ok(()), "{spec:?}");
        assert_eq!(mesh.validate(), Ok(()), "{spec:?}");
        assert!(!mesh.is_empty(), "{spec:?}");
        let mut places = HashMap::new();
        let welded: Vec<usize> = mesh
            .positions
            .iter()
            .map(|p| {
                let count = places.len();
                *places.entry(p.to_array().map(f32::to_bits)).or_insert(count)
            })
            .collect();
        let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
        let mut around: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
        let mut volume = 0.0;
        // An instance scale can flatten a coarse round mesh until a smooth normal leans over its facet.
        let round = matches!(
            spec.shape,
            BlockShape::Sphere { .. } | BlockShape::Cylinder { .. } | BlockShape::Capsule { .. }
        );
        let squashed = round && canonical_spec(spec) != *spec;
        for corners in &mesh.indices {
            let v = corners.map(|c| welded[c as usize]);
            let [a, b, c] = corners.map(|c| mesh.positions[c as usize].as_dvec3());
            let area = (b - a).cross(c - a);
            assert!(area.length() > 0.0, "a flat triangle in {spec:?}: {a} {b} {c}");
            for corner in corners {
                let normal = mesh.normals[*corner as usize].as_dvec3();
                assert!((normal.length() - 1.0).abs() < 1e-3, "{spec:?}");
                assert!(squashed || normal.dot(area) > 0.0, "a normal looks in at {spec:?}: {a} {b} {c}");
            }
            volume += a.dot(b.cross(c)) / 6.0;
            for i in 0..3 {
                *edges.entry((v[i], v[(i + 1) % 3])).or_default() += 1;
                let twice = around.entry(v[i]).or_default().insert(v[(i + 1) % 3], v[(i + 2) % 3]);
                assert_eq!(twice, None, "two triangles on one side of an edge in {spec:?}");
            }
        }
        for ((a, b), count) in &edges {
            assert_eq!((*count, edges.get(&(*b, *a))), (1, Some(&1)), "an open edge in {spec:?}");
        }
        for fan in around.values() {
            let first = *fan.keys().next().unwrap();
            let (mut at, mut turns) = (first, 0);
            loop {
                at = fan[&at];
                turns += 1;
                if at == first {
                    break;
                }
            }
            assert_eq!(turns, fan.len(), "two sheets meet in a point of {spec:?}");
        }
        assert!(volume > 0.0, "{spec:?} is inside out");
        volume
    }

    #[test]
    fn all_shapes_are_closed_manifolds() {
        let mut random = Random(7);
        let mut kinds = [0; 13];
        for i in 0..416 {
            let spec = random_spec(i % 13, &mut random);
            assert_closed(&spec);
            assert_closed(&canonical_spec(&spec));
            kinds[i % 13] += 1;
        }
        assert_eq!(kinds, [32; 13]);
    }

    #[test]
    fn extreme_parameters_are_closed_too() {
        let whole = Vec4::new(0.0, 0.0, 2.0, 3.0);
        let small = SMALLEST;
        for s in [
            spec(BlockShape::Box, [small, LARGEST, small]),
            spec(BlockShape::Sphere { sides: 3 }, [0.01, 50.0, 0.01]),
            spec(BlockShape::Sphere { sides: 256 }, [1.0, 1.0, 1.0]),
            spec(BlockShape::Cylinder { sides: 3 }, [1.0, 1.0, 1.0]),
            spec(BlockShape::Cylinder { sides: 256 }, [0.05, 100.0, 0.05]),
            // As wide as it is high, and flatter than wide.
            spec(BlockShape::Capsule { sides: 16 }, [1.0, 1.0, 1.0]),
            spec(BlockShape::Capsule { sides: 3 }, [4.0, 0.2, 1.0]),
            spec(BlockShape::LinearStairs { steps: 1, open: false }, [1.0, 0.2, 0.3]),
            spec(BlockShape::LinearStairs { steps: 1, open: true }, [1.0, 0.2, 0.3]),
            spec(BlockShape::LinearStairs { steps: 2, open: true }, [1.0, 0.4, 0.6]),
            spec(BlockShape::CurvedStairs { steps: 1, angle: 350.0, inner_radius: small, open: true }, [1.0, 0.2, 0.0]),
            spec(BlockShape::LinearStairs { steps: 512, open: false }, [1.0, 5.12, 5.12]),
            spec(BlockShape::CurvedStairs { steps: 1, angle: 350.0, inner_radius: small, open: false }, [1.0, 0.2, 0.0]),
            spec(BlockShape::CurvedStairs { steps: 1, angle: -1.0, inner_radius: 1.0, open: false }, [1.0, 0.2, 0.0]),
            spec(BlockShape::CurvedStairs { steps: 200, angle: 350.0, inner_radius: 0.1, open: false }, [5.0, 30.0, 0.0]),
            spec(BlockShape::Archway { thickness: small, sides: 3 }, [0.03, 0.02, 0.5]),
            spec(BlockShape::Archway { thickness: 0.3, sides: 256 }, [8.0, 1.0, 0.5]),
            // Exactly a half circle down to the ground.
            spec(BlockShape::Archway { thickness: 0.25, sides: 12 }, [2.5, 1.25, 0.5]),
            spec(BlockShape::DoorwayWall { opening: whole }, [2.02, 3.0, 0.2]),
            spec(BlockShape::WindowWall { opening: Vec4::new(0.0, 0.0, 2.0, 1.0) }, [2.0, 3.0, 0.2]),
            spec(BlockShape::WindowWall { opening: Vec4::new(-0.5, 1.0, 1.0, 1.0) }, [2.0, 3.0, 0.2]),
            spec(BlockShape::HollowRoom { thickness: 1.0, openings: vec![] }, [2.01, 2.01, 2.01]),
            spec(BlockShape::Corridor { thickness: small }, [0.03, 0.03, 100.0]),
            spec(BlockShape::Pillar { sides: 3, base: 0.0, capital: 0.0 }, [1.0, 3.0, 5.0]),
            spec(BlockShape::Pillar { sides: 5, base: small, capital: 2.98 }, [0.5, 3.0, 5.0]),
        ] {
            assert_closed(&s);
            assert_closed(&canonical_spec(&s));
        }
        // Every side of a room open up to its edges leaves its twelve beams.
        let sides = [(RoomSide::Front, 3.0, 2.0), (RoomSide::Back, 3.0, 2.0), (RoomSide::Left, 4.0, 2.0)];
        let more = [(RoomSide::Right, 4.0, 2.0), (RoomSide::Floor, 3.0, 4.0), (RoomSide::Ceiling, 3.0, 4.0)];
        let openings = sides
            .into_iter()
            .chain(more)
            .map(|(side, w, h)| RoomOpening { side, opening: Vec4::new(0.0, 0.0, w, h) })
            .collect();
        let cage = spec(BlockShape::HollowRoom { thickness: 0.5, openings }, [4.0, 3.0, 5.0]);
        let volume = assert_closed(&cage);
        assert!((volume - (60.0 - 24.0 - 0.5 * 2.0 * (6.0 + 8.0 + 12.0))).abs() < 1e-3, "{volume}");
    }

    #[test]
    fn shapes_that_make_no_solid_say_why() {
        let wall = |x, y, w, h| BlockShape::DoorwayWall { opening: Vec4::new(x, y, w, h) };
        let room = |t, holes: &[(RoomSide, [f32; 4])]| BlockShape::HollowRoom {
            thickness: t,
            openings: holes
                .iter()
                .map(|(side, o)| RoomOpening { side: *side, opening: Vec4::from_array(*o) })
                .collect(),
        };
        let front = RoomSide::Front;
        let corners = [(front, [-0.5, 0.0, 1.0, 1.0]), (front, [0.5, 1.0, 1.0, 1.0])];
        for (shape, size, text) in [
            (wall(0.0, 0.0, 3.0, 2.0), [2.0, 3.0, 0.2], "opening 0 is 3 × 2 m and reaches outside its wall of 2 × 3 m"),
            (wall(0.8, 0.0, 1.0, 2.0), [2.0, 3.0, 0.2], "reaches outside"),
            (wall(0.0, -0.1, 1.0, 2.0), [2.0, 3.0, 0.2], "reaches outside"),
            (wall(0.0, 0.0, 2.0, 3.0), [2.0, 3.0, 0.2], "nothing of the wall"),
            (wall(0.0, 0.0, 0.0, 2.0), [2.0, 3.0, 0.2], "the width of an opening is 0 m"),
            (wall(0.0, f32::NAN, 1.0, 2.0), [2.0, 3.0, 0.2], "an opening is not a finite number"),
            (room(1.0, &[]), [2.0, 3.0, 4.0], "walls of 1 m leave no room"),
            (room(0.2, &corners), [3.0, 3.0, 3.0], "meet at a corner only"),
            (room(0.2, &[(front, [0.0, 0.0, 1.0, 1.0]); 33]), [3.0, 3.0, 3.0], "33 openings"),
            (BlockShape::Corridor { thickness: 1.0 }, [2.0, 3.0, 4.0], "leave no room"),
            (BlockShape::Archway { thickness: 0.5, sides: 8 }, [1.0, 3.0, 4.0], "leave no room"),
            (BlockShape::Box, [0.0, 1.0, 1.0], "the width is 0 m"),
            (BlockShape::Box, [1.0, -1.0, 1.0], "the height is -1 m"),
            (BlockShape::Box, [1.0, 1.0, f32::INFINITY], "the depth is not a finite number"),
            (BlockShape::Sphere { sides: 2 }, [1.0; 3], "2 sides"),
            (BlockShape::LinearStairs { steps: 0, open: false }, [1.0; 3], "0 steps"),
            (BlockShape::LinearStairs { steps: 200, open: false }, [1.0; 3], "the height of a step"),
            (BlockShape::CurvedStairs { steps: 3, angle: 360.0, inner_radius: 1.0, open: false }, [1.0; 3], "the angle is 360"),
            (BlockShape::CurvedStairs { steps: 3, angle: 90.0, inner_radius: 0.0, open: false }, [1.0; 3], "the inner radius"),
            (BlockShape::Pillar { sides: 8, base: 0.5, capital: 0.5 }, [1.0; 3], "leave no shaft"),
        ] {
            let spec = spec(shape, size);
            let message = check(&spec).expect_err(&format!("{spec:?}")).to_string();
            assert!(message.contains(text), "{message:?} should say {text:?}");
            assert!(spec.mesh().is_empty() && spec.collider().pieces.is_empty(), "{spec:?}");
            assert_eq!(spec.canonical(), (BlockKey::default(), Vec3::ONE));
            assert_eq!(spec.distance().at(Vec3::ZERO), f32::INFINITY);
        }
    }

    #[test]
    fn boxes_share_one_key() {
        let mut random = Random(3);
        let (key, scale) = BlockSpec::default().canonical();
        assert_eq!((key.shape, key.size, scale), (0, [1000; 3], Vec3::ONE));
        for _ in 0..1000 {
            let spec = BlockSpec { shape: BlockShape::Box, size: random.size() };
            assert_eq!(spec.canonical(), (key.clone(), spec.size));
        }
        assert_eq!(canonical_spec(&BlockSpec::default()).mesh().indices.len(), 12);
    }

    #[test]
    fn a_key_names_one_mesh_and_the_scale_fits_it() {
        let mut random = Random(11);
        let mut keys: HashMap<BlockKey, BlockSpec> = HashMap::new();
        for i in 0..390 {
            let spec = random_spec(i % 13, &mut random);
            let (key, scale) = spec.canonical();
            let cooked = canonical_spec(&spec);
            assert_eq!(key.shape as usize, i % 13);
            // Cooking it again names the same mesh, at its own size.
            assert_eq!(cooked.canonical(), (key.clone(), Vec3::ONE), "{spec:?}");
            let (low, high) = cooked.mesh().bounds().unwrap();
            let (exact_low, exact_high) = spec.mesh().bounds().unwrap();
            let off = (low * scale - exact_low).abs().max((high * scale - exact_high).abs()).max_element();
            assert!(off < 0.0015 + 1e-5 * spec.size.max_element(), "{spec:?} is {off} m off");
            if let Some(other) = keys.insert(key, cooked.clone()) {
                assert_eq!(other, cooked);
            }
        }
        // Less than half a millimetre makes no new mesh, and the order of a room's openings neither.
        let door = |x| spec(BlockShape::DoorwayWall { opening: Vec4::new(x, 0.0, 1.0, 2.0) }, [3.0, 2.5, 0.2]);
        assert_eq!(door(0.5).canonical().0, door(0.5003).canonical().0);
        assert_ne!(door(0.5).canonical().0, door(0.501).canonical().0);
        let holes = [RoomSide::Front, RoomSide::Left]
            .map(|side| RoomOpening { side, opening: Vec4::new(0.0, 0.0, 1.0, 2.0) });
        let room = |openings: Vec<_>| spec(BlockShape::HollowRoom { thickness: 0.2, openings }, [4.0, 3.0, 4.0]);
        assert_eq!(room(holes.to_vec()).canonical(), room(vec![holes[1], holes[0]]).canonical());
    }

    #[test]
    fn shapes_stand_where_the_table_says() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-3 * b.abs().max(1.0), "{a} is not {b}");
        let bounds = |s: &BlockSpec| s.mesh().bounds().unwrap();
        // Stairs start at the first step's lower edge and climb towards -Z.
        let stairs = spec(BlockShape::LinearStairs { steps: 10, open: false }, [2.0, 1.7, 3.0]);
        assert_eq!(bounds(&stairs), (Vec3::new(-1.0, 0.0, -3.0), Vec3::new(1.0, 1.7, 0.0)));
        near(assert_closed(&stairs), 2.0 * 1.7 * 3.0 * 0.55);
        // Each step of open ones is two rises thick, but for the first, which stands on the ground.
        let open = spec(BlockShape::LinearStairs { steps: 10, open: true }, [2.0, 1.7, 3.0]);
        assert_eq!(bounds(&open), bounds(&stairs));
        near(assert_closed(&open), 2.0 * 0.3 * 0.17 * 19.0);
        assert_ne!(open.canonical().0, stairs.canonical().0);
        // A quarter turn to the left ends with its middle at (-r, h, -r).
        let left = spec(BlockShape::CurvedStairs { steps: 9, angle: 90.0, inner_radius: 1.0, open: false }, [2.0, 1.8, 0.0]);
        let (low, high) = bounds(&left);
        assert!(low.abs_diff_eq(Vec3::new(-2.0, 0.0, -3.0), 1e-5), "{low}");
        assert!(high.abs_diff_eq(Vec3::new(1.0, 1.8, 0.0), 1e-5), "{high}");
        let right = spec(BlockShape::CurvedStairs { steps: 9, angle: -90.0, inner_radius: 1.0, open: false }, [2.0, 1.8, 0.0]);
        near(assert_closed(&left), assert_closed(&right));
        near(bounds(&right).1.x as f64, 2.0);
        near(assert_closed(&spec(BlockShape::Wedge, [2.0, 1.0, 4.0])), 4.0);
        let wall = |opening| spec(BlockShape::WindowWall { opening }, [4.0, 3.0, 0.5]);
        near(assert_closed(&wall(Vec4::new(1.0, 1.0, 1.0, 1.0))), 5.5);
        near(assert_closed(&spec(BlockShape::Corridor { thickness: 0.5 }, [3.0, 3.0, 2.0])), 10.0);
        let room = spec(BlockShape::HollowRoom { thickness: 0.5, openings: vec![] }, [3.0, 3.0, 3.0]);
        near(assert_closed(&room), 19.0);
        let pillar = spec(BlockShape::Pillar { sides: 32, base: 0.2, capital: 0.3 }, [1.0, 3.0, 1.0]);
        assert_eq!(bounds(&pillar), (Vec3::new(-0.5, -1.5, -0.5), Vec3::new(0.5, 1.5, 0.5)));
        // A prism of 32 sides fills this much of its circle.
        let shaft = 16.0 * (TAU / 32.0).sin() * (0.5 * SHAFT as f64).powi(2);
        near(assert_closed(&pillar), 0.5 + 2.5 * shaft);
    }

    #[test]
    fn common_blocks_stay_under_a_thousand_triangles() {
        for shape in [
            BlockShape::Cylinder { sides: 32 },
            BlockShape::LinearStairs { steps: 64, open: false },
            BlockShape::CurvedStairs { steps: 24, angle: 180.0, inner_radius: 1.0, open: false },
            BlockShape::Archway { thickness: 0.3, sides: 32 },
            BlockShape::HollowRoom {
                thickness: 0.2,
                openings: vec![RoomOpening { side: RoomSide::Front, opening: Vec4::new(0.0, 0.0, 1.0, 2.0) }],
            },
            BlockShape::Pillar { sides: 32, base: 0.2, capital: 0.2 },
        ] {
            let count = spec(shape.clone(), [4.0, 3.0, 4.0]).mesh().indices.len();
            assert!(count < 1000, "{shape:?} has {count}");
        }
    }
}
