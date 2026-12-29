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
