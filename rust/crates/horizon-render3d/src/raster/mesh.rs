//! Tier 1: task and mesh shaders.

use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use wgpu::{BindGroupLayoutEntry, ShaderStages};

use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::raster::hardware::{MASKED_MAPS, MASKED_MATERIALS, depth_state};
use crate::resources::{Gpu, VISIBILITY_FORMAT};
use crate::shaders::{COMMON, DETAIL, ENABLE_MESH_SHADER, GEOMETRY, GUSTS, MESH, RASTER, RESOLVE, TYPES, WIND};

const T: ShaderStages = ShaderStages::TASK;
const M: ShaderStages = ShaderStages::MESH;

const VIEW: &[BindGroupLayoutEntry] = &[
    uniform::<GpuView>(0, M.union(ShaderStages::FRAGMENT)),
    uniform_offset::<GpuRasterParams>(1, T.union(M)),
    texture_load(2, M),
    storage_mut(3, M),
];
const SHADER: &[&str] = &[ENABLE_MESH_SHADER, COMMON, TYPES, GEOMETRY, GUSTS, WIND, DETAIL, RASTER, RESOLVE, MESH];

/// By bin.
pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "ts_visibility",
        also: &["ms_visibility", "fs_visibility_mesh"],
        kind: PassKind::IndirectMeshTasks,
        max_storage: 7,
        shader: SHADER,
        groups: &[VIEW, &geometry_bindings(M, T)],
    },
    PassDesc {
        entry: "ts_visibility",
        also: &["ms_masked", "fs_masked_mesh"],
        kind: PassKind::IndirectMeshTasks,
        max_storage: 7,
        shader: SHADER,
        groups: &[VIEW, &geometry_bindings(M, T), MASKED_MATERIALS, MASKED_MAPS],
    },
];

/// The pipeline of one bin.
pub fn pipeline(
    gpu: &Gpu,
    desc: &PassDesc,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    primitive: wgpu::PrimitiveState,
) -> wgpu::RenderPipeline {
    let options = wgpu::PipelineCompilationOptions::default;
    gpu.device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
        label: Some(desc.also[0]),
        layout: Some(layout),
        task: Some(wgpu::TaskState { module, entry_point: Some(desc.entry), compilation_options: options() }),
        mesh: wgpu::MeshState { module, entry_point: Some(desc.also[0]), compilation_options: options() },
        primitive,
        depth_stencil: Some(depth_state()),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(desc.also[1]),
            compilation_options: options(),
            targets: &[Some(VISIBILITY_FORMAT.into())],
        }),
        multiview: None,
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use glam::{Quat, Vec3};
    use horizon_nanite::gpu::{BIN_MASKED, BIN_OPAQUE, VISIBLE_CAP};

    use crate::raster::hardware::rig::*;
    use crate::{Camera, HardwareRaster, Projection3D, View3D};

    const CULLED: &str = " = invisible(v);";

    #[test]
    fn leaf_retry_mask_has_one_bit_per_triangle_and_four_writers_per_cluster() {
        // One word per group of eight lanes, written after the barrier.
        // The last four lanes have only three triangles in a full cluster.
        let mut words = [0u32; 4];
        for index in 0..124usize {
            let lane = index % 32;
            let word = &mut words[lane / 8];
            let bit = 1 << ((lane % 8) * 4 + index / 32);
            assert_eq!(*word & bit, 0);
            *word |= bit;
        }
        assert_eq!(words, [u32::MAX, u32::MAX, u32::MAX, 0x7777_ffff]);
    }

    /// Drops no triangle in the shader first, and then draws nothing but the triangles that it drops.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn primitive_culling_changes_no_pixel() {
        let one_sided = |bin: u32| wgpu::PrimitiveState {
            cull_mode: (bin == BIN_OPAQUE).then_some(wgpu::Face::Back),
            ..Default::default()
        };
        let camera = Camera { rotation: Quat::from_rotation_y(0.8), ..Default::default() };
        let views = [[2560, 1440], [1279, 717]].map(|extent| View3D { extent, camera, ..Default::default() });
        Rig::each(module_path!(), "primitive_culling_changes_no_pixel", |mut rig| {
            let mut random = Random(23);
            // Triangles of many pixels, of about one, and of much less than one.
            for (count, size) in [(1_500, 0.2..1.5), (60_000, 0.02..0.08), (120_000, 0.002..0.02)] {
                let mut scene = Scene::crowd(count, size, &mut random);
                scene.split(0.5, &mut random);
                let mut loaded = rig.load(&scene);
                for view in &views {
                    let mut draw = |change, state| {
                        rig.change_mesh_shader(change, state);
                        rig.draw(&mut loaded, view, HardwareRaster::MeshShaders)
                    };
                    let culled = draw(None, one_sided);
                    let whole = draw(Some((CULLED, " = false;")), one_sided);
                    let dropped = draw(Some((CULLED, " = !invisible(v);")), one_sided);
                    // Without the hardware's own face culling, the backs that the shader drops can be seen.
                    let backs = draw(Some((CULLED, " = !invisible(v);")), |_| Default::default());
                    let differ = culled.difference(&whole);
                    println!(
                        "{} {count} clusters, {} px covered: {differ} differ, {} px in dropped triangles, {} px in backs",
                        rig.name,
                        whole.covered(),
                        dropped.covered(),
                        backs.covered()
                    );
                    assert_eq!((differ, dropped.covered()), (0, 0), "{}", rig.name);
                    assert!(backs.covered() > 1_000, "it drops something");
                }
            }
        });
    }

    /// A list that is exactly full. Every entry has a pixel of its own, so none can go missing unseen. The
    /// software bin is dispatched in rows of 128 groups, which slots 1D and 2G test.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn no_dispatch_passes_65535_groups() {
        Rig::each(module_path!(), "no_dispatch_passes_65535_groups", |mut rig| {
            const SIZE: [u32; 2] = [1024, 512];
            assert_eq!(SIZE[0] * SIZE[1], VISIBLE_CAP);
            let camera = Camera { projection: Projection3D::Orthographic { height: SIZE[1] as f32 }, ..Default::default() };
            let view = View3D { extent: SIZE, camera, ..Default::default() };
            let mut scene = Scene::new(&[Shape::square()]);
            for i in 0..VISIBLE_CAP {
                let x = (i % SIZE[0]) as f32 + 0.5 - SIZE[0] as f32 * 0.5;
                let y = SIZE[1] as f32 * 0.5 - (i / SIZE[0]) as f32 - 0.5;
                scene.add(BIN_OPAQUE, 0, Vec3::new(x, y, -2.0), Quat::IDENTITY, Vec3::splat(0.5));
            }
            scene.split(1.0, &mut Random(9));
            for (bin, first) in [(BIN_OPAQUE, VISIBLE_CAP), (BIN_OPAQUE, 300_001), (BIN_MASKED, VISIBLE_CAP)] {
                scene.gather(bin);
                scene.first[bin as usize] = first;
                let limits = rig.gpu.device.limits();
                for [x, y, z, _] in scene.frame_args(HardwareRaster::MeshShaders).draws {
                    assert!(x.max(y).max(z) <= limits.max_task_workgroups_per_dimension.min(65_535), "{x} {y} {z}");
                    assert!(x * y * z <= limits.max_task_workgroup_total_count);
                }
                let mut loaded = rig.load(&scene);
                for path in PATHS {
                    let image = rig.draw(&mut loaded, &view, path);
                    let wrong = image.ids.iter().enumerate().filter(|(pixel, id)| id[0] != *pixel as u32 + 1).count();
                    assert_eq!(wrong, 0, "{} {path:?}, bin {bin}, {first} in the first pass", rig.name);
                }
            }
        });
    }
}
