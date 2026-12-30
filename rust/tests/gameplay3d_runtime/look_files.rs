//! Look documents in a running world, including the notification sent by Hex on save.

use std::io::Read;
use std::sync::Mutex;

use horizon::components3d::{Material3D, Materials3D};
use horizon::content::ContentSource;
use horizon::{GameEngine, Scene};

use super::*;

const PAINT: &str = "materials/paint.material.hor";
const BASE: &str = "materials/base.material.hor";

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
        ("environments/dusk.environment.hor", "environment Dusk { sky: { intensity: 0.7 } }"),
        ("models/coat.garment.hor", "garment Coat { model: \"models/coat.glb\" }"),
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
        assert!(host.prepare_scene_materials(world).is_empty());
        source.reads.lock().unwrap().sort_unstable();
        assert_eq!(*source.reads.lock().unwrap(), [BASE, PAINT]);
        host.record_history(12);
        let tick = |host: &mut GameplayHost, world: &mut World| host.step(world, DT, &TickInput::default()).unwrap();
        tick(&mut host, world);
        let first = source.reads.lock().unwrap().clone();
        assert_eq!(first.len(), 4, "each look file is read once: {first:?}");
        let paint = AssetPath::new(PAINT);
        let original = world.resources.get::<Materials3D>().unwrap().get(&paint).unwrap().clone();
        assert_eq!((original.roughness, original.metallic), (0.4, 0.3));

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
            source.source.lock().unwrap().insert(PAINT, b"material Paint: materials.base { roughness: 0.7 }".to_vec()).unwrap();
            engine.file_changed(PAINT);
            let world = engine.scenes.world_mut().unwrap();
            tick(&mut host, world);
            let block = world.get::<Material3D>(world.find("Block").unwrap()).unwrap();
            assert_eq!((block.roughness, block.metallic), (0.7, 0.3));
            assert_eq!(&source.reads.lock().unwrap()[first.len()..], [PAINT]);
            tick(&mut host, world);
            assert_eq!(source.reads.lock().unwrap().len(), first.len() + 1);
        }
    }
}
