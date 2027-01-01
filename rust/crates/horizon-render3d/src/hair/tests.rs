//! That a `.groom` file comes back as it was and a broken one is refused, how many strands there are at each size, and that strands take
//! the place of the cards on DX12 and Vulkan.

use bytemuck::Zeroable;
use glam::Quat;
use horizon_nanite::gpu::{GpuEnvironment, GpuMaterial, INSTANCE_FORCE_MASKED, INSTANCE_STRANDS_SHIFT, SKY_COLOR, SKY_COLOR_SHIFT, SUN_SHADOWS};
use horizon_nanite::mesh3d::primitives;

use super::*;
use crate::GiMode;
use crate::light::tests::{NOON_LUX, Shot, Stage, gi_view, looking, sun_from};
use crate::raster::hardware::rig::{Random, Rig};
use crate::wind::Wind;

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
        // The normal is that of the head, as `fold` in hair.wgsl puts it into two numbers.
        let flat = way / way.abs().element_sum();
        let folded = if flat.z >= 0.0 { [flat.x, flat.y] } else { [(1.0 - flat.y.abs()).copysign(flat.x), (1.0 - flat.x.abs()).copysign(flat.y)] };
        let normal = folded.map(|value| ((value * 0.5 + 0.5) * 255.0).round() as u8);
        for point in 0..points {
            let along = point as f32 / (points - 1) as f32;
            let place = way * (0.1 + 0.08 * along) + Vec3::Y * -0.03 * along * along;
            groom.places.push(((place + half) / (half * 2.0) * 65535.0).round().to_array().map(|value| value as u16));
            groom.weights.push(u16::from(strand % 5 == 0) | ((along * 4095.0) as u16) << 4);
            groom.normals.push(normal);
            groom.openness.push((along * 255.0) as u8);
            groom.widths.push(255);
        }
        groom.follows.push(Follows { guides: [(strand % 3) as u16; 3], to: 255, ..Follows::default() });
    }
    groom.guide_places = groom.places[..strands.min(3) as usize * points as usize].to_vec();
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
    // Three for each point, four for each strand and two for each point of the three guides.
    assert_eq!((words.len(), words[0] & 0xffff), (24_000 + 2000 + 96, u32::from(groom.places[0][0])));
    let strand = &words[24_000 + 4 * 7..][..4];
    assert_eq!(strand[0] & 0xffff, 7 % 3);
    assert!((f32::from_bits(strand[1]) - groom.length(7)).abs() < 1e-6 && (0.06..0.12).contains(&groom.length(7)));
    assert_eq!(strand[2..], [0x3c00_3c00, 0], "all of its length, as dense as in the file, and nothing more");
    assert_eq!(words[26_000] & 0xffff, u32::from(groom.guide_places[0][0]));
}

/// Changes of every kind.
fn changed(groom: &Groom) -> HairStyle {
    let mut style = HairStyle::new(groom);
    let long = groom.points as usize;
    style.places[long + 1..2 * long].iter_mut().for_each(|place| *place += Vec3::new(0.01, 0.0, 0.1 / 3.0));
    style.marks[0] = GuideMark { length: 0.25, density: 9, clump: 1, wave: 2, frizz: 3, side: -1, away: [4, 5], away_share: 6, ring: 1, ring_at: 200, ..GuideMark::default() };
    style.marks[2].side = 1;
    style.partings = vec![Parting { points: vec![Vec3::Y * 0.1, Vec3::X * 0.1, Vec3::Z], reach: 0.06 }, Parting::default()];
    style.rings = vec![HairRing { middle: Vec3::Z * 0.1, axis: Vec3::Z, radius: 0.012 }];
    let mut shade = HairShade { normals: groom.normals.clone(), openness: groom.openness.clone() };
    (shade.normals[3], shade.openness[4]) = ([0, 255], 0);
    style.shade = Some(Arc::new(shade));
    style
}

#[test]
fn a_style_comes_back_as_it_was() {
    let plain = ball(60, 16);
    let mut groom = plain.clone();
    groom.style = Some(Arc::new(changed(&groom)));
    let file = groom.write();
    let back = Groom::read(&file).unwrap();
    assert_eq!(back, groom);
    assert_eq!(back.write(), file, "not the same file, byte for byte");
    assert_eq!(file[7], 3, "every saved groom uses the current version");
    Arc::make_mut(groom.style.as_mut().unwrap()).marks[0].uneven_ends = 51;
    let uneven = groom.write();
    assert_eq!(uneven[7], 3);
    let back = Groom::read(&uneven).unwrap();
    assert_eq!(back, groom);
    assert_eq!(back.write(), uneven);
    // One in which nothing is changed is none.
    let same = Groom { style: Some(Arc::new(HairStyle::new(&plain))), ..plain.clone() };
    assert_eq!(same.write(), plain.write());

    let why = |change: &dyn Fn(&mut HairStyle)| {
        let mut style = changed(&plain);
        change(&mut style);
        Groom::read(&Groom { style: Some(Arc::new(style)), ..plain.clone() }.write()).unwrap_err().to_string()
    };
    assert!(why(&|style| style.marks[1].length = f32::NAN).contains("a length"));
    assert!(why(&|style| style.marks[1].length = 9.0).contains("a length"));
    assert!(why(&|style| style.marks[1].side = 3).contains("a side"));
    assert!(why(&|style| style.marks[1].ring = 2).contains("a ring"));
    assert!(why(&|style| style.places[20] = Vec3::INFINITY).contains("nowhere near"));
    assert!(why(&|style| style.places[20].x = f32::NAN).contains("nowhere near"));
    assert!(why(&|style| style.partings[0].reach = -1.0).contains("a parting"));
    assert!(why(&|style| style.rings[0].radius = f32::NAN).contains("a ring"));
    assert!(why(&|style| style.rings = vec![HairRing::default(); 9]).contains("9 rings"));
    // What a file says about its changes is read or refused, and none of it is trusted.
    for at in 28..52 {
        for value in [1, 7, 255] {
            let mut file = file.clone();
            file[at] = value;
            let _ = Groom::read(&file);
        }
    }
}

#[test]
fn uneven_ends_shorten_individual_strands_by_up_to_twelve_millimetres() {
    let groom = ball(60, 16);
    let mut straight = HairStyle::new(&groom);
    straight.marks.iter_mut().for_each(|mark| mark.length = 0.8);
    let mut uneven = straight.clone();
    uneven.marks.iter_mut().for_each(|mark| mark.uneven_ends = 255);
    let distances: Vec<_> = (0..60).map(|strand| {
        let base = super::style::left(&groom, strand, &straight).0;
        let cut = super::style::left(&groom, strand, &uneven).0;
        assert_eq!(cut, super::style::left(&groom, strand, &uneven).0);
        (base - cut) * groom.length(strand)
    }).collect();
    assert!(distances.iter().all(|&distance| (0.0..=0.012001).contains(&distance)));
    assert!(distances.iter().any(|&distance| distance < 0.003));
    assert!(distances.iter().any(|&distance| distance > 0.008));
}

#[test]
fn guides_that_stay_turn_nothing_and_others_turn_by_the_least() {
    let groom = ball(60, 16);
    let mut style = HairStyle::new(&groom);
    assert!(style.fits(&groom) && !style.fits(&ball(60, 8)));
    assert!(style.turns(&groom).iter().all(|turn| (turn.rotation, turn.shift) == (Quat::IDENTITY, Vec3::ZERO)));
    assert_eq!(Extent::of(&groom, Some(&style)), Extent::of(&groom, None));
    // The second guide is turned around its root as a whole.
    let by = Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0).normalize(), 1.2);
    let root = style.places[16];
    style.places[16..32].iter_mut().for_each(|place| *place = root + by * (*place - root));
    let turns = style.turns(&groom);
    for (at, turn) in turns.iter().enumerate() {
        let is_moved = (16..32).contains(&at);
        assert_eq!(turn.rotation != Quat::IDENTITY, is_moved, "{at}");
        // It points where it should, and is no more than the turn that brought it there.
        let ends = |places: &dyn Fn(usize) -> Vec3| (places((at + 1).min(at / 16 * 16 + 15)) - places(at.saturating_sub(1).max(at / 16 * 16))).normalize();
        assert!((turn.rotation * ends(&|at| groom.guide_place(at))).distance(ends(&|at| style.places[at])) < 1e-4);
        assert!(turn.rotation.angle_between(Quat::IDENTITY) < 1.21, "{at}");
        assert!((groom.guide_place(at) + turn.shift).distance(style.places[at]) < 1e-6);
    }
    // A guide that is folded onto one point has no direction, and nothing breaks.
    style.places[32..48].fill(Vec3::ZERO);
    assert!(style.turns(&groom).iter().all(|turn| turn.rotation.is_finite() && turn.rotation.is_normalized()));
    style.places[1] = Vec3::new(3.0, 0.0, -3.0);
    style.marks[1].length = 1.5;
    style.marks[2].frizz = 1;
    let extent = Extent::of(&groom, Some(&style));
    assert!(extent.high.x > 3.0 && extent.low.z < -3.0 && extent.low.y <= -0.2 && extent.longest == 1.5 && extent.is_curled, "{extent:?}");
}

/// A head that looks along -Z, with a strand from each of `ends`, given as root and tip.
fn head(ends: &[(Vec3, Vec3)], tail_from: usize) -> Groom {
    let half = Vec3::splat(0.5);
    let place = |p: Vec3| ((p + half) * 65535.0).round().to_array().map(|value| value as u16);
    Groom {
        points: 2,
        low: -half,
        high: half,
        slot: "hair".into(),
        bones: vec!["Head".into(), "Tail1".into()],
        pairs: vec![[0, 0], [0, 1]],
        places: ends.iter().flat_map(|(root, tip)| [place(*root), place(*tip)]).collect(),
        weights: (0..ends.len()).flat_map(|strand| [0, if strand >= tail_from { 1 | 4095 << 4 } else { 0 }]).collect(),
        normals: vec![[128, 128]; ends.len() * 2],
        openness: vec![255; ends.len() * 2],
        widths: vec![255; ends.len() * 2],
        follows: vec![Follows::default(); ends.len()],
        guide_places: vec![[0; 3]; 2],
        style: None,
    }
}

#[test]
fn a_close_editor_view_uses_every_strand_without_changing_the_game_budget() {
    let fewer = selection(30_000, 610.0);
    assert!(fewer.strands < 30_000);
    assert_eq!(view_selection(30_000, 610.0, true, 1.4), Selection { strands: 30_000, thicker: 1.0, ..fewer });
    assert_eq!(view_selection(30_000, 610.0, true, 3.0), fewer);
    assert_eq!(view_selection(30_000, 610.0, false, 1.4), fewer);
}

#[test]
fn each_strand_belongs_to_a_region_of_the_head() {
    let v = Vec3::new;
    let knot = v(0.0, 0.08, 0.1);
    let ends = [
        // Beside the face, and a short one above the forehead.
        (v(0.06, 0.07, -0.08), v(0.08, -0.1, -0.07)),
        (v(0.0, 0.08, -0.1), v(0.0, 0.09, -0.09)),
        // Over the head and past the ear into the knot, and up from the neck.
        (v(0.0, 0.1, 0.0), knot),
        (v(0.1, 0.02, 0.0), knot),
        (v(0.02, -0.1, 0.08), knot),
        // Down the neck, without the knot.
        (v(-0.02, -0.08, 0.09), v(-0.02, -0.25, 0.1)),
        (knot, v(0.0, -0.3, 0.14)),
    ];
    use HairRegion::*;
    let wanted = [(Fringe, false), (Fringe, false), (Crown, true), (Sides, true), (Nape, true), (Nape, false), (Tail, false)];
    assert_eq!(head(&ends, 6).regions(), wanted);
    // Without a tail nothing is tied back.
    assert!(head(&ends[..6], 6).regions().iter().all(|(region, is_tied)| *region != Tail && !is_tied));
    // A single strand, and strands that all begin in one place, are somewhere too.
    assert_eq!(head(&ends[2..3], 9).regions().len(), 1);
    let _ = head(&[(v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0)); 3], 9).regions();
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
    assert!(why(&changed(7, 1)).contains("version 1"));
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
    lost.follows[2].guides[1] = 3;
    assert!(why(&lost.write()).contains("a guide that isn't there"));
    for wrong in [Follows { shares: [200, 100], ..Follows::default() }, Follows { from: 9, to: 8, ..Follows::default() }] {
        lost = ball(4, 4);
        lost.follows[2] = wrong;
        assert!(why(&lost.write()).contains("by more than all, or backward"));
    }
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

/// Hair as it is in the file.
fn usual() -> Hair {
    Hair {
        groom: Arc::default(),
        style: None,
        instance: 0,
        bones: vec![],
        root: [0.1; 3],
        tip: [0.1; 3],
        root_darkness: 0.35,
        variation: 0.3,
        thickness: 0.0004,
        tip_thickness: 0.0003,
        density: 1.0,
        length: 1.0,
        clumping: 0.0,
        wave: 0.0,
        wave_length: 0.08,
        frizz: 0.0,
        regions: Default::default(),
        gloss: 0.5,
    }
}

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
    stage.world.environment.sun_cos_radius = 0.265f32.to_radians().cos();
    stage.world.hair.push(Hair {
        groom: Arc::new(ball(6000, 8)),
        instance: 0,
        bones: vec![0, 1],
        ..usual()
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
            let width = 0.0004 * picked.thicker * ends * kept * (1.0 - 0.25 * late * late * (3.0 - 2.0 * late));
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
        // The sun is the only light, so what faces it is lit, and the other side is dark.
        let to_sun = -Vec3::from(stage.world.environment.sun_direction);
        let faces_it = |pixel: usize| {
            let [x, y] = [shot.normal[pixel] as i16, (shot.normal[pixel] >> 16) as i16].map(|value| f32::from(value) / 32767.0);
            let z = 1.0 - x.abs() - y.abs();
            let under = (-z).max(0.0);
            Vec3::new(x - under.copysign(x), y - under.copysign(y), z).normalize().dot(to_sun) > 0.05
        };
        let facing: Vec<_> = strands.iter().filter(|pixel| faces_it(**pixel)).collect();
        let dark = facing.iter().filter(|pixel| shot.hdr[***pixel].y <= 0.0).count();
        println!("{}: {light} on average, {dark} of {} pixels that face the sun are dark", rig.name, facing.len());
        assert!(light > 100.0 && dark == 0 && facing.len() * 2 > strands.len(), "{light}, {dark} of {}", facing.len());
        // The pixels that a thin strand leaves out change with TAA, and are the same again after 32 frames. Each eighth frame has the same
        // jitter, so it must not be the same one before.
        let mut cycle: Vec<_> = (0..32).map(|_| stage.shoot(&rig)).collect();
        let after = cycle.pop().unwrap();
        assert!(after.color == shot.color && after.depth == shot.depth, "hair at rest is another one after 32 frames");
        assert!([7, 15, 23].iter().all(|other| cycle[*other].depth != shot.depth), "each place of the jitter always meets the same step");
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

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn the_picked_strands_are_the_ones_drawn_in_the_pose() {
    Rig::each(module_path!(), "the_picked_strands_are_the_ones_drawn_in_the_pose", |rig| {
        let mut stage = figure(&rig, 0.8);
        stage.world.views[0].pick_strands = true;
        stage.world.views[0].settings.taa = false;
        let shot = |stage: &mut Stage| {
            let encoder = stage.record(&rig, crate::frame::FRAME, |_, _| ());
            let ids = &stage.targets.strand_ids.as_ref().unwrap().texture;
            let params = &stage.targets.gb_color.texture;
            let depth = &stage.targets.depth.texture;
            let all = horizon_gpu::TextureAspect::All;
            let [ids, params, depth] = <[_; 3]>::try_from(rig.read(encoder, &[(ids, all, 2), (params, all, 1),
                (depth, horizon_gpu::TextureAspect::DepthOnly, 1)])).unwrap();
            let params = &params[depth.len()..];
            let mut by_strand = std::collections::BTreeMap::<u32, Vec<u32>>::new();
            for (pixel, [instance, packed]) in ids.as_chunks::<2>().0.iter().copied().enumerate() {
                let visible = depth[pixel] != 0 && (params[pixel] >> 24) & 15 == 7;
                assert_eq!(packed != 0, visible, "pixel {pixel}");
                if visible {
                    assert_eq!(instance, 0);
                    let number = (packed & 0xffff) - 1;
                    assert!(number < stage.world.hair[0].groom.strands());
                    by_strand.entry(number).or_default().push(pixel as u32 % SIZE[0]);
                }
            }
            by_strand
        };
        let at_rest = shot(&mut stage);
        for joint in &mut stage.world.instances[2..] {
            joint.world[0][3] = 0.09;
        }
        let posed = shot(&mut stage);
        let mean = |pixels: &[u32]| pixels.iter().sum::<u32>() as f32 / pixels.len() as f32;
        assert!(at_rest.iter().filter(|(strand, old)| {
            posed.get(strand).is_some_and(|new| mean(new) - mean(old) > 12.0)
        }).count() > 30, "strand numbers must follow the drawing when the pose moves");
    });
}

/// The ball with a guide 5 mm beside each strand. Every strand also follows the two guides after its own.
pub(super) fn beside_guides(strands: u32, points: u32) -> Groom {
    let mut groom = ball(strands, points);
    let long = points as usize;
    let all = (0..groom.places.len()).map(|point| {
        let root = groom.place(point / long * long);
        let beside = groom.place(point) + root.cross(Vec3::new(0.3, 0.9, 0.1)).normalize() * 0.005;
        ((beside - groom.low) / (groom.high - groom.low) * 65535.0).round().to_array().map(|value| value as u16)
    });
    groom.guide_places = all.collect();
    for (strand, follows) in groom.follows.iter_mut().enumerate() {
        *follows = Follows { guides: [0, 1, 2].map(|more| ((strand + more) % strands as usize) as u16), shares: [40, 20], from: 0, to: 255 };
    }
    groom
}

/// The strands of a groom in a style, calculated here and not by the shader. The box is as high as in the file, because the number of
/// strands goes by that.
fn followed(groom: &Groom, style: &HairStyle) -> Groom {
    let extent = Extent::of(groom, Some(style));
    let (low, high) = (extent.low.with_y(groom.low.y), extent.high.with_y(groom.high.y));
    let places = super::style::follow(groom, style).into_iter();
    let places = places.map(|place| ((place - low) / (high - low) * 65535.0).round().to_array().map(|value| value as u16)).collect();
    Groom { low, high, places, ..groom.clone() }
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn strands_follow_their_guides() {
    Rig::each(module_path!(), "strands_follow_their_guides", |rig| {
        let mut stage = figure(&rig, 0.8);
        stage.world.views[0].settings.taa = false;
        let groom = Arc::new(beside_guides(6000, 8));
        let mut look = |groom: Arc<Groom>, style: Option<HairStyle>| {
            (stage.world.hair[0].groom, stage.world.hair[0].style) = (groom, style.map(Arc::new));
            let shot = stage.shoot(&rig);
            let is_hair: Vec<_> = (0..shot.depth.len()).map(|pixel| class(&shot, pixel) == 7 && shot.depth[pixel] > 0.0).collect();
            assert!(is_hair.iter().zip(&shot.hdr).all(|(is_hair, light)| !is_hair || light.is_finite()));
            let there: Vec<_> = (0..is_hair.len()).filter(|pixel| is_hair[*pixel]).collect();
            let far = there.iter().map(|pixel| (*pixel as f32 % 320.0 - 160.0).hypot((*pixel / 320) as f32 - 120.0)).fold(0.0, f32::max);
            // Nothing clears the G-buffer, so where nothing is drawn it still has the colors of an earlier frame.
            let color: Vec<_> = shot.color.iter().zip(&shot.depth).map(|(color, depth)| if *depth > 0.0 { *color } else { 0 }).collect();
            (color, shot.depth, is_hair, there.len(), far)
        };
        let plain = look(groom.clone(), None);
        // A style that changes nothing goes through the pass, and every pixel is as it was.
        let same = look(groom.clone(), Some(HairStyle::new(&groom)));
        assert!((&same.0, &same.1) == (&plain.0, &plain.1), "hair that nobody has changed is another one");

        // All guides are twisted around the ball, more toward their tips.
        let mut twisted = HairStyle::new(&groom);
        for (at, place) in twisted.places.iter_mut().enumerate() {
            *place = Quat::from_rotation_y((at % 8) as f32 * 0.12) * *place;
        }
        let ours = look(Arc::new(followed(&groom, &twisted)), None);
        let theirs = look(groom.clone(), Some(twisted.clone()));
        let count = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(a, b)| a != b).count();
        println!("{}: {} pixels, {} others than calculated, {} others than before", rig.name, theirs.3, count(&ours.2, &theirs.2), count(&plain.2, &theirs.2));
        // Places are rounded once more in the box of the style, which moves the edge of some strands to the next pixel.
        assert!(count(&ours.2, &theirs.2) * 50 < theirs.3, "{} of {}", count(&ours.2, &theirs.2), theirs.3);
        assert!(count(&plain.2, &theirs.2) * 10 > theirs.3, "nothing has moved");

        // Each change after another one starts from the file.
        let mut half = HairStyle::new(&groom);
        half.marks.iter_mut().for_each(|mark| mark.length = 0.3);
        let cut = look(groom.clone(), Some(half.clone()));
        half.marks.iter_mut().for_each(|mark| mark.uneven_ends = 255);
        let uneven = look(groom.clone(), Some(half.clone()));
        assert!(uneven.1 != cut.1 && uneven.4 <= cut.4 + 1.0, "uneven ends shorten the strands at the cut");
        assert_eq!(look(groom.clone(), Some(half)).1, uneven.1, "the same strands are shortened every time");
        let mut bald = HairStyle::new(&groom);
        bald.marks.iter_mut().for_each(|mark| mark.density = 0);
        let mut gone = HairStyle::new(&groom);
        gone.marks.iter_mut().for_each(|mark| mark.length = 0.0);
        println!("{}: reaches {:.0} pixels, cut {:.0}", rig.name, plain.4, cut.4);
        assert!(cut.4 < plain.4 * 0.85 && cut.3 > 500, "{} {}", cut.4, plain.4);
        assert_eq!((look(groom.clone(), Some(bald)).3, look(groom.clone(), Some(gone)).3), (0, 0));
        let mut wavy = HairStyle::new(&groom);
        wavy.marks.iter_mut().for_each(|mark| (mark.wave, mark.frizz, mark.clump) = (255, 255, 255));
        let wavy = look(groom.clone(), Some(wavy));
        assert!(count(&wavy.2, &plain.2) * 20 > plain.3 && wavy.4 < plain.4 * 1.25, "{} {}", wavy.4, plain.4);
        // One that was made for another groom changes nothing.
        let other = look(groom.clone(), Some(HairStyle::new(&ball(10, 8))));
        let differ = |a: &[u32], b: &[u32]| a.iter().zip(b).filter(|(a, b)| a != b).count();
        assert_eq!((count(&other.2, &plain.2), differ(&other.0, &plain.0)), (0, 0), "pixels of hair and colors that a style for another groom changes");
        assert!(other.1 == plain.1, "a style for another groom changes the depth");
        let back = look(groom.clone(), Some(twisted));
        assert!((back.0, back.1) == (theirs.0, theirs.1), "a style that comes back is another one");
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_stays_whole_at_both_ends_of_every_value() {
    Rig::each(module_path!(), "hair_stays_whole_at_both_ends_of_every_value", |rig| {
        let mut stage = figure(&rig, 0.8);
        // Without TAA each frame leaves out the same pixels of a thin strand.
        stage.world.views[0].settings.taa = false;
        let plain = stage.world.hair[0].clone();
        // How many pixels have hair, how far the furthest is from the middle, and the holes in the middle of the ball.
        let mut look = |hair: Hair| {
            stage.world.hair[0] = hair;
            let shot = stage.shoot(&rig);
            let strands: Vec<_> = (0..shot.depth.len()).filter(|pixel| class(&shot, *pixel) == 7 && shot.depth[*pixel] > 0.0).collect();
            assert!(strands.iter().all(|pixel| shot.hdr[*pixel].is_finite() && shot.depth[*pixel].is_finite()));
            let away = |pixel: &usize| (*pixel as f32 % 320.0 - 160.0).hypot((*pixel / 320) as f32 - 120.0);
            let middle = strands.iter().filter(|pixel| away(pixel) < 25.0).count();
            // Hair at rest stands still, whatever it is like.
            assert!(stage.shoot(&rig).depth == shot.depth);
            (strands.len(), strands.iter().map(away).fold(0.0, f32::max), middle)
        };
        let all = |density, length| [HairPart { density, length }; 5];
        let (whole, reach, middle) = look(plain.clone());
        println!("{}: {whole} pixels, {reach:.0} from the middle, {middle} in the middle", rig.name);
        let with = |name: &str, change: &dyn Fn(&mut Hair)| {
            let mut hair = plain.clone();
            change(&mut hair);
            (name.to_owned(), hair)
        };
        // Nothing but a density or a thickness of 0 leaves holes, and nothing but more length reaches much further.
        for (name, hair) in [
            with("clumping", &|hair| hair.clumping = 1.0),
            with("wave", &|hair| hair.wave = 1.0),
            with("curls", &|hair| (hair.wave, hair.wave_length) = (1.0, 0.02)),
            with("long waves", &|hair| (hair.wave, hair.wave_length) = (1.0, 1.0)),
            with("frizz", &|hair| hair.frizz = 1.0),
            with("all of it", &|hair| (hair.wave, hair.frizz, hair.clumping) = (1.0, 1.0, 1.0)),
            with("density", &|hair| hair.density = 2.0),
            with("gloss", &|hair| hair.gloss = 1.0),
            with("dull", &|hair| hair.gloss = 0.0),
            with("dark roots", &|hair| (hair.root_darkness, hair.variation) = (1.0, 1.0)),
            with("even color", &|hair| (hair.root_darkness, hair.variation) = (0.0, 0.0)),
            with("regions", &|hair| hair.regions = all(2.0, 1.0)),
            with("far beyond", &|hair| (hair.wave, hair.frizz, hair.clumping, hair.density, hair.wave_length) = (1e9, 1e9, 1e9, 1e9, -1e9)),
        ] {
            let (now, far, inside) = look(hair);
            println!("  {name}: {now}, {far:.0}, {inside}");
            assert!(now * 10 > whole * 6 && now < whole * 2 && far < reach * 1.25 && inside * 10 > middle * 8, "{name}: {now} {far} {inside}");
        }
        // What is no number is the value that a new component has.
        let new = look(with("", &|hair| (hair.thickness, hair.tip_thickness) = (0.000_12, 0.000_05)).1);
        let no_numbers = look(with("", &|hair| {
            (hair.wave, hair.frizz, hair.clumping, hair.length, hair.gloss) = (f32::NAN, f32::NAN, f32::NAN, f32::NAN, f32::NAN);
            (hair.wave_length, hair.thickness, hair.tip_thickness, hair.density) = (f32::NAN, f32::NAN, f32::NAN, f32::NAN);
            (hair.root_darkness, hair.variation, hair.regions) = (f32::NAN, f32::NAN, all(f32::NAN, f32::NAN));
        }).1);
        assert_eq!(no_numbers, new);
        let long = look(with("", &|hair| hair.length = 1.5).1);
        let short = look(with("", &|hair| hair.length = 0.0).1);
        println!("  length: {long:?} and {short:?}");
        assert!(long.1 > reach * 1.05 && long.1 < reach * 1.6 && short.1 < reach * 0.85, "{long:?} {short:?}");
        let part = look(with("", &|hair| hair.regions = all(1.0, 0.1)).1);
        assert!(part.1 < reach * 0.85, "{part:?}");
        let half = look(with("", &|hair| hair.regions = all(0.3, 1.0)).1);
        assert!(half.0 < whole, "{half:?}");
        for name in ["density", "regions", "thickness"] {
            let bald = look(with(name, &|hair| match name {
                "density" => hair.density = 0.0,
                "regions" => hair.regions = all(0.0, 1.0),
                _ => (hair.thickness, hair.tip_thickness) = (0.0, 0.0),
            }).1);
            assert_eq!(bald.0, 0, "{name}");
        }
        assert_eq!(look(plain.clone()), (whole, reach, middle), "back to where it was");
    });
}

/// Colors of hair as people pick them, in sRGB.
const COLORS: [(&str, [u8; 3]); 3] = [("dirty blonde", [152, 127, 96]), ("red", [128, 58, 32]), ("black", [28, 24, 22])];

/// How a color comes out in white light from all sides and from behind the camera: as strands and as cards `away` meters from the
/// camera. Both and the color itself are in sRGB from 0 to 255, and a white ball in the same light says what white is. The cards are
/// those of a view without strands, or of one with strands at the distance `beyond`.
fn seen(rig: &Rig, color: [u8; 3], away: f32, beyond: Option<f32>) -> [Vec3; 3] {
    let shown = |light: Vec3| light.max(Vec3::ZERO).powf(1.0 / 2.2) * 255.0;
    let field = Vec3::from(color.map(f32::from));
    let linear = (field / 255.0).powf(2.2).to_array();
    let mut stage = figure(rig, away);
    // As open as the outer strands of a head.
    let mut groom = Groom::clone(&stage.world.hair[0].groom);
    groom.openness.fill(140);
    stage.world.hair[0].groom = Arc::new(groom);
    let ball = stage.cook(&primitives::sphere(0.16, 48));
    stage.world.instances[0].mesh = ball;
    stage.world.environment = GpuEnvironment {
        flags: SKY_COLOR | 0xff_ffff << SKY_COLOR_SHIFT,
        sky_intensity: 5_000.0,
        gi_intensity: 1.0,
        gi_mode: GiMode::Sky as u32,
        sun_direction: sun_from(40.0, 0.0),
        sun_cos_radius: 0.265f32.to_radians().cos(),
        sun_color: [NOON_LUX * 0.3; 3],
        ..Default::default()
    };
    stage.world.views[0].settings.gi = GiMode::Sky;
    let white = GpuMaterial { base_color: [1.0; 4], roughness: 1.0, ..Default::default() };
    (stage.world.hair[0].root, stage.world.hair[0].tip) = (linear, linear);
    let mut mean = |is_hair: bool, material: GpuMaterial| {
        stage.world.materials[0] = material;
        stage.world.views[0].settings.hair = is_hair;
        if let Some(beyond) = beyond && !is_hair {
            // The view draws strands, but not this far away.
            stage.world.views[0].settings.hair = material.flags != white.flags;
            stage.world.views[0].camera = looking(Vec3::new(0.0, 0.1, beyond), Vec3::ZERO);
        }
        stage.settle(rig);
        let shot = stage.shoot(rig);
        let there: Vec<_> = (0..shot.depth.len()).filter(|pixel| shot.depth[*pixel] > 0.0).collect();
        assert!(there.iter().all(|pixel| (class(&shot, *pixel) == 7) == is_hair));
        there.iter().map(|pixel| shot.hdr[*pixel]).sum::<Vec3>() / there.len() as f32
    };
    let strands = mean(true, white);
    let bright = mean(false, white);
    [shown(strands / bright), shown(mean(false, white.dyed(linear, false)) / bright), field]
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_comes_out_in_the_color_that_was_picked() {
    Rig::each(module_path!(), "hair_comes_out_in_the_color_that_was_picked", |rig| {
        let all = COLORS.map(|(name, color)| (name, seen(&rig, color, 0.8, None)));
        for (name, [strands, cards, field]) in &all {
            println!("{}: {name} {field:.0} comes out as {strands:.0}, cards as {cards:.0}", rig.name);
        }
        // Hair shows its own color, darker where strands shade each other, and a sheen that is as white as the light.
        let linear = |color: Vec3| (color / 255.0).powf(2.2);
        for (name, [strands, cards, field]) in all {
            for (what, color, least, most) in [("strands", strands, 0.5, 1.0), ("cards", cards, 0.9, 1.1)] {
                let (color, field) = (linear(color), linear(field));
                let own = if name == "black" { 1.0 } else { (color.x - color.z) / (field.x - field.z) };
                let sheen = color - field * own;
                println!("  {name} {what}: {own:.2} of the color and a sheen of {sheen:.3}");
                assert!(own > least - 0.001 && own < most + 0.001, "{name} {what}: {own}");
                assert!(sheen.min_element() > -0.01 && sheen.max_element() < 0.045, "{name} {what}: {sheen}");
                assert!(sheen.max_element() - sheen.min_element() < 0.015, "{name} {what}: {sheen}");
            }
        }
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_keeps_its_color_where_cards_take_over() {
    Rig::each(module_path!(), "hair_keeps_its_color_where_cards_take_over", |rig| {
        // The last place that has only strands, and the first that has only cards.
        let end = reach(&looking(Vec3::Z, Vec3::ZERO), SIZE[1]);
        let last = end * BOTH * 0.98;
        let all = COLORS.map(|(name, color)| (name, seen(&rig, color, last, Some(end * 1.02))));
        for (name, [strands, cards, field]) in &all {
            println!("{}: {name} {field:.0} at {last:.1} m, strands {strands:.0} and cards {cards:.0}", rig.name);
        }
        for (name, [strands, cards, _]) in all {
            assert!((strands - cards).abs().max_element() < 14.0, "{name}: {strands} {cards}");
        }
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_under_a_roof_is_in_shadow() {
    Rig::each(module_path!(), "hair_under_a_roof_is_in_shadow", |rig| {
        let mut stage = figure(&rig, 0.8);
        stage.world.environment.flags |= SUN_SHADOWS;
        // Shadow pages are asked for before strands are drawn, by the head below them.
        let head = stage.cook(&primitives::sphere(0.09, 32));
        stage.place(head, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, GpuMaterial::default());
        let block = stage.cook(&primitives::cuboid(Vec3::ONE));
        // Out of view, between the sun and the hair.
        let to_sun = -Vec3::from(stage.world.environment.sun_direction);
        stage.place(block, to_sun * 3.0, Quat::IDENTITY, Vec3::splat(1.5), GpuMaterial::default());
        let roof = stage.world.instances.len() - 1;
        let mut light = |is_there: bool| {
            stage.world.instances[roof].flags = u32::from(is_there);
            // Shadows are drawn again only for what is named here.
            stage.world.moved = vec![roof as u32..roof as u32 + 1];
            stage.settle(&rig);
            for _ in 0..40 {
                stage.shoot(&rig);
            }
            let shot = stage.shoot(&rig);
            let strands: Vec<_> = (0..shot.depth.len()).filter(|pixel| class(&shot, *pixel) == 7 && shot.depth[*pixel] > 0.0).collect();
            strands.iter().map(|pixel| shot.hdr[*pixel].y).sum::<f32>() / strands.len() as f32
        };
        let (shade, sun) = (light(true), light(false));
        println!("{}: {shade} under a roof, {sun} without", rig.name);
        assert!(sun > 100.0 && shade < sun * 0.03, "{shade} {sun}");
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_goes_with_the_wind() {
    Rig::each(module_path!(), "hair_goes_with_the_wind", |rig| {
        let mut stage = figure(&rig, 0.8);
        stage.world.views[0].settings.taa = false;
        // The middle of all pixels with hair, and how many there are.
        let mut look = |strength: f32, time: f64| {
            stage.world.wind = Wind { direction: glam::Vec2::X, strength, time, ..Wind::default() };
            let shot = stage.shoot(&rig);
            let there: Vec<_> = (0..shot.depth.len()).filter(|pixel| class(&shot, *pixel) == 7 && shot.depth[*pixel] > 0.0).collect();
            assert!(there.iter().all(|pixel| shot.hdr[*pixel].is_finite()));
            (there.iter().map(|pixel| (pixel % 320) as f32).sum::<f32>() / there.len() as f32, there.len(), shot.depth)
        };
        let (calm, all, still) = look(0.0, 1.0);
        assert!(look(0.0, 9.0).2 == still, "without wind it stands still at any time");
        let (storm, left, blown) = look(1.0, 9.0);
        println!("{}: from {calm} to {storm}, {all} and {left} pixels", rig.name);
        // Strands of 8 cm bend by a few millimeters, which is a pixel at their tips.
        let others = blown.iter().zip(&still).filter(|(a, b)| a != b).count();
        assert!(storm - calm > 0.1 && others * 4 > all, "{calm} {storm}, {others} of {all}");
        assert!(left * 10 > all * 8 && left * 10 < all * 14, "{all} {left}");
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn hair_that_goes_by_leaves_nothing_on_the_sky() {
    use crate::post::tests::{expose, film, jitter, read, resolved};
    Rig::each(module_path!(), "hair_that_goes_by_leaves_nothing_on_the_sky", |rig| {
        let mut stage = figure(&rig, 0.8);
        stage.world.environment.flags = SKY_COLOR | 0xb0_a090 << SKY_COLOR_SHIFT;
        stage.world.environment.sky_intensity = 5_000.0;
        stage.world.views[0].settings.bloom = false;
        expose(&mut stage, 0.18 / 2_000.0);
        stage.settle(&rig);
        let (camera, [width, height]) = (stage.world.views[0].camera, stage.targets.size.map(|side| side as usize));
        for frame in 0..24 {
            film(&rig, &mut stage, camera, jitter(frame), frame == 0);
        }
        // How many frames ago a pixel, or one up to two pixels beside it, had hair. Tips thinner than a pixel are in some of the frames only.
        const NEVER: usize = usize::MAX;
        let mut ago = vec![NEVER; width * height];
        let mut stained = [(0, 0, 0.0f32); 8];
        for frame in 24..48 {
            // The cards and both bones go to the right, about two pixels in each frame.
            for i in [0, 2, 3] {
                let instance = &mut stage.world.instances[i];
                instance.prev_world = instance.world;
                instance.world[0][3] += 0.008;
            }
            film(&rig, &mut stage, camera, jitter(frame), false);
            let image = resolved(&rig, &stage);
            let params = read(&rig, &stage.targets.gb_color.texture, 1).split_off(width * height);
            let encoder = rig.device.encoder("read back");
            let depth = rig.read(encoder, &[(&stage.targets.depth.texture, horizon_gpu::TextureAspect::DepthOnly, 1)]).remove(0);
            let is_drawn: Vec<_> = depth.iter().map(|depth| f32::from_bits(*depth) > 0.0).collect();
            for before in ago.iter_mut().filter(|before| **before != NEVER) {
                *before += 1;
            }
            for pixel in (0..ago.len()).filter(|pixel| is_drawn[*pixel] && params[*pixel] >> 24 & 15 == 7) {
                let (x, y) = (pixel % width, pixel / width);
                for y in y.saturating_sub(2)..(y + 3).min(height) {
                    ago[y * width + x.saturating_sub(2)..y * width + (x + 3).min(width)].fill(0);
                }
            }
            // The corner has never had anything else than sky.
            let sky = image[0];
            for pixel in (0..ago.len()).filter(|pixel| (1..NEVER).contains(&ago[*pixel]) && !is_drawn[*pixel]) {
                let off = (image[pixel] - sky).abs().max_element() / sky.max_element();
                let (all, off_ones, most) = &mut stained[ago[pixel].min(8) - 1];
                (*all, *off_ones, *most) = (*all + 1, *off_ones + usize::from(off > 0.03), most.max(off));
            }
        }
        println!("{}: by how many frames ago there was hair, all pixels, those that aren't sky, and how far off: {stained:.2?}", rig.name);
        for (frames, (all, off, _)) in stained.iter().enumerate().skip(2) {
            assert!(*all > 200 && off * 100 < *all, "{off} of {all} pixels still show hair of {} frames ago", frames + 1);
        }
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn two_figures_wear_the_same_groom_in_their_own_way() {
    Rig::each(module_path!(), "two_figures_wear_the_same_groom_in_their_own_way", |rig| {
        let mut stage = figure(&rig, 1.2);
        // The bones are where the first figure stands, so the second one is its neighbor by its own place.
        let mut second = stage.world.instances[0];
        for (world, x) in [(&mut second.world, 0.4), (&mut second.prev_world, 0.4)] {
            world[0][3] = x;
        }
        stage.world.instances.push(second);
        let instance = stage.world.instances.len() as u32 - 1;
        let first = stage.world.hair[0].clone();
        stage.world.hair[0].root = [0.5, 0.02, 0.02];
        stage.world.hair[0].tip = [0.5, 0.02, 0.02];
        stage.world.hair.push(Hair { instance, root: [0.02, 0.02, 0.5], tip: [0.02, 0.02, 0.5], length: 0.3, ..first });
        stage.settle(&rig);
        let shot = stage.shoot(&rig);
        let side = |right: bool| {
            let there = (0..shot.depth.len()).filter(|pixel| class(&shot, *pixel) == 7 && shot.depth[*pixel] > 0.0 && (pixel % 320 > 192) == right);
            let pixels: Vec<_> = there.map(|pixel| shot.color[pixel].to_le_bytes()).collect();
            let red = pixels.iter().filter(|[r, _, b, _]| r > b).count();
            (pixels.len(), red)
        };
        let (left, right) = (side(false), side(true));
        println!("{}: {left:?} and {right:?}", rig.name);
        assert!(left.0 > 1200 && left.1 * 100 > left.0 * 97, "{left:?}");
        assert!(right.0 > 400 && right.1 * 100 < right.0 * 3 && right.0 * 10 < left.0 * 8, "{right:?}");
    });
}
