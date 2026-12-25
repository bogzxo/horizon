//! The scripts of a project as a game takes them from its folder, with names from one file in another.
#![cfg(feature = "scripting")]

use std::io;

use horizon::{
    gameplay::{
        GameplayHost, ProjectFiles, ScriptBinding, ScriptProject, ScriptSource, ScriptTier, TickInput,
        build_native_image_for,
    },
    hidl::Value,
    scene::{EntityId, World},
};

const MANIFEST: &str = "project { name: \"Game\", namespace: Game, version: 0.1.0, typing: checked }";
/// Everything a game keeps in a file of its own: a struct, an enum, values, a class, a component and a function,
/// which isn't said to be in the namespace of the game.
const WORLD: &str = r#"struct ChunkSpec { width: int = 16, seed: int = 0 }
enum Ground { grass, rock }
var LEVELS = 3;
class Tally {
    var n: int = 0;
public:
    func add(by: int): int { n += by; return n; }
}
component Health { max: int = 5, current: int = 5 }
thread func chunk(spec: ChunkSpec): int => spec.width * 10 + spec.seed;
func ground(level: int): Ground => level > LEVELS ? Ground.rock : Ground.grass;
"#;
const WALKER: &str = r#"namespace Game;
behaviour Walker() {
    var tally: Tally = Tally();
    var sum: int = 0;
    var made: int = 0;
    var rock: bool = false;
    on ready {
        this.made = await chunk(ChunkSpec { width: 4, seed: 2 });
    }
    on fixed_tick(dt) {
        this.sum = this.tally.add(LEVELS);
        this.rock = ground(this.sum) == Ground.rock;
    }
}
"#;

struct Folder(Vec<(&'static str, &'static str)>);

impl ProjectFiles for Folder {
    fn list(&self) -> Vec<String> {
        self.0.iter().map(|(path, _)| (*path).to_owned()).collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let found = self.0.iter().find(|(name, _)| *name == path);
        found.map(|(_, text)| text.as_bytes().to_vec()).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn played(host: &mut GameplayHost) -> (World, EntityId) {
    let mut world = World::new();
    let hero = world.spawn("Hero");
    for name in ["Health", "Walker"] {
        world.add(hero, ScriptBinding::new(name, Vec::new())).unwrap();
    }
    world.initialize_all();
    let made = |host: &GameplayHost| host.script_field(hero, "walker", "made") == Some(Value::Number(42.0));
    let mut ticks = 0;
    while ticks < 10 || !made(host) {
        host.step(&mut world, 1.0 / 60.0, &TickInput::default()).unwrap();
        assert!(host.fault().is_none(), "{:?}", host.fault());
        ticks += 1;
        assert!(ticks < 2000, "the piece of the world never came");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(host.script_field(hero, "walker", "sum"), Some(Value::Number(3.0 * f64::from(ticks))));
    assert_eq!(host.script_field(hero, "walker", "rock"), Some(Value::Bool(true)));
    (world, hero)
}

#[test]
fn files_of_a_namespace_know_each_others_names_in_any_order() {
    for (walker, world) in [
        // Before `horizon.hor`, which the host adds, and behind it.
        ("A.hor", "z/World.hor"),
        ("scripts/Walker.hor", "World.hor"),
        ("src/deep/Walker.hor", "scripts/World.hor"),
    ] {
        for turned in [false, true] {
            let mut files = vec![("project.hor", MANIFEST), (walker, WALKER), (world, WORLD)];
            if turned {
                files.reverse();
            }
            let project = ScriptProject::scan(&Folder(files));
            let mut host = GameplayHost::for_project(project.clone(), None).unwrap();
            let (mut game, hero) = played(&mut host);
            // The file is saved with another value while the game runs. It still names no namespace.
            let edit = ScriptSource::new(world, WORLD.replace("spec.width * 10", "spec.width * 100"));
            host.reload_scripts(&mut game, &[edit]).unwrap();
            let walker = ScriptSource::new(walker, WALKER.replace("tally.add(LEVELS)", "tally.add(0) + 7"));
            host.reload_scripts(&mut game, &[walker]).unwrap();
            host.step(&mut game, 1.0 / 60.0, &TickInput::default()).unwrap();
            let sum = host.script_field(hero, "walker", "sum");
            assert!(matches!(sum, Some(Value::Number(n)) if n % 3.0 == 1.0), "{sum:?}");

            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            {
                let image = build_native_image_for(&project).unwrap().image;
                let mut host = GameplayHost::for_project_with_image(project, None, &image).unwrap();
                assert!(matches!(host.tier(), ScriptTier::Native { .. }), "{:?}", host.tier());
                assert!(host.rebuilt_image().is_none(), "the image is of this game");
                played(&mut host);
            }
        }
    }
}

/// A project that says nothing about types is checked as the editor and `hidl check` do it, and so are scripts without a
/// project. `loose` has to be asked for.
#[test]
fn a_project_without_a_word_about_types_is_checked() {
    const HALF: &str = "func fill() {\n    let xs = [1, 2];\n    xs.push(0.5);\n}\n";
    let refused = |project| GameplayHost::for_project(project, None).err().map(|error| error.to_string());
    let of = |manifest| ScriptProject::scan(&Folder(vec![("project.hor", manifest), ("scripts/Half.hor", HALF)]));
    let alone = ScriptProject { scripts: vec![ScriptSource::new("scripts/Half.hor", HALF)], ..Default::default() };
    for project in [of("project { name: \"Game\", namespace: Game, version: 0.1.0 }"), of("project { }"), alone] {
        let error = refused(project).expect("a list of whole numbers took a half");
        assert!(error.contains("scripts/Half.hor:3"), "{error}");
    }
    let loose = of("project { name: \"Game\", namespace: Game, version: 0.1.0, typing: loose }");
    assert_eq!(refused(loose), None);
}

/// An older game that was published into the folder, or what was built there, brings nothing with it.
#[test]
fn what_was_published_is_no_part_of_the_game() {
    let project = ScriptProject::scan(&Folder(vec![
        ("project.hor", MANIFEST),
        (".hex/old/World.hor", WORLD),
        ("dist/World.hor", WORLD),
        ("dist/mac/Game/scenes/Main.scene.hor", "scene 3d"),
        ("dist/mac/Game/scripts/Broken.hor", "func ( {"),
        ("other/project.hor", MANIFEST),
        ("other/World.hor", WORLD),
        ("scripts/Walker.hor", WALKER),
        ("scripts/World.hor", WORLD),
        ("target/World.hor", WORLD),
    ]));
    let paths: Vec<_> = project.scripts.iter().map(|script| script.path.as_str()).collect();
    assert_eq!(paths, ["scripts/Walker.hor", "scripts/World.hor"]);
    assert!(!project.is_3d, "the scene of the old game is one in 3D, this one has none");
    played(&mut GameplayHost::for_project(project, None).unwrap());
}

/// What `hidl check` calls an error is one for the player too, with the file that has it.
#[test]
fn a_name_nobody_has_is_said_with_its_file() {
    let walker: &'static str = Box::leak(WALKER.replace("ChunkSpec {", "ChunkSpek {").into_boxed_str());
    let files = vec![("project.hor", MANIFEST), ("Walker.hor", walker), ("World.hor", WORLD)];
    let error = GameplayHost::for_project(ScriptProject::scan(&Folder(files)), None).err().unwrap().to_string();
    assert!(error.contains("Walker.hor:8") && error.contains("ChunkSpek"), "{error}");
}

/// Also the strictest project gets the host's own scripts beside its own, and a file may opt out.
#[test]
fn a_game_plays_in_every_typing() {
    for typing in ["loose", "checked", "strict"] {
        for walker in [WALKER.to_owned(), format!("// Free.\nloose;\n\n{WALKER}")] {
            for engine in ["2d", "3d"] {
                let manifest = MANIFEST.replace("checked", typing);
                let mut project = ScriptProject::scan(&Folder(vec![]));
                project.manifest = manifest;
                project.is_3d = engine == "3d" && cfg!(feature = "nanite");
                let script = |path: &str, text: &str| ScriptSource::new(path, text);
                project.scripts = vec![script("Walker.hor", &walker), script("World.hor", WORLD)];
                played(
                    &mut GameplayHost::for_project(project, None).unwrap_or_else(|e| panic!("{typing} {engine} {e}")),
                );
            }
        }
    }
}

const SWITCHED: &str = r#"namespace Game;
@if(target.os == "web") func how_many(): int => 1;
@if(target.os != "web") func how_many(): int => 2;
func cheating(): bool {
    @if(config.cheats) return true;
    false
}
behaviour Switched() {
    var keys: int = 0;
    var cheats: bool = false;
    var debug: bool = false;
    on ready {
        this.keys = how_many();
        this.cheats = cheating();
        @if(profile.debug) this.debug = true;
    }
}
"#;

/// A project that says nothing about types is checked as the editor and `hidl check` do it, and so are scripts without a
/// project. `loose` has to be asked for.
#[test]
fn a_project_without_a_word_about_types_is_checked() {
    const HALF: &str = "func fill() {\n    let xs = [1, 2];\n    xs.push(0.5);\n}\n";
    let refused = |project| GameplayHost::for_project(project, None).err().map(|error| error.to_string());
    let of = |manifest| ScriptProject::scan(&Folder(vec![("project.hor", manifest), ("scripts/Half.hor", HALF)]));
    let alone = ScriptProject { scripts: vec![ScriptSource::new("scripts/Half.hor", HALF)], ..Default::default() };
    for project in [of("project { name: \"Game\", namespace: Game, version: 0.1.0 }"), alone] {
        let error = refused(project).expect("a list of whole numbers took a half");
        assert!(error.contains("scripts/Half.hor:3"), "{error}");
    }
    let loose = of("project { name: \"Game\", namespace: Game, version: 0.1.0, typing: loose }");
    assert_eq!(refused(loose), None);
}

/// A game isn't played without its namespace and its typing because of a word that is written wrong.
#[test]
fn what_is_wrong_in_the_project_is_told_like_a_mistake_in_a_script() {
    let start = |manifest| {
        let project = ScriptProject::scan(&Folder(vec![("project.hor", manifest), ("scripts/Switched.hor", SWITCHED)]));
        GameplayHost::for_project(project, None).map(drop).map_err(|error| error.to_string())
    };
    let wrong = [
        ("project {\n    name: \"Game\",\n    namespace: Game,\n    version: 0.1.0,\n    typng: checked,\n}\n", "project.hor:5: C005 "),
        ("project { name: \"Game\", namespace: Game }", "project.hor:1: R001 The project has no version"),
        ("project {\n    name: \"Game\",\n", "project.hor:"),
    ];
    for (manifest, said) in wrong {
        let error = start(manifest).expect_err(manifest);
        assert!(error.contains(said), "{manifest}: {error}");
    }
    start("project { name: \"Game\", namespace: Game, version: 0.1.0, options: { cheats: true } }").unwrap();
    // Scripts without a project need no name.
    let bare = "behaviour Bare { var ticks: int = 0; on fixed_tick(dt) { this.ticks += 1; } }";
    GameplayHost::for_project(ScriptProject::scan(&Folder(vec![("Bare.hor", bare)])), None).unwrap();
}

/// `@if(…)` leaves out what isn't for this system, for this project or for what is given away, also after a change
/// and in machine code.
#[test]
fn a_game_has_what_its_conditions_ask_for() {
    let files = |manifest, script| Folder(vec![("project.hor", manifest), ("scripts/Switched.hor", script)]);
    let start = |host: &mut GameplayHost| {
        let mut world = World::new();
        let hero = world.spawn("Hero");
        world.add(hero, ScriptBinding::new("Switched", Vec::new())).unwrap();
        world.initialize_all();
        host.step(&mut world, 1.0 / 60.0, &TickInput::default()).unwrap();
        (world, hero)
    };
    let field = |host: &GameplayHost, hero, name: &str| host.script_field(hero, "switched", name).unwrap();
    const CHEATS: &str = "project { name: \"Game\", namespace: Game, version: 0.1.0, options: { cheats: true } }";
    const FAIR: &str = "project { name: \"Game\", namespace: Game, version: 0.1.0, options: { cheats: false } }";
    // Those who make it may cheat, and those who test it have what is for looking into it.
    const BOTH: &str = "project { name: \"Game\", namespace: Game, version: 0.1.0, options: { cheats: false },
        run: { options: { cheats: true }, history: 60s }, build: { debug: true, states: true } }";
    let plays = [(CHEATS, false, true, true), (FAIR, true, false, false), (BOTH, false, true, true), (BOTH, true, false, true)];
    for (manifest, published, cheats, debug) in plays {
        let mut project = ScriptProject::scan(&files(manifest, SWITCHED));
        assert!(!project.published, "a folder is being worked on");
        project.published = published;
        let own = project.settings();
        let seconds = match (manifest == BOTH, published) {
            (_, true) => 0,
            (true, _) => 60,
            _ => 30,
        };
        assert_eq!((own.history.as_secs(), own.states), (seconds, debug));
        let mut hosts = vec![GameplayHost::for_project(project.clone(), None).unwrap()];
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            let image = build_native_image_for(&project).unwrap().image;
            hosts.push(GameplayHost::for_project_with_image(project, None, &image).unwrap());
            assert!(matches!(hosts[1].tier(), ScriptTier::Native { .. }), "{:?}", hosts[1].tier());
        }
        for host in &mut hosts {
            let (mut world, hero) = start(host);
            assert_eq!(field(host, hero, "keys"), Value::Number(2.0));
            assert_eq!(field(host, hero, "cheats"), Value::Bool(cheats));
            assert_eq!(field(host, hero, "debug"), Value::Bool(debug));
            if !published && matches!(host.tier(), ScriptTier::Vm) {
                // The other side counts after the change.
                let edit = SWITCHED
                    .replace("!= \"web\") func how_many(): int => 2;", "!= \"web\") func how_many(): int => 3;");
                let edit =
                    edit.replace("    on ready {", "    on tick(dt) { this.keys = how_many(); }\n    on ready {");
                host.reload_scripts(&mut world, &[ScriptSource::new("scripts/Switched.hor", edit)]).unwrap();
                host.step(&mut world, 1.0 / 60.0, &TickInput::default()).unwrap();
                assert_eq!(field(host, hero, "keys"), Value::Number(3.0));
            }
        }
    }
    let wrong = SWITCHED.replace("config.cheats", "config.cheets");
    let project = ScriptProject::scan(&files(FAIR, Box::leak(wrong.into_boxed_str())));
    let error = GameplayHost::for_project(project, None).err().unwrap().to_string();
    assert!(error.contains("scripts/Switched.hor:5: C005") && error.contains("'cheets'"), "{error}");
}
