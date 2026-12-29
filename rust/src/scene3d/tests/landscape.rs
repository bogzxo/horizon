//! A scene with a `Landscape3D`, from its prefab to the cells that are drawn.
use super::*;
use crate::assets2d::{Assets2D, Registry, SceneAssets};
use crate::content::{ContentStore, MemorySource};
use crate::scene3d::streaming::{Streaming3D, landscape, provide, remaining, waiting_for_ground};
use std::time::{Duration, Instant};

const FOREST: &str = r#"prefab 3d
entity Forest {
    entity Ground { Terrain3D ground {}, TerrainLayer3D grass {} },
    entity Beeches {
        TreeStand3D stand {},
        entity A { Mesh3D mesh { asset: "models/beech.glb" } },
        entity B { position: (6, 0, 0), Mesh3D mesh { asset: "models/oak.glb" } },
    },
    entity Alders {
        TreeStand3D stand { habitat: bank },
        entity A { Mesh3D mesh { asset: "models/alder.glb" } },
    },
}
"#;

fn stage(forest: &str) -> (Stage, SceneAssets) {
    let mut stage = Stage::new();
    // A thing that stands above the ground, as a tree does.
    let mesh = primitives::cuboid(Vec3::splat(4.0));
    let mesh = cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap();
    stage.shelf.lock().unwrap().files.insert(0, ready(Arc::new(mesh)));
    let id = stage.world.spawn("Valley");
    let of = Landscape3D { biome: AssetPath::new("prefabs/forest.prefab.hor"), size: 256.0, tree_density: 50.0, bush_density: 0.0, ..Default::default() };
    stage.world.add(id, of);
    let files = MemorySource::from_embedded(&[("prefabs/forest.prefab.hor", forest.as_bytes())]).unwrap();
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(files))));
    (stage, SceneAssets::new(&assets, "stage"))
}

fn library(stage: &Stage) -> Meshes3D {
    Meshes3D::shared(stage.shelf.clone())
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(40), "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_scene_with_a_landscape_draws_its_cells() {
    let (mut stage, assets) = stage(FOREST);
    let library = library(&stage);
    let before = stage.world.len();
    stage.shelf.lock().unwrap().slow = true;
    assert_eq!(landscape::start(&mut stage.world, &Registry::standard(), &assets), Ok(true));
    // Three models and one stand of two trees, the canopy and the ground.
    assert_eq!((stage.world.len(), remaining(&stage.world)), (before + 6, 6));
    for _ in 0..3 {
        provide(&mut stage.world, &library);
        assert!(waiting_for_ground(&stage.world) && remaining(&stage.world) == 5, "it waits for the models");
    }

    stage.shelf.lock().unwrap().slow = false;
    until("the crowns are measured", || {
        provide(&mut stage.world, &library);
        remaining(&stage.world) == 0
    });
    assert!(!waiting_for_ground(&stage.world));
    let trees = stage.world.resources.get::<Streaming3D>().unwrap().source.count();
    // 256 m are 6.55 hectares with 50 trees each, in stands with two places.
    assert_eq!(trees, 436);
    until("the cells are there", || {
        stage.frame();
        !stage.extractor.is_loading()
    });
    let count = |stage: &mut Stage| stage.frame().instances.iter().filter(|instance| instance.flags & INSTANCE_VISIBLE != 0).count();
    assert!(count(&mut stage) > 20, "{}", count(&mut stage));

    // Asked again it stays, and another seed makes another one.
    let templates = |stage: &Stage| stage.world.iter().map(|(id, _)| id).filter(|id| landscape::is_template(&stage.world, *id)).collect::<Vec<_>>();
    let first = templates(&stage);
    assert_eq!(first.len(), 6);
    assert_eq!(landscape::start(&mut stage.world, &Registry::standard(), &assets), Ok(true));
    assert_eq!(templates(&stage), first);
    let valley = stage.world.iter().find(|(_, entity)| entity.name == "Valley").unwrap().0;
    stage.world.get_mut::<Landscape3D>(valley).unwrap().seed += 1;
    assert_eq!(landscape::start(&mut stage.world, &Registry::standard(), &assets), Ok(true));
    assert!(landscape::waits(&stage.world) && templates(&stage).iter().all(|id| !first.contains(id)));

    landscape::stop(&mut stage.world);
    assert_eq!(stage.world.len(), before);
    assert!(!stage.world.resources.contains::<Streaming3D>());
    assert_eq!(count(&mut stage), 0);
}

#[test]
fn a_missing_model_leaves_the_scene_without_a_landscape() {
    let (mut stage, assets) = stage(&FOREST.replace("models/oak.glb", "missing.glb"));
    let library = library(&stage);
    let before = stage.world.len();
    assert_eq!(landscape::start(&mut stage.world, &Registry::standard(), &assets), Ok(true));
    provide(&mut stage.world, &library);
    provide(&mut stage.world, &library);
    assert_eq!((stage.world.len(), remaining(&stage.world)), (before, 0));
    assert!(!waiting_for_ground(&stage.world) && !stage.world.resources.contains::<Streaming3D>());
    let tickets = &stage.shelf.lock().unwrap().tickets;
    assert!(tickets.iter().all(Option::is_none), "all models are given back");
}

#[test]
fn a_landscape_that_cannot_start_says_why() {
    let (mut stage, assets) = stage(&FOREST.replace("TreeStand3D stand {},", "TreeStand3D stand { habitat: edge },"));
    let registry = Registry::standard();
    let why = landscape::start(&mut stage.world, &registry, &assets).unwrap_err();
    assert!(why.contains("prefabs/forest.prefab.hor") && why.contains("habitat: mixed"), "{why}");
    assert_eq!(remaining(&stage.world), 0);

    let valley = stage.world.iter().find(|(_, entity)| entity.name == "Valley").unwrap().0;
    stage.world.get_mut::<Landscape3D>(valley).unwrap().biome = AssetPath::new("prefabs/gone.prefab.hor");
    let why = landscape::start(&mut stage.world, &registry, &assets).unwrap_err();
    assert!(why.contains("gone.prefab.hor"), "{why}");
    stage.world.get_mut::<Landscape3D>(valley).unwrap().biome = AssetPath::default();
    let why = landscape::start(&mut stage.world, &registry, &assets).unwrap_err();
    assert!(why.contains("`biome` is empty"), "{why}");
    stage.world.entity_mut(valley).unwrap().enabled = false;
    assert_eq!(landscape::start(&mut stage.world, &registry, &assets), Ok(false));
}
