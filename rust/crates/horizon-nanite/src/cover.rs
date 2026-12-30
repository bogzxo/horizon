//! Finds the zones of a body that clothes cover, so that they needn't be drawn.
//!
//! A zone counts as covered if nobody sees any of it from outside, whichever way they look, and if all of it stays clear of the hems.
//! What is asked are rays from the body outwards. A ray that meets the back of some cloth ends there, because whoever looks along it
//! sees the front. The parts of the body that are drawn end a ray as well, those that are left out don't.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::HashMap;

use glam::Vec3;
use horizon_mesh3d::rig::{BodyZone, BodyZones};
use horizon_mesh3d::weld::weld_positions;
use horizon_mesh3d::{RasterClass, TriMesh};
use parry3d::bounding_volume::{Aabb, BoundingVolume};
use parry3d::math::{Pose, Vector};
use parry3d::partitioning::{Bvh, BvhBuildStrategy};
use parry3d::query::details::distance_support_map_support_map;
use parry3d::query::{Ray, RayCullingMode};
use parry3d::shape::{Segment, TriMesh as Shape, Triangle};

/// The distance to an edge, in metres, that keeps a band visible.
const HEM_CLEARANCE: f32 = 0.015;
/// The spacing between samples as a fraction of the longest side of the mesh.
const SAMPLE_SPACING: f32 = 0.012;
/// The ray origin offset as a fraction of the longest side of the mesh.
const OFF: f32 = 6e-5;
/// Degrees off the normal, and how many rays go that way.
const RAYS: [(f32, u8); 4] = [(0.0, 1), (40.0, 8), (65.0, 8), (80.0, 12)];
/// Rounding lets a ray through between two triangles now and then, most of all where the mesh is even and the ray goes along an edge.
/// So a way is open only if those beside it are as well, turned by so much. That closes no gap that anybody could see.
const BESIDE: [Vec3; 3] = [Vec3::new(1e-3, 3.7e-4, 6.1e-4), Vec3::new(-5.3e-4, 1e-3, 2.9e-4), Vec3::new(4.1e-4, -7.1e-4, 1e-3)];
/// The cosine between two faces beyond which the cloth is turned in at their edge. That is the hem of something with thickness.
const TURNED: f32 = -0.3;
/// Pieces along the side of a large triangle at most.
const MOST_PIECES: u32 = 8;

/// Clothes, ready to be asked what they cover. They are in the space of the body, and in its pose.
///
/// They should show their inside, with a slot of two sides or a lining. In a wide sleeve of a bent arm one can look further up than
/// at rest, and finds the inside of the cloth where the body is left out.
pub struct Cover {
    cloth: Shape,
    hems: Hems,
}

impl Cover {
    /// `None` if there is nothing one can't look through.
    pub fn of(clothes: &[&TriMesh]) -> Option<Self> {
        let (mut places, mut faces, mut hems) = (Vec::<Vector>::new(), vec![], vec![]);
        for mesh in clothes {
            let is_solid = |slot: &u8| mesh.slots.get(usize::from(*slot)).is_none_or(|slot| slot.raster == RasterClass::Opaque);
            let own: Vec<[u32; 3]> =
                mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, slot)| is_solid(slot)).map(|(face, _)| *face).collect();
            hems.extend(hems_of(mesh, &own));
            let first = places.len() as u32;
            places.extend(mesh.positions.iter().map(|place| Vector::from(place.to_array())));
            faces.extend(own.iter().map(|face| face.map(|corner| corner + first)));
        }
        Some(Self { cloth: Shape::new(places, faces).ok()?, hems: Hems::new(hems) })
    }

    /// The zones that needn't be drawn. `body` is at rest, as its bones are bound.
    pub fn zones(&self, body: &TriMesh) -> BodyZones {
        self.zones_until(body, || false).unwrap_or_default()
    }

    /// Returns no result if the authoring job was cancelled.
    pub fn zones_until(&self, body: &TriMesh, cancelled: impl Fn() -> bool) -> Option<BodyZones> {
        if cancelled() {
            return None;
        }
        let zones = zones_of_faces(body);
        let present = BodyZones(zones.iter().fold(0, |all, zones| all | zones.0) & BodyZones::ALL.0);
        let mut hidden = present;
        // A part that is drawn after all can hide others, and one that isn't drawn can't, so this goes on until nothing changes.
        while !hidden.is_empty() {
            let seen = self.seen(body, &zones, hidden, true, false, &cancelled)?;
            if seen.is_empty() {
                break;
            }
            hidden = BodyZones(hidden.0 & !seen.0);
        }
        // A triangle crossing into a visible band stays drawn and can close rays into its neighbours.
        // Try discarded bands again with those triangles present. Retest the full mask each time.
        for band in BodyZones(present.0 & !hidden.0).bands() {
            let added = hidden.with(band);
            if self.seen(body, &zones, added, true, true, &cancelled)?.is_empty() {
                hidden = added;
            }
        }
        Some(hidden)
    }

    /// Which of the hidden zones can be seen after all, for a body and clothes in some pose. `zones` are those of its faces at rest.
    pub fn zones_seen(&self, body: &TriMesh, zones: &[BodyZones], hidden: BodyZones) -> BodyZones {
        self.seen(body, zones, hidden, false, false, &|| false).unwrap_or_default()
    }

    fn seen(
        &self, body: &TriMesh, zones: &[BodyZones], hidden: BodyZones, clear_of_hems: bool, stop_at_first: bool, cancelled: &impl Fn() -> bool,
    ) -> Option<BodyZones> {
        if cancelled() {
            return None;
        }
        let Some((low, high)) = body.bounds() else { return Some(BodyZones::NONE) };
        let size = (high - low).max_element();
        let is_left_out = |zones: &BodyZones| !zones.is_empty() && zones.are_in(hidden);
        let drawn: Vec<[u32; 3]> = body.indices.iter().zip(zones).filter(|(_, zones)| !is_left_out(zones)).map(|(face, _)| *face).collect();
        let drawn = Shape::new(body.positions.iter().map(|place| Vector::from(place.to_array())).collect(), drawn).ok();
        let mut seen = BodyZones::NONE;
        for (face, own) in body.indices.iter().zip(zones).filter(|(_, zones)| is_left_out(zones)) {
            if cancelled() {
                return None;
            }
            // All of its zones are open already.
            if own.are_in(seen) {
                continue;
            }
            let corners = face.map(|corner| body.positions[corner as usize]);
            let Some(normal) = normal_of(corners) else { continue };
            let is_open = |place: Vec3| self.is_seen(drawn.as_ref(), place + normal * (size * OFF), normal, size);
            if clear_of_hems && self.hems.near(corners) || places_on(corners, size * SAMPLE_SPACING).any(is_open) {
                seen = seen | *own;
                if stop_at_first {
                    break;
                }
            }
        }
        Some(seen)
    }

    fn is_seen(&self, drawn: Option<&Shape>, place: Vec3, normal: Vec3, size: f32) -> bool {
        let across = normal.any_orthonormal_vector();
        let along = normal.cross(across);
        let mut ways = RAYS.into_iter().flat_map(|(off, count)| {
            let (sin, cos) = off.to_radians().sin_cos();
            (0..count).map(move |at| {
                let (up, side) = (f32::from(at) / f32::from(count) * std::f32::consts::TAU).sin_cos();
                normal * cos + (across * side + along * up) * sin
            })
        });
        let is_open = |way: Vec3| {
            let ray = Ray::new(Vector::from(place.to_array()), Vector::from(way.to_array()));
            let ends = |shape: &Shape| shape.cast_local_ray_with_culling(&ray, size * 4.0, RayCullingMode::IgnoreFrontfaces).is_some();
            !ends(&self.cloth) && !drawn.is_some_and(ends)
        };
        ways.any(|way| is_open(way) && BESIDE.into_iter().all(|beside| is_open(way + beside)))
    }
}

/// Open and folded edges. Check the whole triangle for clearance, including between ray samples.
struct Hems {
    segments: Vec<Segment>,
    bounds: Bvh,
}

impl Hems {
    fn new(segments: Vec<Segment>) -> Self {
        let bounds = Bvh::from_iter(
            BvhBuildStrategy::Binned,
            segments.iter().enumerate().map(|(i, edge)| (i, Aabb::from_points([edge.a, edge.b]))),
        );
        Self { segments, bounds }
    }

    fn near(&self, corners: [Vec3; 3]) -> bool {
        let corners = corners.map(|p| Vector::from(p.to_array()));
        let bounds = Aabb::from_points(corners).loosened(HEM_CLEARANCE);
        let [a, b, c] = corners;
        let face = Triangle::new(a, b, c);
        self.bounds.intersect_aabb(&bounds).any(|i| {
            distance_support_map_support_map(&Pose::IDENTITY, &face, &self.segments[i as usize]) < HEM_CLEARANCE
        })
    }
}

/// By face, the zones that its corners lie in. A mesh without zones lies in [`BodyZones::OTHER`].
pub fn zones_of_faces(body: &TriMesh) -> Vec<BodyZones> {
    let zone = |corner: u32| -> Option<BodyZone> {
        body.rig.as_ref()?.zone_of(*body.influences.get(corner as usize)?, body.positions[corner as usize])
    };
    let of = |corner: &u32| zone(*corner).map_or(BodyZones::OTHER, |zone| BodyZones::NONE.with(zone));
    body.indices.iter().map(|face| face.iter().map(of).fold(BodyZones::NONE, |all, zone| all | zone)).collect()
}

fn normal_of([a, b, c]: [Vec3; 3]) -> Option<Vec3> {
    (b - a).cross(c - a).try_normalize()
}

/// The corners of a triangle, its middle, and more places in between if it is larger than `apart`.
fn places_on([a, b, c]: [Vec3; 3], apart: f32) -> impl Iterator<Item = Vec3> {
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    let pieces = ((longest / apart).ceil() as u32).clamp(1, MOST_PIECES);
    let grid = (0..=pieces).flat_map(move |i| (0..=pieces - i).map(move |j| (i, j)));
    let on = move |(i, j): (u32, u32)| a + ((b - a) * i as f32 + (c - a) * j as f32) / pieces as f32;
    std::iter::once((a + b + c) / 3.0).chain(grid.map(on))
}

/// The edges where some cloth ends or is turned in.
fn hems_of(mesh: &TriMesh, faces: &[[u32; 3]]) -> Vec<Segment> {
    let weld = weld_positions(mesh);
    let mut places = vec![Vec3::ZERO; weld.count as usize];
    for (place, welded) in mesh.positions.iter().zip(&weld.welded) {
        places[*welded as usize] = *place;
    }
    let mut edges: HashMap<(u32, u32), (Vec3, bool)> = HashMap::new();
    for face in faces {
        let Some(normal) = normal_of(face.map(|corner| mesh.positions[corner as usize])) else { continue };
        let welded = face.map(|corner| weld.welded[corner as usize]);
        for (a, b) in [(0, 1), (1, 2), (2, 0)].map(|(a, b)| (welded[a], welded[b])).into_iter().filter(|(a, b)| a != b) {
            // The first face makes it a hem, and the next one takes that back unless it turns in.
            let edge = edges.entry((a.min(b), a.max(b)));
            edge.and_modify(|(other, is_hem)| *is_hem = other.dot(normal) < TURNED).or_insert((normal, true));
        }
    }
    let mut hems: Vec<(u32, u32)> = edges.into_iter().filter(|(_, (_, is_hem))| *is_hem).map(|(edge, _)| edge).collect();
    hems.sort_unstable();
    hems.into_iter().map(|(a, b)| {
        let [a, b] = [a, b].map(|corner| Vector::from(places[corner as usize].to_array()));
        Segment::new(a, b)
    }).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::{Affine3A, Quat, Vec2};
    use horizon_mesh3d::MaterialSlot;
    use horizon_mesh3d::rig::{Bone, BodyRegion, BoneZones, Influence, Joint, Placement, Rig};

    use super::*;

    const ARM: f32 = 0.05;
    const LONG: f32 = 0.6;

    #[test]
    fn every_point_on_a_hidden_face_clears_the_hem() {
        let face = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let edge = |height| Hems::new(vec![Segment::new(
            Vector::new(0.46, 0.46, height),
            Vector::new(0.49, 0.47, height),
        )]);
        assert!(edge(0.0149).near(face));
        assert!(!edge(0.0151).near(face));
        assert!(!Hems::new(Vec::new()).near(face));
    }

    /// A surface round the Y axis, from ring to ring as given: height and radius. The arm bends in the middle.
    fn turned(rings: &[(f32, f32)], sides: u32) -> TriMesh {
        let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("one")], ..Default::default() };
        for (y, radius) in rings {
            for side in 0..sides {
                let (sin, cos) = (side as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
                mesh.positions.push(Vec3::new(cos * radius, *y, sin * radius));
                mesh.uvs.push(Vec2::ZERO);
                let lower = ((LONG * 0.5 + 0.04 - y) / 0.08).clamp(0.0, 1.0);
                mesh.influences.push(Influence::of([(0, 1.0 - lower), (1, lower)]).unwrap());
            }
        }
        for ring in 0..rings.len() as u32 - 1 {
            for side in 0..sides {
                let [a, b] = [side, (side + 1) % sides].map(|side| ring * sides + side);
                mesh.indices.extend([[a, a + sides, b], [b, a + sides, b + sides]]);
            }
        }
        mesh.triangle_slots = vec![0; mesh.indices.len()];
        mesh.rig = Some(Arc::new(rig()));
        horizon_mesh3d::weld::fill_normals(&mut mesh);
        mesh
    }

    /// The upper arm hangs from 0.6 m down to 0.3 m, and the forearm from there to the ground.
    fn rig() -> Rig {
        let joint = |name: &str, parent, y| Joint {
            name: name.into(),
            parent,
            rest: Placement { translation: Vec3::Y * y, ..Placement::IDENTITY },
        };
        let bone = |joint, y: f32| Bone { joint, bind: Affine3A::from_translation(Vec3::Y * -y), low: Vec3::ZERO, high: Vec3::ZERO };
        let zones = |region, from: f32| BoneZones {
            from: Vec3::Y * from,
            way: Vec3::NEG_Y * LONG * 0.5,
            zones: (0..4).map(|band| BodyZone::new(region, true, band)).collect(),
            ..Default::default()
        };
        Rig {
            joints: vec![joint("upper", None, LONG), joint("lower", Some(0), LONG * -0.5)],
            bones: vec![bone(0, LONG), bone(1, LONG * 0.5)],
            zones: vec![zones(BodyRegion::UpperArms, LONG), zones(BodyRegion::Forearms, LONG * 0.5)],
            ..Default::default()
        }
    }

    fn arm() -> TriMesh {
        let cap = |i: u32| (i as f32 / 8.0 * std::f32::consts::FRAC_PI_2).sin_cos();
        let below = (0..8).map(|i| (-ARM * cap(i).1, (ARM * cap(i).0).max(1e-5)));
        let above = (0..8).rev().map(|i| (LONG + ARM * cap(i).1, (ARM * cap(i).0).max(1e-5)));
        let rings: Vec<(f32, f32)> = below.chain((0..=60).map(|i| (i as f32 * 0.01, ARM))).chain(above).collect();
        turned(&rings, 32)
    }

    fn sleeve(from: f32, to: f32, radius: f32) -> TriMesh {
        let rings: Vec<(f32, f32)> = (0..=40).map(|i| (from + (to - from) * i as f32 / 40.0, radius)).collect();
        turned(&rings, 32)
    }

    fn posed(mesh: &TriMesh, bend: Quat) -> TriMesh {
        let rig = mesh.rig.as_ref().unwrap();
        let mut pose = rig.rest();
        pose[1].rotation = bend;
        let bones = rig.bones_of(&rig.joints_of(&pose));
        let mut mesh = mesh.clone();
        for (place, influence) in mesh.positions.iter_mut().zip(&mesh.influences) {
            let parts = influence.bones.iter().zip(influence.weights).filter(|(_, weight)| *weight > 0);
            *place = parts.map(|(bone, weight)| bones[usize::from(*bone)].transform_point3(*place) * (f32::from(weight) / 255.0)).sum();
        }
        mesh
    }

    fn band(region: BodyRegion, band: u8) -> BodyZone {
        BodyZone::new(region, true, band)
    }

    #[test]
    fn a_sleeve_covers_the_zones_that_end_inside_of_it() {
        let arm = arm();
        // From 0.05 m, which is in the last quarter of the forearm, to above the shoulder without closing there.
        let hidden = Cover::of(&[&sleeve(0.04, 0.72, ARM + 0.004)]).unwrap().zones(&arm);
        assert!((1..4).all(|at| hidden.has(band(BodyRegion::UpperArms, at))), "{hidden:?}");
        assert!((0..3).all(|at| hidden.has(band(BodyRegion::Forearms, at))), "{hidden:?}");
        assert!(!hidden.has(band(BodyRegion::Forearms, 3)), "the hand looks out");
        assert!(!hidden.has(band(BodyRegion::UpperArms, 0)), "the shoulder can be seen from above");
        assert!(hidden.are_in(BodyZones::ALL));

        // The third quarter of the forearm ends at 0.075 m, and the last ring of faces in it at 0.08 m.
        let ends = |from| Cover::of(&[&sleeve(from, 0.72, ARM + 0.001)]).unwrap().zones(&arm).has(band(BodyRegion::Forearms, 2));
        assert!(ends(0.045) && !ends(0.078) && !ends(0.09), "a hem has to stay clear of a zone that is left out");
    }

    #[test]
    fn cloth_one_can_look_through_covers_nothing() {
        let arm = arm();
        let whole = sleeve(-0.2, 0.8, ARM + 0.004);
        let of = |cloth: &TriMesh| Cover::of(&[cloth]).map_or(BodyZones::NONE, |cover| cover.zones(&arm));
        assert!(BodyZones::NONE.with(band(BodyRegion::Forearms, 0)).are_in(of(&whole)));

        let mut masked = whole.clone();
        masked.slots[0].raster = RasterClass::Masked;
        let mut inside_out = whole.clone();
        inside_out.indices.iter_mut().for_each(|face| face.swap(0, 1));
        assert_eq!([of(&masked), of(&inside_out)], [BodyZones::NONE; 2]);

        // A tear in one place opens the zone behind it and leaves those further away.
        let mut torn = whole.clone();
        let is_torn = |face: &[u32; 3]| face.iter().all(|corner| (whole.positions[*corner as usize] - Vec3::new(ARM, 0.19, 0.0)).length() < 0.03);
        let kept = whole.indices.iter().filter(|face| !is_torn(face));
        torn.indices = kept.copied().collect();
        torn.triangle_slots.truncate(torn.indices.len());
        assert!(torn.indices.len() < whole.indices.len());
        let hidden = of(&torn);
        assert!(!hidden.has(band(BodyRegion::Forearms, 1)) && hidden.has(band(BodyRegion::UpperArms, 1)), "{hidden:?}");
    }

    struct ArmCoverage {
        arm: TriMesh,
        sleeve: TriMesh,
        zones: Vec<BodyZones>,
        hidden: BodyZones,
    }

    /// The sleeve closes at the wrist and above the shoulder. All four pose tests use the same measurement at rest.
    fn check_bent_arm(poses: std::ops::Range<u32>) {
        static FIT: std::sync::OnceLock<ArmCoverage> = std::sync::OnceLock::new();
        let started = std::time::Instant::now();
        let ArmCoverage { arm, sleeve, zones, hidden } = FIT.get_or_init(|| {
            let tube = (1..=40).map(|i| (0.02 + 0.64 * i as f32 / 40.0, ARM + 0.006));
            let rings: Vec<(f32, f32)> = std::iter::once((0.02, ARM - 0.002)).chain(tube).chain([(0.665, 1e-5)]).collect();
            let (arm, sleeve) = (arm(), turned(&rings, 32));
            let zones = zones_of_faces(&arm);
            let hidden = Cover::of(&[&sleeve]).unwrap().zones(&arm);
            assert!(hidden.0.count_ones() >= 5, "{hidden:?}");
            ArmCoverage { arm, sleeve, zones, hidden }
        });
        for pose in poses.clone() {
            let (turn, bend) = (pose as f32 * 2.4, pose as f32 / 31.0 * 1.6);
            let bend = Quat::from_axis_angle(Vec3::new(turn.cos(), 0.0, turn.sin()), bend);
            let cover = Cover::of(&[&posed(sleeve, bend)]).unwrap();
            let bent_arm = posed(arm, bend);
            let seen = cover.zones_seen(&bent_arm, zones, *hidden);
            assert!(seen.is_empty(), "pose {pose}: {seen:?} of {hidden:?}");
            let bare = cover.zones_seen(&bent_arm, zones, BodyZones::ALL);
            assert!(!bare.is_empty(), "pose {pose}: the test sees nothing at all");
        }
        println!("Coverage in poses {}?{} took {:.2?}", poses.start + 1, poses.end, started.elapsed());
    }

    #[test]
    fn nothing_that_is_left_out_is_seen_in_poses_01_to_08() {
        check_bent_arm(0..8);
    }

    #[test]
    fn nothing_that_is_left_out_is_seen_in_poses_09_to_16() {
        check_bent_arm(8..16);
    }

    #[test]
    fn nothing_that_is_left_out_is_seen_in_poses_17_to_24() {
        check_bent_arm(16..24);
    }

    #[test]
    fn nothing_that_is_left_out_is_seen_in_poses_25_to_32() {
        check_bent_arm(24..32);
    }
}
