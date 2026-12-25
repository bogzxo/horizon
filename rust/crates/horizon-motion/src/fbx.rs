//! `.fbx`, by the library ufbx. Only the skeleton and the clips are read, no meshes and nothing that the file names outside
//! of itself.
//!
//! The library is C, and its files come from anywhere. It is made for that and is tested with broken ones all the time. It
//! gets as much memory as a real file needs and no more.

use std::collections::HashMap;

use glam::{Affine3A, Mat3A, Quat, Vec3, Vec3A};
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Rig, Track};

use crate::{MOST_CLIPS, MOST_JOINTS, Motion, Room, at_rest, same_side, seconds_of};

const MOST_MEMORY: usize = 1 << 30;
const DEEPEST: u32 = 512;

fn vec3(v: ufbx::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

fn quat(q: ufbx::Quat) -> Quat {
    let q = Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32);
    if q.is_finite() && q.length_squared() > 1.0e-12 { q.normalize() } else { Quat::IDENTITY }
}

fn affine(m: &ufbx::Matrix) -> Affine3A {
    let column = |x: f64, y: f64, z: f64| Vec3A::new(x as f32, y as f32, z as f32);
    let turn = Mat3A::from_cols(column(m.m00, m.m10, m.m20), column(m.m01, m.m11, m.m21), column(m.m02, m.m12, m.m22));
    Affine3A { matrix3: turn, translation: column(m.m03, m.m13, m.m23) }
}

/// What went wrong, in the words of the library. Its longer text can end within a letter, and asking for it would panic.
fn said(error: &ufbx::Error) -> String {
    let text: &str = &error.description;
    if text.is_empty() { "it is damaged".into() } else { format!("it can't be read as .fbx: {text}") }
}

fn limits() -> ufbx::AllocatorOpts {
    ufbx::AllocatorOpts { memory_limit: MOST_MEMORY, ..Default::default() }
}

pub fn read(bytes: &[u8]) -> Result<Motion, String> {
    let options = ufbx::LoadOpts {
        temp_allocator: limits(),
        result_allocator: limits(),
        // Or it would also take an .obj with the wrong name.
        file_format: ufbx::FileFormat::Fbx,
        ignore_geometry: true,
        ignore_embedded: true,
        load_external_files: false,
        node_depth_limit: DEEPEST,
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        // Lengths are in metres everywhere then, and no joint is scaled by a hundred.
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        // Joints that take over the size of their parent in ways that only this format has.
        inherit_mode_handling: ufbx::InheritModeHandling::Compensate,
        ..Default::default()
    };
    let scene = ufbx::load_memory(bytes, options).map_err(|error| said(&error))?;
    if scene.nodes.len() > MOST_JOINTS {
        return Err(format!("it has {} joints, and {MOST_JOINTS} are the most", scene.nodes.len()));
    }
    let mut joints: Vec<Joint> = Vec::with_capacity(scene.nodes.len());
    for (at, node) in (&scene.nodes).into_iter().enumerate() {
        let parent = node.parent.as_ref().map(|parent| parent.element.typed_id);
        if parent.is_some_and(|parent| parent as usize >= at) {
            return Err("its joints are not in order".into());
        }
        let name: &str = &node.element.name;
        // A name in front of a colon only says from which file a joint was taken.
        let name = name.rsplit(':').next().unwrap_or(name);
        let rest = &node.local_transform;
        let rest = Placement { translation: vec3(rest.translation), rotation: quat(rest.rotation), scale: vec3(rest.scale) };
        joints.push(Joint { name: if name.is_empty() { format!("Joint {at}") } else { name.into() }, parent, rest });
    }
    if joints.iter().any(|joint| !joint.rest.matrix().is_finite()) {
        return Err("a joint has a place that is not finite".into());
    }
    let stance = by_pose(&scene, &joints);
    let (mut clips, mut warnings, mut room) = (vec![], vec![], Room::new());
    for stack in (&scene.anim_stacks).into_iter().take(MOST_CLIPS) {
        let name: &str = &stack.element.name;
        let options = ufbx::BakeOpts {
            temp_allocator: limits(),
            result_allocator: limits(),
            trim_start_time: true,
            ..Default::default()
        };
        let baked = ufbx::bake_anim(&scene, &stack.anim, options).map_err(|error| format!("the clip {name}: {}", said(&error)))?;
        let mut tracks = vec![];
        for node in &baked.nodes {
            if node.typed_id as usize >= joints.len() {
                continue;
            }
            room.take(node.translation_keys.len() + node.rotation_keys.len() + node.scale_keys.len())?;
            let rest = &joints[node.typed_id as usize].rest;
            let moved = keys(node.translation_keys.iter().map(|key| (key.time, vec3(key.value))));
            let sized = keys(node.scale_keys.iter().map(|key| (key.time, vec3(key.value))));
            let mut turned = keys(node.rotation_keys.iter().map(|key| (key.time, quat(key.value))));
            same_side(&mut turned.values);
            // What never leaves its place needs no keys.
            if moved.values.iter().any(|at| at.distance_squared(rest.translation) > 1.0e-12) {
                tracks.push((node.typed_id, Track::Translation(moved)));
            }
            if turned.values.iter().any(|turn| turn.angle_between(rest.rotation) > 1.0e-5) {
                tracks.push((node.typed_id, Track::Rotation(turned)));
            }
            if sized.values.iter().any(|size| size.distance_squared(rest.scale) > 1.0e-10) {
                tracks.push((node.typed_id, Track::Scale(sized)));
            }
        }
        // Many files have an empty one from the program that wrote them.
        if tracks.is_empty() {
            warnings.push(format!("The clip {name} moves nothing and is left out."));
            continue;
        }
        clips.push(Clip { name: name.into(), seconds: seconds_of(&tracks), tracks });
    }
    let has_mesh = !scene.meshes.is_empty();
    Ok(Motion { rig: Rig { joints, bones: vec![], clips, beside: Default::default() }, stance, has_mesh, warnings })
}

/// Keys whose times rise, without those that are not finite.
fn keys<T: Copy + Finite>(all: impl Iterator<Item = (f64, T)>) -> Keys<T> {
    let mut keys = Keys { between: Between::Linear, times: vec![], values: vec![] };
    for (time, value) in all {
        let time = time as f32;
        if time.is_finite() && time >= 0.0 && value.finite() && keys.times.last().is_none_or(|last| *last < time) {
            keys.times.push(time);
            keys.values.push(value);
        }
    }
    keys
}

trait Finite {
    fn finite(&self) -> bool;
}
impl Finite for Vec3 {
    fn finite(&self) -> bool {
        self.is_finite()
    }
}
impl Finite for Quat {
    fn finite(&self) -> bool {
        self.is_finite()
    }
}

/// How the figure stood when its skin was put on it, if the file says so. Joints that it doesn't name hang on the others as
/// they do at rest.
fn by_pose(scene: &ufbx::Scene, joints: &[Joint]) -> Vec<Affine3A> {
    let mut bound: HashMap<u32, Affine3A> = HashMap::new();
    for pose in (&scene.poses).into_iter().filter(|pose| pose.is_bind_pose) {
        for bone in &pose.bone_poses {
            let place = affine(&bone.bone_to_world);
            if place.is_finite() && place.matrix3.determinant().abs() > 1.0e-12 {
                bound.entry(bone.bone_node.element.typed_id).or_insert(place);
            }
        }
    }
    if bound.is_empty() {
        return at_rest(joints);
    }
    let mut stance: Vec<Affine3A> = Vec::with_capacity(joints.len());
    for (at, joint) in joints.iter().enumerate() {
        let above = joint.parent.map_or(Affine3A::IDENTITY, |parent| stance[parent as usize]);
        stance.push(bound.get(&(at as u32)).copied().unwrap_or(above * joint.rest.matrix()));
    }
    stance
}
