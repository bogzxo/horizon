//! Tier 2: vertex pulling with `draw_indirect`.

use horizon_nanite::gpu::{GpuRasterParams, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, ShaderStages};

use crate::pass::*;
use crate::raster::geometry_bindings;
use crate::raster::hardware::{MASKED_MAPS, MASKED_MATERIALS, depth_state};
use crate::resources::{Gpu, VISIBILITY_FORMAT};
use crate::shaders::{COMMON, DETAIL, GEOMETRY, GUSTS, RASTER, RESOLVE, TYPES, WIND};

const V: ShaderStages = ShaderStages::VERTEX;

const VIEW: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, ShaderStages::VERTEX_FRAGMENT), uniform_offset::<GpuRasterParams>(1, V)];
const SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, DETAIL, RASTER, RESOLVE];

/// By bin.
pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "vs_visibility",
        also: &["fs_visibility"],
        kind: PassKind::IndirectDraw,
        max_storage: 7,
        shader: SHADER,
        groups: &[VIEW, &geometry_bindings(V, V)],
    },
    PassDesc {
        entry: "vs_masked",
        also: &["fs_masked"],
        kind: PassKind::IndirectDraw,
        max_storage: 7,
        shader: SHADER,
        groups: &[VIEW, &geometry_bindings(V, V), MASKED_MATERIALS, MASKED_MAPS],
    },
];

/// The pipeline of one bin.
pub fn pipeline(
    gpu: &Gpu,
    desc: &PassDesc,
    layout: &horizon_gpu::PipelineLayout,
    module: &horizon_gpu::ShaderModule,
    primitive: horizon_gpu::PrimitiveState,
) -> horizon_gpu::RenderPipeline {
    let options = horizon_gpu::PipelineCompilationOptions::default;
    gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some(desc.entry),
        layout: Some(layout),
        vertex: horizon_gpu::VertexState {
            module,
            entry_point: Some(desc.entry),
            compilation_options: options(),
            buffers: &[],
        },
        primitive,
        depth_stencil: Some(depth_state()),
        multisample: Default::default(),
        fragment: Some(horizon_gpu::FragmentState {
            module,
            entry_point: Some(desc.also[0]),
            compilation_options: options(),
            targets: &[Some(VISIBILITY_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use glam::{DMat3, DMat4, DVec3, DVec4, Quat, Vec3};
    use horizon_nanite::gpu::{BIN_MASKED, BIN_OPAQUE};

    use super::*;
    use crate::raster::hardware::rig::*;
    use crate::{Camera, Projection3D, View3D};

    /// How far from an edge, in pixels, the CPU trusts itself to know the side. The hardware snaps
    /// corners to 1/256 px and gets them from 32-bit floats.
    const SURE: f64 = 1.0 / 64.0;

    /// A triangle at a pixel, with the depths it may have there.
    struct Fragment {
        id: [u32; 2],
        depth: [f64; 2],
        /// The pixel's centre is inside for certain. Otherwise it is so near an edge that it may be either.
        inside: bool,
    }

    /// A plain rasteriser: every triangle against every pixel it may touch, in 64 bits, with no clipping,
    /// no snapping and no fill rule. Where one of these would decide, it says so instead of guessing.
    ///
    /// The edges are planes through the camera (Olano and Greer 1997), so a triangle that crosses the near
    /// plane needs nothing special.
    fn rasterise(scene: &Scene, view: &GpuView) -> Vec<Vec<Fragment>> {
        let [width, height] = [view.viewport[0] as usize, view.viewport[1] as usize];
        let (w, h) = (width as f64, height as f64);
        let mut pixels: Vec<Vec<Fragment>> = (0..width * height).map(|_| vec![]).collect();
        let view_proj = DMat4::from_cols_array_2d(&view.view_proj.map(|c| c.map(f64::from)));
        let camera = Vec3::from(view.camera_pos).as_dvec3();
        let entries = (0..2).flat_map(|bin| scene.lists[bin as usize].iter().map(move |visible| (bin, *visible)));
        for (bin, visible) in entries {
            let item = scene.visible[visible as usize];
            let rows = scene.instances[item.instance as usize].world.map(|r| DVec4::from(r.map(f64::from)));
            let linear = DMat3::from_cols(rows[0].truncate(), rows[1].truncate(), rows[2].truncate());
            let cluster = scene.cluster(item.cluster);
            for triangle in 0..cluster.triangle_count() {
                let clip = cluster.triangle(triangle).vertices.map(|v| {
                    let local = cluster.position(v as usize).as_dvec3().extend(1.0);
                    let world = DVec3::new(rows[0].dot(local), rows[1].dot(local), rows[2].dot(local)) - camera;
                    view_proj * world.extend(1.0)
                });
                if clip.iter().all(|v| v.w < f64::from(view.near) * 0.999) {
                    continue;
                }
                let [a, b, c] = clip.map(|v| DVec3::new(v.x, v.y, v.w));
                let edges = [b.cross(c), c.cross(a), a.cross(b)];
                let volume = a.dot(edges[0]);
                if volume == 0.0 {
                    continue;
                }
                // Positive for a triangle that faces the camera. A mirror turns the corners' order round.
                let facing = if bin == BIN_MASKED { volume.signum() } else { linear.determinant().signum() };
                let in_front = clip.iter().all(|v| v.w > f64::from(view.near));
                let (mut lo, mut hi) = ([0, 0], [width, height]);
                if in_front {
                    let x = clip.map(|v| (v.x / v.w * 0.5 + 0.5) * w);
                    let y = clip.map(|v| (0.5 - v.y / v.w * 0.5) * h);
                    let first = |v: [f64; 3]| (v.into_iter().fold(f64::MAX, f64::min) - 2.0).max(0.0) as usize;
                    let end = |v: [f64; 3]| (v.into_iter().fold(f64::MIN, f64::max) + 2.0).max(0.0) as usize;
                    (lo, hi) = ([first(x), first(y)], [end(x).min(width), end(y).min(height)]);
                }
                // Pixels from each edge, and depth, are both a plane over the screen.
                let distance = edges.map(|e| e * facing / DVec3::new(2.0 * e.x / w, 2.0 * e.y / h, 0.0).length());
                let depth = (edges[0] * clip[0].z + edges[1] * clip[1].z + edges[2] * clip[2].z) / volume;
                let slope = 2.0 * depth.x.abs() / w + 2.0 * depth.y.abs() / h;
                let corners = clip.map(|v| v.z / v.w);
                let any = if in_front {
                    let lo = corners.into_iter().fold(f64::MAX, f64::min);
                    [lo * 0.999_99, corners.into_iter().fold(0.0, f64::max) * 1.000_01]
                } else {
                    [0.0, 1.0]
                };
                for y in lo[1]..hi[1] {
                    for x in lo[0]..hi[0] {
                        let at = DVec3 { x: (x as f64 + 0.5) * 2.0 / w - 1.0, y: 1.0 - (y as f64 + 0.5) * 2.0 / h, z: 1.0 };
                        let mut nearest = f64::MAX;
                        for edge in &distance {
                            nearest = nearest.min(edge.x * at.x + edge.y * at.y + edge.z);
                            if nearest < -SURE {
                                break;
                            }
                        }
                        if nearest < -SURE {
                            continue;
                        }
                        let mut fragment = Fragment { id: [visible + 1, triangle as u32], depth: any, inside: false };
                        if nearest > SURE {
                            // On the far side of the camera everything is turned round.
                            if volume * facing < 0.0 {
                                continue;
                            }
                            let depth = depth.dot(at);
                            let error = slope * SURE + depth.abs() * 1e-5;
                            if depth - error > 1.0 || depth + error < 0.0 {
                                continue;
                            }
                            fragment.depth = [depth - error, depth + error];
                            fragment.inside = depth + error <= 1.0;
                        }
                        pixels[y * width + x].push(fragment);
                    }
                }
            }
        }
        pixels
    }

    /// Every pixel shows a triangle that can be the nearest there, at the depth it has there. Nearly all
    /// pixels leave no choice.
    fn check(expected: &[Vec<Fragment>], image: &Image, place: &str) {
        let mut decided = 0;
        for (pixel, fragments) in expected.iter().enumerate() {
            // Whatever is behind this is hidden.
            let front = fragments.iter().filter(|f| f.inside).map(|f| f.depth[0]).fold(0.0, f64::max);
            let nearest = || fragments.iter().filter(|f| f.depth[1] >= front);
            let sky = !fragments.iter().any(|f| f.inside);
            let (id, depth) = (image.ids[pixel], f64::from(image.depth[pixel]));
            let right = match id[0] {
                0 => sky && depth == 0.0 && id[1] == 0,
                _ => nearest().any(|f| f.id == id && f.depth[0] <= depth && depth <= f.depth[1]),
            };
            assert!(
                right,
                "{place}: pixel {}, {} shows {id:?} at {depth}, expected one of {:?}{}",
                pixel % image.size[0] as usize,
                pixel / image.size[0] as usize,
                nearest().map(|f| (f.id, f.depth, f.inside)).collect::<Vec<_>>(),
                if sky { " or the sky" } else { "" }
            );
            decided += usize::from(nearest().count() + usize::from(sky) == 1);
        }
        let share = decided as f64 / expected.len() as f64;
        println!("{place}: {} px covered, {:.2}% have one right answer", image.covered(), share * 100.0);
        assert!(share > 0.9, "{place}: the reference decides only {share}");
    }

    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn visibility_ids_match_cpu_raster() {
        Rig::each(module_path!(), "visibility_ids_match_cpu_raster", |mut rig| {
            let turned = Camera { rotation: Quat::from_rotation_y(2.5) * Quat::from_rotation_x(-0.4), ..Default::default() };
            let flat = Camera { projection: Projection3D::Orthographic { height: 9.0 }, ..turned };
            let views = [Camera::default(), turned, flat].map(|camera| View3D { extent: [320, 200], camera, ..Default::default() });
            let mut random = Random(31);
            let mut scene = Scene::crowd(90, 0.2..1.3, &mut random);
            scene.split(0.5, &mut random);
            let expected = views.each_ref().map(|view| rasterise(&scene, &uniform_of(view)));
            let mut loaded = rig.load(&scene);
            for (number, view) in views.iter().enumerate() {
                for path in PATHS {
                    let image = rig.draw(&mut loaded, view, path);
                    assert!(image.covered() > image.ids.len() / 4);
                    check(&expected[number], &image, &format!("{} {path:?}, view {number}", rig.name));
                }
            }
        });
    }

    /// Balls scaled by every combination of signs. What shows is the outside, which the test knows from
    /// the shape and not from the order of the corners.
    #[test]
    #[ignore = "needs a GPU with mesh shaders"]
    fn mirrored_instances_face_outward() {
        Rig::each(module_path!(), "mirrored_instances_face_outward", |mut rig| {
            let mut random = Random(17);
            let mut scene = Scene::new(&[Shape::ball()]);
            for i in 0..24 {
                let sign = |bit: u32| if i >> bit & 1 == 0 { 1.0 } else { -1.0 };
                let scale = Vec3::new(sign(0) * 0.7, sign(1) * 0.4, sign(2) * 0.55);
                let place = Vec3::new((i % 6) as f32 * 1.6 - 4.0, (i / 6) as f32 * 1.6 - 2.4, -5.0);
                scene.add(BIN_OPAQUE, 0, place, random.rotation(), scale);
            }
            scene.split(0.5, &mut random);
            let view = View3D::default();
            for path in PATHS {
                scene.gather(BIN_OPAQUE);
                let mut loaded = rig.load(&scene);
                let image = rig.draw(&mut loaded, &view, path);
                let mut pixels = [0; 24];
                for id in image.ids.iter().filter(|id| id[0] != 0) {
                    let instance = scene.visible[id[0] as usize - 1].instance as usize;
                    pixels[instance] += 1;
                    let rows = scene.instances[instance].world.map(glam::Vec4::from);
                    let to_world = |p: Vec3| Vec3::from(rows.map(|row| row.dot(p.extend(1.0))));
                    let ball = scene.cluster(0);
                    let [a, b, c] = ball.triangle(id[1] as usize).vertices.map(|v| to_world(ball.position(v as usize)));
                    let normal = (b - a).cross(c - a);
                    let outward = normal * normal.dot(a - to_world(Vec3::ZERO)).signum();
                    // The camera is at the origin.
                    assert!(outward.dot(a) < 0.0, "{} {path:?}: instance {instance} shows its inside", rig.name);
                }
                assert!(pixels.iter().all(|p| *p > 2_000), "{} {path:?}: {pixels:?}", rig.name);

                // Of a closed shape the nearest surface is a front, so drawing the backs too changes nothing.
                scene.gather(BIN_MASKED);
                let mut loaded = rig.load(&scene);
                let both_sides = rig.draw(&mut loaded, &view, path);
                assert_eq!(image.difference(&both_sides), 0, "{} {path:?}", rig.name);
            }
        });
    }
}
