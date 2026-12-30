use super::*;
use crate::components3d::Terrain3D;
use crate::physics3d::{CharacterBody3D, Filter, LandscapeRay, Physics3D, TerrainCollider3D};
use edits::{Edits, Layer, Paint, Reason, Record, Stroke};
use glam::Vec3Swizzles;

const KEY: Node = Node { x: -1, z: 0, level: 0 };

#[test]
fn a_stationary_view_replaces_only_the_painted_tile_in_both_directions() {
    struct Pair(Edits);
    impl CellSource for Pair {
        fn edits(&self) -> Option<&Edits> {
            Some(&self.0)
        }
        fn roots(&self) -> Vec<Node> {
            vec![KEY, Node { x: 0, ..KEY }]
        }
        fn count(&self) -> u64 {
            0
        }
        fn load(&self, key: Node, _: Detail) -> Cell {
            let value = self.0.paint([key.x * 64 + 32, 32]);
            Cell { trees: u64::from(value.grass.unwrap_or(0)), ..Default::default() }
        }
    }
    let edits = Edits::open(crate::content::ContentStore::global(), "").unwrap();
    let loader = Loader::start(Arc::new(Pair(edits.clone())), |cell| cell.trees);
    let view = View { eye: Vec2::ZERO, ahead: Vec2::ZERO, vegetation: Vegetation::for_foliage(1.) };
    let receive = || loader.ready.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    loader.update(view);
    let mut seen = 0;
    while seen < 2 {
        seen += receive().len();
    }
    let mut stroke = Stroke(vec![Record::Paint { vertex: [-32, 32], value: Paint { grass: Some(37), ..Default::default() } }]);
    for value in [37, 0, 37] {
        stroke = edits.apply(stroke).unwrap();
        assert!(loader.edited());
        loader.update(view);
        let batch = receive();
        assert!(!loader.edited());
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].remove, [KEY]);
        assert_eq!(batch[0].add, [(KEY, Detail::Trees, value)]);
    }
}

fn scene() -> (Biome, Edits, Streaming3D) {
    let b = biome(10_000, 8, 1000);
    let edits = Edits::open(crate::content::ContentStore::global(), "").unwrap();
    let stream = b.clone().with_edits(edits.clone()).unwrap();
    (b, edits, stream)
}

#[test]
fn one_member_changes_only_its_stand_and_survives_a_recipe_reorder() {
    let (mut b, edits, stream) = scene();
    let before = stream.source.load(KEY, Detail::Trees);
    let tree = before.tile.as_ref().unwrap().plants.items.iter().find(|p| p.id.layer == Layer::Tree).unwrap();
    let original = Some(tree.transform.translation.to_array());
    let undo = edits.apply(Stroke(vec![Record::Remove { id: tree.id, seed: b.seed, original }])).unwrap();
    let after = stream.source.load(KEY, Detail::Trees);
    assert_eq!(after.trees + 1, before.trees);
    let mut expected = before.plants.clone();
    expected.retain(|p| p.transform != tree.transform);
    assert_eq!(after.plants, expected);
    let groups = stream.source.load(KEY, Detail::Groups);
    assert_eq!(groups.plants.iter().filter(|p| p.template == 1).count(), 9);
    assert_eq!(stream.source.load(KEY, Detail::Canopy).trees, after.trees);
    b.groups[0].members.reverse();
    let changed = b.clone().with_edits(edits.clone()).unwrap();
    assert!(
        changed
            .source
            .load(KEY, Detail::Trees)
            .plants
            .iter()
            .all(|p| p.transform.translation.xz() != tree.transform.translation.xz())
    );
    for member in &mut b.groups[0].members {
        member.offset[2] += 10.0;
    }
    assert_eq!(b.clone().with_edits(edits.clone()).unwrap().source.gone()[0].reason, Reason::StandChanged);
    b.seed += 1;
    assert_eq!(b.with_edits(edits.clone()).unwrap().source.gone()[0].reason, Reason::OtherSeed);
    edits.apply(undo).unwrap();
    assert_eq!(before.plants, stream.source.load(KEY, Detail::Trees).plants);
}

#[test]
fn border_paint_reaches_both_height_fields_and_no_unrelated_tile() {
    let (_, edits, stream) = scene();
    let left = stream.source.load(KEY, Detail::Trees).tile.unwrap();
    let p = Vec2::new(0.0, 64.0);
    let height = left.part.surface_at(p).unwrap().0;
    edits
        .apply(Stroke(vec![Record::Paint {
            vertex: [0, 32],
            value: Paint { height: 2.0, grass: Some(0), layers: Some([255, 0, 0]), ..Paint::default() },
        }]))
        .unwrap();
    assert_eq!(edits.changed_since(0).1, [[-1, 0], [0, 0]]);
    for x in [-1, 0] {
        let next = stream.source.load(Node { x, ..KEY }, Detail::Trees).tile.unwrap();
        assert_eq!(next.part.surface_at(p).unwrap().0, height + 2.0);
        assert_eq!(next.shares(p), Some([0.0, 1.0, 0.0, 0.0]));
        assert_eq!((next.grass.as_ref().unwrap().samples[32 * 65 + if x == -1 { 64 } else { 0 }] >> 16) & 255, 0);
    }
}

#[test]
fn one_stroke_across_a_four_tile_corner_keeps_the_edges_joined_through_undo_and_redo() {
    let (_, edits, stream) = scene();
    let keys = [Node { x: -1, z: -1, level: 0 }, Node { x: 0, z: -1, level: 0 }, KEY, Node { x: 0, ..KEY }];
    let points = [Vec2::ZERO, Vec2::Y * 2.0, Vec2::NEG_Y * 2.0, Vec2::X * 2.0, Vec2::NEG_X * 2.0];
    let sample = || keys.map(|key| {
        let tile = stream.source.load(key, Detail::Trees).tile.unwrap();
        points.map(|point| tile.shares(point))
    });
    let before = sample();
    let pigment = Paint { grass: Some(160), layers: Some([127, 128, 0]), ..Paint::default() };
    let records = (-4..=4).flat_map(|z| (-4..=4).map(move |x| Record::Paint { vertex: [x, z], value: pigment })).collect();
    let undo = edits.apply(Stroke(records)).unwrap();
    assert_eq!(edits.unsaved_cells().len(), 4);
    let after = sample();
    for (at, point) in points.into_iter().enumerate() {
        let mut observed = 0;
        for (tile, key) in after.iter().zip(keys) {
            if (point - key.min()).cmpge(Vec2::ZERO).all() && (point - key.min()).cmple(Vec2::splat(CELL)).all() {
                assert_eq!(tile[at], Some([0.0, 127.0 / 255.0, 128.0 / 255.0, 0.0]));
                observed += 1;
            }
        }
        assert_eq!(observed, if at == 0 { 4 } else { 2 });
    }
    let redo = edits.apply(undo).unwrap();
    assert_eq!(sample(), before);
    edits.apply(redo).unwrap();
    assert_eq!(sample(), after);
}

#[test]
fn shared_edge_keeps_vertices_between_the_coarse_samples() {
    let (_, edits, stream) = scene();
    let point = Vec2::new(0., 66.);
    let y = stream.source.load(KEY, Detail::Trees).tile.unwrap().part.surface_at(point).unwrap().0;
    edits.apply(Stroke(vec![Record::Paint { vertex: [0, 33], value: Paint { height: 1., ..Default::default() } }])).unwrap();
    for detail in [Detail::Trees, Detail::Groups] {
        for x in [-1, 0] {
            let tile = stream.source.load(Node { x, ..KEY }, detail).tile.unwrap();
            assert!((tile.part.surface_at(point).unwrap().0 - y - 1.).abs() < 0.0001);
        }
    }
}

#[test]
fn a_crowded_contact_ring_keeps_actor_cells_before_neighbour_cells() {
    let active = ground::ActiveGround::default();
    let spots = (0..40).map(|i| [96 * i + 1, 16]).collect::<Vec<_>>();
    active.focus(&spots);
    let keys = active.focus_nodes();
    assert_eq!(keys.len(), 64);
    for i in 0..40 {
        assert!(keys.contains(&Node { x: 3 * i, z: 0, level: 0 }));
    }
    let version = active.focus_version();
    active.focus(&spots.into_iter().rev().collect::<Vec<_>>());
    assert_eq!(active.focus_version(), version);
}

#[test]
fn a_trunk_is_queryable_before_contacts_and_while_the_character_moves_away() {
    let (_, _, stream) = scene();
    let tile = stream.source.load(KEY, Detail::Trees).tile.unwrap();
    let plant = tile.plants.items.iter().find(|p| p.id.layer == Layer::Tree).unwrap();
    let from = plant.transform.translation + Vec3::Y * 1.5 + Vec3::X * 0.4;
    let dir = Vec3::NEG_X;
    assert!(stream.cast(from, dir, 0.5).is_some());
    let active = stream.active.clone();
    let mut world = crate::scene::World::new();
    let owner = world.spawn("Ground");
    world.add(owner, Terrain3D { vertex_colors: true, ..Default::default() });
    world.resources.insert(stream);
    world.fixed_update(1.0 / 60.0);
    active.replace(&[], std::iter::once((owner, tile.clone())));
    world.fixed_update(1.0 / 60.0);
    assert_eq!(active.plant(plant.id), Some(*plant));
    assert!(active.pick(from, dir, 0.5).is_some());
    let hit = |world: &crate::scene::World| {
        world.resources.get::<Physics3D>().unwrap().raycast(from, dir, 0.5, Filter::default()).unwrap()
    };
    let count = |world: &crate::scene::World| world.entity(owner).unwrap().components::<TerrainCollider3D>().count();
    assert_eq!(count(&world), 1);
    assert_eq!(hit(&world).entity, owner);
    let walker = world.spawn("Walker");
    world.add(walker, CharacterBody3D::default());
    world.set_spatial(walker, crate::scene::Spatial::D3(crate::scene::Transform3D { position: from, ..Default::default() }));
    world.fixed_update(1.0 / 60.0);
    assert!(count(&world) > 1);
    world.set_spatial(
        walker,
        crate::scene::Spatial::D3(crate::scene::Transform3D { position: Vec3::splat(1000.0), ..Default::default() }),
    );
    world.fixed_update(1.0 / 60.0);
    assert_eq!(count(&world), 1);
    assert_eq!(hit(&world).entity, owner);
    let falling = world.spawn("Crate");
    world.add(falling, crate::physics3d::RigidBody3D::default());
    world.set_spatial(falling, crate::scene::Spatial::D3(crate::scene::Transform3D { position: from, ..Default::default() }));
    world.fixed_update(1.0 / 60.0);
    assert!(count(&world) > 1, "an awake body needs the same nearby trunks as a character");
}

/// Include publication of the worker's result, contact selection and a full
/// physics step. Leave generation, camera placement and sampling outside.
#[test]
#[ignore = "measure on an idle machine with the fast profile"]
fn time_trunk_contacts_across_eight_cells() {
    use crate::scene::{Spatial, Transform3D};
    use std::time::Instant;

    let (_, _, stream) = scene();
    let active = stream.active.clone();
    let tiles = (-4..4)
        .map(|x| stream.source.load(Node { x, ..KEY }, Detail::Trees).tile.unwrap())
        .collect::<Vec<_>>();
    let mut world = crate::scene::World::new();
    let owner = world.spawn("Ground");
    world.add(owner, Terrain3D { vertex_colors: true, ..Default::default() });
    let walker = world.spawn("Walker");
    world.add(walker, CharacterBody3D::default());
    world.resources.insert(stream);
    world.fixed_update(1.0 / 60.0);

    let mut total = 0.0;
    let mut peak = 0.0f64;
    let mut arrivals = Vec::new();
    let mut contacts = 0;
    let mut next = 0;
    for step in 0..2048 {
        let p = Vec2::new(-512.0 + step as f32 * 0.5, 64.0);
        let ground = tiles[step / 256].part.surface_at(p).unwrap().0;
        let position = Vec3::new(p.x, ground + 1.5, p.y);
        world.set_spatial(walker, Spatial::D3(Transform3D { position, ..Default::default() }));
        let arrival = tiles.get(next).filter(|t| t.key.distance(p) <= 32.0);
        let start = Instant::now();
        if let Some(tile) = arrival {
            active.replace(&[], std::iter::once((owner, tile.clone())));
            next += 1;
        }
        world.fixed_update(1.0 / 60.0);
        let micros = start.elapsed().as_secs_f64() * 1e6;
        if arrival.is_some() {
            arrivals.push(micros);
        }
        total += micros;
        peak = peak.max(micros);
        let count = world.entity(owner).unwrap().components::<TerrainCollider3D>().count();
        contacts = contacts.max(count - next);
        assert!(active.surface(p).is_some());
    }
    assert_eq!(arrivals.len(), 8);
    assert!(contacts > 0 && contacts <= 512);
    println!("2048 steps, mean {:.2} us, peak {peak:.2} us, up to {contacts} batches, arrivals us {arrivals:.2?}", total / 2048.);
}
