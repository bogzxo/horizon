use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use glam::{Affine3A, Quat, Vec3};
use horizon_mesh3d::import::NoFiles;
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Rig, Track, turn_of};

use crate::body::{Body, FINGERS, Finger, Role, SIDES, Side};
use crate::{Carry, Motion, MotionError, Way, at_rest, carry_over, read};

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
    let own = Body::of(&chair.rig);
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
    let motion = read("takes/Walk.BVH", BVH.as_bytes(), &NoFiles).unwrap();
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
    let says = |text: &str| read("a.bvh", text.as_bytes(), &NoFiles).unwrap_err().to_string();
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
    assert!(matches!(read("a.max", b"", &NoFiles), Err(MotionError::UnknownFormat { .. })));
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
    let motion = read("Kick.fbx", FBX.as_bytes(), &NoFiles).unwrap();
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
        match read(name, &bytes, &NoFiles) {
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

/// Reads real files: `HORIZON_CLIPS` is a folder with any number of them, and `HORIZON_FIGURE` the figure they are for.
#[test]
#[ignore = "needs files that aren't part of the project"]
fn real_files_are_read_and_carried_over() {
    let folder = std::env::var("HORIZON_CLIPS").expect("HORIZON_CLIPS names a folder");
    let figure = std::env::var("HORIZON_FIGURE").ok().map(|path| read(&path, &std::fs::read(&path).unwrap(), &NoFiles).unwrap());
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
        match read(&name, &bytes, &NoFiles) {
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
