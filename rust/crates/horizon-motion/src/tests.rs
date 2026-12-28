use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use glam::{Affine3A, Quat, Vec3};
use horizon_mesh3d::import::{ImportedModel, ImportedNode, ImportedSkin, NoFiles};
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Rig, Track, turn_of};

use crate::body::{Body, FINGERS, Finger, Role, SIDES, Side};
use crate::{
    ByHand, Came, Carry, Doubt, MappedBy, Mapping, MappingState, Motion, MotionError, Way, at_rest, carry_over, hang_together,
    known_by_place, mirrored, moved_bones, read,
};

/// Numbers that look like chance and are the same in every run.
struct Dice(u64);
impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, most: usize) -> usize {
        (self.roll() % most.max(1) as u64) as usize
    }
    fn turn(&mut self) -> Quat {
        let mut part = || (self.roll() % 2001) as f32 / 1000.0 - 1.0;
        Quat::from_xyzw(part(), part(), part(), part() + 1.5).normalize()
    }
}

#[derive(Clone, Copy)]
struct Build {
    /// Radians from straight to the sides down to the hips.
    arms: f32,
    thigh: f32,
    shin: f32,
    spine: usize,
    /// Which way the axes of the bones point.
    seed: u64,
    /// Turns all of it, as in a file whose Z points up.
    turned: Quat,
    size: f32,
}

const USUAL: Build = Build { arms: 0.0, thigh: 0.45, shin: 0.45, spine: 3, seed: 7, turned: Quat::IDENTITY, size: 1.0 };

/// A person who looks along +Z, with names of one program or another.
fn person(build: Build, name: impl Fn(Role) -> String) -> Rig {
    let mut dice = Dice(build.seed * 0x9E37_79B9 + 1);
    let mut all: Vec<(Role, Option<Role>, Vec3)> = vec![];
    let hips = 0.1 + build.thigh + build.shin;
    all.push((Role::Hips, None, Vec3::Y * hips));
    let mut last = Role::Hips;
    for number in 0..build.spine {
        let role = Role::Spine(number as u8);
        all.push((role, Some(last), Vec3::Y * (hips + 0.5 * (number + 1) as f32 / build.spine as f32)));
        last = role;
    }
    all.push((Role::Neck(0), Some(last), Vec3::Y * (hips + 0.6)));
    all.push((Role::Head, Some(Role::Neck(0)), Vec3::Y * (hips + 0.7)));
    for side in SIDES {
        // Who looks along +Z has the left hand at +X.
        let out = if side == Side::Left { 1.0 } else { -1.0 };
        let shoulder = Vec3::new(out * 0.18, hips + 0.55, 0.0);
        let along = Vec3::new(out * build.arms.cos(), -build.arms.sin(), 0.0);
        all.push((Role::Clavicle(side), Some(last), Vec3::new(out * 0.03, hips + 0.52, 0.0)));
        all.push((Role::UpperArm(side), Some(Role::Clavicle(side)), shoulder));
        all.push((Role::LowerArm(side), Some(Role::UpperArm(side)), shoulder + along * 0.28));
        all.push((Role::Hand(side), Some(Role::LowerArm(side)), shoulder + along * 0.53));
        for (finger, to_front) in [(Finger::Index, 0.03), (Finger::Middle, 0.01), (Finger::Little, -0.03)] {
            for number in 0..3 {
                let above = if number == 0 { Role::Hand(side) } else { Role::Finger(side, finger, number - 1) };
                let at = shoulder + along * (0.62 + 0.03 * f32::from(number)) + Vec3::Z * to_front;
                all.push((Role::Finger(side, finger, number), Some(above), at));
            }
        }
        let leg = Vec3::new(out * 0.09, hips, 0.0);
        all.push((Role::UpperLeg(side), Some(Role::Hips), leg));
        all.push((Role::LowerLeg(side), Some(Role::UpperLeg(side)), leg - Vec3::Y * build.thigh));
        all.push((Role::Foot(side), Some(Role::LowerLeg(side)), leg - Vec3::Y * (build.thigh + build.shin)));
        all.push((Role::Toes(side), Some(Role::Foot(side)), Vec3::new(leg.x, 0.03, 0.14)));
    }
    let places: Vec<Affine3A> = all
        .iter()
        .map(|(_, _, at)| Affine3A::from_rotation_translation(build.turned * dice.turn(), build.turned * *at * build.size))
        .collect();
    let joint = |(at, (role, above, _)): (usize, &(Role, Option<Role>, Vec3))| {
        let parent = above.map(|above| all.iter().position(|(is, ..)| *is == above).unwrap());
        let seen = parent.map_or(places[at], |parent| places[parent].inverse() * places[at]);
        Joint { name: name(*role), parent: parent.map(|parent| parent as u32), rest: Placement::of(&seen) }
    };
    Rig { joints: all.iter().enumerate().map(joint).collect(), bones: vec![], clips: vec![], beside: Default::default() }
}

fn mixamo(role: Role) -> String {
    let of = |side: Side, what: &str| format!("mixamorig:{side:?}{what}");
    match role {
        Role::Hips => "mixamorig:Hips".into(),
        Role::Spine(0) => "mixamorig:Spine".into(),
        Role::Spine(number) => format!("mixamorig:Spine{number}"),
        Role::Neck(_) => "mixamorig:Neck".into(),
        Role::Head => "mixamorig:Head".into(),
        Role::Clavicle(side) => of(side, "Shoulder"),
        Role::UpperArm(side) => of(side, "Arm"),
        Role::LowerArm(side) => of(side, "ForeArm"),
        Role::Hand(side) => of(side, "Hand"),
        Role::Finger(side, Finger::Little, number) => of(side, &format!("HandPinky{}", number + 1)),
        Role::Finger(side, finger, number) => of(side, &format!("Hand{finger:?}{}", number + 1)),
        Role::UpperLeg(side) => of(side, "UpLeg"),
        Role::LowerLeg(side) => of(side, "Leg"),
        Role::Foot(side) => of(side, "Foot"),
        Role::Toes(side) => of(side, "ToeBase"),
    }
}

fn unreal(role: Role) -> String {
    let of = |side: Side, what: &str| format!("{what}_{}", if side == Side::Left { "l" } else { "r" });
    match role {
        Role::Hips => "pelvis".into(),
        Role::Spine(number) => format!("spine_{:02}", number + 1),
        Role::Neck(number) => format!("neck_{:02}", number + 1),
        Role::Head => "head".into(),
        Role::Clavicle(side) => of(side, "clavicle"),
        Role::UpperArm(side) => of(side, "upperarm"),
        Role::LowerArm(side) => of(side, "lowerarm"),
        Role::Hand(side) => of(side, "hand"),
        Role::Finger(side, Finger::Little, number) => of(side, &format!("pinky_{:02}", number + 1)),
        Role::Finger(side, finger, number) => of(side, &format!("{finger:?}_{:02}", number + 1).to_lowercase()),
        Role::UpperLeg(side) => of(side, "thigh"),
        Role::LowerLeg(side) => of(side, "calf"),
        Role::Foot(side) => of(side, "foot"),
        Role::Toes(side) => of(side, "ball"),
    }
}

fn motion(rig: Rig) -> Motion {
    let stance = at_rest(&rig.joints);
    Motion { rig, stance, ..Default::default() }
}

/// A clip in which each joint is turned in the space of the model by what `since` says, against the pose at rest.
fn clip(rig: &Rig, body: &Body, seconds: f32, hips: impl Fn(f32) -> Vec3, since: impl Fn(Role, f32) -> Quat) -> Clip {
    let rest = at_rest(&rig.joints);
    let count = (seconds * 30.0) as usize + 1;
    let times: Vec<f32> = (0..count).map(|frame| frame as f32 / 30.0).collect();
    let of: std::collections::BTreeMap<usize, Role> = body.joints.iter().map(|(role, joint)| (*joint as usize, *role)).collect();
    let mut turns = vec![vec![]; rig.joints.len()];
    let mut ways = vec![];
    for time in &times {
        let mut now: Vec<Quat> = vec![];
        for (at, joint) in rig.joints.iter().enumerate() {
            let turn = of.get(&at).map_or(Quat::IDENTITY, |role| since(*role, *time)) * turn_of(&rest[at]);
            let above = joint.parent.map_or(Quat::IDENTITY, |parent| now[parent as usize]);
            turns[at].push((above.inverse() * turn).normalize());
            now.push(turn);
        }
        ways.push(Vec3::from(rest[0].translation) + hips(*time));
    }
    let keys = |values| Keys { between: Between::Linear, times: times.clone(), values };
    let mut tracks: Vec<(u32, Track)> =
        turns.into_iter().enumerate().map(|(at, turns)| (at as u32, Track::Rotation(keys(turns)))).collect();
    let moved = Keys { between: Between::Linear, times: times.clone(), values: ways };
    tracks.push((0, Track::Translation(moved)));
    Clip { name: "Test".into(), seconds: times[count - 1], tracks }
}

fn places(rig: &Rig, clip: &Clip, time: f32) -> Vec<Affine3A> {
    let mut pose = vec![];
    rig.sample(clip, time, &mut pose);
    rig.joints_of(&pose)
}

/// Arms and legs that swing, and a back that bends.
fn swings(role: Role, time: f32) -> Quat {
    let wave = (time * TAU).sin();
    match role {
        Role::UpperArm(_) => Quat::from_rotation_y(wave * 0.6) * Quat::from_rotation_z(0.3 * wave),
        Role::LowerArm(_) | Role::Hand(_) | Role::Finger(..) => Quat::from_rotation_y(wave * 0.9),
        Role::UpperLeg(Side::Left) => Quat::from_rotation_x(wave * 0.4),
        Role::UpperLeg(Side::Right) => Quat::from_rotation_x(wave * -0.4),
        Role::LowerLeg(_) => Quat::from_rotation_x(0.2 + 0.2 * wave),
        Role::Spine(_) | Role::Neck(_) | Role::Head => Quat::from_rotation_y(0.2 * wave),
        _ => Quat::IDENTITY,
    }
}

#[test]
fn a_figure_with_other_names_and_axes_moves_the_same() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    let clip = clip(&from.rig, &body, 2.0, |time| Vec3::Y * 0.02 * (time * TAU).sin(), swings);
    // The same person with bones whose axes point elsewhere, who lies on the back in the file and is measured in centimetres.
    let turned = Quat::from_rotation_x(FRAC_PI_2);
    for (build, straight) in [
        (Build { seed: 7, ..USUAL }, Quat::IDENTITY),
        (Build { seed: 99, ..USUAL }, Quat::IDENTITY),
        (Build { seed: 3, turned, size: 100.0, ..USUAL }, turned),
    ] {
        let to = motion(person(build, unreal));
        let own = Body::of(&to.rig);
        let carried = carry_over(&from, &body, &clip, &to, &own, &Carry { feet: false, ..Default::default() }).unwrap();
        for time in [0.0, 0.25, 0.7, 1.3, 2.0] {
            let (theirs, ours) = (places(&from.rig, &clip, time), places(&to.rig, &carried, time));
            for (role, joint) in &own.joints {
                let at = body.get(*role).unwrap();
                let wanted = Vec3::from(theirs[at].translation);
                let is = straight.inverse() * Vec3::from(ours[*joint as usize].translation) / build.size;
                assert!(is.distance(wanted) < 0.002, "{} is at {is} and not at {wanted} after {time} s", role.says());
            }
        }
    }
}

#[test]
fn a_part_of_a_clip_begins_and_ends_where_it_is_cut() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    let clip = clip(&from.rig, &body, 2.0, |_| Vec3::ZERO, swings);
    let to = motion(person(USUAL, unreal));
    let own = Body::of(&to.rig);
    let cut = |part| carry_over(&from, &body, &clip, &to, &own, &Carry { feet: false, part, ..Default::default() });
    let (whole, part) = (cut(None).unwrap(), cut(Some([0.7, 1.6])).unwrap());
    assert!((part.seconds - 0.9).abs() < 1.0e-5, "{}", part.seconds);
    // Each of the two leaves out other keys, and may be 0.0009 off in every joint from the hips to the fingers. Their
    // ways to the end of the hand are 3.5 m together.
    let near = 2.0 * 0.0009 * 3.5;
    for time in [0.0, 0.3, 0.9] {
        for (a, b) in places(&to.rig, &whole, time + 0.7).iter().zip(places(&to.rig, &part, time)) {
            assert!(a.translation.distance(b.translation) < near, "{} and {} after {time} s", a.translation, b.translation);
        }
    }
    // The other way round it is the same backwards.
    let back = cut(Some([1.6, 0.7])).unwrap();
    assert!((back.seconds - 0.9).abs() < 1.0e-5, "{}", back.seconds);
    for time in [0.0, 0.3, 0.9] {
        for (a, b) in places(&to.rig, &whole, 1.6 - time).iter().zip(places(&to.rig, &back, time)) {
            assert!(a.translation.distance(b.translation) < near, "{} and {} after {time} s", a.translation, b.translation);
        }
    }
    // More than there is ends where the clip does, and nothing at all is a message.
    assert!((cut(Some([1.5, 9.0])).unwrap().seconds - 0.5).abs() < 1.0e-5);
    for nothing in [[3.0, 4.0], [1.0, 1.0], [f32::NAN, 1.0]] {
        assert!(cut(Some(nothing)).is_err(), "{nothing:?}");
    }
}

#[test]
fn a_t_pose_and_an_a_pose_go_together() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    let clip = clip(&from.rig, &body, 1.0, |_| Vec3::ZERO, swings);
    let to = motion(person(Build { arms: FRAC_PI_4, thigh: 0.24, shin: 0.21, spine: 2, seed: 5, ..USUAL }, unreal));
    let own = Body::of(&to.rig);
    let carried = carry_over(&from, &body, &clip, &to, &own, &Carry { feet: false, ..Default::default() }).unwrap();
    for time in [0.0, 0.25, 0.5, 0.8] {
        let (theirs, ours) = (places(&from.rig, &clip, time), places(&to.rig, &carried, time));
        let way = |places: &[Affine3A], body: &Body, a: Role, b: Role| {
            Vec3::from(places[body.get(b).unwrap()].translation - places[body.get(a).unwrap()].translation).normalize()
        };
        for side in SIDES {
            for (a, b) in [
                (Role::UpperArm(side), Role::LowerArm(side)),
                (Role::LowerArm(side), Role::Hand(side)),
                (Role::Hand(side), Role::Finger(side, Finger::Middle, 0)),
                (Role::Finger(side, Finger::Index, 0), Role::Finger(side, Finger::Index, 1)),
                (Role::UpperLeg(side), Role::LowerLeg(side)),
                (Role::LowerLeg(side), Role::Foot(side)),
            ] {
                let apart = way(&theirs, &body, a, b).angle_between(way(&ours, &own, a, b)).to_degrees();
                assert!(apart < 3.0, "the {} points {apart} degrees elsewhere after {time} s", a.says());
            }
        }
    }
}

/// Goes down on its knees and up again, with both feet where they are.
fn squat(build: Build) -> (Motion, Body, Clip) {
    let from = motion(person(build, mixamo));
    let body = Body::of(&from.rig);
    let bent = |time: f32| 0.9 * (0.5 - 0.5 * (time * TAU * 0.5).cos());
    let clip = clip(
        &from.rig,
        &body,
        2.0,
        |time| Vec3::new(0.0, (build.thigh + build.shin) * (bent(time).cos() - 1.0), 0.0),
        |role, time| match role {
            Role::UpperLeg(_) => Quat::from_rotation_x(-bent(time)),
            Role::LowerLeg(_) => Quat::from_rotation_x(bent(time)),
            _ => Quat::IDENTITY,
        },
    );
    (from, body, clip)
}

#[test]
fn a_foot_that_stands_stays_where_it_is() {
    let (from, body, clip) = squat(USUAL);
    // Other parts of the leg are long, so without a second look at the feet they would slide.
    let to = motion(person(Build { thigh: 0.36, shin: 0.5, seed: 12, ..USUAL }, unreal));
    let own = Body::of(&to.rig);
    let slid = |feet: bool| {
        let carried = carry_over(&from, &body, &clip, &to, &own, &Carry { feet, ..Default::default() }).unwrap();
        let mut worst = 0.0_f32;
        let mut hips = f32::MAX;
        for side in SIDES {
            let at = |time: f32, role: Role| Vec3::from(places(&to.rig, &carried, time)[own.get(role).unwrap()].translation);
            let first = at(0.0, Role::Foot(side));
            for step in 0..=60 {
                let time = step as f32 / 30.0;
                worst = worst.max(at(time, Role::Foot(side)).distance(first));
                hips = hips.min(at(time, Role::Hips).y);
                assert!(at(time, Role::Toes(side)).y > 0.02, "the toes go through the ground");
            }
        }
        (worst, hips)
    };
    let ((held, low), (loose, _)) = (slid(true), slid(false));
    assert!(held < 0.01, "the foot slides by {held} m");
    assert!(loose > held * 3.0, "held {held}, loose {loose}");
    assert!(low < 0.65, "the hips only go down to {low} m");
}

#[test]
fn toes_stay_on_the_ground_while_the_heel_goes_up() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    let wave = |time: f32| 0.5 - 0.5 * (time * TAU * 0.5).cos();
    let (bent, heel) = (|time: f32| 0.9 * wave(time), |time: f32| 0.9 * wave(time));
    // The toes are 14 cm in front of the ankle and 7 cm below it, and the ankle goes about them.
    let ankle = |time: f32| Vec3::new(0.0, -0.07, 0.14) - Quat::from_rotation_x(heel(time)) * Vec3::new(0.0, -0.07, 0.14);
    let clip = clip(
        &from.rig,
        &body,
        2.0,
        |time| ankle(time) + Vec3::Y * 0.9 * (bent(time).cos() - 1.0),
        |role, time| match role {
            Role::UpperLeg(_) => Quat::from_rotation_x(-bent(time)),
            Role::LowerLeg(_) => Quat::from_rotation_x(bent(time)),
            Role::Foot(_) => Quat::from_rotation_x(heel(time)),
            _ => Quat::IDENTITY,
        },
    );
    // Toes that lie nearly below the ankle, and ones far in front of it.
    for front in [0.05, 0.14, 0.24] {
        let mut rig = person(Build { thigh: 0.36, shin: 0.5, seed: 12, ..USUAL }, unreal);
        let (own, rest) = (Body::of(&rig), at_rest(&rig.joints));
        for side in SIDES {
            let [foot, toes] = [Role::Foot(side), Role::Toes(side)].map(|role| own.get(role).unwrap());
            let at = Vec3::from(rest[toes].translation).with_z(front);
            rig.joints[toes].rest.translation = rest[foot].inverse().transform_point3(at);
        }
        let to = motion(rig);
        let carried = carry_over(&from, &body, &clip, &to, &own, &Carry::default()).unwrap();
        for side in SIDES {
            let at = |time: f32, role: Role| Vec3::from(places(&to.rig, &carried, time)[own.get(role).unwrap()].translation);
            let (first, flat) = (at(0.0, Role::Toes(side)), at(0.0, Role::Foot(side)));
            let mut most = 0.0f32;
            for step in 0..=60 {
                let time = step as f32 / 30.0;
                let went = at(time, Role::Toes(side)) - first;
                assert!(went.length() < 0.012, "toes {front} m in front went {went} at {time} s");
                most = most.max(at(time, Role::Foot(side)).y - flat.y);
            }
            // The ankle goes up around the toes, and comes down a little by it, since it is above them.
            let up = front * heel(1.0).sin() - (flat.y - first.y) * (1.0 - heel(1.0).cos());
            assert!(most > 0.6 * up, "toes {front} m in front: the ankle only went up by {most} m of {up} m");
        }
    }
}

/// The lowest joint of a hand, and where the hand and the elbow are.
fn hand_of(rig: &Rig, own: &Body, clip: &Clip, side: Side, time: f32) -> (f32, Vec3, Vec3) {
    let places = places(rig, clip, time);
    let at = |role: Role| own.get(role).map(|joint| Vec3::from(places[joint].translation));
    let fingers = FINGERS.into_iter().flat_map(|finger| (0..3).map(move |number| Role::Finger(side, finger, number)));
    let lowest = std::iter::once(Role::Hand(side)).chain(fingers).filter_map(at).map(|at| at.y).fold(f32::MAX, f32::min);
    (lowest, at(Role::Hand(side)).unwrap(), at(Role::LowerArm(side)).unwrap())
}

#[test]
fn a_hand_on_the_ground_neither_sinks_in_nor_hovers() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    // Lies on straight arms with the front down. The hands are flat, and their joints 4 cm above the ground.
    let out = |side: Side| if side == Side::Left { -FRAC_PI_2 } else { FRAC_PI_2 };
    let clip = clip(
        &from.rig,
        &body,
        1.0,
        |_| Vec3::NEG_Y * 0.43,
        |role, _| match role {
            Role::UpperArm(side) | Role::LowerArm(side) => Quat::from_rotation_z(out(side)),
            Role::Hand(side) | Role::Finger(side, ..) => Quat::from_rotation_y(out(side)),
            _ => Quat::from_rotation_x(FRAC_PI_2),
        },
    );
    assert!((hand_of(&from.rig, &body, &clip, Side::Left, 0.5).0 - 0.04).abs() < 0.005);
    // The arms are as long, and the legs are shorter, so the shoulders are lower.
    for (legs, scale) in [([0.3, 0.35], 0.65 / 0.9), ([0.5, 0.55], 1.05 / 0.9)] {
        let to = motion(person(Build { thigh: legs[0], shin: legs[1], seed: 9, ..USUAL }, unreal));
        let own = Body::of(&to.rig);
        let carried = |feet: bool| carry_over(&from, &body, &clip, &to, &own, &Carry { feet, ..Default::default() }).unwrap();
        let (held, loose) = (carried(true), carried(false));
        for side in SIDES {
            let first = hand_of(&to.rig, &own, &held, side, 0.0).1;
            for time in [0.0, 0.4, 1.0] {
                let (lowest, hand, elbow) = hand_of(&to.rig, &own, &held, side, time);
                assert!(hand.with_y(0.0).distance(first.with_y(0.0)) < 0.002, "it slides from {first} to {hand}");
                let is = hand_of(&to.rig, &own, &loose, side, time).0;
                if scale < 1.0 {
                    assert!((lowest - 0.04 * scale).abs() < 0.005, "the hand is {lowest} m above the ground");
                    assert!(is < -0.05, "{is}");
                    assert!(elbow.z < hand.z - 0.05, "the elbow {elbow} bends to the head, the hand is at {hand}");
                } else {
                    // Arms that are too short reach as far as they can.
                    assert!(lowest > 0.03 && lowest <= is + 0.002, "{lowest} and {is}");
                }
            }
        }
    }
}

#[test]
fn a_hand_on_the_ground_goes_back_under_who_crawls_in_place() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    // Goes forwards at 0.5 m/s over hands that stay where they are, on arms that lean first forwards and then back.
    let gone = |time: f32| 0.5 * (time - 0.5);
    let leans = move |time: f32| (gone(time) / 0.53).asin();
    let out = |side: Side| if side == Side::Left { -FRAC_PI_2 } else { FRAC_PI_2 };
    let clip = clip(
        &from.rig,
        &body,
        1.0,
        |time| Vec3::new(0.0, 0.04 + 0.53 * leans(time).cos() - 1.0, gone(time)),
        |role, time| match role {
            Role::UpperArm(side) | Role::LowerArm(side) => Quat::from_rotation_x(leans(time)) * Quat::from_rotation_z(out(side)),
            Role::Hand(side) | Role::Finger(side, ..) => Quat::from_rotation_y(out(side)),
            _ => Quat::from_rotation_x(FRAC_PI_2),
        },
    );
    let to = motion(person(Build { thigh: 0.3, shin: 0.35, seed: 9, ..USUAL }, unreal));
    let own = Body::of(&to.rig);
    let speed = 0.5 * 0.65 / 0.9;
    for side in SIDES {
        let theirs = |time: f32| hand_of(&from.rig, &body, &clip, side, time).1;
        assert!(theirs(0.1).distance(theirs(0.9)) < 0.005, "the hand of the file moves by itself");
        for (way, back) in [(Way::Root, 0.0), (Way::InPlace, speed)] {
            let carried = carry_over(&from, &body, &clip, &to, &own, &Carry { way, ..Default::default() }).unwrap();
            let at = |time: f32| hand_of(&to.rig, &own, &carried, side, time).1;
            for step in 1..=10 {
                let time = step as f32 / 10.0;
                let wanted = at(0.0) - Vec3::Z * back * time;
                assert!(at(time).distance(wanted) < 0.01, "{way:?}: the hand is at {} and not at {wanted} after {time} s", at(time));
            }
        }
    }
}

#[test]
fn a_walk_stays_or_goes_as_it_is_told() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    // It begins somewhere else, as takes from a studio do.
    let way = |time: f32| Vec3::new(3.0, 0.0, 5.0 + 1.4 * time);
    let clip = clip(&from.rig, &body, 2.0, way, swings);
    let to = motion(person(Build { thigh: 0.225, shin: 0.225, seed: 4, ..USUAL }, unreal));
    let own = Body::of(&to.rig);
    for (kind, wanted) in [(Way::Root, 1.4), (Way::InPlace, 0.0)] {
        let carried = carry_over(&from, &body, &clip, &to, &own, &Carry { way: kind, ..Default::default() }).unwrap();
        let hips = |time: f32| Vec3::from(places(&to.rig, &carried, time)[own.get(Role::Hips).unwrap()].translation);
        assert!(Vec3::new(hips(0.0).x, 0.0, hips(0.0).z).length() < 0.01, "it begins at {}", hips(0.0));
        let gone = hips(2.0) - hips(0.0);
        assert!((gone.z - wanted).abs() < 0.01, "{kind:?}: it goes {gone}");
        assert!((to.rig.travel(&carried, 2.0, false).z - wanted).abs() < 0.01);
    }
}

#[test]
fn names_of_many_programs_are_known() {
    let known = |names: &[(&'static str, Option<usize>)]| {
        let joint = |(name, parent): &(&str, Option<usize>)| Joint {
            name: (*name).into(),
            parent: parent.map(|parent| parent as u32),
            rest: Placement::IDENTITY,
        };
        let rig = Rig { joints: names.iter().map(joint).collect(), ..Default::default() };
        let body = Body::of(&rig);
        assert_eq!(body.missing(), vec![], "in {names:?}");
        body.joints.into_iter().map(|(role, joint)| (role, names[joint as usize].0)).collect::<Vec<_>>()
    };
    // Hips, then back, neck and head, then both arms, then both legs, each below the one before.
    let body = |hips: &'static str, back: &[&'static str], arm: [&[&'static str]; 2], leg: [&[&'static str]; 2]| {
        let mut names = vec![("Armature", None), (hips, Some(0))];
        for name in back {
            names.push((*name, Some(names.len() - 1)));
        }
        let chest = names.len() - 3;
        for (limbs, above) in [(arm, chest), (leg, 1)] {
            for limb in limbs {
                for (at, name) in limb.iter().enumerate() {
                    names.push((*name, Some(if at == 0 { above } else { names.len() - 1 })));
                }
            }
        }
        names
    };
    let left = |found: &[(Role, &'static str)], role: Role| found.iter().find(|(is, _)| *is == role).map(|(_, name)| *name);
    let l = Side::Left;

    // The archive of CMU. A joint for the hip hangs above each thigh.
    let cmu = known(&body(
        "Hips",
        &["LowerBack", "Spine", "Spine1", "Neck", "Neck1", "Head"],
        [
            &["LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand", "LeftFingerBase", "LeftHandIndex1"],
            &["RightShoulder", "RightArm", "RightForeArm", "RightHand", "RThumb"],
        ],
        [
            &["LHipJoint", "LeftUpLeg", "LeftLeg", "LeftFoot", "LeftToeBase"],
            &["RHipJoint", "RightUpLeg", "RightLeg", "RightFoot", "RightToeBase"],
        ],
    ));
    assert_eq!(left(&cmu, Role::UpperLeg(l)), Some("LeftUpLeg"));
    assert_eq!(left(&cmu, Role::LowerLeg(l)), Some("LeftLeg"));
    assert_eq!(left(&cmu, Role::Spine(2)), Some("Spine1"));
    assert_eq!(left(&cmu, Role::Clavicle(l)), Some("LeftShoulder"));

    // Names after the joint and not after the bone.
    let plain = known(&body(
        "Hips",
        &["Chest", "Neck", "Head"],
        [&["LeftCollar", "LeftShoulder", "LeftElbow", "LeftWrist"], &["RightCollar", "RightShoulder", "RightElbow", "RightWrist"]],
        [&["LeftHip", "LeftKnee", "LeftAnkle"], &["RightHip", "RightKnee", "RightAnkle"]],
    ));
    assert_eq!(left(&plain, Role::UpperArm(l)), Some("LeftShoulder"));
    assert_eq!(left(&plain, Role::UpperLeg(l)), Some("LeftHip"));

    // Rigify, where hips, neck and head are all called spine.
    let rigify = known(&body(
        "spine",
        &["spine.001", "spine.002", "spine.003", "spine.004", "spine.005", "spine.006"],
        [&["shoulder.L", "upper_arm.L", "forearm.L", "hand.L"], &["shoulder.R", "upper_arm.R", "forearm.R", "hand.R"]],
        [&["thigh.L", "shin.L", "foot.L", "toe.L"], &["thigh.R", "shin.R", "foot.R", "toe.R"]],
    ));
    assert_eq!(left(&rigify, Role::Hips), Some("spine"));
    assert_eq!(left(&rigify, Role::Head), Some("spine.006"));

    for (hips, back, arms, legs) in [
        (
            "Bip01 Pelvis",
            ["Bip01 Spine", "Bip01 Neck", "Bip01 Head"],
            ["Bip01 L Clavicle", "Bip01 L UpperArm", "Bip01 L Forearm", "Bip01 L Hand"],
            ["Bip01 L Thigh", "Bip01 L Calf", "Bip01 L Foot", "Bip01 L Toe0"],
        ),
        (
            "J_Bip_C_Hips",
            ["J_Bip_C_Spine", "J_Bip_C_Neck", "J_Bip_C_Head"],
            ["J_Bip_L_Shoulder", "J_Bip_L_UpperArm", "J_Bip_L_LowerArm", "J_Bip_L_Hand"],
            ["J_Bip_L_UpperLeg", "J_Bip_L_LowerLeg", "J_Bip_L_Foot", "J_Bip_L_ToeBase"],
        ),
        (
            "CC_Base_Hip",
            ["CC_Base_Waist", "CC_Base_NeckTwist01", "CC_Base_Head"],
            ["CC_Base_L_Clavicle", "CC_Base_L_Upperarm", "CC_Base_L_Forearm", "CC_Base_L_Hand"],
            ["CC_Base_L_Thigh", "CC_Base_L_Calf", "CC_Base_L_Foot", "CC_Base_L_ToeBase"],
        ),
        (
            "hip",
            ["abdomen", "neck", "head"],
            ["lCollar", "lShldr", "lForeArm", "lHand"],
            ["lThigh", "lShin", "lFoot", "lToe"],
        ),
        (
            "Hips",
            ["Torso", "Neck", "Head"],
            ["Shoulder.L", "UpperArm.L", "LowerArm.L", "Hand.L"],
            ["UpperLeg.L", "LowerLeg.L", "Foot.L", "Toes.L"],
        ),
    ] {
        let other = |name: &'static str| -> &'static str {
            let name = name.replace("_L_", "_R_").replace(" L ", " R ").replace(".L", ".R");
            let name = if let Some(rest) = name.strip_prefix('l') { format!("r{rest}") } else { name };
            Box::leak(name.into_boxed_str())
        };
        let right = [arms.map(other), legs.map(other)];
        let found = known(&body(hips, &back, [&arms, &right[0]], [&legs, &right[1]]));
        assert_eq!(left(&found, Role::UpperArm(l)), Some(arms[1]));
        assert_eq!(left(&found, Role::Toes(l)), Some(legs[3]));
        assert_eq!(left(&found, Role::Hips), Some(hips));
    }
    // Things that have such words in them and are none.
    for name in ["Body", "LeftHand_IK", "shield", "Leg", "RightFootRollHelper", "Larmature", "", "Ärmel", "l", "leftright"] {
        let joints = vec![Joint { name: name.into(), parent: None, rest: Placement::IDENTITY }];
        let body = Body::of(&Rig { joints, ..Default::default() });
        assert!(body.joints.keys().all(|role| *role == Role::Hips), "{name} is taken for {:?}", body.joints);
    }
}

#[test]
fn who_has_no_arms_is_told_what_is_missing() {
    let from = motion(person(USUAL, mixamo));
    let body = Body::of(&from.rig);
    let clip = clip(&from.rig, &body, 1.0, |_| Vec3::ZERO, swings);
    let chair = |role| if let Role::UpperArm(Side::Left) = role { "Lever".into() } else { unreal(role) };
    let chair = motion(person(USUAL, chair));
    let mapping = Mapping::of(&chair.rig, &ByHand::new());
    assert_eq!(by_place(&mapping), vec![Role::UpperArm(Side::Left)], "it lies where the other arm is, on the other side");
    let mut own = mapping.body;
    own.joints.remove(&Role::UpperArm(Side::Left));
    let error = carry_over(&from, &body, &clip, &chair, &own, &Carry::default()).unwrap_err();
    assert_eq!(error.to_string(), "these bones are not known: left upper arm");
    // Matched by hand.
    let mut own = own;
    let lever = chair.rig.joints.iter().position(|joint| joint.name == "Lever").unwrap();
    own.joints.insert(Role::UpperArm(Side::Left), lever as u32);
    assert!(carry_over(&from, &body, &clip, &chair, &own, &Carry::default()).is_ok());
    own.joints.insert(Role::UpperArm(Side::Left), 9999);
    assert!(carry_over(&from, &body, &clip, &chair, &own, &Carry::default()).is_err());
}

const BVH: &str = "HIERARCHY
ROOT Hips
{
  OFFSET 0.0 0.0 0.0
  CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
  JOINT Left Leg
  {
    OFFSET 10 -5 0
    CHANNELS 3 Zrotation Xrotation Yrotation
    End Site
    {
      OFFSET 0 -40 0
    }
  }
}
MOTION
Frames: 3
Frame Time: 0.0333333
0 90 0 0 0 0 0 0 0
0 90 1,5 0 0 90 0 45 0
0 90 3 0 0 90 0 90 0
";

#[test]
fn a_bvh_is_read() {
    let motion = read("takes/Walk.BVH", BVH.as_bytes(), &NoFiles, &ByHand::new()).unwrap();
    let names: Vec<_> = motion.rig.joints.iter().map(|joint| (joint.name.as_str(), joint.parent)).collect();
    assert_eq!(names, [("Hips", None), ("Left Leg", Some(0)), ("Left Leg End", Some(1))]);
    let clip = &motion.rig.clips[0];
    assert_eq!((clip.name.as_str(), (clip.seconds * 1000.0).round()), ("Walk", 67.0));
    let last = places(&motion.rig, clip, 1.0);
    // The hips look to +X, and the leg is swung back by a quarter turn about its own X, which is -Z of the model now.
    let hips = Vec3::new(0.0, 90.0, 3.0);
    assert!(Vec3::from(last[0].translation).distance(hips) < 1e-3);
    assert!(Vec3::from(last[1].translation).distance(hips + Vec3::new(0.0, -5.0, -10.0)) < 1e-3, "{}", last[1].translation);
    assert!(Vec3::from(last[2].translation).distance(hips + Vec3::new(-40.0, -5.0, -10.0)) < 1e-3, "{}", last[2].translation);
}

#[test]
fn a_broken_bvh_says_where() {
    let says = |text: &str| read("a.bvh", text.as_bytes(), &NoFiles, &ByHand::new()).unwrap_err().to_string();
    for (from, to, wanted) in [
        ("HIERARCHY", "HELLO", "a.bvh: it doesn't begin with HIERARCHY, so it is no .bvh"),
        ("10 -5 0", "10 x 0", "a.bvh: line 8: \"x\" is no number, and an offset should be one"),
        ("10 -5 0", "10 NaN 0", "a.bvh: line 8: an offset is not finite"),
        ("CHANNELS 3", "CHANNELS 300", "a.bvh: line 9: a joint has 0 to 9 channels"),
        ("Frames: 3", "Frames: 9999999", "a.bvh: frame 4 of 9999999: it ends where a value should be"),
        ("0.0333333", "-1", "a.bvh: line 18: the time of a frame makes no sense"),
        ("Zposition", "Zposture", "a.bvh: line 5: \"Zposture\" is no channel"),
        ("MOTION", "}", "a.bvh: line 16: a bracket is closed that was never opened"),
    ] {
        assert_eq!(says(&BVH.replacen(from, to, 1)), wanted);
    }
    assert!(says("").contains("HIERARCHY"));
    assert!(matches!(read("a.max", b"", &NoFiles, &ByHand::new()), Err(MotionError::UnknownFormat { .. })));
    // A million brackets don't fill the stack of the program.
    let deep = format!("HIERARCHY ROOT a\n{{ {}", "JOINT b\n{ ".repeat(1_000_000));
    assert!(says(&deep).contains("more than 4096 joints"));
}

/// An .fbx as text: a thigh below the hips, which turns by a quarter within a second.
const FBX: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",2
		P: "FrontAxisSign", "int", "Integer", "",1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Objects:  {
	Model: 100, "Model::mixamorig:Hips", "LimbNode" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,90,0
		}
	}
	Model: 101, "Model::mixamorig:LeftUpLeg", "LimbNode" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",10,-5,0
		}
	}
	AnimationStack: 200, "AnimStack::mixamo.com", "" {
		Properties70:  {
			P: "LocalStop", "KTime", "Time", "",46186158000
			P: "ReferenceStop", "KTime", "Time", "",46186158000
		}
	}
	AnimationLayer: 201, "AnimLayer::Layer0", "" {
	}
	AnimationCurveNode: 202, "AnimCurveNode::R", "" {
		Properties70:  {
			P: "d|X", "Number", "", "A",0
			P: "d|Y", "Number", "", "A",0
			P: "d|Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 203, "AnimCurve::", "" {
		Default: 0
		KeyVer: 4008
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,90
		}
		KeyAttrFlags: *1 {
			a: 260
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,0,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
}
Connections:  {
	C: "OO",100,0
	C: "OO",101,100
	C: "OO",201,200
	C: "OO",202,201
	C: "OP",202,101, "Lcl Rotation"
	C: "OP",203,202, "d|X"
}
"#;

#[test]
fn an_fbx_is_read() {
    let motion = read("Kick.fbx", FBX.as_bytes(), &NoFiles, &ByHand::new()).unwrap();
    let of = |name: &str| motion.rig.joints.iter().position(|joint| joint.name == name).unwrap();
    let (hips, thigh) = (of("Hips"), of("LeftUpLeg"));
    // In metres, and with the name of the file, since that of the clip says nothing.
    assert!(Vec3::from(motion.stance[hips].translation).distance(Vec3::Y * 0.9) < 1e-5, "{:?}", motion.stance[hips]);
    let clip = &motion.rig.clips[0];
    assert_eq!((clip.name.as_str(), (clip.seconds * 100.0).round()), ("Kick", 100.0));
    let turned = turn_of(&places(&motion.rig, clip, 1.0)[thigh]);
    assert!(turned.angle_between(Quat::from_rotation_x(FRAC_PI_2)) < 0.01, "{turned}");
    assert!(!motion.has_mesh);
}

/// Damages a file in many ways. Each has to end in a clip or in a message, and never in a panic or without an end.
fn damage(name: &str, whole: &[u8], rounds: usize) {
    let mut dice = Dice(0x5EED);
    let mut read_after_all = 0;
    for round in 0..rounds {
        let mut bytes = whole.to_vec();
        match round % 4 {
            0 => bytes.truncate(dice.below(whole.len())),
            1 => {
                for _ in 0..1 + dice.below(8) {
                    let at = dice.below(bytes.len());
                    bytes[at] = dice.roll() as u8;
                }
            }
            2 => {
                let (from, to) = (dice.below(bytes.len()), dice.below(bytes.len()));
                let piece = bytes[from..(from + dice.below(200)).min(bytes.len())].to_vec();
                bytes.splice(to..to, piece);
            }
            _ => {
                let from = dice.below(bytes.len());
                bytes.drain(from..(from + dice.below(200)).min(whole.len()));
            }
        }
        match read(name, &bytes, &NoFiles, &ByHand::new()) {
            Ok(motion) => {
                read_after_all += 1;
                assert!(motion.rig.is_sound());
                // Whatever came out of it can be asked for its bones and played.
                Body::of(&motion.rig);
                motion.rig.clips.iter().for_each(|clip| _ = places(&motion.rig, clip, 0.5));
            }
            Err(error) => assert!(error.to_string().len() < 2000),
        }
    }
    println!("{name}: {read_after_all} of {rounds} damaged files could still be read");
}

#[test]
fn damaged_files_end_in_a_message() {
    damage("a.bvh", BVH.as_bytes(), 20_000);
    damage("a.fbx", FBX.as_bytes(), 5_000);
}

#[test]
fn roles_are_written_and_read() {
    let all: Vec<_> = Role::all().collect();
    for role in &all {
        assert_eq!(Role::of_id(&role.id()), Some(*role));
    }
    assert!(Role::NEEDED.iter().all(|role| all.contains(role)));
    assert_eq!(Role::Finger(Side::Right, Finger::Index, 1).id(), "right_index_2");
    assert_eq!(Role::of_id("tail"), None);
}

/// Every joint has a number for its name.
fn nameless(mut rig: Rig) -> Rig {
    rig.joints.iter_mut().enumerate().for_each(|(at, joint)| joint.name = format!("bone_{at}"));
    rig
}

/// The bones that were found only by where they lie.
fn by_place(mapping: &Mapping) -> Vec<Role> {
    mapping.by.iter().filter(|(_, by)| **by == MappedBy::Position).map(|(role, _)| *role).collect()
}

fn joint_named(rig: &Rig, name: &str) -> usize {
    rig.joints.iter().position(|joint| joint.name == name).unwrap()
}

#[test]
fn a_bone_that_somebody_mapped_counts_before_all_others() {
    let arm = Role::UpperArm(Side::Left);
    let rig = person(USUAL, |role| if role == arm { "Lever".into() } else { mixamo(role) });
    let lever = joint_named(&rig, "Lever");
    let guessed = Mapping::of(&rig, &ByHand::new());
    assert_eq!((guessed.body.get(arm), guessed.by[&arm]), (Some(lever), MappedBy::Position));
    assert_eq!((guessed.state(arm), guessed.doubt(arm)), (MappingState::NeedsReview, Some(Doubt::ByPosition)));
    assert_eq!(guessed.state(Role::UpperArm(Side::Right)), MappingState::Mapped);

    let said = Mapping::of(&rig, &ByHand::from([(arm, "Lever".into())]));
    assert_eq!((said.body.get(arm), said.by[&arm]), (Some(lever), MappedBy::Hand));
    assert_eq!((said.state(arm), said.says(arm)), (MappingState::Mapped, "Mapped by you.".into()));
    assert_eq!(said.body, guessed.body, "nothing else changes by that");
    assert_eq!((said.role_of(lever), said.role_of(9999)), (Some(arm), None));

    // Somebody says that there is none, though the engine finds one.
    let none = Mapping::of(&rig, &ByHand::from([(arm, String::new()), (Role::Head, String::new())]));
    assert_eq!((none.body.get(arm), none.state(arm)), (None, MappingState::Missing));
    assert_eq!((none.body.get(Role::Head), none.state(Role::Head)), (None, MappingState::Optional));
    assert_eq!(none.body.get(Role::LowerArm(Side::Left)), guessed.body.get(Role::LowerArm(Side::Left)));

    let unknown = Mapping::of(&rig, &ByHand::from([(arm, "Crank".into())]));
    assert_eq!((unknown.state(arm), unknown.doubt(arm)), (MappingState::NeedsReview, Some(Doubt::Unknown)));
}

#[test]
fn a_joint_that_somebody_mapped_is_nothing_else_any_more() {
    let [thigh, shin] = [Role::UpperLeg(Side::Right), Role::LowerLeg(Side::Right)];
    let rig = person(USUAL, |role| if role == thigh { "Thing".into() } else { mixamo(role) });
    let [thing, leg] = [joint_named(&rig, "Thing"), joint_named(&rig, &mixamo(shin))];
    // It is called leg, and without a thigh it would be one. The other side says that it is the shin.
    let guessed = Mapping::of(&rig, &ByHand::new());
    assert_eq!([guessed.body.get(thigh), guessed.body.get(shin)], [Some(thing), Some(leg)]);
    assert_eq!([guessed.by[&thigh], guessed.by[&shin]], [MappedBy::Position, MappedBy::Name]);
    let said = Mapping::of(&rig, &ByHand::from([(shin, mixamo(shin)), (thigh, "Thing".into())]));
    assert_eq!([said.body.get(thigh), said.body.get(shin)], [Some(thing), Some(leg)]);
    // Chosen for an arm that it doesn't hang on, it isn't found as the thigh again.
    let arm = Role::LowerArm(Side::Left);
    let elsewhere = Mapping::of(&rig, &ByHand::from([(arm, "Thing".into())]));
    assert_eq!((elsewhere.body.get(thigh), elsewhere.state(thigh)), (None, MappingState::Missing));
    assert_eq!(elsewhere.doubt(arm), Some(Doubt::Beside(Role::UpperArm(Side::Left))));
    let swapped = Mapping::of(&rig, &ByHand::from([(Role::Head, mixamo(shin))]));
    assert_ne!(swapped.body.get(shin), Some(leg), "it is the head now");
}

#[test]
fn what_looks_wrong_about_a_bone_is_said() {
    let of = |change: &dyn Fn(&mut Rig)| {
        let mut rig = person(Build { seed: 0, ..USUAL }, mixamo);
        change(&mut rig);
        Mapping::of(&rig, &ByHand::new())
    };
    let doubts = |mapping: &Mapping| -> Vec<(Role, Doubt)> { Role::all().filter_map(|role| Some((role, mapping.doubt(role)?))).collect() };
    assert_eq!(doubts(&of(&|_| ())), vec![]);
    let foot = Role::Foot(Side::Left);
    let long = of(&|rig| {
        let foot = joint_named(rig, &mixamo(foot));
        rig.joints[foot].rest.translation *= 1.4;
    });
    let found = doubts(&long);
    assert!(matches!(found[..], [(role, Doubt::Uneven(times))] if role == foot && (times - 1.4).abs() < 0.01), "{found:?}");
    assert!(long.says(foot).starts_with("It is 1.4 times as long"), "{}", long.says(foot));
    let high = of(&|rig| {
        let foot = joint_named(rig, &mixamo(foot));
        rig.joints[foot].rest.translation *= -1.0;
    });
    assert_eq!(doubts(&high), vec![(foot, Doubt::TooHigh)]);
    let hand = Role::Hand(Side::Right);
    let folded = of(&|rig| {
        let hand = joint_named(rig, &mixamo(hand));
        rig.joints[hand].rest.translation *= -1.0;
    });
    assert_eq!(doubts(&folded), vec![(hand, Doubt::Folded)]);

    // Two that were mapped the wrong way round.
    let rig = person(USUAL, mixamo);
    let knee = Role::LowerLeg(Side::Left);
    let turned = Mapping::of(&rig, &ByHand::from([(foot, mixamo(knee)), (knee, mixamo(foot))]));
    assert_eq!(turned.doubt(foot), Some(Doubt::Reversed(knee)));
}

#[test]
fn an_arm_that_somebody_mapped_is_hung_on_the_body() {
    // The names of one arm say nothing, and it hangs beside the back.
    let arm = Role::UpperArm(Side::Left);
    let mut model = rigify();
    let at = |model: &ImportedModel, name: &str| model.nodes.iter().position(|node| node.name == name).unwrap();
    let wing = at(&model, "DEF-upper_arm.L");
    model.nodes[wing].name = "wing".into();
    model.skins.push(ImportedSkin { joints: vec![(wing, Affine3A::IDENTITY)] });
    let by_hand = ByHand::from([(arm, "wing".into())]);
    let before = Mapping::of(&rig_of(&model), &by_hand);
    assert_eq!((before.state(arm), before.doubt(arm)), (MappingState::NeedsReview, Some(Doubt::Beside(Role::Clavicle(Side::Left)))));
    let place = |model: &ImportedModel| at_rest(&rig_of(model).joints)[at(model, "wing")];
    let was = place(&model);
    let said = hang_together(&mut model, &by_hand).unwrap();
    assert!(said.contains("wing"), "{said}");
    assert!(place(&model).abs_diff_eq(was, 1.0e-4), "it stays where it is");
    let after = Mapping::of(&rig_of(&model), &by_hand);
    assert_eq!((after.state(arm), after.body.get(arm)), (MappingState::Mapped, Some(at(&model, "wing"))));
}

#[test]
fn bones_that_somebody_mapped_never_hang_on_themselves() {
    // The back would hang on the forearm, and the arm on the back. Each of it is possible by itself.
    let mut model = rigify();
    model.skins.push(ImportedSkin { joints: vec![(0, Affine3A::IDENTITY)] });
    let rig = rig_of(&model);
    let top = joint_named(&rig, "DEF-spine.003");
    let forearm = joint_named(&rig, "DEF-forearm.L");
    let names: Vec<String> = rig.joints.iter().map(|joint| joint.name.clone()).filter(|name| name.starts_with("DEF-")).collect();
    let spine = Mapping::of(&rig, &ByHand::new()).role_of(top).expect("it is a part of the back");
    let is_fine = |by_hand: &ByHand| {
        let mut hung = model.clone();
        hang_together(&mut hung, by_hand);
        let after = rig_of(&hung);
        assert!(after.is_sound(), "parents come before their children with {by_hand:?}");
        assert_eq!(after.joints.len(), rig.joints.len());
        let (was, is) = (at_rest(&rig.joints), at_rest(&after.joints));
        for (joint, was) in rig.joints.iter().zip(&was).filter(|(joint, _)| joint.name.starts_with("DEF-")) {
            let is = is[joint_named(&after, &joint.name)];
            assert!(is.abs_diff_eq(*was, 0.001), "{} moved with {by_hand:?}", joint.name);
        }
    };
    is_fine(&ByHand::from([(spine, rig.joints[forearm].name.clone())]));
    // Whatever somebody tries, one bone at a time and two swapped.
    for role in Role::NEEDED.into_iter().chain([spine, Role::Head, Role::Clavicle(Side::Left), Role::Hand(Side::Right)]) {
        for name in &names {
            is_fine(&ByHand::from([(role, name.clone())]));
            is_fine(&ByHand::from([(role, name.clone()), (Role::UpperArm(Side::Left), "DEF-spine.002".into())]));
        }
    }
}

#[test]
fn a_part_of_a_limb_that_somebody_mapped_is_hung_on_it() {
    let model_of = |rig: &Rig| {
        let node = |joint: &Joint| ImportedNode {
            name: joint.name.clone(),
            parent: joint.parent.map(|parent| parent as usize),
            transform: joint.rest.matrix(),
            mesh: None,
            skin: None,
        };
        let skin = ImportedSkin { joints: vec![(0, Affine3A::IDENTITY)] };
        ImportedModel { nodes: rig.joints.iter().map(node).collect(), skins: vec![skin], ..Default::default() }
    };
    let [arm, forearm, hand] = [Role::UpperArm(Side::Left), Role::LowerArm(Side::Left), Role::Hand(Side::Left)];
    // The forearm hangs on the root, once with a usual length and once with hardly any.
    for (above, below, share) in [(arm, forearm, 1.0), (forearm, hand, 1.0), (forearm, hand, 0.2)] {
        let mut rig = person(USUAL, |role| if role == below { "Thing".into() } else { mixamo(role) });
        let (thing, on) = (joint_named(&rig, "Thing"), joint_named(&rig, &mixamo(above)));
        rig.joints[thing].rest.translation *= share;
        let places = at_rest(&rig.joints);
        rig.joints[thing].parent = Some(0);
        rig.joints[thing].rest = Placement::of(&(places[0].inverse() * places[thing]));
        let mut model = model_of(&rig);
        // It is said at the bone below, and also if somebody mapped only the one above.
        for by_hand in [ByHand::from([(below, "Thing".into())]), ByHand::from([(below, "Thing".into()), (above, mixamo(above))])] {
            let before = Mapping::of(&rig, &by_hand);
            assert_eq!(before.doubt(below), Some(Doubt::Beside(above)));
            assert!(before.says(below).contains(&format!("isn't below the {}", above.says())), "{}", before.says(below));
            let mut hung = model.clone();
            assert!(hang_together(&mut hung, &by_hand).is_some_and(|said| said.contains("Thing")));
            let after = rig_of(&hung);
            assert!(after.is_sound());
            let mapping = Mapping::of(&after, &by_hand);
            assert!(!matches!(mapping.doubt(below), Some(Doubt::Beside(_) | Doubt::Reversed(_))), "{:?}", mapping.doubt(below));
            if share == 1.0 {
                assert_eq!(mapping.state(below), MappingState::Mapped, "{}", mapping.says(below));
            }
            let is = at_rest(&after.joints)[joint_named(&after, "Thing")];
            assert!(is.abs_diff_eq(places[thing], 1.0e-4), "it stays where it is");
        }
        // Only the upper one of the two was chosen, and the names say the lower one.
        model.nodes[thing].name = mixamo(below);
        model.nodes[on].name = "Other".into();
        let by_hand = ByHand::from([(above, "Other".into())]);
        let rig = rig_of(&model);
        let before = Mapping::of(&rig, &by_hand);
        assert_eq!(before.doubt(above), Some(Doubt::Beside(below)));
        assert!(before.says(above).starts_with(&format!("The {} isn't below this bone", below.says())), "{}", before.says(above));
        hang_together(&mut model, &by_hand);
        let after = Mapping::of(&rig_of(&model), &by_hand).doubt(above);
        // A hand that only its name tells may be a handle for one if it isn't where the arm ends, so somebody has to choose it too.
        let is_beside = matches!(after, Some(Doubt::Beside(_) | Doubt::Reversed(_)));
        assert_eq!(is_beside, share < 0.4, "{above:?} and {below:?} with {share}: {after:?}");
    }
}

#[test]
fn a_limb_that_somebody_mapped_is_hung_together_without_hips() {
    // Nobody can tell anything from the names, and the forearm hangs on the root.
    let [arm, forearm] = [Role::UpperArm(Side::Left), Role::LowerArm(Side::Left)];
    let mut rig = person(USUAL, mixamo);
    let [upper, lower] = [arm, forearm].map(|role| joint_named(&rig, &mixamo(role)));
    for (at, joint) in rig.joints.iter_mut().enumerate() {
        joint.name = format!("Bone.{at:03}");
    }
    let places = at_rest(&rig.joints);
    rig.joints[lower].parent = Some(0);
    rig.joints[lower].rest = Placement::of(&(places[0].inverse() * places[lower]));
    let node = |joint: &Joint| ImportedNode {
        name: joint.name.clone(),
        parent: joint.parent.map(|parent| parent as usize),
        transform: joint.rest.matrix(),
        mesh: None,
        skin: None,
    };
    let skins = vec![ImportedSkin { joints: vec![(0, Affine3A::IDENTITY)] }];
    let mut model = ImportedModel { nodes: rig.joints.iter().map(node).collect(), skins, ..Default::default() };
    let [is_arm, is_forearm] = [upper, lower].map(|at| rig.joints[at].name.clone());
    let by_hand = ByHand::from([(arm, is_arm.clone()), (forearm, is_forearm.clone())]);
    let said = hang_together(&mut model, &by_hand).expect("it is hung on the arm");
    assert!(said.contains(&is_forearm), "{said}");
    let after = rig_of(&model);
    assert!(after.is_sound());
    let forearm = joint_named(&after, &is_forearm);
    assert_eq!(after.joints[forearm].parent, Some(joint_named(&after, &is_arm) as u32));
    assert!(at_rest(&after.joints)[forearm].abs_diff_eq(places[lower], 1.0e-4), "it stays where it is");
}

#[test]
fn a_bone_has_one_on_the_other_side() {
    for build in [USUAL, Build { size: 100.0, arms: 0.9, seed: 3, ..USUAL }] {
        let rig = person(build, mixamo);
        for role in [Role::UpperArm(Side::Left), Role::Hand(Side::Right), Role::LowerLeg(Side::Left), Role::Toes(Side::Right)] {
            let other = role.mirrored().unwrap();
            let [joint, wanted] = [role, other].map(|role| joint_named(&rig, &mixamo(role)));
            assert_eq!(mirrored(&rig, joint), Some(wanted), "{}", role.says());
            assert_eq!(other.mirrored(), Some(role));
        }
        assert_eq!(mirrored(&rig, joint_named(&rig, &mixamo(Role::Head))), None, "it is in the middle");
        assert_eq!((mirrored(&rig, 9999), Role::Head.mirrored()), (None, None));
    }
}

#[test]
fn bones_without_names_are_known_by_where_they_lie() {
    for build in [
        USUAL,
        Build { arms: 0.8, thigh: 0.5, shin: 0.4, spine: 1, seed: 5, ..USUAL },
        Build { arms: 1.3, thigh: 0.2, shin: 0.2, spine: 5, seed: 11, size: 100.0, ..USUAL },
    ] {
        let named = Body::of(&person(build, mixamo));
        let mapping = Mapping::of(&nameless(person(build, mixamo)), &ByHand::new());
        let found = &mapping.body;
        assert_eq!(found.missing(), vec![]);
        assert_eq!(by_place(&mapping).len(), found.joints.len(), "somebody should look at all of it");
        for (role, joint) in &found.joints {
            assert_eq!(named.joints.get(role), Some(joint), "{} in {:?}", role.says(), found.joints);
        }
        assert!(found.get(Role::Head).is_some() && found.get(Role::Hand(Side::Right)).is_some());
        assert_eq!(found.front(&person(build, mixamo)), Some(Vec3::Z));
    }
}

#[test]
fn an_import_says_which_bones_it_found_by_where_they_lie() {
    let model = |rig: Rig| {
        let node = |joint: &Joint| ImportedNode {
            name: joint.name.clone(),
            parent: joint.parent.map(|parent| parent as usize),
            transform: joint.rest.matrix(),
            mesh: None,
            skin: None,
        };
        let skin = ImportedSkin { joints: vec![(0, Affine3A::IDENTITY)] };
        ImportedModel { nodes: rig.joints.iter().map(node).collect(), skins: vec![skin], ..Default::default() }
    };
    assert_eq!(known_by_place(&model(person(USUAL, mixamo)), &ByHand::new()), None, "the names say it all");
    let named = person(USUAL, mixamo);
    let body = Body::of(&named);
    let said = known_by_place(&model(nameless(named)), &ByHand::new()).unwrap();
    for role in [Role::Hips, Role::UpperLeg(Side::Left), Role::Foot(Side::Right), Role::Hand(Side::Left)] {
        let part = format!("{} is bone_{}", role.says(), body.get(role).unwrap());
        assert!(said.contains(&part), "{part} isn't in: {said}");
    }
    // Somebody without legs isn't one, and a house has no skin.
    let mut half = person(USUAL, mixamo);
    half.joints.retain(|joint| joint.parent.is_none());
    assert_eq!(known_by_place(&model(nameless(half)), &ByHand::new()), None);
    let house = ImportedModel { skins: vec![], ..model(nameless(person(USUAL, mixamo))) };
    assert_eq!(known_by_place(&house, &ByHand::new()), None);
}

/// A person as Blender's Rigify exports it: arms, legs, neck and head hang beside the back, and each half of a limb has two
/// bones.
fn rigify() -> ImportedModel {
    let rig = person(USUAL, |role| {
        let of = |side: Side, what: &str| format!("DEF-{what}.{}", if side == Side::Left { "L" } else { "R" });
        match role {
            Role::Hips => "DEF-spine".into(),
            Role::Spine(number) => format!("DEF-spine.{:03}", number + 1),
            Role::Neck(_) => "DEF-spine.004".into(),
            Role::Head => "DEF-spine.005".into(),
            Role::Clavicle(side) => of(side, "shoulder"),
            Role::UpperArm(side) => of(side, "upper_arm"),
            Role::LowerArm(side) => of(side, "forearm"),
            Role::Hand(side) => of(side, "hand"),
            Role::Finger(side, finger, number) => of(side, &format!("f_{finger:?}.{:02}", number + 1).to_lowercase()),
            Role::UpperLeg(side) => of(side, "thigh"),
            Role::LowerLeg(side) => of(side, "shin"),
            Role::Foot(side) => of(side, "foot"),
            Role::Toes(side) => of(side, "toe"),
        }
    });
    let places = at_rest(&rig.joints);
    // Its mesh has a name for hips, and lies on the ground.
    let node = |name: &str, parent| ImportedNode { name: name.into(), parent, transform: Affine3A::IDENTITY, mesh: None, skin: None };
    let mut nodes = vec![node("rig", None), node("body.001", Some(0))];
    // Their places in the new list.
    let mut new = vec![];
    for (at, joint) in rig.joints.iter().enumerate() {
        let is_loose = ["upper_arm", "thigh", "shoulder", "spine.004"].iter().any(|word| joint.name.contains(word));
        let mut above = if is_loose { 0 } else { joint.parent.map_or(0, |parent| new[parent as usize]) };
        let is_half = |node: &ImportedNode| node.name.ends_with(".001") && node.name.contains(['L', 'R']);
        // The joint below a half limb hangs on its second half.
        if let Some(half) = nodes.iter().position(|node| is_half(node) && node.parent == Some(above)) {
            above = half;
        }
        let there = |above: usize, nodes: &[ImportedNode]| {
            std::iter::successors(Some(above), |at| nodes[*at].parent).fold(Affine3A::IDENTITY, |place, at| nodes[at].transform * place)
        };
        let transform = there(above, &nodes).inverse() * places[at];
        nodes.push(ImportedNode { name: joint.name.clone(), parent: Some(above), transform, mesh: None, skin: None });
        new.push(nodes.len() - 1);
        if ["upper_arm", "forearm", "thigh", "shin"].iter().any(|word| joint.name.contains(word)) {
            let ends = Vec3::from(places[at + 1].translation);
            let half = places[at].inverse().transform_point3(ends) * 0.5;
            let transform = Affine3A::from_translation(half);
            nodes.push(ImportedNode { name: format!("{}.001", joint.name), parent: Some(new[at]), transform, mesh: None, skin: None });
        }
    }
    ImportedModel { nodes, ..Default::default() }
}

fn rig_of(model: &ImportedModel) -> Rig {
    let joint = |node: &ImportedNode| Joint {
        name: node.name.clone(),
        parent: node.parent.map(|parent| parent as u32),
        rest: Placement::of(&node.transform),
    };
    Rig { joints: model.nodes.iter().map(joint).collect(), bones: vec![], clips: model.clips.clone(), ..Default::default() }
}

#[test]
fn limbs_that_hang_beside_the_body_are_hung_on_it() {
    let mut model = rigify();
    let thigh = model.nodes.iter().position(|node| node.name == "DEF-thigh.L").unwrap();
    let hips = model.nodes.iter().position(|node| node.name == "DEF-spine").unwrap();
    // Its own clip bends the back and lifts a leg, each for itself.
    let keys = |values: Vec<Quat>| Keys { between: Between::Linear, times: vec![0.0, 1.0], values };
    let rest = |at: usize| Placement::of(&model.nodes[at].transform).rotation;
    let bent = |at: usize, by: Quat| (at as u32, Track::Rotation(keys(vec![rest(at), by * rest(at)])));
    let tracks = vec![bent(hips, Quat::from_rotation_x(0.5)), bent(thigh, Quat::from_rotation_z(0.4))];
    model.clips.push(Clip { name: "own".into(), seconds: 1.0, tracks });
    model.skins.push(ImportedSkin { joints: vec![(thigh, Affine3A::IDENTITY), (hips, Affine3A::IDENTITY)] });
    let before = rig_of(&model);

    let said = hang_together(&mut model, &ByHand::new()).expect("it says what it did");
    assert!(said.contains("DEF-thigh.L") && said.contains("DEF-upper_arm.R"), "{said}");
    let after = rig_of(&model);
    assert!(after.is_sound(), "parents come first, and keys fit");
    let at = |rig: &Rig, name: &str| rig.joints.iter().position(|joint| joint.name == name).unwrap();
    let named = |joint: usize| model.nodes[joint].name.as_str();
    assert_eq!(model.skins[0].joints.iter().map(|(joint, _)| named(*joint)).collect::<Vec<_>>(), ["DEF-thigh.L", "DEF-spine"]);
    for time in [None, Some(0.0), Some(0.4), Some(1.0)] {
        let [was, is] = [&before, &after].map(|rig| time.map_or_else(|| at_rest(&rig.joints), |time| places(rig, &rig.clips[0], time)));
        for (joint, was) in before.joints.iter().zip(&was) {
            let is = is[at(&after, &joint.name)];
            assert!(is.abs_diff_eq(*was, 0.003), "{} at {time:?}: {is} and not {was}", joint.name);
        }
    }
    // Bent at the hips, all of it goes along now.
    let body = Body::of(&after);
    assert_eq!(body.missing(), vec![]);
    assert!(body.is_sound(&after));
    let mut pose = after.rest();
    pose[body.get(Role::Hips).unwrap()].translation += Vec3::Y;
    let (rests, moved) = (at_rest(&after.joints), after.joints_of(&pose));
    for (role, joint) in &body.joints {
        let (rests, moved) = (rests[*joint as usize].translation, moved[*joint as usize].translation);
        assert!((moved - rests).abs_diff_eq(Vec3::Y.into(), 1.0e-4), "{} stays behind", role.says());
    }
    assert_eq!(after.joints[body.get(Role::Hips).unwrap()].name, "DEF-spine");
    assert_eq!(after.joints[body.get(Role::Head).unwrap()].name, "DEF-spine.005");
    assert_eq!(hang_together(&mut model, &ByHand::new()), None, "there is nothing left to do");

    // A clip for a person goes along the halves as well. The feet aren't held, as that keeps a straight leg a little bent.
    let from = motion(person(USUAL, mixamo));
    let theirs = Body::of(&from.rig);
    let clip = clip(&from.rig, &theirs, 1.0, |_| Vec3::ZERO, swings);
    let to = motion(after);
    let carried = carry_over(&from, &theirs, &clip, &to, &body, &Carry { feet: false, ..Default::default() }).unwrap();
    for time in [0.0, 0.3, 0.8] {
        let (wanted, is) = (places(&from.rig, &clip, time), places(&to.rig, &carried, time));
        for role in Role::NEEDED.into_iter().chain(SIDES.map(Role::Hand)).chain([Role::Head]) {
            let (wanted, is) = (wanted[theirs.get(role).unwrap()].translation, is[body.get(role).unwrap()].translation);
            assert!(is.distance(wanted) < 0.02, "{} is at {is} and not at {wanted}", role.says());
        }
    }
}

#[test]
fn who_goes_on_four_legs_gets_no_clip_for_two() {
    let leg = |side: Side, front: bool| {
        let (x, z) = (if side == Side::Left { 0.12 } else { -0.12 }, if front { 0.4 } else { -0.4 });
        let at = move |y: f32, by: f32| Vec3::new(x, y, z + by);
        if front {
            [(Role::UpperArm(side), at(0.7, 0.0)), (Role::LowerArm(side), at(0.42, -0.05)), (Role::Hand(side), at(0.1, 0.0))]
        } else {
            [(Role::UpperLeg(side), at(0.7, 0.0)), (Role::LowerLeg(side), at(0.42, 0.08)), (Role::Foot(side), at(0.1, 0.0))]
        }
    };
    let mut all = vec![(Role::Hips, None, Vec3::new(0.0, 0.8, -0.4)), (Role::Spine(0), Some(0), Vec3::new(0.0, 0.8, 0.0))];
    all.push((Role::Spine(1), Some(1), Vec3::new(0.0, 0.8, 0.35)));
    all.push((Role::Neck(0), Some(2), Vec3::new(0.0, 0.9, 0.5)));
    all.push((Role::Head, Some(3), Vec3::new(0.0, 1.1, 0.7)));
    for (side, front) in SIDES.into_iter().flat_map(|side| [(side, true), (side, false)]) {
        for (number, (role, at)) in leg(side, front).into_iter().enumerate() {
            let above = if number > 0 { all.len() - 1 } else if front { 2 } else { 0 };
            all.push((role, Some(above), at));
        }
    }
    let joint = |(role, above, at): &(Role, Option<usize>, Vec3)| Joint {
        name: mixamo(*role),
        parent: above.map(|above| above as u32),
        rest: crate::placed(*at - above.map_or(Vec3::ZERO, |above| all[above].2)),
    };
    let horse = motion(Rig { joints: all.iter().map(joint).collect(), ..Default::default() });
    let own = Body::of(&horse.rig);
    assert_eq!(own.missing(), vec![]);
    assert!(own.has_four_legs(&horse.rig));
    let from = motion(person(Build { arms: 1.5, ..USUAL }, mixamo));
    let body = Body::of(&from.rig);
    assert!(!body.has_four_legs(&from.rig), "arms that hang down are no legs");
    let clip = clip(&from.rig, &body, 1.0, |_| Vec3::ZERO, swings);
    let error = carry_over(&from, &body, &clip, &horse, &own, &Carry::default()).unwrap_err();
    assert!(matches!(error, MotionError::FourLegs), "{error}");
    // Another horse is fine.
    let own_clip = self::clip(&horse.rig, &own, 1.0, |_| Vec3::ZERO, |_, _| Quat::IDENTITY);
    assert!(carry_over(&horse, &own, &own_clip, &horse, &own, &Carry::default()).is_ok());
}

/// The bones of a real horse. Only its back has names, its front legs are longer than its hind legs, and its ears mirror each
/// other as well.
#[test]
fn a_horse_has_front_legs_and_no_ears_for_arms() {
    let back = [[1.411, -0.722], [1.362, -0.326], [1.358, 0.034], [1.356, 0.48], [1.435, 0.64], [1.657, 0.737], [1.77, 0.924]];
    let names = ["hips", "spine_1", "spine_2", "spine_3", "spine_4", "spine_5", "head"];
    let mut all: Vec<(String, Option<usize>, Vec3)> = vec![];
    for (at, ([y, z], name)) in back.into_iter().zip(names).enumerate() {
        all.push((name.into(), at.checked_sub(1), Vec3::new(0.0, y, z)));
    }
    let hind = [[0.085, 1.4, -0.262], [0.185, 1.233, -0.595], [0.185, 0.901, -0.548], [0.19, 0.626, -0.746], [0.189, 0.178, -0.75], [0.189, 0.062, -0.665], [0.189, 0.059, -0.6]];
    let front = [[0.097, 1.401, 0.146], [0.173, 1.064, 0.614], [0.15, 0.561, 0.529], [0.113, 0.171, 0.522], [0.114, 0.038, 0.56], [0.114, 0.029, 0.635]];
    let ear = [[0.098, 1.959, 1.008], [0.104, 1.978, 1.017], [0.115, 2.025, 1.029]];
    for (above, limb) in [(0, &hind[..]), (3, &front[..]), (6, &ear[..])] {
        for side in [1.0, -1.0] {
            for (number, at) in limb.iter().enumerate() {
                let parent = if number == 0 { above } else { all.len() - 1 };
                all.push((format!("bone_{}", all.len()), Some(parent), Vec3::from(*at) * Vec3::new(side, 1.0, 1.0)));
            }
        }
    }
    let joint = |(name, above, at): &(String, Option<usize>, Vec3)| Joint {
        name: name.clone(),
        parent: above.map(|above| above as u32),
        rest: crate::placed(*at - above.map_or(Vec3::ZERO, |above| all[above].2)),
    };
    let rig = Rig { joints: all.iter().map(joint).collect(), ..Default::default() };
    let body = Body::of(&rig);
    let at = |role: Role| body.get(role).map(|joint| all[joint].2);
    assert_eq!(body.missing(), vec![]);
    assert_eq!([at(Role::UpperLeg(Side::Left)), at(Role::UpperArm(Side::Left))], [Some(hind[0].into()), Some(front[0].into())]);
    assert!(body.has_four_legs(&rig) && body.front(&rig) == Some(Vec3::Z));
}

#[test]
fn a_mesh_that_is_called_leg_is_no_shin() {
    let mut rig = person(USUAL, |role| {
        let of = |side: Side, what: &str| format!("{what}.{}", if side == Side::Left { "L" } else { "R" });
        match role {
            Role::UpperLeg(side) => of(side, "UpperLeg"),
            Role::LowerLeg(side) => of(side, "LowerLeg"),
            role => mixamo(role),
        }
    });
    for side in ["L", "R"] {
        let at = |name: String| rig.joints.iter().position(|joint| joint.name == name).unwrap();
        let (thigh, shin) = (at(format!("UpperLeg.{side}")), at(format!("LowerLeg.{side}")));
        rig.joints.iter_mut().for_each(|joint| joint.parent = joint.parent.map(|parent| parent + u32::from(parent as usize >= shin)));
        rig.joints.insert(shin, Joint { name: format!("Leg.{side}"), parent: Some(thigh as u32), rest: Placement::IDENTITY });
    }
    let body = Body::of(&rig);
    assert_eq!(body.missing(), vec![]);
    let names = SIDES.map(|side| rig.joints[body.get(Role::LowerLeg(side)).unwrap()].name.as_str());
    assert_eq!(names, ["LowerLeg.L", "LowerLeg.R"]);
}

/// What is known of real models: `HORIZON_MODELS` is a folder with any number of them, in folders of their own if somebody
/// likes. Each has to have all that a clip needs, or say that it goes on four legs.
#[test]
#[ignore = "needs files that aren't part of the project"]
fn real_models_are_known() {
    let mut open = vec![std::path::PathBuf::from(std::env::var("HORIZON_MODELS").expect("HORIZON_MODELS names a folder"))];
    let mut wrong = vec![];
    while let Some(at) = open.pop() {
        if at.is_dir() {
            // Projects and what runs left behind begin with a line.
            let is_own = at.file_name().is_some_and(|name| name.to_string_lossy().starts_with('_'));
            open.extend(std::fs::read_dir(&at).unwrap().filter(|_| !is_own).map(|entry| entry.unwrap().path()));
            continue;
        }
        let name = at.to_string_lossy().replace('\\', "/");
        let ending = name.rsplit('.').next().unwrap().to_lowercase();
        if !["glb", "gltf", "vrm"].contains(&ending.as_str()) {
            continue;
        }
        let bytes = std::fs::read(&at).unwrap();
        let mut model = match horizon_mesh3d::import::import_motion(&format!("{name}.glb"), &bytes, &NoFiles) {
            Ok(model) => model,
            Err(error) => {
                println!("{name}: {error}");
                continue;
            }
        };
        let said = hang_together(&mut model, &ByHand::new());
        let motion = Motion::of_model(model, &ByHand::new());
        let mapping = Mapping::of(&motion.rig, &ByHand::new());
        let body = &mapping.body;
        let missing: Vec<_> = body.missing().iter().map(Role::says).collect();
        let four = body.has_four_legs(&motion.rig);
        println!("{name}: {} joints, {} known, front {:?}, four legs {four}, missing {missing:?}", motion.rig.joints.len(), body.joints.len(), body.front(&motion.rig));
        let of = |role: &Role| format!("{} {}", role.says(), motion.rig.joints[body.get(*role).unwrap()].name);
        println!("  by place: {:?}", by_place(&mapping).iter().map(of).collect::<Vec<_>>());
        let main = body.joints.keys().filter(|role| !matches!(role, Role::Finger(..)));
        println!("  all: {:?}", main.map(of).collect::<Vec<_>>());
        said.iter().for_each(|said| println!("  {said}"));
        if !missing.is_empty() {
            wrong.push(name);
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// Puts a lid and a jaw with a lip on the head, and a bone on which the whole person hangs. Their axes point anywhere too.
fn with_a_face(mut rig: Rig, head: &str, build: Build) -> Rig {
    let mut dice = Dice(build.seed * 0x51_7CC1 + 5);
    let head = joint_named(&rig, head);
    let mut last = [head, head, head];
    for (number, (name, on, at)) in
        [("Lid", 0, Vec3::new(0.03, 0.05, 0.08)), ("Jaw", 1, Vec3::new(0.0, -0.02, 0.02)), ("Lip", 2, Vec3::new(0.0, -0.04, 0.1))].into_iter().enumerate()
    {
        let places = at_rest(&rig.joints);
        let at = Vec3::from(places[head].translation) + build.turned * at * build.size;
        let place = Affine3A::from_rotation_translation(build.turned * dice.turn(), at);
        let rest = Placement::of(&(places[last[on]].inverse() * place));
        rig.joints.push(Joint { name: name.into(), parent: Some(last[on] as u32), rest });
        last[(number + 1).min(2)] = rig.joints.len() - 1;
    }
    rig.joints.iter_mut().for_each(|joint| joint.parent = Some(joint.parent.map_or(0, |parent| parent + 1)));
    rig.joints.insert(0, Joint { name: "Armature".into(), parent: None, rest: Placement::IDENTITY });
    rig
}

/// A clip in which nothing of the body moves. The lid is shut for 50 ms, the jaw opens, and the lip goes out on a curve.
fn a_face_moves(rig: &Rig) -> Clip {
    let at = |name: &str| joint_named(rig, name);
    let rest = |name: &str| rig.joints[at(name)].rest;
    let turned = |name: &str, x: f32| (rest(name).rotation * Quat::from_rotation_x(x)).normalize();
    let lid = Keys {
        between: Between::Linear,
        times: vec![0.0, 0.41, 0.45, 0.5, 0.6, 2.0],
        values: [0.0, 0.0, 0.7, 0.7, 0.0, 0.0].map(|x| turned("Lid", x)).to_vec(),
    };
    let jaw = Keys { between: Between::Step, times: vec![0.0, 0.8, 1.4], values: [0.0, 0.4, 0.1].map(|x| turned("Jaw", x)).to_vec() };
    let lip = rest("Lip").translation;
    let out = lip + lip.normalize() * lip.length() * 0.2;
    let lip = Keys { between: Between::Cubic, times: vec![0.0, 1.0, 2.0], values: vec![Vec3::ZERO, lip, Vec3::ZERO, Vec3::ZERO, out, Vec3::ZERO, Vec3::ZERO, lip, Vec3::ZERO] };
    let away = Keys { between: Between::Linear, times: vec![0.0, 2.0], values: vec![Vec3::ZERO, Vec3::Z * 3.0] };
    let tracks = vec![
        (at("Armature") as u32, Track::Translation(away)),
        (at("Lid") as u32, Track::Rotation(lid)),
        (at("Jaw") as u32, Track::Rotation(jaw)),
        (at("Lip") as u32, Track::Translation(lip)),
    ];
    Clip { name: "Talk".into(), seconds: 2.0, tracks }
}

#[test]
fn a_face_moves_as_in_the_file_down_to_a_blink() {
    let from = motion(with_a_face(person(USUAL, unreal), "head", USUAL));
    let body = Body::of(&from.rig);
    let clip = a_face_moves(&from.rig);
    // On the same skeleton nothing at all is lost, also not between two frames.
    let carried = carry_over(&from, &body, &clip, &from, &body, &Carry::default()).unwrap();
    let (mut wanted, mut is) = (vec![], vec![]);
    for time in (0..=400).map(|step| step as f32 * 0.005) {
        from.rig.sample(&clip, time, &mut wanted);
        from.rig.sample(&carried, time, &mut is);
        for name in ["Lid", "Jaw", "Lip"] {
            let at = joint_named(&from.rig, name);
            let (turned, moved) = (is[at].rotation.angle_between(wanted[at].rotation), is[at].translation.distance(wanted[at].translation));
            assert!(turned < 0.002 && moved < 0.0002, "{name} is off by {turned} and {moved} after {time} s");
        }
    }
    // What carries the whole person belongs to the way over the ground, which the hips have already.
    assert!(!carried.tracks.iter().any(|(joint, _)| *joint as usize == joint_named(&from.rig, "Armature")));

    // Backwards the jaw jumps at the same moments.
    let how = Carry { part: Some([1.6, 0.2]), ..Carry::default() };
    let carried = carry_over(&from, &body, &clip, &from, &body, &how).unwrap();
    for time in (0..140).map(|step| step as f32 * 0.01 + 0.003) {
        from.rig.sample(&clip, 1.6 - time, &mut wanted);
        from.rig.sample(&carried, time, &mut is);
        let jaw = joint_named(&from.rig, "Jaw");
        let turned = is[jaw].rotation.angle_between(wanted[jaw].rotation);
        assert!(turned < 0.002, "backwards the jaw is off by {turned} after {time} s");
    }
}

#[test]
fn a_face_with_other_axes_and_of_another_size_moves_the_same() {
    let from = motion(with_a_face(person(USUAL, unreal), "head", USUAL));
    let body = Body::of(&from.rig);
    let clip = a_face_moves(&from.rig);
    let turned = Quat::from_rotation_x(FRAC_PI_2);
    let build = Build { seed: 3, turned, size: 100.0, ..USUAL };
    let to = motion(with_a_face(person(build, mixamo), &mixamo(Role::Head), build));
    let own = Body::of(&to.rig);
    let carried = carry_over(&from, &body, &clip, &to, &own, &Carry::default()).unwrap();
    let head = |rig: &Rig, body: &Body, clip: &Clip, time: f32, name: &str| {
        let places = places(rig, clip, time);
        Vec3::from(places[joint_named(rig, name)].translation) - Vec3::from(places[body.get(Role::Head).unwrap()].translation)
    };
    for time in [0.0, 0.47, 0.9, 1.0, 1.5, 2.0] {
        for name in ["Lid", "Jaw", "Lip"] {
            let wanted = head(&from.rig, &body, &clip, time, name);
            let is = turned.inverse() * head(&to.rig, &own, &carried, time, name) / 100.0;
            assert!(is.distance(wanted) < 0.0005, "{name} is at {is} from the head and not at {wanted} after {time} s");
        }
    }
    // Without a name nobody knows which bone is meant, and what a file doesn't move stays out of the clip.
    let mut other = to.clone();
    let lid = joint_named(&other.rig, "Lid");
    other.rig.joints[lid].name = "Other".into();
    let carried = carry_over(&from, &body, &clip, &other, &own, &Carry::default()).unwrap();
    assert!(!carried.tracks.iter().any(|(joint, _)| *joint as usize == lid));
}

#[test]
fn bones_that_do_not_come_along_are_named() {
    let from = motion(with_a_face(person(USUAL, unreal), "head", USUAL));
    let body = Body::of(&from.rig);
    let mut clip = a_face_moves(&from.rig);
    let to = motion(with_a_face(person(USUAL, mixamo), &mixamo(Role::Head), USUAL));
    let own = Body::of(&to.rig);
    // Three of the face, and what carries the person.
    assert_eq!(moved_bones(&from, &body, &clip, &to, &own), Came { along: 4, left: vec![] });
    assert_eq!(moved_bones(&from, &body, &clip, &to, &own).says(4), None);
    // Without a face the same clip loses it, and says so. Keys of the pose at rest count for nothing.
    let bare = motion(person(USUAL, mixamo));
    let hand = body.get(Role::Hand(Side::Left)).unwrap();
    let still = Keys { between: Between::Linear, times: vec![0.0, 1.0], values: vec![from.rig.joints[hand].rest.rotation; 2] };
    clip.tracks.push((hand as u32, Track::Rotation(still)));
    let came = moved_bones(&from, &body, &clip, &bare, &Body::of(&bare.rig));
    assert_eq!(came.says(4).unwrap(), "1 of 4 moved bones came along, without Lid, Jaw and Lip");
    assert_eq!(came.says(1).unwrap(), "1 of 4 moved bones came along, without Lid and 2 more");
    // Nor does the end of a bone count that the clip holds still in another pose, but one that moves does.
    let mut ends = motion(person(USUAL, unreal));
    let head = body.get(Role::Head).unwrap() as u32;
    let mut end = Joint { name: "head_leaf".into(), parent: Some(head), ..ends.rig.joints[head as usize].clone() };
    end.rest.rotation = Quat::IDENTITY;
    ends.rig.joints.push(end);
    ends.stance.push(*ends.stance.last().unwrap());
    let ends_of = |turns: [f32; 2]| {
        let values = turns.map(Quat::from_rotation_x).to_vec();
        let keys = Keys { between: Between::Linear, times: vec![0.0, 1.0], values };
        let clip = Clip { tracks: vec![(ends.rig.joints.len() as u32 - 1, Track::Rotation(keys))], ..clip.clone() };
        moved_bones(&ends, &Body::of(&ends.rig), &clip, &bare, &Body::of(&bare.rig)).left
    };
    assert_eq!(ends_of([0.1, 0.1]), Vec::<String>::new());
    assert_eq!(ends_of([0.1, 0.3]), ["head_leaf"]);
    // A whole body comes along, although the backs have another number of joints.
    let from = motion(person(Build { spine: 5, ..USUAL }, unreal));
    let body = Body::of(&from.rig);
    let clip = self::clip(&from.rig, &body, 1.0, |time| Vec3::Y * 0.1 * time, swings);
    assert_eq!(moved_bones(&from, &body, &clip, &bare, &Body::of(&bare.rig)).left, Vec::<String>::new());
}

/// Reads real files: `HORIZON_CLIPS` is a folder with any number of them, and `HORIZON_FIGURE` the figure they are for.
#[test]
#[ignore = "needs files that aren't part of the project"]
fn real_files_are_read_and_carried_over() {
    let folder = std::env::var("HORIZON_CLIPS").expect("HORIZON_CLIPS names a folder");
    let figure = std::env::var("HORIZON_FIGURE").ok();
    let figure = figure.map(|path| read(&path, &std::fs::read(&path).unwrap(), &NoFiles, &ByHand::new()).unwrap());
    let own = figure.as_ref().map(|figure| Body::of(&figure.rig));
    let mut open = vec![std::path::PathBuf::from(folder)];
    while let Some(at) = open.pop() {
        if at.is_dir() {
            open.extend(std::fs::read_dir(&at).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let name = at.to_string_lossy().to_string();
        if crate::MotionFormat::of(&name).is_none() {
            continue;
        }
        let begun = std::time::Instant::now();
        let bytes = std::fs::read(&at).unwrap();
        match read(&name, &bytes, &NoFiles, &ByHand::new()) {
            Err(error) => println!("FAILS {error}"),
            Ok(motion) => {
                let body = Body::of(&motion.rig);
                let missing: Vec<_> = body.missing().iter().map(Role::says).collect();
                println!("{name}: {} joints, {} known, missing {missing:?}, {} clips, {:?}", motion.rig.joints.len(), body.joints.len(), motion.rig.clips.len(), begun.elapsed());
                let (Some(figure), Some(own), true) = (&figure, &own, missing.is_empty()) else { continue };
                for clip in &motion.rig.clips {
                    let begun = std::time::Instant::now();
                    match carry_over(&motion, &body, clip, figure, own, &Carry::default()) {
                        Err(error) => println!("  FAILS {}: {error}", clip.name),
                        Ok(carried) => {
                            let took = begun.elapsed();
                            let loose = carry_over(&motion, &body, clip, figure, own, &Carry { feet: false, ..Default::default() }).unwrap();
                            // How deep a hand goes at most, with it held and without.
                            let lowest = |clip: &Clip| {
                                let times = (0..=(clip.seconds * 30.0) as usize).map(|frame| frame as f32 / 30.0);
                                let hands = times.flat_map(|time| SIDES.map(|side| hand_of(&figure.rig, own, clip, side, time).0));
                                hands.fold(f32::MAX, f32::min)
                            };
                            println!("  {}: {:.2} s, {took:?}, hands down to {:.3}, loose {:.3}", carried.name, carried.seconds, lowest(&carried), lowest(&loose));
                        }
                    }
                }
                damage(&name, &bytes, if bytes.len() < 300_000 { 400 } else { 20 });
            }
        }
    }
}
