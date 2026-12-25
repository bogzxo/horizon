//! `save` and `load`: what a game keeps for the next time it is played.
#![cfg(feature = "scripting")]

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use horizon::{
    assets2d::SceneSpec,
    gameplay::{GameplayHost, ProjectFiles, ScriptProject, ScriptSource, TickInput, build_native_image_for},
    scene::World,
};

const DT: f32 = 1.0 / 60.0;
const SCENE: &str = "scene 2d\nentity Hero { Test test {} }\n";

struct Files(BTreeMap<String, String>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let found = self.0.get(path).map(|text| text.clone().into_bytes());
        found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
}

/// A folder of the test's own, which is gone afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("horizon-saves-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Self(folder)
    }

    fn file(&self) -> PathBuf {
        self.0.join("save.json")
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap_or_default()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Game {
    host: GameplayHost,
    world: World,
}

impl Game {
    fn new(file: &Path, script: &str) -> Self {
        Self::of(file, script, false)
    }

    fn of(file: &Path, script: &str, native: bool) -> Self {
        let files = [
            ("project.hor", "project { name: \"Kept\", namespace: Kept, version: 1.0.0, typing: strict }"),
            ("scenes/main.scene.hor", SCENE),
            ("scripts/Test.hor", script),
        ];
        let files = Files(files.map(|(path, text)| (path.to_owned(), text.to_owned())).into());
        let mut project = ScriptProject::scan(&files);
        project.saves = Some(file.to_owned());
        let host = match native {
            true => {
                let image = build_native_image_for(&project).unwrap();
                GameplayHost::for_project_with_image(project, None, &image.image).unwrap()
            }
            false => GameplayHost::for_project(project, None).unwrap_or_else(|e| panic!("{e}")),
        };
        let mut world = World::new();
        let report = SceneSpec::parse(SCENE).unwrap().apply(&mut world, host.registry());
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        Self { host, world }
    }

    /// Plays `ticks` and gives what was said, with the fault, if there was one.
    fn play(&mut self, ticks: usize) -> String {
        let fault = (0..ticks).find_map(|_| self.host.step(&mut self.world, DT, &TickInput::default()).err());
        let fault = fault.map(|fault| format!("fault: {}\n", fault.message));
        self.host.take_output() + &fault.unwrap_or_default()
    }

    fn end(mut self) -> String {
        self.host.end_game(&mut self.world, Duration::from_secs(1));
        self.host.take_output()
    }
}

/// The script of one behaviour that does `body` in its first tick.
fn once(body: &str) -> String {
    format!("namespace Kept;\nbehaviour Test() {{\n    on ready {{\n{body}\n    }}\n}}\n")
}

const FIRST: &str = r#"
namespace Kept;
struct Best { name: text, points: int }
struct Progress { level: int = 1, best: list<Best> = [], music: bool = true }

behaviour Test() {
    on ready {
        println(load("progress") == null);
        let progress: Progress = load("progress") ?? Progress { };
        println(progress.level);
        save("progress", progress with { level: 3, best: [Best { name: "Ann", points: 12 }] });
        save("time", 1500ms);
        save("place", vec2(1, 2));
        save("words", new { hello: "hallo" });
        save("gone", 1);
        save("gone", null);
        let again: Progress? = load("progress");
        println(again?.level);
    }
    on quit { save("last", "bye"); }
}
"#;

const SECOND: &str = r#"
namespace Kept;
struct Best { name: text, points: int }
struct Progress { level: int = 1, best: list<Best> = [], music: bool = true, lives: int = 5 }
let last: text = load("last") ?? "nobody";

behaviour Test() {
    on ready {
        let progress: Progress = load("progress") ?? Progress { };
        println($"{progress.level} {progress.best[0].name} {progress.best[0].points} {progress.lives}");
        let time: duration = load("time") ?? 0s;
        println(time + 500ms);
        let place: vec2 = load("place") ?? vec2(0, 0);
        println($"{place} {load("words").hello}");
        println(load("gone") == null);
        println(last);
        let wrong: int = load("progress") ?? 7;
        println(wrong);
    }
}
"#;

#[test]
fn a_game_finds_what_it_kept() {
    let folder = Folder::new("found");
    for native in [false, true] {
        let _ = fs::remove_file(folder.file());
        let mut game = Game::of(&folder.file(), FIRST, native);
        assert_eq!(game.play(3), "true\n1\n3\n", "native {native}");
        assert_eq!(game.end(), "");
        let mut game = Game::of(&folder.file(), SECOND, native);
        assert_eq!(game.play(3), "3 Ann 12 5\n2000ms\nvec2(1, 2) hallo\ntrue\nbye\n7\n", "native {native}, {}", folder.text());
    }
}

#[test]
fn it_is_written_behind_the_ticks_and_not_for_each_of_them() {
    let folder = Folder::new("written");
    let script = "namespace Kept;\nbehaviour Test() { var n = 0;\n    on fixed_tick(dt) { this.n += 1; save(\"n\", this.n); }\n}\n";
    let mut game = Game::new(&folder.file(), script);
    game.play(1);
    let begun = std::time::Instant::now();
    while folder.text().is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(5), "nothing is written while the game runs");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(folder.text(), "{\n\"n\": 1\n}\n");
    // Somebody who writes in every tick waits for the second to be over.
    if begun.elapsed() < Duration::from_millis(500) {
        game.play(5);
        assert_eq!(folder.text(), "{\n\"n\": 1\n}\n");
    }
    // Without a word that the game ends, it is there all the same.
    game.play(4);
    drop(game);
    assert!(folder.text().contains(": 6") || folder.text().contains(": 10"), "{}", folder.text());
}

#[test]
fn a_damaged_file_is_put_aside() {
    let folder = Folder::new("damaged");
    fs::create_dir_all(&folder.0).unwrap();
    for number in 1..3 {
        fs::write(folder.file(), "{ \"level\": 3, \"na").unwrap();
        let mut game = Game::new(&folder.file(), &once("println(load(\"level\") ?? 0); save(\"level\", 1);"));
        let said = game.play(1);
        let aside = folder.0.join(format!("save.damaged-{number}.json"));
        assert!(said.starts_with("The game's save is damaged. It is now "), "{said}");
        assert!(said.ends_with("without it.\n0\n") && said.contains(&aside.display().to_string()), "{said}");
        assert_eq!(fs::read_to_string(aside).unwrap(), "{ \"level\": 3, \"na");
        game.end();
        assert_eq!(folder.text(), "{\n\"level\": 1\n}\n");
    }
}

#[test]
fn what_cannot_be_kept_is_refused() {
    let folder = Folder::new("refused");
    let line = |value: &str| format!("keep({value});\n}}\nfunc keep(value: dynamic) {{ save(\"a\", value);");
    for (body, said) in [
        (line("me"), "an entity or a part of one"),
        (line("[1, new { who: me }]"), "an entity or a part of one"),
        (line("(x: int) => x"), "a function"),
        (line("new { f: (x: int) => x }"), "a function"),
    ] {
        let text = Game::new(&folder.file(), &once(&body)).play(2);
        assert!(text.contains(&format!("save can't keep {said}")), "{body}: {text}");
    }
    let host = |script: &str| {
        let sources = vec![ScriptSource::new("scripts/Test.hor", script)];
        GameplayHost::for_project(ScriptProject { scripts: sources, ..ScriptProject::default() }, None)
    };
    for (body, said) in [
        ("save(\"a\", (x: int) => x);", "`save` can't keep a function."),
        ("save(\"a\", this);", "`save` can't keep an object of a class."),
        ("let n: int = load(\"n\");", "`load` gives `null` if nothing was saved, so the type is `int?`"),
        ("save(\"a\");", ""),
    ] {
        let Err(error) = host(&once(body)) else { panic!("{body} is taken") };
        assert!(error.to_string().contains(said), "{body}: {error}");
    }
}

#[test]
fn a_disk_that_takes_nothing_does_not_end_the_game() {
    let folder = Folder::new("full");
    fs::create_dir_all(folder.0.parent().unwrap()).unwrap();
    // A file stands where the folder should be.
    fs::write(&folder.0, "").unwrap();
    let mut game = Game::new(&folder.file(), &once("save(\"a\", 1);\nprintln(load(\"a\"));"));
    let said = game.play(1) + &game.end();
    assert!(said.starts_with("1\nThe game could not be saved. "), "{said}");
    let _ = fs::remove_file(&folder.0);
}

#[test]
fn going_back_takes_it_along_and_writes_nothing() {
    let folder = Folder::new("back");
    let script = "namespace Kept;\nbehaviour Test() { var n = 0; var seen: dynamic = null;\n    on fixed_tick(dt) { this.n += 1; if this.n < 5 { this.seen = load(\"n\"); save(\"n\", this.n); } }\n}\n";
    let mut game = Game::new(&folder.file(), script);
    game.host.record_history(64);
    game.play(10);
    let hero = game.world.find("Hero").unwrap();
    let begun = std::time::Instant::now();
    while !folder.text().contains("4") {
        assert!(begun.elapsed() < Duration::from_secs(5), "{}", folder.text());
        std::thread::sleep(Duration::from_millis(20));
        game.play(1);
    }
    let first = game.host.tick() - 3;
    game.host.rewind_to_tick(&mut game.world, first).unwrap();
    let _ = hero;
    game.play(3);
    game.end();
    assert_eq!(folder.text(), "{\n\"n\": 4\n}\n");
}

#[test]
fn a_script_may_have_a_save_of_its_own() {
    let folder = Folder::new("own");
    let own = "namespace Kept;\nfunc save(n: int): int => n + 1;\nbehaviour Test() {\n    func load(): int => 5;\n    on ready { println(save(1)); println(this.load()); }\n}\n";
    assert_eq!(Game::new(&folder.file(), own).play(1), "2\n5\n");
}

#[test]
fn an_old_state_costs_the_player_nothing() {
    let folder = Folder::new("states");
    let script = "namespace Kept;\nbehaviour Test() { var n = 0;\n    on fixed_tick(dt) { this.n += 1; save(\"n\", this.n); }\n}\n";
    let mut game = Game::new(&folder.file(), script);
    game.host.allow_states(true);
    game.play(5);
    game.host.save_state(&mut game.world, "early").unwrap();
    game.play(20);
    game.host.load_state(&mut game.world, "early").unwrap();
    let said = game.play(5);
    assert_eq!(said.matches("no saves").count(), 1, "{said}");
    game.host.load_state(&mut game.world, "early").unwrap();
    assert_eq!(game.play(5), "", "it is said once");
    game.end();
    assert_eq!(folder.text(), "{\n\"n\": 25\n}\n");
}
