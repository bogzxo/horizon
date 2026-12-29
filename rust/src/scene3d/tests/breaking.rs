//! Things that break, from the blow to the list of instances.

use super::*;
use crate::assets2d::standard_snapshot_codecs;
use crate::assets3d::Whole;
use crate::assets3d::pieces::broken_up;
use crate::blockout3d::pieces::serial;
use crate::nature::{Happenings, SurfaceType, Weather, What};
use crate::physics3d::{Collider3D, ColliderShape3D, Physics3D, RigidBody3D};
use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::render3d::particles::Look;

const DT: f32 = 1.0 / 60.0;

/// What the cook service does before each tick.
fn provide(world: &mut World) {
    let mut all = std::mem::take(world.resources.get_or_default::<Pieces3D>());
    for made in all.wanted(world) {
        if made.cooked.is_none() {
            let Whole::Block(tree) = &made.pieces.of else { continue };
            let rig = broken_up(&tree.mesh().unwrap(), &made.pieces.cutting, &serial).map(|mesh| mesh.rig.unwrap());
            made.answer(rig.as_ref().map(Some).map_err(ToString::to_string));
        }
    }
    all.tell(world);
    world.resources.insert(all);
}

fn tick(world: &mut World) {
    provide(world);
    world.fixed_update(DT);
}

/// A wall on the ground and a ball that flies at it.
fn yard(surface: SurfaceType) -> (Stage, EntityId, EntityId) {
    let mut stage = Stage::new();
    let ground = place(&mut stage.world, Vec3::Y * -0.5);
    stage.world.add(ground, PrototypeBlock3D { size: Vec3::new(20.0, 1.0, 20.0), ..Default::default() });
    let wall = place(&mut stage.world, Vec3::Y);
    stage.world.add(wall, PrototypeBlock3D { size: Vec3::new(3.0, 2.0, 0.3), surface, ..Default::default() });
    stage.world.add(wall, Breakable3D { seed: 3, ..Default::default() });
    let ball = place(&mut stage.world, Vec3::new(0.3, 1.2, 3.0));
    stage.world.add(ball, RigidBody3D { mass: Some(80.0), velocity: Vec3::Z * -18.0, ..Default::default() });
    stage.world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.25, ..Default::default() });
    (stage, wall, ball)
}

fn is_broken(stage: &Stage, id: EntityId) -> bool {
    stage.world.get::<Breakable3D>(id).unwrap().is_broken()
}

fn shown(frame: &WorldFrame3D, id: EntityId) -> Vec<GpuInstance> {
    let is = |i: &&GpuInstance| i.flags & INSTANCE_VISIBLE != 0 && i.entity == id.index() as u32;
    frame.instances.iter().filter(is).copied().collect()
}

/// Where each piece is in the world, by its bones.
fn bones(frame: &WorldFrame3D, id: EntityId) -> Vec<GpuInstance> {
    let start = shown(frame, id)[0].pose as usize;
    assert_ne!(start, 0, "it has bones");
    frame.instances[start + 1..=start + 1 + frame.instances[start].user as usize].to_vec()
}

fn rig_of(stage: &Stage, id: EntityId) -> Arc<Rig> {
    let of = stage.world.resources.get::<Pieces3D>().unwrap().of(id).unwrap().clone();
    let Whole::Block(tree) = &of.of else { panic!() };
    broken_up(&tree.mesh().unwrap(), &of.cutting, &serial).unwrap().rig.unwrap()
}

#[test]
fn a_wall_breaks_in_one_frame_without_a_gap_or_a_jump() {
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    let mut renderer = FakeRenderer::default();
    let mut before = None;
    let mut broke = None;
    for step in 0..40 {
        tick(&mut stage.world);
        // The picture is a little before the tick, so the first one of a broken wall still has all pieces near their places.
        let frame = stage.frame_at(0.25);
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances, "nothing that has moved is left out");
        let now = shown(&frame, wall);
        assert_eq!(now.len(), 1, "it is there once, as a whole or in pieces");
        if !is_broken(&stage, wall) {
            before = Some(now[0].mesh);
            continue;
        }
        assert_ne!(Some(now[0].mesh), before);
        let rig = rig_of(&stage, wall);
        for (number, (bone, now)) in rig.bones.iter().zip(bones(&frame, wall)).enumerate() {
            // Where its middle has gone.
            let home = rig.joints[number].rest.translation;
            let in_mesh = -Vec3::from(bone.bind.translation);
            let at = Vec3::from(now.world.map(|row| Vec3::new(row[0], row[1], row[2]).dot(in_mesh) + row[3]));
            let far = at.distance(home);
            // A quarter of a tick at twice the speed of the ball.
            assert!(far < 0.15, "piece {number} is {far} m from its place");
            assert_eq!(now.world, now.prev_world, "it wasn't there before, so it hasn't moved");
        }
        broke = Some(step);
        break;
    }
    let broke = broke.expect("the ball breaks the wall");
    assert!((5..15).contains(&broke), "{broke}");

    // The pieces fall and come to rest, and then nothing is sent any more.
    for _ in 0..900 {
        tick(&mut stage.world);
        let frame = stage.frame();
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances);
    }
    let still = |stage: &Stage| {
        let breaks = stage.world.get::<Breakable3D>(wall).unwrap();
        !breaks.is_moving()
    };
    assert!(still(&stage), "after fifteen seconds they lie");
    let low = bones(&stage.frame(), wall);
    assert_eq!(low, bones(&stage.frame(), wall));
}

/// The same blow gives the same pieces at the same places, however often somebody draws them.
#[test]
fn two_runs_end_in_the_same_places() {
    let run = |frames: usize| {
        let (mut stage, wall, _) = yard(SurfaceType::Brick);
        for step in 0..200 {
            tick(&mut stage.world);
            (0..(step + 1) % (frames + 1)).for_each(|part| drop(stage.frame_at(part as f32 * 0.3)));
        }
        assert!(is_broken(&stage, wall));
        stage.world.get::<Breakable3D>(wall).unwrap().clone()
    };
    assert_eq!(run(0), run(3));
}

#[test]
fn a_saved_game_has_the_pieces_where_they_lay() {
    let (mut stage, wall, _) = yard(SurfaceType::Clay);
    let codecs = standard_snapshot_codecs(None).unwrap();
    let whole = stage.world.snapshot(&codecs).unwrap();
    for _ in 0..60 {
        tick(&mut stage.world);
    }
    let later = stage.world.snapshot(&codecs).unwrap();
    let broken = stage.world.get::<Breakable3D>(wall).unwrap().clone();
    assert!(broken.is_broken());
    for _ in 0..30 {
        tick(&mut stage.world);
    }
    let end = stage.world.get::<Breakable3D>(wall).unwrap().clone();

    stage.world.restore(&whole, &codecs).unwrap();
    tick(&mut stage.world);
    assert!(!is_broken(&stage, wall));
    assert!(!stage.world.resources.get::<Physics3D>().unwrap().is_broken(wall));

    stage.world.restore(&later, &codecs).unwrap();
    assert_eq!(*stage.world.get::<Breakable3D>(wall).unwrap(), broken);
    assert_eq!(shown(&stage.frame(), wall).len(), 1);
    for _ in 0..30 {
        tick(&mut stage.world);
    }
    assert_eq!(*stage.world.get::<Breakable3D>(wall).unwrap(), end, "it goes on as it did");
}

#[test]
fn the_pieces_go_with_their_component_and_come_back_with_mending() {
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    tick(&mut stage.world);
    let physics = stage.world.resources.get_mut::<Physics3D>().unwrap();
    physics.shatter(wall, None, None);
    // Twice in one tick.
    physics.shatter(wall, None, None);
    tick(&mut stage.world);
    assert!(is_broken(&stage, wall));
    let pieces = shown(&stage.frame(), wall)[0].mesh;
    stage.world.resources.get_mut::<Physics3D>().unwrap().mend(wall);
    tick(&mut stage.world);
    assert!(!is_broken(&stage, wall));
    let whole = shown(&stage.frame(), wall);
    assert!(whole.len() == 1 && whole[0].mesh != pieces);

    stage.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
    tick(&mut stage.world);
    assert!(is_broken(&stage, wall));
    let component = stage.world.entity(wall).unwrap().component_infos().nth(1).unwrap().id;
    assert!(stage.world.remove(component));
    tick(&mut stage.world);
    tick(&mut stage.world);
    assert!(!stage.world.resources.get::<Physics3D>().unwrap().is_broken(wall));
    assert_eq!(shown(&stage.frame(), wall).len(), 1);
}

/// The mesh of the pieces may still be on its way when the thing breaks.
#[test]
fn it_stands_whole_until_its_pieces_can_be_drawn() {
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    tick(&mut stage.world);
    stage.frame();
    let whole = shown(&stage.frame(), wall)[0].mesh;
    let (mut late, wall_of_late, _) = yard(SurfaceType::Stone);
    late.shelf.lock().unwrap().slow = true;
    tick(&mut late.world);
    late.frame();
    late.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall_of_late, None, None);
    tick(&mut late.world);
    assert!(is_broken(&late, wall_of_late) && shown(&late.frame(), wall_of_late).is_empty());
    late.shelf.lock().unwrap().slow = false;
    let frame = (0..4).map(|_| late.frame()).last().unwrap();
    assert_eq!(shown(&frame, wall_of_late).len(), 1);
    assert_ne!(bones(&frame, wall_of_late).len(), 0);
    assert_ne!(shown(&frame, wall_of_late)[0].mesh, whole, "these are its pieces");
}

/// The renderer reads the geometry of the pieces before anything breaks, and says when it is there.
#[test]
fn it_stands_whole_until_the_geometry_of_its_pieces_is_there() {
    let shatter = |stage: &mut Stage, wall: EntityId| {
        stage.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
        tick(&mut stage.world);
        assert!(is_broken(stage, wall));
    };
    let far = Vec3::new(0.0, 1.0, 200.0);
    for (is_near, comes_after) in [(true, Some(0)), (true, Some(3)), (false, Some(2)), (true, None)] {
        let (mut stage, wall, _) = yard(SurfaceType::Stone);
        if !is_near {
            stage.move_to(stage.camera, far);
        }
        tick(&mut stage.world);
        stage.frame();
        let frame = stage.frame();
        let whole = shown(&frame, wall)[0].mesh;
        assert_eq!(frame.soon.len(), usize::from(is_near), "it is read ahead if it is near");
        frame.link.is_ready(&[]);
        assert_eq!(stage.extractor.has_pieces_ready(), !is_near);
        if comes_after == Some(0) {
            frame.link.is_ready(&[frame.soon[0].id]);
            assert!(stage.extractor.has_pieces_ready());
        }
        shatter(&mut stage, wall);
        let mut waited = 0;
        loop {
            stage.extractor.set_time(5.0 + f64::from(waited) / 60.0);
            let frame = stage.frame();
            let now = shown(&frame, wall);
            assert_eq!(now.len(), 1, "it is there once, as a whole or in pieces");
            if now[0].mesh != whole {
                assert!(frame.soon.is_empty(), "what is in view asks for itself");
                break;
            }
            let [soon] = frame.soon[..] else { panic!("it waits for something that nobody reads") };
            assert!(soon.now && soon.mesh.0 != whole && soon.middle.distance(Vec3::Y) < 0.1 && soon.radius > 1.5, "{soon:?}");
            waited += 1;
            if Some(waited) == comes_after {
                frame.link.is_ready(&[soon.id]);
            }
        }
        // Six frames are a tenth of a second.
        let expected = comes_after.map_or(6..=7, |frames| frames..=frames);
        assert!(expected.contains(&waited), "near: {is_near}, there after {comes_after:?} frames: it waited for {waited}");
        // It doesn't become whole again because the renderer no longer speaks of it.
        stage.frame().link.is_ready(&[]);
        assert_ne!(shown(&stage.frame(), wall)[0].mesh, whole);
    }

    // Nothing at all can be drawn of its pieces for a while, so without the wall there would be a gap.
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    tick(&mut stage.world);
    stage.frame();
    let frame = stage.frame();
    let whole = shown(&frame, wall)[0].mesh;
    frame.link.is_ready(&[]);
    frame.link.is_absent(&[frame.soon[0].id]);
    shatter(&mut stage, wall);
    for at in 0..60 {
        stage.extractor.set_time(5.0 + f64::from(at) / 60.0);
        assert_eq!(shown(&stage.frame(), wall)[0].mesh, whole, "frame {at}");
    }
    frame.link.is_absent(&[]);
    assert_ne!(shown(&stage.frame(), wall)[0].mesh, whole, "it has waited long enough for the rest");

    // Time stands still in an editor, and nobody can read it.
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    tick(&mut stage.world);
    stage.frame();
    let whole = shown(&stage.frame(), wall)[0].mesh;
    stage.frame().link.is_ready(&[]);
    shatter(&mut stage, wall);
    let waited = (0..100).take_while(|_| shown(&stage.frame(), wall)[0].mesh == whole).count();
    assert!((20..40).contains(&waited), "{waited} frames");
}

/// An editor shows the pieces of what is chosen, without a tick and without telling physics.
#[test]
fn somebody_can_look_at_the_pieces_without_a_game() {
    let (mut stage, wall, _) = yard(SurfaceType::Stone);
    let other = place(&mut stage.world, Vec3::X * 8.0);
    stage.world.add(other, PrototypeBlock3D::default());
    stage.world.add(other, Breakable3D::default());
    let whole = shown(&stage.frame(), wall)[0].mesh;
    assert!(Pieces3D::looks(&stage.world).is_none() && !Pieces3D::lay_apart(&mut stage.world, 0.5));

    Pieces3D::look_at(&mut stage.world, Some(wall));
    provide(&mut stage.world);
    let look = Pieces3D::looks(&stage.world).unwrap().unwrap();
    assert!((12..=48).contains(&look.pieces), "{look:?}");
    assert!(look.shortest > 0.0 && look.shortest < look.longest && look.longest < 3.7, "{look:?}");
    assert!(look.largest > 0.0 && look.largest < 0.5 && look.splinters < look.pieces, "{look:?}");
    assert_eq!(stage.world.resources.get::<Pieces3D>().unwrap().of(other), None, "only one of them is cut");
    assert_eq!(shown(&stage.frame(), wall)[0].mesh, whole, "nothing changes before somebody asks for it");

    assert!(Pieces3D::lay_apart(&mut stage.world, 0.5));
    stage.frame();
    let frame = stage.frame();
    assert_eq!(shown(&frame, wall).len(), 1);
    assert_ne!(shown(&frame, wall)[0].mesh, whole);
    let rig = rig_of(&stage, wall);
    for (number, (bone, now)) in rig.bones.iter().zip(bones(&frame, wall)).enumerate() {
        let home = rig.joints[number].rest.translation;
        let in_mesh = -Vec3::from(bone.bind.translation);
        let gone = Vec3::from(now.world.map(|row| Vec3::new(row[0], row[1], row[2]).dot(in_mesh) + row[3])) - home;
        assert!(gone.abs_diff_eq(home * 0.5, 0.1), "piece {number} went {gone} from {home}");
    }
    let before = stage.world.get::<Breakable3D>(wall).unwrap().clone();
    assert!(Pieces3D::lay_apart(&mut stage.world, 0.5));
    assert_eq!(*stage.world.get::<Breakable3D>(wall).unwrap(), before);
    assert!(stage.world.resources.get::<Physics3D>().is_none(), "physics has nothing to do with it");

    // The next one that is chosen comes in its place.
    Pieces3D::look_at(&mut stage.world, Some(other));
    assert!(!is_broken(&stage, wall));
    assert_eq!(shown(&stage.frame(), wall)[0].mesh, whole);
    Pieces3D::look_at(&mut stage.world, None);
    provide(&mut stage.world);
    assert!(stage.world.resources.get::<Physics3D>().is_some(), "a game cuts all of them");
}

/// What the rain does to a wall it does to its pieces, and to the faces of the cracks as well.
#[test]
fn pieces_soak_up_the_rain_as_the_wall_did() {
    for made_of in [SurfaceType::Brick, SurfaceType::Glass] {
        let (mut stage, wall, _) = yard(made_of);
        tick(&mut stage.world);
        let soaks = |frame: &WorldFrame3D, slots: usize| {
            let first = shown(frame, wall)[0].material_base as usize;
            let of = |slot: usize| frame.materials[frame.instance_materials[first + slot] as usize].flags >> MATERIAL_SOAKS_SHIFT;
            (0..slots).map(of).collect::<Vec<_>>()
        };
        let whole = soaks(&stage.frame(), 1)[0];
        assert_eq!(whole, 1 + (made_of.facts().soaks * 254.0 + 0.5) as u32);
        stage.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
        tick(&mut stage.world);
        stage.frame();
        assert_eq!(soaks(&stage.frame(), 2), [whole; 2], "{made_of:?}");
    }
}

/// The inside of a wall is dry when it breaks, and the rain needs some seconds for it.
#[test]
fn a_fresh_crack_is_dry_for_a_while() {
    let (mut stage, wall, _) = yard(SurfaceType::Brick);
    let sky = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(sky, Weather { rain: 1.0, ..Default::default() });
    tick(&mut stage.world);
    stage.frame();
    let dry = |frame: &WorldFrame3D| {
        let first = shown(frame, wall)[0].material_base as usize;
        [0, 1].map(|slot| frame.materials[frame.instance_materials[first + slot] as usize].flags >> MATERIAL_DRY_SHIFT & 63)
    };
    stage.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
    tick(&mut stage.world);
    assert_eq!(dry(&stage.frame()), [0, 63]);
    for seconds in [3.5, 7.0] {
        stage.extractor.set_time(seconds);
        tick(&mut stage.world);
        stage.frame();
    }
    assert_eq!(dry(&stage.frame()), [0, 0]);
}

/// Rain binds the dust, and what breaks under water raises none.
#[test]
fn there_is_less_dust_in_the_rain_and_none_in_the_water() {
    let dust = |rain: f32, lake: bool| {
        let (mut stage, wall, _) = yard(SurfaceType::Stone);
        let sky = place(&mut stage.world, Vec3::ZERO);
        stage.world.add(sky, Weather { rain, ..Default::default() });
        if lake {
            let water = place(&mut stage.world, Vec3::Y * 4.0);
            stage.world.add(water, Water3D { size: Vec3::new(20.0, 4.0, 20.0), ..Default::default() });
        }
        for _ in 0..3 {
            tick(&mut stage.world);
            stage.frame();
        }
        stage.world.resources.get_mut::<Physics3D>().unwrap().shatter(wall, None, None);
        tick(&mut stage.world);
        let frame = stage.frame();
        let smoke = frame.emitters.iter().filter(|emitter| emitter.look == Look::Smoke);
        smoke.map(|emitter| emitter.start_color[3]).fold(0.0, f32::max)
    };
    let (clear, rain, lake) = (dust(0.0, false), dust(1.0, false), dust(0.0, true));
    assert!(clear > 0.0 && lake == 0.0, "{clear} {lake}");
    // A scene that begins in the rain is soaked from the start, and a little dust still rises.
    assert!(rain < clear && rain > 0.0, "{rain} {clear}");
}

/// A pier over a pond in a storm. The ball breaks it, the boards fall into the water, and the wind takes them along.
fn pier() -> (Stage, EntityId) {
    let mut stage = Stage::new();
    let world = &mut stage.world;
    let ground = place(world, Vec3::Y * -4.5);
    world.add(ground, PrototypeBlock3D { size: Vec3::new(60.0, 1.0, 60.0), ..Default::default() });
    let pond = place(world, Vec3::ZERO);
    world.add(pond, Water3D { size: Vec3::new(40.0, 4.0, 40.0), waves: 1.0, ..Default::default() });
    let sky = place(world, Vec3::ZERO);
    world.add(sky, Weather { wind: 0.7, rain: 0.8, clouds: 1.0, ..Default::default() });
    let pier = place(world, Vec3::Y * 0.8);
    world.add(pier, PrototypeBlock3D { size: Vec3::new(8.0, 0.12, 2.0), surface: SurfaceType::Wood, ..Default::default() });
    world.add(pier, Breakable3D { chunks: 40, ..Default::default() });
    let ball = place(world, Vec3::new(0.5, 5.0, 0.0));
    world.add(ball, RigidBody3D { mass: Some(200.0), ..Default::default() });
    world.add(ball, Collider3D { shape: ColliderShape3D::Sphere, radius: 0.3, surface: SurfaceType::Stone, ..Default::default() });
    (stage, pier)
}

#[test]
fn a_pier_that_breaks_in_a_storm_goes_the_same_way_every_time() {
    let codecs = standard_snapshot_codecs(None).unwrap();
    let (mut stage, pier) = pier();
    tick(&mut stage.world);
    let calm = stage.world.snapshot(&codecs).unwrap();
    let mut seen = 0;
    let mut told = vec![];
    for _ in 0..90 {
        tick(&mut stage.world);
        let all = stage.world.resources.get::<Happenings>().expect("the pond listens");
        told.extend(all.since(&mut seen).map(|one| one.what));
    }
    assert!(is_broken(&stage, pier));
    assert!(told.contains(&What::Break) && told.contains(&What::Splash));
    let middle = stage.world.snapshot(&codecs).unwrap();
    for _ in 0..240 {
        tick(&mut stage.world);
    }
    let end = stage.world.snapshot(&codecs).unwrap();

    stage.world.restore(&middle, &codecs).unwrap();
    for _ in 0..240 {
        tick(&mut stage.world);
    }
    assert!(stage.world.snapshot(&codecs).unwrap() == end, "after going back it went another way");
    // From the start, and this time somebody looks.
    stage.world.restore(&calm, &codecs).unwrap();
    for step in 0..330 {
        tick(&mut stage.world);
        (0..step % 3).for_each(|part| drop(stage.frame_at(part as f32 * 0.4)));
    }
    assert!(stage.world.snapshot(&codecs).unwrap() == end, "it goes another way when somebody looks");
}
