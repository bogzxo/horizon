//! The real culling, with the lists and arguments it makes on the GPU, in front of the real raster.

use bytemuck::Zeroable;
use glam::Affine3A;
use horizon_nanite::mesh3d::rig::{Bone, Influence, Joint, Placement, Rig as Skeleton};
use horizon_nanite::mesh3d::{TriMesh, primitives};

use super::rig::Image;
use super::*;
use crate::raster::hardware::rig::{PATHS, Rig as RasterRig, Scene as Lists};
use crate::raster::hardware::{Hardware, draw_offset};

/// What a frame did, by bin.
struct Drawn {
    first: [u32; 2],
    second: [u32; 2],
    image: Image,
    /// What culling left.
    lists: Lists,
    /// The whole cut, as the CPU makes it, and its image.
    whole: Lists,
    expected: Image,
}

impl Drawn {
    fn covered(&self) -> usize {
        self.image.ids.iter().filter(|id| id[0] != 0).count()
    }

    /// Pixels where two surfaces have the very same depth and the other one won.
    fn ties(&self) -> usize {
        // The numbers of visible clusters differ, and what they stand for doesn't.
        let surface = |lists: &Lists, id: [u32; 2]| id[0].checked_sub(1).map(|v| (lists.visible[v as usize], id[1]));
        let pairs = self.image.ids.iter().zip(&self.expected.ids);
        pairs.filter(|(a, b)| surface(&self.lists, **a) != surface(&self.whole, **b)).count()
    }
}

/// The lists as culling has left them on the GPU, in the form in which the raster's own tests fill theirs.
fn culled(rig: &Rig) -> Lists {
    let counters = rig.counters();
    assert_eq!(counters[C_OVERFLOW as usize], 0, "{}", rig.name);
    let mut lists = Lists::default();
    lists.visible = rig.visible();
    for bin in 0..2 {
        let first = bin as u64 * u64::from(VISIBLE_CAP);
        lists.lists[bin] = rig.gpu.read(&rig.scene.raster_list, first, counters[C_RASTER as usize + bin].into());
        lists.first[bin] = counters[C_RASTER_P1 as usize + bin];
    }
    lists
}

/// Culls and draws a frame, and compares it with two images whose lists and arguments the CPU has made: one
/// from the very lists that culling left, and one from the whole cut, with nothing culled.
fn check(rig: &mut Rig, shot: View3D, what: &str) -> Drawn {
    let what = format!("{} {:?}, {what}", rig.name, rig.hardware);
    let uniform = rig.draw(0, shot);
    let drawn = rig.image(0);

    // The lists are whole: each visible cluster is in one place of one bin, and in the right bin.
    let lists = culled(rig);
    let mut entries = lists.lists.concat();
    entries.sort_unstable();
    assert!(entries.iter().copied().eq(0..lists.visible.len() as u32), "{what}: the bins share out the clusters");
    for (bin, list) in lists.lists.iter().enumerate() {
        for entry in list {
            let item = lists.visible[*entry as usize];
            let instance = &rig.world.instances[item.instance as usize];
            let mesh = &rig.meshes[instance.mesh as usize];
            let header = &mesh.mesh.clusters[(item.cluster - mesh.gpu.cluster_base) as usize];
            let masked = header.layout_bits & CLUSTER_MASKED != 0 || instance.flags & INSTANCE_FORCE_MASKED != 0;
            assert_eq!(bin == BIN_MASKED as usize, masked, "{what}: {item:?}");
        }
    }

    // The GPU's arguments are those the raster was tested with.
    let args: GpuFrameArgs = rig.gpu.read(&rig.scene.frame_args, 0, 1)[0];
    assert_eq!(args.draws, lists.frame_args(rig.hardware).draws, "{what}");
    assert_eq!(draw_offset(Occlusion::Second, BIN_MASKED), 112);

    let same = rig.draw_lists(&uniform, &lists);
    if !drawn.is_same(&same) {
        let differ = (0..drawn.ids.len()).filter(|i| (drawn.ids[*i], drawn.depth[*i]) != (same.ids[*i], same.depth[*i]));
        panic!("{what}: {} pixels differ from the same lists filled by the CPU", differ.count());
    }

    // The reference is split between the passes too, at a place that no group of 32 ends at.
    let mut whole = Lists::default();
    (whole.visible, whole.lists) = rig.reference_clusters(&uniform);
    whole.first = whole.lists.each_ref().map(|list| list.len() as u32 * 5 / 11);
    let expected = rig.draw_lists(&uniform, &whole);
    if !drawn.has_depth_of(&expected) {
        let wrong: Vec<_> = (0..drawn.depth.len()).filter(|i| drawn.depth[*i] != expected.depth[*i]).collect();
        let at = &wrong[0];
        let place = [*at as u32 % drawn.size[0], *at as u32 / drawn.size[0]];
        let [is, should] = [&drawn, &expected].map(|i| (f32::from_bits(i.depth[*at]), i.ids[*at]));
        let named = |lists: &Lists, id: [u32; 2]| {
            let item = lists.visible[id[0].checked_sub(1)? as usize];
            let instance = rig.world.instances[item.instance as usize];
            let of = &rig.meshes[instance.mesh as usize];
            let error = of.mesh.clusters[(item.cluster - of.gpu.cluster_base) as usize].self_error;
            let own = lists.visible.iter().filter(|other| other.instance == item.instance).count();
            let (mesh, pose) = (instance.mesh, instance.pose);
            Some(format!("{item:?} of mesh {mesh} with the pose {pose}, error {error}, 1 of {own}"))
        };
        panic!(
            "{what}: {} pixels differ from the whole cut, the first at {place:?} is {is:?} and should be {should:?}: {:?} and not {:?}",
            wrong.len(),
            named(&lists, is.1),
            named(&whole, should.1),
        );
    }
    let second = [0, 1].map(|bin| lists.lists[bin].len() as u32 - lists.first[bin]);
    Drawn { first: lists.first, second, image: drawn, lists, whole, expected }
}

pub(super) fn with_real_raster(raster: &RasterRig, meshes: Vec<horizon_nanite::NaniteMesh>, instances: Vec<GpuInstance>) -> Rig {
    let device = Device { name: raster.name.into(), gpu: raster.gpu.clone() };
    let mut rig = Rig::new(device, meshes.into_iter().map(|mesh| (mesh, EVERYTHING)).collect(), instances);
    rig.real = Some(Hardware::new(&rig.gpu));
    rig
}

/// A walk through the doorway of the rooms while the door and the closet open. Vertex pulling and mesh
/// shaders take turns, so each builds on the other's depth, and in the second round they change places.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn culled_rooms_equal_the_lists_of_the_cpu() {
    RasterRig::each(module_path!(), "culled_rooms_equal_the_lists_of_the_cpu", |raster| {
        for turn in 0..2 {
            let mut rig = with_real_raster(&raster, room_meshes(), rooms(1_500));
            for i in (30..rig.world.instances.len()).step_by(7) {
                rig.world.instances[i].flags |= INSTANCE_FORCE_MASKED;
            }
            let (mut first, mut second, mut covered, mut ties) = ([0; 2], [0; 2], 0, 0);
            for frame in 0..36 {
                rig.hardware = PATHS[(frame + turn) % 2];
                let along = frame as f32 / 35.0;
                let position = Vec3::new(-3.5, 1.7, -3.0).lerp(Vec3::new(2.5, 1.5, -1.8), along);
                let mut shot = view(facing(position, Vec3::new(5.0, 1.2, -4.0 + 6.0 * along)));
                shot.extent = [960, 540];
                shot.cut = frame == 20;
                if frame % 9 == 8 {
                    // From the side, where the reference has no error of its own and asks for the leaves.
                    shot.camera.projection = Projection3D::Orthographic { height: 5.0 };
                    shot.settings.threshold_px = 1e-6;
                }
                if frame == 24 {
                    rig.world.instances[CLOSET_FRONT].world[0][3] += 40.0;
                }
                let drawn = check(&mut rig, shot, &format!("frame {frame}"));
                rig.end_frame();
                for bin in 0..2 {
                    first[bin] += drawn.first[bin];
                    second[bin] += drawn.second[bin];
                }
                covered += drawn.covered();
                ties += drawn.ties();
            }
            let sum = format!("{first:?} clusters in the first pass, {second:?} in the second, {covered} pixels, {ties} ties");
            println!("{}, round {turn}: {sum}", rig.name);
            assert!(first.iter().chain(&second).all(|n| *n > 500), "both bins in both passes: {sum}");
            assert!(ties * 1_000 < covered, "{sum}");
        }
    });
}

/// 480,000 clusters, close to what the lists hold, and a wall before them that goes away.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn culled_crowd_equals_the_lists_of_the_cpu() {
    RasterRig::each(module_path!(), "culled_crowd_equals_the_lists_of_the_cpu", |raster| {
        let mut random = Random(29);
        let mut instances: Vec<_> = (0..60_000u32)
            .map(|i| {
                let depth = 6.0 + (i / 4_096) as f32 * 3.0;
                let across = Vec3::new((i % 64) as f32 / 31.5 - 1.0, (i / 64 % 64) as f32 / 31.5 - 1.0, 0.0);
                let at = across * Vec3::new(1.0, 0.56, 0.0) * depth - Vec3::Z * depth;
                let turn = Quat::from_rotation_y(random.float(-0.5, 0.5));
                let mut made = instance(0, at, turn, Vec3::splat(0.02 * depth));
                made.flags |= if i % 3 == 0 { INSTANCE_FORCE_MASKED } else { 0 };
                made
            })
            .collect();
        instances.push(instance(1, Vec3::new(3.0, 0.0, -5.0), Quat::IDENTITY, Vec3::new(6.0, 20.0, 0.1)));
        let mut rig = with_real_raster(&raster, vec![panel(), cube()], instances);
        let shot = View3D { extent: [1920, 1080], ..view(camera(Vec3::ZERO, 0.0, 0.0)) };
        for path in PATHS {
            rig.hardware = path;
            let wall = rig.world.instances.len() - 1;
            // A still camera remembers the farthest depth of up to two rounds of the jitter. The second time the wall
            // goes away, it has stood there for longer than that.
            let long = 2 * JITTER_FRAMES as usize + 1;
            for (frame, moved) in [0.0, 0.0, 30.0, -30.0, 30.0, -30.0].into_iter().enumerate() {
                if frame == 4 {
                    for _ in 0..long {
                        rig.draw(0, shot.clone());
                        rig.end_frame();
                    }
                }
                rig.world.instances[wall].world[0][3] += moved;
                // Without a cut it would still know what it saw past the wall with the other hardware path.
                let shot = View3D { cut: frame == 0, ..shot.clone() };
                // Compares the picture of this very frame with one that nothing was culled from.
                let drawn = check(&mut rig, shot, &format!("frame {frame}"));
                rig.end_frame();
                println!("{} {path:?}, frame {frame}, wall moved by {moved}: {:?}, {:?}", rig.name, drawn.first, drawn.second);
                if moved > 0.0 {
                    assert!(drawn.second.iter().all(|n| *n > 20_000), "what the wall hid comes in the second pass");
                }
            }
        }
    });
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn culling_that_leaves_nothing_draws_nothing() {
    RasterRig::each(module_path!(), "culling_that_leaves_nothing_draws_nothing", |raster| {
        let mut rig = with_real_raster(&raster, vec![cube()], vec![instance(0, Vec3::Z * -4.0, Quat::IDENTITY, Vec3::ONE)]);
        for path in PATHS {
            rig.hardware = path;
            // Something, behind the camera, not at all, and something again.
            let mut check = |yaw, count: usize| {
                let mut kept = rig.world.instances.clone();
                rig.world.instances.truncate(count);
                let drawn = check(&mut rig, view(camera(Vec3::ZERO, yaw, 0.0)), &format!("yaw {yaw}, {count} instances"));
                std::mem::swap(&mut rig.world.instances, &mut kept);
                drawn.covered()
            };
            assert!(check(0.0, 1) > 0);
            assert_eq!(check(180.0, 1), 0);
            assert_eq!(check(0.0, 0), 0);
            assert!(check(0.0, 1) > 0);
        }
    });
}

/// Things that sway by up to half their size are drawn like those that nothing has culled, though their clusters leave
/// the boxes they were cooked with.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_sways_is_culled_where_it_is() {
    RasterRig::each(module_path!(), "what_sways_is_culled_where_it_is", |raster| {
        let mut meshes = room_meshes();
        let ball = meshes[BALL as usize].clone();
        meshes[BALL as usize] = in_the_wind(ball, 11);
        let mut rig = with_real_raster(&raster, meshes, rooms(1_500));
        rig.adjust = Some(|view| crate::wind::tests::blow(view, f64::from(view.frame) * 0.05));
        for (i, instance) in (0u32..).zip(&mut rig.world.instances) {
            if instance.mesh == BALL {
                instance.flags |= crate::wind::tests::swaying(i * 5, i * 3);
            }
        }
        let mut second = 0;
        for frame in 0..24 {
            rig.hardware = PATHS[frame % 2];
            let along = frame as f32 / 23.0;
            let position = Vec3::new(-3.5, 1.7, -3.0).lerp(Vec3::new(2.5, 1.5, -1.8), along);
            let mut shot = view(facing(position, Vec3::new(5.0, 1.2, -4.0 + 6.0 * along)));
            shot.extent = [960, 540];
            let drawn = check(&mut rig, shot, &format!("frame {frame}"));
            rig.end_frame();
            second += drawn.second.iter().sum::<u32>();
        }
        println!("{}: 24 frames, {second} clusters in the second pass", rig.name);
        assert!(second > 100, "{second}");
    });
}

/// A column 4 m high with four bones in a row, which lie half a metre from its ends and a metre apart.
pub(crate) fn column() -> TriMesh {
    let mut mesh = primitives::sphere(1.0, 96);
    mesh.positions.iter_mut().for_each(|p| p.y *= 2.0);
    horizon_nanite::mesh3d::weld::fill_normals(&mut mesh);
    let influence = |p: &Vec3| {
        let along = (p.y + 1.5).clamp(0.0, 3.0);
        let bone = along.floor().min(2.0);
        Influence::of([(bone as u8, 1.0 - (along - bone)), (bone as u8 + 1, along - bone)]).unwrap()
    };
    mesh.influences = mesh.positions.iter().map(influence).collect();
    let at = |bone: u32| Vec3::Y * if bone == 0 { -1.5 } else { 1.0 };
    let joint = |bone: u32| Joint {
        name: format!("{bone}"),
        parent: bone.checked_sub(1),
        rest: Placement { translation: at(bone), ..Placement::IDENTITY },
    };
    let bone = |bone: u32| Bone {
        joint: bone,
        bind: Affine3A::from_translation(Vec3::Y * (1.5 - bone as f32)),
        low: Vec3::ZERO,
        high: Vec3::ZERO,
    };
    mesh.rig = Some(Arc::new(Skeleton { joints: (0..4).map(joint).collect(), bones: (0..4).map(bone).collect(), ..Default::default() }));
    mesh
}

/// What the bones do to the column when each is turned by so much against the one below it.
pub(crate) fn bent(rig: &Skeleton, turn: Quat, scale: f32) -> Vec<Affine3A> {
    let mut pose = rig.rest();
    pose.iter_mut().for_each(|joint| joint.rotation = turn);
    pose[2].scale = Vec3::splat(scale);
    rig.bones_of(&rig.joints_of(&pose))
}

/// The record of the box and those of the bones, as an instance names them.
pub(crate) fn records(rig: &Skeleton, bones: &[Affine3A], number: u32) -> Vec<GpuInstance> {
    let (low, high) = rig.bounds_of(bones);
    let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5 + 1e-3);
    let stretch = bones.iter().map(|b| Vec3::from(b.matrix3.x_axis).length()).fold(0.0, f32::max);
    let head = GpuInstance {
        world: [middle.extend(half.length()).into(), half.extend(stretch).into(), [0.0; 4]],
        entity: number,
        user: bones.len() as u32 - 1,
        ..Zeroable::zeroed()
    };
    let bone = |bone: &Affine3A| {
        let (m, t) = (bone.matrix3.transpose(), bone.translation);
        let world = [m.x_axis.extend(t.x), m.y_axis.extend(t.y), m.z_axis.extend(t.z)].map(Into::into);
        GpuInstance { world, ..Zeroable::zeroed() }
    };
    std::iter::once(head).chain(bones.iter().map(bone)).collect()
}

/// Things that bend out of the boxes they were cooked with are drawn like those that nothing has culled, while they stand
/// beside and behind others that hide them.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_is_posed_is_culled_where_it_is() {
    RasterRig::each(module_path!(), "what_is_posed_is_culled_where_it_is", |raster| {
        let mut meshes = room_meshes();
        let posed = horizon_nanite::cook(&column(), &Default::default(), &horizon_nanite::SerialJobs).unwrap();
        let bones = posed.rig.clone().unwrap();
        meshes[BALL as usize] = posed;
        let mut instances = rooms(1_500);
        let mut starts = vec![];
        for at in 0..instances.len() {
            if instances[at].mesh == BALL {
                starts.push((instances.len(), at as f32));
                instances[at].pose = instances.len() as u32;
                instances.extend(records(&bones, &bent(&bones, Quat::IDENTITY, 1.0), 0));
            }
        }
        assert!(starts.len() > 20);
        let mut rig = with_real_raster(&raster, meshes, instances);
        let mut second = 0;
        for frame in 0..24u32 {
            rig.hardware = PATHS[frame as usize % 2];
            for (start, own) in &starts {
                let angle = (own + frame as f32 * 0.2).sin();
                let bones = records(&bones, &bent(&bones, Quat::from_rotation_z(angle), 1.0 + angle * 0.3), frame);
                for (place, new) in rig.world.instances[*start..].iter_mut().zip(bones) {
                    *place = GpuInstance { prev_world: place.prev_world, ..new };
                }
            }
            let along = frame as f32 / 23.0;
            let position = Vec3::new(-3.5, 1.7, -3.0).lerp(Vec3::new(2.5, 1.5, -1.8), along);
            let mut shot = view(facing(position, Vec3::new(5.0, 1.2, -4.0 + 6.0 * along)));
            shot.extent = [960, 540];
            let drawn = check(&mut rig, shot, &format!("frame {frame}"));
            rig.end_frame();
            second += drawn.second.iter().sum::<u32>();
        }
        println!("{}: 24 frames, {second} clusters in the second pass", rig.name);
        assert!(second > 100, "{second}");
    });
}

/// In 32 poses and from 1 to 60 m a figure has every cluster that can be seen, and each at the level that where its bones are asks
/// for. Two more stand behind it, so what hides what counts too.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_cluster_of_a_pose_is_lost_or_at_a_wrong_level() {
    use crate::trial::POSE_ROOMS;
    const FIGURES: u32 = 3;
    RasterRig::each(module_path!(), "no_cluster_of_a_pose_is_lost_or_at_a_wrong_level", |raster| {
        let figure = horizon_nanite::cook(&column(), &Default::default(), &horizon_nanite::SerialJobs).unwrap();
        let bones = figure.rig.clone().unwrap();
        let mut random = Random(32);
        let mut drawn = [[0u64; 2]; 3];
        let poses: Vec<Vec<Affine3A>> = (0..32)
            .map(|_| {
                let turn = Quat::from_euler(glam::EulerRot::XYZ, random.float(-0.9, 0.9), random.float(-0.9, 0.9), random.float(-0.9, 0.9));
                bent(&bones, turn, random.float(0.8, 1.3))
            })
            .collect();
        for (mode, sums) in (0u8..).zip(&mut drawn) {
            POSE_ROOMS.set(f32::from(mode));
            let mut instances = vec![];
            for i in 0..FIGURES {
                let place = Vec3::new(i as f32 * 0.4, 0.0, i as f32 * -2.5);
                let size = Vec3::splat(0.45 + 0.05 * i as f32);
                instances.push(instance(0, place, Quat::from_rotation_y(i as f32), size));
            }
            for i in 0..FIGURES as usize {
                instances[i].pose = instances.len() as u32;
                instances.extend(records(&bones, &poses[i], 0));
            }
            let mut rig = with_real_raster(&raster, vec![figure.clone()], instances);
            for (at, pose) in (0u32..).zip(&poses) {
                for i in 0..FIGURES as usize {
                    let start = rig.world.instances[i].pose as usize;
                    let own = if i == 0 { pose } else { &poses[(at as usize + i * 7) % poses.len()] };
                    for (place, new) in rig.world.instances[start..].iter_mut().zip(records(&bones, own, at + 1)) {
                        *place = GpuInstance { prev_world: place.prev_world, ..new };
                    }
                }
                for step in 0..8 {
                    rig.hardware = PATHS[step % 2];
                    let away = 60f32.powf(step as f32 / 7.0);
                    let (sin, cos) = (at as f32 * 0.7).sin_cos();
                    let mut shot = view(facing(Vec3::new(sin * 0.6, 0.3 * cos, 1.0) * away, Vec3::ZERO));
                    shot.extent = [960, 540];
                    let what = format!("mode {mode}, pose {at}, {away:.1} m");
                    // What culling left is part of the cut that the CPU makes, cluster by cluster.
                    let Drawn { lists, whole, .. } = check(&mut rig, shot, &what);
                    let cut: std::collections::HashSet<_> = whole.visible.iter().map(|v| (v.instance, v.cluster)).collect();
                    let visible = lists.visible;
                    let wrong = visible.iter().find(|v| !cut.contains(&(v.instance, v.cluster)));
                    assert!(wrong.is_none(), "{}, {what}: {wrong:?} has a wrong level", rig.name);
                    let triangles = |cluster: u32| u64::from(rig.meshes[0].mesh.clusters[cluster as usize].counts[1]);
                    sums[0] += visible.iter().map(|v| triangles(v.cluster)).sum::<u64>();
                    sums[1] += cut.iter().map(|(_, cluster)| triangles(*cluster)).sum::<u64>();
                    rig.end_frame();
                }
            }
        }
        POSE_ROOMS.set(POSE_ROOMS.usual);
        for (mode, [shown, cut]) in drawn.iter().enumerate() {
            println!("{}: mode {mode}, {shown} triangles drawn of {cut} in the cut", raster.name);
        }
        assert!(drawn[1][0] < drawn[0][0] && drawn[2][0] < drawn[1][0], "{drawn:?}");
    });
}

/// A cluster is left out if clothes cover all zones it lies in, at every level, and all others are drawn as before.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn what_clothes_cover_is_left_out() {
    use horizon_nanite::mesh3d::rig::{BodyRegion, BodyZone, BodyZones, BoneZones};
    RasterRig::each(module_path!(), "what_clothes_cover_is_left_out", |raster| {
        let mut body = column();
        let mut skeleton = Skeleton::clone(body.rig.as_ref().unwrap());
        let zones = [BodyRegion::Thighs, BodyRegion::Buttocks, BodyRegion::Belly, BodyRegion::Chest];
        let whole = |region| BoneZones { zones: vec![BodyZone::new(region, true, 1)], ..Default::default() };
        skeleton.zones = zones.map(whole).to_vec();
        body.rig = Some(Arc::new(skeleton));
        let figure = horizon_nanite::cook(&body, &Default::default(), &horizon_nanite::SerialJobs).unwrap();
        let bones = figure.rig.clone().unwrap();
        let mut posed = records(&bones, &bent(&bones, Quat::from_rotation_z(0.3), 1.0), 0);
        let mut instances = vec![instance(0, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE)];
        instances[0].pose = 1;
        instances.append(&mut posed);
        let mut rig = with_real_raster(&raster, vec![figure], instances);
        let mut counts = [[0; 3]; 5];
        let masks = [
            &[][..],
            &["belly"],
            &["buttocks.2", "belly"],
            &["legs", "buttocks"],
            &["legs", "buttocks", "belly", "chest"],
        ];
        for (covered, views) in masks.into_iter().zip(&mut counts) {
            let covered = covered.iter().fold(BodyZones::NONE, |all, name| all | BodyZones::named(name).unwrap());
            let [low, middle, high] = covered.words();
            rig.world.instances[1].world[2] = [low, middle, 0.0, high];
            for (step, (away, visible)) in [4.0, 12.0, 60.0].into_iter().zip(views).enumerate() {
                rig.hardware = PATHS[step % 2];
                let mut shot = view(facing(Vec3::new(0.0, 0.3, away), Vec3::ZERO));
                shot.extent = [960, 540];
                *visible = check(&mut rig, shot, &format!("{covered:?}, {away} m")).lists.visible.len();
                rig.end_frame();
            }
        }
        let [uncovered, belly, belly_and_buttocks, trousers, fully_covered] = counts;
        let total = |views: [usize; 3]| views.into_iter().sum::<usize>();
        println!("{}: {counts:?} clusters at 4, 12 and 60 m", rig.name);
        assert!(total(belly) < total(uncovered) && total(belly_and_buttocks) < total(belly), "{counts:?}");
        assert!(trousers[0] < uncovered[0], "trousers at 4 m: {counts:?}");
        assert_eq!(fully_covered, [0; 3], "{counts:?}");
    });
}

/// Clothes round the middle of a figure. What they cover is measured and left out, and that makes no hole in any pose, from 1 to 60 m.
///
/// Pixels may change where the body came through the clothes by less than their distance from it, as coarse levels do from afar. A few
/// at the outline may also go, because clothes that are open at the hem and only measured at rest let one look along the gap there.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn no_pixel_shows_that_something_is_left_out_below_clothes() {
    /// Clothes are up to 0.05 away from the body, and what is behind the body is much further.
    const HOLE: f32 = 0.25;
    use horizon_nanite::cover::Cover;
    use horizon_nanite::mesh3d::rig::{BodyRegion, BodyZone, BoneZones};
    RasterRig::each(module_path!(), "no_pixel_shows_that_something_is_left_out_below_clothes", |raster| {
        let mut body = column();
        let mut skeleton = Skeleton::clone(body.rig.as_ref().unwrap());
        let regions = [BodyRegion::Thighs, BodyRegion::Hips, BodyRegion::Belly, BodyRegion::Chest];
        skeleton.zones = regions.map(|region| BoneZones { zones: vec![BodyZone::new(region, true, 0)], ..Default::default() }).to_vec();
        body.rig = Some(Arc::new(skeleton));
        let mut clothes = body.clone();
        clothes.positions.iter_mut().for_each(|p| *p *= Vec3::new(1.05, 1.0, 1.05));
        let is_worn = |face: &[u32; 3]| face.iter().all(|corner| clothes.positions[*corner as usize].y.abs() < 1.45);
        clothes.indices = clothes.indices.iter().filter(|face| is_worn(face)).copied().collect();
        clothes.triangle_slots.truncate(clothes.indices.len());
        let hidden = Cover::of(&[&clothes]).unwrap().zones(&body);
        assert!([BodyRegion::Hips, BodyRegion::Belly].iter().all(|region| hidden.has(BodyZone::new(*region, true, 0))), "{hidden:?}");

        let cooked = [&body, &clothes].map(|mesh| horizon_nanite::cook(mesh, &Default::default(), &horizon_nanite::SerialJobs).unwrap());
        let bones = cooked[0].rig.clone().unwrap();
        let mut instances = vec![instance(0, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE), instance(1, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE)];
        for i in 0..2 {
            instances[i].pose = instances.len() as u32;
            instances.extend(records(&bones, &bent(&bones, Quat::IDENTITY, 1.0), 0));
        }
        let starts = [0, 1].map(|i| instances[i].pose as usize);
        let mut rig = with_real_raster(&raster, cooked.to_vec(), instances);
        // Two frames are compared, so both look through the same place inside each pixel.
        rig.steady = true;
        let mut random = Random(33);
        let (mut drawn, mut all_holes) = ([0u64; 2], 0);
        for pose in 0..32u32 {
            let turn = Quat::from_euler(glam::EulerRot::XYZ, random.float(-0.4, 0.4), random.float(-0.9, 0.9), random.float(-0.4, 0.4));
            let posed = records(&bones, &bent(&bones, turn, random.float(0.9, 1.1)), pose + 1);
            let away = 60f32.powf(pose as f32 / 31.0) + 2.5;
            let (sin, cos) = (pose as f32 * 0.7).sin_cos();
            let mut images = vec![];
            for (is_left_out, sum) in [false, true].into_iter().zip(&mut drawn) {
                for start in starts {
                    rig.world.instances[start..start + posed.len()].copy_from_slice(&posed);
                }
                let [low, middle, high] = if is_left_out { hidden.words() } else { [0.0; 3] };
                rig.world.instances[starts[0]].world[2] = [low, middle, 0.0, high];
                rig.hardware = PATHS[pose as usize % 2];
                let mut shot = view(facing(Vec3::new(sin, 0.6 * cos, cos).normalize() * away, Vec3::ZERO));
                shot.extent = [960, 540];
                // Nothing hides behind what the frame before has drawn, so both are drawn from the same start.
                shot.cut = true;
                let near = shot.camera.near;
                let is = check(&mut rig, shot, &format!("pose {pose}, {away:.1} m, left out: {is_left_out}"));
                *sum += is.lists.visible.iter().filter(|v| v.instance == 0).count() as u64;
                // Depth is reversed and has no far end, so where nothing is, it is infinitely far.
                let distances: Vec<f32> = is.image.depth.iter().map(|depth| near / f32::from_bits(*depth)).collect();
                images.push((is.covered(), distances));
                rig.end_frame();
            }
            let [(covered, whole), (_, without)] = &images[..] else { unreachable!() };
            let holes = whole.iter().zip(without).filter(|(whole, without)| whole.is_finite() && *without - *whole > HOLE).count();
            all_holes += holes;
            // Zero is the goal. The clothes are open at the hem, by up to 0.05, and were measured at rest: traced on the CPU, 13 of 41,884 pieces
            // that are left out and face the camera can be seen past the hem, all at the outline and in 3 of the 32 poses. This goes back to
            // zero when the strip that the finder keeps along a hem grows with how wide it is open.
            assert!(holes <= 2 + covered / 500, "{}: {holes} of {covered} pixels are a hole in pose {pose}, {away:.1} m away", rig.name);
        }
        println!("{}: {all_holes} pixels at the outline are gone in 32 poses", rig.name);
        println!("{}: {} clusters of the body drawn, and {} without what is covered", rig.name, drawn[0], drawn[1]);
        assert!(drawn[1] < drawn[0], "{drawn:?}");
    });
}

/// The shaders read a packed mesh as the one it was made from, to the last bit, with bones and without.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_packed_mesh_looks_the_same() {
    RasterRig::each(module_path!(), "a_packed_mesh_looks_the_same", |raster| {
        let cook = |packed| {
            let options = horizon_nanite::CookOptions { packed, ..Default::default() };
            horizon_nanite::cook(&column(), &options, &horizon_nanite::SerialJobs).unwrap()
        };
        let meshes = vec![cook(false), cook(true)];
        assert!(meshes[1].clusters.iter().any(|c| c.layout_bits >> PLACE_SHIFT != 0), "it has packed clusters");
        let bones = meshes[0].rig.clone().unwrap();
        let mut instances = vec![instance(0, Vec3::new(0.0, 0.0, -7.0), Quat::from_rotation_y(0.4), Vec3::ONE)];
        instances.extend(records(&bones, &bent(&bones, Quat::from_rotation_z(0.35), 1.2), 1));
        let mut rig = with_real_raster(&raster, meshes, instances);
        rig.steady = true;
        for (path, pose, threshold_px) in PATHS.into_iter().flat_map(|path| [(path, 0, 1e-6), (path, 1, 1e-6), (path, 1, 4.0)]) {
            rig.hardware = path;
            let mut look = |mesh: u32| {
                (rig.world.instances[0].mesh, rig.world.instances[0].pose) = (mesh, pose);
                let mut shot = View3D { extent: [1280, 720], cut: true, ..view(camera(Vec3::ZERO, 0.0, 0.0)) };
                shot.settings.threshold_px = threshold_px;
                rig.draw(0, shot);
                rig.image(0)
            };
            let (plain, packed) = (look(0), look(1));
            let seen = plain.depth.iter().filter(|depth| **depth != 0).count();
            assert!(seen > 20_000, "only {seen} pixels show it");
            let wrong = plain.depth.iter().zip(&packed.depth).filter(|(a, b)| a != b).count();
            assert_eq!(wrong, 0, "{} {path:?}, pose {pose}, {threshold_px} px", rig.name);
        }
    });
}

/// The card puts every vertex where the rig says: the column bent by its bones looks like one that was made bent.
#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_pose_looks_like_a_mesh_made_in_it() {
    RasterRig::each(module_path!(), "a_pose_looks_like_a_mesh_made_in_it", |raster| {
        let still = column();
        let rig = still.rig.clone().unwrap();
        let places = bent(&rig, Quat::from_rotation_z(0.35) * Quat::from_rotation_y(0.2), 1.2);
        let mut made = TriMesh { influences: vec![], rig: None, ..still.clone() };
        for (point, influence) in made.positions.iter_mut().zip(&still.influences) {
            let parts = influence.bones.iter().zip(influence.weights);
            *point = parts.map(|(b, w)| places[*b as usize].transform_point3(*point) * (f32::from(w) / 255.0)).sum();
        }
        let cook = |mesh| horizon_nanite::cook(mesh, &Default::default(), &horizon_nanite::SerialJobs).unwrap();
        let meshes = vec![cook(&still), cook(&made)];
        let bones = meshes[0].rig.clone().unwrap();
        let mut first = instance(0, Vec3::new(0.0, 0.0, -7.0), Quat::from_rotation_y(0.4), Vec3::ONE);
        first.pose = 1;
        let mut instances = vec![first];
        instances.extend(records(&bones, &places, 1));
        let mut rig = with_real_raster(&raster, meshes, instances);
        rig.steady = true;
        for path in PATHS {
            rig.hardware = path;
            // All of the finest triangles, which are the same in both.
            let mut look = |mesh: u32, pose: u32| {
                (rig.world.instances[0].mesh, rig.world.instances[0].pose) = (mesh, pose);
                let mut shot = View3D { extent: [1280, 720], cut: true, ..view(camera(Vec3::ZERO, 0.0, 0.0)) };
                shot.settings.threshold_px = 1e-6;
                rig.draw(0, shot);
                rig.image(0)
            };
            let (posed, made) = (look(0, 1), look(1, 0));
            // Reversed depth: near / distance. The grids of the two meshes round by a fraction of a millimetre.
            let far = |a: f32, b: f32| (a > 0.0) != (b > 0.0) || (a - b).abs() > a.max(b) * 5e-4;
            let depths = posed.depth.iter().zip(&made.depth).map(|(a, b)| (f32::from_bits(*a), f32::from_bits(*b)));
            let wrong = depths.filter(|(a, b)| far(*a, *b)).count();
            let covered = made.depth.iter().filter(|depth| **depth != 0).count();
            println!("{} {path:?}: {wrong} of {covered} px differ", rig.name);
            assert!(covered > 40_000);
            // Pixels at the edges may fall to either side.
            assert!(wrong < covered / 200, "{} {path:?}: {wrong} px", rig.name);
        }
    });
}
