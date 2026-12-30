use super::*;
use crate::components3d::{AssetPath, TerrainHeights3D};
use crate::physics3d::TerrainCollider3D;
use crate::terrain::Heights;
use std::time::{Duration, Instant};

fn scene(side: u32) -> Arc<SceneSpec> {
    let text = format!(
        r#"scene 3d
entity Eye {{ Camera3D view {{}} }}
entity Land {{
    Terrain3D ground {{ heights: "terrain/Island", cell: 2, size: ({side}, {side}) }},
    Streaming3D streaming {{ distance: 128 }},
}}
entity Gate {{ position: (900, 2, 0), PrototypeBlock3D block {{ size: (2, 4, 8) }} }}
entity Sun {{ DirectionalLight3D sun {{}} }}
"#
    );
    Arc::new(SceneSpec::parse(&text).unwrap())
}

#[test]
fn small_documents_keep_the_original_spawn() {
    let mut file = scene(1024);
    Arc::make_mut(&mut file).entities[2]
        .transform3d
        .as_mut()
        .unwrap()
        .position = Some(Vec3::ZERO);
    let cut = plan(&file, &ScriptUses::default());
    assert!(!cut.streamed);
    assert!(cut.cells.is_empty());
    let mut world = World::new();
    let report = apply(
        &mut world,
        &file,
        &Registry::standard(),
        None,
        &ScriptUses::default(),
    );
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(report.spawned, file.entity_count());
    assert!(cells(&world).is_empty());
}

#[test]
fn four_kilometres_use_one_owner_per_piece() {
    let file = scene(4096);
    let cut = plan(&file, &ScriptUses::default());
    assert!(cut.streamed);
    assert_eq!(cut.keys(&[1]).len(), 1024);
    assert_eq!(cut.cells.len(), 1024);
    assert_eq!(cut.decision(&[0]).unwrap().loading, Loading::Always);
    assert_eq!(cut.decision(&[2]).unwrap().loading, Loading::Near);
    assert_eq!(cut.decision(&[3]).unwrap().loading, Loading::Always);
    for (key, entries) in cut.entries {
        let area = entries[0].section.unwrap();
        assert_eq!(area, Area::of_piece(IVec2::new(key.x, key.z)));
    }
}

#[test]
fn adding_a_height_edit_layer_leaves_the_same_streamed_sections() {
    let file = scene(4096);
    let plain = plan(&file, &ScriptUses::default());
    let mut layered = (*file).clone();
    layered.entities[1].components.push(ComponentSpec {
        name: "crater".into(), type_name: "TerrainEditLayer3D".into(),
        properties: vec![("heights".into(), Value::String("terrain/Crater".into()))], quoted: vec![],
    });
    let layered = plan(&layered, &ScriptUses::default());
    assert!(layered.streamed);
    assert_eq!(layered.decision(&[1]).unwrap().loading, plain.decision(&[1]).unwrap().loading);
    assert_eq!(layered.keys(&[1]), plain.keys(&[1]));
    for &key in plain.keys(&[1]) {
        assert_eq!(layered.sections(&[1], key).collect::<Vec<_>>(), plain.sections(&[1], key).collect::<Vec<_>>());
    }
}

#[test]
fn the_streamed_proxy_and_runtime_choose_the_same_height_stack() {
    const BASE: &str = "terrain/Island";
    let extra = (0..8).map(|index| format!("TerrainEditLayer3D extra_{index} {{ heights: \"terrain/Layer{index}\" }},"))
        .collect::<Vec<_>>().join("\n");
    let text = format!(r#"scene 3d
entity Land {{
    Terrain3D ground {{ heights: "{BASE}", size: (4096, 4096) }},
    TerrainEditLayer3D disabled {{ heights: "terrain/Disabled", enabled: false }},
    TerrainEditLayer3D zero {{ heights: "terrain/Zero", strength: 0 }},
    TerrainEditLayer3D first {{ heights: "terrain/First", strength: 2 }},
    {extra}
}}
"#);
    let spec = SceneSpec::parse(&text).unwrap();
    let mut world = World::new();
    let report = spec.apply(&mut world, &Registry::standard());
    assert!(report.is_clean(), "{report:?}");
    let land = world.find("Land").unwrap();
    let entity = world.entity(land).unwrap();
    let runtime = world.get::<crate::components3d::Terrain3D>(land).unwrap().look_for(entity).unwrap();
    let proxy = proxy::terrain_stack(&spec.entities[0], BASE).unwrap();
    assert_eq!(proxy.key(), runtime.path);
    assert_eq!(proxy.layers.len(), 7);
    assert!(proxy.layers.contains(&(AssetPath::new("terrain/First"), 1.0)));
    assert!(!proxy.layers.iter().any(|(path, _)| matches!(path.as_str(), "terrain/Disabled" | "terrain/Zero" | "terrain/Layer6" | "terrain/Layer7")));
}

#[test]
fn a_wide_object_survives_a_complete_parent_over_the_same_ground() {
    let mut file = scene(4096);
    let gate = &mut Arc::make_mut(&mut file).entities[2];
    let Value::Vector(size) = &mut gate.components[0].properties[0].1 else {
        panic!("expected a block size");
    };
    size[0] = 2400.;
    let cut = plan(&file, &ScriptUses::default());
    let key = cut.keys(&[2])[0];
    assert_eq!(
        key,
        Key {
            x: 7,
            z: 0,
            level: 0
        }
    );
    let leaf = cut.cells.iter().find(|c| c.key == key).unwrap();
    assert!(leaf.max.x - leaf.min.x >= 2400.);
    let parents = cut.proxy_branch(key);
    assert_eq!(parents.len(), 4);
    for parent in parents {
        let group = branches::joined(&cut.entries, parent);
        assert_eq!(group.iter().filter(|e| e.group.root == 2).count(), 1);
    }
}

#[test]
fn changing_one_gate_replaces_only_its_branch() {
    let mut file = scene(4096);
    let cut = plan(&file, &ScriptUses::default());
    let branch = cut.proxy_branch(cut.keys(&[2])[0]);
    assert_eq!(branch.len(), 4);
    let other = Key {
        x: -8,
        z: 0,
        level: 3,
    };
    let mut keys = branch.clone();
    keys.push(other);
    let mut grids = TerrainHeights3D::default();
    grids.sculpt(&AssetPath::new("terrain/Island"), &Heights::new(2.), None);
    let snapshot = height_grids(&file, &grids);
    let cook = |scene: &SceneSpec, keys: &[Key]| {
        cook_cells_with_grids(scene, &cut, keys, &snapshot, &|| true, &HashMap::new())
    };
    let mut preview = cook(file.as_ref(), &keys);
    let mut world = World::new();
    show_proxies(&mut world, &preview, &keys);
    let old = world.resources.get::<Display>().unwrap().meshes.clone();
    Arc::make_mut(&mut file).entities[2]
        .transform3d
        .as_mut()
        .unwrap()
        .position = Some(Vec3::new(900., 8., 0.));
    preview.take(cook(file.as_ref(), &branch));
    show_proxies(&mut world, &preview, &keys);
    let new = &world.resources.get::<Display>().unwrap().meshes;
    assert!(Arc::ptr_eq(
        old[&other].ground.as_ref().unwrap(),
        new[&other].ground.as_ref().unwrap()
    ));
    for key in branch {
        let before = old[&key].ground.as_ref().unwrap();
        let after = new[&key].ground.as_ref().unwrap();
        assert!(after.collision.positions.is_empty());
        assert!(after.collision.indices.is_empty());
        assert!(!Arc::ptr_eq(before, after));
        assert!(before.page_data != after.page_data);
    }
}

#[test]
fn a_rotated_field_never_duplicates_a_triangle() {
    let mut file = scene(4096);
    let t = Arc::make_mut(&mut file).entities[1]
        .transform3d
        .as_mut()
        .unwrap();
    t.rotation = Some(Vec3::Y * 37.);
    let c = &mut Arc::make_mut(&mut file).entities[1].components[0];
    c.properties
        .iter_mut()
        .find(|(k, _)| k == "cell")
        .unwrap()
        .1 = Value::Number(0.5);
    let cut = plan(&file, &ScriptUses::default());
    let mut places = HashSet::new();
    for entry in cut.entries.values().flatten() {
        if let Some(patch) = entry.section {
            for p in Area::new(patch.min, patch.max - 1).squares(PIECE) {
                assert!(places.insert(p));
            }
        }
    }
    assert_eq!(places.len(), 128 * 128);
}

#[test]
fn a_move_waits_for_the_ground_and_does_not_move_the_camera() {
    let file = scene(2048);
    let mut world = World::new();
    let registry = Registry::standard();
    let report = apply(&mut world, &file, &registry, None, &ScriptUses::default());
    assert!(report.is_clean(), "{report:?}");
    assert!(world.find("Gate").is_none());
    let camera = world.find("Eye").unwrap();
    let terrain = AssetPath::new("terrain/Island");
    world
        .resources
        .get_or_default::<TerrainHeights3D>()
        .sculpt(&terrain, &Heights::new(2.), None);
    world.fixed_update(1. / 60.);
    let loaded = stats(&world).loaded;
    assert!(loaded > 0 && loaded < 32);
    let colliders = |world: &World| {
        world
            .iter()
            .map(|(_, e)| e.components::<TerrainCollider3D>().count())
            .sum::<usize>()
    };
    assert_eq!(colliders(&world), loaded);
    let destination = Vec3::new(900., 4., 0.);
    let ticket = load_around(&mut world, destination);
    assert_eq!(ready(&world, ticket), None);
    let start = Instant::now();
    while ready(&world, ticket).is_none() {
        assert!(start.elapsed() < Duration::from_secs(15));
        update(&mut world, &registry, None);
        world.fixed_update(1. / 60.);
        std::thread::yield_now();
    }
    assert_eq!(ready(&world, ticket), Some(true));
    assert_eq!(world.world_matrix(camera).unwrap().translation.x, 0.);
    for _ in 0..3 {
        update(&mut world, &registry, None);
    }
    assert!(world.find("Gate").is_some());
    assert!(world.set_world_matrix(camera, Affine3::from_translation(destination)));
    update(&mut world, &registry, None);
    world.fixed_update(1. / 60.);
    assert_eq!(colliders(&world), stats(&world).loaded);
    assert_eq!(ready(&World::new(), ticket), Some(false));
    let outside = load_around(&mut world, Vec3::splat(4000.));
    assert_eq!(ready(&world, outside), Some(false));
}

#[test]
fn editor_replaces_the_entire_visible_set() {
    let file = scene(2048);
    let mut cut = plan(&file, &ScriptUses::default());
    let key = cut.cells[0].key;
    cut.entries.retain(|&k, _| k == key);
    let cooked = cook_proxies(&file, &cut);
    let mut world = World::new();
    show_proxies(&mut world, &cooked, &[key]);
    let display = world.resources.get::<Display>().unwrap();
    assert!(display.bytes > 0);
    let revision = display.revision;
    show_proxies(&mut world, &cooked, &[key]);
    assert_eq!(world.resources.get::<Display>().unwrap().revision, revision);
    show_proxies(&mut world, &cooked, &[]);
    assert_eq!(world.resources.get::<Display>().unwrap().bytes, 0);
}

/// Run the same native registry against an ordinary project. No GPU or
/// renderer is required. This checks cell ownership and the physics surface.
/// The player's frame log is the separate timing and memory measurement.
#[test]
#[ignore = "requires HORIZON_CELL_SCENE pointing to a large scene document"]
fn travel_through_an_authored_level() {
    use crate::physics3d::{Filter, Physics3D};
    let path = std::env::var_os("HORIZON_CELL_SCENE").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let file = Arc::new(SceneSpec::parse(&text).unwrap());
    let mut world = World::new();
    let registry = Registry::standard();
    let uses = ScriptUses::default();
    let cut = plan(&file, &uses);
    let land = file
        .entities
        .iter()
        .flat_map(|e| &e.components)
        .find(|c| c.type_name == "Terrain3D")
        .unwrap();
    let path = AssetPath::new(field(land, "heights").unwrap().as_str().unwrap());
    let grid = Heights::new(number(land, "cell", 0.5));
    let start = Instant::now();
    let report = apply(&mut world, &file, &registry, None, &uses);
    assert!(report.is_clean(), "{report:?}");
    let elapsed = start.elapsed();
    world
        .resources
        .get_or_default::<TerrainHeights3D>()
        .sculpt(&path, &grid, None);
    let eye = world
        .iter()
        .find_map(|(id, e)| {
            e.components::<crate::components3d::Camera3D>()
                .next()
                .map(|_| id)
        })
        .unwrap();
    eprintln!(
        "{} entities, {} cells, {} initial roots, {} near cells, apply {elapsed:?}",
        file.entity_count(),
        cut.cells.len(),
        world.roots().len(),
        stats(&world).loaded
    );
    world.fixed_update(1. / 60.);
    if !cut.streamed {
        assert_eq!(file.entity_count(), report.spawned);
        return;
    }
    assert!(report.spawned < file.entity_count());
    let tick = |world: &mut World, x: f32, z: f32| {
        world.set_world_matrix(eye, Affine3::from_translation(Vec3::new(x, 8., z)));
        update(world, &registry, None);
        world.fixed_update(1. / 60.);
        let physics = world.resources.get::<Physics3D>().unwrap();
        for step in [Vec2::ZERO, Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y] {
            let p = Vec2::new(x, z) + step * 63.99;
            if p.cmpgt(cut.bounds.min).all() && p.cmplt(cut.bounds.max).all() {
                let hit = physics.raycast(
                    Vec3::new(p.x, 100., p.y),
                    Vec3::NEG_Y,
                    200.,
                    Filter::default(),
                );
                assert!(hit.is_some(), "absent collider at {p}");
            }
        }
        let status = stats(world);
        assert_eq!(status.failed, 0);
        status
    };
    let settle = |world: &mut World, x: f32| {
        let start = Instant::now();
        let ticket = load_around(world, Vec3::new(x, 8., 12.));
        loop {
            let status = tick(world, x, 12.);
            if ready(world, ticket) == Some(true) && status.waiting == 0 {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(120),
                "waiting at {x} {status:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let mut peak = settle(&mut world, 0.).loaded;
    let limit = (cut.bounds.max.x - 1.).min(2000.);
    for (mode, distance, speed) in [
        ("walk", 300_f32, 6_f32),
        ("drive", 2000., 50.),
        ("flight", 4000., 250.),
    ] {
        let half = (distance / 2.).min(limit);
        settle(&mut world, -half);
        let steps = (2. * half / speed * 60.).ceil() as usize;
        for i in 1..=steps {
            let x = half * (2. * i as f32 / steps as f32 - 1.);
            peak = peak.max(tick(&mut world, x, 12.).loaded);
        }
        eprintln!("{mode} {} m over {steps} steps, peak {peak}", 2. * half);
    }
    let target = Vec3::new(-limit, 5., 12.);
    let ticket = load_around(&mut world, target);
    let start = Instant::now();
    while ready(&world, ticket).is_none() {
        tick(&mut world, limit, 12.);
        assert!(start.elapsed() < Duration::from_secs(45));
    }
    assert_eq!(ready(&world, ticket), Some(true));
    tick(&mut world, target.x, target.z);
    settle(&mut world, -2.);
    // End the teleport before measuring repeated crossings. The benchmark
    // drives the simulation much faster than the background worker.
    let footprint = |world: &World| {
        let s = stats(world);
        (s.loaded, s.main_bytes, s.gpu_bytes, world.roots().len())
    };
    let mut before = footprint(&world);
    let mut stable = Instant::now();
    let start = Instant::now();
    while stable.elapsed() < Duration::from_millis(500) {
        tick(&mut world, -2., 12.);
        let now = footprint(&world);
        if before != now {
            stable = Instant::now();
            before = now;
        }
        assert!(start.elapsed() < Duration::from_secs(45));
        std::thread::sleep(Duration::from_millis(2));
    }
    eprintln!("before crossing {before:?}");
    for _ in 0..100 {
        tick(&mut world, 2., 12.);
        tick(&mut world, -2., 12.);
    }
    assert_eq!(footprint(&world), before);
    eprintln!(
        "after crossing {:#?}, {} roots",
        stats(&world),
        world.roots().len()
    );
}

#[test]
fn expanded_area_keeps_parent_but_streams_children_with_world_bounds() {
    let mut file = scene(4096);
    let doc = Arc::make_mut(&mut file);
    let land = doc.entities.remove(1);
    let gate = doc.entities.remove(1);
    let mut group = gate.clone();
    group.name = "Harbor".to_owned();
    group.components[0].type_name = "Area3D".to_owned();
    group.components[0].properties.clear();
    group.transform3d.as_mut().unwrap().position = Some(Vec3::new(-896., 0., 0.));
    let mut distant = gate.clone();
    distant.name = "Far".to_owned();
    distant.transform3d.as_mut().unwrap().position = Some(Vec3::ZERO);
    group.children = vec![land, gate, distant];
    doc.entities.push(group);
    let cut = plan(&file, &ScriptUses::default());
    assert_eq!(cut.decision(&[2]).unwrap().loading, Loading::Always);
    assert_eq!(cut.keys(&[2, 0]).len(), 1024);
    let key = cut.keys(&[2, 0])[0];
    assert_eq!(cut.sections(&[2, 0], key).count(), 1);
    assert!(cut.sections(&[2], key).next().is_none());
    assert!(cut.keys(&[2]).is_empty());
    assert_eq!(cut.keys(&[2, 1])[0].x, 0);
    assert_eq!(cut.keys(&[2, 2])[0].x, -7);
    let mut world = World::new();
    apply(
        &mut world,
        &file,
        &Registry::standard(),
        None,
        &ScriptUses::default(),
    );
    let owner = world.find("Harbor").unwrap();
    let gate = world.find("Gate").unwrap();
    assert_eq!(world.entity(gate).unwrap().parent(), Some(owner));
    assert_eq!(world.world_matrix(gate).unwrap().translation.x, 4.);
    assert!(world.find("Far").is_none());
}

/// Stones over 3 km, all of them below one group, which has the recipe that they were placed by.
fn scattered(own: &str) -> Arc<SceneSpec> {
    let stones: String = [-1400, -300, 300, 1400].map(|x| format!("entity stone{x} {{ position: ({x}, 0, 0), Mesh3D mesh {{ asset: \"stone.glb\" }} }},\n").replace("stone-", "stone_")).concat();
    let text = format!("scene 3d\nentity Eye {{ Camera3D view {{}} }}\nentity Stones {{\nposition: (0, 0, 40),\n{own}Scatter3D scatter {{ models: [\"stone.glb\"] }},\n{stones}}}\n");
    Arc::new(SceneSpec::parse(&text).unwrap())
}

#[test]
fn scattered_things_are_in_the_cells_where_they_lie() {
    let file = scattered("");
    let cut = plan(&file, &ScriptUses::default());
    assert!(cut.streamed && cut.opens(1) && !cut.opens(0));
    assert_eq!(cut.decision(&[1]).unwrap().loading, Loading::Always);
    let cells: HashSet<Key> = (0..4).map(|stone| cut.keys(&[1, stone])[0]).collect();
    assert_eq!(cells.len(), 4, "each has one of its own");
    assert!((0..4).all(|stone| cut.decision(&[1, stone]).unwrap().loading == Loading::Near));
    let mut world = World::new();
    apply(&mut world, &file, &Registry::standard(), None, &ScriptUses::default());
    let group = world.find("Stones").unwrap();
    assert!(world.find("stone1400").is_none() && world.find("stone_1400").is_none(), "they are far from the camera");
    assert!(world.get::<crate::components3d::Scatter3D>(group).is_some());
}

/// Whoever looks for a group finds all of it, and one that moves takes everything along.
#[test]
fn a_scattered_group_that_has_to_stay_stays_as_a_whole() {
    for own in ["loading: always,\n", "RigidBody3D body {},\n"] {
        let file = scattered(own);
        let cut = plan(&file, &ScriptUses::default());
        assert!(cut.streamed && !cut.opens(1), "{own}");
        assert_eq!(cut.decision(&[1]).unwrap().loading, Loading::Always);
        assert!((0..4).all(|stone| cut.decision(&[1, stone]).unwrap().loading == Loading::Always));
        let mut world = World::new();
        apply(&mut world, &file, &Registry::standard(), None, &ScriptUses::default());
        assert!(world.find("stone1400").is_some(), "{own}");
    }
}

#[test]
fn river_bed_is_shared_with_distant_pieces_and_survives_a_move() {
    let mut file = scene(2048);
    let brook = SceneSpec::parse(
        r#"scene 3d
entity Brook {
    Path3D path { points: [(-960, 0, 0), (960, 0, 0)], width: 16 },
    River3D river { depth: 2 },
}
"#,
    )
    .unwrap();
    Arc::make_mut(&mut file).entities.extend(brook.entities);
    let registry = Registry::standard();
    let mut world = World::new();
    let report = apply(&mut world, &file, &registry, None, &ScriptUses::default());
    assert!(report.is_clean(), "{report:?}");
    let path = AssetPath::new("terrain/Island");
    world
        .resources
        .get_or_default::<TerrainHeights3D>()
        .sculpt(&path, &Heights::new(2.), None);
    world.fixed_update(1. / 60.);
    let grids = world.resources.get::<TerrainHeights3D>().unwrap();
    let version = grids.version();
    assert!(grids.get(&path).unwrap().height_at(Vec2::new(900., 0.)) < -1.);
    let eye = world.find("Eye").unwrap();
    world.set_world_matrix(eye, Affine3::from_translation(Vec3::new(900., 4., 0.)));
    update(&mut world, &registry, None);
    world.fixed_update(1. / 60.);
    assert_eq!(
        world.resources.get::<TerrainHeights3D>().unwrap().version(),
        version
    );
}
