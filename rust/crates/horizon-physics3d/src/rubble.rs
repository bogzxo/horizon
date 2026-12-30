//! Loose pieces that fall once and lie still from then on, such as the rubble below a broken wall. Whoever bakes a scene asks for
//! it. It is a world of its own, so nothing of a game moves.

use glam::{Affine3A, Quat, Vec3};
use rapier3d::dynamics::{CoefficientCombineRule, RigidBodyBuilder, RigidBodyHandle};
use rapier3d::geometry::{ColliderBuilder, SharedShape, TriMeshFlags};
use rapier3d::parry::shape::ConvexPolyhedron;

use crate::Fragment3D;
use crate::convert::{quat, vec3, vector};
use crate::solver::{Sim, rapier};

/// Seconds in one step, and how long it goes on at most.
const STEP: f32 = 1.0 / 60.0;
const LONGEST: f32 = 20.0;
/// It is over once nothing has been faster than this for so many seconds, in metres a second.
const SLOW: f32 = 0.05;
const CALM: f32 = 0.5;
/// What has fallen so many metres below everything that it could lie on is gone.
const DEEP: f32 = 5.0;
/// Pieces come out of a wall, so they lie in each other's bumps when they start. Without this limit they would shoot apart.
const APART: f32 = 1.0;
const FRICTION: f32 = 0.7;
const BOUNCE: f32 = 0.05;
/// Kilograms in a cubic metre. All have the same, so it only matters that it isn't extreme.
const DENSITY: f32 = 2_000.0;
/// Metres to take off a cut piece's collider, and the most of its radius that can be lost.
const CUT_SKIN: f32 = 0.02;
const MAX_INSET: f32 = 0.2;
/// Metres a second out through the exposed face of the cut.
const RELEASE_SPEED: f32 = 1.0;
/// Give that face time to move before an inner piece begins to fall.
const RELEASE_INSIDE: u32 = 6;

/// Triangles that don't move, in the world.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ground3D {
    pub positions: Vec<Vec3>,
    pub indices: Vec<[u32; 3]>,
}

impl Ground3D {
    /// What lies below an area, by its height at places about `step` metres apart. `height` is asked for each x and z, and where it
    /// knows none there is a hole.
    pub fn sampled(low: Vec3, high: Vec3, step: f32, mut height: impl FnMut(f32, f32) -> Option<f32>) -> Self {
        /// No side has more places than this.
        const MOST: u32 = 128;
        let size = high - low;
        if !(size.is_finite() && size.x > 0.0 && size.z > 0.0 && step > 0.0) {
            return Self::default();
        }
        let [across, along] = [size.x, size.z].map(|size| ((size / step).ceil() as u32).clamp(1, MOST));
        let mut ground = Self::default();
        let mut number = Vec::with_capacity(((across + 1) * (along + 1)) as usize);
        for j in 0..=along {
            for i in 0..=across {
                let (x, z) = (low.x + size.x * i as f32 / across as f32, low.z + size.z * j as f32 / along as f32);
                number.push(height(x, z).filter(|y| y.is_finite()).map(|y| {
                    ground.positions.push(Vec3::new(x, y, z));
                    ground.positions.len() as u32 - 1
                }));
            }
        }
        for j in 0..along {
            for i in 0..across {
                let at = (j * (across + 1) + i) as usize;
                let right = at + across as usize + 1;
                let corners = [number[at], number[at + 1], number[right], number[right + 1]];
                for [a, b, c] in [[0, 2, 1], [1, 2, 3]] {
                    if let (Some(a), Some(b), Some(c)) = (corners[a], corners[b], corners[c]) {
                        ground.indices.push([a, b, c]);
                    }
                }
            }
        }
        ground
    }
}

/// Lets pieces fall onto `grounds` until they lie still, and gives the way that each has gone in the world. `pieces` are in a space
/// that `place` brings into the world, and all start where they are. `None` for a piece that has fallen past everything or has no
/// volume. Equal input gives equal places. `goes_on` is asked before each step, and pieces stay where they are when it says no.
pub fn settle(pieces: &[Fragment3D], place: &Affine3A, grounds: &[Ground3D], gravity: Vec3, goes_on: impl FnMut() -> bool) -> Vec<Option<Affine3A>> {
    settle_with(pieces, place, grounds, gravity, None, goes_on)
}

/// Releases pieces from a local cut. `outward` gives a unit direction of the open face in the world for each piece, or zero for
/// a piece with no exposed face. The colliders have a little clearance at the cut. The meshes keep their original shapes.
pub fn settle_cut(
    pieces: &[Fragment3D], place: &Affine3A, grounds: &[Ground3D], gravity: Vec3, outward: &[Vec3], goes_on: impl FnMut() -> bool,
) -> Vec<Option<Affine3A>> {
    settle_with(pieces, place, grounds, gravity, Some(outward), goes_on)
}

fn settle_with(
    pieces: &[Fragment3D], place: &Affine3A, grounds: &[Ground3D], gravity: Vec3, outward: Option<&[Vec3]>, mut goes_on: impl FnMut() -> bool,
) -> Vec<Option<Affine3A>> {
    let mut sim = Sim::default();
    sim.params.dt = STEP;
    sim.params.normalized_max_corrective_velocity = APART;
    let mut lowest = f32::INFINITY;
    for ground in grounds {
        let points: Vec<_> = ground.positions.iter().map(|p| vector(*p)).collect();
        let is_sound = ground.positions.iter().all(|p| p.is_finite()) && ground.indices.iter().flatten().all(|at| (*at as usize) < points.len());
        if !is_sound || ground.indices.is_empty() {
            continue;
        }
        let shape = SharedShape::trimesh_with_flags(points, ground.indices.clone(), TriMeshFlags::FIX_INTERNAL_EDGES);
        let Ok(shape) = shape else { continue };
        lowest = ground.positions.iter().map(|p| p.y).fold(lowest, f32::min);
        sim.colliders.insert(ColliderBuilder::new(shape).friction(FRICTION).restitution(BOUNCE));
    }

    let mirrored = place.matrix3.determinant() < 0.0;
    let bodies: Vec<Option<(RigidBodyHandle, Vec3, bool)>> = pieces
        .iter()
        .enumerate()
        .map(|(number, piece)| {
            // Around its middle, or a piece far from the middle of the world would turn less exactly.
            let middle = place.transform_point3(piece.middle);
            let sides: Vec<_> = piece.triangles.iter().map(|[a, b, c]| if mirrored { [*a, *c, *b] } else { [*a, *b, *c] }).collect();
            if !middle.is_finite() || piece.points.len() < 4 {
                return None;
            }
            let local = || piece.points.iter().map(|p| place.transform_point3(*p) - middle);
            let inset = if outward.is_some() {
                let radius = local().map(Vec3::length).fold(0.0, f32::max);
                1.0 - (CUT_SKIN / radius.max(1e-6)).min(MAX_INSET)
            } else {
                1.0
            };
            let points: Vec<_> = local().map(|point| vector(point * inset)).collect();
            let hull = ConvexPolyhedron::from_convex_mesh(points.clone(), &sides).or_else(|| ConvexPolyhedron::from_convex_hull(&points))?;
            let direction = outward.and_then(|ways| ways.get(number)).copied().filter(|direction| direction.is_normalized());
            let delayed = outward.is_some() && direction.is_none();
            let velocity = direction.unwrap_or(Vec3::ZERO) * RELEASE_SPEED;
            let body = sim.bodies.insert(
                RigidBodyBuilder::dynamic().translation(vector(middle)).linvel(vector(velocity)).ccd_enabled(true).enabled(!delayed),
            );
            let collider = ColliderBuilder::new(SharedShape::new(hull))
                .density(DENSITY)
                .friction(FRICTION)
                .friction_combine_rule(CoefficientCombineRule::GeometricMean)
                .restitution(BOUNCE);
            sim.colliders.insert_with_parent(collider, body, &mut sim.bodies);
            Some((body, middle, delayed))
        })
        .collect();

    let mut calm = 0.0;
    let mut inside_released = false;
    for step in 0..(LONGEST / STEP) as u32 {
        if calm >= CALM || !goes_on() {
            break;
        }
        if step == RELEASE_INSIDE {
            for (handle, _, delayed) in bodies.iter().flatten() {
                if *delayed {
                    sim.bodies[*handle].set_enabled(true);
                }
            }
            inside_released = true;
        }
        rapier(|| {
            sim.pipeline.step(
                vector(gravity),
                &sim.params,
                &mut sim.islands,
                &mut sim.broad,
                &mut sim.narrow,
                &mut sim.bodies,
                &mut sim.colliders,
                &mut sim.joints,
                &mut sim.multibodies,
                &mut sim.soft,
                &mut sim.ccd,
                &(),
                &(),
            );
        });
        let mut fastest = 0.0f32;
        for (handle, _, _) in bodies.iter().flatten() {
            let Some(body) = sim.bodies.get_mut(*handle).filter(|body| body.is_enabled()) else { continue };
            if vec3(body.translation()).y < lowest - DEEP || lowest == f32::INFINITY {
                body.set_enabled(false);
            } else {
                fastest = fastest.max(vec3(body.linvel()).length());
            }
        }
        calm = if fastest < SLOW { calm + STEP } else { 0.0 };
    }

    let way = |(handle, middle, delayed): (RigidBodyHandle, Vec3, bool)| {
        if delayed && !inside_released {
            return Some(Affine3A::IDENTITY);
        }
        let body = sim.bodies.get(handle).filter(|body| body.is_enabled())?;
        let (to, turn): (Vec3, Quat) = (vec3(body.translation()), quat(*body.rotation()));
        let way = Affine3A::from_rotation_translation(turn, to) * Affine3A::from_translation(-middle);
        way.is_finite().then_some(way)
    };
    bodies.into_iter().map(|body| body.and_then(way)).collect()
}

#[cfg(test)]
mod tests {
    use rapier3d::math::Pose;
    use rapier3d::parry::query::contact;

    use super::*;

    /// A box around its middle.
    fn brick(middle: Vec3, half: Vec3) -> Fragment3D {
        let corner = |at: u32| middle + half * Vec3::new((at & 1) as f32, (at >> 1 & 1) as f32, (at >> 2) as f32).map(|v| v * 2.0 - 1.0);
        let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let triangles = sides.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]).collect();
        Fragment3D { points: (0..8).map(corner).collect(), triangles, middle, volume: 8.0 * half.element_product(), length: half.length() * 2.0 }
    }

    fn floor(high: f32) -> Ground3D {
        let positions = [(-9.0, -9.0), (9.0, -9.0), (9.0, 9.0), (-9.0, 9.0)].map(|(x, z)| Vec3::new(x, high, z)).to_vec();
        Ground3D { positions, indices: vec![[0, 2, 1], [0, 3, 2]] }
    }

    const DOWN: Vec3 = Vec3::new(0.0, -9.81, 0.0);

    /// The bricks, by their corners in the world, that neither lie on a floor so high nor on a brick whose middle is lower. A row of
    /// bricks that hold each other can't come out of it as held, since each has to have a lower one.
    fn hanging(bricks: &[Vec<Vec3>], floor: f32) -> Vec<usize> {
        /// Metres. Bodies that rest keep a small gap between them.
        const TOUCHES: f32 = 0.02;
        let hulls: Vec<_> = bricks.iter().map(|corners| ConvexPolyhedron::from_convex_hull(&corners.iter().copied().map(vector).collect::<Vec<_>>()).unwrap()).collect();
        let middle = |at: usize| bricks[at].iter().sum::<Vec3>().y / bricks[at].len() as f32;
        let lies_on = |upper: usize, lower: usize| {
            let touch = contact(&Pose::IDENTITY, &hulls[upper], &Pose::IDENTITY, &hulls[lower], TOUCHES).unwrap();
            // The side of a brick beside it carries nothing.
            middle(lower) < middle(upper) && touch.is_some_and(|touch| touch.normal2.y > 0.1)
        };
        let is_held = |at: usize| bricks[at].iter().any(|corner| corner.y < floor + TOUCHES) || (0..bricks.len()).any(|lower| lower != at && lies_on(at, lower));
        (0..bricks.len()).filter(|at| !is_held(*at)).collect()
    }

    #[test]
    fn rubble_lies_on_the_floor_and_not_in_it() {
        let half = Vec3::new(0.15, 0.1, 0.1);
        let bricks: Vec<_> = (0..40).map(|at| brick(Vec3::new((at % 4) as f32 * 0.32, 2.0 + (at / 4) as f32 * 0.21, 0.0), half)).collect();
        // Twice as large in the world, and turned a little.
        let place = Affine3A::from_scale_rotation_translation(Vec3::splat(2.0), Quat::from_rotation_y(0.4), Vec3::new(1.0, 0.0, 0.5));
        let ways = settle(&bricks, &place, &[floor(0.5)], DOWN, || true);
        assert_eq!(ways, settle(&bricks, &place, &[floor(0.5)], DOWN, || true), "equal rubble falls alike");
        for (brick, way) in bricks.iter().zip(&ways) {
            let to = way.expect("a piece is gone") * place;
            let low = brick.points.iter().map(|p| to.transform_point3(*p).y).fold(f32::INFINITY, f32::min);
            assert!(low > 0.47, "{low} is below the floor");
            // Ten of them can stay on top of each other. All began over three metres above the place they can reach.
            let (from, now) = (place.transform_point3(brick.middle).y, to.transform_point3(brick.middle).y);
            assert!(now < from - 3.0, "it has only fallen from {from} to {now}");
        }
        let mut lie: Vec<Vec<_>> = ways.iter().zip(&bricks).map(|(way, brick)| brick.points.iter().map(|p| (way.unwrap() * place).transform_point3(*p)).collect()).collect();
        let height = |corners: &Vec<Vec3>| corners.iter().sum::<Vec3>().y / corners.len() as f32;
        let mut heights: Vec<_> = lie.iter().map(height).collect();
        heights.sort_by(f32::total_cmp);
        println!("the middles lie at {heights:.2?}");
        assert!(heights[0] < 0.75, "nothing lies on the floor");
        assert_eq!(hanging(&lie, 0.5), Vec::<usize>::new(), "these hang in the air");
        // The highest one would be found if it hung.
        let top = (0..lie.len()).max_by(|a, b| height(&lie[*a]).total_cmp(&height(&lie[*b]))).unwrap();
        lie[top].iter_mut().for_each(|corner| corner.y += 0.1);
        assert_eq!(hanging(&lie, 0.5), [top]);
    }

    #[test]
    fn a_slope_is_sampled_with_its_holes() {
        let slope = |x: f32, z: f32| (z < 2.5).then_some(x * 0.1);
        let ground = Ground3D::sampled(Vec3::ZERO, Vec3::new(4.0, 9.0, 3.0), 1.0, slope);
        assert_eq!((ground.positions.len(), ground.indices.len()), (15, 16));
        let up = ground.indices.iter().map(|corners| corners.map(|at| ground.positions[at as usize]));
        assert!(up.map(|[a, b, c]| (b - a).cross(c - a)).all(|normal| normal.y > 0.0), "the ground faces down");
        let brick = [brick(Vec3::new(2.0, 1.0, 1.0), Vec3::splat(0.1))];
        assert!(settle(&brick, &Affine3A::IDENTITY, &[ground], DOWN, || true)[0].is_some());
        assert_eq!(Ground3D::sampled(Vec3::ZERO, Vec3::Y, 1.0, slope), Ground3D::default());
    }

    #[test]
    fn what_falls_past_everything_is_gone() {
        let bricks = [brick(Vec3::Y * 2.0, Vec3::splat(0.1)), brick(Vec3::new(20.0, 2.0, 0.0), Vec3::splat(0.1))];
        let ways = settle(&bricks, &Affine3A::IDENTITY, &[floor(0.0)], DOWN, || true);
        assert!(ways[0].is_some() && ways[1].is_none(), "{ways:?}");
        assert_eq!(settle(&bricks, &Affine3A::IDENTITY, &[], DOWN, || true), [None, None]);
        let stopped = settle(&bricks, &Affine3A::IDENTITY, &[floor(0.0)], DOWN, || false);
        assert_eq!(stopped[0], Some(Affine3A::IDENTITY));
    }
}
