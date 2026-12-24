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

const SLIME: &str = "prefab 2d\nnamespace slime;\nentity Slime {\n tag: enemy,\n RigidBody2D body { kind: dynamic, mass: 2.0 },\n Collider2D box { size: (16, 16) },\n Hurtbox2D hurt { size: (16, 16), layer: 2, mask: 1 },\n entity Fill { at: (0, 4), Text2D label { text: \"slime\" } },\n}\n";
const BOSS: &str = "prefab 2d\nentity Boss : prefabs.slime {\n tag: boss,\n body.mass: 8.0,\n Fill.label.text: \"BOSS\",\n Hitbox2D claw { size: (20, 10), layer: 1, mask: 2, damage: 5, knockback: (50, 10) },\n}\n";
const ARENA: &str = "// arena\nscene 2d\nnamespace arena;\nsettings { gravity: (0, -980), clear: 0x14131b, tick_rate: 60 }\nentity Ground { at: (0, -100), RigidBody2D body { kind: static }, Collider2D box { size: (800, 20) } }\nentity BossSlime : prefabs.boss { at: (0, 60), Fill.label.text: \"Big Boss\", remove hurt }\nentity Minion : prefabs.slime { at: (30, 80), body.mass: 1.0 }\nentity Hud { CanvasLayer hud { layout: \"\", order: 3, visible: true } }\nentity Cam { Camera2D cam {} }\n";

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
    fs::write(root.join("project.hor"), "project { name: \"Quit\" }").unwrap();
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

/// A menu goes to a level and the level goes back, each with its own world, ticks and gravity.
#[cfg(feature = "scripting")]
#[test]
fn a_script_goes_from_scene_to_scene() {
    let root = project("scenes");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("project.hor"), "project { name: \"Scenes\" }").unwrap();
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
