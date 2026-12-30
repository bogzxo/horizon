//! Strands of hair in place of the cards of a figure.

use super::*;
use crate::components3d::{Hair3D, HairRegion3D, LookFile, LookFiles3D};
use crate::render3d::hair::{Follows, Groom, HairStyle};
use crate::scene3d::{HairFault, HairStyles3D};

const CARDS: u32 = 63 << INSTANCE_STRANDS_SHIFT;

pub(super) fn groom(slot: &str, bones: &[&str]) -> Groom {
    Groom {
        points: 2,
        high: Vec3::ONE,
        slot: slot.into(),
        bones: bones.iter().map(|name| (*name).to_owned()).collect(),
        pairs: vec![[0, bones.len() as u8 - 1]],
        places: vec![[0; 3], [65_535; 3]],
        weights: vec![0; 2],
        normals: vec![[128, 255]; 2],
        openness: vec![255; 2],
        widths: vec![255; 2],
        follows: vec![Follows { to: 255, ..Follows::default() }],
        guide_places: vec![[0; 3], [65_535; 3]],
        ..Default::default()
    }
}

/// What a kitchen does.
fn give(stage: &mut Stage, groom: &Groom) {
    let mut files = LookFiles3D::default();
    for ((kind, _), file) in files.wanted(&stage.world) {
        *file = Some(LookFile::read(&groom.write(), *kind).unwrap());
    }
    stage.world.resources.insert(files);
}

#[test]
fn a_figure_with_strands_says_which_cards_they_replace() {
    let mut stage = bones::stage(2);
    let id = bones::animated(&mut stage, Vec3::Y);
    let bald = bones::animated(&mut stage, Vec3::X);
    let mut renderer = FakeRenderer::default();
    let mut frame = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances, "a change of the flags is sent");
        frame
    };
    let slot = frame(&mut stage).instances.len();
    let hair = Hair3D { groom: AssetPath::new("a.groom"), thickness: 0.2, ..Default::default() };
    stage.world.add(id, hair);
    assert!(frame(&mut stage).hair.is_empty(), "the file isn't read yet");

    // A name that the model lacks goes to the first that it has.
    give(&mut stage, &groom("right", &["hand", "tail", "hip"]));
    for _ in 0..3 {
        let now = frame(&mut stage);
        let (at, figure) = instance(&now, id);
        assert_eq!((figure.flags & CARDS) >> INSTANCE_STRANDS_SHIFT, 2, "the second slot");
        let [hair] = &now.hair[..] else { panic!("{:?}", now.hair.len()) };
        assert_eq!((hair.instance, &hair.bones[..]), (at as u32, &[1, 1, 0][..]));
        assert!((hair.thickness - 0.0002).abs() < 1e-9);
        assert_eq!(instance(&now, bald).1.flags & CARDS, 0);
        assert_eq!(now.instances.len(), slot);
        bones::tick(&mut stage, 0.1);
    }
    // An editor or a game gives one figure another style than the file has.
    assert!(frame(&mut stage).hair[0].style.is_none());
    let style = Arc::new(HairStyle::new(&frame(&mut stage).hair[0].groom));
    stage.world.resources.insert(HairStyles3D([(bald, Arc::default()), (id, style.clone())].into()));
    assert!(frame(&mut stage).hair[0].style.as_ref().is_some_and(|own| Arc::ptr_eq(own, &style)));
    stage.world.resources.insert(HairStyles3D::default());
    assert!(frame(&mut stage).hair[0].style.is_none());
    // One whose instance is written anew says so in the same frame.
    stage.move_to(id, Vec3::Z);
    assert_ne!(instance(&frame(&mut stage), id).1.flags & CARDS, 0);

    let hidden = |stage: &mut Stage, on: bool| {
        let part = stage.world.entity(id).unwrap().component_infos().find(|info| info.type_id == std::any::TypeId::of::<Hair3D>()).unwrap().id;
        stage.world.set_enabled(part, on);
    };
    hidden(&mut stage, false);
    let now = frame(&mut stage);
    assert!(now.hair.is_empty() && instance(&now, id).1.flags & CARDS == 0, "the cards are back");
    hidden(&mut stage, true);
    assert_eq!(frame(&mut stage).hair.len(), 1);
    stage.world.get_mut::<Hair3D>(id).unwrap().density = 0.5;
    assert_eq!(frame(&mut stage).hair[0].density, 0.5);
    stage.world.destroy(id);
    assert!(frame(&mut stage).hair.is_empty());
    assert!(frame(&mut stage).instances.iter().all(|one| one.flags & CARDS == 0));
}

#[test]
fn strands_for_another_model_are_left_out() {
    let mut stage = bones::stage(2);
    let id = bones::animated(&mut stage, Vec3::Y);
    stage.world.add(id, Hair3D { groom: AssetPath::new("a.groom"), ..Default::default() });
    give(&mut stage, &groom("left", &["Head"]));
    let now = stage.frame();
    assert!(now.hair.is_empty() && instance(&now, id).1.flags & CARDS == 0, "it has no such bone");
    let faults = |stage: &Stage| stage.extractor.hair_faults(&stage.world);
    let [fault] = &faults(&stage)[..] else { panic!("{:?}", faults(&stage)) };
    assert!(fault.message.contains("no bone `Head` for the strands of a.groom") && !fault.is_unreadable, "{fault:?}");
    // Without the cards there is nothing to leave out, and the strands are drawn beside the model.
    give(&mut stage, &groom("no such slot", &["hand"]));
    let now = stage.frame();
    assert_eq!((now.hair.len(), instance(&now, id).1.flags & CARDS), (1, 0));
    assert!(faults(&stage)[1].message.contains("no material `no such slot`"), "{:?}", faults(&stage));
}

#[test]
fn a_hidden_figure_with_an_animator_does_not_warn_about_missing_animation() {
    let mut stage = bones::stage(2);
    let hidden = bones::animated(&mut stage, Vec3::Y);
    stage.world.entity_mut(hidden).unwrap().name = "HiddenAnimatedHair".to_owned();
    stage.world.add(hidden, Hair3D { groom: AssetPath::new("a.groom"), ..Default::default() });
    give(&mut stage, &groom("right", &["hand"]));
    let (at, shown) = instance(&stage.frame(), hidden);
    assert_ne!(shown.pose, 0);
    stage.world.get_mut::<Mesh3D>(hidden).unwrap().visible = false;
    let frame = stage.frame();
    let hidden = frame.instances[at];
    assert_eq!(hidden.flags & INSTANCE_VISIBLE, 0);
    assert_eq!(hidden.pose, 0);
    assert!(frame.hair.iter().any(|hair| hair.instance == at as u32), "the groom still belongs to the hidden instance");

    let logger = crate::core::logging::logger();
    assert!(logger.enabled(crate::core::logging::LogLevel::Warning));
    let records = logger.buffer().snapshot();
    let warned = |name: &str| records.iter().any(|record| record.message.contains(name) && record.message.contains("no Animator3D"));
    assert!(!warned("HiddenAnimatedHair"));
}

#[test]
fn a_groom_that_cannot_be_read_leaves_the_cards_and_says_why() {
    let mut stage = bones::stage(2);
    let id = bones::animated(&mut stage, Vec3::Y);
    let path = AssetPath::new("a.groom");
    stage.world.add(id, Hair3D { groom: path.clone(), ..Default::default() });
    let file = groom("left", &["hand"]).write();
    // One of an older version says what to do.
    let old = [b"GROOM\0\0\x01", &file[8..]].concat();
    let advice = LookFile::read(&old, crate::components3d::LookKind::Groom).unwrap_err();
    assert!(advice.contains("version 1") && advice.contains("a new 3D project") && advice.contains("from its source"), "{advice}");
    let why = LookFile::read(&file[..file.len() - 9], crate::components3d::LookKind::Groom).unwrap_err();
    let mut files = LookFiles3D::default();
    assert_eq!(files.wanted(&stage.world).count(), 1);
    files.note_groom(&path, Some(format!("{}: {why}", path.as_str())));
    let said = files.lost_grooms[&path].clone();
    assert!(said.ends_with("can't be read: a.groom: the .groom file ends too early") && !said.contains(". "), "{said}");
    stage.world.resources.insert(files);
    let now = stage.frame();
    assert!(now.hair.is_empty() && instance(&now, id).1.flags & CARDS == 0);
    assert_eq!(stage.extractor.hair_faults(&stage.world), [HairFault { path: path.clone(), message: said, is_unreadable: true }]);
    // Repaired while the scene is open.
    let mut files = std::mem::take(stage.world.resources.get_mut::<LookFiles3D>().unwrap());
    files.note_groom(&path, None);
    assert!(files.lost_grooms.is_empty());
    give(&mut stage, &groom("left", &["hand"]));
    assert_eq!(stage.frame().hair.len(), 1);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn only_a_shown_figure_warns_once_when_it_never_had_an_animator() {
    let mut stage = bones::stage(2);
    let shown = stage.mesh(Vec3::Y);
    let hidden = stage.mesh(Vec3::X);
    let name = "ShownHairWithNoAnimator";
    let hidden_name = "HiddenHairWithNoAnimator";
    stage.world.entity_mut(shown).unwrap().name = name.to_owned();
    stage.world.entity_mut(hidden).unwrap().name = hidden_name.to_owned();
    stage.world.get_mut::<Mesh3D>(hidden).unwrap().visible = false;
    for id in [shown, hidden] {
        stage.world.add(id, Hair3D { groom: AssetPath::new("a.groom"), ..Default::default() });
    }
    give(&mut stage, &groom("right", &["hand"]));
    for _ in 0..2 {
        let frame = stage.frame();
        assert!(frame.hair.is_empty());
        assert_ne!(instance(&frame, shown).1.flags & INSTANCE_VISIBLE, 0);
    }
    let records = crate::core::logging::logger().buffer().snapshot();
    let warnings = |figure: &str| records.iter().filter(|record| record.message.contains(figure) && record.message.contains("no Animator3D")).count();
    assert_eq!((warnings(name), warnings(hidden_name)), (1, 0));
}

#[test]
fn two_figures_have_the_same_groom_and_their_own_values() {
    let mut stage = bones::stage(2);
    let (one, other) = (bones::animated(&mut stage, Vec3::Y), bones::animated(&mut stage, Vec3::X));
    let hair = Hair3D { groom: AssetPath::new("a.groom"), ..Default::default() };
    stage.world.add(one, hair.clone());
    stage.world.add(other, Hair3D { length: 0.5, fringe: HairRegion3D { density: 1.5, length: 0.4 }, ..hair });
    give(&mut stage, &groom("right", &["hand"]));
    let now = stage.frame();
    let [first, second] = [one, other].map(|id| now.hair.iter().find(|hair| hair.instance == instance(&now, id).0 as u32).unwrap());
    assert!(Arc::ptr_eq(&first.groom, &second.groom), "it is uploaded once");
    assert_eq!((first.length, first.regions[0].density, second.length), (1.0, 1.0, 0.5));
    assert_eq!((second.regions[0].density, second.regions[0].length, second.regions[1].length), (1.5, 0.4, 1.0));
    // A change while the scene runs is there in the next frame, and nothing is read again for it.
    let before = first.groom.clone();
    let mut changed = stage.world.get_mut::<Hair3D>(one).unwrap();
    (changed.wave, changed.tail.length) = (0.7, 0.2);
    drop(changed);
    let now = stage.frame();
    let first = now.hair.iter().find(|hair| hair.wave == 0.7).unwrap();
    assert!(Arc::ptr_eq(&first.groom, &before) && first.regions[4].length == 0.2);
}
