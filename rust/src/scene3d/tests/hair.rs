//! Strands of hair in place of the cards of a figure.

use super::*;
use crate::components3d::{Hair3D, LookFile, LookFiles3D};
use crate::render3d::hair::Groom;

const CARDS: u32 = 63 << INSTANCE_STRANDS_SHIFT;

fn groom(slot: &str, bones: &[&str]) -> Groom {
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
        guides: vec![0],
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
    // Without the cards there is nothing to leave out, and the strands are drawn beside the model.
    give(&mut stage, &groom("no such slot", &["hand"]));
    let now = stage.frame();
    assert_eq!((now.hair.len(), instance(&now, id).1.flags & CARDS), (1, 0));
}
