//! How much of a thing is below a surface of water, and what the water does to it there: it carries it, slows it down, and
//! takes it along.
//!
//! The part below the surface is cut off side by side, as in "Exact Buoyancy for Polyhedra" by Erin Catto (Game Programming
//! Gems 6). Only `+`, `-`, `*`, `/` and `sqrt` in 64 bits are used, so the bits are the same everywhere.

use glam::{DMat3, DQuat, DVec2, DVec3};
use horizon_mesh3d::convex::below;
use rapier3d::math::Pose;
use rapier3d::parry::shape::Shape;

use crate::convert::{quat, vec3};

/// Kilograms of a cubic metre of water.
pub const DENSITY: f64 = 1000.0;
/// How hard water pushes against a side that moves straight against it, by so many times the square of the speed. A side in front
/// and one behind have half of it each. The same along a side.
const FAST: f64 = 0.27;
const RUBS_FAST: f64 = 0.004;
/// What is slower than about `CREEPS` metres a second is held by so many metres a second beside that, across and along a side. In
/// real water a raft goes on creeping for minutes. Here it comes to rest and can sleep.
const SLOW: f64 = 0.15;
const RUBS_SLOW: f64 = 0.13;
const CREEPS: f64 = 0.1;
/// Along a side at any speed.
const RUBS: f64 = 0.02;
/// Whatever goes up and down makes waves, and they take its swing away. 1 would stop it before it has swung once.
const RINGS: f64 = 0.35;
/// The most pieces that a side is cut into each way, and cells between which the height of the waves is known below a thing.
const MOST: usize = 6;
/// Round things have 12 sides, and limbs 8. They are so much wider that their volume stays the same, and the round ends of a
/// capsule so much higher.
const TWELFTHS: [[f64; 2]; 12] = [
    [1.0, 0.0],
    [ROOT_3, 0.5],
    [0.5, ROOT_3],
    [0.0, 1.0],
    [-0.5, ROOT_3],
    [-ROOT_3, 0.5],
    [-1.0, 0.0],
    [-ROOT_3, -0.5],
    [-0.5, -ROOT_3],
    [0.0, -1.0],
    [0.5, -ROOT_3],
    [ROOT_3, -0.5],
];
const EIGHTHS: [[f64; 2]; 8] =
    [[1.0, 0.0], [ROOT_2, ROOT_2], [0.0, 1.0], [-ROOT_2, ROOT_2], [-1.0, 0.0], [-ROOT_2, -ROOT_2], [0.0, -1.0], [ROOT_2, -ROOT_2]];
/// Half the root of three, and of two.
const ROOT_3: f64 = 0.866_025_403_784_438_6;
const ROOT_2: f64 = std::f64::consts::FRAC_1_SQRT_2;
const WIDER_12: f64 = 1.023_326_707_946_488_5;
const WIDER_8: f64 = 1.053_907_365_1;
const HIGHER_8: f64 = 1.171_572_9;

/// The surface of water below and above one thing. Heights and places are seen from the middle of the body's mass.
pub struct Surface {
    low: DVec2,
    cell: DVec2,
    /// 0 when it is flat.
    cells: [usize; 2],
    heights: [[f64; MOST + 1]; MOST + 1],
    /// Metres of a side between which waves may bend.
    piece: f64,
    /// Metres a second in which the water moves around the thing.
    pub flow: DVec3,
}

impl Surface {
    pub fn flat(height: f64) -> Self {
        let mut heights = [[0.0; MOST + 1]; MOST + 1];
        heights[0][0] = height;
        Self { low: DVec2::ZERO, cell: DVec2::ONE, cells: [0; 2], heights, piece: f64::INFINITY, flow: DVec3::ZERO }
    }

    /// With waves, over the rectangle from `low` to `high`. `piece` is a length on which no wave bends much.
    pub fn waves(low: DVec2, high: DVec2, piece: f64, height: impl Fn(DVec2) -> f64) -> Self {
        let size = (high - low).max(DVec2::splat(1.0e-6));
        let cells = [pieces(size.x, piece), pieces(size.y, piece)];
        let cell = size / DVec2::new(cells[0] as f64, cells[1] as f64);
        let mut heights = [[0.0; MOST + 1]; MOST + 1];
        for (z, row) in heights.iter_mut().enumerate().take(cells[1] + 1) {
            for (x, at) in row.iter_mut().enumerate().take(cells[0] + 1) {
                *at = height(low + cell * DVec2::new(x as f64, z as f64));
            }
        }
        Self { low, cell, cells, heights, piece, flow: DVec3::ZERO }
    }

    pub fn is_flat(&self) -> bool {
        self.cells[0] == 0
    }

    pub fn height(&self, place: DVec3) -> f64 {
        if self.is_flat() {
            return self.heights[0][0];
        }
        let at = (DVec2::new(place.x, place.z) - self.low) / self.cell;
        let find = |at: f64, cells: usize| {
            let cell = (at.max(0.0) as usize).min(cells - 1);
            (cell, (at - cell as f64).clamp(0.0, 1.0))
        };
        let ((x, along), (z, across)) = (find(at.x, self.cells[0]), find(at.y, self.cells[1]));
        let row = |z: usize| self.heights[z][x] + (self.heights[z][x + 1] - self.heights[z][x]) * along;
        let (near, far) = (row(z), row(z + 1));
        near + (far - near) * across
    }

    fn highest(&self) -> f64 {
        let rows = self.heights.iter().take(self.cells[1] + 1);
        rows.flat_map(|row| &row[..=self.cells[0]]).fold(f64::NEG_INFINITY, |most, height| most.max(*height))
    }
}

fn pieces(length: f64, piece: f64) -> usize {
    // What isn't a number is one piece.
    (length / piece).ceil().clamp(1.0, MOST as f64) as usize
}

/// By how many metres a second each square metre of a side is held that goes straight against the water, and one that goes along
/// it, by the square of the speed.
fn across(square: f64) -> f64 {
    SLOW * creeps(square) + FAST * square.sqrt()
}

fn along(square: f64) -> f64 {
    RUBS + RUBS_SLOW * creeps(square) + RUBS_FAST * square.sqrt()
}

fn creeps(square: f64) -> f64 {
    1.0 / (1.0 + square / (CREEPS * CREEPS))
}

/// A symmetric table of 6 by 6, first for the way and then for the turn.
#[derive(Clone, Copy, Debug, Default)]
struct Six {
    way: DMat3,
    /// Rows for the way, columns for the turn.
    both: DMat3,
    turn: DMat3,
}

fn outer(a: DVec3, b: DVec3) -> DMat3 {
    DMat3::from_cols(a * b.x, a * b.y, a * b.z)
}

impl Six {
    fn add(&mut self, other: &Self) {
        self.way += other.way;
        self.both += other.both;
        self.turn += other.turn;
    }

    fn of(&self, [way, turn]: [DVec3; 2]) -> [DVec3; 2] {
        [self.way * way + self.both * turn, self.both.transpose() * way + self.turn * turn]
    }

    /// Whatever moves along `normal` on this side is held by so much for each square metre.
    fn hold_side(&mut self, normal: DVec3, sums: &Sums, by: f64) {
        let turns = DMat3::from_cols(DVec3::X.cross(normal), DVec3::Y.cross(normal), DVec3::Z.cross(normal));
        self.way += outer(normal, normal) * (sums.area * by);
        self.both += outer(normal, sums.first.cross(normal)) * by;
        self.turn += turns * sums.second * turns.transpose() * by;
    }

    /// Whatever moves in any way.
    fn hold_all(&mut self, sums: &Sums, by: f64) {
        let DVec3 { x, y, z } = sums.first * by;
        self.way += DMat3::from_diagonal(DVec3::splat(sums.area * by));
        self.both += DMat3::from_cols(DVec3::new(0.0, -z, y), DVec3::new(z, 0.0, -x), DVec3::new(-y, x, 0.0));
        let all = sums.second.x_axis.x + sums.second.y_axis.y + sums.second.z_axis.z;
        self.turn += (DMat3::from_diagonal(DVec3::splat(all)) - sums.second) * by;
    }
}

/// An area, and the sums over it of the places and of the products of their parts.
#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    area: f64,
    first: DVec3,
    second: DMat3,
}

impl Sums {
    fn add(&mut self, other: &Self, by: f64) {
        self.area += other.area * by;
        self.first += other.first * by;
        self.second += other.second * by;
    }

    fn at(place: DVec3, area: f64) -> Self {
        Self { area, first: place * area, second: outer(place, place) * area }
    }
}

/// The point of a body that is deepest in the water, or next to it.
#[derive(Clone, Copy, Debug)]
pub struct Lowest {
    /// Metres above the surface. Below 0 it is in the water.
    pub above: f64,
    /// Seen from the middle of the body's mass.
    pub place: DVec3,
    /// How fast the water goes up there.
    pub rises: f64,
    /// The number of the water.
    pub water: usize,
}

/// What water does to one body in one step.
pub struct Wet<'a> {
    /// The middle of the body's mass in the world.
    middle: DVec3,
    /// How fast it goes and turns.
    moves: [DVec3; 2],
    /// How much of its room the body fills. A limb has a capsule that is thinner than itself.
    fills: f64,
    /// How strongly gravity pulls down, and seconds.
    pull: f64,
    dt: f64,
    points: &'a mut Vec<(DVec3, f64)>,
    /// Cubic metres below the surface, and the sum of their places.
    volume: f64,
    places: DVec3,
    /// By how many newtons it is held for each metre a second against the water, and that many times how fast the water is.
    holds: Six,
    along: [DVec3; 2],
    /// Whether a part of it is in and another out.
    pub crosses: bool,
    pub lowest: Option<Lowest>,
}

impl<'a> Wet<'a> {
    pub fn new(middle: DVec3, moves: [DVec3; 2], fills: f64, pull: f64, dt: f64, points: &'a mut Vec<(DVec3, f64)>) -> Self {
        let (volume, places, holds, along) = (0.0, DVec3::ZERO, Six::default(), [DVec3::ZERO; 2]);
        Self { middle, moves, fills, pull, dt, points, volume, places, holds, along, crosses: false, lowest: None }
    }

    /// Whether any of it is in the water.
    pub fn is_in(&self) -> bool {
        self.volume > 0.0
    }

    /// Where on the surface it stirs the water, and with how many newtons. `None` for what is all in or all out.
    pub fn stirs(&self) -> Option<(DVec3, f64)> {
        let lowest = self.lowest.filter(|_| self.crosses && self.volume > 0.0)?;
        let held = self.holds.of(self.moves)[0] - self.along[0];
        Some((self.middle + (self.places / self.volume).with_y(lowest.place.y - lowest.above), held.length()))
    }

    /// Adds a shape. `find` says which water is around a box of the world, seen from the middle of the mass, and what its
    /// surface is like there.
    pub fn add(&mut self, shape: &dyn Shape, pose: &Pose, find: &impl Fn(DVec3, DVec3, DVec3) -> Option<(usize, Surface)>) {
        if let Some(compound) = shape.as_compound() {
            for (local, part) in compound.shapes() {
                self.add(&**part, &(*pose * *local), find);
            }
            return;
        }
        let around = shape.compute_aabb(pose);
        let [low, high] = [around.mins, around.maxs].map(|corner| vec3(corner).as_dvec3() - self.middle);
        if !(low.is_finite() && high.is_finite()) {
            return;
        }
        let Some((water, surface)) = find(self.middle, low, high) else { return };
        let bottom = DVec3::new((low.x + high.x) * 0.5, low.y, (low.z + high.z) * 0.5);
        let mut part = Part { surface, water, skin: Sums::default(), top: Sums::default(), volume: 0.0, places: DVec3::ZERO, from: DVec3::ZERO };
        if low.y >= part.surface.highest() {
            self.see(&part, bottom, low.y - part.surface.height(bottom));
            return;
        }
        // On the surface, so that what closes the cut off part adds nothing to its volume.
        part.from = bottom.with_y(part.surface.height(bottom));
        let (at, turn) = (vec3(pose.translation).as_dvec3() - self.middle, quat(pose.rotation).as_dquat().normalize());
        let to = |local: DVec3| at + turn * local;
        if let Some(ball) = shape.as_ball() {
            self.add_ball(&mut part, at, f64::from(ball.radius));
        } else if let Some(cuboid) = shape.as_cuboid() {
            let half = vec3(cuboid.half_extents).as_dvec3();
            for axis in 0..3 {
                let along = |axis: usize| DVec3::from_array(std::array::from_fn(|i| if i == axis % 3 { half[i] } else { 0.0 }));
                let (out, u, v) = (along(axis), along(axis + 1), along(axis + 2));
                self.add_quad(&mut part, [out - u - v, out + u - v, out + u + v, out - u + v].map(to));
                self.add_quad(&mut part, [-out - u - v, -out - u + v, -out + u + v, -out + u - v].map(to));
            }
        } else if let Some(cylinder) = shape.as_cylinder() {
            let (high, wide) = (f64::from(cylinder.half_height), f64::from(cylinder.radius) * WIDER_12);
            let rim = |i: usize, y: f64| to(DVec3::new(TWELFTHS[i % 12][0] * wide, y, TWELFTHS[i % 12][1] * wide));
            for i in 0..12 {
                self.add_quad(&mut part, [rim(i, -high), rim(i, high), rim(i + 1, high), rim(i + 1, -high)]);
            }
            self.add_side(&mut part, (0..12).map(|i| rim(12 - i, high)));
            self.add_side(&mut part, (0..12).map(|i| rim(i, -high)));
        } else if let Some(capsule) = shape.as_capsule() {
            let [a, b] = [capsule.segment.a, capsule.segment.b].map(|end| vec3(end).as_dvec3());
            self.add_capsule(&mut part, [a, b].map(to), f64::from(capsule.radius));
        } else if let Some(hull) = shape.as_convex_polyhedron() {
            let (points, corners) = (hull.points(), hull.vertices_adj_to_face());
            for face in hull.faces() {
                let first = face.first_vertex_or_edge as usize;
                let own = &corners[first..first + face.num_vertices_or_edges as usize];
                self.add_side(&mut part, own.iter().map(|corner| to(vec3(points[*corner as usize]).as_dvec3())));
            }
        }
        self.add_part(&part);
    }

    fn add_ball(&mut self, part: &mut Part, at: DVec3, radius: f64) {
        let deep = part.surface.height(at) - (at.y - radius);
        self.see(part, at - DVec3::Y * radius, -deep);
        let deep = deep.min(2.0 * radius);
        if deep <= 0.0 || radius <= 0.0 {
            return;
        }
        const PI: f64 = std::f64::consts::PI;
        part.volume = PI * deep * deep * (3.0 * radius - deep) / 3.0;
        let below = 0.75 * (2.0 * radius - deep) * (2.0 * radius - deep) / (3.0 * radius - deep);
        part.places = (at - DVec3::Y * below) * part.volume;
        let area = PI * deep * (2.0 * radius - deep);
        if area > 0.0 {
            part.top = Sums::at(at, area);
            let own = area * area / (4.0 * PI);
            part.top.second += DMat3::from_diagonal(DVec3::new(own, 0.0, own));
        }
        // It is as wide in every direction, and nothing of what pushes it can turn it.
        let speed = (self.moves[0] - part.surface.flow).length();
        let wide = PI * radius * radius * deep / (2.0 * radius);
        let mut holds = Six::default();
        holds.hold_all(&Sums::at(at, wide), DENSITY * 2.0 * across(speed * speed * 0.2));
        let skin = 2.0 * PI * radius * deep;
        let rubs = DENSITY * along(self.moves[1].length_squared() * radius * radius);
        holds.turn += DMat3::from_diagonal(DVec3::splat(rubs * skin * radius * radius * 2.0 / 3.0));
        self.hold(part, &holds);
    }

    fn add_capsule(&mut self, part: &mut Part, [a, b]: [DVec3; 2], radius: f64) {
        let axis = (b - a).try_normalize().unwrap_or(DVec3::Y);
        let across = axis.any_orthonormal_vector();
        let turn = DQuat::from_mat3(&DMat3::from_cols(across, axis, across.cross(axis)));
        let (wide, high) = (radius * WIDER_8, radius * HIGHER_8);
        // From one tip to the other.
        let rings = [
            (a, 0.0, -1.0),
            (a, ROOT_2, -ROOT_2),
            (a, 1.0, 0.0),
            (b, 1.0, 0.0),
            (b, ROOT_2, ROOT_2),
            (b, 0.0, 1.0),
        ];
        let place = |ring: usize, i: usize| {
            let (end, out, up) = rings[ring];
            let [x, z] = EIGHTHS[i % 8];
            end + turn * DVec3::new(x * out * wide, up * high, z * out * wide)
        };
        for i in 0..8 {
            self.add_side(part, [place(0, 0), place(1, i), place(1, i + 1)].into_iter());
            self.add_side(part, [place(5, 0), place(4, i + 1), place(4, i)].into_iter());
            for ring in [1, 2, 3] {
                let corners = [place(ring, i), place(ring + 1, i), place(ring + 1, i + 1), place(ring, i + 1)];
                if ring == 2 { self.add_quad(part, corners) } else { self.add_side(part, corners.into_iter()) }
            }
        }
    }

    /// A side with four corners, in as many pieces as the waves ask for.
    fn add_quad(&mut self, part: &mut Part, [a, b, c, d]: [DVec3; 4]) {
        if part.surface.is_flat() {
            return self.add_side(part, [a, b, c, d].into_iter());
        }
        let count = [pieces((b - a).length(), part.surface.piece), pieces((d - a).length(), part.surface.piece)];
        let at = |u: usize, v: usize| {
            let (u, v) = (u as f64 / count[0] as f64, v as f64 / count[1] as f64);
            a + (b - a) * u + (d - a) * v
        };
        for v in 0..count[1] {
            for u in 0..count[0] {
                self.add_side(part, [at(u, v), at(u + 1, v), at(u + 1, v + 1), at(u, v + 1)].into_iter());
            }
        }
    }

    /// A flat side, its corners counter-clockwise as seen from outside.
    fn add_side(&mut self, part: &mut Part, corners: impl Iterator<Item = DVec3>) {
        let mut points = std::mem::take(self.points);
        points.clear();
        points.extend(corners.map(|p| (p, p.y - part.surface.height(p))));
        if let Some((place, above)) = points.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1)) {
            self.see(part, place, above);
            // All of it is out, as most sides of what lies on the surface are.
            if above < 0.0 {
                self.add_wet_side(part, &points);
            }
        }
        *self.points = points;
    }

    fn add_wet_side(&mut self, part: &mut Part, points: &[(DVec3, f64)]) {
        let first = points[0].0;
        let normal: DVec3 = points.windows(2).skip(1).map(|pair| (pair[0].0 - first).cross(pair[1].0 - first)).sum();
        let Some(normal) = normal.try_normalize() else { return };
        let mut sums = Sums::default();
        let (mut from, mut last) = (None, DVec3::ZERO);
        let mut count = 0;
        below(points.iter().copied(), |p, _| {
            let first = *from.get_or_insert(p);
            if count >= 2 {
                let area = (last - first).cross(p - first).dot(normal) * 0.5;
                let sum = first + last + p;
                sums.area += area;
                sums.first += sum * (area / 3.0);
                sums.second += (outer(sum, sum) + outer(first, first) + outer(last, last) + outer(p, p)) * (area / 12.0);
            }
            last = p;
            count += 1;
        });
        if sums.area <= 0.0 {
            return;
        }
        let away = normal.dot(first - part.from);
        part.volume += away * sums.area / 3.0;
        part.places += (sums.first - part.from * sums.area) * (away / 4.0);
        part.skin.add(&sums, 1.0);
        // Nothing is left of what looks up and what looks down but the hole in the surface.
        part.top.add(&sums, -normal.y);
        // What is usual for how fast the side goes into the water or away from it.
        let straight = normal.dot(self.moves[0] - part.surface.flow);
        let turns = normal.cross(self.moves[1]);
        let square = straight * straight + (2.0 * straight * turns.dot(sums.first) + turns.dot(sums.second * turns)) / sums.area;
        let mut holds = Six::default();
        holds.hold_side(normal, &sums, DENSITY * across(square.max(0.0)));
        self.hold(part, &holds);
    }

    fn hold(&mut self, part: &Part, holds: &Six) {
        let along = holds.of([part.surface.flow, DVec3::ZERO]);
        self.along = [self.along[0] + along[0], self.along[1] + along[1]];
        self.holds.add(holds);
    }

    fn see(&mut self, part: &Part, place: DVec3, above: f64) {
        if self.lowest.is_none_or(|known| above < known.above) {
            self.lowest = Some(Lowest { above, place, rises: part.surface.flow.y, water: part.water });
        }
    }

    fn add_part(&mut self, part: &Part) {
        if part.volume <= 0.0 {
            return;
        }
        let mut holds = Six::default();
        if part.skin.area > 0.0 {
            holds.hold_all(&part.skin, DENSITY * along((self.moves[0] - part.surface.flow).length_squared()));
        }
        // A thousandth of a square millimetre is what rounding leaves.
        if part.top.area > 1.0e-9 {
            self.crosses = true;
            // How far it reaches down says how fast it swings, and that how much it loses to the waves it makes. The deeper it
            // is after this step, the harder it is pushed, and that is counted already. Otherwise what is light and flat would
            // be thrown out.
            let deep = part.volume / part.top.area;
            let rings = 2.0 * RINGS * (self.pull * deep).sqrt();
            holds.hold_side(DVec3::Y, &part.top, DENSITY * self.fills * (self.pull * self.dt + rings));
        }
        self.hold(part, &holds);
        self.volume += part.volume * self.fills;
        self.places += (part.places + if part.skin.area > 0.0 { part.from * part.volume } else { DVec3::ZERO }) * self.fills;
    }

    /// What has to push and turn the body in this step, beside its own weight. `inertia` is `None` for what never turns, and
    /// `load` is what pushes and turns it as well.
    pub fn force(&self, mass: f64, inertia: Option<DMat3>, falls: DVec3, load: [DVec3; 2]) -> Option<[DVec3; 2]> {
        let up = DVec3::Y * (DENSITY * self.pull);
        let held = self.holds.of(self.moves);
        let way = up * self.volume + falls * mass + load[0] + self.along[0] - held[0];
        let turn = self.places.cross(up) + load[1] + self.along[1] - held[1];
        // How fast it is after the step, if the water held it by as much then as it does now.
        let mut table = [[0.0; 7]; 6];
        for row in 0..3 {
            for column in 0..3 {
                let own = |table: &DMat3| table.col(column)[row] * self.dt;
                table[row][column] = own(&self.holds.way);
                table[row + 3][column + 3] = own(&self.holds.turn) + inertia.map_or(0.0, |inertia| inertia.col(column)[row]);
                if inertia.is_some() {
                    table[row][column + 3] = own(&self.holds.both);
                    table[column + 3][row] = own(&self.holds.both);
                }
            }
            table[row][row] += mass;
            table[row][6] = way[row] * self.dt;
            table[row + 3][6] = turn[row] * self.dt;
        }
        if inertia.is_none() {
            for row in 3..6 {
                table[row] = [0.0; 7];
                table[row][row] = 1.0;
            }
        }
        let gains = solve(table)?;
        let [faster, spins] = [0, 3].map(|at| DVec3::new(gains[at], gains[at + 1], gains[at + 2]));
        let push = faster * (mass / self.dt) - falls * mass;
        let turn = inertia.map_or(DVec3::ZERO, |inertia| inertia * spins / self.dt);
        (push.is_finite() && turn.is_finite()).then_some([push, turn])
    }
}

/// One shape of a body.
struct Part {
    surface: Surface,
    water: usize,
    /// All of its skin that is in the water, and the hole that it makes in the surface.
    skin: Sums,
    top: Sums,
    /// Cubic metres, and the sum of their places, seen from `from` for what has sides.
    volume: f64,
    places: DVec3,
    from: DVec3,
}

/// The last column is what has to come out. No column has to be searched for a larger number, because each table is one of a mass
/// that is held.
fn solve(mut table: [[f64; 7]; 6]) -> Option<[f64; 6]> {
    for at in 0..6 {
        let own = table[at][at];
        if !(own > 0.0 && own.is_finite()) {
            return None;
        }
        let row = table[at];
        for below in &mut table[at + 1..] {
            let part = below[at] / own;
            for (value, above) in below.iter_mut().zip(&row).skip(at) {
                *value -= above * part;
            }
        }
    }
    let mut out = [0.0; 6];
    for at in (0..6).rev() {
        let known: f64 = (at + 1..6).map(|other| table[at][other] * out[other]).sum();
        out[at] = (table[at][6] - known) / table[at][at];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use rapier3d::parry::shape::SharedShape;

    use super::*;
    use crate::convert::vector;

    /// How much of a shape is below a flat surface at this height, and the middle of that.
    fn below_flat(shape: &SharedShape, turn: DQuat, at: DVec3, height: f64) -> (f64, DVec3) {
        let mut points = Vec::new();
        let mut wet = Wet::new(DVec3::ZERO, [DVec3::ZERO; 2], 1.0, 9.81, 1.0 / 60.0, &mut points);
        let pose = crate::convert::pose(at.as_vec3(), turn.as_quat());
        wet.add(&*shape.0, &pose, &|_, _, _| Some((0, Surface::flat(height))));
        (wet.volume, wet.places / wet.volume)
    }

    fn shapes() -> [(SharedShape, f64); 5] {
        const PI: f64 = std::f64::consts::PI;
        let corners: Vec<_> = (0..8)
            .map(|i| vector(glam::Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) - 0.5))
            .collect();
        [
            (SharedShape::cuboid(0.5, 0.2, 0.7), 0.56),
            (SharedShape::ball(0.4), PI * 4.0 / 3.0 * 0.064),
            (SharedShape::cylinder(0.6, 0.3), PI * 0.09 * 1.2),
            (SharedShape::capsule_y(0.5, 0.25), PI * 0.0625 * (1.0 + 1.0 / 3.0)),
            (SharedShape::convex_hull(&corners).unwrap(), 1.0),
        ]
    }

    #[test]
    fn all_of_it_is_below_or_half_of_it() {
        for (number, (shape, volume)) in shapes().iter().enumerate() {
            for turn in [DQuat::IDENTITY, DQuat::from_rotation_x(0.7) * DQuat::from_rotation_z(1.1)] {
                let at = DVec3::new(3.0, -5.0, 2.0);
                let (all, middle) = below_flat(shape, turn, at, 0.0);
                assert!((all / volume - 1.0).abs() < 1.0e-5, "{number}: {all} of {volume}");
                assert!((middle - at).length() < 1.0e-5, "{number}: {middle}");
                // Each of them is the same seen from both sides, so a surface through its middle leaves a half.
                let (half, middle) = below_flat(shape, turn, DVec3::ZERO, 0.0);
                assert!((half / volume - 0.5).abs() < 1.0e-5, "{number}: {half} of {volume}");
                assert!(middle.y < -0.05, "{number}: {middle}");
                assert_eq!(below_flat(shape, turn, DVec3::Y * 2.0, 0.0).0, 0.0);
            }
        }
    }

    #[test]
    fn a_leaning_box_is_cut_where_the_water_stands() {
        let shape = SharedShape::cuboid(1.0, 1.0, 1.0);
        // On its edge, a quarter of its height deep. What is below is a prism with a right angle.
        let turn = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4);
        let deep = 0.5;
        let (volume, middle) = below_flat(&shape, turn, DVec3::ZERO, -std::f64::consts::SQRT_2 + deep);
        assert!((volume - deep * deep * 2.0).abs() < 1.0e-6, "{volume}");
        assert!((middle - DVec3::new(0.0, -std::f64::consts::SQRT_2 + deep * 2.0 / 3.0, 0.0)).length() < 1.0e-6, "{middle}");
    }

    /// The parts of a side between which the waves are known change nothing where the surface is level, and a slope is met.
    #[test]
    fn waves_cut_as_the_flat_water_does() {
        let shape = SharedShape::cuboid(2.0, 0.5, 1.0);
        let wet = |height: &dyn Fn(DVec2) -> f64| {
            let mut points = Vec::new();
            let mut wet = Wet::new(DVec3::ZERO, [DVec3::ZERO; 2], 1.0, 9.81, 1.0 / 60.0, &mut points);
            let find = |_: DVec3, low: DVec3, high: DVec3| {
                Some((0, Surface::waves(DVec2::new(low.x, low.z), DVec2::new(high.x, high.z), 0.8, height)))
            };
            wet.add(&*shape.0, &Pose::IDENTITY, &find);
            (wet.volume, wet.places / wet.volume)
        };
        let (level, middle) = wet(&|_| 0.1);
        assert!((level - 4.0 * 2.0 * 0.6).abs() < 1.0e-9 && (middle.y + 0.2).abs() < 1.0e-9, "{level} {middle}");
        let (slope, middle) = wet(&|at| at.x * 0.1);
        assert!((slope - 4.0).abs() < 1.0e-9 && middle.x > 0.2, "{slope} {middle}");
        // One wave over its length. As much is above as is below.
        let (wave, _) = wet(&|at| 0.2 * (at.x * std::f64::consts::PI).sin());
        assert!((wave - 4.0).abs() < 1.0e-6, "{wave}");
    }

    #[test]
    fn what_holds_it_never_adds_speed() {
        let mut points = Vec::new();
        for (shape, volume) in shapes() {
            let moves = [DVec3::new(3.0, -2.0, 1.0), DVec3::new(1.0, 4.0, -2.0)];
            let mut wet = Wet::new(DVec3::ZERO, moves, 1.0, 0.0, 1.0 / 60.0, &mut points);
            wet.add(&*shape.0, &Pose::IDENTITY, &|_, _, _| Some((0, Surface::flat(0.1))));
            let held = wet.holds.of(moves);
            assert!(held[0].dot(moves[0]) + held[1].dot(moves[1]) > 0.0);
            // However light it is, it is never turned round.
            for density in [1.0, 100.0, 5000.0] {
                let mass = volume * density;
                let inertia = DMat3::from_diagonal(DVec3::splat(mass * 0.05));
                let [push, turn] = wet.force(mass, Some(inertia), DVec3::ZERO, [DVec3::ZERO; 2]).unwrap();
                let after = [moves[0] + push / mass / 60.0, moves[1] + inertia.inverse() * turn / 60.0];
                let energy = |[way, turn]: [DVec3; 2]| way.length_squared() * mass + turn.dot(inertia * turn);
                assert!(energy(after) < energy(moves), "{after:?}");
            }
        }
    }
}
