//! The real culling, which decides by size where a cluster goes, in front of both rasters and the merge.

use horizon_nanite::mesh3d::{primitives, weld};

use super::rig::Image;
use super::with_raster::with_real_raster;
use super::*;
use crate::raster::hardware::rig::{PATHS, Rig as RasterRig};
use crate::raster::merge::Merge;
use crate::raster::software::Software;
use crate::SoftwareRaster;

/// A walk through the rooms from inside, where a wall is behind everything, with the size split at four places.
/// Each has a view of its own, so each builds its second pass on what it drew itself.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn split_changes_no_coverage() {
    const SPLITS: [f32; 4] = [0.0, 12.0, 24.0, 48.0];
    RasterRig::each(module_path!(), "split_changes_no_coverage", |raster| {
        let tiers = [SoftwareRaster::S64, SoftwareRaster::S32];
        for tier in tiers.into_iter().filter(|tier| *tier == SoftwareRaster::S32 || raster.gpu.caps.int64_buffer) {
            let mut rig = with_real_raster(&raster, room_meshes(), rooms(1_500));
            rig.real_software = Some((Software::new(&rig.gpu), Merge::new(&rig.gpu), tier));
            let mut drawn = [[0u32; 2]; 4];
            let (mut differ, mut most, mut pixels) = (0, 0, 0);
            for frame in 0..24 {
                rig.hardware = PATHS[frame % 2];
                let along = frame as f32 / 23.0;
                let position = Vec3::new(-3.5, 1.7, -3.0).lerp(Vec3::new(2.5, 1.5, -1.8), along);
                let mut shot = view(facing(position, Vec3::new(5.0, 1.2, -4.0 + 6.0 * along)));
                shot.extent = [1280, 720];
                if frame == 16 {
                    rig.world.instances[CLOSET_FRONT].world[0][3] += 40.0;
                }
                let first_frame = rig.frame;
                let mut whole: Option<Image> = None;
                for (index, split) in SPLITS.into_iter().enumerate() {
                    // The jitter goes by the number of the frame.
                    rig.frame = first_frame;
                    rig.software = split;
                    rig.draw(index, shot.clone());
                    let counters = rig.counters();
                    assert_eq!(counters[C_OVERFLOW as usize], 0);
                    let early = counters[(C_RASTER_P1 + BIN_SOFTWARE) as usize];
                    drawn[index][0] += early;
                    drawn[index][1] += counters[(C_RASTER + BIN_SOFTWARE) as usize] - early;
                    let image = rig.image(index);
                    let Some(whole) = &whole else {
                        whole = Some(image);
                        continue;
                    };
                    let what = format!("{} {tier:?}, frame {frame}, split at {split}", rig.name);
                    let pairs = || image.depth.iter().zip(&whole.depth).map(|(a, b)| (f32::from_bits(*a), f32::from_bits(*b)));
                    let other = pairs().filter(|(a, b)| (*a == 0.0) != (*b == 0.0)).count();
                    assert_eq!(other, 0, "{what}: pixels covered in one and not in the other");
                    // The same surface, if not to the last bit: the two interpolate depth in their own ways.
                    let far = pairs().filter(|(a, b)| (a - b).abs() > b * 1e-3).count();
                    assert!(far * 1_000 < image.depth.len(), "{what}: {far} px show another surface");
                    (differ, most, pixels) = (differ + far, most.max(far), pixels + image.depth.len());
                }
                rig.end_frame();
            }
            println!(
                "{} {tier:?}: software clusters by split and pass {drawn:?}; of {pixels} px {differ} show another surface, at \
                 most {most} in a frame",
                rig.name
            );
            assert_eq!(drawn[0], [0, 0]);
            assert!(drawn[1..].iter().flatten().all(|n| *n > 100), "both passes draw in software: {drawn:?}");
            assert!(drawn.windows(2).all(|pair| pair[0][0] < pair[1][0]), "a higher split sends more: {drawn:?}");
        }
    });
}

/// A stone of 130,000 triangles that fills a small part of the view, so at a fine threshold nearly all of its
/// clusters are small. It has no open pixel, whatever the threshold, and the same outline as without the split.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_stone_of_small_clusters_has_no_holes() {
    let mut mesh = primitives::sphere(1.0, 360);
    mesh.positions.iter_mut().for_each(|p| *p *= 1.0 + 0.06 * (p.x * 9.0).sin() * (p.y * 7.0).cos() * (p.z * 8.0).sin());
    weld::fill_normals(&mut mesh);
    let jobs = horizon_core::threading::WorkScheduler::new(4);
    let stone = horizon_nanite::cook(&mesh, &Default::default(), &jobs).unwrap();
    RasterRig::each(module_path!(), "a_stone_of_small_clusters_has_no_holes", |raster| {
        let stock = Settings3D::default().threshold_px;
        let tiers = [SoftwareRaster::S64, SoftwareRaster::S32];
        for tier in tiers.into_iter().filter(|tier| *tier == SoftwareRaster::S32 || raster.gpu.caps.int64_buffer) {
            let at = instance(0, Vec3::new(0.0, 1.45, 1.0), Quat::IDENTITY, Vec3::splat(1.45));
            let mut rig = with_real_raster(&raster, vec![stone.clone()], vec![at]);
            rig.real_software = Some((Software::new(&rig.gpu), Merge::new(&rig.gpu), tier));
            for (threshold_px, path) in [stock, 0.01, 16.0].into_iter().flat_map(|t| PATHS.map(|path| (t, path))) {
                rig.hardware = path;
                let mut shot = view(camera(Vec3::new(0.0, 4.6, 11.5), 0.0, -0.32f32.to_degrees()));
                (shot.extent, shot.settings.threshold_px) = ([1280, 720], threshold_px);
                for frame in 0..4 {
                    let first_frame = rig.frame;
                    let [whole, split] = [0.0, 24.0].map(|split| {
                        (rig.frame, rig.software) = (first_frame, split);
                        rig.draw(usize::from(split > 0.0), shot.clone());
                        rig.image(usize::from(split > 0.0)).depth
                    });
                    let what = format!("{} {tier:?} {path:?}, {threshold_px} px, frame {frame}", rig.name);
                    let small = rig.counters()[(C_RASTER + BIN_SOFTWARE) as usize];
                    let inside = |i: &usize| (i % 1280).abs_diff(641).pow(2) + (i / 1280).abs_diff(344).pow(2) < 58 * 58;
                    let open = (0..split.len()).filter(|i| inside(i) && split[*i] == 0).count();
                    let other = split.iter().zip(&whole).filter(|(a, b)| (**a == 0) != (**b == 0)).count();
                    if frame == 0 {
                        println!("{what}: {small} small clusters, {open} open pixels, {other} differ in cover");
                    }
                    assert_eq!((open, other), (0, 0), "{what}");
                    assert!(small > 0 || threshold_px == 16.0, "{what}: no cluster was small");
                }
            }
        }
    });
}
