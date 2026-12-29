use super::*;

// The coarse query may only reject a rectangle covered by the four
// samples. Exercise every alignment and span accepted by behind_leaves.
#[test]
fn occupied_brick_mip_covers_every_subtile() {
    for x in 0..32u32 {
        for y in 0..32u32 {
            for width in 0..16u32 {
                for height in 0..16u32 {
                    let shift = width.max(height).max(1).ilog2() + 1;
                    for (lo, hi) in [(x, x + width), (y, y + height)] {
                        let first = lo >> shift;
                        let last = hi >> shift;
                        assert!(last - first <= 1);
                        assert!((lo..=hi).all(|p| p >> shift == first || p >> shift == last));
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "needs a GPU and exclusive trial switches"]
fn occupied_brick_splats_keep_every_id_and_depth() {
    use crate::trial::{BRICK_EARLY, BRICK_MIP, FADE, GROVE_COMPACT, GROVE_FIRST, SPLAT_DRAW};

    let saved = [&BRICK_EARLY, &BRICK_MIP, &FADE, &GROVE_COMPACT, &GROVE_FIRST, &SPLAT_DRAW].map(|s| (s, s.get()));
    FADE.set(0.0);
    GROVE_COMPACT.set(4.0);
    GROVE_FIRST.set(1.0);
    BRICK_EARLY.set(1.0);

    let mesh = bush();
    let level = mesh.clusters.iter().filter(|c| c.layout_bits & CLUSTER_BRICKS != 0)
        .map(|c| c.self_error).min_by(f32::total_cmp).unwrap();
    let mut view = View3D { extent: [641, 359], ..Default::default() };
    view.settings.vegetation = Some(crate::vegetation::Vegetation::for_foliage(1.0));
    view.settings.occlusion_culling = true;
    let mut scene = Scene::of(&mesh);
    let focal = uniform_of(&view).view_proj[1][1] * 179.5;
    // Keep the same visible IDs in every trial. Vary footprint, rotation
    // and overlap, with true triangle groups interleaved in both passes.
    for (i, scale) in [1.0, 1.8, 0.85, 2.6].into_iter().enumerate() {
        let distance = level * focal / scale;
        let root = scene.place(Vec3::new((i as f32 - 1.5) * 0.65, 0.0, -distance), Quat::from_rotation_y(i as f32), Vec3::ONE);
        scene.instances[root as usize].user = 2 << 12;
        for (index, c) in mesh.clusters.iter().enumerate() {
            if (c.layout_bits & CLUSTER_BRICKS != 0 && c.self_error == level) || (c.self_error == 0.0 && index % 97 == 0) {
                scene.show(BIN_OPAQUE, root, index as u32);
            }
        }
        if i == 1 { scene.first[BIN_OPAQUE as usize] = scene.lists[BIN_OPAQUE as usize].len() as u32; }
    }
    let lists = Lists::hardware(scene).pick(|_, _| true);
    assert!(lists.first > 0 && lists.first < lists.software.len() as u32);
    Bench::each("splats::occupied_brick_splats_keep_every_id_and_depth", |mut bench| {
        bench.compact = Some(crate::cull::Cull::new(&bench.rig.gpu));
        let mut loaded = bench.load(&lists, HardwareRaster::VertexPulling);
        let keep = vec![u32::MAX; lists.scene.visible.len()];
        for tier in bench.tiers() {
            let mut run = |draw, mip| {
                SPLAT_DRAW.set(draw);
                BRICK_MIP.set(mip);
                bench.software.variants[number(tier).unwrap()] = None;
                // The mask pass narrows the original candidates in place.
                bench.rig.gpu.queue.write_buffer(&loaded.resources.raster_list, u64::from(BRICK_MASKS) * 4, bytemuck::cast_slice(&keep));
                bench.draw(&mut loaded, &view, tier)
            };
            let expected = run(0.0, 0.0);
            assert!(expected.covered() > 100);
            for (draw, mip) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let got = run(draw, mip);
                assert_eq!(expected.difference(&got), 0, "{tier:?}, draw {draw}, mip {mip}");
            }
        }
    });
    for (switch, value) in saved { switch.set(value); }
}
