//! A v2 `.scene.hor` with nested `.prefab.hor` variants, deep overrides and `remove`, loaded from a
//! project folder and run by the stock `horizon-player` binary: 120 headless ticks, then a snapshot,
//! 60 ticks, restore and 60 ticks again must produce identical snapshot bytes.
#![cfg(all(feature = "assets", feature = "tools", feature = "gameplay"))]

use std::{fs, path::PathBuf, process::Command, sync::Arc};

use horizon::{
    assets2d::{Assets2D, Registry, SceneAssets},
    components2d::{Hitbox2D, Hurtbox2D, Text2D},
    content::{ContentStore, DiskSource},
    physics2d::RigidBody2D,
    scene::World,
};

const SLIME: &str = "prefab 2d\nnamespace slime;\nentity Slime {\n tags: [enemy],\n RigidBody2D body { kind: dynamic, mass: 2.0 },\n Collider2D box { size: (16, 16) },\n Hurtbox2D hurt { size: (16, 16), layer: 2, mask: 1 },\n entity Fill { position: (0, 4), Text2D label { text: \"slime\" } },\n}\n";
const BOSS: &str = "prefab 2d\nentity Boss : prefabs.slime {\n tags: [boss],\n body.mass: 8.0,\n Fill.label.text: \"BOSS\",\n Hitbox2D claw { size: (20, 10), layer: 1, mask: 2, damage: 5, knockback: (50, 10) },\n}\n";
const ARENA: &str = "// arena\nscene 2d\nnamespace arena;\nsettings { gravity: (0, -980), clear: 0x14131b, tick_rate: 60 }\nentity Ground { position: (0, -100), RigidBody2D body { kind: static }, Collider2D box { size: (800, 20) } }\nentity BossSlime : prefabs.boss { position: (0, 60), Fill.label.text: \"Big Boss\", remove hurt }\nentity Minion : prefabs.slime { position: (30, 80), body.mass: 1.0 }\nentity Hud { CanvasLayer hud { layout: \"\", order: 3, visible: true } }\nentity Cam { Camera2D cam {} }\n";

fn project(test: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("horizon-player-v2-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("prefabs")).unwrap();
    fs::create_dir_all(root.join("scenes")).unwrap();
    fs::write(root.join("prefabs/slime.prefab.hor"), SLIME).unwrap();
    fs::write(root.join("prefabs/boss.prefab.hor"), BOSS).unwrap();
    fs::write(root.join("scenes/arena.scene.hor"), ARENA).unwrap();
    root
}

#[test]
fn nested_prefab_overrides_apply_to_the_world() {
    let root = project("overrides");
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(
        DiskSource::with_root(root.clone()),
    ))));
    let scope = SceneAssets::new(&assets, "scenes/arena.scene.hor");
    let scene = scope.scene_spec("scenes/arena.scene.hor").unwrap();
    let mut world = World::new();
    let report = scene.apply_with(&mut world, &Registry::standard(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");

    let boss = world.find("BossSlime").unwrap();
    assert_eq!(world.get::<RigidBody2D>(boss).unwrap().mass, 8.0);
    assert!(world.get::<Hitbox2D>(boss).unwrap().bounds.active);
    assert!(world.get::<Hurtbox2D>(boss).is_none(), "`remove hurt` suppresses the inherited hurtbox");
    let label = world.find("BossSlime").and_then(|id| world.children_of(id)).unwrap()[0];
    assert_eq!(world.get::<Text2D>(label).unwrap().text, "Big Boss");

    let minion = world.find("Minion").unwrap();
    assert_eq!(world.get::<RigidBody2D>(minion).unwrap().mass, 1.0);
    assert!(world.get::<Hurtbox2D>(minion).is_some());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn player_replays_snapshot_byte_for_byte() {
    let root = project("replay");
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .args(["--project"])
        .arg(&root)
        .args(["--scene", "scenes/arena.scene.hor", "--headless-ticks", "120", "--verify-replay", "60"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("loaded 7 entities and ran 120 headless ticks"), "{stdout}");
    assert!(stdout.contains("replay verified over 60 ticks"), "{stdout}");
    let _ = fs::remove_dir_all(root);
}

/// `quit()` lets the tick run to its end, and then the program ends without an error.
#[cfg(feature = "scripting")]
#[test]
fn a_script_ends_the_program() {
    let root = project("quit");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("project.hor"), "project { name: \"Quit\", namespace: Quit, version: 0.1.0, typing: loose }").unwrap();
    fs::write(root.join("scenes/quit.scene.hor"), "scene 2d\nentity One { Quitter quitter {} }\n").unwrap();
    let script = r#"
behaviour Quitter {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if this.ticks == 5 { quit(); println("bye"); }
        println($"end of {this.ticks}");
    }
    on destroy { println("destroyed"); }
}
"#;
    fs::write(root.join("scripts/Quitter.hor"), script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .arg("--project")
        .arg(&root)
        .args(["--scene", "scenes/quit.scene.hor", "--headless-ticks", "120"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("bye\nend of 5\n") && !stdout.contains("end of 6"), "{stdout}");
    // Nothing is destroyed when the window is closed either.
    assert!(!stdout.contains("destroyed"), "{stdout}");
    assert!(stdout.contains("ran 5 headless ticks"), "{stdout}");
    let _ = fs::remove_dir_all(root);
}

/// The line before a fault is the one that somebody who looks for it needs, in both ticks.
#[cfg(feature = "scripting")]
#[test]
fn what_a_script_prints_before_a_fault_is_shown() {
    for hook in ["fixed_tick", "tick"] {
        let root = std::env::temp_dir().join(format!("horizon-player-v2-{}-fault-{hook}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("scenes")).unwrap();
        fs::create_dir_all(root.join("scripts")).unwrap();
        // On one line, as it may stand there too.
        let project = "project { name: \"Fault\", entry_scene: \"scenes/fault.scene.hor\" }";
        fs::write(root.join("project.hor"), project).unwrap();
        fs::write(root.join("scenes/fault.scene.hor"), "scene 2d\nentity One { Faulty faulty {} }\n").unwrap();
        let script = format!(
            r#"
behaviour Faulty {{
    var ticks: int = 0;
    on {hook}(dt) {{
        this.ticks += 1;
        println($"tick {{this.ticks}}");
        if this.ticks == 3 {{
            println("just before");
            let one = [1];
            println($"{{one[7]}}");
        }}
    }}
}}
"#
        );
        fs::write(root.join("scripts/Faulty.hor"), script).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
            .arg("--project")
            .arg(&root)
            .args(["--headless-ticks", "10"])
            .output()
            .unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(stderr.contains("script fault: tick 3"), "{hook}: {stdout}\n{stderr}");
        assert!(stdout.contains("tick 1\ntick 2\ntick 3\njust before\n"), "{hook}: {stdout}\n{stderr}");
        // A server that builds a game sees by the number that something went wrong.
        assert_eq!(output.status.code(), Some(1), "{hook}: {stdout}\n{stderr}");
        let _ = fs::remove_dir_all(root);
    }
}

/// With an empty cache the ground is cooked first, which takes longer than all of these ticks.
#[cfg(all(feature = "nanite", feature = "scripting"))]
#[test]
fn a_headless_game_waits_for_the_ground_to_stand_on() {
    use std::fmt::Write;

    let root = std::env::temp_dir().join(format!("horizon-player-v2-{}-ground", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let cells = 150;
    let mut ground = String::new();
    for i in 0..(cells + 1) * (cells + 1) {
        let (x, z) = ((i % (cells + 1)) as f32, (i / (cells + 1)) as f32);
        writeln!(ground, "v {} {} {}", x - 75.0, (x * 0.7).sin() * (z * 0.5).cos() * 0.1, z - 75.0).unwrap();
    }
    for i in (0..cells * (cells + 1)).filter(|i| i % (cells + 1) != cells) {
        let (a, b) = (i + 1, i + cells + 2);
        writeln!(ground, "f {a} {b} {} {}", b + 1, a + 1).unwrap();
    }
    let scene = "scene 3d
        entity Ground { Mesh3D mesh { asset: \"models/ground.obj\" }, Collider3D hull { shape: mesh } }
        entity Ball { position: (0, 2, 0), RigidBody3D body {}, Collider3D hull { shape: sphere }, Says says {} }
        entity Eye { position: (0, 3, 9), Camera3D camera {} }";
    let script = "namespace Test;
        behaviour Says() {
            var ticks: int = 0;
            on fixed_tick(dt) {
                this.ticks += 1;
                if (this.ticks == 200) print($\"stands: {me.position.y > 0.0}\");
            }
        }";
    for (file, text) in [("models/ground.obj", &*ground), ("scenes/Main.scene.hor", scene), ("scripts/Says.hor", script)] {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .env("HORIZON_COOK_CACHE", root.join("cache"))
        .arg("--project")
        .arg(&root)
        .args(["--scene", "scenes/Main.scene.hor", "--headless-ticks", "200"])
        .output()
        .unwrap();
    let (said, errors) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}\n{errors}");
    assert!(format!("{said}{errors}").contains("stands: true"), "{said}\n{errors}");
    assert!(said.contains("ran 200 headless ticks"), "{said}");
    let _ = fs::remove_dir_all(root);
}

/// `--from` puts whoever plays at a marker, also one inside another entity, and before the first tick of a script.
#[cfg(feature = "scripting")]
#[test]
fn a_game_begins_from_a_marker() {
    let root = project("from");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("project.hor"), "project { name: \"From\", namespace: From, version: 0.1.0, typing: loose, tags: [player, late] }").unwrap();
    let scene = "scene 2d\nentity Hero { tags: [late, player], position: (1, 2), Says says {} }\nentity Yard { position: (100, 0), entity North { position: (20, 5) } }\n";
    fs::write(root.join("scenes/from.scene.hor"), scene).unwrap();
    let script = "behaviour Says { var ticks: int = 0; on fixed_tick(dt) { this.ticks += 1; if (this.ticks == 1) println($\"at {me.position.x} {me.position.y}\"); } }";
    fs::write(root.join("scripts/Says.hor"), script).unwrap();
    let play = |from: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
            .arg("--project")
            .arg(&root)
            .args(["--scene", "scenes/from.scene.hor", "--headless-ticks", "5"])
            .args(from)
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8_lossy(&said).into_owned()).concat();
        assert!(output.status.success(), "{said}");
        said
    };
    assert!(play(&[]).contains("at 1 2"));
    let said = play(&["--from", "Yard.North"]);
    assert!(said.contains("at 120 5"), "{said}");
    let said = play(&["--from", "Yard.South"]);
    assert!(said.contains("at 1 2") && said.contains("'Yard.South' not found"), "{said}");
    let _ = fs::remove_dir_all(root);
}

/// A menu goes to a level and the level goes back, each with its own world, ticks and gravity.
#[cfg(feature = "scripting")]
#[test]
fn a_script_goes_from_scene_to_scene() {
    let root = project("scenes");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("project.hor"), "project { name: \"Scenes\", namespace: Scenes, version: 0.1.0, typing: loose }").unwrap();
    fs::write(root.join("scenes/menu.scene.hor"), "scene 2d\nentity Menu { Menu menu {} }\n").unwrap();
    let level = "scene 2d\nsettings { tick_rate: 120 }\nentity Hero { Level level {} }\nentity Rock {}\n";
    fs::write(root.join("scenes/level.scene.hor"), level).unwrap();
    let script = r#"
var visits = 0;
behaviour Menu {
    var ticks: int = 0;
    on ready { visits += 1; println($"menu {visits}"); }
    on fixed_tick(dt) {
        this.ticks += 1;
        if visits == 2 { quit(); }
        else if this.ticks == 3 { change_scene(scenes.level); println("asked"); }
        else if this.ticks > 3 { println("one tick too many"); }
    }
    on destroy { println("menu gone"); }
    on quit { println($"bye after {visits}"); }
}
behaviour Level {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if this.ticks == 1 { println($"level in steps of {dt < 0.01}"); }
        if this.ticks == 2 { change_scene(scenes.menu, fade: 0s); }
    }
    on destroy { println("level gone"); }
    on quit { println("the level has nothing to say"); }
}
"#;
    fs::write(root.join("scripts/Game.hor"), script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .arg("--project")
        .arg(&root)
        .args(["--scene", "scenes/menu.scene.hor", "--headless-ticks", "400"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    let said: Vec<&str> = stdout.lines().filter(|line| !line.starts_with("scripts:") && !line.starts_with("loaded")).collect();
    let wanted = ["menu 1", "asked", "menu gone", "level in steps of true", "level gone", "menu 2", "bye after 2"];
    assert_eq!(said, wanted, "{stdout}");
    let _ = fs::remove_dir_all(root);
}

/// The scene goes on without what one of its entities lacks, and the program says what that is.
#[cfg(feature = "scripting")]
#[test]
fn a_missing_picture_in_the_first_scene_does_not_end_the_game() {
    let root = project("missing");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("project.hor"), "project { name: \"Missing\", namespace: Missing, version: 0.1.0, typing: loose }").unwrap();
    let scene = "scene 2d\nentity Tree { Sprite2D look { asset: \"art/no_tree.png\" } }\nentity One { Counter counter {} }\n";
    fs::write(root.join("scenes/missing.scene.hor"), scene).unwrap();
    let script = "behaviour Counter {\n    var ticks: int = 0;\n    on fixed_tick(dt) {\n        this.ticks += 1;\n        if this.ticks == 5 { println(\"still here\"); }\n    }\n}\n";
    fs::write(root.join("scripts/Counter.hor"), script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .arg("--project")
        .arg(&root)
        .args(["--scene", "scenes/missing.scene.hor", "--headless-ticks", "10"])
        .output()
        .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success() && stdout.contains("still here"), "{stdout}\n{stderr}");
    let said: Vec<&str> = stderr.lines().filter(|line| line.contains("no_tree.png")).collect();
    assert!(matches!(said[..], [line] if line.starts_with("horizon-player: Tree")), "{stderr}");
    // It is a sentence and not what Rust prints of its own values.
    assert!(!stderr.contains("SpawnReport") && !stderr.contains("scene application failed"), "{stderr}");
    let _ = fs::remove_dir_all(root);
}

/// A game that runs with `--watch`, and what it says.
#[cfg(feature = "scripting")]
struct Watched {
    game: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
    said: Vec<String>,
}

#[cfg(feature = "scripting")]
impl Watched {
    fn start(root: &std::path::Path) -> Self {
        use std::{io::{BufRead, BufReader, Read}, process::Stdio, sync::mpsc::channel};
        let mut game = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
            .arg("--project")
            .arg(root)
            .args(["--headless-ticks", "4000000000", "--watch"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (told, lines) = channel();
        let (out, err) = (game.stdout.take().unwrap(), game.stderr.take().unwrap());
        for stream in [Box::new(out) as Box<dyn Read + Send>, Box::new(err)] {
            let told = told.clone();
            std::thread::spawn(move || {
                BufReader::new(stream).lines().map_while(Result::ok).for_each(|line| drop(told.send(line)));
            });
        }
        Self { game, lines, said: vec![] }
    }

    /// Waits for a line with `text` in it.
    fn says(&mut self, text: &str) -> String {
        loop {
            let Ok(line) = self.lines.recv_timeout(std::time::Duration::from_secs(60)) else {
                panic!("nobody said {text:?}, but\n{}", self.said.join("\n"));
            };
            self.said.push(line.clone());
            if line.contains(text) {
                return line;
            }
        }
    }
}

#[cfg(feature = "scripting")]
impl Watched {
    /// Waits for lines with these texts, whichever comes first. What scripts print and what the player says go through
    /// two pipes.
    fn says_all(&mut self, texts: &[&str]) {
        let mut left = texts.to_vec();
        while !left.is_empty() {
            let line = self.says("");
            left.retain(|text| !line.contains(text));
        }
    }
}

#[cfg(feature = "scripting")]
impl Drop for Watched {
    fn drop(&mut self) {
        let _ = self.game.kill();
        let _ = self.game.wait();
    }
}

/// `hidl run` promises it: what is saved while a game runs changes that game, and what can't is said.
#[cfg(feature = "scripting")]
#[test]
fn saved_files_come_into_a_game_that_runs() {
    let root = project("watch");
    fs::create_dir_all(root.join("scripts")).unwrap();
    let project = "project { name: \"Watched\", namespace: Watched, version: 0.1.0, entry_scene: \"scenes/watch.scene.hor\" }";
    fs::write(root.join("project.hor"), project).unwrap();
    fs::write(root.join("scenes/watch.scene.hor"), "scene 2d\nentity One { Counter counter {} }\n").unwrap();
    let save = |file: &str, text: &str| fs::write(root.join(file), text).unwrap();
    // `told` has the number of the script that spoke last, so that each speaks once.
    let script = |number: u32, says: &str| {
        format!(
            "namespace Watched;\n\nbehaviour Counter {{\n    var ticks: int = 0;\n    var told: int = 0;\n    on fixed_tick(dt) {{\n        \
             this.ticks += 1;\n        if this.told < {number} {{\n            this.told = {number};\n            {says}\n        }}\n    }}\n}}\n"
        )
    };
    save("scripts/Counter.hor", &script(1, "println(\"the first\");"));
    let mut game = Watched::start(&root);
    game.says("the first");

    // A mistake changes nothing, and is told with its line.
    save("scripts/Counter.hor", &script(2, "println(word(this.ticks));"));
    game.says("Not reloaded: script compilation failed:");
    assert!(game.says("scripts/Counter.hor:10").contains("word"));
    game.says("The game continues with the previous scripts");

    // A new file makes it right, and what the game has reached stays.
    save("scripts/Words.hor", "namespace Watched;\n\nfunc word(ticks: int): text {\n    return ticks > 1 ? \"kept\" : \"lost\";\n}\n");
    game.says_all(&["Reloaded scripts/Words.hor", "kept"]);

    // The same line may fail before and after, and both are told.
    let fails = "let one = [1]; println($\"{one[7]}\");";
    for number in [3, 4] {
        save("scripts/Counter.hor", &script(number, fails));
        game.says_all(&["Reloaded scripts/Counter.hor", "scripts/Counter.hor:10"]);
    }

    // An editor may write a new file and give it the name of the old one.
    save("scripts/Counter.tmp", &script(5, "println(\"renamed\");"));
    fs::rename(root.join("scripts/Counter.tmp"), root.join("scripts/Counter.hor")).unwrap();
    game.says("renamed");

    // What the game can't take is said too.
    save("scenes/watch.scene.hor", "scene 2d\nentity One { Counter counter {} }\nentity Two {}\n");
    game.says("Changes in scenes/watch.scene.hor take effect the next time the scene is loaded");
    save("project.hor", &project.replace("0.1.0", "0.2.0"));
    game.says("Changes in project.hor take effect after a restart");

    save("scripts/Counter.hor", &script(6, "quit();"));
    game.says("ran ");
    assert!(game.game.wait().unwrap().success(), "{}", game.said.join("\n"));
    drop(game);
    let _ = fs::remove_dir_all(root);
}

/// Hex and a debugger save files themselves.
#[cfg(feature = "scripting")]
#[test]
fn only_a_project_without_an_editor_is_watched() {
    for more in [&["--dap"][..], &["--bridge", "nothing"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
            .args(["--project", ".", "--watch"])
            .args(more)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--watch requires --project"), "{output:?}");
    }
}
