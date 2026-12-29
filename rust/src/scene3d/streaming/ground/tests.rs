use super::super::{CELL, Cell, CellSource, Detail, Node, Streaming3D, World};
use super::{ActiveGround, Cover, Tile};
use crate::components3d::{Terrain3D, TerrainLayer3D};
use crate::physics3d::{Filter, Physics3D, TerrainCollider3D};
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::sync::Arc;

mod clearance;

struct Empty;

// Find a real broken edge shared by two 128 m cells, away from a bank.
fn cliff(world: &World) -> Node {
    for z in -32..32 {
        for x in -32..32 {
            let key = Node { x, z, level: 0 };
            let p = key.min();
            if (world.height(p) - world.bed_height(p)).abs() > 5.0 && world.sample(p).bank > 97.0 {
                return key;
            }
        }
    }
    panic!("no exposed cliff in survey");
}

#[test]
fn beds_run_along_the_wall_without_short_vertical_joints() {
    let land = super::Land::new(12, 4831);
    for h in 400..592 {
        let (offset, debris) = land.profile(Vec2::ZERO, h as f32);
        // A 400 m traverse along strike crosses many cells but stays
        // within the same layer of rock.
        let (other, fan) = land.profile(Vec2::new(320.0, 240.0), h as f32);
        assert!((offset - other).abs() < 0.001 && (debris - fan).abs() < 0.001);
        let (next, _) = land.profile(Vec2::ZERO, h as f32 + 192.0);
        assert!((offset - next).abs() < 0.001);
    }
}

#[test]
fn high_peaks_keep_the_carved_height_and_the_shared_edge() {
    let mut world = World::new(80, 4831);
    world.land.ledges = false;
    let mut peak = None;
    let mut wet = 0;
    for z in -32..32 {
        for x in -32..32 {
            let key = Node { x, z, level: 0 };
            let p = key.min();
            let site = world.sample(p);
            assert_eq!(site.height, world.height(p));
            assert_eq!(site.height, world.bed_height(p));
            assert!(site.slope.is_finite());
            wet += usize::from(site.water.is_some());
            if site.height > 350.0 && site.slope.length() > 1.1 && site.bank > 97.0 {
                assert_eq!(site.height, world.land.height(p));
                assert_eq!(site.slope, world.land.slope(p));
                peak = Some(key);
            }
        }
    }
    assert!(wet > 0);
    let key = peak.expect("a high ridge in the survey");
    let high = Tile::new(key, Detail::Trees, 0, &world);
    let next = Tile::new(Node { x: key.x - 1, ..key }, Detail::Groups, 0, &world);
    for i in 0..=64 {
        let q = key.min() + Vec2::Y * (2 * i) as f32;
        let y = high.part.surface_at(q).unwrap().0;
        assert!((y - next.part.surface_at(q).unwrap().0).abs() < 0.0002);
        assert!((y - world.surface(q, Detail::Trees).0).abs() < 0.0002);
    }
}

#[test]
fn rock_ledges_follow_the_same_bed_on_both_sides_of_a_cell() {
    let mut world = World::new(12, 4831);
    world.land.ledges = true;
    let key = cliff(&world);
    let p = key.min();
    let high = Tile::new(key, Detail::Trees, 0, &world);
    let next = Tile::new(Node { x: key.x - 1, ..key }, Detail::Groups, 0, &world);
    assert_eq!(high.part.at(0, 0), world.land.height(p));
    for i in 0..=64 {
        let q = p + Vec2::Y * (2 * i) as f32;
        let y = high.part.surface_at(q).unwrap().0;
        assert!((y - next.part.surface_at(q).unwrap().0).abs() < 0.0002);
        assert!((y - world.surface(q, Detail::Trees).0).abs() < 0.0002);
        if i % 4 == 0 {
            assert_eq!(high.part.at(i, 0), world.sample(q).height);
        }
    }
    let far = Tile::shore(Node { level: 2, ..key }, 0, &world);
    world.land.ledges = false;
    let before = Tile::shore(far.key, 0, &world);
    assert_eq!(far.habitat(), before.habitat());
    assert_eq!(far.part.cell(), before.part.cell());
    assert_ne!(far.part.at(0, 0), before.part.at(0, 0));
}

#[test]
fn rock_ledges_leave_water_and_rooted_ground_alone() {
    let mut world = World::new(12, 4831);
    let mut fans = 0;
    let mut ledges = 0;
    for z in -40..40 {
        for x in -40..40 {
            let p = Vec2::new(x as f32, z as f32) * 103.0;
            world.land.ledges = false;
            let old = world.sample(p);
            world.land.ledges = true;
            let (site, rock) = world.sample_rock(p);
            assert_eq!(world.height(p), site.height);
            assert_eq!((old.trees, old.bushes, old.understory), (site.trees, site.bushes, site.understory));
            assert_eq!((old.bank, old.water), (site.bank, site.water));
            let delta = (old.height - site.height).abs();
            assert!(delta <= 29.001);
            if old.height <= 320.0 || old.slope.length() <= 1.36 || old.bank <= 48.0 {
                assert_eq!(delta, 0.0);
                assert_eq!(rock.talus, 0.0);
            }
            if delta > 0.0 {
                assert_eq!((site.trees, site.bushes, site.understory), (0.0, 0.0, 0.0));
                assert!(world.land.rock_slope(p, site.slope, rock).is_finite());
            }
            fans += usize::from(rock.talus > 0.0);
            ledges += usize::from(delta >= 5.0);
        }
    }
    assert!(fans > 0 && ledges > 0, "{fans} fans and {ledges} ledges");
    for bank in [-1.0, 0.0, 24.0, 48.0] {
        let (y, rock) = world.land.relief(Vec2::ZERO, bank, 550.0, || Vec2::X * 2.5);
        assert_eq!((y, rock.talus), (550.0, 0.0));
    }
}

#[test]
#[ignore = "time terrain preparation on a quiet worker"]
fn rock_ledges_tile_cost() {
    use std::{hint::black_box, time::Instant};
    let mut world = World::new(12, 4831);
    world.land.ledges = true;
    let key = cliff(&world);
    for (node, detail) in [
        (Node { x: 3, z: 2, level: 0 }, Detail::Groups),
        (key, Detail::Groups),
        (key, Detail::Trees),
        (Node { level: 2, ..key }, Detail::Canopy),
    ] {
        let mut times = [[0.0; 15]; 2];
        for i in 0..=15 {
            for on in [i % 2, 1 - i % 2] {
                world.land.ledges = on == 1;
                let start = Instant::now();
                black_box(Tile::new(node, detail, 0, &world));
                if i != 0 {
                    times[on][i - 1] = start.elapsed().as_secs_f64() * 1000.0;
                }
            }
        }
        let [off, on] = times.map(|mut row| {
            row.sort_by(f64::total_cmp);
            row[7]
        });
        eprintln!("{node:?} {detail:?} tile median ms off {off:.3}, on {on:.3}, added {:+.3}", on - off);
    }
}

impl CellSource for Empty {
    fn roots(&self) -> Vec<Node> {
        vec![]
    }
    fn count(&self) -> u64 {
        0
    }
    fn load(&self, _: Node, _: Detail) -> Cell {
        Cell::default()
    }
}

#[test]
fn collision_and_ground_queries_follow_the_published_cell() {
    let mut scene = crate::scene::World::new();
    let owner = scene.spawn("Ground");
    scene.add(owner, Terrain3D { vertex_colors: true, ..Default::default() });
    scene.add(owner, TerrainLayer3D::default());
    let active = ActiveGround::default();
    scene.resources.insert(Streaming3D { active: active.clone(), names: vec![], source: Arc::new(Empty) });
    scene.fixed_update(1.0 / 60.0);
    let key = Node { x: -1, z: 0, level: 0 };
    let world = World::new(12, 4831);
    let tile = Arc::new(Tile::new(key, Detail::Trees, 0, &world));
    let p = Vec2::new(-32.7, 55.6);
    assert!(active.surface(p).is_none());
    active.replace(&[], std::iter::once((owner, tile.clone())));
    scene.fixed_update(1.0 / 60.0);
    let (y, _) = world.surface(p, Detail::Trees);
    assert_eq!(active.surface(p), tile.part.surface_at(p));
    for edge in [Vec2::new(0.0, 12.0), Vec2::new(-47.0, CELL), Vec2::new(0.0, CELL)] {
        assert_eq!(active.surface(edge), tile.part.surface_at(edge));
    }
    assert!(active.surface(Vec2::new(0.01, 12.0)).is_none());
    let from = Vec3::new(p.x, y + 12.0, p.y);
    let physics = scene.resources.get::<Physics3D>().unwrap();
    let hit = physics.raycast(from, Vec3::NEG_Y, 24.0, Filter::default()).unwrap();
    assert_eq!(hit.entity, owner);
    assert!((hit.point.y - y).abs() < 0.001);
    assert!(Terrain3D::under(&scene, owner, hit.point).is_some());
    assert!(Terrain3D::asked(&scene, owner).is_some());
    active.replace(&[key], std::iter::empty());
    scene.fixed_update(1.0 / 60.0);
    assert!(active.surface(p).is_none());
    assert_eq!(scene.entity(owner).unwrap().components::<TerrainCollider3D>().count(), 0);
}

#[test]
#[ignore = "report rock placements from a local streaming project"]
fn survey_cliff_scans() {
    use super::super::Biome;
    use std::{env, fs};
    let cells = fs::read(env::var_os("HORIZON_STREAMING").unwrap()).unwrap();
    let windows = fs::read_to_string(env::var_os("CLIFF_WINDOWS").unwrap()).unwrap();
    let biome: Biome = serde_json::from_slice(&cells).unwrap();
    assert!(!biome.cover.cliffs.is_empty());
    let scans = biome.cover.cliffs.clone();
    let config = biome.streaming().unwrap();
    for line in windows.lines() {
        let mut values = line.split(',');
        let x = values.next().unwrap().parse().unwrap();
        let z = values.next().unwrap().parse().unwrap();
        let detail = match values.next().unwrap() {
            "near" => Detail::Trees,
            "group" => Detail::Groups,
            "crown" => Detail::Crowns(0),
            _ => panic!("expected near, group or crown"),
        };
        let cell = config.source.load(Node { x, z, level: 0 }, detail);
        for plant in cell.plants {
            if let Some(scan) = scans.iter().position(|scan| scan.template == plant.template) {
                let at = plant.transform.translation;
                let basis = plant.transform.matrix3.to_cols_array();
                let columns = basis.map(|v| v.to_string()).join(",");
                println!("rock,{x},{z},{scan},{},{},{},{columns}", at.x, at.y, at.z);
            }
        }
    }
}

#[test]
fn rock_scan_has_one_transform_for_drawing_roots_queries_and_collision() {
    use super::super::Placement;
    let cover: Cover = serde_json::from_str(r#"{"cliffs":[{
        "template":1,"positions":[[-0.44,-0.35,0.08],[0.44,-0.35,0.08],[0.0,0.42,0.08]],"indices":[[0,1,2]]
    }]}"#).unwrap();
    assert!(cover.valid(2));
    assert!(!cover.valid(1));
    let invalid: Cover = serde_json::from_str(r#"{"cliffs":[{
        "template":1,"positions":[[0.0,0.0,0.0]],"indices":[[0,1,2]]
    }]}"#).unwrap();
    assert!(!invalid.valid(2));
    let world = World::new(12, 4831);
    let key = Node { x: -40, z: 2, level: 0 };
    let mut tile = Tile::new(key, Detail::Trees, 0, &world);
    let original = tile.shape;
    let mut plants = Vec::new();
    tile.add_cliffs(&cover.cliffs, &world, 0, &mut plants, |_, _| Vec::new());
    assert_ne!(tile.shape, original);
    // The centre stays on the active triangle at each level. The same
    // slabs remain in place while the tree detail changes around them.
    let slabs = |items: &[Placement]| {
        items.iter()
            .filter(|item| item.transform.matrix3.x_axis.length() > 19.9)
            .map(|item| (item.transform.translation.xz(), item.transform.matrix3))
            .collect::<Vec<_>>()
    };
    let walls = slabs(&plants);
    assert!(!walls.is_empty());
    assert_eq!(walls.len(), plants.len());
    assert!(walls.iter().all(|(_, m)| m.x_axis.length() <= 40.001));
    for detail in [Detail::Groups, Detail::Crowns(0)] {
        let mut next = Tile::new(key, detail, 0, &world);
        let mut items = Vec::new();
        next.add_cliffs(&cover.cliffs, &world, 0, &mut items, |_, _| Vec::new());
        assert_eq!(slabs(&items), walls);
        assert!(next.faces.is_none());
    }
    let top = plants.iter().find_map(|face| {
        let point = face.transform.transform_point3(Vec3::new(0.0, 0.0, 0.08));
        let base = tile.part.surface_at(point.xz())?.0;
        let (y, _) = tile.faces.as_ref()?.above(point.xz(), base)?;
        (point.y > base + 0.1 && (point.y - y).abs() < 0.002).then_some(point)
    }).expect("an exposed triangle");
    let mut replay = Tile::new(key, Detail::Trees, 0, &world);
    let mut cover_and_scans = vec![Placement { template: 2, transform: glam::Affine3::from_translation(top), tint: u32::MAX }];
    replay.add_cliffs(&cover.cliffs, &world, 1, &mut cover_and_scans, |_, _| Vec::new());
    assert_eq!(plants, cover_and_scans);
    assert_eq!(replay.shape, tile.shape);
    let mut occupied = Tile::new(key, Detail::Trees, 0, &world);
    let mut excluded = Vec::new();
    occupied.add_cliffs(&cover.cliffs, &world, 0, &mut excluded, |_, _| {
        plants.iter().map(|place| place.transform.translation.xz()).collect()
    });
    assert!(excluded.is_empty());
    assert_eq!(occupied.shape, original);

    let mut scene = crate::scene::World::new();
    let owner = scene.spawn("Ground");
    scene.add(owner, Terrain3D { vertex_colors: true, ..Default::default() });
    scene.add(owner, TerrainLayer3D::default());
    let active = ActiveGround::default();
    scene.resources.insert(Streaming3D { active: active.clone(), names: vec![], source: Arc::new(Empty) });
    scene.fixed_update(1.0 / 60.0);
    active.replace(&[], std::iter::once((owner, Arc::new(tile))));
    scene.fixed_update(1.0 / 60.0);
    let (y, _) = active.surface(top.xz()).unwrap();
    assert!((y - top.y).abs() < 0.002);
    assert_eq!(active.shares(top), Some([0.0, 0.0, 0.0, 1.0]));
    let physics = scene.resources.get::<Physics3D>().unwrap();
    let hit = physics.raycast(top + Vec3::Y * 8.0, Vec3::NEG_Y, 16.0, Filter::default()).unwrap();
    assert_eq!(hit.entity, owner);
    assert!((hit.point.y - y).abs() < 0.003);
}

#[test]
fn streamed_mesh_and_grass_follow_the_same_grid_and_diagonals() {
    let source = World::new(12, 4831);
    let key = Node { x: -2, z: -3, level: 0 };
    let tile = Tile::new(key, Detail::Trees, 0, &source);
    let coarse = Tile::shore(key, 0, &source);
    assert_eq!(tile.habitat().len(), 17 * 17);
    assert_eq!(tile.habitat(), coarse.habitat());
    assert!(coarse.grass.is_none());
    let distant = coarse.mesh();
    let colors = distant.colors.as_ref().expect("streamed terrain layer weights");
    let groups = Tile::new(key, Detail::Groups, 0, &source);
    let tufts = groups.grass.as_ref().unwrap();
    let blades = tile.grass.as_ref().unwrap();
    assert_eq!((tufts.size, tufts.spacing), ([17, 17], 8.0));
    for i in 0..17 * 17 {
        let j = (i / 17 * 65 + i % 17) * 4;
        assert_eq!(tufts.samples[i] >> 16, blades.samples[j] >> 16);
        let trees = tile.habitat()[i].x.clamp(0.0, 1.0);
        assert_eq!(tufts.samples[i] >> 28, (15.0 * trees).round() as u32);
        assert_eq!(colors[i][3], (tufts.samples[i] >> 16) as u8);
        let p = distant.positions[i].xz();
        let slope = source.sample(p).slope;
        let normal = Vec3::new(-slope.x, 1.0, -slope.y).normalize();
        assert!(distant.normals[i].distance(normal) < 1.0e-5);
    }
    let mesh = tile.mesh();
    let field = tile.grass.as_ref().unwrap();
    let n = field.size[0] as usize;
    for i in 0..n * n {
        let p = mesh.positions[i];
        let y = field.low + (field.samples[i] & 65535) as f32 / 65535.0 * field.range;
        assert!((y - p.y).abs() <= field.range / 65535.0 + 0.0001);
        assert!((source.surface(p.xz(), Detail::Trees).0 - p.y).abs() < 0.0001);
        let (x, z) = (i % n, i / n);
        if x + 1 < n && z + 1 < n {
            assert_eq!((field.samples[n * n + i / 32] >> (i % 32)) & 1, u32::from(tile.part.is_rising(z, x)));
        }
        let weights = tile.shares(p.xz()).unwrap();
        let selected = weights[field.under[i] as usize];
        assert!(weights.iter().all(|&w| w <= selected + 0.00001));
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 0.00001);
    }
    let cooked = tile.cook().unwrap();
    assert_eq!(cooked.header.source_triangles, mesh.indices.len() as u64);
    assert!(!cooked.pages.is_empty());
    let cover = Cover { flowers: vec![1, 2], grass: Some(3), fern: Some(4), deadwood: Some(5), rocks: vec![6], ..Default::default() };
    let scatter = |tile: &Tile| {
        let mut out = vec![];
        tile.scatter(&cover, &source, &mut out);
        out
    };
    let first = scatter(&tile);
    assert!(!first.is_empty());
    for plant in &first {
        let [_, _, soil, rock] = tile.shares(plant.transform.translation.xz()).unwrap();
        if cover.rocks.contains(&plant.template) {
            assert!(rock > 0.0);
        } else {
            assert!(soil <= 0.58 && rock <= 0.55);
        }
    }
    assert_eq!(first, scatter(&Tile::new(key, Detail::Trees, 0, &source)));
}

#[test]
fn distant_blocks_keep_their_positions_when_the_hillside_subdivides() {
    let world = World::new(12, 4831);
    let cover = Cover { rocks: vec![4, 5], grass: Some(6), flowers: vec![7], ..Default::default() };
    let scatter = |tile: &Tile| {
        let mut batch = Vec::new();
        tile.scatter(&cover, &world, &mut batch);
        batch
    };
    let mut seen = 0;
    for z in -5..5 {
        for x in -5..5 {
            let key = Node { x, z, level: 0 };
            let tile = Tile::new(key, Detail::Canopy, 0, &world);
            let distant = scatter(&tile);
            if distant.is_empty() {
                continue;
            }
            let groups = scatter(&Tile::new(key, Detail::Groups, 0, &world));
            for rock in distant {
                let p = rock.transform.translation;
                assert!(cover.rocks.contains(&rock.template));
                assert!(groups.contains(&rock));
                assert!(rock.transform.matrix3.y_axis.length() <= 6.5);
                assert!(tile.shares(p.xz()).unwrap()[3] > 0.0);
                assert!(p.y < tile.part.surface_at(p.xz()).unwrap().0);
                seen += 1;
            }
            if seen >= 4 {
                return;
            }
        }
    }
    panic!("only {seen} distant boulders in the survey");
}

#[test]
fn neighbouring_tiles_emit_each_root_once_and_respect_wet_ground() {
    let world = World::new(12, 4831);
    let cover = Cover {
        flowers: vec![0, 1],
        fern: Some(2),
        small_fern: Some(3),
        litter: Some(4),
        deadwood: Some(5),
        grass: Some(6),
        ..Default::default()
    };
    assert!(cover.valid(7));
    assert!(!Cover { litter: Some(7), ..Cover::default() }.valid(7));
    assert!(!Cover { small_fern: Some(7), ..Cover::default() }.valid(7));
    let mut seen = std::collections::HashSet::new();
    let mut kinds = [0; 7];
    for x in -4..4 {
        let key = Node { x, z: -1, level: 0 };
        let tile = Tile::new(key, Detail::Trees, 0, &world);
        let mut batch = Vec::new();
        tile.scatter(&cover, &world, &mut batch);
        for plant in batch {
            let p = plant.transform.translation.xz();
            assert!(p.cmpge(key.min()).all() && p.cmplt(key.min() + Vec2::splat(CELL)).all());
            assert!(seen.insert((p.x.to_bits(), p.y.to_bits())));
            let site = world.sample(p);
            assert!(site.bank >= 2.4);
            if matches!(plant.template, 4 | 5) {
                assert!(site.trees > 0.52);
            }
            kinds[plant.template] += 1;
        }
    }
    assert!(kinds[0] + kinds[1] > 0 && kinds[2] + kinds[3] > 0 && kinds[4] > 0 && kinds[6] > 0, "{kinds:?}");
}

#[test]
fn exposed_roots_share_the_trunk_position_and_the_plane_under_it() {
    let cover = Cover { roots: Some(3), ..Default::default() };
    assert!(!cover.valid(3));
    assert!(cover.valid(4));
    let slope = Vec2::new(0.2, -0.35);
    let mut found = 0;
    for i in -64..64 {
        let p = Vec3::new(i as f32 + 0.29, 25.0, -3.3);
        assert!(cover.root(p, slope, 0.5, 0.62, 73).is_none());
        let Some(root) = cover.root(p, slope, 4.0, 0.62, 73) else { continue };
        found += 1;
        assert_eq!(root.template, 3);
        assert_eq!(root.transform.translation.xz(), p.xz());
        assert!(root.transform.translation.y < p.y);
        let basis = root.transform.matrix3;
        for axis in [basis.x_axis, basis.z_axis] {
            assert!((axis.y - slope.dot(axis.xz())).abs() < 0.00001);
        }
    }
    assert!(found > 0);
}

#[test]
fn marsh_stems_follow_shallow_water_and_belong_to_one_tile() {
    let world = World::new(80, 4831);
    let cover = Cover { reeds: Some(1), sedge: Some(2), cattail: Some(3), ..Default::default() };
    assert!(cover.valid(4));
    assert!(!cover.valid(3));
    let waters = world.network.cells(Node { x: -40, z: -40, level: 7 });
    let lake = waters.iter().find(|w| w.is_disc).unwrap();
    let shore = lake.position.xz() + Vec2::X * (0.5 * lake.size.x);
    let cell = (shore / CELL).floor().as_ivec2();
    let mut seen = std::collections::HashSet::new();
    for x in cell.x - 1..=cell.x + 1 {
        let key = Node { x, z: cell.y, level: 0 };
        let tile = Tile::new(key, Detail::Trees, 0, &world);
        let mut batch = vec![];
        tile.scatter(&cover, &world, &mut batch);
        for plant in batch {
            let p = plant.transform.translation.xz();
            assert!(p.cmpge(key.min()).all() && p.cmplt(key.min() + Vec2::splat(CELL)).all());
            assert!(seen.insert((p.x.to_bits(), p.y.to_bits())));
            let site = world.sample(p);
            assert!((-0.65..3.8).contains(&site.bank));
            assert!((-0.31..0.87).contains(&site.bank_height));
            if plant.template == 2 {
                assert!(site.bank_height > 0.0);
            }
        }
    }
    assert!(!seen.is_empty());
}

#[test]
fn light_and_materials_agree_across_fine_and_coarse_edges() {
    let world = World::new(12, 4831);
    let key = Node { x: -2, z: -3, level: 0 };
    let tile = Tile::new(key, Detail::Trees, 0, &world);
    let fine = tile.mesh();
    for east in [false, true] {
        let neighbour = if east { Node { x: key.x + 1, ..key } } else { Node { z: key.z + 1, ..key } };
        let other = Tile::new(neighbour, Detail::Groups, 0, &world);
        let coarse = other.mesh();
        for i in 0..=64 {
            let index = if east { 65 * i + 64 } else { 65 * 64 + i };
            let p = fine.positions[index].xz();
            let start = (i / 4).min(15);
            let step = if east { 17 } else { 1 };
            let packed = |tile: &Tile, i: usize| tile.grass.as_ref().unwrap().samples[i];
            for (shift, mask) in [(16, 255u32), (24, 15), (28, 15)] {
                let channel = |tile: &Tile, i| ((packed(tile, i) >> shift) & mask) as f32;
                let a = channel(&other, start * step);
                let b = channel(&other, (start + 1) * step);
                let expected = a + (b - a) * (i - start * 4) as f32 * 0.25;
                assert!((channel(&tile, index) - expected).abs() <= 1.0);
            }
            let a = coarse.normals[start * step];
            let b = coarse.normals[(start + 1) * step];
            let expected = a.lerp(b, (i - start * 4) as f32 * 0.25).normalize();
            assert!(fine.normals[index].distance(expected) < 1.0e-5);
            for (a, b) in tile.shares(p).unwrap().into_iter().zip(other.shares(p).unwrap()) {
                assert!((a - b).abs() <= 3.0 / 255.0);
            }
        }
    }
}

#[test]
fn worker_count_does_not_change_the_terrain_or_cover() {
    use rayon::prelude::*;

    let cover = Cover { flowers: vec![1, 2], grass: Some(3), fern: Some(4), deadwood: Some(5), rocks: vec![6], ..Default::default() };
    for seed in [73, 4831] {
        let world = World::new(12, seed);
        let build = |threads| {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                (-4..4)
                    .into_par_iter()
                    .map(|x| {
                        let key = Node { x, z: -1, level: 0 };
                        let tile = Tile::new(key, Detail::Trees, 0, &world);
                        let mut plants = Vec::new();
                        tile.scatter(&cover, &world, &mut plants);
                        (tile, plants)
                    })
                    .collect::<Vec<_>>()
            })
        };
        let single = build(1);
        let parallel = build(8);
        for ((tile, plants), (other, batch)) in single.iter().zip(&parallel) {
            assert!(tile == other && plants == batch, "different results at {:?} for seed {seed}", tile.key);
        }
    }
}

#[test]
fn carved_beds_cross_cell_edges_and_terminate_in_lakes() {
    for seed in [0, 73, 4831] {
        let source = World::new(80, seed);
        let waters = source.network.cells(Node { x: -40, z: -40, level: 7 });
        let mut crossings = 0;
        for river in &waters {
            let Some(cuts) = &river.river else { continue };
            for pair in cuts.windows(2) {
                let [from, to] = [pair[0].middle, pair[1].middle];
                assert!(from.y >= to.y);
                let p = from.xz();
                if pair[0].gone < 64.0 {
                    continue;
                }
                let line = (p / CELL).round() * CELL;
                let delta = (p - line).abs();
                if delta.min_element() > 0.001 {
                    continue;
                }
                let edge = if delta.x < delta.y { Vec2::new(line.x, p.y) } else { Vec2::new(p.x, line.y) };
                let fine = source.surface(edge, Detail::Trees).0;
                let coarse = source.surface(edge, Detail::Groups).0;
                assert!((fine - coarse).abs() < 0.0001);
                let site = source.sample(edge);
                assert!(site.water.is_some_and(|level| fine <= level + 0.001));
                crossings += 1;
            }
            let end = cuts.last().unwrap().middle;
            assert!(
                waters
                    .iter()
                    .any(|lake| lake.is_disc && lake.position.y == end.y && lake.position.xz().distance(end.xz()) < lake.size.x * 0.5)
            );
        }
        assert!(crossings > 0);
    }
}
