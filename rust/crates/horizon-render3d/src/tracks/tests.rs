use super::*;
use crate::raster::hardware::rig::Rig;

const FOOT: Press = Press { place: Vec3::new(3.0, 0.4, -2.0), size: 0.25, grass: 0.8, snow: 1.0 };

fn middle(now: &GpuNow, first: IVec2) -> Vec2 {
    (first.as_vec2() + Vec2::from(now.all[0].at)) * CELL
}

#[test]
fn a_print_is_heard_once_and_goes_away_by_itself() {
    let mut memory = Memory::default();
    memory.hear(1, 10.0, &[]);
    assert!(memory.go_on(10.0, Vec3::ZERO, 0.0).is_none() && !memory.is_there());
    memory.hear(2, 10.02, &[FOOT]);
    memory.hear(2, 10.02, &[FOOT]);
    let now = memory.go_on(10.02, Vec3::ZERO, 0.0).unwrap();
    assert_eq!((now.count, now.fresh, now.rises, now.fills), (1, 1, 0.0, 0.0));
    assert!(middle(&now, memory.first).distance(Vec2::new(3.0, -2.0)) < 1.0e-4);
    assert_eq!((now.low, now.high), ([256.0 + 22.0, 256.0 - 18.0], [256.0 + 26.0, 256.0 - 14.0]));
    // Of the snow nothing goes as long as none falls, and grass is up again after a while.
    let (mut steps, mut rises) = (0, 0.0);
    for frame in 1..=60 * 100 {
        if let Some(now) = memory.go_on(10.02 + f64::from(frame) / 60.0, Vec3::ZERO, 0.0) {
            assert!(now.count == 0 && now.fresh == 0 && now.fills == 0.0 && now.rises < 0.01, "{now:?}");
            steps += 1;
            rises += now.rises;
        }
    }
    assert!((80..160).contains(&steps), "{steps} steps in 100 seconds");
    assert!((0.8..0.82).contains(&rises) && memory.left == [0.0, FINEST], "{rises} {:?}", memory.left);
    // Then it snows.
    let mut fills = 0.0;
    for frame in 1..=60 * 30 {
        fills += memory.go_on(111.0 + f64::from(frame) / 60.0, Vec3::ZERO, 0.05).map_or(0.0, |now| now.fills);
    }
    assert!((0.98..1.02).contains(&fills) && !memory.is_there(), "{fills}");
    memory.hear(3, 150.0, &[FOOT]);
    assert_eq!(memory.go_on(150.0, Vec3::ZERO, 0.0).unwrap().fresh, 1);
}

/// Wherever the camera is, a print is on the same texel, and the pass runs only once for each metre.
#[test]
fn a_print_stays_where_it_is_while_the_camera_goes() {
    let mut memory = Memory::default();
    memory.hear(1, 1.0, &[FOOT]);
    memory.go_on(1.0, Vec3::ZERO, 0.0).unwrap();
    let (mut before, mut steps) = (memory.first, 0);
    // 10 m in a second.
    for frame in 1..=60 {
        let eye = Vec3::new(frame as f32 / 6.0, 1.7, -0.3);
        if let Some(now) = memory.go_on(1.0 + f64::from(frame) / 60.0, eye, 0.0) {
            assert_eq!(IVec2::from(now.before), before, "what the last step wrote");
            steps += 1;
        }
        before = memory.first;
        assert_eq!(memory.first % STRIDE, IVec2::ZERO);
        let off = (memory.first + SIDE as i32 / 2).as_vec2() * CELL - Vec2::new(eye.x, eye.z);
        assert!(off.abs().max_element() <= 0.5 * CELL * STRIDE as f32 + 1.0e-4, "{off}");
    }
    assert!((9..=13).contains(&steps), "{steps}");
}

#[test]
fn a_world_that_goes_back_forgets_and_what_nobody_saw_is_gone() {
    let mut memory = Memory::default();
    memory.hear(1, 100.0, &[FOOT]);
    memory.go_on(100.0, Vec3::ZERO, 0.0).unwrap();
    memory.hear(2, 95.0, &[]);
    assert!(memory.go_on(95.0, Vec3::ZERO, 0.0).is_none() && !memory.is_there());
    for frame in 0..200 {
        memory.hear(3 + frame, 96.0 + frame as f64 / 60.0, &[FOOT]);
        assert!(memory.waiting.len() <= MOST);
    }
    memory.hear(300, 120.0, &[]);
    assert!(memory.go_on(120.0, Vec3::ZERO, 0.0).is_none());
}

#[test]
fn of_too_many_the_widest_press() {
    let mut memory = Memory::default();
    let all: Vec<_> = (0..100).map(|i| Press { size: 0.2 + i as f32 * 0.01, ..FOOT }).collect();
    memory.hear(1, 1.0, &all);
    let now = memory.go_on(1.0, Vec3::ZERO, 0.0).unwrap();
    assert_eq!(now.count, MOST as u32);
    assert!(now.all.iter().all(|one| one.wide > 0.87 / CELL), "{:?}", now.all.map(|one| one.wide));
    // One that is nothing, or nowhere, isn't among them.
    let nothing = [Press { grass: 0.0, snow: 0.0, ..FOOT }, Press { size: 0.0, ..FOOT }, Press { place: Vec3::NAN, ..FOOT }];
    memory.hear(2, 1.1, &nothing);
    assert!(memory.waiting.is_empty());
}

/// Somebody walks through a meadow and over a bridge, and the camera goes along.
#[test]
#[ignore = "needs a GPU"]
fn the_ground_keeps_prints_where_they_were_made() {
    Rig::each(module_path!(), "the_ground_keeps_prints_where_they_were_made", |rig| {
        let gpu = &rig.gpu;
        let (mut tracks, mut map) = (Tracks::default(), TracksMap::empty(gpu));
        let mut world = RenderWorld3D::default();
        let texel = |place: Vec3| {
            let cell = (Vec2::new(place.x, place.z) / CELL).floor().as_ivec2() & (SIDE as i32 - 1);
            (cell.y * SIDE as i32 + cell.x) as usize
        };
        let mut frame = |seconds: f64, eye: Vec3, presses: &[Press]| -> Vec<[u8; 4]> {
            world.epoch += 1;
            world.seconds = seconds;
            world.ground.remembers = true;
            world.ground.presses = presses.to_vec();
            let mut encoder = rig.device.encoder("tracks");
            tracks.go_on(gpu, &mut Commands::new(gpu, &mut encoder), &mut map, &world, eye);
            let cells = map.cells.texture();
            let words = rig.read(encoder, &[(cells, horizon_gpu::TextureAspect::All, 1)]).remove(0);
            words.into_iter().map(u32::to_le_bytes).collect()
        };
        let first = frame(1.0, Vec3::ZERO, &[FOOT]);
        let [grass, snow, ..] = first[texel(FOOT.place + 0.01)];
        assert!(grass.abs_diff(204) <= 1 && snow == 255, "{}: {grass} {snow}", rig.name);
        assert!(first.iter().filter(|cell| cell[1] > 0).count() <= 16, "a foot is no larger");
        // The way outwards, a quarter of a turn further along z than along x.
        let [along_x, along_z] = [Vec3::X, Vec3::Z].map(|way| first[texel(FOOT.place + 0.01 + way * 0.1)][3]);
        assert!(along_x < 40 || along_x > 215, "{}: {along_x}", rig.name);
        assert!((30..100).contains(&along_z), "{}: {along_z}", rig.name);

        // 20 m on, with another foot there. The first is still where it was, a little up again.
        let other = Press { place: Vec3::new(24.0, 0.4, 1.0), ..FOOT };
        let second = frame(6.0, Vec3::new(20.0, 2.0, 0.0), &[other]);
        let [grass, snow, ..] = second[texel(FOOT.place + 0.01)];
        assert!((180..200).contains(&grass) && snow == 255, "{}: {grass} {snow}", rig.name);
        assert!(second[texel(other.place + 0.01)][1] == 255);
        // A step on a bridge above it is another print.
        let above = Press { place: FOOT.place + Vec3::Y * 5.0, snow: 0.5, ..FOOT };
        let third = frame(6.1, Vec3::new(20.0, 2.0, 0.0), &[above]);
        assert!(third[texel(FOOT.place + 0.01)][1].abs_diff(128) <= 1);
        // Away and back again, and it is gone.
        frame(6.2, Vec3::new(120.0, 2.0, 0.0), &[]);
        let last = frame(6.3, Vec3::ZERO, &[]);
        assert!(last.iter().all(|cell| cell[..2] == [0; 2]), "{}", rig.name);
    });
}
