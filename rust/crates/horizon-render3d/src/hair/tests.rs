//! That a `.groom` file comes back as it was and a broken one is refused, how many strands there are at each size, and that strands take
//! the place of the cards on DX12 and Vulkan.

use bytemuck::Zeroable;
use glam::Quat;
use horizon_nanite::gpu::{GpuMaterial, INSTANCE_FORCE_MASKED, INSTANCE_STRANDS_SHIFT};
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::GiMode;
use crate::light::tests::{NOON_LUX, Shot, Stage, gi_view, looking, sun_from};
use crate::raster::hardware::rig::{Random, Rig};

/// Strands that stand on a ball with a radius of 10 cm, 8 cm long.
fn ball(strands: u32, points: u32) -> Groom {
    let mut random = Random(7);
    let half = Vec3::splat(0.2);
    let mut groom = Groom {
        points,
        low: -half,
        high: half,
        slot: "hair".into(),
        bones: vec!["Head".into(), "Tail1".into()],
        pairs: vec![[0, 0], [0, 1]],
        ..Default::default()
    };
    for strand in 0..strands {
        let way = (random.rotation() * Vec3::Y).normalize();
        for point in 0..points {
            let along = point as f32 / (points - 1) as f32;
            let place = way * (0.1 + 0.08 * along) + Vec3::Y * -0.03 * along * along;
            groom.places.push(((place + half) / (half * 2.0) * 65535.0).round().to_array().map(|value| value as u16));
            groom.weights.push(u16::from(strand % 5 == 0) | ((along * 4095.0) as u16) << 4);
            groom.normals.push([128 + (strand % 100) as u8, (point * 7) as u8]);
            groom.openness.push((along * 255.0) as u8);
            groom.widths.push(255);
        }
        groom.guides.push((strand % 3) as u16);
    }
    groom.guide_places = groom.places[..3 * points as usize].to_vec();
    groom
}

#[test]
fn a_groom_comes_back_as_it_was() {
    let groom = ball(500, 16);
    let file = groom.write();
    assert_eq!(Groom::read(&file).unwrap(), groom);
    assert!(file.len() < 500 * 16 * 12, "{} bytes", file.len());
    let first = groom.place(0);
    assert!((first.length() - 0.1).abs() < 1e-4, "{first}");
    let words = groom.words();
    assert_eq!((words.len(), words[0][0] & 0xffff), (8000, u32::from(groom.places[0][0])));
}

#[test]
fn a_broken_groom_is_refused() {
    let file = ball(40, 8).write();
    let why = |bytes: &[u8]| Groom::read(bytes).unwrap_err().to_string();
    assert!(why(b"").contains("no .groom file") && why(b"glTF\x02\0\0\0\0").contains("no .groom file"));
    let changed = |at: usize, value: u8| {
        let mut file = file.clone();
        file[at] = value;
        file
    };
    assert!(why(&changed(7, 2)).contains("version 2"));
    assert!(why(&changed(11, 200)).contains("strands"));
    assert!(why(&changed(12, 1)).contains("1 points on a strand"));
    // One strand less than there are.
    assert!(why(&changed(8, 39)).contains("more points"));
    assert!(why(&changed(8, 41)).contains("too early"));
    for end in [9, 30, 60, file.len() / 2, file.len() - 9] {
        assert!(Groom::read(&file[..end]).is_err(), "cut at {end}");
    }
    // Whatever a byte says, it is read or refused.
    for at in 0..file.len().min(400) {
        let _ = Groom::read(&changed(at, 255));
    }
    let mut lost = ball(4, 4);
    lost.weights[5] = 9;
    assert!(why(&lost.write()).contains("bones that aren't there"));
    lost = ball(4, 4);
    lost.pairs[1] = [0, 7];
    assert!(why(&lost.write()).contains("a bone that isn't there"));
    lost = ball(4, 4);
    lost.guides[2] = 3;
    assert!(why(&lost.write()).contains("guide"));
}

#[test]
fn hair_has_as_many_strands_as_its_height_needs() {
    let at = |pixels| {
        let Selection { strands, steps, .. } = selection(30_000, pixels);
        (strands, steps)
    };
    let near = |(strands, steps): (u32, u32), wanted: u32, points: u32| strands.abs_diff(wanted) * 20 <= wanted && steps == points;
    assert_eq!(at(1000.0), (30_000, 17));
    assert!(near(at(130.0), 4300, 6) && near(at(40.0), 1300, 4) && near(at(13.0), 430, 3), "{:?} {:?} {:?}", at(130.0), at(40.0), at(13.0));
    // Fewer strands cover as much as all of them, and neither number jumps.
    let mut last = selection(30_000, 10.0);
    for step in 1..=500 {
        let now = selection(30_000, 10.0 * 1.01f32.powi(step));
        assert!(now.strands >= last.strands && now.steps >= last.steps && now.steps - last.steps <= 1);
        assert!(now.strands as f32 <= last.strands as f32 * 1.02 + 1.0);
        assert!(now.thicker <= last.thicker && now.thicker * now.strands as f32 >= 30_000.0 * 0.999);
        last = now;
    }
    assert_eq!(selection(30_000, 5000.0).thicker, 1.0);
    assert_eq!(selection(0, 0.0).strands, 1);
    // About 30 m at 1080 lines.
    let camera = Camera::default();
    assert!((20.0..45.0).contains(&reach(&camera, 1080)), "{}", reach(&camera, 1080));
}

const SIZE: [u32; 2] = [320, 240];

/// Red cards in the shape of a ball, and strands that can take their place.
fn figure(rig: &Rig, away: f32) -> Stage {
    let camera = looking(Vec3::new(0.0, 0.1, away), Vec3::ZERO);
    let mut stage = Stage::new(rig, gi_view(SIZE, camera, GiMode::Off));
    let cards = stage.cook(&primitives::cuboid(Vec3::splat(0.12)));
    let red = GpuMaterial { base_color: [1.0, 0.0, 0.0, 1.0], roughness: 1.0, ..Default::default() };
    stage.place(cards, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, red);
    let still = |world: [[f32; 4]; 3]| GpuInstance { world, prev_world: world, ..Zeroable::zeroed() };
    let one = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    stage.world.instances[0].pose = 1;
    // Cards are always cut out of a texture.
    stage.world.instances[0].flags |= 1 << INSTANCE_STRANDS_SHIFT | INSTANCE_FORCE_MASKED;
    stage.world.instances.push(GpuInstance { user: 1, ..still([[0.0, 0.0, 0.0, 0.35], [0.2, 0.2, 0.2, 1.0], [0.0; 4]]) });
    stage.world.instances.extend([still(one); 2]);
    stage.world.environment.sun_direction = sun_from(50.0, 20.0);
    stage.world.environment.sun_color = [NOON_LUX; 3];
    stage.world.hair.push(Hair {
        groom: Arc::new(ball(6000, 8)),
        instance: 0,
        bones: vec![0, 1],
        root: [0.1, 0.1, 0.1],
        tip: [0.1, 0.1, 0.1],
        thickness: 0.0004,
        density: 1.0,
        gloss: 0.5,
    });
    stage.settle(rig);
    stage
}

fn class(shot: &Shot, pixel: usize) -> u32 {
    shot.params[pixel] >> 24 & 15
}

/// How likely each pixel of `figure` has hair, calculated from the strands that are drawn of a groom at the origin and the area of each.
fn coverage(groom: &Groom, eye: Vec3) -> Vec<f32> {
    let camera = looking(eye, Vec3::ZERO);
    let pixel = pixel_size(&camera, SIZE[1]);
    let picked = selection(groom.strands(), (groom.high.y - groom.low.y) / (eye.length() * pixel));
    let on_screen = |place: Vec3| {
        let seen = camera.rotation.inverse() * (place - eye);
        let at = glam::Vec2::new(seen.x, -seen.y) / (-seen.z * pixel) + glam::Vec2::new(SIZE[0] as f32, SIZE[1] as f32) / 2.0;
        (at, -seen.z * pixel)
    };
    const STEPS: usize = 32;
    let points = groom.points as usize;
    let mut empty = vec![1.0; (SIZE[0] * SIZE[1]) as usize];
    for strand in 0..picked.strands as usize {
        let ends = ((picked.strands as usize - strand) as f32 / (picked.strands as f32 * FADES)).min(1.0);
        // A strand has several steps in a pixel, but they don't lie over each other.
        let mut areas = std::collections::BTreeMap::<usize, f32>::new();
        for step in 0..(points - 1) * STEPS {
            let place = |step: usize| {
                let (point, part) = (strand * points + step / STEPS, (step % STEPS) as f32 / STEPS as f32);
                on_screen(if part > 0.0 { groom.place(point).lerp(groom.place(point + 1), part) } else { groom.place(point) })
            };
            let ((a, size), (b, _)) = (place(step), place(step + 1));
            let late = (((step as f32 + 0.5) / ((points - 1) * STEPS) as f32 - 0.55) / 0.45).clamp(0.0, 1.0);
            let kept = f32::from(groom.widths[strand * points + step / STEPS]) / 255.0;
            let width = 0.0004 * picked.thicker * ends * kept * (1.0 - 0.58 * late * late * (3.0 - 2.0 * late));
            let at = (a + b) / 2.0;
            *areas.entry(at.y as usize * SIZE[0] as usize + at.x as usize).or_default() += a.distance(b) * width / size;
        }
        for (pixel, area) in areas {
            empty[pixel] *= 1.0 - area.min(1.0);
        }
    }
    empty.into_iter().map(|empty: f32| 1.0 - empty).collect()
}

/// Whether as many pixels have hair as `coverage` expects, in the middle of the ball and in all of it. Each pixel has hair or has none,
/// so the number varies by chance, with the standard deviation of so many throws. Four of them are allowed.
fn is_covered(name: &str, shot: &Shot, covered: &[f32]) -> bool {
    let middle = |pixel: usize| (pixel % 320).abs_diff(160) < 15 && (pixel / 320).abs_diff(120) < 15;
    [("in the middle", true), ("in all", false)].into_iter().fold(true, |fits, (place, only_middle)| {
        let pixels = || (0..covered.len()).filter(|pixel| !only_middle || middle(*pixel));
        let found = pixels().filter(|pixel| shot.depth[*pixel] > 0.0 && class(shot, *pixel) == 7).count() as f32;
        let expected: f32 = pixels().map(|pixel| covered[pixel]).sum();
        let deviation = pixels().map(|pixel| covered[pixel] * (1.0 - covered[pixel])).sum::<f32>().sqrt();
        println!("{name}: {found} pixels with hair {place}, {expected} expected, standard deviation {deviation}");
        fits & ((found - expected).abs() < 4.0 * deviation)
    })
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn strands_take_the_place_of_the_cards() {
    Rig::each(module_path!(), "strands_take_the_place_of_the_cards", |rig| {
        let mut stage = figure(&rig, 0.8);
        let shot = stage.shoot(&rig);
        let there: Vec<_> = (0..shot.depth.len()).filter(|pixel| shot.depth[*pixel] > 0.0).collect();
        let strands: Vec<_> = there.iter().copied().filter(|pixel| class(&shot, *pixel) == 7).collect();
        println!("{}: {} pixels with strands of {}", rig.name, strands.len(), there.len());
        assert!(strands.len() > 2800 && strands.len() == there.len(), "{} of {}", strands.len(), there.len());
        let covered = coverage(&ball(6000, 8), Vec3::new(0.0, 0.1, 0.8));
        assert!(is_covered(rig.name, &shot, &covered), "the hair covers less or more than its strands");
        let light: f32 = strands.iter().map(|pixel| shot.hdr[*pixel].y).sum::<f32>() / strands.len() as f32;
        let dark = strands.iter().filter(|pixel| shot.hdr[**pixel].y <= 0.0).count();
        assert!(light > 100.0 && dark * 10 < strands.len(), "{light}, {dark} dark ones");
        // The pixels that a thin strand leaves out go through eight steps with TAA, so hair at rest is the same again after eight frames.
        let mut cycle: Vec<_> = (0..8).map(|_| stage.shoot(&rig)).collect();
        let after = cycle.pop().unwrap();
        assert!(after.color == shot.color && after.depth == shot.depth, "hair at rest is another one after eight frames");
        assert!(cycle.iter().all(|other| other.depth != shot.depth), "a step of the eight is there twice");
        // Nothing takes the mean of the steps without TAA, so there each frame is the same.
        stage.world.views[0].settings.taa = false;
        let [first, second] = [(); 2].map(|_| stage.shoot(&rig));
        assert!(first.color == second.color && first.depth == second.depth && first.hdr == second.hdr, "hair at rest moves without TAA");
        stage.world.views[0].settings.taa = true;

        // Without every fourth strand there are holes, and the calculation sees them.
        let mut thin = ball(6000, 8);
        thin.widths.chunks_mut(8).step_by(4).for_each(|strand| strand.fill(0));
        let whole = std::mem::replace(&mut stage.world.hair[0].groom, Arc::new(thin));
        assert!(!is_covered(rig.name, &stage.shoot(&rig), &covered), "a quarter of the strands is missing, and nothing says so");
        stage.world.hair[0].groom = whole;

        // It goes with its bones: a quarter of a meter to the right.
        for bone in 2..4 {
            let bone = &mut stage.world.instances[bone];
            (bone.world[0][3], bone.prev_world[0][3]) = (0.25, 0.25);
        }
        let moved = stage.shoot(&rig);
        let column = |shot: &Shot| {
            let strands: Vec<_> = (0..shot.depth.len()).filter(|pixel| class(shot, *pixel) == 7 && shot.depth[*pixel] > 0.0).collect();
            strands.iter().map(|pixel| (pixel % 320) as f32).sum::<f32>() / strands.len() as f32
        };
        assert!(column(&moved) > column(&shot) + 40.0, "{} {}", column(&shot), column(&moved));

        // Without the setting, and beyond the reach, there are the cards.
        let is_cards = |shot: &Shot| {
            let there: Vec<_> = (0..shot.depth.len()).filter(|pixel| shot.depth[*pixel] > 0.0).collect();
            !there.is_empty() && there.iter().all(|pixel| class(shot, *pixel) != 7)
        };
        stage.world.views[0].settings.hair = false;
        assert!(is_cards(&stage.shoot(&rig)));
        stage.world.views[0].settings.hair = true;
        let far = reach(&stage.world.views[0].camera, SIZE[1]) + 0.5;
        stage.world.views[0].camera = looking(Vec3::new(0.0, 0.0, far), Vec3::ZERO);
        stage.shoot(&rig);
        assert!(is_cards(&stage.shoot(&rig)), "at {far} m");
    });
}
