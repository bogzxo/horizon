//! The content a game installs, as a running game uses it: a language installed on the engine, read out of the
//! real assets of the C# Fighter2D game (loose, packed and overlaid), fallbacks and substitutions, a file that
//! changes on disk, a scene that loads assets and is replaced, and a browser-style source whose files arrive later.
//!
//! The files are Fighter2D's own. `HORIZON_FIGHTER2D` says where the game is. Without it these tests are ignored
//! (see `build.rs`), they do not pass without looking.
#![cfg(all(feature = "assets", not(target_arch = "wasm32")))]

#[path = "support/fighter2d.rs"]
mod fighter2d;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use horizon::assets2d::{Assets2D, Preload, SceneAssets};
use horizon::content::{
    ContentError, ContentSource, ContentStore, DiskSource, Localization, MemorySource,
    OverlaySource, PrimedSource, ReloadWatcher,
};
use horizon::prelude::*;

const LANGUAGES: &str = "ui/localisation";
const SCENE: &str = "scenes/cpu-inferno.scene.hor";

fn fighter_assets() -> PathBuf {
    fighter2d::assets("")
}

fn real(path: &str) -> Vec<u8> {
    std::fs::read(fighter_assets().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn on_disk() -> Arc<ContentStore> {
    Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(
        fighter_assets(),
    ))))
}

/// A folder of loose files made for one test, taken away file by file (never as a tree) when it is dropped.
struct Loose {
    root: PathBuf,
    made: Mutex<Vec<PathBuf>>,
}

impl Loose {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "horizon-content-workflows-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self {
            root,
            made: Mutex::new(Vec::new()),
        }
    }

    /// Writes a file and gives it a write time `age_seconds` after the time the test began, so two writes in one
    /// moment still look like two different files to a watcher.
    fn write(&self, path: &str, text: &str, version: u64) {
        let file = self.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(2 * version))
            .unwrap();
        let mut made = self.made.lock().unwrap();
        if !made.contains(&file) {
            made.push(file);
        }
    }

    fn remove(&self, path: &str) {
        std::fs::remove_file(self.root.join(path)).unwrap();
    }
}

impl Drop for Loose {
    fn drop(&mut self) {
        for file in self.made.lock().unwrap().iter() {
            let _ = std::fs::remove_file(file);
        }
        // the folders this made, innermost first, only if nothing else is in them
        let mut folders: Vec<PathBuf> = self
            .made
            .lock()
            .unwrap()
            .iter()
            .flat_map(|file| {
                file.ancestors()
                    .skip(1)
                    .map(Path::to_path_buf)
                    .collect::<Vec<_>>()
            })
            .filter(|folder| folder.starts_with(&self.root))
            .collect();
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
        folders.dedup();
        for folder in folders {
            let _ = std::fs::remove_dir(folder);
        }
        let _ = std::fs::remove_dir(&self.root);
    }
}

fn load_language(loc: &mut Localization, store: &ContentStore, language: &str) {
    loc.load(&*store.source(), LANGUAGES, language)
        .unwrap_or_else(|e| panic!("{language}: {e}"));
}

// ------------------------------------------------------------------------------------------ the game's language

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn the_language_of_the_game_installs_on_the_engine_and_reads_back() {
    let store = on_disk();
    let mut engine = GameEngine::default();
    engine.resources.insert(Assets2D::new(store.clone()));

    // the engine has a language resource with nothing loaded; a game fills it from its content
    let installed = engine
        .resources
        .get_mut::<Localization>()
        .expect("the engine installs a Localization with the assets feature");
    assert_eq!((installed.generation(), installed.count()), (0, 0));
    let before = installed.snapshot();
    load_language(installed, &store, "en-gb");
    assert_eq!(installed.generation(), 1);
    assert_eq!(
        (installed.language(), installed.folder()),
        ("en-gb", LANGUAGES)
    );
    assert!(installed.count() > 100, "{} texts", installed.count());

    // what the real file says, by the keys the real layouts use
    assert_eq!(installed.get("common.on"), "On");
    assert_eq!(installed.get("hints.quit"), "quit");
    assert_eq!(installed.resolve_text("@hints.fight"), "fight");
    assert_eq!(installed.resolve_text("@@hints.fight"), "@hints.fight");
    assert_eq!(
        installed.resolve_text("@hints.nothing_of_the_sort"),
        "@hints.nothing_of_the_sort"
    );
    // a substitution fills what is named and leaves what is not
    assert_eq!(
        installed.format("app.window_title", &[("version", &"1.2.3")]),
        "Crash Out Combat - 1.2.3"
    );
    assert_eq!(
        installed.format("common.player", &[("number", &2)]),
        "Player 2"
    );
    assert_eq!(
        installed.format("common.player", &[("who", &2)]),
        "Player {number}"
    );
    assert_eq!(installed.languages(&*store.source()), ["en-gb"]);

    // the snapshot taken before the load is still the empty language, the one taken after has the texts
    let after = installed.snapshot();
    assert!(before.is_empty() && before.generation() == 0);
    assert_eq!(after.resolve_text("@common.on"), "On");
    assert!(!before.same_source(&after));

    // and it is still there after the engine has run frames
    for _ in 0..3 {
        engine.tick(0.016);
    }
    let again = engine.resources.get::<Localization>().unwrap();
    assert_eq!(again.generation(), 1);
    assert!(again.snapshot().same_source(&after));
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn every_key_the_fighter_layouts_ask_for_is_in_the_language() {
    let assets = fighter_assets();
    let store = on_disk();
    let mut loc = Localization::new();
    load_language(&mut loc, &store, "en-gb");

    let mut asked = Vec::new();
    for entry in std::fs::read_dir(assets.join("ui/layouts"))
        .unwrap()
        .flatten()
    {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "hor") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // "@some.key" as a quoted text of a layout
        let mut rest = text.as_str();
        while let Some(at) = rest.find("\"@") {
            let after = &rest[at + 2..];
            let end = after.find('"').unwrap_or(after.len());
            let key = &after[..end];
            if !key.is_empty() && !key.starts_with('@') {
                asked.push((format!("{} @{key}", path.display()), key.to_owned()));
            }
            rest = &after[end..];
        }
    }
    assert!(
        asked.len() > 20,
        "{} keys asked for in the layouts",
        asked.len()
    );
    all_are_in_the_language(&loc, &asked);
}

/// The keys and who asks for each.
fn all_are_in_the_language(loc: &Localization, asked: &[(String, String)]) {
    let missing: Vec<_> = asked.iter().filter(|(_, key)| !loc.has(key)).collect();
    assert!(
        missing.is_empty(),
        "{} of {} keys the game asks for are not in en-gb.hor: {missing:#?}",
        missing.len(),
        asked.len()
    );
}

#[test]
#[ignore = "searches the C# sources of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and ask for it by name"]
fn every_key_the_fighter_code_asks_for_is_in_the_language() {
    let assets = fighter_assets();
    let store = on_disk();
    let mut loc = Localization::new();
    load_language(&mut loc, &store, "en-gb");

    let mut asked = Vec::new();
    let mut code = Vec::new();
    fn cs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if !matches!(name.as_str(), "bin" | "obj" | ".git" | "Assets") {
                    cs_files(&path, out);
                }
            } else if name.ends_with(".cs") {
                out.push(path);
            }
        }
    }
    cs_files(assets.parent().unwrap(), &mut code);
    // a key in code is a text, or the start of one that is finished with `+ something` (`"bindings." + action`),
    // for which the language needs some key that starts that way
    let mut prefixes = Vec::new();
    for path in code {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        for call in [
            "Localisation.Get(\"",
            "Localisation.Format(\"",
            "Localisation.Has(\"",
        ] {
            let mut rest = text.as_str();
            while let Some(at) = rest.find(call) {
                let after = &rest[at + call.len()..];
                let end = after.find('"').unwrap_or(after.len());
                let key = after[..end].to_owned();
                let continues = after[(end + 1).min(after.len())..]
                    .trim_start()
                    .starts_with('+');
                if continues {
                    prefixes.push((path.display().to_string(), key));
                } else {
                    asked.push((path.display().to_string(), key));
                }
                rest = &after[end..];
            }
        }
    }
    assert!(prefixes.len() > 5, "{} keys built in code", prefixes.len());

    all_are_in_the_language(&loc, &asked);
    let unmatched: Vec<_> = prefixes
        .iter()
        .filter(|(_, prefix)| !loc.keys().any(|key| key.starts_with(prefix.as_str())))
        .collect();
    assert!(
        unmatched.is_empty(),
        "keys the game builds that no key of en-gb.hor starts like: {unmatched:#?}"
    );
}

// --------------------------------------------------------------- packed, loose, overlaid, fallbacks, reloading

fn packed_game() -> MemorySource {
    MemorySource::from_entries([
        (
            format!("{LANGUAGES}/en-gb.hor"),
            real(&format!("{LANGUAGES}/en-gb.hor")),
        ),
        (SCENE.to_owned(), real(SCENE)),
    ])
    .unwrap()
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_loose_language_shadows_the_packed_one_and_a_partial_one_falls_back_to_the_other() {
    let loose = Loose::new("shadow");
    let overlay = OverlaySource::new(vec![
        Box::new(DiskSource::with_root(&loose.root)) as Box<dyn ContentSource>,
        Box::new(packed_game()),
    ])
    .unwrap();
    let store = Arc::new(ContentStore::new(Arc::new(overlay)));
    let mut loc = Localization::new();

    // only the packed English is there
    assert_eq!(loc.languages(&*store.source()), Vec::<String>::new());
    load_language(&mut loc, &store, "en-gb");
    assert_eq!(loc.languages(&*store.source()), ["en-gb"]);
    assert_eq!(loc.get("common.on"), "On");

    // a loose French with a few texts joins the packed English in the one list, loaded
    loose.write(
        &format!("{LANGUAGES}/fr-fr.hor"),
        r#"let strings = { common: { on: "Activé", player: "Joueur {number}" }, hints: { quit: "quitter" } };"#,
        1,
    );
    assert_eq!(loc.languages(&*store.source()), ["en-gb", "fr-fr"]);
    assert_eq!(
        loc.in_language(&store, "fr-fr", "common.on").as_deref(),
        Some("Activé")
    );
    load_language(&mut loc, &store, "fr-fr");
    assert_eq!(loc.generation(), 2);
    assert_eq!(loc.format("common.player", &[("number", &1)]), "Joueur 1");
    // a text French has no line for is its key, and the game falls back to the language it ships with
    assert!(!loc.has("hints.fight"));
    assert_eq!(loc.get("hints.fight"), "hints.fight");
    assert_eq!(loc.resolve_text("@hints.fight"), "@hints.fight");
    assert_eq!(
        loc.in_language(&store, "en-gb", "hints.fight").as_deref(),
        Some("fight")
    );
    assert_eq!(loc.in_language(&store, "de-de", "hints.fight"), None);

    // a loose English replaces the packed English as a whole file, as the C# overlay does: what it lacks is gone
    loose.write(
        &format!("{LANGUAGES}/en-gb.hor"),
        r#"let strings = { common: { on: "Switched on" } };"#,
        2,
    );
    load_language(&mut loc, &store, "en-gb");
    assert_eq!(loc.get("common.on"), "Switched on");
    assert!(!loc.has("hints.quit"));
    // and taking it away brings the packed one back
    loose.remove(&format!("{LANGUAGES}/en-gb.hor"));
    load_language(&mut loc, &store, "en-gb");
    assert_eq!(loc.get("hints.quit"), "quit");
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_language_that_changes_on_disk_is_noticed_and_loaded_again_without_disturbing_readers() {
    let loose = Loose::new("reload");
    let file = format!("{LANGUAGES}/en-gb.hor");
    let overlay = OverlaySource::new(vec![
        Box::new(DiskSource::with_root(&loose.root)) as Box<dyn ContentSource>,
        Box::new(packed_game()),
    ])
    .unwrap();
    let store = Arc::new(ContentStore::new(Arc::new(overlay)));
    let mut loc = Localization::new();
    load_language(&mut loc, &store, "en-gb");
    let first = loc.snapshot();

    // the game hears of a change to the file it loaded, and loads it again
    let told = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = told.clone();
    store.on_reloaded(Arc::new(move |path| {
        log.lock().unwrap().push(path.to_owned())
    }));
    let mut watcher = ReloadWatcher::new().with_interval(0.0);
    assert!(watcher.watch(&store, &file));
    assert_eq!(
        watcher.poll_and_notify(&store, 0.1),
        0,
        "nothing changed yet"
    );

    loose.write(&file, r#"let strings = { common: { on: "One" } };"#, 1);
    assert_eq!(
        watcher.poll_and_notify(&store, 0.1),
        1,
        "a loose file appeared over the packed one"
    );
    assert_eq!(*told.lock().unwrap(), [file.clone()]);
    load_language(&mut loc, &store, "en-gb");
    let second = loc.snapshot();
    assert_eq!(second.get("common.on"), "One");

    loose.write(&file, r#"let strings = { common: { on: "Two" } };"#, 2);
    assert_eq!(watcher.poll_and_notify(&store, 0.1), 1, "and it changed");
    load_language(&mut loc, &store, "en-gb");
    let third = loc.snapshot();

    // every reader that kept a snapshot reads the language it had, whichever load it was
    assert_eq!(
        (first.get("common.on"), first.generation()),
        ("On".into(), 1)
    );
    assert_eq!(
        (second.get("common.on"), second.generation()),
        ("One".into(), 2)
    );
    assert_eq!(
        (third.get("common.on"), third.generation()),
        ("Two".into(), 3)
    );
    assert!(!first.same_source(&second) && !second.same_source(&third));

    // a file that does not run leaves what was loaded, the generation and the snapshots as they were
    loose.write(&file, "let strings = {", 3);
    assert_eq!(watcher.poll_and_notify(&store, 0.1), 1);
    assert!(loc.load(&*store.source(), LANGUAGES, "en-gb").is_err());
    assert_eq!(loc.generation(), 3);
    assert!(loc.snapshot().same_source(&third));
    assert_eq!(loc.get("common.on"), "Two");

    // the file taken away: the packed one is the language again
    loose.remove(&file);
    assert_eq!(watcher.poll_and_notify(&store, 0.1), 1);
    load_language(&mut loc, &store, "en-gb");
    assert_eq!(loc.get("common.on"), "On");
    assert_eq!(loc.generation(), 4);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_scene_document_that_changes_on_disk_is_read_again_through_the_engines_assets() {
    let loose = Loose::new("scene");
    let overlay = OverlaySource::new(vec![
        Box::new(DiskSource::with_root(&loose.root)) as Box<dyn ContentSource>,
        Box::new(packed_game()),
    ])
    .unwrap();
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(overlay))));
    assets.set_hot_reload(Some(0.0));

    let shipped = assets.scene_spec(SCENE, None).unwrap();
    assert_eq!(shipped.name, "Against the CPU in the Inferno");
    assert_eq!(shipped.entities.len(), 4);
    assert!(
        Arc::ptr_eq(&shipped, &assets.scene_spec(SCENE, None).unwrap()),
        "cached"
    );
    assert_eq!(assets.pump(0.1), 0);

    let edited = String::from_utf8(real(SCENE))
        .unwrap()
        .replace("Against the CPU in the Inferno", "Against the CPU, edited");
    loose.write(SCENE, &edited, 1);
    assert_eq!(assets.pump(0.1), 1);
    let reloaded = assets.scene_spec(SCENE, None).unwrap();
    assert_eq!(reloaded.name, "Against the CPU, edited");
    assert!(!Arc::ptr_eq(&shipped, &reloaded));
    assert_eq!(
        shipped.name, "Against the CPU in the Inferno",
        "whoever kept the old one still has it"
    );
}

// ------------------------------------------------------------------------------------- scenes and their assets

struct Level {
    finalized: Arc<AtomicUsize>,
    saw_empty: Arc<AtomicUsize>,
}

impl Scene for Level {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        let mine = SceneAssets::of(ctx.world)
            .expect("the engine gives a scene its assets")
            .clone();
        let spec = mine.scene_spec(SCENE).unwrap();
        assert_eq!(spec.entities.len(), 4);
        // a finalizer that asks the assets it belongs to what is left and releases the scope again
        let (assets, scope) = (mine.assets().clone(), mine.scope().clone());
        let (finalized, saw_empty) = (self.finalized.clone(), self.saw_empty.clone());
        mine.on_release(move || {
            finalized.fetch_add(1, Ordering::SeqCst);
            if assets.cached_count() == 0 {
                saw_empty.fetch_add(1, Ordering::SeqCst);
            }
            let again = assets.release_scope(&scope);
            assert_eq!((again.freed, again.finalizers), (0, 0));
        });
    }
}

struct Next;
impl Scene for Next {}

struct Sharing;
impl Scene for Sharing {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        SceneAssets::of(ctx.world)
            .unwrap()
            .scene_spec(SCENE)
            .unwrap();
    }
}

fn level_engine() -> (GameEngine, Assets2D) {
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(packed_game()))));
    let mut engine = GameEngine::default();
    engine.resources.insert(assets.clone());
    (engine, assets)
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn what_a_scene_loaded_goes_when_the_scene_is_replaced_and_its_finalizers_run_once() {
    let (mut engine, assets) = level_engine();
    let (finalized, saw_empty) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    engine.start(Level {
        finalized: finalized.clone(),
        saw_empty: saw_empty.clone(),
    });
    engine.tick(0.016);
    assert_eq!(assets.cached_count(), 1);
    assert_eq!(finalized.load(Ordering::SeqCst), 0);

    engine.scenes.commands.set_scene(Next);
    engine.tick(0.016);
    engine.tick(0.016);
    assert!(engine.scenes.active::<Next>().is_some());
    assert_eq!(
        assets.cached_count(),
        0,
        "the level's assets went with the level"
    );
    assert_eq!(
        (
            finalized.load(Ordering::SeqCst),
            saw_empty.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn what_two_scenes_load_is_kept_until_the_last_of_them_goes() {
    let (mut engine, assets) = level_engine();
    engine.start(Sharing);
    engine.tick(0.016);
    assert_eq!(assets.cached_count(), 1);

    // the next scene loads the same file while the first is still there, and it is one cached document
    engine.scenes.commands.set_scene(Sharing);
    engine.tick(0.016);
    engine.tick(0.016);
    assert_eq!(
        assets.cached_count(),
        1,
        "the new scene still owns what the old one let go of"
    );

    engine.scenes.commands.set_scene(Next);
    engine.tick(0.016);
    engine.tick(0.016);
    assert_eq!(assets.cached_count(), 0);
}

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_scene_that_releases_its_assets_itself_cannot_load_more_and_dropping_does_not_release_twice() {
    let (_, assets) = level_engine();
    let mine = SceneAssets::new(&assets, "Held");
    mine.scene_spec(SCENE).unwrap();
    let ran = Arc::new(AtomicUsize::new(0));
    let count = ran.clone();
    mine.on_release(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let report = mine.release();
    assert_eq!((report.freed, report.finalizers), (1, 1));
    assert!(mine.is_released());
    assert!(
        mine.scene_spec(SCENE).is_err(),
        "a released scope loads nothing more"
    );
    assert!(mine.text(SCENE).is_err());
    assert_eq!(mine.release().finalizers, 0);
    drop(mine);
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert_eq!(
        assets.cached_count(),
        0,
        "releasing freed what the scope loaded and nothing was loaded after"
    );
}

// -------------------------------------------------------------------------- a browser: files that arrive later

#[test]
#[cfg_attr(
    not(fighter2d),
    ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
)]
fn a_browser_style_source_says_pending_until_the_files_arrive_and_then_everything_reads() {
    let primed = PrimedSource::new();
    let language = format!("{LANGUAGES}/en-gb.hor");
    primed.mark_pending(&language).unwrap();
    primed.mark_pending(SCENE).unwrap();
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(primed.clone()))));
    let preload = Preload::new([language.clone(), SCENE.to_owned()]);

    let progress = preload.poll(&assets);
    assert_eq!(
        (progress.total, progress.pending, progress.loaded),
        (2, 2, 0)
    );
    assert!(!progress.is_complete());

    // asking for a language that is still on its way is "try again", not "there is none", and keeps what was loaded
    let mut loc = Localization::new();
    let early = loc
        .load(&*assets.store().source(), LANGUAGES, "en-gb")
        .unwrap_err();
    assert!(early.is_pending(), "{early}");
    assert_eq!(loc.generation(), 0);
    assert!(
        assets.scene_spec(SCENE, None).is_err(),
        "a document that has not arrived does not read"
    );

    primed.prime(&language, real(&language)).unwrap();
    assert_eq!(preload.poll(&assets).loaded, 1);
    primed.prime(SCENE, real(SCENE)).unwrap();
    let progress = preload.poll(&assets);
    assert!(
        progress.is_complete() && progress.is_success(),
        "{progress:?}"
    );

    loc.load(&*assets.store().source(), LANGUAGES, "en-gb")
        .unwrap();
    assert_eq!(loc.generation(), 1);
    assert_eq!(loc.get("hints.quit"), "quit");
    assert_eq!(assets.scene_spec(SCENE, None).unwrap().entities.len(), 4);

    // a file that failed to arrive says why, and does not load
    let other = format!("{LANGUAGES}/fr-fr.hor");
    primed.mark_failed(&other, "404");
    let failed = loc
        .load(&*assets.store().source(), LANGUAGES, "fr-fr")
        .unwrap_err();
    assert!(
        matches!(failed, ContentError::Io { .. }) && failed.to_string().contains("404"),
        "{failed}"
    );
    assert_eq!((loc.language(), loc.generation()), ("en-gb", 1));
}
