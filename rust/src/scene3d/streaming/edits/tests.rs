use super::*;
use crate::content::{DiskSource, MemorySource};

fn vertex(height: f32) -> Record {
    Record::Paint { vertex: [-1, 17], value: Paint { height, grass: Some(0), layers: Some([1, 2, 3]) } }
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
    assert_eq!(paths.len(), 2);
    assert_eq!(paths, [dir.join("changes/-1_0.plants"), dir.join("changes/-1_0.paint")]);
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
    let plants = "landscape/Valley/-1_0.plants";
    let paint = "landscape/Valley/-1_0.paint";
    let bytes = Pack::test_archive(&[
        // A pack has its files in the order of their names.
        (paint, &std::fs::read(root.join(paint)).unwrap()),
        (plants, &std::fs::read(root.join(plants)).unwrap()),
        ("landscape/Valley2/-1_0.paint", b"not part of this landscape"),
    ]);
    let path = root.join("game.hpak");
    std::fs::write(&path, &bytes).unwrap();
    let desktop = Pack::open_leaving(&path, |name| name.starts_with(crate::assets3d::CACHE_DIRECTORY)).unwrap();
    let browser = Pack::from_bytes(&bytes).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    for pack in [desktop, browser] {
        let store = ContentStore::new(pack.source().content());
        let loaded = Edits::open(&store, directory).unwrap();
        assert!(loaded.0.state.read().unwrap().cells == state.cells);
        assert!(loaded.unsaved_cells().is_empty());
    }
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
