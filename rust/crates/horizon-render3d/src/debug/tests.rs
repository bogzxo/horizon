//! Each view shows something of its own, a frozen view keeps what it has culled, and culling takes nothing out of the image.

use glam::{Quat, Vec2, Vec3};

use crate::light::tests::looking;
use crate::raster::hardware::rig::Rig;
use crate::same_picture::{FRAMES, Shown, apart, room};
use crate::view::view_projection;
use crate::{CullingCounts, DebugView, RenderWorld3D, View3D};

const BEHIND: u32 = 40;
const BELOW: u32 = 30;

/// Where a ball under the floor is.
fn below(number: u32) -> Vec3 {
    Vec3::new((number % 8) as f32 * 0.5 - 1.75, -4.0, -3.0 - (number / 8) as f32 * 0.3)
}

/// The room of same_picture.rs with balls behind the camera and others under the floor, which nobody sees.
fn crowded(rig: &Rig) -> RenderWorld3D {
    let mut world = room(rig, true, true);
    for i in 0..BEHIND + BELOW {
        let at = if i < BEHIND { Vec3::new((i % 8) as f32 * 1.5 - 5.25, 1.0, 14.0 + (i / 8) as f32 * 1.5) } else { below(i - BEHIND) };
        let mut ball = world.instances[0];
        (ball.world, ball.max_scale) = crate::view::instance_rows(at, Quat::IDENTITY, Vec3::splat(0.3));
        (ball.prev_world, ball.entity) = (ball.world, 1000 + i);
        world.instances.push(ball);
    }
    world
}

/// Draws until everything that the view needs is made, which happens beside the frames, and then until nothing moves any more. It
/// begins with a cut, or the antialiasing would still have a third of what the view before showed.
fn draw_all(shown: &mut Shown, rig: &Rig) {
    let started = std::time::Instant::now();
    shown.world.views[0].cut = true;
    shown.draw(rig, 1);
    shown.world.views[0].cut = false;
    while shown.render.is_making() {
        assert!(started.elapsed().as_secs() < 100, "{}: its pipelines are still being made", rig.name);
        std::thread::sleep(std::time::Duration::from_millis(5));
        shown.draw(rig, 1);
    }
    let seconds = started.elapsed().as_secs_f32();
    if seconds > 1.0 {
        println!("{}: {:?} waits {seconds:.1} s for its pipelines", rig.name, shown.world.views[0].debug);
    }
    shown.draw(rig, FRAMES);
}

/// With `HORIZON_PICTURES` set to a folder, an image goes there.
fn save(name: &str, rig: &Rig, [width, height]: [u32; 2], image: &[[i32; 3]]) {
    let Ok(folder) = std::env::var("HORIZON_PICTURES") else { return };
    let mut file = format!("P6 {width} {height} 255\n").into_bytes();
    file.extend(image.iter().flatten().map(|value| (value >> 2) as u8));
    std::fs::write(format!("{folder}/{name}_{}.ppm", rig.name), file).unwrap();
}

/// How many pixels around a place in the world aren't the same in both images, and of how many.
fn changed_around(view: &View3D, place: Vec3, images: [&[[i32; 3]]; 2]) -> (usize, usize) {
    const AROUND: i32 = 6;
    let size = Vec2::from(view.extent.map(|v| v as f32));
    let on_screen = view_projection(&view.camera, size.x / size.y, Vec2::ZERO).project_point3(place - view.camera.position);
    let middle = ((on_screen.truncate() * Vec2::new(0.5, -0.5) + 0.5) * size).as_ivec2();
    let pixels = (-AROUND..=AROUND).flat_map(|y| (-AROUND..=AROUND).map(move |x| middle + glam::IVec2::new(x, y)));
    let inside = pixels.filter(|at| at.cmpge(glam::IVec2::ZERO).all() && at.cmplt(size.as_ivec2()).all());
    let changed: Vec<_> = inside.map(|at| (at.y * view.extent[0] as i32 + at.x) as usize).map(|at| apart(&images[0][at..=at], &images[1][at..=at])[0] > 20.0).collect();
    (changed.iter().filter(|changed| **changed).count(), changed.len())
}

/// The colors in the shaders are those that the legend names.
#[test]
fn the_legend_has_the_colors_of_the_shaders() {
    let sources = [include_str!("../wgsl/debug.wgsl"), include_str!("views.wgsl"), include_str!("listed.wgsl")].concat();
    for view in [DebugView::Culling, DebugView::Lod, DebugView::Overdraw] {
        for ([r, g, b], words) in view.legend() {
            let color = format!("vec3<f32>({r:.2}, {g:.2}, {b:.2})");
            assert!(sources.contains(&color), "{view:?} has no {color} for \"{words}\"");
        }
    }
}

/// An entry of a menu that draws what another one draws would lie about what it shows.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn every_view_shows_something_of_its_own() {
    Rig::each(module_path!(), "every_view_shows_something_of_its_own", |rig| {
        let mut shown = Shown::new(&rig, crowded(&rig));
        shown.draw(&rig, FRAMES);
        let images = DebugView::ALL.map(|view| {
            shown.world.views[0].debug = view;
            draw_all(&mut shown, &rig);
            let image = shown.picture(&rig);
            save(&format!("{view:?}"), &rig, shown.world.views[0].extent, &image);
            image
        });
        let mut alike = vec![];
        for (at, view) in DebugView::ALL.into_iter().enumerate() {
            for (before, other) in DebugView::ALL.into_iter().enumerate().take(at) {
                let [mean, share] = apart(&images[at], &images[before]);
                println!("{} {view:?} and {other:?}: {mean:.2} of 255 apart, {share:.1} % of the pixels", rig.name);
                // What was culled behind something shows through it in thin lines, and the rest of the image is as always.
                let least = if [view, other] == [DebugView::Culling, DebugView::Lit] { 0.1 } else { 20.0 };
                if share < least {
                    alike.push(format!("{view:?} and {other:?}: {share} %"));
                }
            }
        }
        assert!(alike.is_empty(), "{}: {alike:?}", rig.name);
        // The floor looks up, and nothing in the room is more than what it is made of.
        let image = |view| &images[DebugView::ALL.iter().position(|other| *other == view).unwrap()];
        // Every ball under the floor shows through it.
        let shows: Vec<_> = (0..BELOW).map(|i| changed_around(&shown.world.views[0], below(i), [image(DebugView::Lit), image(DebugView::Culling)])).collect();
        println!("{}: of the pixels around each ball under the floor {shows:?} show it", rig.name);
        assert!(shows.iter().all(|(changed, of)| *of > 0 && changed * 20 > *of), "{}: {shows:?}", rig.name);
        let up = image(DebugView::Normals).iter().filter(|[r, g, b]| (r - 512).abs() < 12 && *g > 1000 && (b - 512).abs() < 12).count();
        assert!(up > 10_000, "{}: {up} pixels look up", rig.name);
        assert!(image(DebugView::RoughnessMetallic).iter().filter(|[r, ..]| *r == 0).count() > 100_000);
        let gold = image(DebugView::RoughnessMetallic).iter().filter(|[_, _, metallic]| *metallic > 1000).count();
        assert!(gold > 1_000, "{}: {gold} pixels of metal", rig.name);
        // Stone that is painted darker looks darker, and the light on it is the same. The rock and the column are three percent of the image.
        for material in shown.world.materials.iter_mut().filter(|material| material.shader_class == 0 && material.metallic == 0.0) {
            material.base_color[..3].iter_mut().for_each(|color| *color *= 0.3);
        }
        shown.world.material_versions = [2; 2];
        let [lit, lighting] = [DebugView::Lit, DebugView::Lighting].map(|view| {
            shown.world.views[0].debug = view;
            draw_all(&mut shown, &rig);
            apart(image(view), &shown.picture(&rig))
        });
        println!("{}: with darker stone the image is {lit:?} apart, and the lighting {lighting:?}", rig.name);
        assert!(lit[1] > 2.5 && lit[0] > 1.0 && lighting[1] < 0.5 && lighting[0] < 0.1, "{}: {lit:?} and {lighting:?}", rig.name);
    });
}

/// What is drawn while culling is frozen is what was drawn before, wherever the camera goes, and not after it.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_frozen_view_keeps_its_clusters_while_the_camera_moves() {
    Rig::each(module_path!(), "a_frozen_view_keeps_its_clusters_while_the_camera_moves", |rig| {
        let mut shown = Shown::new(&rig, crowded(&rig));
        shown.draw(&rig, FRAMES);
        let (before, open) = (shown.picture(&rig), shown.render.drawn_clusters());
        shown.world.views[0].freeze_culling = true;
        shown.draw(&rig, FRAMES);
        let (held, image) = (shown.render.drawn_clusters(), shown.picture(&rig));
        println!("{}: {} clusters, {} once it is frozen", rig.name, open.len(), held.len());
        assert!(held.len() * 10 > open.len() * 9 && held.len() * 10 < open.len() * 11, "it goes by the same view");
        // From where it was frozen only the edges of the view are new, which lie on those of the image.
        let [width, height] = shown.world.views[0].extent.map(|v| v as usize);
        let inside = |image: &[[i32; 3]]| -> Vec<[i32; 3]> {
            (4..height - 4).flat_map(|y| image[y * width + 4..(y + 1) * width - 4].to_vec()).collect()
        };
        let [mean, share] = apart(&inside(&before), &inside(&image));
        println!("{}: {mean:.3} of 255 apart, {share:.2} % of the pixels", rig.name);
        assert!(share < 0.5, "{}: freezing changes what one sees by {share} % of the pixels", rig.name);

        for (eye, at) in [
            (Vec3::new(4.0, 3.0, 5.0), Vec3::new(0.0, 1.0, -2.0)),
            (Vec3::new(0.0, 9.0, 18.0), Vec3::new(0.0, 0.0, 0.0)),
            (Vec3::new(0.0, 2.0, 9.0), Vec3::new(0.0, 1.0, 20.0)),
            (Vec3::new(1.0, 2.4, -1.0), Vec3::new(1.0, 1.0, -8.0)),
        ] {
            shown.world.views[0].camera = looking(eye, at);
            // The shadows still go with the camera and may ask for a finer page, which takes a few frames to come.
            for frame in 0..60 {
                shown.draw(&rig, 1);
                assert_eq!(shown.render.drawn_clusters(), held, "{} from {eye}, frame {frame}", rig.name);
                shown.world.views[0].previous = shown.world.views[0].camera;
                if frame >= 2 && shown.render.stats().pages_missing == 0 {
                    break;
                }
            }
            assert!(apart(&image, &shown.picture(&rig))[1] > 10.0, "{}: the image goes on with the camera", rig.name);
        }
        shown.world.views[0].freeze_culling = false;
        shown.draw(&rig, 3);
        assert_ne!(shown.render.drawn_clusters(), held);
    });
}

/// The counts know everything that is there and why it isn't drawn, and nobody counts when nobody asks.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn culling_counts_what_it_leaves_out() {
    Rig::each(module_path!(), "culling_counts_what_it_leaves_out", |rig| {
        let mut shown = Shown::new(&rig, crowded(&rig));
        shown.draw(&rig, FRAMES);
        assert_eq!(shown.render.stats().left_out, None);
        shown.world.views[0].count_culling = true;
        draw_all(&mut shown, &rig);
        let left_out = shown.render.stats().left_out.expect("it was asked for");
        println!("{}: {left_out:?}", rig.name);
        let objects = left_out.objects;
        assert_eq!(objects.tested() as usize, shown.world.instances.len());
        assert!((BEHIND..BEHIND + 5).contains(&objects.outside), "those behind the camera: {objects:?}");
        assert!(objects.occluded >= BELOW, "those under the floor: {objects:?}");
        assert_eq!((objects.backfacing, objects.too_small), (0, 0));
        let drawn = shown.render.drawn_clusters().len() as u32;
        let CullingCounts { backfacing, occluded, outside, .. } = left_out.clusters;
        assert!(left_out.clusters.drawn.abs_diff(drawn) * 10 <= drawn, "{drawn} are drawn, and {} should be", left_out.clusters.drawn);
        assert!(backfacing > 0 && occluded > 0 && outside > 0);

        shown.world.views[0].count_culling = false;
        shown.draw(&rig, 1);
        assert_eq!(shown.render.stats().left_out, None);
    });
}

/// With each way of culling turned off, a camera that walks and turns sees what it always sees.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn culling_takes_nothing_out_of_the_image() {
    const STEPS: u32 = 24;
    Rig::each(module_path!(), "culling_takes_nothing_out_of_the_image", |rig| {
        let film = |culls: [bool; 2]| {
            let mut shown = Shown::new(&rig, crowded(&rig));
            let settings = &mut shown.world.views[0].settings;
            (settings.view_culling, settings.occlusion_culling) = (culls[0], culls[1]);
            shown.draw(&rig, FRAMES);
            let mut images = vec![];
            for step in 1..=STEPS {
                let part = step as f32 / STEPS as f32;
                let view = &mut shown.world.views[0];
                view.previous = view.camera;
                view.camera = looking(Vec3::new(1.0 - 3.0 * part, 2.4, 6.5 - 4.0 * part), Vec3::new(4.0 * part, 1.0, -2.0));
                shown.draw(&rig, 1);
                if step % 4 == 0 {
                    images.push(shown.picture(&rig));
                }
            }
            (images, shown.render.drawn_clusters().len())
        };
        let (usual, drawn) = film([true; 2]);
        let (again, _) = film([true; 2]);
        for culls in [[false, true], [true, false], [false, false]] {
            let (images, all) = film(culls);
            println!("{} {culls:?}: {all} clusters for {drawn}", rig.name);
            assert!(all > drawn, "{}: without {culls:?} more is drawn", rig.name);
            for (at, image) in images.iter().enumerate() {
                let [noise, found] = [&again[at], image].map(|other| apart(&usual[at], other));
                println!("{} {culls:?}, image {at}: {found:?}, and {noise:?} between two of the same", rig.name);
                assert!(found[0] <= noise[0] + 0.02 && found[1] <= noise[1] + 0.05, "{} {culls:?}, image {at}: {found:?}", rig.name);
            }
        }
    });
}
