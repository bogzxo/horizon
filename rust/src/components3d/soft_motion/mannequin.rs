//! Gray mannequins for the tests and for films: a smooth surface round the bones of a figure, as a tailor has one. Eight bodies,
//! four builds of a man and of a woman, with the girths of adults from ANSUR II.

use fast_surface_nets::ndshape::{RuntimeShape, Shape as _};
use fast_surface_nets::{SurfaceNetsBuffer, surface_nets};
use glam::{UVec3, Vec2, Vec3};
use horizon_motion::{Role, Side};

use crate::components3d::Anatomy;
use crate::render3d::nanite::mesh3d::rig::{Influence, Rig};
use crate::render3d::nanite::mesh3d::{MaterialSlot, TriMesh};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    Slim,
    Muscular,
    Heavy,
    Older,
}

pub const BUILDS: [Build; 4] = [Build::Slim, Build::Muscular, Build::Heavy, Build::Older];

/// Half of the width and half of the depth, or the radius, for somebody who is 1 high.
#[derive(Clone, Copy, Debug)]
struct Girths {
    ribs: Vec2,
    waist: Vec2,
    hips: Vec2,
    neck: f32,
    arm: f32,
    forearm: f32,
    thigh: f32,
    calf: f32,
    chest: f32,
    belly: f32,
}

fn girths(is_woman: bool, build: Build) -> Girths {
    let tall = if is_woman { 1.629 } else { 1.756 };
    let of = |[ribs, waist, hips]: [[f32; 2]; 3], [neck, arm, forearm, thigh, calf, chest, belly]: [f32; 7]| Girths {
        ribs: Vec2::from(ribs) / tall,
        waist: Vec2::from(waist) / tall,
        hips: Vec2::from(hips) / tall,
        neck: neck / tall,
        arm: arm / tall,
        forearm: forearm / tall,
        thigh: thigh / tall,
        calf: calf / tall,
        chest: chest / tall,
        belly: belly / tall,
    };
    let mut own = if is_woman {
        of([[0.145, 0.105], [0.135, 0.105], [0.175, 0.125]], [0.052, 0.045, 0.036, 0.083, 0.055, 0.035, 0.008])
    } else {
        of([[0.175, 0.125], [0.158, 0.120], [0.170, 0.125]], [0.062, 0.052, 0.043, 0.085, 0.058, 0.010, 0.010])
    };
    let [trunk, waist, limbs, chest, belly] = match build {
        Build::Slim => [0.9, 0.86, 0.87, 0.7, 0.2],
        Build::Muscular => [1.08, 0.92, 1.12, 0.9, 0.2],
        Build::Heavy => [1.18, 1.32, 1.2, 1.4, 6.0],
        Build::Older => [0.98, 1.1, 0.94, 1.0, 2.5],
    };
    (own.ribs, own.hips, own.waist) = (own.ribs * trunk, own.hips * (1.0 + (trunk - 1.0) * 0.8), own.waist * waist);
    for limb in [&mut own.arm, &mut own.forearm, &mut own.thigh, &mut own.calf] {
        *limb *= limbs;
    }
    (own.chest, own.belly) = (own.chest * chest, own.belly * belly);
    own
}

enum Form {
    /// A line that is thicker at one end than at the other.
    Cone([Vec3; 2], [f32; 2]),
    /// The middle and half of each side, along the axes of the model.
    Ball(Vec3, Vec3),
}

impl Form {
    /// About how far it is to its surface.
    fn far(&self, at: Vec3) -> f32 {
        match self {
            Self::Cone([from, to], [a, b]) => {
                let way = *to - *from;
                let share = ((at - *from).dot(way) / way.length_squared().max(1.0e-9)).clamp(0.0, 1.0);
                at.distance(*from + way * share) - (a + (b - a) * share)
            }
            Self::Ball(middle, half) => {
                let away = at - *middle;
                let (one, two) = ((away / *half).length(), (away / (*half * *half)).length());
                if two > 1.0e-6 { one * (one - 1.0) / two } else { -half.min_element() }
            }
        }
    }
}

struct Body {
    /// Each with the bone that it goes with.
    forms: Vec<(Role, Form)>,
    tall: f32,
}

impl Body {
    /// The forms on the bones of a figure at rest.
    fn of(rig: &Rig, anatomy: &Anatomy, own: Girths) -> Self {
        let rest = rig.joints_of(&rig.rest());
        let known = |role: Role| anatomy.joint(role).map(|joint| Vec3::from(rest[joint].translation));
        let at = |role: Role| known(role).unwrap();
        let (front, left) = (anatomy.front, anatomy.left());
        let [hips, head] = [at(Role::Hips), at(Role::Head)];
        let foot = at(Role::Foot(Side::Left));
        // The head of a grown-up is an eighth of all of them, and begins above the neck.
        let tall = (head.y - foot.y) / 0.835;
        let spine: Vec<Role> = (0..8).map(Role::Spine).take_while(|role| known(*role).is_some()).collect();
        let (low, top) = (*spine.first().unwrap(), *spine.last().unwrap());
        let shoulder = (at(Role::UpperArm(Side::Left)) + at(Role::UpperArm(Side::Right))) * 0.5;
        let middle = |height: f32, ahead: f32| (hips + (shoulder - hips) * ((height - hips.y) / (shoulder.y - hips.y))).with_y(height) + front * ahead * tall;
        let half = |girth: Vec2, high: f32| (left.abs() * girth.x + front.abs() * girth.y + Vec3::Y * high) * tall;
        let up = |share: f32| hips.y + (shoulder.y - hips.y) * share;
        let neck = known(Role::Neck(0)).unwrap_or(head - Vec3::Y * 0.05 * tall);
        let mut forms = vec![
            (Role::Hips, Form::Ball(middle(up(-0.02), 0.0), half(own.hips, 0.075))),
            (low, Form::Ball(middle(up(0.32), 0.0), half(own.waist, 0.1))),
            (top, Form::Ball(middle(up(0.7), 0.0), half(own.ribs, 0.125))),
            (top, Form::Ball(middle(up(0.95), -0.004), half(own.ribs * Vec2::new(0.8, 0.62), 0.04))),
            (Role::Neck(0), Form::Cone([neck - Vec3::Y * 0.01 * tall, head + Vec3::Y * 0.015 * tall], [own.neck * 1.1 * tall, own.neck * tall])),
            (Role::Head, Form::Ball(head + (Vec3::Y * 0.072 + front * 0.008) * tall, half(Vec2::new(0.044, 0.055), 0.068))),
            (Role::Head, Form::Ball(head + (Vec3::Y * 0.03 + front * 0.03) * tall, half(Vec2::new(0.03, 0.03), 0.03))),
        ];
        if known(Role::Neck(0)).is_none() {
            forms[4].0 = Role::Head;
        }
        if own.belly > 0.004 {
            let belly = Vec2::new(own.waist.x * 0.85, own.belly + own.waist.y * 0.5);
            forms.push((low, Form::Ball(middle(up(0.22), own.waist.y * 0.55), half(belly, 0.085))));
        }
        for side in [Side::Left, Side::Right] {
            let aside = if side == Side::Left { left } else { -left };
            let chest = middle(up(0.66), own.ribs.y * 0.62) + aside * own.ribs.x * 0.5 * tall;
            let fuller = own.chest + own.ribs.y * 0.35;
            forms.push((top, Form::Ball(chest, half(Vec2::new(own.ribs.x * 0.46, fuller), 0.04 + own.chest * 0.5))));
            let [thigh, knee, foot] = [Role::UpperLeg(side), Role::LowerLeg(side), Role::Foot(side)].map(at);
            let [arm, elbow, hand] = [Role::UpperArm(side), Role::LowerArm(side), Role::Hand(side)].map(at);
            let cone = |from: Vec3, to: Vec3, a: f32, b: f32| Form::Cone([from, to], [a * tall, b * tall]);
            let seat = thigh.with_y(thigh.y - 0.005 * tall) - front * own.hips.y * 0.5 * tall;
            forms.push((Role::Hips, Form::Ball(seat, half(Vec2::new(own.hips.x * 0.48, own.hips.y * 0.62), 0.05))));
            forms.push((Role::UpperLeg(side), cone(thigh - Vec3::Y * 0.02 * tall, knee, own.thigh, own.calf * 0.92)));
            forms.push((Role::LowerLeg(side), cone(knee, foot, own.calf * 0.85, own.calf * 0.58)));
            let calf = knee.lerp(foot, 0.3) - front * own.calf * 0.3 * tall;
            forms.push((Role::LowerLeg(side), Form::Ball(calf, half(Vec2::new(own.calf * 0.9, own.calf * 0.85), 0.07))));
            let sole = foot.with_y(foot.y - 0.018 * tall);
            forms.push((Role::Foot(side), cone(sole - front * 0.02 * tall, sole + front * 0.085 * tall, 0.024, 0.016)));
            forms.push((Role::UpperArm(side), cone(arm, elbow, own.arm * 1.1, own.arm * 0.8)));
            forms.push((Role::LowerArm(side), cone(elbow, hand, own.forearm * 1.05, own.forearm * 0.68)));
            let way = (hand - elbow).normalize();
            forms.push((Role::Hand(side), cone(hand + way * 0.01 * tall, hand + way * 0.07 * tall, 0.018, 0.013)));
            if let Some(collar) = known(Role::Clavicle(side)) {
                forms.push((Role::Clavicle(side), cone(collar.lerp(arm, 0.4), arm, own.arm * 0.9, own.arm)));
            }
        }
        Self { forms, tall }
    }

    /// About how far it is to the skin. All forms flow into each other.
    fn far(&self, at: Vec3) -> f32 {
        let soft = 0.018 * self.tall;
        self.forms.iter().map(|(_, form)| form.far(at)).fold(f32::MAX, |all, far| {
            let share = (0.5 + 0.5 * (far - all) / soft).clamp(0.0, 1.0);
            if all == f32::MAX { far } else { far + (all - far) * share - soft * share * (1.0 - share) }
        })
    }

    /// The three bones that are nearest to a place, by how near they are.
    fn influence(&self, bones: &[(Role, u8)], at: Vec3) -> Influence {
        let near = |role: Role| self.forms.iter().filter(|(own, _)| *own == role).map(|(_, form)| form.far(at)).fold(f32::MAX, f32::min);
        let mut all: Vec<(u8, f32)> = bones.iter().map(|(role, bone)| (*bone, near(*role))).filter(|(_, far)| *far < f32::MAX).collect();
        all.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let nearest = all[0].1;
        Influence::of(all.into_iter().take(3).map(|(bone, far)| (bone, (-(far - nearest) / (0.012 * self.tall)).exp()))).unwrap()
    }
}

/// What a mannequin has on: how far it is from the skin in metres, for somebody of usual size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wears {
    Nothing,
    /// From the neck to the ankles.
    Clothes(f32),
}

/// A mannequin on the bones of a figure, with `cell` metres between its vertices. The clips and the joints stay as they are.
pub fn mannequin(rig: &Rig, is_woman: bool, build: Build, wears: Wears, cell: f32) -> TriMesh {
    let anatomy = Anatomy::of(rig);
    let body = Body::of(rig, &anatomy, girths(is_woman, build));
    let rest = rig.joints_of(&rig.rest());
    let place = |role: Role| anatomy.joint(role).map(|joint| Vec3::from(rest[joint].translation));
    let mut roles: Vec<Role> = body.forms.iter().map(|(role, _)| *role).collect();
    roles.sort_unstable();
    roles.dedup();
    let bone_of = |role: &Role| Some((*role, rig.bones.iter().position(|bone| Some(bone.joint as usize) == anatomy.joint(*role))? as u8));
    let bones: Vec<(Role, u8)> = roles.iter().filter_map(bone_of).collect();
    let mut mesh = TriMesh { slots: vec![MaterialSlot::opaque("skin")], ..Default::default() };
    layer(&mut mesh, &body, &bones, cell, 0, |at| body.far(at));
    if let Wears::Clothes(away) = wears {
        mesh.slots.push(MaterialSlot::opaque("clothes"));
        let away = away * body.tall / 1.7;
        let hands = [Side::Left, Side::Right].map(|side| (place(Role::Hand(side)).unwrap(), place(Role::LowerArm(side)).unwrap()));
        let (neck, foot) = (place(Role::Head).unwrap().y - 0.02 * body.tall, place(Role::Foot(Side::Left)).unwrap().y);
        layer(&mut mesh, &body, &bones, cell, 1, |at| {
            // Cut off at the wrists, at the neck and at the ankles.
            let past = hands.iter().map(|(hand, elbow)| (at - *hand).dot((*hand - *elbow).normalize())).fold(f32::MIN, f32::max);
            (body.far(at) - away).max(past).max(at.y - neck).max(foot - at.y)
        });
    }
    let mut own = rig.clone();
    for bone in &mut own.bones {
        (bone.low, bone.high) = (Vec3::MAX, Vec3::MIN);
    }
    for (at, influence) in mesh.positions.iter().zip(&mesh.influences) {
        for (bone, _) in influence.bones.iter().zip(influence.weights).filter(|(_, weight)| *weight > 0) {
            let bone = &mut own.bones[usize::from(*bone)];
            (bone.low, bone.high) = (bone.low.min(*at), bone.high.max(*at));
        }
    }
    mesh.rig = Some(own.into());
    mesh
}

/// Adds the surface where `far` is nothing.
fn layer(mesh: &mut TriMesh, body: &Body, bones: &[(Role, u8)], cell: f32, slot: u8, far: impl Fn(Vec3) -> f32) {
    let room = body.forms.iter().fold([Vec3::MAX, Vec3::MIN], |[low, high], (_, form)| {
        let (from, to) = match form {
            Form::Cone([from, to], [a, b]) => (from.min(*to) - a.max(*b), from.max(*to) + a.max(*b)),
            Form::Ball(middle, half) => (*middle - *half, *middle + *half),
        };
        [low.min(from), high.max(to)]
    });
    let low = room[0] - 0.06 * body.tall;
    let size: UVec3 = ((room[1] + 0.06 * body.tall - low) / cell).ceil().as_uvec3() + 2;
    let shape = RuntimeShape::<u32, 3>::new(size.into());
    let fields: Vec<f32> = (0..shape.size()).map(|at| far(low + Vec3::from(shape.delinearize(at).map(|cells| cells as f32)) * cell) / cell).collect();
    let mut buffer = SurfaceNetsBuffer::default();
    surface_nets(&fields, &shape, [0; 3], (size - 1).into(), &mut buffer);
    let first = mesh.positions.len() as u32;
    for (at, normal) in buffer.positions.iter().zip(&buffer.normals) {
        let at = low + Vec3::from(*at) * cell;
        mesh.positions.push(at);
        mesh.normals.push(Vec3::from(*normal).normalize_or(Vec3::Y));
        mesh.uvs.push(Vec2::new(at.x, at.y));
        mesh.influences.push(body.influence(bones, at));
    }
    let corners = buffer.indices.chunks_exact(3).map(|corners| [corners[0] + first, corners[1] + first, corners[2] + first]);
    mesh.indices.extend(corners);
    mesh.triangle_slots.resize(mesh.indices.len(), slot);
}

/// How much is inside a closed surface.
pub fn volume(places: &[Vec3], triangles: &[[u32; 3]]) -> f64 {
    let six = |[a, b, c]: &[u32; 3]| {
        let [a, b, c] = [a, b, c].map(|corner| places[*corner as usize].as_dvec3());
        a.dot(b.cross(c))
    };
    (triangles.iter().map(six).sum::<f64>() / 6.0).abs()
}

/// A file of a model with a mannequin in place of its mesh. Its skeleton and its clips stay. The bytes are those of a GLB file.
pub fn in_place_of(glb: &[u8], mesh: &TriMesh, colors: &[[f32; 3]]) -> Vec<u8> {
    use serde_json::{Value, json};
    let word = |at: usize| u32::from_le_bytes(glb[at..at + 4].try_into().unwrap()) as usize;
    let text = &glb[20..20 + word(12)];
    let mut file: Value = serde_json::from_slice(text).unwrap();
    let begins = 20 + word(12);
    let mut data = glb[begins + 8..begins + 8 + word(begins)].to_vec();
    let rig = mesh.rig.as_ref().unwrap();
    let rest = rig.joints_of(&rig.rest());
    // Bones that hang on the same joint are one in a file.
    let mut joints: Vec<u32> = rig.bones.iter().map(|bone| bone.joint).collect();
    joints.sort_unstable();
    joints.dedup();
    let number = |bone: u8| joints.binary_search(&rig.bones[usize::from(bone)].joint).unwrap() as u8;
    let mut add = |bytes: Vec<u8>, kind: &str, component: u32, count: usize, room: Option<(Vec3, Vec3)>| -> usize {
        data.resize(data.len().next_multiple_of(4), 0);
        let view = json!({ "buffer": 0, "byteOffset": data.len(), "byteLength": bytes.len() });
        data.extend(bytes);
        let views = file["bufferViews"].as_array_mut().unwrap();
        views.push(view);
        let mut accessor = json!({ "bufferView": views.len() - 1, "componentType": component, "count": count, "type": kind });
        if let Some((low, high)) = room {
            (accessor["min"], accessor["max"]) = (json!(low.to_array()), json!(high.to_array()));
        }
        let accessors = file["accessors"].as_array_mut().unwrap();
        accessors.push(accessor);
        accessors.len() - 1
    };
    let count = mesh.positions.len();
    let position = add(bytemuck::cast_slice(&mesh.positions).to_vec(), "VEC3", 5126, count, mesh.bounds());
    let normal = add(bytemuck::cast_slice(&mesh.normals).to_vec(), "VEC3", 5126, count, None);
    let uv = add(bytemuck::cast_slice(&mesh.uvs).to_vec(), "VEC2", 5126, count, None);
    let named = mesh.influences.iter().flat_map(|own| [0, 1, 2, 3].map(|at| if own.weights[at] > 0 { number(own.bones[at]) } else { 0 }));
    let bones = add(named.collect(), "VEC4", 5121, count, None);
    let bytes: Vec<u8> = mesh.influences.iter().flat_map(|own| own.weights).collect();
    let weights = add(bytes, "VEC4", 5121, count, None);
    let binds: Vec<f32> = joints.iter().flat_map(|joint| glam::Mat4::from(rest[*joint as usize].inverse()).to_cols_array()).collect();
    let binds = add(bytemuck::cast_slice(&binds).to_vec(), "MAT4", 5126, joints.len(), None);
    let mut primitives = vec![];
    for slot in 0..mesh.slots.len() {
        let own = mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, own)| usize::from(**own) == slot);
        let corners: Vec<u32> = own.flat_map(|(corners, _)| *corners).collect();
        let indices = add(bytemuck::cast_slice(&corners).to_vec(), "SCALAR", 5125, corners.len(), None);
        let attributes = json!({ "POSITION": position, "NORMAL": normal, "TEXCOORD_0": uv, "JOINTS_0": bones, "WEIGHTS_0": weights });
        primitives.push(json!({ "attributes": attributes, "indices": indices, "material": slot }));
    }
    let gets_normal = file["accessors"][weights].as_object_mut().unwrap();
    gets_normal.insert("normalized".into(), json!(true));
    let material = |(slot, color): (&MaterialSlot, &[f32; 3])| {
        let color = [color[0], color[1], color[2], 1.0];
        json!({ "name": slot.name, "pbrMetallicRoughness": { "baseColorFactor": color, "metallicFactor": 0.0, "roughnessFactor": 0.75 } })
    };
    file["materials"] = mesh.slots.iter().zip(colors).map(material).collect();
    file["meshes"] = json!([{ "name": "Mannequin", "primitives": primitives }]);
    // The importer goes from the tops down, one level after another, and the file has an order of its own.
    let below = |node: usize| -> Vec<usize> {
        let below = file["nodes"][node]["children"].as_array();
        below.into_iter().flatten().filter_map(|child| child.as_u64()).map(|child| child as usize).collect()
    };
    let count = file["nodes"].as_array().unwrap().len();
    let held: std::collections::BTreeSet<usize> = (0..count).flat_map(below).collect();
    let mut order: Vec<usize> = (0..count).filter(|node| !held.contains(node)).collect();
    let mut at = 0;
    while at < order.len() {
        order.extend(below(order[at]));
        at += 1;
    }
    let joints: Vec<usize> = joints.iter().map(|joint| order[*joint as usize]).collect();
    file["skins"] = json!([{ "joints": joints, "inverseBindMatrices": binds }]);
    let mut is_first = true;
    for node in file["nodes"].as_array_mut().unwrap().iter_mut().filter_map(Value::as_object_mut) {
        if node.contains_key("mesh") {
            node.remove("mesh");
            node.remove("skin");
            if std::mem::take(&mut is_first) {
                (node.insert("mesh".into(), json!(0)), node.insert("skin".into(), json!(0)));
            }
        }
    }
    for part in ["images", "textures", "samplers", "extensionsUsed", "extensionsRequired", "extensions"] {
        file.as_object_mut().unwrap().remove(part);
    }
    data.resize(data.len().next_multiple_of(4), 0);
    file["buffers"] = json!([{ "byteLength": data.len() }]);
    let mut text = serde_json::to_vec(&file).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let all = 12 + 8 + text.len() + 8 + data.len();
    let mut out = b"glTF".to_vec();
    out.extend([2u32, all as u32, text.len() as u32].iter().flat_map(|word| word.to_le_bytes()));
    out.extend(b"JSON");
    out.extend(text);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(data);
    out
}
