use std::sync::Arc;

use glam::{Affine3A, Quat, Vec3};

use super::*;
use crate::assets2d::standard_snapshot_codecs;
use crate::assets3d::AssetPath;
use crate::components3d::{Ragdoll3D, provide_rig, somebody_for_tests};
use crate::physics3d::{Collider3D, ColliderShape3D};
use crate::render3d::nanite::mesh3d::rig::{Between, Clip, Keys, Track};
use crate::scene::{Spatial, Transform3D};

pub(super) const TICK: f32 = 1.0 / 60.0;

pub(super) fn joint(rig: &Rig, name: &str) -> usize {
    rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap()
}

/// The figure with the ponytail. "Stand" doesn't move at all, "Swing" turns the trunk and the arms once a second, and "Lie" ends.
/// All of them hold the ponytail up in the air, as somebody who made the clips without looking might have.
pub(super) fn rig() -> Arc<Rig> {
    const KEYS: usize = 60;
    let mut rig = (*somebody_for_tests()).clone();
    let turns = |of: &dyn Fn(f32) -> Quat| Keys {
        between: Between::Linear,
        times: (0..=KEYS).map(|key| key as f32 / KEYS as f32).collect(),
        values: (0..=KEYS).map(|key| of(key as f32 / KEYS as f32 * std::f32::consts::TAU)).collect(),
    };
    let up = (joint(&rig, "Ponytail01") as u32, Track::Rotation(turns(&|_| Quat::from_rotation_x(2.5))));
    // Arms that hang down, as those of somebody who stands.
    let hangs = |name: &str, down: f32, by: f32| {
        let turn = move |at: f32| Quat::from_rotation_x(by * at.sin()) * Quat::from_rotation_z(down);
        (joint(&rig, name) as u32, Track::Rotation(turns(&turn)))
    };
    let trunk = (joint(&rig, ":Spine") as u32, Track::Rotation(turns(&|at| Quat::from_rotation_y(0.15 * at.sin()))));
    let arms = |by: f32| [hangs("LeftArm", 1.4, by), hangs("RightArm", -1.4, -by)];
    let clip = |name: &str, tracks: Vec<(u32, Track)>| Clip { name: name.into(), seconds: 1.0, tracks };
    let clips = [
        clip("Stand", [up.clone()].into_iter().chain(arms(0.0)).collect()),
        clip("Swing", [up.clone(), trunk].into_iter().chain(arms(0.4)).collect()),
        clip("Lie", vec![up]),
    ];
    rig.clips.extend(clips);
    assert!(rig.is_sound());
    Arc::new(rig)
}

fn put_figure(world: &mut World, rig: &Arc<Rig>, clip: &str) -> EntityId {
    let figure = world.spawn("Figure");
    world.set_spatial(figure, Spatial::D3(Transform3D::default()));
    let asset = AssetPath::new("hero.glb");
    world.add(figure, Mesh3D { asset: asset.clone(), ..Default::default() });
    world.add(figure, Animator3D::new(clip));
    provide_rig(world, &asset, Some(rig));
    figure
}

fn is_plain(world: &World, figure: EntityId, rig: &Rig) -> bool {
    let animator = world.get::<Animator3D>(figure).unwrap();
    let (mut clips, mut posed) = (Poses::default(), Poses::default());
    animator.clips(rig, 1.0, &mut clips);
    animator.pose(rig, 1.0, &mut posed);
    clips.pose == posed.pose
}

/// Somebody whom the tests push around, without physics. They look along -Z.
pub(super) struct Stage {
    pub world: World,
    pub figure: EntityId,
    pub rig: Arc<Rig>,
}

impl Stage {
    fn new(clip: &str) -> Self {
        Self::of(rig(), clip)
    }

    pub fn of(rig: Arc<Rig>, clip: &str) -> Self {
        let mut world = World::new();
        let figure = put_figure(&mut world, &rig, clip);
        Self { world, figure, rig }
    }

    fn with(clip: &str, soft: SoftMotion3D) -> Self {
        let mut stage = Self::new(clip);
        stage.world.add(stage.figure, soft);
        stage
    }

    fn animator(&mut self) -> &mut Animator3D {
        self.world.get_mut::<Animator3D>(self.figure).unwrap()
    }

    pub fn go_on(&mut self, ticks: usize) {
        (0..ticks).for_each(|_| self.world.fixed_update(TICK));
    }

    /// Goes on that fast and turns that fast to the left.
    pub fn moves(&mut self, velocity: Vec3, turns: f32, ticks: usize, mut each: impl FnMut(&Self)) {
        for _ in 0..ticks {
            let entity = self.world.entity_mut(self.figure).unwrap();
            let transform = entity.transform3d_mut().unwrap();
            transform.position += velocity * TICK;
            transform.rotation = Quat::from_rotation_y(turns * TICK) * transform.rotation;
            self.world.fixed_update(TICK);
            each(self);
        }
    }

    /// Every joint in the space of the model.
    fn places(&self, alpha: f32) -> Vec<Affine3A> {
        let mut made = Poses::default();
        self.world.get::<Animator3D>(self.figure).unwrap().pose(&self.rig, alpha, &mut made);
        made.places
    }

    fn at(&self, name: &str) -> Vec3 {
        self.places(1.0)[joint(&self.rig, name)].translation.into()
    }

    /// Where the clips alone have it.
    fn clip_at(&self, name: &str) -> Vec3 {
        let mut made = Poses::default();
        self.world.get::<Animator3D>(self.figure).unwrap().clips(&self.rig, 1.0, &mut made);
        self.rig.joints_of(&made.pose)[joint(&self.rig, name)].translation.into()
    }

    /// The end of the ponytail as seen from its joint, in the axes of the world.
    fn hair(&self) -> Vec3 {
        let (rig, places) = (&self.rig, self.places(1.0));
        let (at, rest) = (joint(rig, "Ponytail01"), rig.joints_of(&rig.rest()));
        let bone = rig.bones.iter().find(|bone| bone.joint as usize == at).unwrap();
        let middle = (bone.low + bone.high) * 0.5;
        let tip = rest[at].inverse().transform_point3((rest[at] * bone.bind).transform_point3(middle));
        let matrix = self.world.world_matrix(self.figure).unwrap();
        matrix.transform_vector3(places[at].transform_point3(tip) - Vec3::from(places[at].translation))
    }
}

/// The first harmonic of a value over whole seconds: how large it is, and where in a round its middle on the way up is.
fn harmonic(values: &[f32]) -> (f32, f32) {
    let (mut sin, mut cos) = (0.0, 0.0);
    for (tick, value) in values.iter().enumerate() {
        let (s, c) = (tick as f32 * TICK * std::f32::consts::TAU).sin_cos();
        (sin, cos) = (sin + value * s, cos + value * c);
    }
    (sin.hypot(cos) * 2.0 / values.len() as f32, (-cos).atan2(sin) / std::f32::consts::TAU)
}

#[test]
fn without_any_of_it_a_pose_is_that_of_the_clips() {
    for soft in [SoftMotion3D { amount: 0.0, ..Default::default() }, SoftMotion3D { amount: f32::NAN, ..Default::default() }] {
        let mut stage = Stage::with("Swing", soft);
        stage.moves(Vec3::X * 4.0, 2.0, 40, |stage| {
            let animator = stage.world.get::<Animator3D>(stage.figure).unwrap();
            assert!(animator.soft().is_none());
            let (mut clips, mut all) = (Poses::default(), Poses::default());
            animator.clips(&stage.rig, 0.3, &mut clips);
            animator.pose(&stage.rig, 0.3, &mut all);
            assert_eq!(clips.pose, all.pose);
        });
    }
    // Switched off, it is off as well, and not the usual amount.
    let mut stage = Stage::with("Swing", SoftMotion3D::default());
    stage.go_on(5);
    assert!(stage.animator().soft().is_some());
    let id = stage.world.entity(stage.figure).unwrap().component_infos().find(|info| info.type_id == TypeId::of::<SoftMotion3D>()).unwrap().id;
    stage.world.set_enabled(id, false);
    stage.go_on(2);
    assert!(stage.animator().soft().is_none());
}

#[test]
fn the_graphics_switch_fades_to_the_clips_and_releases_the_solver() {
    let mut stage = Stage::new("Stand");
    SoftBodyMotion3D::set_enabled(&mut stage.world, false);
    stage.go_on(4);
    assert!(stage.animator().soft().is_none());
    assert!(!stage.world.resources.contains::<SoftMotions3D>());

    SoftBodyMotion3D::set_enabled(&mut stage.world, true);
    stage.go_on(1);
    let strength = stage.animator().soft().unwrap().strength;
    assert!(strength[0] > 0.0 && strength[0] < 1.0);
    assert_eq!(strength[1], 0.0);
    stage.go_on(30);
    let hair = joint(&stage.rig, "Ponytail01");
    let full = stage.places(1.0)[hair];
    let mut clips = Poses::default();
    stage.world.get::<Animator3D>(stage.figure).unwrap().clips(&stage.rig, 1.0, &mut clips);
    let plain = stage.rig.joints_of(&clips.pose)[hair];
    assert_ne!(full, plain);

    SoftBodyMotion3D::set_enabled(&mut stage.world, false);
    stage.go_on(1);
    assert!(stage.places(0.0)[hair].abs_diff_eq(full, 1.0e-5));
    let faded = stage.places(1.0)[hair];
    assert_ne!(faded, full);
    assert_ne!(faded, plain);
    assert!(stage.animator().soft().unwrap().track.was.is_none());

    stage.go_on(30);
    assert!(stage.animator().soft().is_none());
    assert_eq!(stage.places(0.5)[hair], plain);
    assert!(!stage.world.resources.contains::<SoftMotions3D>());
}

#[test]
fn a_scene_without_scripts_starts_in_the_configured_pose() {
    use crate::{EngineConfig, Frame, GameEngine, Scene, SceneContext};

    struct Figure(Arc<Rig>);
    impl Scene for Figure {
        fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
            put_figure(ctx.world, &self.0, "Stand");
        }
        fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {}
    }

    let rig = rig();
    for enabled in [false, true] {
        let mut engine = GameEngine::new(EngineConfig { soft_motion: enabled, ..Default::default() });
        engine.resize([320, 240], 1.0);
        engine.start(Figure(rig.clone()));
        for _ in 0..8 {
            engine.tick(TICK);
            let world = engine.scenes.world().unwrap();
            let figure = world.find("Figure").unwrap();
            if !enabled {
                assert!(world.get::<Animator3D>(figure).unwrap().soft().is_none());
                assert!(is_plain(world, figure, &rig));
            }
        }
        let world = engine.scenes.world().unwrap();
        let figure = world.find("Figure").unwrap();
        assert_eq!(is_plain(world, figure, &rig), !enabled);
    }
}

#[cfg(feature = "scripting")]
#[test]
fn the_script_changes_the_animation_pose_in_both_directions() {
    use crate::assets2d::{Assets2D, SceneAssets};
    use crate::content::{ContentStore, MemorySource};
    use crate::gameplay::{GameplayHost, ScriptProject, ScriptSource, TickInput};

    let path = "scenes/Main.scene.hor";
    let source = MemorySource::from_embedded(&[(path, b"scene 3d\nentity Switch { Probe probe {} }")]).unwrap();
    let store = Assets2D::new(Arc::new(ContentStore::new(Arc::new(source))));
    let assets = SceneAssets::new(&store, path);
    let script = ScriptSource::new("scripts/Probe.hor", r#"behaviour Probe {
        var tick: int = 0;
        on fixed_tick(dt) {
            this.tick += 1;
            if this.tick == 4 { pipeline3d.soft_motion = true; }
            if this.tick == 32 { pipeline3d.soft_motion = false; }
        }
    }"#);
    let project = ScriptProject {
        scripts: vec![script],
        is_3d: true,
        manifest: r#"project { name: "Settings", soft_motion: false }"#.into(),
        ..Default::default()
    };
    let mut host = GameplayHost::for_project(project, Some(assets.clone())).unwrap();
    let mut stage = Stage::new("Stand");
    let spec = assets.scene_spec(path).unwrap();
    assert!(spec.apply_with(&mut stage.world, host.registry(), Some(&assets)).is_clean());

    for _ in 0..3 {
        host.step(&mut stage.world, TICK, &TickInput::default()).unwrap();
        assert!(is_plain(&stage.world, stage.figure, &stage.rig));
        assert!(stage.animator().soft().is_none());
    }
    for _ in 3..31 {
        host.step(&mut stage.world, TICK, &TickInput::default()).unwrap();
    }
    assert!(!is_plain(&stage.world, stage.figure, &stage.rig));

    host.step(&mut stage.world, TICK, &TickInput::default()).unwrap();
    assert!(!SoftBodyMotion3D::is_enabled(&stage.world.resources));
    assert!(!is_plain(&stage.world, stage.figure, &stage.rig));
    for _ in 0..15 {
        host.step(&mut stage.world, TICK, &TickInput::default()).unwrap();
    }
    assert!(is_plain(&stage.world, stage.figure, &stage.rig));
    assert!(stage.animator().soft().is_none());
}

#[test]
fn feet_stay_while_somebody_breathes_and_shifts_their_weight() {
    let mut stage = Stage::new("Stand");
    let (mut hips, mut chest) = ([f32::MAX, f32::MIN], [f32::MAX, f32::MIN]);
    for _ in 0..60 * 20 {
        stage.go_on(1);
        for foot in ["LeftFoot", "RightFoot"] {
            let off = stage.at(foot).distance(stage.clip_at(foot));
            assert!(off < 1.0e-4, "{foot} {off}");
        }
        let (side, up) = (stage.at("Hips").x, stage.at("Neck").z - stage.at("Spine2").z);
        hips = [hips[0].min(side), hips[1].max(side)];
        chest = [chest[0].min(up), chest[1].max(up)];
    }
    let (shifts, breathes) = (hips[1] - hips[0], chest[1] - chest[0]);
    assert!((0.008..0.035).contains(&shifts), "{shifts}");
    assert!((0.002..0.012).contains(&breathes), "{breathes}");
}

#[test]
fn the_head_comes_after_the_chest_and_the_hips_do_not_sway_more() {
    let mut stage = Stage::new("Swing");
    stage.go_on(120);
    let names = [":Spine", "Spine2", "Head", "LeftArm", "LeftForeArm", "LeftHand"];
    let mut turned = names.map(|_| vec![]);
    for _ in 0..120 {
        stage.go_on(1);
        let places = stage.places(1.0);
        for (name, turned) in names.iter().zip(&mut turned) {
            let is_arm = name.starts_with("Left");
            let turn = turn_of(&places[joint(&stage.rig, name)]);
            let down = turn * Vec3::NEG_X;
            turned.push(if is_arm { down.z } else { (turn * Vec3::Z).x });
        }
    }
    let [spine, chest, head, arm, forearm, hand] = turned.map(|turned| harmonic(&turned));
    let after = |one: (f32, f32), other: (f32, f32)| (one.1 - other.1 + 0.5).rem_euclid(1.0) - 0.5;
    println!("spine {spine:?} chest {chest:?} head {head:?} arm {arm:?} forearm {forearm:?} hand {hand:?}");
    assert!(after(chest, spine) > 0.0005 && (0.005..0.15).contains(&after(head, chest)), "{spine:?} {chest:?} {head:?}");
    assert!(after(forearm, arm) > 0.003 && after(hand, forearm) > 0.003, "{arm:?} {forearm:?} {hand:?}");
    // As far as in the clip, but for what the arm has from the trunk.
    for (name, is) in [("spine", spine), ("chest", chest), ("head", head)] {
        assert!((is.0 / 0.15 - 1.0).abs() < 0.08, "{name}: {}", is.0);
    }
    for tick in 0..60 {
        stage.go_on(1);
        let off = (stage.at("Hips") - stage.clip_at("Hips")).length();
        assert!(off < 0.03, "{tick}: {off}");
    }
}

/// How far the neck is in front of the hips.
fn leans(stage: &Stage) -> f32 {
    stage.at("Hips").z - stage.at("Neck").z
}

#[test]
fn somebody_leans_into_a_start_and_back_against_a_stop() {
    let mut stage = Stage::with("Stand", SoftMotion3D { breathing: 0.0, weight_shift: 0.0, ..Default::default() });
    stage.go_on(30);
    let stands = leans(&stage);
    let mut most = 0.0f32;
    let mut change = |stage: &mut Stage, from: f32, to: f32| (1..16).for_each(|tick| stage.moves(Vec3::Z * -(from + (to - from) * tick as f32 / 15.0), 0.0, 1, |stage| most = most.max(leans(stage) - stands)));
    // A quarter of a second from standing to running, as scripts do it.
    change(&mut stage, 0.0, 4.5);
    stage.moves(Vec3::NEG_Z * 4.5, 0.0, 90, |stage| most = most.max(leans(stage) - stands));
    let runs = leans(&stage) - stands;
    let mut all = vec![];
    for tick in 1..90 {
        stage.moves(Vec3::NEG_Z * (4.5 - 0.3 * tick as f32).max(0.0), 0.0, 1, |stage| all.push(leans(stage) - stands));
    }
    // The trunk goes on over the feet that stand, and comes back a little too far, once.
    let long = stage.clip_at("Neck").distance(stage.clip_at("Hips"));
    let past = all.iter().copied().fold(0.0, f32::max);
    let first = all.iter().position(|by| *by == past).unwrap();
    let back = all[first..].iter().copied().fold(0.0, f32::min);
    let turns = [most, past, back].map(|by| (by / long).asin().to_degrees());
    println!("degrees: start {:.1}, stop {:.1} after {first} ticks, then {:.1}", turns[0], turns[1], turns[2]);
    assert!((4.0..11.0).contains(&turns[0]) && runs.abs() < 0.005, "{turns:?} {runs}");
    assert!((4.0..6.5).contains(&turns[1]) && (-1.6..-0.2).contains(&turns[2]), "{turns:?}");
    // At rest a second and a half after it began.
    assert!((leans(&stage) - stands).abs() < 1.0e-3, "{}", leans(&stage) - stands);
    // To the inside of a curve to the left, which is -X for somebody who begins along -Z.
    let mut inside = 0.0;
    let mut way = Vec3::NEG_Z * 4.5;
    for tick in 0..60 {
        way = Quat::from_rotation_y(2.5 * TICK) * way;
        stage.moves(way, 2.5, 1, |stage| {
            if tick > 40 {
                inside = stage.at("Hips").x - stage.at("Neck").x;
            }
        });
    }
    assert!((0.01..0.16).contains(&inside), "{inside}");
}

#[test]
fn in_a_turn_the_shoulders_and_then_the_arms_arrive_after_the_hips() {
    let mut stage = Stage::with("Stand", SoftMotion3D { breathing: 0.0, weight_shift: 0.0, ..Default::default() });
    stage.go_on(30);
    // Which way a joint looks in the world, beside where the clip has it.
    let behind = |stage: &Stage, name: &str| {
        let animator = stage.world.get::<Animator3D>(stage.figure).unwrap();
        let mut made = Poses::default();
        animator.clips(&stage.rig, 1.0, &mut made);
        let at = joint(&stage.rig, name);
        let (is, clip) = (turn_of(&stage.places(1.0)[at]), turn_of(&stage.rig.joints_of(&made.pose)[at]));
        let by = is * clip.inverse();
        -(if by.w < 0.0 { -by } else { by }).to_scaled_axis().y.to_degrees()
    };
    let names = ["Spine2", "Head", "LeftArm", "LeftForeArm"];
    let mut most = [0.0f32; 4];
    stage.moves(Vec3::ZERO, 4.7, 20, |stage| names.iter().zip(&mut most).for_each(|(name, most)| *most = most.max(behind(stage, name))));
    let late = most.map(|most| most.to_radians() / 4.7 * 1000.0);
    println!("behind by degrees {most:?}, ms {late:?}");
    assert!(late[1] < 40.0 && late[0] < late[2] && (55.0..150.0).contains(&late[2]) && (70.0..150.0).contains(&late[3]), "{late:?}");
    stage.moves(Vec3::ZERO, 0.0, 90, |_| {});
    assert!(names.iter().all(|name| behind(&stage, name).abs() < 0.3));
}

#[test]
fn nothing_goes_past_its_limit_however_wild_it_gets() {
    let mut stage = Stage::new("Swing");
    let mut random = 1u32;
    for number in 0..40 {
        let mut next = || {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        let (way, turns) = (Vec3::new(next(), next(), next()) * 12.0, next() * 20.0);
        stage.moves(way, turns, 1 + number % 7, |stage| {
            for (at, place) in stage.places(1.0).iter().enumerate() {
                assert!(place.is_finite(), "{at}");
            }
            for name in ["Head", "LeftHand", "RightHand"] {
                let off = stage.at(name).distance(stage.clip_at(name));
                assert!(off < 0.65, "{name} {off}");
            }
            let hair = stage.hair().length();
            assert!((hair - stage_hair()).abs() < 1.0e-3, "as long as ever: {hair}");
        });
    }
}

fn stage_hair() -> f32 {
    Vec3::new(0.0, -0.175, 0.05).length()
}

#[test]
fn a_teleport_moves_nothing_and_a_stall_does_not_either() {
    let mut stage = Stage::with("Stand", SoftMotion3D { breathing: 0.0, weight_shift: 0.0, ..Default::default() });
    stage.go_on(120);
    let before: Vec<Vec3> = stage.places(1.0).iter().map(|place| place.translation.into()).collect();
    let (hair, far) = (stage.hair(), Vec3::new(300.0, 20.0, -50.0));
    stage.moves(far / TICK, 0.0, 1, |stage| {
        for alpha in [0.0, 0.5, 1.0] {
            for (is, was) in stage.places(alpha).iter().zip(&before) {
                assert!(Vec3::from(is.translation).distance(*was) < 1.0e-3);
            }
        }
    });
    assert!(stage.hair().distance(hair) < 1.0e-3);
    stage.world.fixed_update(0.5);
    stage.world.fixed_update(0.5);
    assert!(stage.hair().distance(hair) < 1.0e-3 && stage.at("Head").distance(before[joint(&stage.rig, "Head")]) < 1.0e-3);
}

#[test]
fn a_frame_goes_from_one_tick_to_the_next_without_a_step() {
    let mut stage = Stage::new("Swing");
    stage.go_on(30);
    let mut was = stage.places(1.0);
    stage.moves(Vec3::X * 3.0, 3.0, 60, |stage| {
        for (number, (is, was)) in stage.places(0.0).iter().zip(&was).enumerate() {
            let far = Vec3::from(is.translation).distance(was.translation.into());
            assert!(far < 5.0e-4, "{} {far}", stage.rig.joints[number].name);
        }
        was = stage.places(1.0);
    });
}

#[test]
fn a_ponytail_hangs_swings_and_comes_to_rest() {
    let mut stage = Stage::with("Stand", SoftMotion3D { breathing: 0.0, weight_shift: 0.0, ..Default::default() });
    stage.go_on(120);
    let rests = stage.hair();
    assert!(rests.normalize().dot(Vec3::NEG_Y) > 0.9, "the keys of the clip have it in the air: {rests}");
    let mut back = 0.0f32;
    stage.moves(Vec3::NEG_Z * 4.5, 0.0, 60, |stage| back = back.max(stage.hair().z - rests.z));
    let (mut to_the_front, mut last) = (0.0f32, 0);
    let mut tick = 0;
    stage.moves(Vec3::ZERO, 0.0, 180, |stage| {
        tick += 1;
        to_the_front = to_the_front.min(stage.hair().z - rests.z);
        if stage.hair().distance(rests) > 1.0e-3 {
            last = tick;
        }
    });
    println!("back {back}, to the front {to_the_front}, rests after {last} ticks");
    assert!(back > 0.03, "{back}");
    // The head and the neck are in the way there.
    assert!(to_the_front < -0.002, "{to_the_front}");
    assert!(last < 120, "{last}");
}

#[test]
fn a_ponytail_goes_with_the_wind_and_hangs_still_without_one() {
    use crate::nature::{Weather, WeatherNow};
    let mut stage = Stage::with("Stand", SoftMotion3D { breathing: 0.0, weight_shift: 0.0, ..Default::default() });
    let mut blows = |wind: f32| {
        let weather = Weather { wind, wind_direction: 90.0, gusts: 0.0, ..Default::default() };
        stage.world.resources.insert(WeatherNow::settled(&weather, 0.0));
        stage.go_on(240);
        let hair = stage.hair();
        stage.go_on(1);
        (hair, stage.hair().distance(hair))
    };
    let (calm, still) = blows(0.0);
    let (wind, _) = blows(0.5);
    let (after, still_again) = blows(0.0);
    println!("calm {calm}, in the wind {wind}, after it {after}");
    // The wind blows along z. The hair keeps its length.
    assert!(wind.z - calm.z > 0.01, "{calm} {wind}");
    assert!((wind.length() - calm.length()).abs() < 1.0e-3);
    assert!(after.distance(calm) < 2.0e-3 && still.max(still_again) < 1.0e-4, "{after} {still} {still_again}");
}

#[test]
fn a_head_looks_where_it_should_and_an_arm_that_waves_is_that_of_its_clip() {
    let mut stage = Stage::new("Swing");
    let place = Vec3::new(1.5, 1.4, -4.0);
    stage.animator().look_at("mixamorig:Head", place, 1.0);
    stage.go_on(90);
    let head = joint(&stage.rig, "Head");
    let looked = stage.rig.joints_of(&stage.rig.rest())[head];
    stage.moves(Vec3::ZERO, 0.0, 60, |stage| {
        // Beside what the clip does, which turns it with the trunk.
        let mut made = Poses::default();
        stage.world.get::<Animator3D>(stage.figure).unwrap().clips(&stage.rig, 1.0, &mut made);
        let clip = turn_of(&stage.rig.joints_of(&made.pose)[head]) * turn_of(&looked).inverse();
        let is = turn_of(&stage.places(1.0)[head]) * turn_of(&looked).inverse();
        let front = (is * clip.inverse()) * Vec3::NEG_Z;
        let wanted = (place - stage.at("Head")).normalize();
        assert!(front.angle_between(wanted) < 0.012, "{}", front.angle_between(wanted));
    });
    let mut stage = Stage::new("Stand");
    stage.animator().play_layer("mixamorig:LeftArm", "Swing", 0.1, true);
    stage.go_on(30);
    let (hand, arm) = (joint(&stage.rig, "LeftHand"), joint(&stage.rig, "LeftArm"));
    stage.moves(Vec3::X * 2.0, 1.0, 60, |stage| {
        let mut made = Poses::default();
        stage.world.get::<Animator3D>(stage.figure).unwrap().clips(&stage.rig, 1.0, &mut made);
        let (clips, places) = (stage.rig.joints_of(&made.pose), stage.places(1.0));
        let way = |places: &[Affine3A]| Vec3::from(places[hand].translation - places[arm].translation);
        assert!(way(&clips).distance(way(&places)) < 1.0e-4);
    });
}

#[test]
fn a_pose_that_is_held_and_one_at_its_end_come_to_rest() {
    let mut stage = Stage::new("Stand");
    stage.go_on(30);
    stage.animator().stop();
    stage.go_on(2);
    assert!(!stage.animator().is_moving());
    let was = stage.places(1.0);
    stage.go_on(60);
    assert_eq!(was, stage.places(1.0));

    let mut stage = Stage::new("Lie");
    stage.animator().looping = false;
    stage.go_on(60 * 6);
    assert!(!stage.animator().is_moving(), "nobody breathes who lies there after a clip");
}

/// A character with the figure below it on level ground, and `high` metres above it.
fn character(high: f32) -> (Stage, EntityId) {
    let mut stage = Stage::new("Stand");
    let world = &mut stage.world;
    let ground = world.spawn("ground");
    world.set_spatial(ground, Spatial::D3(Transform3D::at(Vec3::NEG_Y * 0.5)));
    world.add(ground, Collider3D { size: Vec3::new(60.0, 1.0, 60.0), ..Default::default() });
    let hero = world.spawn("Hero");
    world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::Y * high)));
    world.add(hero, CharacterBody3D::default());
    let (shape, offset) = (ColliderShape3D::Capsule, Vec3::Y * 0.9);
    world.add(hero, Collider3D { shape, radius: 0.3, height: 1.8, offset, ..Default::default() });
    world.set_parent(stage.figure, Some(hero)).unwrap();
    (stage, hero)
}

#[test]
fn knees_give_way_on_landing_and_the_feet_stay_where_they_are() {
    for (high, wanted) in [(0.4, 0.015..0.05), (0.7, 0.04..0.065), (4.0, 0.08..0.175)] {
        let (mut stage, hero) = character(high);
        let (mut deepest, mut after, mut landed) = (0.0f32, 0.0, None);
        for tick in 0..150 {
            let velocity = &mut stage.world.get_mut::<CharacterBody3D>(hero).unwrap().velocity;
            velocity.y = if landed.is_some() { 0.0 } else { velocity.y - 9.81 * TICK };
            stage.go_on(1);
            if stage.world.resources.get::<Physics3D>().and_then(|physics| physics.character(hero)).is_some_and(|state| state.on_floor) {
                landed.get_or_insert(tick);
            }
            let Some(landed) = landed else { continue };
            after = stage.clip_at("Hips").y - stage.at("Hips").y;
            deepest = deepest.max(after);
            assert!(tick > landed || after.abs() < 1.0e-3, "{high}: it still comes down in this tick, and sinks by {after} beside that");
            for foot in ["LeftFoot", "RightFoot"] {
                let off = stage.at(foot).distance(stage.clip_at(foot));
                assert!(off < 5.0e-4, "{tick} {foot} {off}");
            }
            if tick > landed + 60 {
                assert!(after.abs() < 1.0e-3, "{high}: {after} after {} ticks", tick - landed);
            }
        }
        println!("{high} m: {deepest} deep");
        assert!(wanted.contains(&deepest), "{high}: {deepest}, {after}");
    }
}

#[test]
fn a_snapshot_goes_on_the_same_way() {
    let mut stage = Stage::new("Swing");
    stage.moves(Vec3::new(1.0, 0.0, -3.0), 1.0, 47, |_| {});
    let codecs = standard_snapshot_codecs(None).unwrap();
    let snapshot = stage.world.snapshot(&codecs).unwrap();
    let go_on = |stage: &mut Stage| {
        let mut all = vec![];
        stage.moves(Vec3::new(0.0, 0.0, -1.0), -2.0, 40, |stage| all.push(stage.places(0.6)));
        all
    };
    let first = go_on(&mut stage);
    stage.world.restore(&snapshot, &codecs).unwrap();
    assert!(first == go_on(&mut stage));
}

#[test]
fn hair_goes_on_swinging_on_somebody_who_falls() {
    let mut stage = Stage::new("Stand");
    let mut ragdoll = Ragdoll3D::default();
    ragdoll.active = true;
    stage.world.add(stage.figure, ragdoll);
    let entity = stage.world.entity_mut(stage.figure).unwrap();
    entity.transform3d_mut().unwrap().position.y = 3.0;
    let mut turned = 0.0f32;
    stage.go_on(2);
    let was = stage.hair();
    for _ in 0..60 {
        stage.go_on(1);
        turned = turned.max(stage.hair().angle_between(was));
        assert!(stage.places(1.0).iter().all(|place| place.is_finite()));
    }
    assert!(turned > 0.05, "{turned}");
}

#[test]
fn names_say_what_hangs() {
    let rig = rig();
    assert!(!SoftPlan::of(&rig, &Anatomy::of(&rig)).chains.is_empty());
    // One without bones that anybody knows has nothing of it.
    let mut door = (*rig).clone();
    door.joints.truncate(1);
    door.joints[0].name = "Tail".into();
    (door.bones, door.clips) = (vec![], vec![]);
    let plan = SoftPlan::of(&door, &Anatomy::of(&door));
    assert!(plan.is_empty());
}
