use std::sync::Arc;

use glam::Affine3A;
use horizon_motion::{MappedBy, MappingState, Role, Side};

use super::*;
use crate::assets3d::AssetPath;
use crate::components3d::{Anatomy, Rigs3D, preview_rig, provide_rig, provide_rig_with, ragdoll_shapes, somebody_for_tests};
use crate::physics3d::Bend3D;
use crate::render3d::nanite::mesh3d::import::{ImportedNode, ImportedSkin};
use crate::scene::World;

const ALL: &str = "let rig = {
    skeleton_hash: \"9c41e07ab2d3f658\",
    bones: {
        left_lower_arm: \"arm_joint_L_2\",
        head: \"\",
    },
    ragdoll: {
        colliders: {
            head: { radius: 0.21 },
            left_lower_leg: { radius: 0.09, height: 0.52 },
        },
        limits: {
            head: { swing: 40deg },
            left_lower_leg: { min: -3deg, max: 140deg },
        },
    },
};
";

fn joint(name: &str) -> u32 {
    somebody_for_tests().joints.iter().position(|joint| joint.name.ends_with(name)).unwrap() as u32
}

/// Somebody whose left forearm has a name that says nothing.
fn edit() -> RigEdit {
    let mut rig = (*somebody_for_tests()).clone();
    rig.joints[joint("LeftForeArm") as usize].name = "Lever".into();
    RigEdit::new(Arc::new(rig), RigFile::default())
}

#[test]
fn a_rig_file_is_written_and_read() {
    let file = RigFile::read(ALL).unwrap();
    assert_eq!(file.skeleton_hash, "9c41e07ab2d3f658");
    assert_eq!(file.bones[&Role::LowerArm(Side::Left)], "arm_joint_L_2");
    assert_eq!(file.bones[&Role::Head], "");
    assert_eq!(file.colliders["left_lower_leg"], ColliderEdit { radius: Some(0.09), height: Some(0.52) });
    assert_eq!(file.colliders["head"], ColliderEdit { radius: Some(0.21), height: None });
    assert_eq!(file.limits["left_lower_leg"], LimitEdit { min: Some(-3.0), max: Some(140.0), swing: None });
    let text = file.write().unwrap();
    assert_eq!(RigFile::read(&text), Ok(file.clone()), "{text}");
    assert!(text.contains("0.21") && !text.contains("0.2099") && text.contains("swing: 40deg"), "{text}");
    assert!(!file.is_empty() && RigFile::default().is_empty());
    let nothing = RigFile::default().write().unwrap();
    assert_eq!(RigFile::read(&nothing), Ok(RigFile::default()), "{nothing}");
}

#[test]
fn a_rig_file_lies_beside_its_model() {
    assert_eq!(file_of("models/hero.v2.glb"), "models/hero.v2.rig.hor");
    assert_eq!(file_of("giant.glb"), "giant.rig.hor");
}

#[test]
fn a_wrong_rig_file_says_what_is_wrong() {
    for (text, wanted) in [
        ("let bones = {};", "it has to be let rig = { … };"),
        ("let rig = { bone: {} };", "rig has a field bone that nobody knows. There are skeleton_hash, bones, ragdoll"),
        ("let rig = { bones: { tail: \"a\" } };", "bones: there is no humanoid bone tail"),
        ("let rig = { bones: { head: 3 } };", "head is a text in quotes"),
        ("let rig = { bones: { hips: \"a\", head: \"a\" } };", "bones: a is both hips and head"),
        ("let rig = { ragdoll: { colliders: 3 } };", "ragdoll: colliders is not in braces"),
        (
            "let rig = { ragdoll: { colliders: { head: { radius: -1 } } } };",
            "colliders: head: radius is a number of metres above 0, such as radius: 0.21",
        ),
        (
            "let rig = { ragdoll: { limits: { head: { swing: 40 } } } };",
            "limits: head: swing is an angle with its unit, such as swing: 40deg",
        ),
        ("let rig = { ragdoll: { limits: { head: { swing: 400deg } } } };", "limits: head: swing goes from 1deg to 170deg"),
        ("let rig = { ragdoll: { limits: { a: { min: 9deg, max: 9deg } } } };", "limits: a: min has to be less than max"),
        (
            "let rig = { ragdoll: { limits: { a: { min: 9deg, swing: 9deg } } } };",
            "limits: a: a joint has either min and max or swing",
        ),
    ] {
        assert_eq!(RigFile::read(text).unwrap_err(), wanted, "{text}");
    }
    assert!(RigFile::read("let rig = {\n  bones: {\n").unwrap_err().starts_with("line "));
}

#[test]
fn a_skeleton_is_known_by_the_names_of_its_bones() {
    let model = |names: &[&str], loose: &str| {
        let node = |name: &&str| ImportedNode { name: name.to_string(), parent: None, transform: Affine3A::IDENTITY, mesh: None, skin: None };
        let mut nodes: Vec<ImportedNode> = names.iter().map(node).collect();
        nodes.push(node(&loose));
        let skin = ImportedSkin { joints: (0..names.len()).map(|joint| (joint, Affine3A::IDENTITY)).collect() };
        ImportedModel { nodes, skins: vec![skin], ..ImportedModel::default() }
    };
    let hash = skeleton_hash(&model(&["Hips", "Head"], "Hat"));
    assert_eq!(hash.len(), 16);
    assert_eq!(hash, skeleton_hash(&model(&["Head", "Hips"], "Sword")), "neither the order nor other parts count");
    assert_ne!(hash, skeleton_hash(&model(&["Head", "Hip"], "Hat")));
    assert_ne!(hash, skeleton_hash(&model(&["Hea", "dHips"], "Hat")));
}

#[test]
fn a_rig_file_says_what_the_model_has_nothing_for() {
    let rig = somebody_for_tests();
    let mut file = RigFile::default();
    file.bones.insert(Role::Head, "mixamorig:Head".into());
    file.colliders.insert("head".into(), ColliderEdit { radius: Some(0.1), height: None });
    file.limits.insert("head".into(), LimitEdit { swing: Some(30.0), ..LimitEdit::default() });
    file.limits.insert("left_lower_leg".into(), LimitEdit { max: Some(120.0), ..LimitEdit::default() });
    assert_eq!(file.check(&rig, &Anatomy::with(&rig, &file)), Vec::<String>::new());
    let mut file = RigFile::default();
    file.bones.insert(Role::Head, "Skull".into());
    file.colliders.insert("Tail".into(), ColliderEdit::default());
    file.colliders.insert("Ponytail01".into(), ColliderEdit::default());
    file.limits.insert("hips".into(), LimitEdit::default());
    file.limits.insert("left_lower_leg".into(), LimitEdit { swing: Some(30.0), ..LimitEdit::default() });
    file.limits.insert("left_upper_leg".into(), LimitEdit { max: Some(30.0), ..LimitEdit::default() });
    let wanted = [
        "bones: head is Skull, and the model has no bone of that name.",
        "colliders: Ponytail01 has no collider of its own, it goes along with the bone above it.",
        "colliders: the model has no bone Tail.",
        "limits: hips is where the ragdoll begins, so it has no joint.",
        "limits: left_lower_leg is a hinge. It has min and max and no swing.",
        "limits: left_upper_leg is a ball joint. It has swing and neither min nor max.",
    ];
    assert_eq!(file.check(&rig, &Anatomy::with(&rig, &file)), wanted);
}

#[test]
fn a_bone_is_mapped_and_the_step_undone() {
    let mut edit = edit();
    let forearm = Role::LowerArm(Side::Left);
    let lever = joint("LeftForeArm") as usize;
    assert_eq!(edit.mapping().by[&forearm], MappedBy::Position);
    assert_eq!(edit.to_review(), vec![forearm]);
    edit.confirm(&[forearm]).unwrap();
    assert_eq!((edit.mapping().state(forearm), edit.to_review()), (MappingState::Mapped, vec![]));
    assert_eq!(edit.file().bones[&forearm], "Lever");
    assert!(edit.is_changed() && edit.can_undo() && !edit.can_redo());
    edit.undo();
    assert_eq!(edit.file(), &RigFile::default());
    assert!(!edit.is_changed() && !edit.can_undo() && edit.can_redo());
    edit.redo();
    assert_eq!(edit.mapping().body.get(forearm), Some(lever));

    // The same joint as another bone is no longer the first one.
    edit.map(Role::UpperArm(Side::Left), Some(lever), false).unwrap();
    assert_eq!(edit.file().bones.len(), 1);
    assert_ne!(edit.mapping().body.get(forearm), Some(lever));
    edit.map_again();
    assert!(edit.file().bones.is_empty() && edit.mapping().body.get(forearm) == Some(lever));
    // Doing nothing isn't a step.
    let text = edit.text();
    edit.map_again();
    edit.undo();
    assert_ne!(edit.text(), text);

    assert_eq!(edit.map(Role::Head, Some(9999), false), Err(RigEditError::NoBone));
    let mut rig = (*somebody_for_tests()).clone();
    rig.joints[1].name = rig.joints[2].name.clone();
    let mut same = RigEdit::new(Arc::new(rig), RigFile::default());
    assert_eq!(same.map(Role::Hips, Some(1), false), Err(RigEditError::SameName("mixamorig:Spine".into())));
    assert!(!same.is_changed());
}

#[test]
fn both_sides_are_mapped_at_once() {
    let mut rig = (*somebody_for_tests()).clone();
    let [left, right] = ["LeftForeArm", "RightForeArm"].map(|name| joint(name) as usize);
    rig.joints[left].name = "Lever A".into();
    rig.joints[right].name = "Lever B".into();
    let mut edit = RigEdit::new(Arc::new(rig), RigFile::default());
    let [one, other] = [Role::LowerArm(Side::Left), Role::LowerArm(Side::Right)];
    edit.map(one, Some(left), true).unwrap();
    assert_eq!((edit.file().bones[&one].as_str(), edit.file().bones[&other].as_str()), ("Lever A", "Lever B"));
    edit.map(one, None, true).unwrap();
    assert_eq!((edit.mapping().body.get(one), edit.mapping().body.get(other)), (None, None));
    edit.undo();
    edit.undo();
    assert!(!edit.is_changed(), "each was one step");
    // What a name says already is left alone.
    let mut named = self::edit();
    named.map(one, Some(left), true).unwrap();
    assert_eq!(named.file().bones.len(), 1);
}

#[test]
fn colliders_and_limits_are_changed_on_both_sides() {
    let mut edit = edit();
    let [shin, other, head] = ["LeftLeg", "RightLeg", "Head"].map(joint);
    let shape = |edit: &RigEdit, joint: u32| *edit.shapes().iter().find(|shape| shape.joint == joint).unwrap();
    let size = ColliderEdit { radius: Some(0.09), height: Some(0.5) };
    edit.resize(shin, size, true).unwrap();
    for joint in [shin, other] {
        assert!((shape(&edit, joint).radius - 0.09).abs() < 1.0e-6 && (shape(&edit, joint).height() - 0.5).abs() < 1.0e-5);
        assert!(edit.is_edited(joint) && edit.fitted(joint).unwrap().radius < 0.09);
    }
    // The radius alone leaves the height as it is.
    edit.resize(shin, ColliderEdit { radius: Some(0.08), height: None }, false).unwrap();
    assert_eq!(edit.file().colliders["left_lower_leg"], ColliderEdit { radius: Some(0.08), height: Some(0.5) });
    assert_eq!(edit.file().colliders["right_lower_leg"], size);

    edit.limit(shin, LimitEdit { min: Some(-5.0), max: Some(120.0), swing: Some(3.0) }, false).unwrap();
    assert_eq!(edit.file().limits["left_lower_leg"], LimitEdit { min: Some(-5.0), max: Some(120.0), swing: None });
    // It can't be pulled past the other end.
    edit.limit(shin, LimitEdit { min: Some(150.0), ..LimitEdit::default() }, false).unwrap();
    let Some(Bend3D::Hinge { from, to, .. }) = shape(&edit, shin).limit else { panic!("a knee is a hinge") };
    assert!((from.to_degrees() - 119.0).abs() < 0.01 && (to.to_degrees() - 120.0).abs() < 0.01, "{from} to {to}");
    edit.limit(head, LimitEdit { swing: Some(500.0), ..LimitEdit::default() }, true).unwrap();
    assert_eq!(edit.file().limits["head"], LimitEdit { swing: Some(170.0), ..LimitEdit::default() });

    let text = edit.text().unwrap().unwrap();
    assert_eq!(RigFile::read(&text).as_ref(), Ok(edit.file()), "{text}");
    edit.reset(shin, true).unwrap();
    edit.reset(head, false).unwrap();
    assert_eq!((edit.text(), edit.is_edited(shin)), (Ok(None), false), "nobody needs the file any more");

    let hips = joint("Hips");
    assert_eq!(edit.limit(hips, LimitEdit { swing: Some(9.0), ..LimitEdit::default() }, false), Err(RigEditError::NoJoint));
    assert_eq!(edit.resize(joint("Ponytail01"), size, false), Err(RigEditError::NoCollider));
    assert_eq!(edit.text(), Ok(None));
}

#[test]
fn dragging_is_one_step() {
    let mut edit = edit();
    let head = joint("Head");
    let pull = |edit: &mut RigEdit, radius: f32| edit.resize(head, ColliderEdit { radius: Some(radius), height: None }, true).unwrap();
    pull(&mut edit, 0.1);
    edit.grab();
    (0..200).for_each(|at| pull(&mut edit, 0.11 + 0.001 * at as f32));
    edit.let_go();
    edit.undo();
    assert_eq!(edit.file().colliders["head"].radius, Some(0.1));
    edit.grab();
    pull(&mut edit, 0.3);
    edit.cancel();
    assert_eq!(edit.file().colliders["head"].radius, Some(0.1));
    assert!(edit.can_redo(), "nothing came of it");
    // Undo in the middle of it goes back to where it began.
    edit.grab();
    pull(&mut edit, 0.3);
    edit.undo();
    assert_eq!(edit.file().colliders["head"].radius, Some(0.1));

    edit.was_saved();
    assert!(!edit.is_changed());
    edit.take(RigFile::read(ALL).unwrap());
    assert!(!edit.is_changed());
    edit.undo();
    assert!(edit.is_changed() && edit.file().colliders["head"].radius == Some(0.1));
    // Only so many are kept.
    (0..300).for_each(|at| pull(&mut edit, 0.11 + 0.001 * at as f32));
    let mut steps = 0;
    while edit.can_undo() {
        edit.undo();
        steps += 1;
    }
    assert_eq!(steps, 80);
}

#[test]
fn a_world_goes_by_the_file_and_by_what_an_editor_tries() {
    let (mut world, asset, rig) = (World::new(), AssetPath::new("giant.glb"), somebody_for_tests());
    let head = joint("Head");
    let radius = |world: &World| {
        let anatomy = world.resources.get::<Rigs3D>().unwrap().anatomy(&asset).unwrap();
        ragdoll_shapes(&rig, anatomy).iter().find(|shape| shape.joint == head).unwrap().radius
    };
    let mut file = RigFile::default();
    file.colliders.insert("head".into(), ColliderEdit { radius: Some(0.21), height: None });
    provide_rig_with(&mut world, &asset, Some(&rig), Some(&file));
    assert!((radius(&world) - 0.21).abs() < 1.0e-6);
    let mut edit = RigEdit::new(rig.clone(), file);
    edit.resize(head, ColliderEdit { radius: Some(0.3), height: None }, false).unwrap();
    edit.show(&mut world, &asset);
    assert!((radius(&world) - 0.3).abs() < 1.0e-6);
    preview_rig(&mut world, &asset, None);
    assert!((radius(&world) - 0.21).abs() < 1.0e-6);
}

#[test]
fn what_an_editor_tries_goes_when_the_model_has_other_bones() {
    let (mut world, asset, rig) = (World::new(), AssetPath::new("giant.glb"), somebody_for_tests());
    let radius = |world: &World, rig: &Rig| {
        let anatomy = world.resources.get::<Rigs3D>().unwrap().anatomy(&asset).unwrap();
        ragdoll_shapes(rig, anatomy).iter().find(|shape| shape.joint == joint("Head")).map(|shape| shape.radius)
    };
    provide_rig(&mut world, &asset, Some(&rig));
    let usual = radius(&world, &rig).unwrap();
    let mut edit = RigEdit::new(rig.clone(), RigFile::default());
    edit.resize(joint("Head"), ColliderEdit { radius: Some(usual * 2.0), height: None }, false).unwrap();
    edit.show(&mut world, &asset);
    assert!((radius(&world, &rig).unwrap() - usual * 2.0).abs() < 1.0e-6);
    // Cooked again with the same bones, as after a change of its colors.
    provide_rig(&mut world, &asset, Some(&Arc::new(Rig::clone(&rig))));
    assert!((radius(&world, &rig).unwrap() - usual * 2.0).abs() < 1.0e-6, "what is tried stays");
    // Exported again without its last bones.
    let mut fewer = Rig::clone(&rig);
    let last = fewer.joints.len() - 1;
    let is_leaf = !fewer.joints.iter().any(|joint| joint.parent == Some(last as u32));
    assert!(is_leaf && joint("Head") < last as u32);
    fewer.joints.pop();
    fewer.bones.retain(|bone| bone.joint as usize != last);
    for clip in &mut fewer.clips {
        clip.tracks.retain(|(joint, _)| *joint as usize != last);
    }
    assert!(fewer.is_sound(), "a model that was cooked is");
    let fewer = Arc::new(fewer);
    provide_rig(&mut world, &asset, Some(&fewer));
    assert!((radius(&world, &fewer).unwrap() - usual).abs() < 1.0e-6, "it counts the bones that are there");
    let anatomy = world.resources.get::<Rigs3D>().unwrap().anatomy(&asset).unwrap();
    assert!(ragdoll_shapes(&fewer, anatomy).iter().all(|shape| shape.joint < last as u32));
}
