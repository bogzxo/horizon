use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use glam::{Affine3A, Quat, Vec2, Vec3};

use super::cache::{Digests, digest, save};
use super::flatten::flatten;
use super::key::Key;
use super::kitchen::Kitchen;
use super::light::LightCache;
use super::service::Live;
use super::*;
use crate::blockout3d::BlockShape;
use crate::blockout3d::csg::{BlockPart, CsgOperation};
use crate::components3d::{Breakable3D, Cause3D, Collider3D, ColliderShape3D, Mesh3D, RigidBody3D, Trial3D, cut_pieces_of, somebody_for_tests};
use crate::core::threading::WorkScheduler;
use crate::physics3d::{Filter, Physics3D};
use crate::render3d::{KeptLight, LightStore};
use crate::render3d::api::{CookedTexture, TextureFormat3D, TexturePart};
use crate::render3d::nanite::format::hash_matches;
use crate::render3d::nanite::gpu::{CLUSTER_BRICKS, PAGE_BYTES};
use crate::render3d::nanite::mesh3d::import::{self, ImportedImage, ImportedMesh, ImportedModel, ImportedNode, ImportedSkin};
use crate::render3d::nanite::mesh3d::rig::{Between, Clip, Influence, Joint, Keys, Track};
use crate::render3d::nanite::mesh3d::{TriMesh, primitives};
use crate::render3d::nanite::page::root_pages;
use crate::render3d::nanite::{BUILDER_VERSION, CookOptions, MeshAsset, NaniteMesh};
use crate::scene::{EntityId, Spatial, Transform3D, World};

/// A project of its own for each test.
struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("horizon-assets3d-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Its threads don't go behind all others, as those of a game do. Beside a build they would hardly get on.
    fn service(&self) -> CookService {
        let work = WorkScheduler::new(3);
        work.set_thread_start(|| ());
        CookService::new(&self.0, work)
    }

    fn cached(&self, extension: &str) -> Vec<PathBuf> {
        let Ok(files) = std::fs::read_dir(self.0.join(CACHE_DIRECTORY)) else { return vec![] };
        files.map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == extension)).collect()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_model_counts_by_the_size_of_its_files() {
    let project = Project::new();
    project.write("props/cup.glb", vec![0; 100_000]);
    project.write("props/tree.gltf", vec![0; 100_000]);
    project.write("props/tree.bin", vec![0; 2_000_000]);
    let service = project.service();
    let effort = |path: &str| service.effort(&MeshSource::File(AssetPath::new(path)));
    assert_eq!(["props/cup.glb", "props/cup.glb#Handle", "props/tree.gltf", "gone.glb"].map(effort), [2.0, 2.0, 22.0, 1.0]);
}

fn file(path: &str) -> MeshSource {
    MeshSource::File(AssetPath::new(path))
}

fn wait<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(answer) = ask() {
            return answer;
        }
        assert!(start.elapsed() < Duration::from_secs(120), "{what} takes too long");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn ended<T>(state: Option<CookState<T>>) -> Option<Result<T, CookFailure>> {
    match state.expect("the ticket is known") {
        CookState::Waiting | CookState::Cooking { .. } => None,
        CookState::Ready(ready) => Some(Ok(ready)),
        CookState::Failed(failure) => Some(Err(failure)),
    }
}

/// The result of the newest cook.
fn cooked(service: &CookService, ticket: CookTicket) -> Result<CookedMesh, CookFailure> {
    wait("cooking", || ended(service.update(ticket)))
}

fn cook(service: &mut CookService, source: MeshSource) -> Result<CookedMesh, CookFailure> {
    let ticket = service.request(source, CookOptions::default());
    cooked(service, ticket)
}

/// A field of `cells` by `cells` squares with hills, one metre wide.
fn field(cells: usize, height: f32, library: &str) -> String {
    let mut text = format!("{library}\nvt 0 0\n");
    for y in 0..=cells {
        for x in 0..=cells {
            let (u, v) = (x as f32 / cells as f32, y as f32 / cells as f32);
            text += &format!("v {u} {} {v}\n", height * (u * 9.0).sin() * (v * 7.0).cos());
        }
    }
    for y in 0..cells {
        for x in 1..=cells {
            let a = y * (cells + 1) + x;
            let b = a + cells + 1;
            text += &format!("f {a}/1 {b}/1 {}/1 {}/1\n", b + 1, a + 1);
        }
    }
    text
}

fn png(size: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(size, size, image::Rgba(pixel)).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// Work that keeps every worker busy until the sender is dropped.
fn keep_busy(work: &Arc<WorkScheduler>) -> mpsc::Sender<()> {
    let (gate, wait) = mpsc::channel::<()>();
    let wait = Arc::new(std::sync::Mutex::new(wait));
    for worker in 0..work.most_at_once() {
        let wait = wait.clone();
        let block = move |_| {
            _ = wait.lock().unwrap().recv();
            Ok(())
        };
        work.start(format!("busy-{worker}"), "busy", block, None, false);
    }
    gate
}

#[test]
fn a_path_has_one_spelling() {
    assert_eq!(AssetPath::new("models\\arch.glb"), AssetPath::new("models/arch.glb"));
    assert!(AssetPath::default().is_empty());
    let written = serde_json::to_string(&AssetPath::new("a/b.glb")).unwrap();
    assert_eq!(written, "\"a/b.glb\"");
    assert_eq!(serde_json::from_str::<AssetPath>(&written).unwrap(), AssetPath::new("a/b.glb"));
    let id = digest(b"abc");
    assert_eq!(serde_json::from_str::<CookId>(&serde_json::to_string(&id).unwrap()).unwrap(), id);
    for wrong in ["\"\"", "\"abc\"", "\"zz\"", "\"é\""] {
        assert!(serde_json::from_str::<CookId>(wrong).is_err());
    }
}

#[test]
fn same_input_hits_the_cache() {
    let project = Project::new();
    project.write("models/a.obj", field(12, 0.1, ""));
    let mut service = project.service();
    let first = cook(&mut service, file("models/a.obj")).unwrap();
    assert_eq!(service.stats(), CookStats { imported: 1, meshes_cooked: 1, textures_cooked: 0, hits: 0 });
    // The same request shares the result and starts nothing.
    cook(&mut service, file("models\\a.obj")).unwrap();
    assert_eq!(service.stats().hits, 0);

    // The next run of the program neither imports nor cooks, and has the same mesh.
    let mut service = project.service();
    let again = cook(&mut service, file("models/a.obj")).unwrap();
    assert_eq!(service.stats(), CookStats { hits: 1, ..CookStats::default() });
    assert_eq!((first.id, &first.file, &*first.slots), (again.id, &again.file, &*again.slots));
    assert_eq!(first.mesh.clusters(), again.mesh.clusters());
    assert_eq!(first.collision, again.collision);
    let mesh = NaniteMesh::read(&std::fs::read(&first.file).unwrap()).unwrap();
    assert_eq!((mesh.source.as_str(), mesh.header.source_triangles), ("a.obj", 288));

    // Other options and other names give other files.
    let options = CookOptions { collision_error: 0.5, ..CookOptions::default() };
    let ticket = service.request(file("models/a.obj"), options);
    assert_ne!(cooked(&service, ticket).unwrap().id, first.id);
    project.write("models/b.obj", field(12, 0.1, ""));
    assert_ne!(cook(&mut service, file("models/b.obj")).unwrap().id, first.id);
    assert_eq!(service.stats().meshes_cooked, 2);
    assert_eq!((project.cached("hmesh").len(), project.cached("json").len()), (3, 3));
}

#[test]
fn a_damaged_cache_is_cooked_again() {
    let project = Project::new();
    project.write("a.obj", field(8, 0.1, "mtllib a.mtl\nusemtl m"));
    project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
    project.write("a.png", png(4, [1, 2, 3, 255]));
    let whole = cook(&mut project.service(), file("a.obj")).unwrap();
    let bytes = std::fs::read(&whole.file).unwrap();
    drop(whole);
    let mut record = std::fs::read(&project.cached("json")[0]).unwrap();
    // Another warning or name would still be a record.
    let last = record.len() - 12;
    record[last] ^= 1;
    for (extension, content) in [("hmesh", &bytes[..5000]), ("json", b"{}"), ("json", &record), ("png", b"")] {
        std::fs::write(&project.cached(extension)[0], content).unwrap();
        let mut service = project.service();
        let again = cook(&mut service, file("a.obj")).unwrap();
        assert_eq!(service.stats().imported, 1, "{extension}");
        assert_eq!(std::fs::read(&again.file).unwrap(), bytes);
        again.textures[0].load().unwrap();
    }
}

/// Turns over some bits in a file, without changing its size.
fn spoil(file: &Path, places: impl IntoIterator<Item = usize>) {
    let mut bytes = std::fs::read(file).unwrap();
    places.into_iter().for_each(|at| bytes[at] ^= 0x55);
    std::fs::write(file, bytes).unwrap();
}

/// Reads a page like the renderer does. Returns whether it was damaged, and whether it is right in the end.
fn read_page(mesh: &dyn MeshAsset, page: usize) -> (bool, bool) {
    let mut block = vec![0; PAGE_BYTES];
    let record = &mesh.pages()[page];
    let whole = mesh.read_page(page as u32, &mut block).is_ok() && hash_matches(record, &block);
    (!whole, whole || mesh.mend_page(page as u32, &mut block) && hash_matches(record, &block))
}

/// The places of all pages in their file that aren't in memory from the start.
fn far_pages(mesh: &dyn MeshAsset) -> Vec<(usize, usize)> {
    let roots = root_pages(mesh);
    let pages = mesh.pages().iter().enumerate().filter(|(page, _)| !roots.contains(&(*page as u32)));
    pages.map(|(page, record)| (page, record.offset as usize)).collect()
}

#[test]
fn damaged_pages_are_cooked_again_while_the_mesh_is_in_use() {
    let project = Project::new();
    project.write("a.obj", field(150, 0.1, ""));
    let whole = cook(&mut project.service(), file("a.obj")).unwrap();
    let (path, pages) = (whole.file.clone(), far_pages(&*whole.mesh));
    let bytes = std::fs::read(&path).unwrap();
    assert!(pages.len() > 1, "{} pages", whole.mesh.pages().len());
    drop(whole);
    spoil(&path, pages.iter().map(|(_, offset)| offset + 1000));
    let mut service = project.service();
    let again = cook(&mut service, file("a.obj")).unwrap();
    assert_eq!((service.stats().imported, service.stats().meshes_cooked), (0, 0), "nobody has seen it yet");
    assert_eq!(read_page(&*again.mesh, pages[0].0), (true, true));
    assert_eq!(read_page(&*again.mesh, pages[1].0), (false, true), "all of the file is new");
    assert_eq!((service.stats().imported, service.stats().meshes_cooked), (1, 1));
    assert!(std::fs::read(&path).unwrap() == bytes);

    // The model is another one by now, so nobody can make this mesh again.
    spoil(&path, [pages[0].1]);
    let mut service = project.service();
    let old = cook(&mut service, file("a.obj")).unwrap();
    project.write("a.obj", field(3, 0.1, ""));
    assert_eq!(read_page(&*old.mesh, pages[0].0), (true, false));
}

#[test]
fn damaged_textures_are_cooked_again_when_they_are_read() {
    let project = Project::new();
    project.write("a.obj", field(8, 0.1, "mtllib a.mtl\nusemtl m"));
    project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
    project.write("a.png", png(64, [1, 2, 3, 255]));
    project.write("b.png", png(64, [4, 5, 6, 255]));
    let mut service = project.service();
    let of_model = cook(&mut service, file("a.obj")).unwrap().textures[0].clone();
    let ticket = service.request_texture(TextureSource::File(AssetPath::new("b.png")), TextureKind::Color);
    let of_material = wait("a texture", || ended(service.texture_update(ticket))).unwrap();
    for texture in [of_model, of_material] {
        let (picture, blocks) = (texture.load().unwrap().mips, texture.load_bc7().unwrap().mips);
        let made = service.stats().textures_cooked;
        let length = std::fs::metadata(&texture.file).unwrap().len() as usize;
        spoil(&texture.file, [length / 2]);
        assert!(texture.load().unwrap().mips == picture);
        assert_eq!(service.stats().textures_cooked, made + 1);
        // The blocks come from the picture, so nothing is cooked for them.
        if let Some(finished) = texture.finished_blocks() {
            let whole = std::fs::read(&finished).unwrap();
            let length = whole.len();
            for at in [0, length / 2, length - 1] {
                spoil(&finished, [at]);
                assert!(texture.load_bc7().unwrap().mips == blocks);
                assert!(std::fs::read(&finished).unwrap() == whole, "the file is mended too");
            }
        }
        assert_eq!(service.stats().textures_cooked, made + 1);
    }
}

/// A finished game has no models, so its files have to come out of the game again.
#[test]
fn a_game_brings_its_damaged_files_again() {
    let (project, game) = (Project::new(), Project::new());
    project.write("a.obj", field(150, 0.1, "mtllib a.mtl\nusemtl m"));
    project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
    project.write("a.png", png(64, [1, 2, 3, 255]));
    let path = AssetPath::new("a.obj");
    let cooked_here = cook(&mut project.service(), file("a.obj")).unwrap();
    let texture = &cooked_here.textures[0];
    let blocks = texture.load_bc7().unwrap().mips;
    let picture = texture.finished_blocks().unwrap_or_else(|| texture.file.clone());
    let mut index = packed::PackedIndex::new();
    index.add_mesh(&MeshSource::File(path.clone()), &CookOptions::default(), &cooked_here);
    game.write(&format!("{CACHE_DIRECTORY}/{PACKED_INDEX}"), index.to_json());
    let files = [cooked_here.file.clone(), picture];
    let of_game = |file: &Path| game.0.join(CACHE_DIRECTORY).join(file.file_name().unwrap());
    files.iter().for_each(|file| _ = std::fs::copy(file, of_game(file)).unwrap());
    let from = project.0.join(CACHE_DIRECTORY);
    let brought: Vec<_> = files.iter().map(|file| file.file_name().unwrap().to_owned()).collect();
    let bring = move |file: &Path| {
        let name = file.file_name().unwrap().to_owned();
        brought.contains(&name) && std::fs::copy(from.join(name), file).is_ok()
    };
    let start = || CookService::of_game(&game.0, WorkScheduler::new(3), bring.clone());
    let pages = far_pages(&*cooked_here.mesh);

    // One is damaged where it is read later, and the next time where it is read first. Then they are gone.
    for round in 0..3 {
        match round {
            0 => {
                spoil(&of_game(&files[0]), [pages[0].1]);
                spoil(&of_game(&files[1]), [100]);
            }
            1 => spoil(&of_game(&files[0]), [600]),
            _ => files.iter().for_each(|file| std::fs::remove_file(of_game(file)).unwrap()),
        }
        let mut service = start();
        let mesh = cook(&mut service, file("a.obj")).unwrap();
        assert_eq!(read_page(&*mesh.mesh, pages[0].0), (round == 0, true), "{round}");
        assert!(mesh.textures[0].load_bc7().unwrap().mips == blocks, "{round}");
        for file in &files {
            assert!(std::fs::read(file).unwrap() == std::fs::read(of_game(file)).unwrap(), "{round}");
        }
        assert_eq!((service.stats().imported, service.stats().meshes_cooked), (0, 0));
    }
}

#[test]
fn a_source_file_is_read_again_only_when_it_changed() {
    let project = Project::new();
    // Files are asked for by where they really are.
    let path = project.0.canonicalize().unwrap().join("a.bin");
    let write = |bytes: &[u8], ago: u64| {
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - ago)).unwrap();
    };
    let digests = Digests::default();
    let now = || digests.of(&path).unwrap();
    write(b"one", 100);
    assert_eq!(now(), digest(b"one"));
    // Nothing tells of this change, which shows that the file was not read.
    write(b"two", 100);
    assert_eq!(now(), digest(b"one"));
    // The watcher of the project does.
    digests.forget(&project.0, &AssetPath::new("a.bin"));
    assert_eq!(now(), digest(b"two"));
    write(b"one", 50);
    assert_eq!(now(), digest(b"one"), "another time");
    write(b"three", 50);
    assert_eq!(now(), digest(b"three"), "another size");
    // A file that has just changed can change again within the same time.
    std::fs::write(&path, b"four").unwrap();
    let time = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(now(), digest(b"four"));
    std::fs::write(&path, b"five").unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    assert_eq!(now(), digest(b"five"));
    std::fs::remove_file(&path).unwrap();
    assert!(digests.of(&path).is_err());
}

#[test]
fn the_next_start_knows_what_source_files_hold() {
    let project = Project::new();
    let root = project.0.canonicalize().unwrap();
    let (path, kept) = (root.join("sub").join("a.bin"), root.join("cache").join("x.seen"));
    let write = |bytes: &[u8], ago: u64| {
        project.write("sub/a.bin", bytes);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - ago)).unwrap();
    };
    let start = || Digests::kept_in(kept.clone());
    write(b"one", 100);
    assert_eq!(start().of(&path).unwrap(), digest(b"one"));
    // As nothing tells of this change, the file was not read.
    write(b"two", 100);
    let running = start();
    assert_eq!(running.of(&path).unwrap(), digest(b"one"));
    // Another file is no reason to read this one, but its folder is.
    running.forget(&project.0, &AssetPath::new("su"));
    assert_eq!(running.of(&path).unwrap(), digest(b"one"));
    running.forget(&project.0, &AssetPath::new("sub"));
    assert_eq!(start().of(&path).unwrap(), digest(b"two"));
    // Somebody ended while they wrote.
    let mut text = std::fs::read(&kept).unwrap();
    text.extend(b"0123 7 \xff");
    std::fs::write(&kept, text).unwrap();
    assert_eq!(start().of(&path).unwrap(), digest(b"two"));
    // The list doesn't grow with every change.
    for ago in 200..400 {
        write(b"two", ago);
        running.of(&path).unwrap();
    }
    start().of(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&kept).unwrap().lines().count(), 1);
}

#[test]
fn a_picture_that_is_in_the_cache_is_not_read() {
    let project = Project::new();
    let write = |name: &str, bytes: &[u8]| {
        project.write(name, bytes);
        let file = std::fs::File::options().write(true).open(project.0.join(name)).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
    };
    let [colour, normal] = [png(8, [9, 8, 7, 255]), png(8, [128, 128, 255, 255])];
    write("a.png", &colour);
    write("b.png", &normal);
    let start = || {
        let mut service = project.service();
        let path = AssetPath::new;
        let surface = TextureSource::surface(&path("a.png"), &path(""), &path("b.png")).unwrap();
        let mut ask = |source, kind| {
            let ticket = service.request_texture(source, kind);
            wait("a texture", || ended(service.texture_state(ticket)))
        };
        let all = [
            ask(TextureSource::File(path("a.png")), TextureKind::Color),
            ask(TextureSource::File(path("a.png")), TextureKind::Data),
            ask(surface, TextureKind::Data),
        ];
        (all.map(|texture| texture.map(|texture| (texture.id, texture.name))), service.stats())
    };
    let (first, stats) = start();
    let first = first.map(Result::unwrap);
    assert_eq!((stats.textures_cooked, stats.hits), (3, 0));
    // With the same size and time these are the same pictures for the service, and they can't be read any more.
    write("a.png", &vec![0; colour.len()]);
    write("b.png", &vec![0; normal.len()]);
    let (again, stats) = start();
    assert_eq!(again.map(Result::unwrap), first);
    assert_eq!((stats.textures_cooked, stats.hits), (0, 3));
    // Another picture is read.
    project.write("a.png", png(8, [1, 2, 3, 255]));
    let (other, stats) = start();
    assert!(other[0].as_ref().is_ok_and(|other| *other != first[0]));
    assert_eq!(stats.textures_cooked, 2);
}

#[test]
fn unused_files_leave_the_cache_after_a_month() {
    let project = Project::new();
    let days = |file: &Path, days: u64| {
        let time = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
        std::fs::OpenOptions::new().write(true).open(file).unwrap().set_modified(time).unwrap();
    };
    project.write("a.obj", field(4, 0.1, "mtllib a.mtl\nusemtl m"));
    project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
    project.write("a.png", png(4, [1, 2, 3, 255]));
    project.write("b.obj", field(5, 0.1, ""));
    let open = || {
        let service = project.service();
        wait("cleaning", || (service.work().active_count() == 0).then_some(()));
        service
    };
    let mut service = open();
    let [a, b] = ["a.obj", "b.obj"].map(|path| cook(&mut service, file(path)).unwrap().file);
    let all = |extension| project.cached(extension);
    let own = ["hmesh", "json", "png"].map(all).concat();
    assert_eq!(own.len(), 5);

    // Everything is 29 days old, and then one model is used.
    own.iter().for_each(|file| days(file, 29));
    let mut service = open();
    cook(&mut service, file("a.obj")).unwrap();
    assert_eq!((service.stats().hits, ["hmesh", "json", "png"].map(all).concat().len()), (1, 5));
    let used: Vec<_> =
        own.iter().filter(|f| f.metadata().unwrap().modified().unwrap().elapsed().unwrap().as_secs() < 3600).collect();
    assert_eq!(used.len(), 3, "a mesh, a record and a texture");
    // Two days later the other one is too old. So is what a crash left. What others put there stays.
    own.iter().filter(|file| !used.contains(file)).for_each(|file| days(file, 31));
    let cache = |name: &str| format!("{CACHE_DIRECTORY}/{name}");
    let id = digest(b"x");
    let (left, others) = (
        cache(&format!("{id}.hmesh.1f.tmp")),
        [cache("notes.json"), cache(&format!("{id}.txt")), cache(&format!("sub/{id}.png")), format!("{id}.hmesh")],
    );
    for path in others.iter().chain([&left]) {
        project.write(path, "x");
        days(&project.0.join(path), 99);
    }
    let mut service = open();
    assert!(a.exists() && !b.exists() && !project.0.join(left).exists());
    assert_eq!((all("hmesh").len(), all("png").len(), all("json").len()), (1, 1, 2));
    assert!(others.iter().all(|path| project.0.join(path).exists()));
    // It is simply cooked again.
    cook(&mut service, file("b.obj")).unwrap();
    assert_eq!(service.stats().meshes_cooked, 1);
}

/// From far away a bush is made of bricks, and what is empty in the texture of its leaves is empty there too.
#[test]
fn bricks_of_a_bush_know_the_holes_of_its_leaves() {
    let project = Project::new();
    let mut leaves = String::from("mtllib a.mtl\nusemtl leaf\n");
    // Leaves on the one side of the bush show the left half of the picture, and those on the other side its right half.
    for (from, to) in [(0.1, 0.4), (0.6, 0.9)] {
        leaves += &format!("vt {from} 0\nvt {to} 0\nvt {to} 1\nvt {from} 1\n");
    }
    for leaf in 0..20_000 {
        // Spread evenly over a ball, each turned another way.
        let part = |step: f32| (leaf as f32 * step).fract() * 2.0 - 1.0;
        let middle = Vec3::new(part(0.7549), part(0.5698), part(0.4302));
        let turn = Quat::from_euler(glam::EulerRot::XYZ, part(0.618) * 3.0, part(0.414) * 3.0, part(0.732) * 3.0);
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let at = middle.normalize_or_zero() * middle.length().min(1.0) + turn * Vec3::new(x, y, 0.0) * 0.03;
            leaves += &format!("v {} {} {}\n", at.x, at.y, at.z);
        }
        leaves += if middle.x < 0.0 { "f -4/1 -3/2 -2/3 -1/4\n" } else { "f -4/5 -3/6 -2/7 -1/8\n" };
    }
    project.write("a.obj", leaves);
    project.write("a.mtl", "newmtl leaf\nmap_Kd a.png\nmap_d a.png\n");
    let mut service = project.service();
    // How far the finest bricks reach along x, with all of the picture empty, its left half, and nothing.
    let [none, half, all] = [64, 32, 0].map(|empty| {
        let picture =
            image::RgbaImage::from_fn(64, 64, |x, _| image::Rgba([40, 90, 20, if x < empty { 0 } else { 255 }]));
        let mut bytes = std::io::Cursor::new(vec![]);
        picture.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        project.write("a.png", bytes.into_inner());
        service.changed(&AssetPath::new("a.png"));
        let cooked = cook(&mut service, file("a.obj")).unwrap();
        let mesh = NaniteMesh::read(&std::fs::read(&cooked.file).unwrap()).unwrap();
        let bricks = mesh.clusters.iter().filter(|cluster| cluster.layout_bits & CLUSTER_BRICKS != 0);
        let finest = bricks.clone().map(|cluster| cluster.self_error).fold(f32::MAX, f32::min);
        let reach = bricks.filter(|cluster| cluster.self_error == finest).map(|cluster| {
            let (middle, half) = (cluster.cull_center[0], cluster.half_extent[0]);
            [middle - half, middle + half]
        });
        reach.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
    });
    println!("bricks from {none:?} for empty leaves, {half:?} for half of them, {all:?} for whole ones");
    assert_eq!(none, None);
    let (half, all) = (half.unwrap(), all.unwrap());
    assert!(all[0] < -0.9 && all[1] > 0.9 && half[0] > -0.3 && half[1] > 0.9);
}

/// Programs of several versions share a cache.
#[test]
fn files_in_another_form_are_left_alone() {
    let project = Project::new();
    let model = field(4, 0.1, "mtllib a.mtl\nusemtl m");
    project.write("a.obj", &model);
    project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
    project.write("a.png", png(4, [1, 2, 3, 255]));
    let cook = || {
        let mut service = project.service();
        wait("cleaning", || (service.work().active_count() == 0).then_some(()));
        let mesh = cook(&mut service, file("a.obj")).unwrap();
        mesh.textures.iter().for_each(|texture| drop(texture.load_bc7().unwrap()));
        (service.stats(), mesh)
    };
    // The names they have without a number are those of the programs before the first number.
    let source = digest(model.as_bytes());
    let record = Key::new("record").cooker(&CookOptions::default()).part(b"a.obj").part(&source.0).finish();
    let picture = cook().1.textures[0].file.clone();
    let record = project.0.join(CACHE_DIRECTORY).join(format!("{record}.json"));
    let light = project.0.join(CACHE_DIRECTORY).join(format!("{}.hlight", Key::new("light").part(b"noon").finish()));
    let others = [record, light, picture.with_extension("bc7"), picture.with_extension("bc5")];
    let of_others = || others.iter().all(|file| std::fs::read(file).is_ok_and(|bytes| bytes == b"another form"));
    // The cache of the other version, and nothing else.
    std::fs::remove_dir_all(project.0.join(CACHE_DIRECTORY)).unwrap();
    std::fs::create_dir_all(project.0.join(CACHE_DIRECTORY)).unwrap();
    others.iter().for_each(|file| std::fs::write(file, "another form").unwrap());

    let cache = LightCache::new(&project.0);
    assert_eq!(cache.load(b"noon"), KeptLight::Missing);
    cache.save(b"noon", vec![1, 2, 3]);
    let (first, _) = cook();
    assert_eq!((first.hits, first.imported), (0, 1));
    assert!(of_others());
    // Each finds its own the next time.
    let (second, _) = cook();
    assert_eq!((second.hits, second.imported, second.meshes_cooked, second.textures_cooked), (1, 0, 0, 0));
    assert_eq!(cache.load(b"noon"), KeptLight::There(vec![1, 2, 3]));
    assert!(of_others());

    // When nobody uses the other version any more its files go, and ours stay.
    let month = SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    for file in &others {
        std::fs::OpenOptions::new().write(true).open(file).unwrap().set_modified(month).unwrap();
    }
    let (third, _) = cook();
    assert_eq!((third.hits, third.imported), (1, 0));
    assert!(others.iter().all(|file| !file.exists()));
}

#[test]
fn a_copy_of_a_project_cooks_nothing_again() {
    let [first, copy, shared] = [Project::new(), Project::new(), Project::new()];
    let open = |project: &Project| {
        let kitchen = Kitchen::with_shared(project.0.clone(), Some((shared.0.clone(), "nanite")));
        CookService::with_kitchen(kitchen, WorkScheduler::new(3))
    };
    for project in [&first, &copy] {
        project.write("a.obj", field(4, 0.1, "mtllib a.mtl\nusemtl m"));
        project.write("a.mtl", "newmtl m\nmap_Kd a.png\n");
        project.write("a.png", png(4, [1, 2, 3, 255]));
    }
    let mut service = open(&first);
    let cooked = cook(&mut service, file("a.obj")).unwrap();
    assert!(cooked.file.starts_with(&shared.0) && cooked.textures[0].file.starts_with(&shared.0));
    assert!(first.cached("hmesh").is_empty());
    let mut service = open(&copy);
    assert_eq!(cook(&mut service, file("a.obj")).unwrap().file, cooked.file);
    let CookStats { imported, meshes_cooked, textures_cooked, .. } = service.stats();
    assert_eq!((imported, meshes_cooked, textures_cooked), (0, 0, 0));

    // What a project has in a cache of its own counts too.
    let mut service = first.service();
    first.write("b.obj", field(5, 0.1, ""));
    let own = cook(&mut service, file("b.obj")).unwrap().file;
    assert!(own.starts_with(&first.0));
    let mut service = open(&first);
    assert_eq!(cook(&mut service, file("b.obj")).unwrap().file, own);
    assert_eq!(service.stats().meshes_cooked, 0);
}

#[test]
fn cleaning_never_follows_a_link() {
    let (project, elsewhere) = (Project::new(), Project::new());
    let name = format!("{}.hmesh", digest(b"x"));
    let old = |project: &Project, path: &str| {
        project.write(path, "x");
        let time = SystemTime::now() - Duration::from_secs(99 * 24 * 60 * 60);
        std::fs::OpenOptions::new().write(true).open(project.0.join(path)).unwrap().set_modified(time).unwrap();
    };
    old(&elsewhere, &name);
    std::fs::create_dir_all(project.0.join(".hex/cache")).unwrap();
    let link = project.0.join(CACHE_DIRECTORY);
    // A junction is the link that any user of Windows may make.
    #[cfg(windows)]
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link.to_str().unwrap().replace('/', "\\"), elsewhere.0.to_str().unwrap().into()])
        .output()
        .unwrap()
        .status
        .success();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&elsewhere.0, &link).is_ok();
    assert!(made && link.join(&name).exists());
    let service = project.service();
    wait("cleaning", || (service.work().active_count() == 0).then_some(()));
    assert!(elsewhere.0.join(&name).exists());
    // Takes away the link alone.
    std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link)).unwrap();
    // The same file in a folder of the project goes, so the link was the reason.
    old(&project, &format!("{CACHE_DIRECTORY}/{name}"));
    let service = project.service();
    wait("cleaning", || (service.work().active_count() == 0).then_some(()));
    assert!(!link.join(&name).exists() && elsewhere.0.join(&name).exists());
}

#[test]
fn edited_source_recooks_and_swaps() {
    let project = Project::new();
    let path = AssetPath::new("models/a.obj");
    project.write("models/a.obj", field(8, 0.1, ""));
    let mut service = project.service();
    let ticket = service.request(file("models/a.obj"), CookOptions::default());
    let old = cooked(&service, ticket).unwrap();
    let now = |service: &CookService| ended(service.state(ticket)).expect("the old mesh stays").unwrap().id;

    project.write("models/a.obj", field(8, 0.2, ""));
    let gate = keep_busy(service.work());
    service.changed(&AssetPath::new("models/other.obj"));
    assert!(matches!(service.update(ticket), Some(CookState::Ready(_))), "another file is no reason to cook");
    service.changed(&path);
    assert!(matches!(service.update(ticket), Some(CookState::Waiting)));
    assert_eq!(now(&service), old.id);
    drop(gate);
    let new = cooked(&service, ticket).unwrap();
    assert_ne!(new.id, old.id);
    assert_eq!(now(&service), new.id);
    assert_ne!(new.mesh.header().bounds_max, old.mesh.header().bounds_max);
    // The old one can still be drawn from.
    let mut page = vec![0; crate::render3d::nanite::gpu::PAGE_BYTES];
    old.mesh.read_page(0, &mut page).unwrap();

    // A broken edit keeps the mesh and says why, and so does a missing file.
    project.write("models/a.obj", "v 1 2\nf 1 2 3\n");
    service.changed(&path);
    assert!(matches!(cooked(&service, ticket), Err(CookFailure::Import(_))));
    assert_eq!(now(&service), new.id);
    std::fs::remove_file(project.0.join("models/a.obj")).unwrap();
    service.changed(&AssetPath::new("models"));
    let gone = cooked(&service, ticket).err().unwrap();
    assert!(
        matches!(&gone, CookFailure::File { source, .. } if source.kind() == std::io::ErrorKind::NotFound),
        "{gone}"
    );
    assert_eq!(now(&service), new.id);
    project.write("models/a.obj", field(8, 0.1, ""));
    service.changed(&AssetPath::new("Models/A.obj"));
    assert_eq!(cooked(&service, ticket).unwrap().id, old.id);
    assert_eq!(now(&service), old.id);

    // A recook that is cancelled leaves the mesh, and the next change starts it again.
    let gate = keep_busy(service.work());
    project.write("models/a.obj", field(8, 0.3, ""));
    service.changed(&path);
    service.cancel(ticket);
    drop(gate);
    assert!(matches!(cooked(&service, ticket), Err(CookFailure::Cancelled)));
    assert_eq!(now(&service), old.id);
    service.changed(&path);
    assert_ne!(cooked(&service, ticket).unwrap().id, old.id);
}

#[test]
fn cancel_leaves_no_partial_file() {
    let project = Project::new();
    let folder = project.0.join(CACHE_DIRECTORY);
    // Without the list of what source files hold. It is begun as soon as one of them is older than three seconds.
    let cooked_ones = |file: &std::io::Result<std::fs::DirEntry>| file.as_ref().unwrap().path().extension().is_none_or(|e| e != "seen");
    let files = || std::fs::read_dir(&folder).map_or(0, |files| files.filter(cooked_ones).count());

    // Half-way through writing a file.
    let live = Live::default();
    let result = save(&folder.join("a.hmesh"), &live, |out| {
        out.write_all(&[1; 3000]).unwrap();
        assert_eq!(files(), 1, "the file is being written");
        live.cancel();
        assert!(out.write_all(&[1; 3000]).is_err());
        // Whatever the writer makes of it.
        Ok(())
    });
    assert!(matches!(result, Err(CookFailure::Cancelled)));
    assert_eq!(files(), 0);

    // Half-way through a cook, at several places. A smaller mesh is done before anybody sees that it was at 0.9.
    project.write("a.obj", field(300, 0.1, ""));
    let mut service = project.service();
    for progress in [0.0, 0.3, 0.6, 0.9] {
        let ticket = service.request(file("a.obj"), CookOptions::default());
        wait("the cook", || match service.state(ticket).unwrap() {
            CookState::Cooking { progress: now } => (now >= progress).then_some(()),
            CookState::Waiting => None,
            _ => panic!("the cook ended before {progress}"),
        });
        service.cancel(ticket);
        assert!(matches!(service.state(ticket), Some(CookState::Failed(CookFailure::Cancelled))));
        wait("stopping", || (service.work().active_count() == 0).then_some(()));
        assert_eq!((files(), service.stats().meshes_cooked), (0, 0), "cancelled at {progress}");
    }
    // Asking again cooks it after all, and cancelling what is done does nothing.
    let ticket = service.request(file("a.obj"), CookOptions::default());
    cooked(&service, ticket).unwrap();
    service.cancel(ticket);
    assert!(matches!(service.state(ticket), Some(CookState::Ready(_))));
    assert_eq!(files(), 2);
}

#[test]
fn requests_share_a_cook_until_the_last_one_gives_up() {
    let project = Project::new();
    project.write("a.obj", field(8, 0.1, ""));
    project.write("b.obj", field(8, 0.1, ""));
    let mut service = project.service();
    let gate = keep_busy(service.work());
    assert!(!service.is_at_work());
    let mut ask = |path| service.request(file(path), CookOptions::default());
    let [a, b, c, d] = [ask("a.obj"), ask("a.obj"), ask("b.obj"), ask("b.obj")];
    assert!(matches!(service.state(a), Some(CookState::Waiting)) && service.is_at_work());
    service.cancel(a);
    service.release(c);
    service.release(d);
    assert!(service.state(c).is_none() && service.state(CookTicket(99)).is_none());
    drop(gate);
    cooked(&service, b).unwrap();
    assert!(matches!(service.state(a), Some(CookState::Failed(CookFailure::Cancelled))));
    // The cancelled ones make room for others although they never ran.
    let late = service.request(file("b.obj"), CookOptions::default());
    cooked(&service, late).unwrap();
    assert_eq!(service.stats().meshes_cooked, 2);
    wait("resting", || (!service.is_at_work()).then_some(()));

    // Nobody can ask a service that is gone, so it stops.
    let work = service.work().clone();
    let gate = keep_busy(&work);
    service.request(file("a.obj"), CookOptions { collision_error: 1.0, ..CookOptions::default() });
    drop((service, gate));
    wait("stopping", || (work.active_count() == 0).then_some(()));
    assert_eq!(project.cached("hmesh").len(), 2);
}

#[test]
fn nothing_keeps_a_mesh_that_nobody_has_any_more() {
    let project = Project::new();
    project.write("a.obj", field(4, 0.1, ""));
    project.write("b.obj", field(5, 0.1, ""));
    let mut service = project.service();
    let ticket = service.request(file("a.obj"), CookOptions::default());
    let first = Arc::downgrade(&cooked(&service, ticket).unwrap().mesh);
    let other = Arc::downgrade(&cook(&mut service, file("b.obj")).unwrap().mesh);
    assert!(first.upgrade().is_some() && other.upgrade().is_some());

    // Nobody pumps the scheduler. The service keeps the version before the newest one, so the model is made anew twice.
    for cells in [6, 7] {
        project.write("a.obj", field(cells, 0.2, ""));
        service.changed(&AssetPath::new("a.obj"));
        wait("cooking again", || (!service.is_renewing()).then_some(()));
    }
    let newest = Arc::downgrade(&cooked(&service, ticket).unwrap().mesh);
    wait("letting go of the first one", || first.upgrade().is_none().then_some(()));
    assert!(newest.upgrade().is_some());

    let work = Arc::downgrade(service.work());
    drop(service);
    wait("letting go of all", || (newest.upgrade().is_none() && other.upgrade().is_none() && work.upgrade().is_none()).then_some(()));
}

#[test]
fn a_service_that_goes_while_it_cooks_leaves_nothing() {
    let project = Project::new();
    let mut service = project.service();
    project.write("done.obj", field(4, 0.1, ""));
    let done = Arc::downgrade(&cook(&mut service, file("done.obj")).unwrap().mesh);
    let tickets: Vec<_> = (0..12)
        .map(|at| {
            let name = format!("{at}.obj");
            project.write(&name, field(100 + at, 0.1, ""));
            service.request(file(&name), CookOptions::default())
        })
        .collect();
    let is_cooking = |ticket: &CookTicket| matches!(service.state(*ticket), Some(CookState::Cooking { .. }));
    wait("the first cook", || tickets.iter().any(is_cooking).then_some(()));
    assert!(matches!(service.state(tickets[11]), Some(CookState::Waiting)));

    let work = Arc::downgrade(service.work());
    drop(service);
    wait("letting go of all", || (done.upgrade().is_none() && work.upgrade().is_none()).then_some(()));
}

#[test]
fn many_cooks_get_along_with_one_worker() {
    let project = Project::new();
    let mut service = CookService::new(&project.0, WorkScheduler::new(1));
    let tickets: Vec<_> = (0..6)
        .map(|i| {
            let path = format!("{i}.obj");
            // Every third one is missing.
            if i % 3 != 2 {
                project.write(&path, field(4 + i, 0.1, ""));
            }
            service.request(file(&path), CookOptions::default())
        })
        .collect();
    let good: Vec<_> = tickets.iter().map(|ticket| cooked(&service, *ticket).is_ok()).collect();
    assert_eq!(good, [true, true, false, true, true, false]);
}

#[test]
fn blocks_of_one_shape_share_a_mesh() {
    let project = Project::new();
    let mut service = project.service();
    let block = |shape, x| MeshSource::Block(BlockSpec { shape, size: Vec3::new(x, 1.0, 1.0) });
    let one = cook(&mut service, block(BlockShape::Box, 1.0)).unwrap();
    let long = cook(&mut service, block(BlockShape::Box, 7.0)).unwrap();
    assert_eq!(one.id, long.id);
    assert_eq!((service.stats().meshes_cooked, one.materials.len(), one.slots.len()), (1, 1, 1));
    assert_ne!(cook(&mut service, block(BlockShape::Wedge, 1.0)).unwrap().id, one.id);

    // Two blocks that cannot be, for two reasons.
    for (x, reason) in [(f32::NAN, "isn't a finite number"), (-1.0, "must be between")] {
        let failure = cook(&mut service, block(BlockShape::Box, x)).err().unwrap();
        assert!(matches!(failure, CookFailure::Block(_)) && failure.to_string().contains(reason), "{failure}");
    }

    // A cooked file can be a source too, and is used where it lies.
    std::fs::copy(&one.file, project.0.join("box.hmesh")).unwrap();
    let ticket = service.request(file("box.hmesh"), CookOptions::default());
    let opened = cooked(&service, ticket).unwrap();
    assert_eq!(opened.mesh.clusters(), one.mesh.clusters());
    assert!(opened.file.ends_with("box.hmesh"));
    project.write("box.hmesh", "nothing");
    service.changed(&AssetPath::new("box.hmesh"));
    assert!(matches!(cooked(&service, ticket), Err(CookFailure::HMesh { .. })));
}

#[test]
fn a_changed_texture_does_not_cook_the_mesh_again() {
    let project = Project::new();
    project.write("art/models/a.obj", field(8, 0.1, "mtllib a.mtl\nusemtl wall"));
    let material =
        "newmtl wall\nmap_Kd ../textures/wall.png\nmap_Pr ../textures/wall.png\nmap_Bump ../textures/n.png\n";
    project.write("art/models/a.mtl", material);
    project.write("art/textures/wall.png", png(4, [10, 20, 30, 255]));
    let mut service = project.service();
    let ticket = service.request(file("art/models/a.obj"), CookOptions::default());
    let first = cooked(&service, ticket).unwrap();
    assert_eq!(&*first.slots, ["wall"]);
    assert!(first.warnings.iter().any(|w| w.contains("art/textures/n.png")), "{:?}", first.warnings);
    let wall = first.materials[0].clone().unwrap();
    assert_eq!((wall.name.as_str(), wall.normal_map), ("wall", None));
    let color = &first.textures[wall.base_color_map.unwrap()];
    let orm = &first.textures[wall.orm_map.unwrap()];
    assert_eq!(
        (color.size, color.kind, orm.kind, first.textures.len()),
        (512, TextureKind::Color, TextureKind::Data, 2)
    );
    assert_eq!(color.load().unwrap().mips[9], [10, 20, 30, 255]);
    assert_eq!(orm.load().unwrap().mips[0][..3], [255, 10, 255]);

    // The picture that was missing appears.
    project.write("art/textures/n.png", png(4, [128, 128, 255, 255]));
    service.changed(&AssetPath::new("art/textures/n.png"));
    let second = cooked(&service, ticket).unwrap();
    assert_eq!(second.textures.len(), 3);
    assert_eq!(second.textures[second.materials[0].as_ref().unwrap().normal_map.unwrap()].size, 512);
    // Another one changes.
    project.write("art/textures/wall.png", png(4, [90, 20, 30, 255]));
    service.changed(&AssetPath::new("art/textures"));
    let third = cooked(&service, ticket).unwrap();
    assert_ne!(third.textures, second.textures);
    assert_eq!((first.id, second.id), (second.id, third.id));
    assert_eq!((service.stats().meshes_cooked, service.stats().textures_cooked), (1, 6), "the bumps go into the third picture");
    // And changes back, without telling anybody. The next start sees it all the same.
    project.write("art/textures/wall.png", png(4, [10, 20, 30, 255]));
    let mut service = project.service();
    assert_eq!(cook(&mut service, file("art/models/a.obj")).unwrap().textures, second.textures);
    assert_eq!((service.stats().meshes_cooked, service.stats().textures_cooked), (0, 0));
}

#[test]
fn a_model_cannot_leave_its_project() {
    let outside = Project::new();
    outside.write("secret.png", png(4, [1, 2, 3, 255]));
    let project = Project(outside.0.join("project"));
    project.write("models/a.obj", field(2, 0.1, "mtllib a.mtl\nusemtl m"));
    project.write("models/a.mtl", "newmtl m\nmap_Kd ../../secret.png\n");
    let mut service = project.service();
    let failure = cook(&mut service, file("models/a.obj")).err().unwrap();
    assert!(matches!(failure, CookFailure::Import(_)) && failure.to_string().contains("is outside"), "{failure}");
    for path in ["../secret.obj", "C:/secret.obj", "/secret.obj", "", "models/", "../secret.hmesh"] {
        assert!(matches!(cook(&mut service, file(path)), Err(CookFailure::File { .. })), "{path}");
    }
    let secret = service.request_texture(TextureSource::File(AssetPath::new("../secret.png")), TextureKind::Color);
    assert!(wait("the texture", || ended(service.texture_state(secret))).is_err());
}

/// A map with 2 x 2 images of a ground is the same texture as without them, and one that can't be cut in the middle is an error.
#[test]
fn a_map_with_variants_has_to_be_divisible() {
    let project = Project::new();
    project.write("even.png", png(8, [40, 0, 0, 255]));
    project.write("odd.png", png(5, [40, 0, 0, 255]));
    let mut service = project.service();
    let mut cooked = |name: &str, has_variants: bool| {
        let source = TextureSource::File(AssetPath::new(name));
        let source = if has_variants { TextureSource::Variants(Box::new(source)) } else { source };
        let ticket = service.request_texture(source, TextureKind::Color);
        wait("the texture", || ended(service.texture_state(ticket))).map(|file| file.id).map_err(|why| why.to_string())
    };
    assert_eq!(cooked("even.png", true).unwrap(), cooked("even.png", false).unwrap());
    // Also when it is in the cache as a whole already.
    assert!(cooked("odd.png", false).is_ok());
    let why = cooked("odd.png", true).unwrap_err();
    assert!(why.contains("odd.png") && why.contains("5 x 5 pixels can't be divided into 2 x 2 variants"), "{why}");
}

#[test]
fn textures_are_cooked_on_their_own_too() {
    let project = Project::new();
    project.write("rough.png", png(4, [40, 0, 0, 255]));
    project.write("metal.png", png(8, [80, 0, 0, 255]));
    let [none, rough, metal] = ["", "rough.png", "metal.png"].map(AssetPath::new);
    let mut service = project.service();
    let orm = TextureSource::Orm { occlusion: none.clone(), roughness: rough.clone(), metallic: metal, normal: none.clone() };
    let ticket = service.request_texture(orm, TextureKind::Data);
    let first = wait("the texture", || ended(service.texture_state(ticket))).unwrap();
    assert_eq!(first.load().unwrap().mips[0][..4], [255, 40, 80, 255]);
    project.write("rough.png", png(4, [50, 0, 0, 255]));
    service.changed(&rough);
    let second = wait("the texture", || ended(service.texture_update(ticket))).unwrap();
    assert_eq!(second.load().unwrap().mips[0][..4], [255, 50, 80, 255]);
    let white = TextureSource::Orm { occlusion: none.clone(), roughness: none.clone(), metallic: none.clone(), normal: none };
    let ticket = service.request_texture(white, TextureKind::Data);
    assert_eq!(wait("white", || ended(service.texture_state(ticket))).unwrap().load().unwrap().mips[9], [255; 4]);
    let mut heights = |orm: &AssetPath, height: &AssetPath| {
        let ticket = service.request_texture(
            TextureSource::Heights { orm: orm.clone(), height: height.clone(), normal: AssetPath::default() },
            TextureKind::Data,
        );
        wait("the heights", || ended(service.texture_state(ticket))).unwrap().load().unwrap().mips[0][..4].to_vec()
    };
    let metal = AssetPath::new("metal.png");
    assert_eq!(heights(&rough, &metal), [50, 0, 0, 80], "the red of the second is the alpha");
    assert_eq!(heights(&AssetPath::new(""), &metal), [255, 255, 0, 80], "nothing says that it is metal");
    // A slope that gets brighter to the right leans to the left, and one that gets brighter downwards leans to the top.
    let slope = |downwards: bool| {
        let at = move |x: u32, y: u32| if downwards { y } else { x };
        let picture = image::RgbaImage::from_fn(512, 512, |x, y| image::Rgba([(at(x, y) / 2) as u8, 0, 0, 255]));
        let mut bytes = std::io::Cursor::new(vec![]);
        picture.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    };
    for (name, downwards, leaning) in [("right.png", false, 0), ("down.png", true, 1)] {
        project.write(name, slope(downwards));
        let ticket = service.request_texture(TextureSource::Slopes(AssetPath::new(name)), TextureKind::Normal);
        let mips = wait("the normals", || ended(service.texture_state(ticket))).unwrap().load().unwrap().mips;
        let texel = &mips[1][(128 * 256 + 128) * 4..][..3];
        // Once across the texture it climbs by 1, which is as steep as 1 to `SLOPE_DEPTH`.
        let wanted = 127.5 * TextureSource::SLOPE_DEPTH / (1.0 + TextureSource::SLOPE_DEPTH.powi(2)).sqrt();
        let lean = f32::from(texel[leaning]) - 127.5;
        assert!((lean.abs() - wanted).abs() < 1.5 && (lean < 0.0) != downwards, "{name}: {texel:?}");
        assert!((126..=129).contains(&texel[1 - leaning]) && texel[2] > 250, "{name}: {texel:?}");
    }
    // The other kind of ticket is not mixed up with it.
    assert!(service.state(ticket).is_none());
}

/// Workers make the shapes of a large model while the game waits, at the sizes its colliders have, and the first tick has them.
#[test]
fn large_shapes_are_made_beside_a_game_that_waits() {
    let project = Project::new();
    let mut text = String::new();
    for i in 0..41 * 41 {
        text += &format!("v {} {} {}\n", i % 41, (i % 7) as f32 * 0.01, i / 41);
    }
    for at in (0..40 * 40).map(|i| i / 40 * 41 + i % 40 + 1) {
        text += &format!("f {} {} {} {}\n", at, at + 41, at + 42, at + 1);
    }
    project.write("land.obj", text);
    let asset = AssetPath::new("land.obj");
    let mut world = World::new();
    for (x, scale) in [(0.0, 1.0), (100.0, 2.0)] {
        let id = world.spawn("Land");
        world.add(id, Mesh3D { asset: asset.clone(), ..Default::default() });
        world.add(id, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
        let place = Transform3D { position: Vec3::X * x, scale: Vec3::splat(scale), ..Default::default() };
        world.set_spatial(id, Spatial::D3(place));
    }
    // One that falls gets the hull.
    let mut other = World::new();
    let id = other.spawn("Raft");
    other.add(id, Mesh3D { asset: asset.clone(), ..Default::default() });
    other.add(id, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
    other.add(id, RigidBody3D::default());
    other.set_spatial(id, Spatial::D3(Transform3D::default()));
    let wanted = |world: &World| crate::components3d::wanted_of_meshes(world).remove(&asset).unwrap();
    assert_eq!(wanted(&world), [(Vec3::ONE, false), (Vec3::splat(2.0), false)]);
    assert_eq!(wanted(&other), [(Vec3::ONE, true)]);
    let mut service = project.service();
    assert_eq!(service.prepare_collisions(&world, true), 0, "nothing is there yet");
    let options = CookOptions { collision_error: 0.0, ..Default::default() };
    let ticket = service.request(MeshSource::File(asset.clone()), options);
    assert!(cooked(&service, ticket).unwrap().collision.indices.len() > 2_048);
    let started = std::time::Instant::now();
    while service.prepare_collisions(&world, false) > 0 {
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "it is never done");
        std::thread::yield_now();
    }
    service.provide_collisions(&mut world);
    world.fixed_update(1.0 / 60.0);
    let physics = world.resources.get::<Physics3D>().unwrap();
    for x in [20.4, 160.4] {
        let hit = physics.raycast(Vec3::new(x, 50.0, 20.7), -Vec3::Y, 100.0, Filter::default()).unwrap();
        assert!(hit.point.y.abs() < 0.2, "{x}: {hit:?}");
    }
}

#[test]
fn the_house_collider_follows_the_thickness_of_its_eaves() {
    use crate::components3d::{FloorPlan3D, RoofShape3D};
    use crate::nature::{Path3D, PathCorners3D};

    let project = Project::new();
    let mut service = project.service();
    let mut world = World::new();
    let house = world.spawn("House");
    world.add(house, FloorPlan3D { roof: RoofShape3D::Gable, ..FloorPlan3D::default() });
    world.add(house, Path3D {
        points: vec![Vec3::ZERO, Vec3::X * 8.0, Vec3::new(8.0, 0.0, 4.0), Vec3::Z * 4.0],
        closed: true,
        corners: PathCorners3D::Sharp,
        ..Path3D::default()
    });
    world.initialize_all();

    for thickness in [0.18, 0.31] {
        world.get_mut::<FloorPlan3D>(house).unwrap().roof_thickness = thickness;
        wait("the cooked eaves have the new thickness", || {
            service.provide_collisions(&mut world);
            world.fixed_update(1.0 / 60.0);
            let physics = world.resources.get::<Physics3D>()?;
            let ray = |y, direction| {
                physics.raycast(Vec3::new(3.19, y, -0.31), direction, 6.0, Filter::default())
                    .map(|hit| hit.point.y)
            };
            let top = ray(6.0, -Vec3::Y)?;
            let low = ray(1.0, Vec3::Y)?;
            ((top - low - thickness).abs() < 0.002).then_some(())
        });
    }
}

#[test]
fn a_cooked_mesh_collides_and_still_does_after_a_recook() {
    let project = Project::new();
    let floor = |y: f32| format!("v 0 {y} 0\nv 1 {y} 0\nv 1 {y} 1\nv 0 {y} 1\nf 1 4 3 2\n");
    let asset = AssetPath::new("floor.obj");
    project.write("floor.obj", floor(1.0));
    let world = || {
        let mut world = World::new();
        let id = world.spawn("Floor");
        world.add(id, Mesh3D { asset: asset.clone(), ..Default::default() });
        world.add(id, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
        world
    };
    let tick = |service: &mut CookService, world: &mut World| {
        service.provide_collisions(world);
        world.fixed_update(1.0 / 60.0);
        let physics = world.resources.get::<Physics3D>()?;
        let hit = physics.raycast(Vec3::new(0.4, 50.0, 0.7), -Vec3::Y, 100.0, Filter::default())?;
        Some((hit.point.y * 1000.0).round())
    };
    let mut game = world();
    let mut service = project.service();
    let ticket = service.request(MeshSource::File(asset.clone()), CookOptions::default());
    // The same model for another purpose. The older request decides.
    let other =
        service.request(MeshSource::File(asset.clone()), CookOptions { sdf_resolution: 0, ..Default::default() });
    let first = cooked(&service, ticket).unwrap();
    cooked(&service, other).unwrap();
    assert_eq!(tick(&mut service, &mut game), Some(1000.0));
    let shapes = |world: &World| world.resources.get::<Physics3D>().unwrap().shapes().len();
    let before = shapes(&game);

    // While it is cooked again, the old one stays.
    project.write("floor.obj", floor(3.0));
    let gate = keep_busy(service.work());
    service.changed(&asset);
    assert_eq!(tick(&mut service, &mut game), Some(1000.0));
    drop(gate);
    assert_ne!(cooked(&service, ticket).unwrap().id, first.id);
    cooked(&service, other).unwrap();
    assert_eq!(tick(&mut service, &mut game), Some(3000.0));
    assert_eq!(shapes(&game), before);

    // A world that comes later gets it too, and a broken edit takes nothing away.
    project.write("floor.obj", "f 1 2 3\n");
    service.changed(&asset);
    assert!(cooked(&service, ticket).is_err());
    assert_eq!(tick(&mut service, &mut world()), Some(3000.0));
    service.release(ticket);
    assert_eq!(tick(&mut service, &mut game), Some(3000.0));
}

fn picture(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> ImportedImage {
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| pixel(x, y)).collect();
    ImportedImage { name: "test".into(), width, height, pixels }
}

#[test]
fn mips_are_made_for_what_a_picture_means() {
    let sizes =
        [(1, 1, 512), (700, 300, 512), (800, 10, 1024), (2048, 2048, 2048), (3000, 3000, 4096), (16384, 9, 4096)];
    for (width, height, size) in sizes {
        assert_eq!(texture::size_for(width, height), size, "{width} by {height}");
    }
    let make = |image: &ImportedImage, kind| texture::mips(image, 512, kind, &|| Ok(())).unwrap();
    // A picture that has the size keeps every value.
    let every = picture(512, 512, |x, y| [x as u8, y as u8, (x + y) as u8, x as u8]);
    for kind in [TextureKind::Color, TextureKind::Data] {
        let mips = make(&every, kind);
        assert_eq!(mips[0], every.pixels);
        assert_eq!(
            mips.iter().map(Vec::len).collect::<Vec<_>>(),
            (0..10).map(|l| 4 << (2 * (9 - l))).collect::<Vec<_>>()
        );
    }
    // Black and white mix to half the light, which is 188 in sRGB, and to half the number otherwise.
    let checks = picture(512, 512, |x, y| [if (x + y) % 2 == 0 { 255 } else { 0 }; 4]);
    let middle = |kind| make(&checks, kind)[4][(16 * 32 + 16) * 4..][..4].to_vec();
    assert_eq!(middle(TextureKind::Color), [188, 188, 188, 128]);
    assert_eq!(middle(TextureKind::Data), [128; 4]);
    // Slopes to both sides mix to a direction that is still one unit long.
    let ridges = picture(512, 512, |x, _| [if x % 2 == 0 { 218 } else { 37 }, 128, 218, 255]);
    let normal = &make(&ridges, TextureKind::Normal)[4][(16 * 32 + 16) * 4..][..3];
    assert!(normal[2] >= 254 && normal[0].abs_diff(128) <= 1, "{normal:?}");
    // Noise comes out as the crate `image` would make it, which takes ten times as long.
    // Between rows and columns it cuts off what is darker than black or brighter than white, and `image` does not. So
    // the noise stays far enough from both.
    let noise = picture(700, 300, |x, y| {
        let bytes = digest(&[x.to_le_bytes(), y.to_le_bytes()].concat()).0;
        std::array::from_fn(|i| 64 + bytes[i] / 2)
    });
    let wide = noise.pixels.iter().map(|byte| u16::from(*byte) * 257).collect();
    let mut wanted = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(700, 300, wide).unwrap();
    wanted = image::imageops::resize(&wanted, 512, 512, image::imageops::CatmullRom);
    for (level, mip) in make(&noise, TextureKind::Data).iter().enumerate() {
        if level > 0 {
            let side = 512 >> level;
            wanted = image::imageops::resize(&wanted, side, side, image::imageops::Triangle);
        }
        let off = |(found, wanted): (&u8, &u16)| (f32::from(*found) - f32::from(*wanted) / 257.0).abs();
        let worst = mip.iter().zip(wanted.as_raw()).map(off).fold(0.0, f32::max);
        assert!(worst <= 1.0, "level {level} is off by {worst}");
    }
    let stop = texture::mips(&every, 512, TextureKind::Data, &|| Err(CookFailure::Cancelled));
    assert!(matches!(stop, Err(CookFailure::Cancelled)));
}

/// Leaves on a black background were nearly black from afar, because each smaller level had more of the background in it.
#[test]
fn what_lies_in_a_hole_is_never_seen_beside_it() {
    let make = |image: &ImportedImage, kind| texture::mips(image, 512, kind, &|| Ok(())).unwrap();
    // Leaves five texels wide with a soft edge, and wide gaps between them.
    let leaves = picture(512, 512, |x, _| match x % 16 {
        0..5 => [90, 160, 40, 255],
        5 => [90, 160, 40, 100],
        _ => [0, 0, 0, 0],
    });
    let mips = make(&leaves, TextureKind::Holes);
    let plain = make(&leaves, TextureKind::Color);
    for (level, mip) in mips.iter().enumerate() {
        for texel in mip.as_chunks::<4>().0 {
            let off = [90, 160, 40].iter().zip(texel).map(|(wanted, found): (&u8, _)| wanted.abs_diff(*found)).max();
            assert!(off <= Some(2), "level {level}: {texel:?}");
        }
    }
    let alphas = |mip: &[u8]| mip.iter().skip(3).step_by(4).copied().collect::<Vec<_>>();
    assert_eq!(alphas(&mips[0]), alphas(&plain[0]), "the largest level keeps its holes");
    assert!(plain[6][1] < 110, "this is what it was like, {:?}", &plain[6][..4]);
    // A picture that says all of it is a hole stays as it is, somebody forgot the alpha.
    let forgotten = picture(512, 512, |_, _| [90, 160, 40, 0]);
    assert_eq!(make(&forgotten, TextureKind::Holes), make(&forgotten, TextureKind::Color));
}

/// The mean of a thin leaf and the hole beside it is below the cutoff of the alpha test. So a crown got thin with the distance.
#[test]
fn small_levels_have_as_many_leaves() {
    let make = |image: &ImportedImage, kind| texture::mips(image, 512, kind, &|| Ok(())).unwrap();
    // The part that passes the test, looked up between the texels as the GPU does it. All rows are the same, so one will do, but
    // it has to be looked at closely, because in the smallest level a leaf is a third of a texel wide.
    let seen = |mip: &[u8]| {
        let side = ((mip.len() / 4) as f32).sqrt() as usize;
        let alpha = |x: usize| f32::from(mip[x % side * 4 + 3]) / 255.0;
        let places = (0..side * 64).map(|at| (at as f32 + 0.5) / 64.0 + side as f32 - 0.5);
        let passes = places.filter(|x| alpha(*x as usize) * (1.0 - x.fract()) + alpha(*x as usize + 1) * x.fract() >= 0.5);
        passes.count() as f32 / (side * 64) as f32
    };
    // Leaves three texels wide and gaps of thirteen.
    let thin = picture(512, 512, |x, _| if x % 16 < 3 { [90, 160, 40, 255] } else { [0, 0, 0, 0] });
    let (kept, plain) = (make(&thin, TextureKind::Holes), make(&thin, TextureKind::Color));
    let shares: Vec<_> = kept.iter().zip(&plain).take(4).map(|(kept, plain)| (seen(kept), seen(plain))).collect();
    println!("{shares:.3?} of each level pass, with their coverage and without");
    for (level, (share, _)) in shares.iter().enumerate() {
        assert!((share - 3.0 / 16.0).abs() < 0.03, "{share} of level {level}");
    }
    assert!(shares[3].1 < 0.05, "this is what it was like, {shares:?}");
}

/// A material's bumps are smaller than a texel in the small levels, and the picture for its roughness has what they lose.
#[test]
fn bumps_go_into_the_roughness() {
    // Slopes to both sides, 45 degrees each, of which every other column has one.
    let ridges = picture(1024, 1024, |x, _| [if x % 2 == 0 { 218 } else { 37 }, 128, 218, 255]);
    let gone = 1.0 - 218.0f32.mul_add(2.0 / 255.0, -1.0) / (181.0f32 / 255.0).hypot(181.0 / 255.0);
    let kept = ((1.0 - gone.sqrt()) * 255.0).round() as u8;
    let wide = |rough: f32| (((rough / 255.0).powi(4) + 2.0 * gone).powf(0.25).min(1.0) * 255.0).round() as u8;
    let near = |a: &[u8], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
    let mips = |size: u32, normals: &ImportedImage, lost| {
        let flat = picture(1, 1, |_, _| [250, 60, 20, 90]);
        let mut mips = texture::mips(&flat, size, TextureKind::Data, &|| Ok(())).unwrap();
        texture::keep_lost(&mut mips, size, normals, lost, &|| Ok(())).unwrap();
        mips
    };
    for (lost, expected) in [
        (Lost::Alpha, [250, 60, 20, kept]),
        (Lost::Green, [250, kept, 20, 90]),
        (Lost::Roughness, [250, wide(60.0), 20, 90]),
    ] {
        // Larger than the normal map, as large, and smaller. The largest level and those the normal map can't fill stay.
        for (size, first) in [(2048, 2), (1024, 1), (512, 1)] {
            let mips = mips(size, &ridges, lost);
            for (level, mip) in mips.iter().enumerate() {
                let expected = if level < first { [250, 60, 20, 90] } else { expected };
                let side = size as usize >> level;
                let middle = &mip[(side / 2 * side + side / 2) * 4..][..4];
                assert!(near(middle, expected), "{lost:?} of {size}, level {level}: {middle:?}, not {expected:?}");
            }
        }
    }
    // A flat map loses nothing, though its bytes are no direction of exactly one unit.
    let flat = picture(512, 512, |_, _| [128, 128, 255, 255]);
    assert!(mips(512, &flat, Lost::Alpha).iter().skip(1).flatten().skip(3).step_by(4).all(|alpha| *alpha >= 254));

    let project = Project::new();
    let png = |image: &ImportedImage| {
        let mut bytes = std::io::Cursor::new(vec![]);
        let image = image::RgbaImage::from_raw(image.width, image.height, image.pixels.clone()).unwrap();
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    };
    project.write("bumps.png", png(&ridges));
    project.write("flat.png", png(&flat));
    project.write("rough.png", png(&picture(4, 4, |_, _| [250, 60, 20, 255])));
    let mut service = project.service();
    let mut cook = |orm: &str, height: &str, normal: &str| {
        let source = TextureSource::surface(&AssetPath::new(orm), &AssetPath::new(height), &AssetPath::new(normal));
        let ticket = service.request_texture(source.unwrap(), TextureKind::Data);
        wait("the surface", || ended(service.texture_state(ticket))).unwrap()
    };
    let last = |texture: &TextureFile| texture.load().unwrap().mips.last().unwrap().clone();
    let alone = cook("", "", "bumps.png");
    assert_eq!(alone.size, 512, "a step less than its normal map");
    assert!(near(&last(&alone), [255, 255, 255, kept]));
    let both = cook("rough.png", "", "bumps.png");
    assert!(near(&last(&both), [250, 60, 20, kept]));
    assert!(near(&last(&cook("rough.png", "rough.png", "bumps.png")), [250, wide(60.0), 20, 250]));
    assert!(near(&last(&cook("", "rough.png", "bumps.png")), [255, kept, 0, 250]));
    let other = cook("rough.png", "", "flat.png");
    assert!(other.id != both.id, "another normal map is another picture");
    assert_eq!(cook("rough.png", "", "").load().unwrap().mips[0][..4], [250, 60, 20, 255]);
    if HAS_BC7 {
        // The largest level is opaque and the others aren't.
        let blocks = both.load_bc7().unwrap();
        let sheet = both.load().unwrap();
        for level in [0, 1, 4] {
            let (worst, _) = block_error(&blocks.mips[level], &sheet.mips[level], 512 >> level, false);
            assert!(worst <= 4, "level {level} is off by {worst}");
        }
    }
}

#[test]
fn a_texture_layer_is_used_again_after_a_whole_frame() {
    let project = Project::new();
    let mut service = project.service();
    let mut cooked = |name: &str, value, kind| {
        project.write(name, png(1, [value, value, value, 255]));
        let ticket = service.request_texture(TextureSource::File(AssetPath::new(name)), kind);
        wait("the texture", || ended(service.texture_state(ticket))).unwrap()
    };
    let color = cooked("a.png", 1, TextureKind::Color);
    let data = cooked("b.png", 2, TextureKind::Data);
    let others = [cooked("c.png", 3, TextureKind::Color), cooked("d.png", 4, TextureKind::Color)];
    let big = TextureFile { size: 4096, id: digest(b"big"), ..data.clone() };

    let mut set = TextureSet::new(WorkScheduler::new(2), 2);
    let mut sent: Vec<TexturePart> = vec![];
    set.acquire(&color).unwrap();
    set.acquire(&color).unwrap();
    set.acquire(&data).unwrap();
    assert_eq!(set.handle(color.id), 0);
    wait("loading", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    assert_eq!((set.handle(color.id), set.handle(data.id)), (0x8000, 0xA000));
    let of = |handle| &sent.iter().find(|sent| sent.handle == handle).unwrap().texture.mips[9];
    assert_eq!((sent.len(), of(0x8000)[0], of(0xA000)[0]), (2, 1, 2));

    // Two layers, and one of them has two users.
    set.acquire(&others[0]).unwrap();
    let full = set.acquire(&others[1]).unwrap_err().to_string();
    assert!(full.contains("d.png") && full.contains("All 2 layers"), "{full}");
    set.release(color.id);
    assert_eq!(set.handle(color.id), 0x8000);
    set.release(color.id);
    assert_eq!(set.handle(color.id), 0);
    // It may be drawn in this frame and is not touched in the next.
    assert!(set.acquire(&others[1]).is_err());
    set.collect(&mut sent);
    assert!(set.acquire(&others[1]).is_err());
    set.collect(&mut sent);
    set.acquire(&others[1]).unwrap();
    wait("loading", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    assert_eq!((set.handle(others[1].id), set.handle(others[0].id)), (0x8000, 0x8001));

    // Every size has its array, and a file that cannot be read leaves 0 and a reason.
    set.acquire(&big).unwrap();
    wait("loading", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    assert_eq!(set.handle(big.id), 0);
    assert!(matches!(set.failure(big.id), Some(CookFailure::File { .. })));

    // Another scene finds what it uses too, and only that.
    let maps: Vec<_> = set.places().collect();
    let mut next = TextureSet::new(WorkScheduler::new(2), 2);
    next.inherit(&maps, set.layers().map(u32::from));
    next.acquire(&others[1]).unwrap();
    assert_eq!((next.handle(others[1].id), next.is_loading()), (0x8000, false));
    next.acquire(&color).unwrap();
    assert!(next.is_loading() && next.handle(data.id) == 0, "it had to make room");
    let mut own = vec![];
    wait("loading", || {
        next.collect(&mut own);
        (!next.is_loading()).then_some(())
    });
    assert_eq!((next.handle(color.id), own.len()), (0x8001, 1));
    next.acquire(&data).unwrap();
    assert!(next.is_loading(), "what was left went as soon as there was no room");

    // A lost device gets all of them again, in the same places.
    sent.clear();
    set.reload();
    assert_eq!(set.handle(data.id), 0);
    wait("loading", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    let mut handles: Vec<_> = sent.iter().map(|sent| sent.handle).collect();
    handles.sort_unstable();
    assert_eq!(handles, [0x8000, 0x8001, 0xA000]);
    assert!(!set.collect(&mut sent));
}

/// The largest and the mean difference of a level in BC7 from what it was made of, or of its red and green in BC5.
fn block_error(blocks: &[u8], mip: &[u8], size: usize, two: bool) -> (u8, f64) {
    assert_eq!(blocks.len(), size.div_ceil(4).pow(2) * 16);
    let (mut most, mut sum) = (0, 0.0);
    for (number, block) in blocks.chunks(16).enumerate() {
        let mut texels = [0; 64];
        let channels = if two { 2 } else { 4 };
        if two {
            bcdec_rs::bc5(block, &mut texels[..32], 8, false);
        } else {
            bcdec_rs::bc7(block, &mut texels, 16);
        }
        let (left, top) = (number % size.div_ceil(4) * 4, number / size.div_ceil(4) * 4);
        for (at, texel) in texels.chunks(channels).take(16).enumerate() {
            let (x, y) = (left + at % 4, top + at / 4);
            if x < size && y < size {
                for (found, wanted) in texel.iter().zip(&mip[(y * size + x) * 4..]) {
                    most = most.max(found.abs_diff(*wanted));
                    sum += f64::from(found.abs_diff(*wanted));
                }
            }
        }
    }
    (most, sum / (size * size * if two { 2 } else { 4 }) as f64)
}

#[test]
fn blocks_look_like_the_picture_and_are_made_once() {
    let project = Project::new();
    let mut service = project.service();
    // Slopes of colour, once opaque and once with a hole in the alpha.
    let picture = |hole: bool| {
        image::RgbaImage::from_fn(512, 512, |x, y| {
            let alpha = if hole && (x / 64 + y / 64) % 2 == 0 { 0 } else { 255 };
            image::Rgba([(x / 2) as u8, (y / 2) as u8, ((x + y) / 4) as u8, alpha])
        })
    };
    for (name, hole) in [("opaque.png", false), ("masked.png", true)] {
        picture(hole).save(project.0.join(name)).unwrap();
        let ticket = service.request_texture(TextureSource::File(AssetPath::new(name)), TextureKind::Color);
        let file = wait("the texture", || ended(service.texture_state(ticket))).unwrap();
        let plain = file.load().unwrap();
        let made = file.load_bc7().unwrap();
        assert_eq!((made.format, made.size, made.mips.len()), (TextureFormat3D::Bc7, 512, 10));
        for (level, (blocks, mip)) in made.mips.iter().zip(&plain.mips).enumerate() {
            let (most, mean) = block_error(blocks, mip, 512 >> level, false);
            // Small levels have as many colours in a block as large ones have in a hundred.
            assert!(
                level > 2 || (most <= 12 && mean < 1.5),
                "{name}, level {level}: {most} at most, {mean:.2} on average"
            );
            assert!(mean < 12.0, "{name}, level {level}: {mean:.2} on average");
        }
        // The next start finds it. A file that was cut short is made again.
        let kept = file.file.with_extension(super::key::BC7);
        let bytes = std::fs::read(&kept).unwrap();
        assert!(bytes.starts_with(&made.mips.concat()));
        std::fs::remove_file(&file.file).unwrap();
        assert_eq!(file.load_bc7().unwrap().mips, made.mips);
        assert!(!file.file.exists(), "the picture isn't needed");
        std::fs::write(&kept, &bytes[..bytes.len() - 1]).unwrap();
        assert_eq!(file.load_bc7().unwrap().mips, made.mips);
        assert!(std::fs::read(&kept).unwrap() == bytes);
        [&file.file, &project.0.join(name)].map(|file| std::fs::remove_file(file).unwrap());
        std::fs::write(&kept, &bytes[..bytes.len() - 1]).unwrap();
        assert!(matches!(file.load_bc7(), Err(CookFailure::File { .. })), "the picture is gone too");
        picture(hole).save(project.0.join(name)).unwrap();
    }

    // Bumps all over, down to the levels where a block has only a few texels.
    let bumps = image::RgbImage::from_fn(512, 512, |x, y| {
        let slope = |at: u32| (at as f32 * 0.05).sin() * 0.6;
        let normal = Vec3::new(slope(x), slope(y), 1.0).normalize();
        image::Rgb((normal * 127.5 + 127.5).round().to_array().map(|v| v as u8))
    });
    bumps.save(project.0.join("bumps.png")).unwrap();
    let ticket = service.request_texture(TextureSource::File(AssetPath::new("bumps.png")), TextureKind::Normal);
    let normals = wait("the texture", || ended(service.texture_state(ticket))).unwrap();
    let (plain, made) = (normals.load().unwrap(), normals.load_bc7().unwrap());
    assert_eq!((made.format, made.size, made.mips.len()), (TextureFormat3D::Bc5, 512, 10));
    for (level, (blocks, mip)) in made.mips.iter().zip(&plain.mips).enumerate() {
        let (most, mean) = block_error(blocks, mip, 512 >> level, true);
        // Eight steps between the lowest and the highest of a block, and a slope is twice as steep on each level.
        assert!(level > 2 || (most <= 4 && mean < 1.0), "level {level}: {most} at most, {mean:.2} on average");
        assert!(mean < 6.0, "level {level}: {mean:.2} on average");
    }
    std::fs::remove_file(&normals.file).unwrap();
    assert_eq!(normals.load_bc7().unwrap().mips, made.mips);

    // A set loads all of its textures in the format it was made for.
    let ticket = service.request_texture(TextureSource::File(AssetPath::new("opaque.png")), TextureKind::Data);
    let file = wait("the texture", || ended(service.texture_state(ticket))).unwrap();
    let mut set = TextureSet::new(WorkScheduler::new(2), 256).with_bc7(true);
    set.acquire(&file).unwrap();
    set.acquire(&normals).unwrap();
    let mut sent = vec![];
    wait("loading", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    sent.sort_by_key(|sent| sent.handle);
    let formats: Vec<_> = sent.iter().map(|sent| (sent.handle, sent.texture.format)).collect();
    assert_eq!(formats, [(0xA000, TextureFormat3D::Bc7), (0xC000, TextureFormat3D::Bc5)]);
}

/// A texture that is seen smaller keeps its size for a while, but not if another one needs the room.
#[test]
fn a_texture_nobody_needs_as_large_gives_its_room_to_another() {
    let project = Project::new();
    let mut service = project.service();
    let mut cooked = |name: &str, value: u8| {
        image::RgbaImage::from_pixel(2048, 2048, image::Rgba([value; 4])).save(project.0.join(name)).unwrap();
        let ticket = service.request_texture(TextureSource::File(AssetPath::new(name)), TextureKind::Data);
        wait("the texture", || ended(service.texture_state(ticket))).unwrap()
    };
    let (old, new, small) = (cooked("old.png", 1), cooked("new.png", 2), cooked("small.png", 3));
    let mut set = TextureSet::new(WorkScheduler::new(2), 256);
    // Room for the array of the small ones, which one always needs, and for one of the largest.
    set.set_budget(Some(50 << 20));
    let mut sent = vec![];
    let mut look = |set: &mut TextureSet, texels: [f32; 2]| {
        set.see(old.id, texels[0], true);
        set.see(new.id, texels[1], true);
        set.see(small.id, 10.0, true);
        set.settle();
        wait("loading", || {
            set.collect(&mut sent);
            (!set.is_busy()).then_some(())
        });
        // Layers that were left are free some frames later.
        (0..3).for_each(|_| _ = set.collect(&mut sent));
    };
    set.acquire(&old).unwrap();
    set.acquire(&new).unwrap();
    set.acquire(&small).unwrap();
    look(&mut set, [10.0, 10.0]);
    look(&mut set, [1500.0, 10.0]);
    assert_eq!(set.handle(old.id) & 0x7800, 0x3000, "2048 pixels");
    // The first look finds no room, the second makes some, and the third takes it. All of that is over long before the while.
    (0..3).for_each(|_| look(&mut set, [10.0, 1500.0]));
    assert_eq!([old.id, new.id].map(|id| set.handle(id) & 0x7800), [0x2000, 0x3000]);
    assert!(set.taken() <= 50 << 20, "{:?}", set.layers());
}

/// An array keeps some layers after textures have left it, so that it isn't copied all the time. When the budget is nearly used up,
/// they must not keep the texture that comes last at its smallest size, for which there is room without them.
#[test]
fn layers_to_spare_keep_no_texture_blurry() {
    let project = Project::new();
    let mut service = project.service();
    let mut cooked = |name: &str, size: u32, value: u8| {
        image::RgbaImage::from_pixel(size, size, image::Rgba([value; 4])).save(project.0.join(name)).unwrap();
        let ticket = service.request_texture(TextureSource::File(AssetPath::new(name)), TextureKind::Data);
        wait("the texture", || ended(service.texture_state(ticket))).unwrap()
    };
    let street: Vec<_> = (0..17).map(|i| cooked(&format!("street{i}.png"), 512, i)).collect();
    let jacket = cooked("jacket.png", 1024, 100);
    let mut set = TextureSet::new(WorkScheduler::new(2), 256);
    // 16 layers of 512 pixels take 22 MB, as do 4 of 1024. With 17 small ones there are 32 layers, and 13 still keep them all.
    let budget = 50 << 20;
    set.set_budget(Some(budget));
    let mut sent = vec![];
    street.iter().for_each(|texture| set.acquire(texture).unwrap());
    wait("the street", || {
        set.collect(&mut sent);
        (!set.is_loading()).then_some(())
    });
    street[13..].iter().for_each(|texture| set.release(texture.id));
    set.acquire(&jacket).unwrap();
    wait("rest", || {
        street[..13].iter().for_each(|texture| set.see(texture.id, 400.0, true));
        set.see(jacket.id, 900.0, true);
        set.settle();
        set.collect(&mut sent);
        (!set.is_loading() && set.unsettled() == 0).then_some(())
    });
    assert_eq!(set.handle(jacket.id) & 0x7800, 0x2800, "1024 pixels, {:?}", set.layers());
    // The layers that were left are free some frames later.
    (0..4).for_each(|_| _ = set.collect(&mut sent));
    assert!(set.taken() <= budget, "{:?}", set.layers());
}

/// A file that can't be read for a moment costs a texture nothing of its sharpness, although nobody moves. One that stays away is
/// given up after some tries.
#[test]
fn a_texture_that_could_not_be_read_is_read_again() {
    let project = Project::new();
    let mut service = project.service();
    let source = project.0.join("wall.png");
    image::RgbaImage::from_pixel(2048, 2048, image::Rgba([7; 4])).save(&source).unwrap();
    let ticket = service.request_texture(TextureSource::File(AssetPath::new("wall.png")), TextureKind::Data);
    let wall = wait("the texture", || ended(service.texture_state(ticket))).unwrap();
    let mut set = TextureSet::new(WorkScheduler::new(2), 256);
    set.set_budget(Some(1 << 30));
    let mut sent = vec![];
    // As a view does that stands still: it goes on for as long as something is to come.
    let mut look = |set: &mut TextureSet, texels: f32| {
        wait("rest", || {
            set.see(wall.id, texels, true);
            set.settle();
            set.collect(&mut sent);
            (!set.is_loading() && set.unsettled() == 0).then_some(())
        });
        set.handle(wall.id) & 0x7800
    };
    set.acquire(&wall).unwrap();
    assert_eq!(look(&mut set, 10.0), 0x2000, "512 pixels");
    let hidden = project.0.join("hidden");
    // Without what it was made from it can't be made again.
    std::fs::remove_file(&source).unwrap();
    std::fs::rename(&wall.file, &hidden).unwrap();
    let back = std::thread::spawn({
        let file = wall.file.clone();
        move || {
            std::thread::sleep(Duration::from_millis(400));
            std::fs::rename(hidden, file).unwrap();
        }
    });
    assert_eq!(look(&mut set, 900.0), 0x2800, "1024 pixels");
    back.join().unwrap();
    assert!(set.failure(wall.id).is_none());

    std::fs::remove_file(&wall.file).unwrap();
    assert_eq!(look(&mut set, 2000.0), 0x2800, "it stays as it is");
    assert!(matches!(set.failure(wall.id), Some(CookFailure::File { .. })));
}

/// With a budget a texture is as large as it is seen.
#[test]
fn textures_grow_and_shrink_with_what_is_seen() {
    let project = Project::new();
    let mut service = project.service();
    let mut cooked = |name: &str, value: u8| {
        image::RgbaImage::from_pixel(2048, 2048, image::Rgba([value; 4])).save(project.0.join(name)).unwrap();
        let ticket = service.request_texture(TextureSource::File(AssetPath::new(name)), TextureKind::Data);
        wait("the texture", || ended(service.texture_state(ticket))).unwrap()
    };
    let (near, far) = (cooked("near.png", 1), cooked("far.png", 2));
    let mut set = TextureSet::new(WorkScheduler::new(2), 256);
    set.set_budget(Some(1 << 30));
    let mut sent = vec![];
    let settled = |set: &mut TextureSet, sent: &mut Vec<TexturePart>| {
        wait("loading", || {
            set.collect(sent);
            (!set.is_busy()).then_some(())
        });
    };
    let sizes = |sent: &mut Vec<TexturePart>| {
        let one = |part: TexturePart| (part.handle, part.texture.size, part.texture.mips.len(), part.texture.mips[0][0]);
        let mut sizes: Vec<_> = sent.drain(..).filter(TexturePart::is_last).map(one).collect();
        sizes.sort_unstable();
        sizes
    };
    set.acquire(&near).unwrap();
    set.acquire(&far).unwrap();
    settled(&mut set, &mut sent);
    // Both are there at once, small, and are replaced only when there is something better.
    assert_eq!(sizes(&mut sent), [(0xA000, 512, 10, 1), (0xA001, 512, 10, 2)]);
    let before = set.version();
    let see = |set: &mut TextureSet, texels: [f32; 2]| {
        set.see(near.id, 3.0, true);
        set.see(near.id, texels[0], true);
        set.see(far.id, texels[1], true);
        set.settle();
    };
    see(&mut set, [1500.0, 400.0]);
    assert_eq!(set.handle(near.id), 0xA000);
    settled(&mut set, &mut sent);
    assert_eq!(sizes(&mut sent), [(0xB000, 2048, 12, 1)]);
    assert_eq!(set.sharper(), [(0xB000, 2)], "two levels more than before");
    assert_eq!((set.handle(near.id), set.handle(far.id)), (0xB000, 0xA001));
    // Whoever has one of them needs the new handle, and that is all. A size is no other picture.
    assert!(set.version() != before && [near.id, far.id].iter().all(|id| !set.came_or_went_since(*id, before)));
    // Its old layer is free two frames later. The array of the large ones has room for one.
    set.collect(&mut sent);
    set.collect(&mut sent);
    assert_eq!(set.layers(), [0, 0, 0, 0, 16, 0, 1, 0, 0, 0, 0, 0]);

    // Looking away for a moment changes nothing.
    see(&mut set, [200.0, 700.0]);
    settled(&mut set, &mut sent);
    assert_eq!(sizes(&mut sent), [(0xA800, 1024, 11, 2)]);
    assert_eq!(set.handle(near.id), 0xB000);
    // With too little room all are less sharp, and what is too large goes at once.
    set.set_budget(Some(40 << 20));
    see(&mut set, [2000.0, 2000.0]);
    settled(&mut set, &mut sent);
    (0..3).for_each(|_| _ = set.collect(&mut sent));
    assert_eq!(sizes(&mut sent), [(0xA801, 1024, 11, 1)]);
    assert!(set.taken() <= 40 << 20, "{:?}", set.layers());
    // Nothing is smaller than the first size.
    set.set_budget(Some(1 << 20));
    see(&mut set, [2000.0, 2000.0]);
    settled(&mut set, &mut sent);
    (0..3).for_each(|_| _ = set.collect(&mut sent));
    let mut small: Vec<_> = sizes(&mut sent).into_iter().map(|(_, size, _, value)| (value, size)).collect();
    small.sort_unstable();
    assert_eq!(small, [(1, 512), (2, 512)]);

    // Another device gets the size that they have now.
    set.set_budget(Some(1 << 30));
    see(&mut set, [2000.0, 10.0]);
    settled(&mut set, &mut sent);
    sent.clear();
    set.reload();
    assert!(set.is_loading() && set.handle(near.id) == 0);
    settled(&mut set, &mut sent);
    let again: Vec<_> = sizes(&mut sent).into_iter().map(|(_, size, _, value)| (value, size)).collect();
    assert_eq!(again, [(2, 512), (1, 2048)]);
    let mut fresh = near.load_bc7_from(1024).unwrap();
    assert_eq!((fresh.size, fresh.mips.len()), (1024, 11));
    let whole = near.load_bc7().unwrap();
    assert_eq!((whole.size, &whole.mips[1..]), (2048, &fresh.mips[..]));
    fresh = near.load_bc7_from(512).unwrap();
    assert_eq!(whole.mips[2..], fresh.mips[..]);
    // The cooker makes the blocks of the small levels, and a larger one is made when it is wanted.
    let plain = near.load().unwrap();
    for size in [2048, 1024, 512, 1] {
        let some = near.load_from(size).unwrap();
        assert_eq!((some.size, &some.mips[..]), (size, &plain.mips[(2048 / size).ilog2() as usize..]));
    }
    super::blocks::begin(&near, &plain.mips).unwrap();
    let kept = near.file.with_extension(super::key::BC7);
    // A checksum for each of the 12 levels is at the end.
    let length = || std::fs::metadata(&kept).unwrap().len() - 12 * 8;
    assert_eq!(length(), fresh.mips.concat().len() as u64);
    // Without what it was made from it can't be made again.
    let picture = std::fs::read(&near.file).unwrap();
    [&near.file, &project.0.join("near.png")].map(|file| std::fs::remove_file(file).unwrap());
    assert_eq!(near.load_bc7_from(512).unwrap().mips, fresh.mips);
    assert!(near.load_bc7_from(1024).is_err(), "the picture is gone and nobody made this level");
    std::fs::write(&near.file, picture).unwrap();
    assert_eq!(near.load_bc7_from(1024).unwrap().mips[..], whole.mips[1..]);
    assert_eq!(length(), whole.mips[1..].concat().len() as u64);
    assert_eq!(near.finished_blocks(), None, "a game with this file alone would miss the largest level");
    near.load_bc7().unwrap();
    assert_eq!(near.finished_blocks(), Some(kept.clone()));

    // A larger level leaves the small ones in the file as they are, here to be told by those of another picture.
    let other: Vec<_> = plain.mips.iter().map(|mip| mip.iter().map(|byte| !byte).collect()).collect();
    super::blocks::begin(&near, &other).unwrap();
    let small = near.load_bc7_from(512).unwrap();
    assert!(small.mips != fresh.mips);
    let larger = near.load_bc7_from(1024).unwrap();
    assert_eq!((larger.size, &larger.mips[0]), (1024, &whole.mips[1]));
    assert_eq!(larger.mips[1..], small.mips[..]);
    // Not when they are damaged. Then all of them are made again.
    let mut bytes = std::fs::read(&kept).unwrap();
    let at = larger.mips[0].len();
    bytes[at] ^= 1;
    std::fs::write(&kept, bytes).unwrap();
    assert_eq!(near.load_bc7().unwrap().mips, whole.mips);
}

/// While an array is copied the card holds it twice, so two large ones never are at the same time.
#[test]
fn large_arrays_change_one_after_the_other() {
    let project = Project::new();
    let mut service = project.service();
    let mut set = TextureSet::new(WorkScheduler::new(2), 256);
    let mut layers = vec![];
    for round in 0..2u8 {
        for (at, kind) in [TextureKind::Color, TextureKind::Data, TextureKind::Normal].into_iter().enumerate() {
            let name = format!("{round}{at}.png");
            let value = image::Rgba([round * 3 + at as u8 + 1; 4]);
            image::RgbaImage::from_pixel(2048, 2048, value).save(project.0.join(&name)).unwrap();
            let ticket = service.request_texture(TextureSource::File(AssetPath::new(&name)), kind);
            set.acquire(&wait("the texture", || ended(service.texture_state(ticket))).unwrap()).unwrap();
        }
        wait("loading", || {
            set.collect(&mut vec![]);
            layers.push(set.layers());
            (!set.is_busy()).then_some(())
        });
    }
    let large = |layers: &[u16; 12]| [layers[2], layers[6], layers[10]];
    assert_eq!(large(layers.last().unwrap()), [2, 2, 2]);
    // The first ones have nothing to copy.
    let copies = layers.windows(2).enumerate().filter_map(|(at, pair)| {
        let changed = large(&pair[0]).into_iter().zip(large(&pair[1])).filter(|(old, new)| *old > 0 && old != new).count();
        (changed > 0).then_some((at, changed))
    });
    let copies: Vec<_> = copies.collect();
    assert_eq!(copies.len(), 3);
    assert!(copies.iter().all(|(_, changed)| *changed == 1));
    assert!(copies.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 4), "{copies:?}");
}

/// The renderer hears of all of them before the first has arrived, so its arrays grow once.
#[test]
fn a_texture_set_says_how_many_layers_it_gave_out() {
    let file = |number: u32, size, kind| TextureFile {
        id: digest(&number.to_le_bytes()),
        name: "a".into(),
        file: "missing.png".into(),
        size,
        kind,
        mender: Mender::default(),
    };
    let mut set = TextureSet::new(WorkScheduler::new(1), 256);
    (0..129).for_each(|number| set.acquire(&file(number, 2048, TextureKind::Color)).unwrap());
    (200..203).for_each(|number| set.acquire(&file(number, 512, TextureKind::Normal)).unwrap());
    set.collect(&mut vec![]);
    assert_eq!(set.layers(), [0, 0, 137, 0, 0, 0, 0, 0, 16, 0, 0, 0]);
}

#[test]
fn the_nodes_of_a_model_become_one_mesh() {
    let mesh = |slot_materials: Vec<Option<usize>>| ImportedMesh {
        name: "box".into(),
        mesh: primitives::cuboid(Vec3::ONE),
        slot_materials,
    };
    let node = |parent, transform, mesh| ImportedNode { name: "node".into(), parent, transform, mesh, skin: None };
    let mut model = ImportedModel {
        meshes: vec![mesh(vec![Some(1)]), mesh(vec![None])],
        nodes: vec![
            node(None, Affine3A::from_translation(Vec3::X * 10.0), None),
            node(Some(0), Affine3A::from_scale(Vec3::new(4.0, 1.0, 1.0)), Some(0)),
            node(Some(0), Affine3A::from_scale(Vec3::new(1.0, -2.0, 1.0)), Some(1)),
            node(Some(2), Affine3A::from_rotation_translation(Quat::from_rotation_z(0.3), Vec3::Y), Some(0)),
            node(Some(0), Affine3A::from_scale(Vec3::ZERO), Some(0)),
        ],
        ..ImportedModel::default()
    };
    model.meshes[1].mesh.colors = Some(vec![[1, 2, 3, 4]; model.meshes[1].mesh.positions.len()]);
    let (all, materials) = flatten(&model).unwrap();
    all.validate().unwrap();
    assert_eq!((materials.as_slice(), all.slots.len(), all.indices.len()), (&[Some(1), None][..], 2, 36));
    // Triangles still look to the side their normals do, also in the mirrored ones, and enclose what they should.
    let mut volume = 0.0;
    for corners in &all.indices {
        let [a, b, c] = corners.map(|corner| all.positions[corner as usize]);
        let normal = (b - a).cross(c - a).normalize();
        assert!(corners.iter().all(|corner| all.normals[*corner as usize].dot(normal) > 0.999), "{normal}");
        volume += a.dot(b.cross(c)) / 6.0;
    }
    assert!((volume - 8.0).abs() < 1e-3, "{volume}");
    assert_eq!(all.positions.iter().map(|p| p.x).fold(f32::MIN, f32::max), 12.0);
    let colors = all.colors.unwrap();
    assert_eq!((colors[0], colors[24], colors[48]), ([255; 4], [1, 2, 3, 4], [255; 4]));
    assert_eq!(all.uvs.iter().filter(|uv| **uv == Vec2::ZERO).count() % 3, 0);

    let place = |transform| ImportedModel { nodes: vec![node(None, transform, Some(0))], ..model.clone() };
    assert!(flatten(&place(Affine3A::from_translation(Vec3::NAN))).is_err());
    assert!(
        flatten(&place(
            Affine3A::from_translation(Vec3::splat(f32::MAX)) * Affine3A::from_scale(Vec3::splat(f32::MAX))
        ))
        .is_err()
    );
    model.nodes = vec![node(None, Affine3A::IDENTITY, Some(0)); 5_000_000];
    assert!(flatten(&model).unwrap_err().contains("60000000 triangles"));
}

/// A skin and stiff parts under moving nodes all go with the bones of one mesh, to where the nodes would put them.
#[test]
fn a_model_that_moves_becomes_one_mesh_with_bones() {
    let mesh = |influences: Vec<Influence>| ImportedMesh {
        name: "box".into(),
        mesh: TriMesh { influences, ..primitives::cuboid(Vec3::ONE) },
        slot_materials: vec![None],
    };
    let count = primitives::cuboid(Vec3::ONE).positions.len();
    // Every corner between both joints, by other weights.
    let shared = (0..count).map(|i| Influence::of([(0, 1.0 + i as f32), (1, 5.0)]).unwrap()).collect();
    let node = |parent, transform, mesh, skin| ImportedNode { name: "node".into(), parent, transform, mesh, skin };
    let turned = Affine3A::from_rotation_translation(Quat::from_rotation_x(0.7), Vec3::new(0.5, 1.0, 0.0));
    let keys = Keys {
        between: Between::Linear,
        times: vec![0.0, 1.0],
        values: vec![Quat::IDENTITY, Quat::from_rotation_z(2.0)],
    };
    let binds = [Affine3A::from_translation(Vec3::NEG_Y), Affine3A::from_scale(Vec3::splat(0.5))];
    let model = ImportedModel {
        meshes: vec![mesh(shared), mesh(vec![])],
        nodes: vec![
            node(None, turned, None, None),
            node(Some(0), Affine3A::from_scale(Vec3::new(1.0, 2.0, -1.0)), Some(1), None),
            node(Some(1), Affine3A::from_translation(Vec3::X * 2.0), Some(1), None),
            // Its own place says nothing.
            node(None, Affine3A::from_translation(Vec3::splat(99.0)), Some(0), Some(0)),
        ],
        skins: vec![ImportedSkin { joints: vec![(0, binds[0]), (2, binds[1])] }],
        clips: vec![Clip { name: "Rotate".into(), seconds: 1.0, tracks: vec![(0, Track::Rotation(keys))] }],
        ..ImportedModel::default()
    };
    let (all, _) = flatten(&model).unwrap();
    all.validate().unwrap();
    let rig = all.rig.as_ref().unwrap();
    assert!(rig.is_sound());
    let pose_at = |time: f32| {
        let mut pose = vec![];
        rig.sample(&rig.clips[0], time, &mut pose);
        rig.joints_of(&pose)
    };
    for time in [0.0, 0.3, 1.0] {
        let joints = pose_at(time);
        let bones = rig.bones_of(&joints);
        let shape = primitives::cuboid(Vec3::ONE).positions;
        let mut wanted: Vec<Vec3> = vec![];
        for at in [1, 2] {
            wanted.extend(shape.iter().map(|p| joints[at].transform_point3(*p)));
        }
        let skinned = shape.iter().zip(&model.meshes[0].mesh.influences).map(|(p, influence)| {
            let [a, b] = [influence.weights[0], influence.weights[1]].map(|w| f32::from(w) / 255.0);
            let [one, other] = [influence.bones[0], influence.bones[1]]
                .map(|bone| joints[[0, 2][bone as usize]] * binds[bone as usize]);
            one.transform_point3(*p) * a + other.transform_point3(*p) * b
        });
        wanted.extend(skinned);
        assert_eq!(all.positions.len(), wanted.len());
        for (at, wanted) in wanted.iter().enumerate() {
            let influence = all.influences[at];
            let parts = influence.bones.iter().zip(influence.weights);
            let point = all.positions[at];
            let is: Vec3 = parts.map(|(b, w)| bones[*b as usize].transform_point3(point) * (f32::from(w) / 255.0)).sum();
            assert!(is.distance(*wanted) < 1e-4, "vertex {at} at {time} s is {is} and not {wanted}");
        }
    }
}

/// If this fails, the cooker makes other bytes than before, and the caches of all projects still have the old
/// ones. Raise `BUILDER_VERSION` in `horizon-nanite/src/lib.rs`, then write the new pair here.
#[test]
#[cfg(target_arch = "x86_64")]
fn other_cooked_bytes_need_another_builder_version() {
    let project = Project::new();
    let mut service = project.service();
    let sphere = BlockSpec { shape: BlockShape::Sphere { sides: 48 }, size: Vec3::ONE };
    let cooked = cook(&mut service, MeshSource::Block(sphere)).unwrap();
    let bytes = digest(&std::fs::read(&cooked.file).unwrap()).to_string();
    assert_eq!((BUILDER_VERSION, &bytes[..16]), (7, "0fe9ca2c6082c675"));
}

/// If this fails, something else is read from a model than before, and the caches of all projects still have what was
/// read then. Figures stood stiff in every game whose cache was older than the bones. Raise `RECORD` in `cache.rs`, then
/// write the new pair here.
///
/// A record names its cooked mesh, and that name has `BUILDER_VERSION` in it. When only that was raised, `RECORD` can stay,
/// because the names of the records have it too, and nobody finds those from before. The same goes for `SOFTENED`: a record with
/// another one is read anew by itself, if its model has bones.
#[test]
#[cfg(target_arch = "x86_64")]
fn another_record_of_a_model_needs_another_number() {
    let project = Project::new();
    let numbers: [f32; 17] = [0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 0., 0., 2., 0.];
    project.write("mover.bin", bytemuck::bytes_of(&numbers));
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"uri": "mover.bin", "byteLength": 68}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 8},
            {"buffer": 0, "byteOffset": 44, "byteLength": 24},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "nodes": [{"name": "Lid", "mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
        "animations": [{
            "name": "open",
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
            "samplers": [{"input": 1, "output": 2}],
        }],
    });
    project.write("mover.gltf", json.to_string());
    let cooked = cook(&mut project.service(), file("mover.gltf")).unwrap();
    assert_eq!(cooked.mesh.rig().map(|rig| rig.clips.len()), Some(1));
    let records = project.cached("json");
    assert_eq!(records.len(), 1);
    let record = digest(&std::fs::read(&records[0]).unwrap()).to_string();
    assert_eq!((super::cache::RECORD, &record[..16]), ("record 10", "904b8a747848c1bd"));
}

/// Somebody made of a box for each bone, as a text file of glTF with its numbers beside it.
fn write_somebody(project: &Project, name: &str) {
    let rig = somebody_for_tests();
    let (mut places, mut joints, mut weights, mut indices, mut binds) = (vec![], vec![], vec![], vec![], vec![]);
    let cube = primitives::cuboid(Vec3::ONE);
    for (at, bone) in rig.bones.iter().enumerate() {
        let first = (places.len() / 3) as u16;
        let middle = (bone.low + bone.high) * 0.5;
        for place in &cube.positions {
            places.extend((middle + *place * (bone.high - bone.low)).to_array());
            joints.extend([at as u16, 0, 0, 0]);
            weights.extend([1.0f32, 0.0, 0.0, 0.0]);
        }
        indices.extend(cube.indices.iter().flatten().map(|index| first + *index as u16));
        binds.extend(glam::Mat4::from(bone.bind).to_cols_array());
    }
    let count = places.len() / 3;
    let parts: [&[u8]; 5] = [
        bytemuck::cast_slice(&places),
        bytemuck::cast_slice(&weights),
        bytemuck::cast_slice(&binds),
        bytemuck::cast_slice(&joints),
        bytemuck::cast_slice(&indices),
    ];
    let mut views = vec![];
    let mut bytes = vec![];
    for part in parts {
        views.push(serde_json::json!({"buffer": 0, "byteOffset": bytes.len(), "byteLength": part.len()}));
        bytes.extend_from_slice(part);
    }
    let (low, high) = rig.bones.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), bone| (low.min(bone.low), high.max(bone.high)));
    let node = |(at, joint): (usize, &Joint)| {
        let below: Vec<usize> = (0..rig.joints.len()).filter(|other| rig.joints[*other].parent == Some(at as u32)).collect();
        let mut node = serde_json::json!({
            "name": joint.name,
            "translation": joint.rest.translation.to_array(),
            "scale": joint.rest.scale.to_array(),
        });
        if !below.is_empty() {
            node["children"] = below.into();
        }
        node
    };
    let mut nodes: Vec<_> = rig.joints.iter().enumerate().map(node).collect();
    nodes.push(serde_json::json!({"name": "Skin", "mesh": 0, "skin": 0}));
    let bones: Vec<u32> = rig.bones.iter().map(|bone| bone.joint).collect();
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"uri": format!("{}.bin", name.rsplit('/').next().unwrap()), "byteLength": bytes.len()}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3", "min": low.to_array(), "max": high.to_array()},
            {"bufferView": 1, "componentType": 5126, "count": count, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5126, "count": bones.len(), "type": "MAT4"},
            {"bufferView": 3, "componentType": 5123, "count": count, "type": "VEC4"},
            {"bufferView": 4, "componentType": 5123, "count": indices.len(), "type": "SCALAR"},
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "WEIGHTS_0": 1, "JOINTS_0": 3}, "indices": 4}]}],
        "skins": [{"inverseBindMatrices": 2, "joints": bones}],
        "nodes": nodes,
        "scenes": [{"nodes": [0, rig.joints.len()]}],
        "scene": 0,
    });
    project.write(&format!("{name}.bin"), bytes);
    project.write(&format!("{name}.gltf"), json.to_string());
}

#[test]
fn a_model_goes_by_the_rig_file_beside_it() {
    let project = Project::new();
    write_somebody(&project, "art/giant");
    // How often it was read, and what came of it.
    let cooked = || {
        let mut service = project.service();
        let cooked = cook(&mut service, file("art/giant.gltf")).unwrap();
        (service.stats().imported, cooked)
    };
    let (read, plain) = cooked();
    assert_eq!((read, plain.rig_file.clone(), plain.warnings.len()), (1, None, 0), "{:?}", plain.warnings);
    // The node of the mesh is one too.
    assert_eq!(plain.mesh.rig().unwrap().joints.len(), somebody_for_tests().joints.len() + 1);

    let text = "let rig = { ragdoll: { colliders: { head: { radius: 0.21 }, Tail: { radius: 1 } } } };";
    project.write("art/giant.rig.hor", text);
    for times in [1, 0] {
        let (read, rigged) = cooked();
        assert_eq!(read, times, "the second time it comes from the cache");
        assert_eq!(rigged.rig_file.as_deref(), Some(&RigFile::read(text).unwrap()));
        assert_eq!(*rigged.warnings, ["art/giant.rig.hor: colliders: the model has no bone Tail.".to_string()]);
        assert_eq!(rigged.id, plain.id, "the mesh is the same");
    }

    // A forearm that somebody takes for nothing.
    let text = "let rig = { bones: { left_lower_arm: \"\" } };";
    project.write("art/giant.rig.hor", text);
    let (read, other) = cooked();
    assert_eq!((read, other.rig_file.as_deref()), (1, Some(&RigFile::read(text).unwrap())));

    project.write("art/giant.rig.hor", "let rig = {");
    let (_, broken) = cooked();
    assert_eq!(broken.rig_file, None);
    assert!(broken.warnings[0].contains("Using automatic settings for the model."), "{:?}", broken.warnings);

    std::fs::remove_file(project.0.join("art/giant.rig.hor")).unwrap();
    let (_, again) = cooked();
    assert_eq!((again.rig_file, again.warnings.len()), (None, 0));
}

#[test]
fn cached_models_with_old_body_zones_are_cooked_again() {
    let project = Project::new();
    write_somebody(&project, "art/figure");
    let source = || file("art/figure.gltf");
    let current = cook(&mut project.service(), source()).unwrap();
    let (current_id, current_file) = (current.id, current.file.clone());
    drop(current);
    let mut old = NaniteMesh::read(&std::fs::read(&current_file).unwrap()).unwrap();
    let rig = Arc::make_mut(old.rig.as_mut().unwrap());
    assert!(!rig.zones.is_empty() && !rig.rooms.is_empty());
    rig.zones.clear();
    rig.rooms.clear();
    rig.beside = b"body zones 1".to_vec();
    let mut bytes = Vec::new();
    old.write(&mut bytes).unwrap();
    assert!(NaniteMesh::read(&bytes).unwrap().rig.unwrap().rooms.is_empty());

    let old_id = CookId([52; 32]);
    let old_file = current_file.with_file_name(format!("{old_id}.hmesh"));
    std::fs::write(old_file, bytes).unwrap();
    std::fs::remove_file(&current_file).unwrap();
    let records = project.cached("json");
    assert_eq!(records.len(), 1);
    let json = super::key::opened(std::fs::read(&records[0]).unwrap()).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&json).unwrap();
    record["mesh"] = serde_json::to_value(old_id).unwrap();
    std::fs::write(&records[0], super::cache::sealed(serde_json::to_vec(&record).unwrap())).unwrap();

    let mut service = project.service();
    let ready = cook(&mut service, source()).unwrap();
    assert_eq!(ready.id, current_id);
    let rig = ready.mesh.rig().unwrap();
    assert!(!rig.zones.is_empty() && !rig.rooms.is_empty());
    assert_eq!(service.stats().meshes_cooked, 1);
}

/// A triangle that a shape key lifts by `lift`, as a text file of glTF with its numbers beside it. Nothing else depends on `lift`.
fn write_shaped(project: &Project, lift: f32) {
    let numbers: [f32; 18] = [0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., lift, 0., 0., 0., 0., 0., 0.];
    project.write("face.bin", bytemuck::bytes_of(&numbers));
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"uri": "face.bin", "byteLength": 72}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 36}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"},
        ],
        "meshes": [{"extras": {"targetNames": ["Smile"]}, "primitives": [{"attributes": {"POSITION": 0}, "targets": [{"POSITION": 1}]}]}],
        "nodes": [{"name": "Face", "mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    project.write("face.gltf", json.to_string());
}

fn reach_of(cooked: &CookedMesh) -> f32 {
    let [smile] = &cooked.mesh.rig().expect("a table of the shape keys").morphs[..] else { panic!("one shape key") };
    smile.reach
}

#[test]
fn a_changed_shape_key_is_cooked_anew_and_the_same_one_is_not() {
    let project = Project::new();
    write_shaped(&project, 0.25);
    let first = cook(&mut project.service(), file("face.gltf")).unwrap();
    assert!((reach_of(&first) - 0.25).abs() < 1.0e-3);
    let mut service = project.service();
    let again = cook(&mut service, file("face.gltf")).unwrap();
    assert_eq!(service.stats(), CookStats { hits: 1, ..CookStats::default() });
    assert_eq!(again.id, first.id);

    write_shaped(&project, 0.5);
    let mut service = project.service();
    let other = cook(&mut service, file("face.gltf")).unwrap();
    assert_eq!(service.stats().meshes_cooked, 1);
    assert_ne!(other.id, first.id);
    assert!((reach_of(&other) - 0.5).abs() < 1.0e-3);
}

/// The version before this one left the shape keys out and said so, under the name that the record of a model without any has still.
#[test]
fn a_record_without_the_shape_keys_of_its_model_is_not_used() {
    let project = Project::new();
    write_shaped(&project, 0.25);
    let first = cook(&mut project.service(), file("face.gltf")).unwrap();
    let records = project.cached("json");
    let [own] = &records[..] else { panic!("one record") };
    let mut record: serde_json::Value = serde_json::from_slice(&super::key::opened(std::fs::read(own).unwrap()).unwrap()).unwrap();
    record["warnings"] = serde_json::json!(["Face has morph targets, which aren't supported."]);
    let options = CookOptions::default();
    let source = digest(&std::fs::read(project.0.join("face.gltf")).unwrap());
    let name = Key::new(super::cache::RECORD).cooker(&options).number(crate::render3d::nanite::brick::brick_version(&options));
    let name = name.part(b"face.gltf").part(&source.0).finish();
    let old = own.with_file_name(format!("{name}.json"));
    assert_ne!(&old, own);
    std::fs::write(&old, super::cache::sealed(serde_json::to_vec(&record).unwrap())).unwrap();

    let mut service = project.service();
    let again = cook(&mut service, file("face.gltf")).unwrap();
    assert_eq!((again.id, &*again.warnings), (first.id, &[][..]));
    assert_eq!(service.stats().hits, 1);
    // The same record without that warning is one of a model without shape keys.
    record["warnings"] = serde_json::json!(["Something else."]);
    std::fs::write(&old, super::cache::sealed(serde_json::to_vec(&record).unwrap())).unwrap();
    let again = cook(&mut project.service(), file("face.gltf")).unwrap();
    assert_eq!(again.warnings.len(), 1);
}

/// A head with its lids, teeth and lashes as nodes of their own.
#[test]
fn a_model_with_too_many_shape_keys_keeps_those_that_fit() {
    use super::flatten::unshaped;
    use crate::render3d::nanite::mesh3d::morph::{Delta, MAX_TARGETS, Target};

    let mesh = |name: &str, keys: usize| {
        let morphs = (0..keys).map(|key| Target {
            name: format!("{name} {key}"), weight: 0.0, vertices: vec![(0, Delta { position: Vec3::Y, ..Delta::default() })],
        });
        ImportedMesh {
            name: name.into(),
            mesh: TriMesh { morphs: morphs.collect(), ..primitives::cuboid(Vec3::ONE) },
            slot_materials: vec![None],
        }
    };
    let node = |name: &str, mesh| ImportedNode { name: name.into(), parent: None, transform: Affine3A::IDENTITY, mesh: Some(mesh), skin: None };
    let mut model = ImportedModel {
        meshes: vec![mesh("Head", MAX_TARGETS - 20), mesh("Teeth", 30), mesh("Lashes", 20)],
        nodes: vec![node("Head", 0), node("Teeth", 1), node("Lashes", 2)],
        ..ImportedModel::default()
    };
    let (all, _) = flatten(&model).unwrap();
    all.validate().unwrap();
    assert_eq!(all.indices.len(), 3 * primitives::cuboid(Vec3::ONE).indices.len());
    let rig = all.rig.as_ref().unwrap();
    assert!(rig.is_sound());
    assert_eq!((all.morphs.len(), rig.morphs.len()), (MAX_TARGETS, MAX_TARGETS));
    assert!(rig.morphs.iter().all(|key| key.node != 1));
    let said = unshaped(&model, &all).unwrap();
    assert!(said.contains("Teeth") && !said.contains("Head") && !said.contains("Lashes"), "{said}");

    model.meshes[1] = mesh("Teeth", 0);
    let (all, _) = flatten(&model).unwrap();
    assert_eq!(unshaped(&model, &all), None);
}

#[test]
#[ignore = "measure with the local outfit fitting assets"]
fn measure_the_fitting_outfit_and_cancel_a_second_pass() {
    let root = PathBuf::from(std::env::var_os("HORIZON_COVERAGE_PROJECT").expect("local fitting project"));
    let names = std::env::var("HORIZON_COVERAGE_LAYERS").expect("garment names from inner to outer");
    let files: Vec<_> = names.split(',').map(|name| {
        let path = format!("clothes/{name}.garment.hor");
        let source = std::fs::read_to_string(root.join(&path)).unwrap();
        (path, crate::components3d::GarmentFile::read(&source).unwrap())
    }).collect();
    let requests = || files.iter().map(|(_, outer)| CoverRequest {
        garment: outer.model.clone(),
        under: files.iter().filter(|(_, inner)| inner.is_under(outer)).map(|(_, inner)| inner.model.clone()).collect(),
        opaque_fabric: true,
    }).collect();
    let body = AssetPath::new("models/body.glb");
    let cooks = CookService::new(&root, WorkScheduler::new(0));
    let progress = Arc::new(CoverProgress::default());
    let now = Instant::now();
    let found = cooks.outfit_coverage(&body, requests(), progress.clone())().unwrap();
    println!("Checked {} outfit comparisons in {:.2?}", progress.completed(), now.elapsed());
    for ((path, to_update), found) in files.iter().zip(found) {
        let found = found.unwrap();
        let mut garment = to_update.clone();
        garment.set_covers(found.skin);
        garment.covers_garments.extend(found.garments);
        println!("COVERAGE {}", serde_json::json!({ "path": path, "text": garment.write().unwrap() }));
    }

    let progress = Arc::new(CoverProgress::default());
    let work = cooks.outfit_coverage(&body, requests(), progress.clone());
    std::thread::scope(|scope| {
        let running = scope.spawn(work);
        let start = Instant::now();
        while !running.is_finished() && progress.completed() == 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "outfit detection did not start");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!running.is_finished(), "choose a fitting outfit large enough to cancel");
        let stop = Instant::now();
        progress.cancel();
        _ = running.join().unwrap();
        println!("Coverage work ended {:.2?} after Cancel", stop.elapsed());
    });
}

/// A wall of 20 by 3 m with windows of half a metre, the first of them `up` metres over the middle.
fn windows(count: usize, up: f32) -> MeshSource {
    let block = |size: [f32; 3]| BlockSpec { shape: BlockShape::Box, size: Vec3::from_array(size) };
    let mut wall = BlockTree::new(block([20.0, 3.0, 0.25]), "Plaster");
    wall.parts = (0..count)
        .map(|i| BlockPart {
            name: format!("Window {i}"),
            operation: CsgOperation::Subtract,
            transform: Affine3A::from_translation(Vec3::new(i as f32 - 9.5, if i == 0 { up } else { 0.0 }, 0.0)),
            block: BlockTree::new(block([0.5, 1.0, 1.0]), "Brick"),
        })
        .collect();
    MeshSource::Cut(wall)
}

#[test]
fn a_cut_block_cooks_once() {
    let project = Project::new();
    let mut service = project.service();
    let first = cook(&mut service, windows(2, 0.0)).unwrap();
    assert_eq!(first.slots[..], ["Plaster", "Brick"]);
    assert_eq!(first.materials[..], [None, None]);
    // Another service finds it on the disk, and a hole elsewhere is another mesh.
    let mut service = project.service();
    let again = cook(&mut service, windows(2, 0.0)).unwrap();
    assert_eq!((again.id, service.stats().hits, service.stats().meshes_cooked), (first.id, 1, 0));
    let other = cook(&mut service, windows(2, 0.25)).unwrap();
    assert_ne!(other.id, first.id);
    assert_eq!(project.cached("hmesh").len(), 2);
    // The mesh decides, and not the names of the parts.
    let MeshSource::Cut(mut renamed) = windows(2, 0.0) else { unreachable!() };
    renamed.parts[0].name = "Hatch".into();
    assert_eq!(cook(&mut service, MeshSource::Cut(renamed)).unwrap().id, first.id);
}

#[test]
fn a_replaced_ticket_keeps_its_mesh_until_the_next_is_ready() {
    let project = Project::new();
    let mut service = project.service();
    let options = CookOptions::default();
    let ticket = service.request(windows(1, 0.0), options.clone());
    let first = cooked(&service, ticket).unwrap().id;
    let shown = |service: &CookService| match service.state(ticket) {
        Some(CookState::Ready(mesh)) => mesh.id,
        _ => panic!("nothing to show"),
    };

    let gate = keep_busy(service.work());
    assert!(service.replace(ticket, windows(1, 0.1), options.clone(), Keep::Passing));
    assert!(service.replace(ticket, windows(1, 0.1), options.clone(), Keep::Passing), "it already is that");
    // The one that runs may finish first.
    assert!(!service.replace(ticket, windows(1, 0.2), options.clone(), Keep::Passing));
    assert_eq!(shown(&service), first);
    drop(gate);
    wait("the last step", || service.replace(ticket, windows(1, 0.2), options.clone(), Keep::Passing).then_some(()));
    let last = cooked(&service, ticket).unwrap().id;
    assert_eq!(shown(&service), last);
    assert_ne!(last, first);
    assert_eq!(service.stats().meshes_cooked, 3, "the steps in between were not cooked twice");
    // Only what was asked for in earnest is on the disk, until the drag ends.
    assert_eq!(project.cached("hmesh").len(), 1);
    assert!(service.replace(ticket, windows(1, 0.2), options.clone(), Keep::Final));
    let kept = cooked(&service, ticket).unwrap();
    assert_eq!((kept.id, project.cached("hmesh").len()), (last, 2));
    assert_eq!(project.cached("hmesh").iter().filter(|file| **file == kept.file).count(), 1);
    // A step back to a shape that is kept takes it from there.
    assert!(service.replace(ticket, windows(1, 0.0), options.clone(), Keep::Passing));
    assert_eq!((cooked(&service, ticket).unwrap().id, service.stats().hits), (first, 1));
    assert!(service.replace(ticket, windows(1, 0.2), options.clone(), Keep::Passing));
    assert_eq!(cooked(&service, ticket).unwrap().id, last);

    // One that fails says why, and the mesh stays.
    let MeshSource::Cut(mut bad) = windows(1, 0.0) else { unreachable!() };
    bad.parts[0].block.spec.size = Vec3::splat(100.0);
    assert!(service.replace(ticket, MeshSource::Cut(bad), options.clone(), Keep::Final));
    let failure = cooked(&service, ticket).err().expect("nothing is left of the wall");
    assert_eq!(failure.to_string(), "Window 0: the subtraction leaves nothing");
    assert_eq!(shown(&service), last);
    // And the way back.
    assert!(service.replace(ticket, windows(1, 0.0), options.clone(), Keep::Final));
    assert_eq!(cooked(&service, ticket).unwrap().id, first);

    // Giving up the newer one leaves the older.
    let gate = keep_busy(service.work());
    assert!(service.replace(ticket, windows(1, 0.4), options.clone(), Keep::Passing));
    service.cancel(ticket);
    assert_eq!(shown(&service), first);
    drop(gate);
    service.release(ticket);
    assert!(service.state(ticket).is_none() && !service.replace(ticket, windows(1, 0.0), options, Keep::Final));
}

/// `cargo test -p horizon --features nanite --lib --release -- --ignored --nocapture speed_of_a_drag`
#[test]
#[ignore = "a measurement"]
fn speed_of_a_drag() {
    let project = Project::new();
    let mut service = project.service();
    for count in [1, 20] {
        let options = CookOptions::default();
        let ticket = service.request(windows(count, 0.0), options.clone());
        cooked(&service, ticket).unwrap();
        let (mut cooks, mut asks) = (vec![], vec![]);
        for step in 1..=100 {
            let source = windows(count, step as f32 * 0.002);
            let start = Instant::now();
            assert!(service.replace(ticket, source, options.clone(), Keep::Passing));
            asks.push(start.elapsed().as_secs_f64() * 1000.0);
            while ended(service.update(ticket)).is_none() {
                std::thread::yield_now();
            }
            cooks.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        cooks.sort_by(f64::total_cmp);
        asks.sort_by(f64::total_cmp);
        println!(
            "{count} openings: the frame waits {:.3} ms (at most {:.3}), the mesh is ready after {:.1} ms (at most {:.1})",
            asks[50], asks[99], cooks[50], cooks[99]
        );
    }
}

/// A room with one chair in three places and a table, as text with its triangles in a file next to it.
fn room(chair: f32) -> (String, Vec<u8>) {
    let corners = |size: f32| [[0.0, 0.0, 0.0], [size, 0.0, 0.0], [0.0, size, 0.0], [0.0, 0.0, size]];
    let mut bytes: Vec<u8> =
        [chair, 2.0].iter().flat_map(|size| corners(*size)).flatten().flat_map(f32::to_le_bytes).collect();
    bytes.extend([0u16, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3].iter().flat_map(|i| i.to_le_bytes()));
    let points = |at: u32, size: f32| {
        format!(
            r#"{{"bufferView": {at}, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [{size}, {size}, {size}]}}"#
        )
    };
    let mesh = |name: &str, at: u32| {
        format!(
            r#"{{"name": "{name}", "primitives": [{{"attributes": {{"POSITION": {at}}}, "indices": 2, "material": {at}}}]}}"#
        )
    };
    let json = format!(
        r#"{{"asset": {{"version": "2.0"}},
        "buffers": [{{"uri": "room.bin", "byteLength": {}}}],
        "bufferViews": [{{"buffer": 0, "byteLength": 48}}, {{"buffer": 0, "byteOffset": 48, "byteLength": 48}},
            {{"buffer": 0, "byteOffset": 96, "byteLength": 24}}],
        "accessors": [{}, {}, {{"bufferView": 2, "componentType": 5123, "count": 12, "type": "SCALAR"}}],
        "images": [{{"uri": "chair.png"}}, {{"uri": "table.png"}}],
        "textures": [{{"source": 0}}, {{"source": 1}}],
        "materials": [{{"name": "Wood", "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 0}}}}}},
            {{"name": "Cloth", "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 1}}}}}}],
        "meshes": [{}, {}],
        "nodes": [{{"name": "Room", "translation": [0, 1, 0], "children": [1, 2, 3, 4]}}, {{"name": "Chair", "mesh": 0}},
            {{"name": "Chair", "mesh": 0, "translation": [3, 0, 0]}}, {{"name": "Chair", "mesh": 0, "translation": [6, 0, 0]}},
            {{"name": "Table", "mesh": 1}}],
        "scenes": [{{"nodes": [0]}}]}}"#,
        bytes.len(),
        points(0, chair),
        points(1, 2.0),
        mesh("Chair", 0),
        mesh("Table", 1)
    );
    (json, bytes)
}

#[test]
fn a_part_of_a_model_has_a_path_of_its_own() {
    let model = AssetPath::new("art/C#/room.GLTF");
    assert_eq!(model.split(), ("art/C#/room.GLTF", None));
    let part = model.with_part("Chair #2/left");
    assert_eq!(part.as_str(), "art/C#/room.GLTF#Chair #2/left");
    assert_eq!(part.split(), ("art/C#/room.GLTF", Some("Chair #2/left")));
    assert_eq!(part.with_part("Table"), model.with_part("Table"));
    assert_eq!(AssetPath::new("a#b.hmesh").split(), ("a#b.hmesh", None));
    let stand = AssetPath::new("prefabs/forest.prefab.hor").with_part("Woods/Oaks");
    assert_eq!(stand.split(), ("prefabs/forest.prefab.hor", Some("Woods/Oaks")));
    assert!(stand.is_in_prefab() && !part.is_in_prefab());
}

#[test]
fn the_parts_of_a_model_are_cooked_once_each() {
    let project = Project::new();
    let (json, bytes) = room(1.0);
    project.write("art/room.gltf", &json);
    project.write("art/room.bin", bytes);
    project.write("art/chair.png", png(4, [90, 60, 30, 255]));
    project.write("art/table.png", png(4, [200, 200, 200, 255]));
    let model = AssetPath::new("art/room.gltf");
    let mut service = project.service();
    let outline = service.outline(&model).unwrap();
    assert_eq!(outline.parts, ["Chair", "Table"]);
    assert_eq!(outline.nodes.iter().map(|n| n.mesh).collect::<Vec<_>>(), [None, Some(0), Some(0), Some(0), Some(1)]);

    let tickets: Vec<_> = outline
        .nodes
        .iter()
        .filter_map(|node| Some(model.with_part(&outline.parts[node.mesh?])))
        .map(|part| service.request(MeshSource::File(part), CookOptions::default()))
        .collect();
    let parts: Vec<_> = tickets.iter().map(|ticket| cooked(&service, *ticket).unwrap()).collect();
    assert_eq!(service.stats(), CookStats { imported: 2, meshes_cooked: 2, textures_cooked: 2, hits: 0 });
    assert_eq!((parts[0].id, parts[1].id), (parts[2].id, parts[2].id));
    assert_ne!(parts[0].id, parts[3].id);
    // Each has its own material and picture only, and lies where the mesh does and not where its nodes are.
    for (part, name, size) in [(&parts[0], "Wood", 1.0), (&parts[3], "Cloth", 2.0)] {
        assert_eq!((&*part.slots, part.textures.len()), (&[name.to_owned()][..], 1));
        assert_eq!(part.materials[0].as_ref().unwrap().base_color_map, Some(0));
        let most = part.collision.positions.iter().fold(Vec3::MIN, |most, p| most.max(Vec3::from(*p)));
        assert!((most - Vec3::splat(size)).length() < 1e-3, "{name} reaches {most}");
    }

    // A picture that only the table has changes nothing for the chairs.
    project.write("art/table.png", png(4, [10, 10, 10, 255]));
    service.changed(&AssetPath::new("art/table.png"));
    let table = cooked(&service, tickets[3]).unwrap();
    assert_eq!((table.id, service.stats().imported), (parts[3].id, 3));
    assert_ne!(table.textures[0].id, parts[3].textures[0].id);

    let failure = cook(&mut service, MeshSource::File(model.with_part("Lamp"))).err().unwrap();
    assert!(failure.to_string().contains("Lamp"), "{failure}");
}

#[test]
fn the_meshes_below_an_entity_of_a_prefab_are_cooked_as_one() {
    let project = Project::new();
    let write_room = |chair: f32| {
        let (json, bytes) = room(chair);
        project.write("art/room.gltf", &json);
        project.write("art/room.bin", bytes);
    };
    write_room(1.0);
    project.write("art/chair.png", png(4, [90, 60, 30, 255]));
    project.write("art/table.png", png(4, [200, 200, 200, 255]));
    let mesh = |part: &str| format!("Mesh3D mesh {{ asset: \"art/room.gltf#{part}\" }}");
    let (chair, table) = (mesh("Chair"), mesh("Table"));
    let prefab = format!(
        "prefab 3d\nentity Hall {{\n    entity Seats {{ position: (50, 0, 0),\n        entity A {{ position: (0, 3, 0), scale: (2, 2, 2), {chair} }},\n        \
         entity Mirror {{ position: (-4, 0, 0), scale: (-1, 1, 1), {chair} }},\n        entity B {{ position: (5, 0, 0), {table} }},\n        \
         entity Off {{ enabled: false, position: (90, 0, 0), {table} }},\n    }},\n    entity Empty {{}},\n}}\n"
    );
    project.write("prefabs/hall.prefab.hor", &prefab);
    let hall = AssetPath::new("prefabs/hall.prefab.hor");
    let seats = MeshSource::File(hall.with_part("Seats"));
    let mut service = project.service();
    let ticket = service.request(seats.clone(), CookOptions::default());
    let one = cooked(&service, ticket).unwrap();
    assert_eq!(service.stats().meshes_cooked, 1);
    assert_eq!((&*one.slots, one.textures.len()), (&["Wood".to_owned(), "Cloth".to_owned()][..], 2));
    let maps: Vec<_> = one.materials.iter().map(|material| material.as_ref().unwrap().base_color_map).collect();
    assert_eq!(maps, [Some(0), Some(1)]);
    // From the entity, not from the prefab, and without what is off.
    let points: Vec<Vec3> = one.collision.positions.iter().map(|at| Vec3::from(*at)).collect();
    let ends = points.iter().fold([Vec3::MAX, Vec3::MIN], |[least, most], at| [least.min(*at), most.max(*at)]);
    assert!((ends[0] - Vec3::new(-5.0, 0.0, 0.0)).length() < 1e-3 && (ends[1] - Vec3::new(7.0, 5.0, 2.0)).length() < 1e-3, "{ends:?}");
    // A mirrored one shows its front as well: all three count with the same sign.
    let volume: f32 = one.collision.indices.iter().map(|face| {
        let [a, b, c] = face.map(|corner| points[corner as usize]);
        a.dot(b.cross(c)) / 6.0
    }).sum();
    assert!((volume.abs() - (8.0 + 1.0 + 8.0) / 6.0).abs() < 1e-2, "{volume}");

    // It is found again, and made again once a model of it is another one.
    let mut next = project.service();
    assert_eq!(cook(&mut next, seats).unwrap().id, one.id);
    assert_eq!((next.stats().meshes_cooked, next.stats().hits), (0, 1));
    write_room(1.5);
    service.changed(&AssetPath::new("art/room.gltf"));
    service.changed(&AssetPath::new("art/room.bin"));
    assert_ne!(cooked(&service, ticket).unwrap().id, one.id);

    for (part, says) in [("Lamp", "no entity `Lamp`"), ("Empty", "no Mesh3D")] {
        let why = cook(&mut service, MeshSource::File(hall.with_part(part))).err().unwrap().to_string();
        assert!(why.contains(says), "{why}");
    }
}

#[test]
fn a_model_is_open_only_while_its_parts_are_cooked() {
    let project = Project::new();
    let (json, bytes) = room(1.0);
    project.write("room.gltf", &json);
    project.write("room.bin", bytes);
    project.write("chair.png", png(4, [90, 60, 30, 255]));
    project.write("table.png", png(4, [200, 200, 200, 255]));
    let model = AssetPath::new("room.gltf");
    let kitchen = Kitchen::with_shared(project.0.clone(), None);
    let shelf = kitchen.shelf("room.gltf");
    assert!(Arc::ptr_eq(&shelf, &kitchen.shelf("room.gltf")) && !Arc::ptr_eq(&shelf, &kitchen.shelf("other.gltf")));
    let work = WorkScheduler::new(3);
    let gate = keep_busy(&work);
    let mut service = CookService::with_kitchen(kitchen, work);
    let tickets =
        ["Chair", "Table"].map(|part| service.request(MeshSource::File(model.with_part(part)), CookOptions::default()));
    assert_eq!(shelf.state(), (2, false));
    drop(gate);
    tickets.iter().for_each(|ticket| _ = cooked(&service, *ticket).unwrap());
    wait("closing", || (shelf.state() == (0, false)).then_some(()));
}

/// Where the time of a texture goes. `HORIZON_PICTURES` names pictures, with a semicolon between two:
/// `cargo test -p horizon --features nanite --lib --release -- --ignored --nocapture speed_of_a_texture`
#[test]
#[ignore = "a measurement"]
fn speed_of_a_texture() {
    let folder = Project::new();
    let pictures = std::env::var("HORIZON_PICTURES").expect("the pictures to measure with");
    let mut sums: Vec<(&str, f64)> = vec![];
    for (number, path) in pictures.split(';').enumerate() {
        let mut step = 0;
        let mut start = Instant::now();
        let mut lap = |name| {
            let taken = start.elapsed().as_secs_f64() * 1000.0;
            if sums.len() == step {
                sums.push((name, 0.0));
            }
            sums[step].1 += taken;
            (step, start) = (step + 1, Instant::now());
        };
        let bytes = std::fs::read(path).unwrap();
        let image = crate::render3d::nanite::mesh3d::import::read_image(path, &bytes).unwrap();
        lap("read and decode");
        digest(&image.pixels);
        lap("hash");
        let kind = if path.contains("ormal") { TextureKind::Normal } else { TextureKind::Color };
        let size = texture::size_for(image.width, image.height);
        let mips = texture::mips(&image, size, kind, &|| Ok(())).unwrap();
        lap("mips");
        let mut png = vec![];
        texture::write(size, &mips, &mut png).unwrap();
        lap("PNG");
        let file = folder.0.join(format!("{number}.png"));
        std::fs::write(&file, &png).unwrap();
        lap("PNG to the disk");
        let made = CookedTexture { format: TextureFormat3D::Rgba8, size, mips };
        std::hint::black_box(super::blocks::encode(&made, kind));
        lap("blocks");
        let id = digest(&[]);
        let cooked = TextureFile { id, name: "a".into(), file, size, kind, mender: Mender::default() };
        cooked.load().unwrap();
        lap("PNG back");
        cooked.load_bc7().unwrap();
        lap("PNG back, blocks and to the disk");
        cooked.load_bc7().unwrap();
        lap("blocks back");
    }
    let count = pictures.split(';').count() as f64;
    sums.iter().for_each(|(name, sum)| println!("{:8.1} ms {name}", sum / count));
}

/// A model that is closed breaks, and one that isn't says so in words that help.
const CRATE: &str = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1\nf 4 3 2 1\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\n";

/// Has a thing hit or dropped, and waits until it lies still.
fn tried(service: &mut CookService, world: &World, id: EntityId, cause: Cause3D) -> Result<Trial3D, String> {
    let started = Instant::now();
    let mut trial = Trial3D::new(world, id, cause).unwrap();
    while !trial.provide(service)? {
        assert!(started.elapsed() < Duration::from_secs(40), "it is never cut");
        std::thread::yield_now();
    }
    trial.run(|| true);
    Ok(trial)
}

#[test]
fn what_is_baked_is_what_was_cut_and_rubble_lies_where_it_fell() {
    let project = Project::new();
    project.write("crate.obj", format!("{CRATE}f 4 1 5 8\n"));
    let mut world = World::new();
    let id = world.spawn("Crate");
    let place = Transform3D { position: Vec3::new(3.0, 2.0, 1.0), scale: Vec3::new(1.0, 2.0, 1.0), ..Default::default() };
    world.set_spatial(id, Spatial::D3(place));
    world.add(id, Mesh3D { asset: AssetPath::new("crate.obj"), ..Default::default() });
    world.add(id, Collider3D { shape: ColliderShape3D::Convex, surface: crate::nature::SurfaceType::Wood, ..Default::default() });
    world.add(id, Breakable3D { chunks: 30, seed: 5, ..Default::default() });
    let cut = cut_pieces_of(&world, id).unwrap();
    let baked = bake_chunks(&project.0, &cut).unwrap();
    assert_eq!(baked, bake_chunks(&project.0, &cut).unwrap(), "the same every time");
    assert!(baked.chunks > 20 && baked.triangles > 200, "{} chunks, {} triangles", baked.chunks, baked.triangles);
    let file = AssetPath::new("crate.chunks.glb");
    assert_eq!(bake_state(&project.0, &cut, &file), BakeState::Missing);
    project.write(file.as_str(), &baked.bytes);
    assert_eq!(bake_state(&project.0, &cut, &file), BakeState::UpToDate);

    // The same blow has the same outcome, whether the chunks are cut or read.
    let blow = Cause3D::Hit { at: Some(Vec3::new(3.5, 4.0, 2.0)), direction: Some(Vec3::NEG_Z), impulse: 4_000.0 };
    let mut service = project.service();
    let first = tried(&mut service, &world, id, blow).unwrap();
    world.get_mut::<Breakable3D>(id).unwrap().baked = file.clone();
    let second = tried(&mut service, &world, id, blow).unwrap();
    assert!(first.broken() > 0.1 && first.seconds() < 30.0, "{} broken after {} s", first.broken(), first.seconds());
    assert_eq!((first.chunks(), second.chunks()), (baked.chunks, baked.chunks));
    assert!((first.broken() - second.broken()).abs() < 0.2, "{} and {}", first.broken(), second.broken());

    let places = first.rubble();
    let rubble = bake_rubble(&project.0, &cut, &places).unwrap();
    assert!(rubble.chunks > 5 && rubble.chunks <= baked.chunks, "{}", rubble.chunks);
    project.write("crate.rubble.glb", &rubble.bytes);
    let files = import::FolderFiles::in_project(&project.0, "crate.rubble.glb").unwrap();
    let model = import::import("crate.rubble.glb", &rubble.bytes, &files).unwrap();
    let positions = &model.meshes[0].mesh.positions;
    let low = positions.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let wide = positions.iter().map(|p| p.x.abs().max(p.z.abs())).fold(0.0, f32::max);
    assert!(low.abs() < 0.1 && wide > 1.05, "it lies on the floor from {low}, {wide} wide");

    // Whoever changes something is told that the file is of before.
    world.get_mut::<Breakable3D>(id).unwrap().seed = 6;
    let other = cut_pieces_of(&world, id).unwrap();
    assert_eq!(bake_state(&project.0, &other, &file), BakeState::Outdated);
    project.write("crate.obj", format!("{CRATE}f 4 1 5 8\n# changed\n"));
    assert_eq!(bake_state(&project.0, &cut, &file), BakeState::Outdated);
}

#[test]
fn an_open_model_is_repaired_only_on_request() {
    let project = Project::new();
    project.write("open.obj", CRATE);
    let mut world = World::new();
    let id = world.spawn("Crate");
    world.set_spatial(id, Spatial::D3(Transform3D::default()));
    world.add(id, Mesh3D { asset: AssetPath::new("open.obj"), ..Default::default() });
    world.add(id, Breakable3D::default());
    let mut service = project.service();
    let why = tried(&mut service, &world, id, Cause3D::Drop { height: 5.0 }).err().unwrap();
    assert!(why.contains("4 open edges"), "{why}");
    assert!(bake_chunks(&project.0, &cut_pieces_of(&world, id).unwrap()).unwrap_err().to_string().contains("4 open edges"));
    world.get_mut::<Breakable3D>(id).unwrap().repair = true;
    let trial = tried(&mut service, &world, id, Cause3D::Drop { height: 5.0 }).unwrap();
    assert!(trial.chunks() > 10 && trial.seconds() < 30.0, "{} chunks, {} s", trial.chunks(), trial.seconds());
    assert!(world.get::<Breakable3D>(id).is_some_and(|breaks| !breaks.is_broken()), "the scene is as it was");
}

#[test]
fn a_closed_model_breaks_and_an_open_one_says_why_not() {
    let project = Project::new();
    let corners = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1\n";
    let sides = "f 4 3 2 1\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\n";
    project.write("crate.obj", format!("{corners}{sides}f 4 1 5 8\n"));
    project.write("open.obj", format!("{corners}{sides}"));
    let mut service = project.service();
    let mut world = World::new();
    let mut thing = |file: &str, scale: Vec3| {
        let id = world.spawn(file);
        world.set_spatial(id, Spatial::D3(Transform3D { scale, ..Default::default() }));
        world.add(id, Mesh3D { asset: AssetPath::new(file), ..Default::default() });
        world.add(id, Collider3D { shape: ColliderShape3D::Box, ..Default::default() });
        world.add(id, Breakable3D::default());
        id
    };
    let things = [thing("crate.obj", Vec3::ONE), thing("crate.obj", Vec3::new(-1.0, 2.0, 0.1)), thing("open.obj", Vec3::ONE)];
    let started = std::time::Instant::now();
    // Whoever waits for them can break everything in the first tick, once the world has begun. The mirrored one has other pieces.
    world.initialize_all();
    assert_eq!(service.provide_pieces(&mut world), 3, "nothing is cut yet");
    while service.provide_pieces(&mut world) > 0 {
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "they are never cut");
        std::thread::yield_now();
    }
    let physics = world.resources.get_mut::<Physics3D>().unwrap();
    things.iter().for_each(|id| physics.shatter(*id, None, None));
    (0..2).for_each(|_| world.fixed_update(1.0 / 60.0));
    let physics = world.resources.get::<Physics3D>().unwrap();
    assert_eq!(things.map(|id| physics.is_broken(id)), [true, true, false]);
    let mut problems = vec![];
    loop {
        service.provide_collisions(&mut world);
        world.fixed_update(1.0 / 60.0);
        let physics = world.resources.get_mut::<Physics3D>().unwrap();
        problems.extend(physics.take_problems());
        things.iter().for_each(|id| physics.shatter(*id, None, None));
        if !problems.is_empty() && things[..2].iter().all(|id| physics.is_broken(*id)) {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "it never breaks: {problems:?}");
        std::thread::yield_now();
    }
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].entity, things[2]);
    assert!(problems[0].message.starts_with("'open.obj' can't break: the model isn't closed: 4 open edges"), "{}", problems[0].message);
    // Nobody asks for them any more.
    drop(world);
    service.provide_collisions(&mut World::new());
}
