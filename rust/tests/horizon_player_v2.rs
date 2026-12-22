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

const SLIME: &str = "prefab\nnamespace slime;\nentity Slime {\n tag: \"enemy\",\n RigidBody2D body { SimulationType: \"Dynamic\", Mass: 2.0 }\n Collider2D box { Size: (16, 16) }\n Hurtbox2D hurt { Size: (16, 16), Layer: 2, Mask: 1 }\n entity Fill { at: (0, 4), Text2D label { Text: \"slime\" } }\n}\n";
const BOSS: &str = "prefab\nentity Boss : prefabs.slime {\n tag: \"boss\",\n body.Mass: 8.0,\n Fill.label.Text: \"BOSS\",\n Hitbox2D claw { Size: (20, 10), Layer: 1, Mask: 2, Damage: 5, Knockback: (50, 10) }\n}\n";
const ARENA: &str = "// arena\nscene 2d\nnamespace arena;\nsettings { gravity: (0, -980), clear: 0x14131b, tick_rate: 60 }\nentity Ground { at: (0, -100), RigidBody2D body { SimulationType: \"Static\" } Collider2D box { Size: (800, 20) } }\nentity BossSlime : prefabs.boss { at: (0, 60), Fill.label.Text: \"Big Boss\", remove hurt }\nentity Minion : prefabs.slime { at: (30, 80), body.Mass: 1.0 }\nentity Hud { CanvasLayer hud { LayoutPath: \"\", Order: 3, Visible: true } }\nentity Cam { Camera2D cam {} }\n";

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
