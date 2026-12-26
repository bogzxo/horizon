//! A test of a game in one of its scenes, `@scene(scenes.Level) func test_door(): bool { … }`, as `hidl test` starts it: the
//! stock player without a window, which says on its standard output how the test went.
#![cfg(all(feature = "scripting", feature = "assets", feature = "tools", feature = "gameplay"))]

use std::{fs, path::PathBuf, process::Command, sync::atomic::AtomicU32, sync::atomic::Ordering};

use serde_json::{Value, json};

const LEVEL: &str = "scene 2d
settings { gravity: (0, 0), tick_rate: 60 }
entity Hero { position: (0, 0), Hero hero {} }
entity Door { position: (100, 0), Door door {} }
";
const GAME: &str = r#"namespace Doors;
behaviour Hero(speed: f32 = 60) {
    var jumps: int = 0;
    var held: int = 0;
    var way: f32 = 0;
    on fixed_tick(dt) {
        if input.pressed(jump) { this.jumps += 1; }
        if input.held(jump) { this.held += 1; }
        this.way = input.axis(move_x);
        me.position.x += input.axis(move_x) * this.speed * dt;
    }
}
behaviour Door {
    var is_open: bool = false;
    func open(way: int) {
        if way == 0 { throw "the door is stuck"; }
        this.is_open = true;
    }
    func slam() { let none = 0; println(1 / none); }
    async func creak() { await 100ms; throw "it creaks"; }
}
thread func far_away(): int {
    var sum = 0;
    for i in 0..200_000 { sum += i % 7; }
    return sum;
}
"#;

/// The body of the test `name` in the scene `Level`.
fn test(name: &str, body: &str) -> String {
    format!("@scene(scenes.Level)\nfunc {name}(): bool {{\n{body}\n}}\n")
}

/// Runs one test with these lines in it, and gives what the player said last and what it printed besides.
fn run_with(body: &str, limit: &str) -> (Value, String) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("horizon-scene-tests-{}-{count}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (file, text) in [
        ("project.hor", "project { name: \"Doors\", namespace: Doors, version: 0.1.0, entry_scene: \"scenes/Level.scene.hor\" }".into()),
        ("scenes/Level.scene.hor", LEVEL.into()),
        ("scenes/Cellar.scene.hor", "scene 2d\nentity Lamp {}\n".into()),
        ("scripts/Game.hor", GAME.into()),
        // The other tests of a project don't run.
        ("scripts/Tests.hor", format!("namespace Doors;\n{}{}", test("test_one", body), test("test_other", "return false;"))),
    ] {
        let path: PathBuf = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .arg("--project")
        .arg(&root)
        .args(["--scene", "scenes/Level.scene.hor", "--scene-test", "test_one", "--test-limit", limit])
        .output()
        .unwrap();
    let (out, err) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"));
    let said: Vec<Value> = out.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    assert_eq!(said.len(), 2, "{out}\n{err}");
    assert_eq!(said[0], json!({ "began": true }));
    let passed = said[1]["result"] == "passed";
    assert_eq!(output.status.success(), passed, "{out}\n{err}");
    assert!(!root.join(".hex").exists(), "a test saves nothing");
    let _ = fs::remove_dir_all(&root);
    (said[1].clone(), err)
}

fn run(body: &str) -> (Value, String) {
    run_with(body, "60s")
}

/// Whether the test passed. Otherwise it says why not.
fn passes(body: &str) -> u64 {
    let (said, err) = run(body);
    assert_eq!(said["result"], "passed", "{body}\n{said}\n{err}");
    said["ticks"].as_u64().unwrap()
}

/// Why a test failed, and the script and the line where.
fn fails(body: &str, limit: &str) -> (String, Value) {
    let (said, err) = run_with(body, limit);
    assert_eq!(said["result"], "failed", "{body}\n{said}\n{err}");
    (said["reason"].as_str().unwrap().to_owned(), said["at"].clone())
}

#[test]
fn a_test_plays_for_the_player() {
    // What is pressed is there with the next tick, and once.
    passes(
        "let hero = scene.Hero.hero;
        input.press(jump);
        await 10fr;
        input.release(jump);
        await 5fr;
        if hero.jumps != 1 || hero.held != 10 { throw $\"{hero.jumps} jumps, held for {hero.held}\"; }
        return true;",
    );
    // One that goes down and up between two ticks counts as well.
    passes(
        "let hero = scene.Hero.hero;
        for i in 0..3 { input.press(jump); input.release(jump); await 1fr; }
        await 2fr;
        if hero.jumps != 3 || hero.held != 0 { throw $\"{hero.jumps} jumps, held for {hero.held}\"; }
        return true;",
    );
    passes(
        "input.press(move_x, -0.5);
        await 1s;
        let way = scene.Hero.hero.way;
        input.release(move_x);
        await 2fr;
        let x = scene.Hero.position.x;
        if way != -0.5 || x > -29 || x < -31 || scene.Hero.hero.way != 0 { throw $\"at {x}, pushed {way}\"; }
        return true;",
    );
}

/// `await 2s` is as many ticks as the scene has in it, run as fast as the computer can.
#[test]
fn time_is_that_of_the_game() {
    let ticks = passes("await 2s; return true;");
    assert!((120..=122).contains(&ticks), "{ticks}");
    // What a worker does is there with the next tick, in every run.
    let ticks = passes("for i in 0..20 { if await far_away() <= 0 { return false; } } return true;");
    assert!((20..=42).contains(&ticks), "{ticks}");
    assert_eq!(ticks, passes("for i in 0..20 { if await far_away() <= 0 { return false; } } return true;"));
}

#[test]
fn chance_and_what_was_saved_are_the_same_in_every_run() {
    let body = "let kept = load(\"best\");
        save(\"best\", 5);
        println($\"chance {random.int(0, 1_000_000)}, {kept == null}, {load(\"best\")}\");
        return true;";
    let (one, two) = (run(body), run(body));
    assert_eq!((one.0["result"].as_str(), &one.1), (Some("passed"), &two.1));
    assert!(one.1.contains("chance ") && one.1.contains(", true, 5\n"), "{}", one.1);
}

#[test]
fn a_test_says_why_it_failed_and_where() {
    let line = |file: &str, line: u32| json!({ "file": file, "line": line });
    let tests = "scripts/Tests.hor";
    let thrown = fails("let n = 3;\nif n != 1 { throw $\"{n} doors, not 1\"; }\nreturn true;", "60s");
    assert_eq!(thrown, ("3 doors, not 1".into(), line(tests, 5)));
    let after = fails("await 5fr;\nscene.Door.door.open(0);\nreturn true;", "60s");
    assert_eq!(after, ("the door is stuck".into(), line("scripts/Game.hor", 16)));
    let (why, at) = fails("scene.Door.door.slam();\nreturn true;", "60s");
    assert!(at == line("scripts/Game.hor", 19) && !why.starts_with('V'), "{why} {at}");
    let (why, at) = fails("return scene.Door.door.is_open;", "60s");
    assert!(at.is_null() && why.starts_with("returned false. `throw"), "{why}");
    // Nobody waits for it, so a game would go on.
    let (why, _) = fails("scene.Door.door.creak();\nawait 1s;\nreturn true;", "60s");
    assert!(why.contains("it creaks"), "{why}");
}

/// By the time of the game and by that of the computer.
#[test]
fn a_test_that_does_not_end_fails_at_its_line() {
    let at = |line: u32| json!({ "file": "scripts/Tests.hor", "line": line });
    assert_eq!(fails("var n = 0;\nawait 700ms;\nreturn true;", "500ms"), ("not done after 0.5 s, it waits".into(), at(5)));
    // A tick that has run so much would never end, and that is known long before the time is over.
    let (why, place) = fails("var n = 0;\nwhile n >= 0 { n = 1 - n; }\nreturn true;", "60s");
    assert_eq!((why.as_str(), place), ("Step budget of 100000000 instructions exceeded: is there an infinite loop?", at(5)));
    // One that has long to do with little of a script takes its time.
    let sorts = "let all: list<int> = []; for i in 0..100_000 { all.push(i * 7919 % 100_003); }\nwhile all.length > 0 { core.list.sort(all); }\nreturn true;";
    let (why, place) = fails(sorts, "500ms");
    assert_eq!((why.as_str(), place), ("not done after 0.5 s, it runs", at(5)));
    passes("await 400ms; return true;");
}

#[test]
fn a_test_ends_with_its_scene_and_its_game() {
    let (why, _) = fails("change_scene(scenes.Cellar);\nawait 1s;\nreturn true;", "60s");
    assert!(why.starts_with("the game went to another scene before the test was over"), "{why}");
    let (why, _) = fails("quit();\nawait 1s;\nreturn true;", "60s");
    assert_eq!(why, "the game ended before the test was over");
    // It is over with the same tick.
    passes("change_scene(scenes.Cellar); return true;");
}

#[test]
fn a_test_that_is_not_there_is_said() {
    let said = |args: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_horizon-player")).args(args).output().unwrap();
        assert!(!done.status.success());
        String::from_utf8_lossy(&done.stderr).into_owned()
    };
    let game = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/gameplay_fixture");
    assert!(said(&["--project", game, "--scene-test", "test_one"]).contains("--scene-test requires --scene"));
}
