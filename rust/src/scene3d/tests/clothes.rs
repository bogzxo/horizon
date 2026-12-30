//! Garments on a figure whose hand goes along x, a metre a second.

use glam::Affine3A;

use super::*;
use crate::components3d::{FieldSet3D, Garment3D, GarmentFile, Garments3D, Materials3D, Outfit3D};
use crate::render3d::nanite::mesh3d::rig::{BodyZones, Bone, Joint, Placement, Rig};

/// A model with these joints, each below the one before it and a metre above it, and a bone for each.
fn model(joints: &[&str]) -> ReadyMesh3D {
    let up = Placement { translation: Vec3::Y, ..Placement::IDENTITY };
    let joint = |(at, name): (usize, &&str)| Joint { name: (*name).into(), parent: at.checked_sub(1).map(|at| at as u32), rest: if at > 0 { up } else { Placement::IDENTITY } };
    let bone = |joint: usize| Bone { joint: joint as u32, bind: Affine3A::IDENTITY, low: Vec3::ZERO, high: Vec3::ONE };
    let rig = Rig { joints: joints.iter().enumerate().map(joint).collect(), bones: (0..joints.len()).map(bone).collect(), ..Default::default() };
    let mut mesh = fixtures::three_levels();
    mesh.rig = (!joints.is_empty()).then(|| Arc::new(rig));
    ready(Arc::new(mesh))
}

fn stage() -> (Stage, EntityId) {
    let mut stage = bones::stage(2);
    let mut shelf = stage.shelf.lock().unwrap();
    shelf.others.insert("glove.glb", model(&["Ada:hand", "zip"]));
    shelf.others.insert("mitten.glb", model(&["hip", "hand"]));
    shelf.others.insert("coat.glb", model(&["hip", "hand"]));
    shelf.others.insert("saddle.glb", model(&["back"]));
    shelf.others.insert("ring.glb", model(&[]));
    for name in ["one-piece.glb", "briefs.glb", "tights.glb", "pants.glb"] {
        shelf.others.insert(name, model(&["hip", "hand"]));
    }
    drop(shelf);
    let file = |(name, slot, more): (&str, &str, &str)| {
        let text = format!("let garment = {{ slot: \"{slot}\", model: \"{name}.glb\", {more} }};");
        (path(name), GarmentFile::read(&text).unwrap())
    };
    let all = [
        ("glove", "hands", ""), ("mitten", "hands", ""), ("saddle", "outer", ""), ("coat", "outer", "covers: [\"arms\"]"),
        ("ring", "neck", "bone: \"hand\""), ("box", "top", "bone: \"tail\""),
        ("one-piece", "under", ""), ("briefs", "under", ""),
        ("tights", "skin", "covers_garments: { \"briefs.glb\": [\"belly.1\"] }"),
        ("pants", "legs", "fabric: \"pants.material.hor\", covers: [\"thighs.left.1\", \"thighs.right.1\", \"buttocks.2\", \"buttocks.3\"], covers_garments: { \"tights.glb\": [\"calves.left.4\"] }"),
    ];
    Garments3D::new(all.map(file)).provide(&mut stage.world);
    let id = bones::animated(&mut stage, Vec3::ZERO);
    (stage, id)
}

fn path(name: &str) -> AssetPath {
    AssetPath::new(&format!("{name}.garment.hor"))
}

fn put_on(stage: &mut Stage, id: EntityId, name: &str) -> crate::scene::ComponentId {
    stage.world.add(id, Garment3D { garment: path(name), ..Default::default() }).unwrap()
}

/// What is drawn of an entity.
fn drawn(frame: &WorldFrame3D, id: EntityId) -> Vec<GpuInstance> {
    let is = |one: &&GpuInstance| one.flags & INSTANCE_VISIBLE != 0 && one.entity == id.index() as u32;
    frame.instances.iter().filter(is).copied().collect()
}

fn place_of(rows: [[f32; 4]; 3]) -> Vec3 {
    Vec3::new(rows[0][3], rows[1][3], rows[2][3])
}

#[test]
fn the_bones_of_a_garment_go_where_those_of_its_figure_go() {
    let (mut stage, id) = stage();
    put_on(&mut stage, id, "glove");
    let mut renderer = FakeRenderer::default();
    let mut frame = |stage: &mut Stage| {
        let frame = stage.frame();
        renderer.draw(&frame);
        assert_eq!(renderer.instances, frame.instances, "all that moves is sent");
        frame
    };
    frame(&mut stage);
    for second in [1.0, 2.0] {
        bones::tick(&mut stage, 1.0);
        let now = frame(&mut stage);
        let both = drawn(&now, id);
        assert_eq!(both.len(), 2);
        assert_ne!(both[0].pose, both[1].pose, "each has a pose of its own");
        // Only the garment has a bone that isn't at the height of its figure.
        let poses: Vec<Vec<Vec3>> = both.iter().map(|one| (1..=2).map(|bone| place_of(now.instances[one.pose as usize + bone].world)).collect()).collect();
        let glove = poses.iter().find(|bones| bones[1].y > 0.0).unwrap();
        assert_eq!(glove[..], [Vec3::X * second, Vec3::new(second, 1.0, 0.0)], "the zip hangs on the hand");
    }
    assert!(stage.extractor.garment_faults().is_empty());
}

#[test]
fn a_pick_says_which_garment_it_hit() {
    let (mut stage, id) = stage();
    let glove = put_on(&mut stage, id, "glove");
    let frame = stage.frame();
    let is_seen = |one: &GpuInstance| one.flags & INSTANCE_VISIBLE != 0 && one.entity == id.index() as u32;
    let seen: Vec<_> = frame.instances.iter().enumerate().filter(|(_, one)| is_seen(one)).map(|(at, _)| at as u32).collect();
    let hit = |entity: u32| seen.iter().map(|instance| Pick3D { entity, instance: *instance, position: Vec3::ZERO, normal: Vec3::Y, strand: None }).collect::<Vec<_>>();
    let mut garments: Vec<_> = hit(id.index() as u32).iter().map(|pick| (stage.extractor.entity_at(pick), stage.extractor.garment_at(pick))).collect();
    garments.sort_by_key(|(_, garment)| garment.is_some());
    assert_eq!(garments, [(Some(id), None), (Some(id), Some(glove))], "the body and what it wears");
    // Another entity has the place by now.
    assert!(hit(id.index() as u32 + 1).iter().all(|pick| stage.extractor.garment_at(pick).is_none()));
}

#[test]
fn what_is_taken_off_is_not_drawn_and_what_is_below_is() {
    let (mut stage, id) = stage();
    let glove = put_on(&mut stage, id, "glove");
    let mitten = put_on(&mut stage, id, "mitten");
    let meshes = |stage: &mut Stage| -> Vec<u32> { drawn(&stage.frame(), id).iter().map(|one| one.mesh).collect() };
    let second = meshes(&mut stage);
    assert_eq!(second.len(), 2, "one garment for the hands");
    stage.world.set_enabled(mitten, false);
    let first = meshes(&mut stage);
    assert!(first.len() == 2 && first != second);
    stage.world.set_enabled(glove, false);
    assert_eq!(meshes(&mut stage).len(), 1);
    stage.world.set_enabled(mitten, true);
    assert_eq!(meshes(&mut stage), second, "it was kept");
    stage.world.get_mut::<Mesh3D>(id).unwrap().visible = false;
    assert!(meshes(&mut stage).is_empty(), "the clothes go with the figure");
    stage.world.destroy(id);
    assert!(meshes(&mut stage).is_empty());
}

#[test]
fn skin_coverage_does_not_hide_an_unmeasured_garment() {
    let (mut stage, id) = stage();
    put_on(&mut stage, id, "glove");
    let coat = put_on(&mut stage, id, "coat");
    let headers = |stage: &mut Stage| -> Vec<[f32; 3]> {
        bones::tick(stage, 0.1);
        let frame = stage.frame();
        let mut rows: Vec<_> = drawn(&frame, id).iter().map(|one| frame.instances[one.pose as usize].world[2]).map(|[low, high, layer, _]| [low, high, layer]).collect();
        rows.sort_by(|a, b| a[2].total_cmp(&b[2]));
        rows
    };
    // Before the coat is drawn nothing may be missing.
    assert!(headers(&mut stage)[0][..2] == [0.0; 2]);
    let [low, high, _] = BodyZones::named("arms").unwrap().words();
    assert_eq!(headers(&mut stage), [[low, high, 0.0], [0.0, 0.0, 5.0], [0.0, 0.0, 7.0]]);
    stage.world.add(id, Outfit3D { hide_covered: false }).unwrap();
    assert_eq!(headers(&mut stage), [[0.0, 0.0, 0.0], [0.0, 0.0, 5.0], [0.0, 0.0, 7.0]]);
    stage.world.set_enabled(coat, false);
    assert_eq!(headers(&mut stage), [[0.0, 0.0, 0.0], [0.0, 0.0, 5.0]]);
}

#[test]
fn every_garment_layer_reaches_the_renderer_in_its_pose_header() {
    let (mut stage, id) = stage();
    put_on(&mut stage, id, "glove");
    for layer in 0..=GarmentFile::MAX_LAYER {
        let text = format!(r#"let garment = {{ slot: "hands", model: "glove.glb", layer: {layer} }};"#);
        Garments3D::new([(path("glove"), GarmentFile::read(&text).unwrap())]).provide(&mut stage.world);
        let frame = stage.frame();
        let mut layers = drawn(&frame, id).iter().map(|one| frame.instances[one.pose as usize].world[2][2]).collect::<Vec<_>>();
        layers.sort_by(f32::total_cmp);
        assert_eq!(layers, [0.0, f32::from(layer)]);
    }
}

#[test]
fn pants_cover_a_tucked_top_and_an_untucked_top_covers_the_pants() {
    let (mut stage, id) = stage();
    stage.shelf.lock().unwrap().others.insert("top.glb", model(&["hip", "hand"]));
    let trousers = GarmentFile::read(r#"let garment = {
        slot: "legs", model: "pants.glb", covers_garments: { "top.glb": ["belly.1"] },
    };"#).unwrap();
    let top = GarmentFile::read(r#"let garment = {
        slot: "top", model: "top.glb", covers_garments: { "pants.glb": ["belly.1"] },
    };"#).unwrap();
    put_on(&mut stage, id, "pants");
    put_on(&mut stage, id, "top");
    let covered = BodyZones::named("belly.1").unwrap().words()[0];
    for (layer, expected) in [
        (None, [[0.0, 0.0], [4.0, covered], [5.0, 0.0]]),
        (Some(3), [[0.0, 0.0], [3.0, covered], [4.0, 0.0]]),
        (Some(4), [[0.0, 0.0], [4.0, 0.0], [4.0, 0.0]]),
    ] {
        let mut top = top.clone();
        top.layer = layer;
        Garments3D::new([(path("pants"), trousers.clone()), (path("top"), top)]).provide(&mut stage.world);
        stage.frame();
        let frame = stage.frame();
        let mut rows = drawn(&frame, id).iter().map(|one| {
            let [low, _, layer, _] = frame.instances[one.pose as usize].world[2];
            [layer, low]
        }).collect::<Vec<_>>();
        rows.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(rows, expected);
    }
}

#[test]
fn pants_cover_the_skin_and_each_measured_layer_independently() {
    let (mut stage, id) = stage();
    let one_piece = put_on(&mut stage, id, "one-piece");
    let pants = put_on(&mut stage, id, "pants");
    let headers = |stage: &mut Stage| -> Vec<[f32; 4]> {
        bones::tick(stage, 0.1);
        let frame = stage.frame();
        let mut rows: Vec<_> = drawn(&frame, id).iter().map(|one| frame.instances[one.pose as usize].world[2]).collect();
        rows.sort_by(|a, b| a[2].total_cmp(&b[2]));
        rows
    };
    let row = |zones: &[&str], layer| {
        let zones = zones.iter().fold(BodyZones::NONE, |all, zone| all | BodyZones::named(zone).unwrap());
        let [low, middle, high] = zones.words();
        [low, middle, layer, high]
    };
    let skin = row(&["thighs.left.1", "thighs.right.1", "buttocks.2", "buttocks.3"], 0.0);
    headers(&mut stage);
    assert_eq!(headers(&mut stage), [skin, row(&[], 1.0), row(&[], 4.0)]);
    stage.world.set_enabled(pants, false);
    assert_eq!(headers(&mut stage), [row(&[], 0.0), row(&[], 1.0)]);
    stage.world.set_enabled(one_piece, false);
    stage.world.set_enabled(pants, true);
    put_on(&mut stage, id, "briefs");
    put_on(&mut stage, id, "tights");
    headers(&mut stage);
    assert_eq!(headers(&mut stage), [skin, row(&["belly.1"], 1.0), row(&["calves.left.4"], 2.0), row(&[], 4.0)]);
    stage.world.set_enabled(pants, false);
    assert_eq!(headers(&mut stage), [row(&[], 0.0), row(&["belly.1"], 1.0), row(&[], 2.0)]);
    let material = AssetPath::new("pants.material.hor");
    let fields = FieldSet3D::new(&[("alpha_cutout".into(), crate::hidl::Value::Number(0.50))]);
    let (materials, problems) = Materials3D::new([(material, fields)]);
    assert!(problems.is_empty());
    stage.world.resources.insert(materials);
    stage.world.set_enabled(pants, true);
    headers(&mut stage);
    assert_eq!(headers(&mut stage), [row(&[], 0.0), row(&["belly.1"], 1.0), row(&[], 2.0), row(&[], 4.0)]);
}

#[test]
fn a_stiff_garment_goes_with_one_bone() {
    let (mut stage, id) = stage();
    put_on(&mut stage, id, "ring");
    stage.move_to(id, Vec3::Z);
    stage.frame();
    bones::tick(&mut stage, 1.0);
    let now = stage.frame();
    let ring: Vec<_> = drawn(&now, id).into_iter().filter(|one| one.pose == 0).map(|one| place_of(one.world)).collect();
    assert_eq!(ring, [Vec3::new(1.0, 0.0, 1.0)]);
}

#[test]
fn a_garment_waits_for_the_anatomy_before_reporting_a_missing_role() {
    use crate::components3d::{Anatomy, preview_rig, provide_rig, provide_rig_with};
    use crate::rig3d::RigFile;

    let (mut stage, id) = stage();
    let file = GarmentFile::read(r#"let garment = { slot: "hat", model: "ring.glb", bone: "head" };"#).unwrap();
    Garments3D::new([(path("hat"), file)]).provide(&mut stage.world);
    let rig = Arc::new(bones::rig(2));
    let asset = stage.world.get::<Mesh3D>(id).unwrap().asset.clone();
    put_on(&mut stage, id, "hat");

    assert_eq!(drawn(&stage.frame(), id).len(), 1);
    assert!(stage.extractor.garment_faults().is_empty());

    provide_rig(&mut stage.world, &asset, Some(&rig));
    assert_eq!(drawn(&stage.frame(), id).len(), 1);
    assert!(stage.extractor.garment_faults().iter().any(|fault| fault.contains("no bone `head`")));

    let anatomy = RigFile::read(r#"let rig = { bones: { head: "hand" } };"#).unwrap();
    provide_rig_with(&mut stage.world, &asset, Some(&rig), Some(&anatomy));
    assert_eq!(drawn(&stage.frame(), id).len(), 2);
    assert!(stage.extractor.garment_faults().is_empty());

    preview_rig(&mut stage.world, &asset, Some(Arc::new(Anatomy::of(&rig))));
    assert_eq!(drawn(&stage.frame(), id).len(), 1);
    assert!(stage.extractor.garment_faults().iter().any(|fault| fault.contains("no bone `head`")));
    preview_rig(&mut stage.world, &asset, None);
    assert_eq!(drawn(&stage.frame(), id).len(), 2);
    assert!(stage.extractor.garment_faults().is_empty());

    stage.shelf.lock().unwrap().others.insert("unrigged.glb", model(&[]));
    let unrigged = stage.mesh(Vec3::X);
    stage.world.get_mut::<Mesh3D>(unrigged).unwrap().asset = AssetPath::new("unrigged.glb");
    put_on(&mut stage, unrigged, "hat");
    assert_eq!(drawn(&stage.frame(), unrigged).len(), 1);
    assert!(stage.extractor.garment_faults().iter().any(|fault| fault.contains("its own model has no bones")));
}

#[test]
fn a_figure_that_stands_still_is_dressed_when_the_files_come_later() {
    let (mut stage, _) = stage();
    let files = stage.world.resources.remove::<Garments3D>().unwrap();
    let id = stage.mesh(Vec3::X);
    put_on(&mut stage, id, "mitten");
    put_on(&mut stage, id, "ring");
    for _ in 0..3 {
        assert_eq!(drawn(&stage.frame(), id).len(), 1, "only the figure");
    }
    // The files come first and the models after them.
    stage.shelf.lock().unwrap().slow = true;
    files.clone().provide(&mut stage.world);
    for _ in 0..3 {
        assert_eq!(drawn(&stage.frame(), id).len(), 1, "nothing is loaded yet");
    }
    stage.shelf.lock().unwrap().slow = false;
    stage.frame();
    let all = drawn(&stage.frame(), id);
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|one| one.pose == 0 && place_of(one.world) == Vec3::X), "at rest they lie as they were made");
    // The same files once more change nothing.
    let before = stage.world.resources.get::<Garments3D>().unwrap().get(&path("ring")).unwrap().clone();
    files.provide(&mut stage.world);
    assert!(Arc::ptr_eq(&before, stage.world.resources.get::<Garments3D>().unwrap().get(&path("ring")).unwrap()));
    assert!(stage.extractor.garment_faults().is_empty());
}

#[test]
fn a_garment_that_cannot_be_worn_says_why() {
    let (mut stage, id) = stage();
    for name in ["saddle", "box", "scarf"] {
        put_on(&mut stage, id, name);
    }
    stage.shelf.lock().unwrap().others.insert("box.glb", model(&[]));
    assert_eq!(drawn(&stage.frame(), id).len(), 1, "only the figure");
    let said = stage.extractor.garment_faults();
    for why in ["saddle.glb, because their models have no bone with the same name", "the figure has no bone `tail`", "the project has no such garment"] {
        assert!(said.iter().any(|fault| fault.contains(why)), "{why}: {said:?}");
    }
    assert_eq!(said.len(), 3);
}
