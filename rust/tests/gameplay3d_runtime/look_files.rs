//! Look documents in a running world, including the notification sent by Hex on save.

use std::io::Read;
use std::sync::Mutex;

use horizon::components3d::{EnvironmentPresets3D, EnvironmentVolume3D, Garment3D, Garments3D, Material3D, Materials3D};
use horizon::content::ContentSource;
use horizon::{GameEngine, Scene};

use super::*;

const PAINT: &str = "materials/paint.material.hor";
const BASE: &str = "materials/base.material.hor";
const DUSK: &str = "environments/dusk.environment.hor";
const COAT: &str = "models/coat.garment.hor";

struct Counted {
    source: Mutex<MemorySource>,
    reads: Mutex<Vec<String>>,
}

impl ContentSource for Counted {
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + Send>> {
        if [".material.hor", ".environment.hor", ".garment.hor"].iter().any(|&end| path.ends_with(end)) {
            self.reads.lock().unwrap().push(path.into());
        }
        self.source.lock().unwrap().open_read(path)
    }

    fn exists(&self, path: &str) -> bool {
        self.source.lock().unwrap().exists(path)
    }

    fn dir_exists(&self, path: &str) -> bool {
        self.source.lock().unwrap().dir_exists(path)
    }

    fn enumerate_files(&self, directory: &str, pattern: &str, recursive: bool) -> Vec<String> {
        self.source.lock().unwrap().enumerate_files(directory, pattern, recursive)
    }

    fn enumerate_dirs(&self, directory: &str) -> Vec<String> {
        self.source.lock().unwrap().enumerate_dirs(directory)
    }

    fn resolve_path(&self, path: &str) -> String {
        self.source.lock().unwrap().resolve_path(path)
    }
}

struct Empty;
impl Scene for Empty {}

#[test]
fn scripted_looks_are_read_once_and_one_saved_file_is_read_on_the_next_tick() {
    let filename = "scenes/Main.scene.hor";
    let fixture = Files::new(&[
        (filename, "scene 3d\nentity Block { Material3D paint { material: \"materials/paint.material.hor\" }, Probe probe {} }"),
        ("scripts/Probe.hor", "behaviour Probe { var ticks: int = 0; on fixed_tick(dt) { this.ticks += 1; } }"),
        (PAINT, "material Paint: materials.base { roughness: 0.4 }"),
        (BASE, "material Base { metallic: 0.3 }"),
        (DUSK, "environment Dusk { fog: { density: 0.1 } }"),
        (COAT, "let garment = { slot: \"outer\", model: \"models/coat.glb\" };"),
    ]);
    for in_hex in [false, true] {
        let source = Arc::new(Counted {
            source: Mutex::new(MemorySource::from_entries(fixture.0.clone()).unwrap()),
            reads: Mutex::default(),
        });
        let assets = Assets2D::new(Arc::new(ContentStore::new(source.clone())));
        let scope = SceneAssets::new(&assets, filename);
        let mut host = on_the_vm(fixture.project(), Some(scope.clone()));
        let mut engine = GameEngine::default();
        engine.resources.insert(assets);
        engine.start(Empty);
        engine.tick(0.0);
        let world = engine.scenes.world_mut().unwrap();
        *world = filled(&host, &scope, filename);
        assert!(host.prepare_scene_looks(world).is_empty());
        source.reads.lock().unwrap().sort_unstable();
        assert_eq!(*source.reads.lock().unwrap(), [BASE, PAINT]);
        host.record_history(12);
        let tick = |host: &mut GameplayHost, world: &mut World| host.step(world, DT, &TickInput::default()).unwrap();
        tick(&mut host, world);
        let first = source.reads.lock().unwrap().clone();
        assert_eq!(first.len(), 4, "each look file is read once: {first:?}");
        let paint = AssetPath::new(PAINT);
        let dusk = AssetPath::new(DUSK);
        let coat = AssetPath::new(COAT);
        let original = world.resources.get::<Materials3D>().unwrap().get(&paint).unwrap().clone();
        assert_eq!((original.roughness, original.metallic), (0.4, 0.3));
        let preset = world.resources.get::<EnvironmentPresets3D>().unwrap().get(&dusk).unwrap();
        assert_eq!(preset.get("fog.density"), Some(&Value::Number(0.1)));
        let outfit = world.resources.get::<Garments3D>().unwrap().get(&coat).unwrap();
        assert_eq!(outfit.model.as_str(), "models/coat.glb");

        let next: Vec<_> = (0..4).map(|_| {
            tick(&mut host, world);
            host.state_digest(world).unwrap()
        }).collect();
        host.rewind_to_tick(world, 1).unwrap();
        for state in next {
            tick(&mut host, world);
            assert_eq!(host.state_digest(world).unwrap(), state);
        }
        assert!(Arc::ptr_eq(world.resources.get::<Materials3D>().unwrap().get(&paint).unwrap(), &original));
        host.record_history(0);
        for _ in 0..600 {
            tick(&mut host, world);
        }
        assert_eq!(*source.reads.lock().unwrap(), first, "unchanged tick reads, Hex: {in_hex}");

        if in_hex {
            let changes = [
                (PAINT, "material Paint: materials.base { roughness: 0.7 }"),
                (DUSK, "environment Dusk { fog: { density: 0.2 } }"),
                (COAT, "let garment = { slot: \"outer\", model: \"models/new-coat.glb\" };"),
            ];
            for (index, (path, text)) in changes.into_iter().enumerate() {
                source.source.lock().unwrap().insert(path, text.as_bytes().to_vec()).unwrap();
                engine.file_changed(path);
                let world = engine.scenes.world_mut().unwrap();
                let previous = first.len() + index;
                tick(&mut host, world);
                assert_eq!(&source.reads.lock().unwrap()[previous..], [path]);
                tick(&mut host, world);
                assert_eq!(source.reads.lock().unwrap().len(), previous + 1);
            }
            let world = engine.scenes.world_mut().unwrap();
            let block = world.get::<Material3D>(world.find("Block").unwrap()).unwrap();
            assert_eq!((block.roughness, block.metallic), (0.7, 0.3));
            let preset = world.resources.get::<EnvironmentPresets3D>().unwrap().get(&dusk).unwrap();
            assert_eq!(preset.get("fog.density"), Some(&Value::Number(0.2)));
            let outfit = world.resources.get::<Garments3D>().unwrap().get(&coat).unwrap();
            assert_eq!(outfit.model.as_str(), "models/new-coat.glb");
        }
    }
}

#[test]
fn garments_and_volume_presets_are_ready_before_the_first_fixed_tick() {
    const FILENAME: &str = "scenes/Main.scene.hor";
    const LINING: &str = "materials/lining.material.hor";
    const CELLAR: &str = "environments/cellar.environment.hor";
    const HAT: &str = "models/hat.garment.hor";
    const OUTSIDE: &str = "environments/outside.environment.hor";
    let fixture = Files::new(&[
        (FILENAME, r#"scene 3d
entity Figure { Garment3D coat { garment: "models/coat.garment.hor" }, Probe probe {} }
entity Cellar {
    Collider3D shape { shape: box, size: (10, 10, 10) },
    EnvironmentVolume3D look { preset: "environments/cellar.environment.hor" },
}"#),
        ("scripts/Probe.hor", "behaviour Probe {}"),
        (COAT, r#"let garment = { slot: "outer", model: "models/coat.glb", fabric: "materials/lining.material.hor" };"#),
        (LINING, "material Lining { roughness: 0.7 }"),
        (CELLAR, "environment Cellar: environments.dusk { bloom: { intensity: 0.2 } }"),
        (DUSK, "environment Dusk { fog: { density: 0.1 } }"),
        (HAT, r#"let garment = { slot: "hat", model: "models/hat.glb" };"#),
        (OUTSIDE, "environment Outside { fog: { density: 0.3 } }"),
        (PAINT, "material Paint { roughness: 0.4 }"),
    ]);
    let source = Arc::new(Counted {
        source: Mutex::new(MemorySource::from_entries(fixture.0.clone()).unwrap()),
        reads: Mutex::default(),
    });
    let scope = SceneAssets::new(&Assets2D::new(Arc::new(ContentStore::new(source.clone()))), FILENAME);
    let mut host = on_the_vm(fixture.project(), Some(scope.clone()));
    let mut world = filled(&host, &scope, FILENAME);

    assert!(host.prepare_scene_looks(&mut world).is_empty());
    let coat = AssetPath::new(COAT);
    let cellar = AssetPath::new(CELLAR);
    let lining = AssetPath::new(LINING);
    assert_eq!(world.resources.get::<Garments3D>().unwrap().get(&coat).unwrap().model.as_str(), "models/coat.glb");
    assert_eq!(world.resources.get::<EnvironmentPresets3D>().unwrap().get(&cellar).unwrap().get("fog.density"), Some(&Value::Number(0.1)));
    assert_eq!(world.resources.get::<Materials3D>().unwrap().get(&lining).unwrap().roughness, 0.7);
    assert!(host.prepare_scene_looks(&mut world).is_empty());
    let reads = || {
        let mut read = source.reads.lock().unwrap().clone();
        read.sort_unstable();
        read
    };
    assert_eq!(reads(), [CELLAR, DUSK, LINING, COAT]);

    let streamed = world.spawn("Other");
    let hat = AssetPath::new(HAT);
    let outside = AssetPath::new(OUTSIDE);
    world.add(streamed, Garment3D { garment: hat.clone(), ..Garment3D::default() });
    world.add(streamed, EnvironmentVolume3D { preset: outside.clone(), ..EnvironmentVolume3D::default() });
    assert!(host.prepare_scene_looks(&mut world).is_empty());
    let garments = world.resources.get::<Garments3D>().unwrap();
    assert!(garments.get(&coat).is_some() && garments.get(&hat).is_some());
    let presets = world.resources.get::<EnvironmentPresets3D>().unwrap();
    assert!(presets.get(&cellar).is_some() && presets.get(&outside).is_some());
    assert_eq!(reads(), [CELLAR, DUSK, OUTSIDE, LINING, COAT, HAT]);

    host.step(&mut world, DT, &TickInput::default()).unwrap();
    assert_eq!(reads(), [CELLAR, DUSK, OUTSIDE, LINING, PAINT, COAT, HAT]);
}

#[test]
fn the_first_tick_does_not_repeat_a_material_problem_already_reported_at_start() {
    let filename = "scenes/Main.scene.hor";
    let files = Files::new(&[
        (filename, "scene 3d\nentity Block { Material3D paint { material: \"materials/paint.material.hor\" } }"),
        (PAINT, "material Paint { roughness: }"),
    ]);
    let scope = files.assets(filename);
    let mut host = on_the_vm(files.project(), Some(scope.clone()));
    let mut engine = GameEngine::default();
    engine.resources.insert(scope.assets().clone());
    engine.start(Empty);
    engine.tick(0.0);
    let world = engine.scenes.world_mut().unwrap();
    *world = filled(&host, &scope, filename);
    let problems = host.prepare_scene_looks(world);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains(PAINT));
    engine.file_changed(PAINT);
    let world = engine.scenes.world_mut().unwrap();
    host.step(world, DT, &TickInput::default()).unwrap();
    assert!(!host.take_output().contains(&problems[0]));
}


#[test]
fn bad_garments_and_volume_presets_are_reported_once_at_scene_start() {
    const FILENAME: &str = "scenes/Main.scene.hor";
    const BAD_COAT: &str = "models/broken.garment.hor";
    const LOST_COAT: &str = "models/missing.garment.hor";
    const BAD_PRESET: &str = "environments/broken.environment.hor";
    const LOST_PRESET: &str = "environments/missing.environment.hor";
    let fixture = Files::new(&[
        (FILENAME, r#"scene 3d
entity Figure {
    Garment3D good { garment: "models/coat.garment.hor" },
    Garment3D broken { garment: "models/broken.garment.hor" },
    Garment3D missing { garment: "models/missing.garment.hor" },
    Probe probe {},
}
entity Room {
    Collider3D shape { shape: box, size: (10, 10, 10) },
    EnvironmentVolume3D good { preset: "environments/dusk.environment.hor" },
    EnvironmentVolume3D broken { preset: "environments/broken.environment.hor" },
    EnvironmentVolume3D missing { preset: "environments/missing.environment.hor" },
}"#),
        ("scripts/Probe.hor", "behaviour Probe {}"),
        (COAT, r#"let garment = { slot: "outer", model: "models/coat.glb" };"#),
        (BAD_COAT, "let garment = { slot: };"),
        (DUSK, "environment Dusk { fog: { density: 0.1 } }"),
        (BAD_PRESET, "environment Broken { fog: }"),
    ]);
    let scope = fixture.assets(FILENAME);
    let mut host = on_the_vm(fixture.project(), Some(scope.clone()));
    let mut world = filled(&host, &scope, FILENAME);
    let problems = host.prepare_scene_looks(&mut world);
    let bad_paths = [BAD_COAT, LOST_COAT, BAD_PRESET, LOST_PRESET];
    assert_eq!(problems.len(), bad_paths.len(), "{problems:?}");
    for path in bad_paths {
        assert_eq!(problems.iter().filter(|problem| problem.contains(path)).count(), 1, "{path}: {problems:?}");
    }
    assert!(world.resources.get::<Garments3D>().unwrap().get(&AssetPath::new(COAT)).is_some());
    assert!(world.resources.get::<EnvironmentPresets3D>().unwrap().get(&AssetPath::new(DUSK)).is_some());
    assert!(host.prepare_scene_looks(&mut world).is_empty());

    host.step(&mut world, DT, &TickInput::default()).unwrap();
    let output = host.take_output();
    for path in bad_paths {
        assert!(!output.contains(path), "{path} was reported again: {output}");
    }
}
