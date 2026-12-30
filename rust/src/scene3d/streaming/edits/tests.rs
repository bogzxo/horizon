use super::*;
use crate::content::{DiskSource, MemorySource};

fn vertex(height: f32) -> Record {
    Record::Paint { vertex: [-1, 17], value: Paint { height, grass: Some(0), layers: Some([1, 2, 3]), ..Paint::default() } }
}

fn drag() -> Stroke {
    let node = Node { x: -1, z: 0, level: 0 };
    let id = PlantId::generated(node, Layer::Tree, 741, 3);
    Stroke(vec![
        Record::Remove { id, seed: 32, original: Some([-1.25, 0.0, 4.0]) },
        Record::Add {
            id: PlantId { added: true, member: 0, ..id },
            plant: Some(Addition { position: [-17.0, 2.0, 5.0], model: "Birch, \"tall\"".into(), yaw: 0.25, scale: 1.5 }),
        },
        vertex(3.0),
        vertex(6.0),
    ])
}

#[test]
fn a_drag_round_trips_on_disk_and_in_a_published_game() {
    let dir = std::env::temp_dir().join(format!(
        "landscape-edit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&dir)));
    let e = Edits::open(&store, "changes").unwrap();
    assert!(!dir.exists());
    let undo = e.apply(drag()).unwrap();
    assert_eq!(e.unsaved_cells(), [[-1, 0]]);
    assert_eq!(e.reload(&[[-1, 0]]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(e.paint([-1, 17]).height, 6.0);
    let worker = e.clone();
    let paths = std::thread::spawn(move || worker.save()).join().unwrap().unwrap();
    assert_eq!(paths, [dir.join("changes/-1_0.tile")]);
    #[cfg(feature = "scripting")]
    {
        use crate::gameplay::{DirFiles, ScriptProject};
        let project = ScriptProject::scan(&DirFiles(dir.clone()));
        assert!(project.scripts.is_empty() && project.unreadable.is_empty());
    }
    assert!(e.unsaved_cells().is_empty());
    let bytes = || paths.iter().map(|p| std::fs::read(p).unwrap()).collect::<Vec<_>>();
    let original = bytes();
    let memory = MemorySource::from_entries(
        paths.iter().zip(original.clone()).map(|(p, b)| (p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"), b)),
    )
    .unwrap();
    let game = Edits::open(&ContentStore::new(Arc::new(memory)), "changes").unwrap();
    assert!(game.0.state.read().unwrap().cells.is_empty());
    assert_eq!(game.paint([-1, 17]).height, 6.0);
    assert!(game.0.state.read().unwrap().cells == e.0.state.read().unwrap().cells);
    let redo = e.apply(undo).unwrap();
    assert_eq!(e.save().unwrap(), paths);
    assert!(paths.iter().all(|p| !p.exists()));
    e.apply(redo).unwrap();
    e.save().unwrap();
    assert_eq!(bytes(), original);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(feature = "scripting")]
fn desktop_and_browser_packs_keep_the_same_landscape_edits() {
    use crate::gameplay::Pack;

    let directory = "landscape/Valley";
    let root = std::env::temp_dir().join(format!(
        "landscape-pack-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let disk = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open(&disk, directory).unwrap();
    edits.apply(drag()).unwrap();
    edits.save().unwrap();
    let state = edits.0.state.read().unwrap();
    let tile = "landscape/Valley/-1_0.tile";
    let bytes = Pack::test_archive(&[
        // A pack has its files in the order of their names.
        (tile, &std::fs::read(root.join(tile)).unwrap()),
        ("landscape/Valley2/-1_0.tile", b"not part of this landscape"),
    ]);
    let path = root.join("game.hpak");
    std::fs::write(&path, &bytes).unwrap();
    let desktop = Pack::open_leaving(&path, |name| name.starts_with(crate::assets3d::CACHE_DIRECTORY)).unwrap();
    let browser = Pack::from_bytes(&bytes).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    for pack in [desktop, browser] {
        let store = ContentStore::new(pack.source().content());
        let loaded = Edits::open(&store, directory).unwrap();
        assert!(loaded.0.state.read().unwrap().cells.is_empty());
        assert_eq!(loaded.paint([-1, 17]).height, 6.0);
        assert!(loaded.0.state.read().unwrap().cells == state.cells);
        assert!(loaded.unsaved_cells().is_empty());
    }
}

#[test]
fn old_landscape_files_are_skipped_and_an_edit_leaves_them_alone() {
    let root = std::env::temp_dir().join(format!(
        "landscape-legacy-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let dir = root.join("changes");
    std::fs::create_dir_all(&dir).unwrap();
    let paint = dir.join("-1_0.paint");
    let plants = dir.join("-1_0.plants");
    let bytes = [&b"HPNT\x01"[..], &1151_u16.to_le_bytes(), &[1], &2.0_f32.to_le_bytes(), &[128]].concat();
    let tree = "add Tree { cell: (-1, 0), number: 7, at: (-4, 0, 5), yaw: 0, scale: 1, model: \"Birch\" }\n";
    std::fs::write(&paint, &bytes).unwrap();
    std::fs::write(&plants, tree).unwrap();

    let edits = Edits::open(&store, "changes").unwrap();
    assert_eq!(edits.old_file_warning().as_deref(), Some("Landscape edits in changes/-1_0.paint and 1 more file use an older format and are not loaded."));
    assert_eq!(edits.paint([-1, 17]), Paint::default());
    assert!(edits.plants().is_empty());
    edits.apply(Stroke(vec![vertex(6.0)])).unwrap();
    let tile = dir.join("-1_0.tile");
    assert_eq!(edits.save().unwrap(), [tile]);
    assert_eq!(std::fs::read(&paint).unwrap(), bytes);
    assert_eq!(std::fs::read_to_string(&plants).unwrap(), tree);
    let loaded = Edits::open(&store, "changes").unwrap();
    assert_eq!(loaded.paint([-1, 17]).height, 6.0);
    assert!(loaded.plants().is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_tile_with_a_bad_section_length_is_refused() {
    let bytes = [&b"HLND\x01\x00"[..], &70_000_u32.to_le_bytes(), &b"HPNT\x01"[..]].concat();
    let source = MemorySource::from_entries([("changes/-1_0.tile", bytes)]).unwrap();
    assert!(matches!(Edits::open(&ContentStore::new(Arc::new(source)), "changes"), Err(error) if error.kind() == io::ErrorKind::InvalidData));
}

#[test]
fn a_shared_landscape_sees_replaced_new_and_removed_tiles() {
    let root = std::env::temp_dir().join(format!("landscape-shared-{}", std::process::id()));
    let disk = || ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let one = Edits::open_shared(&disk(), "changes").unwrap();
    let two = Edits::open_shared(&disk(), "changes/").unwrap();
    let paint = |x, value| Record::Paint { vertex: [x, 0], value: Paint { grass: Some(value), ..Default::default() } };
    assert!(one.same_store(&two));
    one.apply(Stroke(vec![paint(0, 30)])).unwrap();
    one.save().unwrap();
    two.apply(Stroke(vec![paint(1, 60)])).unwrap();
    two.save().unwrap();
    assert_eq!(one.paint([0, 0]).grass, Some(30));

    let external = Edits::open(&disk(), "changes").unwrap();
    external.apply(Stroke(vec![paint(2, 90), paint(64, 120)])).unwrap();
    external.save().unwrap();
    assert!(one.refresh().unwrap().changed);
    assert_eq!((two.paint([2, 0]).grass, two.paint([64, 0]).grass), (Some(90), Some(120)));
    std::fs::remove_file(root.join("changes/1_0.tile")).unwrap();
    assert!(one.refresh().unwrap().changed);
    assert_eq!(two.paint([64, 0]), Paint::default());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn moving_or_copying_a_landscape_keeps_its_folder_listing_current() {
    let root = std::env::temp_dir().join(format!(
        "landscape-moved-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open_shared(&store, "changes").unwrap();
    let tiles = (0..129).map(|tile| Record::Paint {
        vertex: [tile * 64, 0],
        value: Paint { grass: Some(50), ..Paint::default() },
    }).collect();
    edits.apply(Stroke(tiles)).unwrap();
    assert_eq!(edits.save().unwrap().len(), 129);
    edits.0.state.write().unwrap().trim();
    assert!(edits.0.state.read().unwrap().is_cold(&[0, 0]));

    std::fs::rename(root.join("changes"), root.join("moved")).unwrap();
    let moved = edits.after_move("moved");
    assert!(!moved.refresh().unwrap().changed);
    assert!(moved.0.state.read().unwrap().is_cold(&[0, 0]));

    let copy = moved.fork("copy", &root.join("Copy.scene.hor")).unwrap();
    assert_eq!(copy.save().unwrap().len(), 129);
    assert!(!copy.refresh().unwrap().changed);
    std::fs::remove_dir_all(root).unwrap();
}

fn full_stroke() -> (Edits, PreparedStroke) {
    let store = ContentStore::new(Arc::new(MemorySource::new()));
    let edits = Edits::open(&store, "changes").unwrap();
    let scene = std::path::Path::new("Valley.scene.hor");
    let stroke = |grass| {
        let value = Paint { grass: Some(grass), ..Paint::default() };
        let width = MAX_PREPARED_TILES as i32 * SIDE;
        Stroke((0..width).flat_map(|x| (0..SIDE).map(move |z| Record::Paint { vertex: [x, z], value })).collect())
    };
    edits.apply_from(scene, stroke(50), None).unwrap();
    let revision = edits.revision_for(scene).unwrap();
    let prepared = edits.prepare_at_revision(scene, stroke(100), revision, &|| true).unwrap();
    (edits, prepared)
}

#[test]
fn a_prepared_landscape_stroke_publishes_full_tiles_together() {
    let (edits, prepared) = full_stroke();
    let scene = std::path::Path::new("Valley.scene.hor");
    assert_eq!(prepared.tile_count(), MAX_PREPARED_TILES);
    assert_eq!(edits.paint([0, 0]).grass, Some(50));
    let (inverse, after) = prepared.apply().unwrap();
    assert_eq!(edits.paint([0, 0]).grass, Some(100));
    assert_eq!(edits.paint([(MAX_PREPARED_TILES as i32) * SIDE - 1, SIDE - 1]).grass, Some(100));
    let (redo, after) = edits.apply_tile_history(scene, inverse, after).unwrap();
    assert_eq!(edits.paint([0, 0]).grass, Some(50));
    assert_eq!(edits.paint([(MAX_PREPARED_TILES as i32) * SIDE - 1, SIDE - 1]).grass, Some(50));
    edits.apply_tile_history(scene, redo, after).unwrap();
    assert_eq!(edits.paint([0, 0]).grass, Some(100));
    assert_eq!(edits.paint([(MAX_PREPARED_TILES as i32) * SIDE - 1, SIDE - 1]).grass, Some(100));
}

#[test]
fn a_full_landscape_stroke_takes_under_16_ms_to_publish_and_100_ms_to_undo_or_redo() {
    let (edits, prepared) = full_stroke();
    let scene = std::path::Path::new("Valley.scene.hor");
    let timed = |name, began: std::time::Instant, limit| {
        let elapsed = began.elapsed().as_secs_f64() * 1000.0;
        eprintln!("{name} for {MAX_PREPARED_TILES} populated landscape tiles took {elapsed:.2} ms");
        if !cfg!(debug_assertions) {
            assert!(elapsed <= limit, "{name} took {elapsed:.2} ms, over the {limit} ms limit");
        }
    };
    let began = std::time::Instant::now();
    let (mut turn, mut revision) = prepared.apply().unwrap();
    timed("Publish", began, 16.0);
    let evict = || {
        let mut state = edits.0.state.write().unwrap();
        for x in 0..MAX_PREPARED_TILES as i32 {
            let key = [x, 0];
            let saved = state.cells.remove(&key).expect("a populated tile");
            state.recorded(key, Some(saved));
            state.dirty.remove(&key);
            state.saved.remove(&key);
        }
        state.recent.clear();
        assert!(state.is_cold(&[0, 0]));
    };
    for (name, cold) in [("Undo with cached tiles", false), ("Redo with cached tiles", false), ("Undo with cold tiles", true), ("Redo with cold tiles", true)] {
        if cold { evict(); }
        let began = std::time::Instant::now();
        (turn, revision) = edits.apply_tile_history(scene, turn, revision).unwrap();
        timed(name, began, 100.0);
    }
}

#[test]
fn a_prepared_stroke_cannot_take_a_different_saved_tile_as_its_baseline() {
    let root = std::env::temp_dir().join(format!(
        "landscape-stale-prepare-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open_shared(&store, "changes").unwrap();
    let scene = root.join("Valley.scene.hor");
    edits.apply(Stroke(vec![vertex(5.0)])).unwrap();
    edits.save().unwrap();
    let revision = edits.revision_for(&scene).unwrap();
    let prepared = edits.prepare_at_revision(&scene, Stroke(vec![vertex(10.0)]), revision, &|| true).unwrap();

    let external = Edits::open(&store, "changes").unwrap();
    external.apply(Stroke(vec![vertex(20.0)])).unwrap();
    external.save().unwrap();
    {
        let mut state = edits.0.state.write().unwrap();
        state.recent.clear();
        state.cells.clear();
        state.saved.clear();
    }
    assert_eq!(edits.paint([-1, 17]).height, 20.0, "the cold cache read the external file between preparation and application");
    assert_eq!(edits.revision_for(&scene).unwrap(), revision);
    assert!(matches!(prepared.apply(), Err(why) if why.kind() == io::ErrorKind::WouldBlock));
    assert!(!edits.is_dirty());
    assert_eq!(edits.paint([-1, 17]).height, 20.0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_save_refuses_to_replace_an_external_tile_without_a_decision() {
    let root = std::env::temp_dir().join(format!("landscape-conflicts-{}", std::process::id()));
    let disk = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let a = Edits::open(&disk, "changes").unwrap();
    let b = Edits::open(&disk, "changes").unwrap();
    let paint = |x, value| Record::Paint { vertex: [x, 0], value: Paint { grass: Some(value), ..Default::default() } };
    a.apply(Stroke(vec![paint(0, 30), paint(64, 70)])).unwrap();
    b.apply(Stroke(vec![paint(1, 60)])).unwrap();
    b.save().unwrap();
    let tile = root.join("changes/0_0.tile");
    let before = std::fs::read(&tile).unwrap();
    let issue = a.save().unwrap_err();
    let conflict = issue.get_ref().unwrap().downcast_ref::<SaveConflict>().unwrap();
    assert_eq!(conflict.cells, [[0, 0]]);
    assert_eq!(std::fs::read(&tile).unwrap(), before);
    assert!(!root.join("changes/1_0.tile").exists(), "none of the stroke reached disk");
    a.reload_replacing(&conflict.cells).unwrap();
    assert_eq!((a.paint([0, 0]).grass, a.paint([1, 0]).grass), (None, Some(60)));
    assert_eq!(a.unsaved_cells(), [[1, 0]]);
    a.save().unwrap();

    a.apply(Stroke(vec![paint(0, 30)])).unwrap();
    let external = Edits::open(&disk, "changes").unwrap();
    external.apply(Stroke(vec![paint(2, 90)])).unwrap();
    external.save().unwrap();
    assert_eq!(a.save_replacing(&[[0, 0]]).unwrap(), [tile]);
    let after = Edits::open(&disk, "changes").unwrap();
    assert_eq!((after.paint([0, 0]).grass, after.paint([2, 0]).grass), (Some(30), None));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn painting_resident_cells_goes_on_while_a_save_waits_for_disk() {
    use std::time::Duration;

    let root = std::env::temp_dir().join(format!("landscape-busy-{}", std::process::id()));
    let disk = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open(&disk, "changes").unwrap();
    edits.apply(Stroke(vec![vertex(1.0)])).unwrap();
    let pending = edits.prepare_save();
    let edit = edits.clone();
    let (done, finished) = std::sync::mpsc::channel();
    let disk_busy = edits.0.disk.lock().unwrap();
    let brush = std::thread::spawn(move || {
        assert_eq!(edit.paint([-1, 17]).height, 1.0);
        assert_eq!(edit.paint_values(&[[-1, 17]]).unwrap()[0].height, 1.0);
        edit.apply(Stroke(vec![vertex(2.0)])).unwrap();
        done.send(()).unwrap();
    });
    let answered = finished.recv_timeout(Duration::from_secs(5));
    drop(disk_busy);
    brush.join().unwrap();
    assert!(answered.is_ok(), "resident reads and dabs do not wait for the disk lock");

    pending.write(&[]).unwrap();
    assert_eq!(edits.unsaved_cells(), [[-1, 0]]);
    assert_eq!(Edits::open(&disk, "changes").unwrap().paint([-1, 17]).height, 1.0);
    edits.save().unwrap();
    assert_eq!(Edits::open(&disk, "changes").unwrap().paint([-1, 17]).height, 2.0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reading_far_heights_does_not_block_a_cold_dab_or_fill_the_brush_cache() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    struct HeldRead {
        memory: MemorySource,
        armed: AtomicBool,
        reached: Sender<()>,
        resume: Mutex<Receiver<()>>,
    }

    impl ContentSource for HeldRead {
        fn open_read(&self, path: &str) -> io::Result<Box<dyn io::Read + Send>> {
            if path == "changes/0_0.tile" && self.armed.swap(false, Ordering::AcqRel) {
                self.reached.send(()).unwrap();
                self.resume.lock().unwrap().recv().unwrap();
            }
            self.memory.open_read(path)
        }
        fn exists(&self, path: &str) -> bool { self.memory.exists(path) }
        fn dir_exists(&self, path: &str) -> bool { self.memory.dir_exists(path) }
        fn enumerate_files(&self, folder: &str, pattern: &str, recursive: bool) -> Vec<String> { self.memory.enumerate_files(folder, pattern, recursive) }
        fn enumerate_dirs(&self, folder: &str) -> Vec<String> { self.memory.enumerate_dirs(folder) }
        fn resolve_path(&self, path: &str) -> String { self.memory.resolve_path(path) }
    }

    let height = [&b"HPNT\x01\x00\x00\x00"[..], &1.0_f32.to_le_bytes()].concat();
    let tile = [&b"HLND\x01\x01"[..], &(height.len() as u32).to_le_bytes(), &height].concat();
    let entries = (0..16).flat_map(|x| (0..16).map(move |z| format!("changes/{x}_{z}.tile")))
        .chain(["changes/99_99.tile".to_owned()]).map(|path| (path, tile.clone()));
    let (reached, reading) = channel();
    let (resume, paused) = channel();
    let source = Arc::new(HeldRead { memory: MemorySource::from_entries(entries).unwrap(), armed: false.into(), reached, resume: Mutex::new(paused) });
    let edits = Edits::open(&ContentStore::new(source.clone()), "changes").unwrap();
    source.armed.store(true, Ordering::Release);
    let far = edits.clone();
    let loaded = std::thread::spawn(move || far.snapshot(Node { x: 0, z: 0, level: 4 }).0.len());
    reading.recv_timeout(Duration::from_secs(5)).unwrap();

    let brush = edits.clone();
    let (done, finished) = channel();
    let dab = std::thread::spawn(move || {
        let vertex = [99 * SIDE, 99 * SIDE];
        assert_eq!(brush.paint(vertex).height, 1.0);
        brush.apply(Stroke(vec![Record::Paint { vertex, value: Paint { height: 2.0, ..Default::default() } }])).unwrap();
        done.send(()).unwrap();
    });
    let answered = finished.recv_timeout(Duration::from_secs(5));
    resume.send(()).unwrap();
    dab.join().unwrap();
    assert!(answered.is_ok(), "the cold dab must finish while the distant tile is still waiting");
    assert_eq!(loaded.join().unwrap(), 256);
    assert_eq!(edits.0.state.read().unwrap().recent, [[99, 99]]);
}

#[test]
fn landscape_paint_and_plant_records_arrive_with_their_cells() {
    let root = std::env::temp_dir().join(format!(
        "landscape-cells-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open(&store, "changes").unwrap();
    let ends = [[-15, -15], [-15, 15], [15, -15]];
    let vertex = |cell: CellKey| cell.map(|axis| axis * SIDE + 10);
    let point = |cell: CellKey| glam::Vec2::from_array(vertex(cell).map(|axis| axis as f32 * 2.0));
    let mut stroke = Stroke::default();
    for [x, z] in ends {
        let p = point([x, z]);
        stroke.0.push(Record::Paint { vertex: vertex([x, z]), value: Paint { grass: Some(95), layers: Some([160, 40, 0]), ..Paint::default() } });
        let id = PlantId { layer: Layer::Tree, x, z, number: 1, member: 0, added: true };
        stroke.0.push(Record::Add { id, plant: Some(Addition { model: "Birch".into(), position: [p.x, 17.0, p.y], yaw: 0.0, scale: 1.0 }) });
    }
    edits.apply(stroke).unwrap();
    let files = edits.save().unwrap();
    assert_eq!(files.len(), 3);
    let reopen = Edits::open(&store, "changes").unwrap();
    assert!(reopen.0.state.read().unwrap().cells.is_empty());
    assert!(reopen.crowns().contains(&ends[2]));
    assert!(reopen.0.state.read().unwrap().cells.is_empty());
    let far = reopen.snapshot(Node { x: -16, z: -16, level: 4 });
    assert!(!far.has_paint());
    for (at, [x, z]) in ends.into_iter().enumerate() {
        let node = Node { x, z, level: 0 };
        let snap = reopen.snapshot(node);
        assert_eq!(snap.sample(point([x, z])).layers, Some([160, 40, 0]));
        assert_eq!(snap.cell(node).unwrap().added.len(), 1);
        assert_eq!(reopen.0.state.read().unwrap().cells.len(), at + 1);
    }
    for path in files {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn visiting_cells_releases_old_payloads_but_keeps_unsaved_edits() {
    let metadata = [&b"HLND\x01\x00"[..], &13_u32.to_le_bytes()].concat();
    let paint = [&b"HPNT\x01"[..], &0_u16.to_le_bytes(), &[1], &0.0_f32.to_le_bytes(), &[128]].concat();
    let tile = [metadata, paint].concat();
    let entries = (0..=129).map(|at| (format!("changes/{}_0.tile", at * 4), tile.clone()));
    let source = MemorySource::from_entries(entries).unwrap();
    let edits = Edits::open(&ContentStore::new(Arc::new(source)), "changes").unwrap();
    assert_eq!(edits.paint([0, 0]).grass, Some(128));
    edits.apply(Stroke(vec![Record::Paint { vertex: [0, 0], value: Paint { grass: Some(16), ..Paint::default() } }])).unwrap();
    for at in 1..=129 {
        let node = Node { x: at * 4, z: 0, level: 0 };
        assert_eq!(edits.snapshot(node).sample(node.min()).grass, Some(128));
    }
    assert_eq!(edits.0.state.read().unwrap().cells.len(), 129);
    assert!(!edits.0.state.read().unwrap().cells.contains_key(&[4, 0]));
    let first = Node { x: 0, z: 0, level: 0 };
    assert_eq!(edits.snapshot(first).sample(first.min()).grass, Some(16));
    assert_eq!(edits.unsaved_cells(), [[0, 0]]);
}

#[test]
fn a_small_stroke_writes_only_its_changed_tiles() {
    let root = std::env::temp_dir().join(format!(
        "landscape-sparse-save-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let store = ContentStore::new(Arc::new(DiskSource::with_root(&root)));
    let edits = Edits::open(&store, "changes").unwrap();
    let untouched = [64, 111];
    let value = Paint { grass: Some(64), layers: Some([70, 0, 70]), ..Paint::default() };
    edits.apply(Stroke(vec![Record::Paint { vertex: untouched, value }])).unwrap();
    let first = edits.save().unwrap().pop().unwrap();
    let time = std::fs::metadata(&first).unwrap().modified().unwrap();
    let records = (-1..=1).flat_map(|z| (-1..=1).map(move |x| Record::Paint { vertex: [x, z], value })).collect();
    edits.apply(Stroke(records)).unwrap();
    let files = edits.save().unwrap();
    assert_eq!(files.len(), 4);
    assert!(!files.contains(&first));
    assert_eq!(std::fs::metadata(first).unwrap().modified().unwrap(), time);
    assert_eq!(files.iter().map(|path| std::fs::metadata(path).unwrap().len()).sum::<u64>(), 159);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_stroke_changes_nothing_and_a_drag_undo_reverses_repeated_samples() {
    let e = Edits::open(ContentStore::global(), "").unwrap();
    assert!(e.apply(Stroke(vec![vertex(2.0), vertex(f32::NAN)])).is_err());
    assert!(e.unsaved_cells().is_empty());
    let first = e.apply(Stroke(vec![vertex(1.0)])).unwrap();
    let second = e.apply(Stroke(vec![vertex(3.0)])).unwrap();
    e.apply(second.then(first)).unwrap();
    assert!(e.unsaved_cells().is_empty());
    assert_eq!(e.paint([-1, 17]), Paint::default());
    assert_eq!(e.changed_since(0).1, [[-1, 0], [0, 0]]);
}
