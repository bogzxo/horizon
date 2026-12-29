//! Ground that somebody sculpts, drawn in pieces.

use glam::{IVec2, Vec2};

use super::*;
use crate::terrain::{Area, Brush, Heights, Stroke, tile_name, write_tile};

fn folder() -> AssetPath {
    AssetPath::new("terrain/Test")
}

/// A square of 128 m, which is four pieces along each side.
fn island(stage: &mut Stage) -> EntityId {
    let id = place(&mut stage.world, Vec3::ZERO);
    stage.world.add(id, Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() });
    id
}

fn give(stage: &mut Stage, heights: &Heights, changed: Option<Area>) {
    stage.world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), heights, changed);
}

fn shown(frame: &WorldFrame3D) -> usize {
    frame.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0).count()
}

/// The pieces that the shelf was asked for, each as it was asked last.
fn asked(stage: &Stage) -> Vec<MeshSource> {
    stage.shelf.lock().unwrap().tickets.iter().flatten().cloned().collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_edit_window_requests_only_its_own_pieces_and_releases_the_rest() {
    use crate::scene3d::streaming::authored::show_sections;

    let mut stage = Stage::new();
    let id = island(&mut stage);
    give(&mut stage, &Heights::new(0.5), None);
    let a = Area::of_piece(IVec2::ZERO);
    let b = Area::of_piece(IVec2::splat(-1));
    show_sections(&mut stage.world, id, Some(vec![a, b]));
    assert_eq!(shown(&stage.frame()), 2);
    assert_eq!(asked(&stage).len(), 2);
    let changed = stage.world.changed(id);
    show_sections(&mut stage.world, id, Some(vec![a, b]));
    assert_eq!(stage.world.changed(id), changed);
    show_sections(&mut stage.world, id, Some(vec![b]));
    assert_eq!(shown(&stage.frame()), 1);
    show_sections(&mut stage.world, id, Some(vec![]));
    assert_eq!(shown(&stage.frame()), 0);
    show_sections(&mut stage.world, id, None);
    assert_eq!(shown(&stage.frame()), 16);
}

#[test]
fn a_brush_only_makes_the_pieces_anew_that_are_under_it() {
    let mut stage = Stage::new();
    let id = island(&mut stage);
    assert_eq!(shown(&stage.frame()), 0, "nobody knows its heights yet");
    assert!(stage.extractor.waits_for_heights());
    let mut heights = Heights::new(0.5);
    give(&mut stage, &heights, None);
    assert_eq!(shown(&stage.frame()), 16);
    assert!(!stage.extractor.waits_for_heights());
    assert_eq!(asked(&stage).len(), 16);

    // 5 m in the middle of the piece at 0, 0, which has its corners from 0 to 64.
    let within = Area::of_size(Vec2::splat(128.0), 0.5);
    let brush = Brush { radius: 5.0, ..Brush::default() };
    let mut stroke = Stroke::begin(&heights, brush, within, Vec2::splat(16.0), 1);
    for _ in 0..3 {
        let changed = stroke.go(&mut heights, Vec2::splat(16.0), 0.05);
        give(&mut stage, &heights, Some(changed));
        assert_eq!(shown(&stage.frame()), 16, "it never blinks");
    }
    assert_eq!(stage.shelf.lock().unwrap().replaced, [Keep::Passing; 3]);
    let of = |heights: &Heights, x, z| MeshSource::Terrain(heights.part(Area::of_piece(IVec2::new(x, z))));
    assert!(asked(&stage).contains(&of(&heights, 0, 0)));

    // While the cooker is at it the brush goes on, and what it did meanwhile comes in one.
    stage.shelf.lock().unwrap().slow = true;
    for _ in 0..4 {
        let changed = stroke.go(&mut heights, Vec2::splat(16.0), 0.05);
        give(&mut stage, &heights, Some(changed));
        assert_eq!(shown(&stage.frame()), 16);
    }
    assert_eq!(stage.shelf.lock().unwrap().replaced.len(), 3);
    stage.shelf.lock().unwrap().slow = false;
    for _ in 0..40 {
        assert_eq!(shown(&stage.frame()), 16);
    }
    let last = [Keep::Passing, Keep::Passing, Keep::Passing, Keep::Passing, Keep::Final];
    assert_eq!(stage.shelf.lock().unwrap().replaced, last, "once it rests, it is made with all levels");
    assert!(asked(&stage).contains(&of(&heights, 0, 0)));

    // The corner where four of them meet belongs to all four.
    let changed = Area::new(IVec2::ZERO, IVec2::ONE);
    heights.write(changed, &[1.0]);
    give(&mut stage, &heights, Some(changed));
    stage.frame();
    assert_eq!(stage.shelf.lock().unwrap().replaced.len(), last.len() + 4);
    let all = asked(&stage);
    assert!([(0, 0), (-1, 0), (0, -1), (-1, -1)].iter().all(|(x, z)| all.contains(&of(&heights, *x, *z))));

    // Its size, its place and its end.
    stage.world.get_mut::<Terrain3D>(id).unwrap().size = Vec2::new(64.0, 128.0);
    assert_eq!(shown(&stage.frame()), 8);
    stage.move_to(id, Vec3::Y * 2.0);
    let frame = stage.frame();
    let high = frame.instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0 && instance.world[1][3] == 2.0);
    assert_eq!(high.count(), 8);
    drop(frame);
    stage.world.destroy(id);
    assert_eq!(shown(&stage.frame()), 0);
}

/// The files of a folder become ground, and another file changes it while the game runs.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ground_comes_from_the_files_of_its_folder_and_follows_them() {
    use super::cooked::{Project, until};
    let project = Project::new();
    let at = project.0.join(folder().as_str());
    std::fs::create_dir_all(&at).unwrap();
    let mut heights = Heights::new(0.5);
    heights.write(Area::new(IVec2::splat(-20), IVec2::splat(20)), &[3.0; 1600]);
    let save = |heights: &Heights| {
        for (tile, own) in heights.tiles() {
            std::fs::write(at.join(tile_name(tile)), write_tile(own).unwrap()).unwrap();
        }
    };
    save(&heights);
    let library = project.library();
    let mut stage = Stage::new();
    stage.extractor.set_library(Some(&library));
    island(&mut stage);
    until("the ground", || {
        library.provide_collisions(&mut stage.world);
        shown(&stage.frame()) == 16
    });
    let height = |stage: &Stage| stage.world.resources.get::<TerrainHeights3D>().unwrap().get(&folder()).unwrap().height_at(Vec2::ONE);
    assert_eq!(height(&stage), 3.0);

    heights.write(Area::new(IVec2::splat(-20), IVec2::splat(20)), &[5.0; 1600]);
    save(&heights);
    let first = heights.tiles().next().unwrap().0;
    library.changed(&AssetPath::new(&format!("{}/{}", folder().as_str(), tile_name(first))));
    until("the new heights", || {
        library.provide_collisions(&mut stage.world);
        assert_eq!(shown(&stage.frame()), 16);
        height(&stage) == 5.0
    });
}
