//! End-to-end HIDL v1 gameplay runtime tests: `component`/`behaviour` binding, `game2d.rs`
//! scaffold boot through `horizon-player`, hot-reload state migration (`R3`), lockstep time-travel
//! rewind + `Fix & Resume` (`R2`/`R4`/`D8`), cooked `HZPAK001` `.hpak` boot, and 1,000-behaviour
//! tick timing.
#![cfg(feature = "scripting")]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Instant,
};

use horizon::{
    assets2d::{Assets2D, SceneAssets, SceneSpec},
    content::{ContentStore, DiskSource},
    gameplay::{
        DirFiles, GameplayHost, META, Pack, ProjectFiles, ScriptProject, ScriptSource, ScriptTier,
        TickInput, build_native_image, native_entry, native_image,
    },
    scene::{EntityId, World},
};
use sha2::{Digest, Sha256};

const DT: f32 = 1.0 / 60.0;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/gameplay_fixture")
}

fn load() -> (GameplayHost, World) {
    let root = fixture();
    let project = ScriptProject::scan(&DirFiles(root.clone()));
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(&root)))));
    let scope = SceneAssets::new(&assets, "scenes/arena.scene.hor");
    let host = GameplayHost::new(project.scripts, Some(scope.clone()), project.prefabs)
        .unwrap_or_else(|e| panic!("{e}"));
    let scene = scope.scene_spec("scenes/arena.scene.hor").unwrap();
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    (host, world)
}

fn walk(tick: u32) -> TickInput {
    TickInput::default()
        .with("move", 1.0, true, false)
        .with("fire", 0.0, tick == 3, tick == 3)
}

fn hero(world: &World) -> EntityId {
    world.find("Hero").unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "horizon-gameplay-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Minimal valid 1x1 white RGBA PNG so `Sprite2D { asset_path }` loads cleanly without image bloat.
fn tiny_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(4, 4);
    for p in img.pixels_mut() {
        *p = image::Rgba([200, 220, 255, 255]);
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn write_file(root: &Path, rel: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

/// Writes a project matching `hex/src/hidl_project/model/game2d.rs`'s scaffold.
fn write_game2d_project(root: &Path) {
    write_file(
        root,
        "project.hor",
        r#"// HIDL v1 Project Manifest (managed by Hex)
project {
    name: "Starter",
    namespace: Starter,
    version: 0.1.0,
    entry: Starter.main,
    typing: checked,
    entry_scene: "scenes/Main.scene.hor",
    layers: [ground, actors, pickups],
    tags: [player, pickup, hazard],
}
"#,
    );
    write_file(
        root,
        "prefabs/player.prefab.hor",
        r#"prefab 2d
entity Player {
  position: (0, 0),
  tags: [player],
  layer: actors,
  Sprite2D sprite {
    asset: "assets/sprites/player_idle.png",
  },
  CharacterBody2D body {},
  Collider2D feet {
    size: (20, 4),
    offset: (0, -14),
  },
  Hurtbox2D hurt {
    size: (20, 28),
  },
  Health health {
    max: 3,
  },
  PlayerController controller {
    speed: 180,
  },
  entity Muzzle {
    position: (18, 12),
  },
}
"#,
    );
    write_file(
        root,
        "prefabs/coin.prefab.hor",
        r#"prefab 2d
entity Coin {
  position: (0, 0),
  tags: [pickup],
  layer: pickups,
  Sprite2D sprite {
    asset: "assets/sprites/coin.png",
  },
  Collider2D pickup {
    size: (12, 12),
  },
}
"#,
    );
    write_file(
        root,
        "scenes/Main.scene.hor",
        r#"scene 2d
settings {
  gravity: (0, -900),
  clear: 0x14131b,
  tick_rate: 60,
}
entity Camera {
  position: (0, 0),
  Camera2D view {},
}
entity Ground {
  position: (0, -96),
  layer: ground,
  Sprite2D sprite {
    asset: "assets/sprites/tiles.png",
  },
  Collider2D body {
    size: (512, 32),
  },
}
entity Hero : prefabs.player {
  position: (-96, -48),
}
entity CoinNear : prefabs.coin {
  position: (-16, -40),
}
entity CoinMid : prefabs.coin {
  position: (48, -8),
  sprite.tint: 0xffe08a,
}
entity CoinFar : prefabs.coin {
  position: (128, -40),
}
"#,
    );
    write_file(
        root,
        "scripts/PlayerController.hor",
        r#"namespace Starter;

// Hit points carried by anything that can be hurt.
component Health {
    max: int in 1 to 99 = 3,
    current: int = 3
}

// Drives the player prefab. The body, sprite and the Muzzle child come from the prefab.
behaviour PlayerController(speed: f32 in 10 to 600 = 180, jump: f32 = 72) for prefabs.player {
    expects { body: CharacterBody2D, sprite: Sprite2D }
    var ticks: int = 0;

    on ready {
        let tint = me.sprite.tint;
        await 1fr;
    }

    on fixed_tick(dt) {
        let muzzle = nodes.Muzzle.pose.position;
        this.ticks += 1;
    }
}

func main(): int => 0
"#,
    );
    let png = tiny_png();
    write_file(root, "assets/sprites/player_idle.png", &png);
    write_file(root, "assets/sprites/coin.png", &png);
    write_file(root, "assets/sprites/tiles.png", &png);
}

/// Writes an `HZPAK001` archive matching `hex/src/engine/publish/package.rs`.
fn write_hpak(entries: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    const ENTRY_FIELDS: usize = 2 + 8 + 8 + 32;
    let mut offset = 12u64;
    for name in entries.keys() {
        offset += (ENTRY_FIELDS + name.len()) as u64;
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"HZPAK001");
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (name, bytes) in entries {
        let hash = Sha256::digest(bytes);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(&hash);
        out.extend_from_slice(name.as_bytes());
        offset += bytes.len() as u64;
    }
    for bytes in entries.values() {
        out.extend_from_slice(bytes);
    }
    out
}

#[test]
fn a_pure_hidl_scene_runs_its_behaviour() {
    let (mut host, mut world) = load();
    for tick in 1..=12 {
        host.step(&mut world, DT, &walk(tick)).unwrap_or_else(|f| panic!("{f}"));
    }
    let hero = hero(&world);
    // `me.position` moved 300 px/s for 12 ticks.
    let x = world.transform(hero).unwrap().position.x;
    assert!((x - (100.0 + 300.0 * DT * 12.0)).abs() < 0.01, "x = {x}");
    // `await 4fr` in `on ready` resumed and wrote `this.frames`.
    let frames = host.script_field(hero, "controller", "frames").unwrap();
    assert!(matches!(frames, horizon::hidl::Value::Number(n) if n >= 1000.0), "{frames:?}");
    // `spawn(prefabs.Coin, at: nodes.Muzzle.world_position)` made a coin at the muzzle.
    let coin = world.find_by_tag("coin").expect("a coin was spawned");
    let at = world.world_position(coin).unwrap();
    assert!((at.y - 54.0).abs() < 0.01, "{at:?}");
    // The hazard's hitbox hit the hero, and `on_hit` took the damage from its `Health`.
    let health = host.script_field(hero, "health", "current").unwrap();
    assert!(matches!(health, horizon::hidl::Value::Number(n) if n < 120.0), "{health:?}");
    let max = host.script_field(hero, "health", "max").unwrap();
    assert!(matches!(max, horizon::hidl::Value::Number(n) if n == 120.0), "{max:?}");
}

#[test]
fn game2d_scaffold_runs_in_gameplay_host_and_horizon_player() {
    let dir = temp_dir("game2d");
    write_game2d_project(&dir);

    let project = ScriptProject::scan(&DirFiles(dir.clone()));
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(&dir)))));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let mut host = GameplayHost::new(project.scripts, Some(scope.clone()), project.prefabs)
        .unwrap_or_else(|e| panic!("game2d compile failed: {e}"));
    let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "game2d scene apply failed: {report:?}");
    world.initialize_all();
    for _ in 0..8 {
        host.step(&mut world, DT, &TickInput::default())
            .unwrap_or_else(|f| panic!("game2d tick failed: {f}"));
    }
    let hero = world.find("Hero").unwrap();
    let ticks = host.script_field(hero, "controller", "ticks").unwrap();
    assert!(matches!(ticks, horizon::hidl::Value::Number(n) if n == 8.0), "{ticks:?}");
    let max = host.script_field(hero, "health", "max").unwrap();
    assert!(matches!(max, horizon::hidl::Value::Number(n) if n == 3.0), "{max:?}");

    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .args(["--project", dir.to_str().unwrap(), "--headless-ticks", "8"])
        .output()
        .expect("run horizon-player");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "horizon-player failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(!stderr.contains("unknown component"), "stderr: {stderr}");
    assert!(stdout.contains("script instances"), "stdout: {stdout}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reload_scripts_preserves_health_position_and_runs_on_reload() {
    let make = |step_delta: i32, with_reload_hook: bool| -> ScriptSource {
        let extra = if with_reload_hook {
            "\n    var reloaded_from: int = 0;\n    on reload(old) { this.reloaded_from = old.ticks + 1; }"
        } else {
            ""
        };
        ScriptSource::new(
            "scripts/Hero.hor",
            format!(
                r#"
component Health {{
    max: int = 120,
    current: int = 100
}}

behaviour HeroCtrl(speed: f32 = 180.0) for prefabs.Hero {{
    var ticks: int = 0;{extra}
    on fixed_tick(dt) {{
        this.ticks += {step_delta};
        me.position = me.position + (this.speed * dt, 0);
    }}
}}
"#
            ),
        )
    };
    let mut host = GameplayHost::new(vec![make(1, false)], None, Vec::new()).unwrap();
    let mut world = World::new();
    let hero = world.spawn("Hero");
    world.transform_mut(hero).unwrap().position = glam::Vec2::new(10.0, 20.0);
    world
        .add(
            hero,
            horizon::gameplay::ScriptBinding::new(
                "Health",
                vec![
                    ("max".into(), horizon::hidl::Value::Number(120.0)),
                    ("current".into(), horizon::hidl::Value::Number(85.0)),
                ],
            ),
        )
        .unwrap();
    world
        .add(
            hero,
            horizon::gameplay::ScriptBinding::new("HeroCtrl", Vec::new()),
        )
        .unwrap();
    world.initialize_all();
    for _ in 1..=10 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let pos_before = world.world_position(hero).unwrap();
    let health_before = host.script_field(hero, "health", "current").unwrap();
    let ticks_before = host.script_field(hero, "hero_ctrl", "ticks").unwrap();
    assert!(matches!(ticks_before, horizon::hidl::Value::Number(n) if n == 10.0), "{ticks_before:?}");

    let report = host
        .reload_scripts(&mut world, &[make(5, true)])
        .unwrap_or_else(|e| panic!("reload failed: {e}"));
    assert_eq!(report.reload_hooks, 1, "{report:?}");

    let pos_after = world.world_position(hero).unwrap();
    let health_after = host.script_field(hero, "health", "current").unwrap();
    let reloaded_from = host.script_field(hero, "hero_ctrl", "reloaded_from").unwrap();
    assert_eq!(pos_after, pos_before);
    assert_eq!(health_after, health_before);
    assert!(
        matches!(reloaded_from, horizon::hidl::Value::Number(n) if n == 11.0),
        "reloaded_from={reloaded_from:?}"
    );
    host.step(&mut world, DT, &TickInput::default()).unwrap();
    let ticks_after = host.script_field(hero, "hero_ctrl", "ticks").unwrap();
    assert!(matches!(ticks_after, horizon::hidl::Value::Number(n) if n == 15.0), "{ticks_after:?}");
}

#[test]
fn what_is_deep_inside_an_entity_goes_with_it() {
    let behaviours = r#"
behaviour Ends() {
    on ready { await 3fr; println($"{me.name} is still there"); }
    on destroy { println($"{me.name} gone"); }
}
behaviour Boss() {
    var held: dynamic = null;
    on ready { this.held = scene.Tree; destroy(scene.Tree); println(this.held.enabled); }
    on tick(dt) { println(this.held.enabled); }
}
"#;
    let source = ScriptSource::new("scripts/All.hor", behaviours);
    let mut host = GameplayHost::new(vec![source], None, Vec::new()).unwrap();
    let mut world = World::new();
    let binding = |name: &str| horizon::gameplay::ScriptBinding::new(name, Vec::new());
    let mut above = None;
    for name in ["Tree", "Branch", "Twig", "Leaf"] {
        let entity = world.spawn(name);
        world.add(entity, binding("Ends")).unwrap();
        world.set_parent(entity, above).unwrap();
        above = Some(entity);
    }
    let boss = world.spawn("Boss");
    world.add(boss, binding("Boss")).unwrap();
    world.initialize_all();
    for _ in 0..5 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let gone = "Tree gone\nBranch gone\nTwig gone\nLeaf gone\n";
    assert_eq!(host.take_output(), format!("true\n{gone}{}", "false\n".repeat(5)));
}

#[test]
fn a_game_that_was_given_away_goes_on_without_the_call_that_fails() {
    let behaviours = r#"
behaviour Bad() {
    var ticks: int = 0;
    var waited: bool = false;
    on ready {
        await 2fr;
        this.waited = true;
        println("here");
        println([1][7]);
    }
    on fixed_tick(dt) {
        this.ticks += 1;
        if this.ticks > 1 { println([1][this.ticks]); }
        this.ticks += 1;
    }
}
behaviour Unmade() {
    var list: int = [1][3];
    on fixed_tick(dt) { println("never"); }
}
behaviour Good() {
    var ticks: int = 0;
    on fixed_tick(dt) { this.ticks += 1; }
}
"#;
    let run = |goes_on: bool| {
        let source = ScriptSource::new("scripts/All.hor", behaviours);
        let mut host = GameplayHost::new(vec![source], None, Vec::new()).unwrap();
        if goes_on {
            host.go_on_after_faults();
        }
        let mut world = World::new();
        for name in ["Bad", "Unmade", "Good"] {
            let entity = world.spawn(name);
            let binding = horizon::gameplay::ScriptBinding::new(name, Vec::new());
            world.add(entity, binding).unwrap();
        }
        world.initialize_all();
        let went = (0..5).map(|_| host.step(&mut world, DT, &TickInput::default()).is_ok()).collect::<Vec<_>>();
        let good = world.find("Good").unwrap();
        let ticks = host.script_field(good, "good", "ticks");
        let bad = host.script_field(world.find("Bad").unwrap(), "bad", "waited");
        (went, ticks, bad, host.take_output())
    };
    let (went, ticks, bad, said) = run(true);
    assert_eq!(went, [true; 5], "{said}");
    assert!(matches!(ticks, Some(horizon::hidl::Value::Number(5.0))), "{ticks:?}\n{said}");
    assert!(matches!(bad, Some(horizon::hidl::Value::Bool(true))), "{bad:?}\n{said}");
    // Each once, although one of them fails in every tick.
    let lines: Vec<_> = said.lines().collect();
    assert_eq!(lines.len(), 4, "{said}");
    for (line, wanted) in lines.iter().zip(["All.hor:18: V003", "All.hor:13: V003", "here", "All.hor:9: V003"]) {
        assert!(line.contains(wanted), "{wanted}\n{said}");
    }
    // Where somebody can look at it, all scripts wait for them.
    assert_eq!(run(false).0, [false; 5]);
}

#[test]
fn fault_rewinds_fifteen_ticks_and_fix_and_resume_continues() {
    let make_script = |fault_at: Option<u32>| -> ScriptSource {
        let body = match fault_at {
            Some(t) => format!("if (this.ticks == {t}) {{ let bad = 1 / (this.ticks - {t}); }}"),
            None => "// fixed".to_owned(),
        };
        ScriptSource::new(
            "scripts/Counter.hor",
            format!(
                r#"
behaviour Counter(speed: f32 = 60.0) for prefabs.Unit {{
    var ticks: int = 0;
    var score: int = 0;
    on fixed_tick(dt) {{
        this.ticks += 1;
        {body}
        this.score += 2;
        me.position = me.position + (this.speed * dt, 0);
    }}
}}
"#
            ),
        )
    };
    let make_world = |script: ScriptSource| -> (GameplayHost, World) {
        let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
        let mut world = World::new();
        let unit = world.spawn("Unit");
        world.transform_mut(unit).unwrap().position = glam::Vec2::ZERO;
        world
            .add(
                unit,
                horizon::gameplay::ScriptBinding::new("Counter", Vec::new()),
            )
            .unwrap();
        world.initialize_all();
        host.record_history(64);
        (host, world)
    };

    // Run ticks 1..=20; capture tick 4's full (World + VM + line counter) digest on the way,
    // and trap cleanly on tick 20.
    let (mut host, mut world) = make_world(make_script(Some(20)));
    let mut tick4_digest = None;
    let mut faulted = None;
    for t in 1..=20 {
        if let Err(fault) = host.step(&mut world, DT, &TickInput::default()) {
            faulted = Some((t, fault));
            break;
        }
        if t == 4 {
            tick4_digest = Some(host.state_digest(&world).unwrap());
        }
    }
    let (fault_tick, fault) = faulted.expect("script should fault on tick 20");
    assert_eq!(fault_tick, 20, "unexpected fault: {fault}");
    assert_eq!(fault.tick, 20);

    // Rewind 15 ticks from tick 19 (last completed tick) -> tick 4 must match original bytes exactly.
    host.rewind_to_tick(&mut world, 19).unwrap();
    host.step_back(&mut world, 15).unwrap();
    assert_eq!(host.tick(), 4);
    let rewound_digest = host.state_digest(&world).unwrap();
    assert_eq!(
        rewound_digest,
        tick4_digest.unwrap(),
        "rewound state must match original tick 4 byte-for-byte"
    );

    // Advance back to tick 20 so the fault triggers, then Fix & Resume with the patched script.
    while host.tick() < 19 {
        host.step_forward(&mut world, DT, &TickInput::default()).unwrap();
    }
    assert!(host.step(&mut world, DT, &TickInput::default()).is_err());
    assert!(host.fault().is_some());

    host.fix_and_resume(&mut world, DT, &[make_script(None)])
        .unwrap_or_else(|e| panic!("fix_and_resume failed: {e}"));
    assert!(host.fault().is_none());
    assert_eq!(host.tick(), 20);
    for _ in 21..=25 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let unit = world.find("Unit").unwrap();
    let score = host.script_field(unit, "counter", "score").unwrap();
    assert!(matches!(score, horizon::hidl::Value::Number(n) if n == 50.0), "{score:?}");

    // Saving the script is enough. One with a mistake changes nothing.
    let (mut host, mut world) = make_world(make_script(Some(20)));
    while host.step(&mut world, DT, &TickInput::default()).is_ok() {}
    let broken = ScriptSource::new("scripts/Counter.hor", "behaviour Counter( {");
    assert!(host.reload_scripts(&mut world, &[broken]).is_err());
    assert!(host.step(&mut world, DT, &TickInput::default()).is_err());
    host.reload_scripts(&mut world, &[make_script(None)]).unwrap();
    while host.tick() < 25 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let unit = world.find("Unit").unwrap();
    let score = host.script_field(unit, "counter", "score").unwrap();
    assert!(matches!(score, horizon::hidl::Value::Number(n) if n == 50.0), "{score:?}");
}

/// `spawn(prefabs.bolt, at: …, way: …)` gives the values to the copy that it makes and to no other.
#[test]
fn a_copy_gets_what_goes_along_with_spawn() {
    let dir = temp_dir("spawn-values");
    write_file(&dir, "project.hor", b"project { name: \"Bolts\", namespace: Bolts, version: 1.0.0, typing: strict }");
    write_file(
        &dir,
        "prefabs/bolt.prefab.hor",
        b"prefab 2d\nentity Bolt {\n    Bolt bolt { speed: 5 },\n    Look look { },\n    entity Tip {\n        Tip tip { },\n    },\n}\n",
    );
    write_file(&dir, "scenes/Main.scene.hor", b"scene 2d\nentity Gun {\n    Gun gun { },\n}\n");
    write_file(
        &dir,
        "scripts/All.hor",
        br#"namespace Bolts;
enum Mood { calm, angry }
behaviour Bolt(way: vec2 = vec2(0, 0), speed: float = 1, mood: Mood = Mood.calm) for prefabs.bolt {
    on ready { println($"bolt {this.way.x} {this.speed} {this.mood == Mood.angry}"); }
}
behaviour Tip(way: vec2 = vec2(9, 9)) for prefabs.bolt {
    on ready { println($"tip {this.way.x}"); }
}
behaviour Look(speed: float = 3) {
    on ready { println($"look {this.speed}"); }
}
behaviour Gun() {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if this.ticks == 1 {
            spawn(prefabs.bolt, at: me.position, way: vec2(1, 0), mood: angry);
            spawn(prefabs.bolt, at: me.position, way: vec2(2, 0), speed: 7);
        }
        if this.ticks == 3 { spawn(prefabs.bolt, at: me.position); }
    }
}
"#,
    );
    let project = ScriptProject::scan(&DirFiles(dir.clone()));
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(&dir)))));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let mut host = GameplayHost::for_project(project, Some(scope.clone())).unwrap_or_else(|e| panic!("{e}"));
    host.record_history(16);
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    for _ in 0..5 {
        host.step(&mut world, DT, &TickInput::default()).unwrap_or_else(|fault| panic!("{}", fault.message));
    }
    let said = host.take_output();
    let lines: Vec<_> = said.lines().collect();
    let wanted = [
        ["bolt 1 5 true", "look 3", "tip 1"],
        ["bolt 2 7 false", "look 3", "tip 2"],
        ["bolt 0 5 false", "look 3", "tip 9"],
    ];
    assert_eq!(lines.len(), 9, "{said}");
    for (copy, wanted) in lines.chunks(3).zip(wanted) {
        let mut copy = copy.to_vec();
        copy.sort_unstable();
        assert_eq!(copy, wanted, "{said}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cooked_hpak_boots_without_loose_files() {
    let dir = temp_dir("hpak");
    let src_dir = dir.join("project");
    fs::create_dir_all(&src_dir).unwrap();
    write_game2d_project(&src_dir);

    let mut entries = BTreeMap::new();
    let files = DirFiles(src_dir.clone());
    for rel in files.list() {
        entries.insert(rel.clone(), files.read(&rel).unwrap());
    }
    entries.insert(
        format!("{META}manifest.json"),
        serde_json::to_vec(&serde_json::json!({
            "name": "Starter",
            "entry_scene": "scenes/Main.scene.hor"
        }))
        .unwrap(),
    );
    let pack_path = dir.join("game.hpak");
    fs::write(&pack_path, write_hpak(&entries)).unwrap();

    // Remove every loose file so boot can ONLY succeed from game.hpak.
    fs::remove_dir_all(&src_dir).unwrap();
    assert!(!src_dir.exists());

    let pack = Pack::open(&pack_path).unwrap();
    assert_eq!(pack.entry_scene().as_deref(), Some("scenes/Main.scene.hor"));
    let project = ScriptProject::scan(&pack);
    assert!(!project.scripts.is_empty());

    let assets = Assets2D::new(Arc::new(ContentStore::new(pack.source().content())));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let mut host = GameplayHost::new(project.scripts, Some(scope.clone()), project.prefabs).unwrap();
    let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    for _ in 0..5 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .args(["--pack", pack_path.to_str().unwrap(), "--headless-ticks", "8"])
        .output()
        .expect("run horizon-player --pack");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "horizon-player --pack failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("script instances"), "stdout: {stdout}");

    let _ = fs::remove_dir_all(&dir);
}

/// A pack of the scaffold project with a script whose helpers compile to machine code, and with
/// the NativeAOT image of its scripts when `image` is set.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn native_pack(dir: &Path, image: bool) -> PathBuf {
    let root = dir.join("project");
    write_game2d_project(&root);
    write_file(
        &root,
        "scripts/Orbit.hor",
        r#"namespace Starter;

func swing(seed: int, step: int): int {
    var x = seed;
    for (i in 0..step % 7 + 3) {
        x = (x * 31 + i * 17) % 100003;
    }
    x
}

func ease(t: f32, amount: f32): f32 {
    let u = 1.0 - t;
    u * u * amount + t * 0.5
}

behaviour Orbit(seed: int = 11) for prefabs.player {
    var sum: int = 0;
    var ticks: int = 0;
    var eased: f32 = 0.0;

    on ready {
        await 2fr;
        this.sum += 1000;
    }

    on fixed_tick(dt) {
        this.ticks += 1;
        this.sum = swing(this.sum + this.seed, this.ticks);
        this.eased = ease(dt, this.eased + 1.0);
        me.position = me.position + (this.eased, 0);
    }
}
"#,
    );
    let prefab = root.join("prefabs/player.prefab.hor");
    let text = fs::read_to_string(&prefab).unwrap();
    let with = text.replacen("  entity Muzzle", "  Orbit orbit {\n    seed: 11,\n  },\n  entity Muzzle", 1);
    assert_ne!(text, with);
    fs::write(&prefab, with).unwrap();

    let files = DirFiles(root.clone());
    let mut entries: BTreeMap<_, _> =
        files.list().into_iter().map(|rel| (rel.clone(), files.read(&rel).unwrap())).collect();
    let mut manifest = serde_json::json!({
        "name": "Starter",
        "entry_scene": "scenes/Main.scene.hor",
        "script": { "generator": "bytecode" },
    });
    if image {
        let build = build_native_image(&ScriptProject::scan(&files).scripts).unwrap();
        for name in ["swing", "ease"] {
            let function = build.functions.iter().find(|f| f.name == name).unwrap();
            assert_eq!(function.fallback, None, "{name} is machine code");
        }
        manifest["script"] = serde_json::json!({
            "generator": "aot-image",
            "arch": std::env::consts::ARCH,
            "hni_entry": native_entry(),
        });
        entries.insert(native_entry(), build.image);
    }
    entries.insert(format!("{META}manifest.json"), serde_json::to_vec(&manifest).unwrap());
    fs::remove_dir_all(&root).unwrap();
    let path = dir.join(if image { "native.hpak" } else { "bytecode.hpak" });
    fs::write(&path, write_hpak(&entries)).unwrap();
    path
}

/// Boots a pack, on its NativeAOT image when there is one and `native` is set.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn boot_pack(path: &Path, native: bool) -> (GameplayHost, World) {
    let pack = Pack::open(path).unwrap();
    let project = ScriptProject::scan(&pack);
    let assets = Assets2D::new(Arc::new(ContentStore::new(pack.source().content())));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let image = native.then(|| native_image(&pack)).flatten();
    let (scripts, prefabs) = (project.scripts, project.prefabs);
    let host = match image {
        Some(image) => GameplayHost::with_native_image(scripts, Some(scope.clone()), prefabs, &image),
        None => GameplayHost::new(scripts, Some(scope.clone()), prefabs),
    }
    .unwrap();
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    (host, world)
}

/// Without a history a script's mistake still says its file, its line and what went wrong. Only a debugger may have no
/// variables to show then.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn a_mistake_says_where_it_is_without_a_history() {
    let text = "behaviour Probe {
    var tick: int = 0;
    var seen: list<int> = [];
    on fixed_tick(dt) {
        this.tick += 1;
        this.seen.push(share(this.tick));
    }
}

func share(tick: int): int {
    var sum = 0;
    for i in 0..300 { sum += i / (90 - tick); }
    return sum;
}
";
    let sources = [ScriptSource::new("scripts/Probe.hor", text)];
    let image = build_native_image(&sources).unwrap().image;
    let plain = || GameplayHost::new(sources.to_vec(), None, Vec::new()).unwrap();
    let hosts = [
        ("interpreted", {
            let mut host = plain();
            host.vm_mut().remove_native();
            host
        }),
        ("compiled", {
            let mut host = plain();
            assert!(host.vm_mut().await_native(std::time::Duration::from_secs(60)));
            host
        }),
        ("built", GameplayHost::with_native_image(sources.to_vec(), None, Vec::new(), &image).unwrap()),
    ];
    for (name, mut host) in hosts {
        let mut world = World::new();
        let report = SceneSpec::parse("scene 2d\nentity Probe { Probe probe {} }\n").unwrap().apply(&mut world, host.registry());
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        let fault = (0..100).find_map(|_| host.step(&mut world, DT, &TickInput::default()).err()).expect("it divides by nothing");
        assert_eq!((fault.tick, fault.path.as_str(), fault.line), (90, "scripts/Probe.hor", 12), "{name}: {fault}");
        assert!(fault.message.contains("zero"), "{name}: {fault}");
        assert_eq!(host.time_travel_status().range, None);
    }
}

/// Fails with what is around the first byte that differs.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn assert_same_state(tick: u32, native: &[u8], vm: &[u8]) {
    if native == vm {
        return;
    }
    let at = native.iter().zip(vm).take_while(|(a, b)| a == b).count();
    let around = |bytes: &[u8]| {
        let end = bytes.len().min(at + 60);
        String::from_utf8_lossy(&bytes[at.saturating_sub(120).min(end)..end]).into_owned()
    };
    panic!("tick {tick} differs at byte {at}:\nnative {:?}\n    vm {:?}", around(native), around(vm));
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn an_hpak_with_a_native_image_runs_as_on_the_vm() {
    let dir = temp_dir("native");
    let pack = native_pack(&dir, true);
    let (mut native, mut world) = boot_pack(&pack, true);
    let (mut vm, _) = boot_pack(&pack, false);
    assert!(
        matches!(native.tier(), ScriptTier::Native { native, functions } if *native >= 2 && native < functions),
        "{}",
        native.tier()
    );
    assert!(native.vm().has_native());
    assert_eq!(*vm.tier(), ScriptTier::Vm);
    vm.vm_mut().remove_native();

    // The same world, heap and coroutines after every tick. The two play in one world, one after
    // the other, because a snapshot has the number of its world in it.
    let start = world.snapshot(native.codecs()).unwrap();
    let mut play = |host: &mut GameplayHost| -> Vec<Vec<u8>> {
        world.restore(&start, host.codecs()).unwrap();
        (1..=120)
            .map(|tick| {
                let input = TickInput::default().with("move_x", 1.0, tick % 40 < 20, tick % 40 == 0);
                host.step(&mut world, DT, &input).unwrap_or_else(|f| panic!("tick {tick}: {f}"));
                host.state_digest(&world).unwrap()
            })
            .collect()
    };
    for (tick, (native, vm)) in (1..).zip(play(&mut native).iter().zip(play(&mut vm))) {
        assert_same_state(tick, native, &vm);
    }
    assert!(native.fault().is_none() && vm.fault().is_none());
    let hero = world.find("Hero").unwrap();
    let ticks = native.script_field(hero, "orbit", "ticks").unwrap();
    assert!(matches!(ticks, horizon::hidl::Value::Number(n) if n == 120.0), "{ticks:?}");

    // There is no compiler behind an image: new sources are refused and the game goes on.
    let sources = native.sources().to_vec();
    let error = native.reload_scripts(&mut world, &sources).unwrap_err();
    assert!(error.to_string().contains("can't be reloaded"), "{error}");
    native.step(&mut world, DT, &TickInput::default()).unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn the_player_runs_the_native_image_of_a_pack_unless_told_not_to() {
    let dir = temp_dir("native-player");
    let pack = native_pack(&dir, true);
    let plain = native_pack(&dir, false);
    let play = |pack: &Path, more: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
            .args(["--pack", pack.to_str().unwrap(), "--headless-ticks", "30"])
            .args(more)
            .output()
            .expect("run horizon-player --pack");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{more:?}\nstdout: {stdout}\nstderr: {stderr}");
        assert!(!stderr.contains("fault"), "{more:?}: {stderr}");
        // Which tier it was, and all the rest it reported
        let (tier, rest): (Vec<_>, Vec<_>) =
            stdout.lines().map(str::to_owned).partition(|line| line.starts_with("scripts: "));
        (tier.join("\n"), rest)
    };
    let (tier, native) = play(&pack, &[]);
    assert!(tier.starts_with("scripts: NativeAOT image"), "{tier}");
    let (tier, vm) = play(&pack, &["--code", "interpreted"]);
    assert_eq!(tier, "scripts: bytecode VM");
    assert_eq!(vm, native);
    assert_eq!(play(&plain, &[]).0, "scripts: bytecode VM");
    // Machine code gives the same state again after a rewind.
    let (tier, replayed) = play(&pack, &["--verify-replay", "20"]);
    assert!(tier.starts_with("scripts: NativeAOT image"), "{tier}");
    assert!(replayed.iter().any(|line| line.contains("replay verified")), "{replayed:?}");
    let _ = fs::remove_dir_all(&dir);
}

/// Only somebody at a console gets a window with the message. Here it would stay open for good.
#[test]
fn a_damaged_pack_ends_the_player_with_a_message() {
    let dir = temp_dir("damaged-pack");
    let pack = dir.join("game.hpak");
    fs::write(&pack, b"hello").unwrap();
    let player = Command::new(env!("CARGO_BIN_EXE_horizon-player")).arg("--pack").arg(&pack).output().unwrap();
    let said = String::from_utf8_lossy(&player.stderr).into_owned();
    assert_eq!(player.status.code(), Some(1), "{said}");
    assert!(said.contains("the game files are damaged or incomplete"), "{said}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn a_native_image_that_cannot_be_used_leaves_the_game_on_the_vm() {
    let sources = vec![ScriptSource::new(
        "scripts/Counter.hor",
        r#"
func twice(x: int): int {
    x * 2
}

behaviour Counter() for prefabs.Unit {
    var count: int = 0;
    on fixed_tick(dt) {
        this.count += twice(1);
    }
}
"#,
    )];
    let image = build_native_image(&sources).unwrap().image;
    let load = |sources: &[ScriptSource], image: &[u8]| {
        GameplayHost::with_native_image(sources.to_vec(), None, Vec::new(), image).unwrap()
    };
    let native = load(&sources, &image);
    assert!(matches!(native.tier(), ScriptTier::Native { native: 1.., .. }), "{}", native.tier());

    // One byte of it is wrong, it is cut short, it is of another script, it is no image at all,
    // or it is what `hidl build --emit-hni` makes: the scripts without the gameplay prelude.
    let mut damaged = image.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let mut edited = sources.clone();
    edited[0].text = edited[0].text.replace("x * 2", "x * 3");
    let module = hidl_compiler::Module {
        path: "Raw.hor",
        source: "func twice(x: int): int => x * 2",
    };
    let raw = hidl_compiler::bytecode::compile(&[module], hidl_compiler::Profile::Release);
    let raw = hidl_aot::compile_aot_image(&raw).unwrap().image_bytes;
    for (sources, image, why) in [
        (&sources, damaged.as_slice(), ""),
        (&sources, &image[..image.len() / 2], ""),
        (&edited, image.as_slice(), "different sources"),
        (&sources, b"not an image".as_slice(), "magic"),
        (&sources, raw.as_slice(), "prelude"),
    ] {
        let mut host = load(sources, image);
        let ScriptTier::Declined(reason) = host.tier() else {
            panic!("{why}: {}", host.tier());
        };
        assert!(reason.contains(why), "{why}: {reason}");
        let mut world = World::new();
        let unit = world.spawn("Unit");
        world.add(unit, horizon::gameplay::ScriptBinding::new("Counter", Vec::new())).unwrap();
        world.initialize_all();
        for _ in 0..3 {
            host.step(&mut world, DT, &TickInput::default()).unwrap();
        }
        assert_eq!(host.instance_count(), 1);
    }
}

/// An image carries its program as MIR text, which names types by the numbers of functions. The
/// methods of the behaviour here take every number up to 64 in turn: `f32` and `f64` are floats.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn a_native_image_is_read_back_however_many_functions_come_before() {
    for before in 0..64 {
        let fillers: String =
            (0..before).map(|n| format!("func filler_{n}(x: int): int {{\n    x + {n}\n}}\n")).collect();
        let source = format!(
            "{fillers}behaviour Many() {{\n    var n: int = 0;\n{}}}\n",
            (0..6).map(|n| format!("    func step_{n}() {{\n        this.n += {n};\n    }}\n")).collect::<String>()
        );
        let sources = vec![ScriptSource::new("scripts/Many.hor", source)];
        let build = build_native_image(&sources).unwrap_or_else(|e| panic!("{before}: {e}"));
        let host = GameplayHost::with_native_image(sources, None, Vec::new(), &build.image).unwrap();
        assert!(matches!(host.tier(), ScriptTier::Native { .. }), "{before}: {}", host.tier());
    }
}

/// A `thread` function starts a task from an image as it does on the VM, also when it is called
/// through a value: one that the image forgot is a thread function would run there and then.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn a_thread_function_starts_a_task_from_an_image_by_name_and_by_value() {
    for (name, start) in [("count_to", ""), ("count", "let count: dynamic = count_to;")] {
        let sources = vec![ScriptSource::new(
            "scripts/Waiter.hor",
            format!(
                "thread func count_to(to: int): int {{\n    to * 2\n}}\n\nbehaviour Waiter() {{\n    var step: int = 0;\n    on ready {{\n        this.step = 1;\n        {start}\n        let task: dynamic = {name}(4);\n        this.step = 2;\n        await task;\n        this.step = 3;\n    }}\n}}\n"
            ),
        )];
        let image = build_native_image(&sources).unwrap_or_else(|e| panic!("{name}: {e}")).image;
        let play = |mut host: GameplayHost| {
            assert_eq!(host.vm().program().mir().thread_functions.len(), 1, "{name}");
            let mut world = World::new();
            let unit = world.spawn("Unit");
            world.add(unit, horizon::gameplay::ScriptBinding::new("Waiter", Vec::new())).unwrap();
            world.initialize_all();
            // The task runs on a worker thread: tick until its result has been delivered.
            let mut step = String::new();
            for _ in 0..2000 {
                host.step(&mut world, DT, &TickInput::default()).unwrap_or_else(|f| panic!("{name}: {f}"));
                step = format!("{:?}", host.script_field(unit, "waiter", "step").unwrap());
                if step.contains('3') {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(step.contains('3'), "{name}: {step}");
            step
        };
        let native = GameplayHost::with_native_image(sources.clone(), None, Vec::new(), &image).unwrap();
        assert!(matches!(native.tier(), ScriptTier::Native { .. }), "{name}: {}", native.tier());
        let vm = GameplayHost::new(sources, None, Vec::new()).unwrap();
        assert_eq!(play(native), play(vm), "{name}");
    }
}

/// A behaviour awaits a timer and a `thread func` task, in both orders. Each resumes on a later
/// tick, and an entity beside it keeps ticking all the while.
#[test]
fn awaiting_a_timer_and_a_thread_task_resumes_across_ticks() {
    let script = ScriptSource::new(
        "scripts/Course.hor",
        r#"
thread func sum_to(n: int): int {
    var total: int = 0;
    for i in 0..n {
        total += i;
    }
    total
}

behaviour TimerFirst() {
    var step: int = 0;
    var total: int = 0;
    on ready {
        await 50ms;
        this.step = 1;
        this.total = await sum_to(100);
        this.step = 2;
    }
}

behaviour TaskFirst() {
    var step: int = 0;
    var total: int = 0;
    on ready {
        this.total = await sum_to(10);
        this.step = 1;
        await 50ms;
        this.step = 2;
    }
}

behaviour Ticker() {
    var count: int = 0;
    on fixed_tick(dt) {
        this.count += 1;
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let units: Vec<_> = ["TimerFirst", "TaskFirst", "Ticker"]
        .into_iter()
        .map(|name| {
            let unit = world.spawn(name);
            world
                .add(unit, horizon::gameplay::ScriptBinding::new(name, Vec::new()))
                .unwrap();
            unit
        })
        .collect();
    world.initialize_all();
    let read = |host: &GameplayHost, unit, behaviour: &str, field: &str| {
        format!("{:?}", host.script_field(unit, behaviour, field).unwrap())
    };

    let mut ticks = 0;
    for _ in 0..2000 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
        ticks += 1;
        if read(&host, units[0], "timer_first", "step").contains('2')
            && read(&host, units[1], "task_first", "step").contains('2')
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    assert!(read(&host, units[0], "timer_first", "step").contains('2'));
    assert!(read(&host, units[0], "timer_first", "total").contains("4950"));
    assert!(read(&host, units[1], "task_first", "step").contains('2'));
    assert!(read(&host, units[1], "task_first", "total").contains("45"));
    let count = read(&host, units[2], "ticker", "count");
    assert!(count.contains(&ticks.to_string()), "{count} after {ticks} ticks");
}

/// A task that fails is told with its line although nobody awaits it, and the game goes on.
#[test]
fn a_task_that_fails_unnoticed_is_printed_once() {
    let script = ScriptSource::new(
        "scripts/Mill.hor",
        "thread func share(n: int): int {
    return 10 / n;
}
behaviour Mill() {
    on fixed_tick(dt) {
        share(0);
    }
}
",
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let mill = world.spawn("Mill");
    world.add(mill, horizon::gameplay::ScriptBinding::new("Mill", Vec::new())).unwrap();
    world.initialize_all();
    let mut printed = String::new();
    for _ in 0..200 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
        printed += &host.take_output();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(printed, "Task 'share' failed at scripts/Mill.hor:2: Division by zero: 10 / 0\n");
}

/// The time counts in optimized builds only. With debug assertions the host compares every view with the world in each
/// tick, to find out when it overlooked a change, and that takes several times as long as the tick. So such a build has
/// no limit here, and runs the same ticks for the sake of that comparison.
#[test]
fn thousand_active_behaviours_tick_under_4ms() {
    let script = ScriptSource::new(
        "scripts/Ticker.hor",
        r#"
behaviour Ticker(speed: f32 = 1.0) for prefabs.Unit {
    var count: int = 0;
    on fixed_tick(dt) {
        this.count += 1;
        me.position = me.position + (this.speed * dt, 0);
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    for i in 0..1000 {
        let id = world.spawn(format!("Unit{i}"));
        world.transform_mut(id).unwrap().position = glam::Vec2::new(i as f32, 0.0);
        world
            .add(
                id,
                horizon::gameplay::ScriptBinding::new("Ticker", Vec::new()),
            )
            .unwrap();
    }
    world.initialize_all();
    // Warmup (binds all 1,000 instances and runs `on ready`).
    for _ in 0..3 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    assert_eq!(host.instance_count(), 1000);
    if cfg!(debug_assertions) {
        for _ in 0..20 {
            host.step(&mut world, DT, &TickInput::default()).unwrap();
        }
        return;
    }

    // Other programs can only make a run slower, so the quickest one is what the host itself takes. While none has
    // made it, the test waits for a quieter moment. A host that got slower never makes it.
    const LIMIT: f64 = 4.0;
    let ticks = 20;
    let mut runs: Vec<f64> = Vec::new();
    while runs.len() < 10 || (runs[0] >= LIMIT && runs.len() < 60) {
        if runs.len() >= 10 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let start = Instant::now();
        for _ in 0..ticks {
            host.step(&mut world, DT, &TickInput::default()).unwrap();
        }
        runs.push(start.elapsed().as_secs_f64() * 1000.0 / f64::from(ticks));
        runs.sort_by(f64::total_cmp);
    }
    println!("1,000 active HIDL behaviours: {:.2} ms/tick, the quickest of {} runs", runs[0], runs.len());
    assert!(
        runs[0] < LIMIT,
        "1,000 behaviours took {:.2} ms/tick (expected < {LIMIT} ms/tick), all runs: {runs:.2?}",
        runs[0]
    );
}

#[test]
fn pose_at_and_scale_tuple_write_back_to_world_transform() {
    let script = ScriptSource::new(
        "scripts/Mover.hor",
        r#"
behaviour Mover for prefabs.Unit {
    on fixed_tick(dt) {
        me.pose.position = (me.pose.position.x + 120.0 * dt, 42.0);
        me.pose.scale = (2.5, 1.5);
        me.pose.rotation = 15deg;
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let id = world.spawn("Unit");
    world
        .add(id, horizon::gameplay::ScriptBinding::new("Mover", Vec::new()))
        .unwrap();
    world.initialize_all();
    for _ in 0..10 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let t = world.transform(id).unwrap();
    assert!((t.position.x - 20.0).abs() < 0.05, "pos={:?}", t.position);
    assert!((t.position.y - 42.0).abs() < 0.05, "pos={:?}", t.position);
    assert_eq!(t.scale, glam::Vec2::new(2.5, 1.5));
    assert_eq!(t.rotation, 15.0);
}

/// `me.position` and `me.pose.position` are one place.
#[test]
fn one_axis_set_beside_the_pose_and_one_in_it_both_count() {
    let script = ScriptSource::new(
        "scripts/Mover.hor",
        r#"
behaviour Mover for prefabs.Unit {
    on fixed_tick(dt) {
        me.position.x += 1;
        me.pose.position.y = 42;
        me.scale.y = 3;
        me.pose.scale.x = 2;
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let id = world.spawn("Unit");
    world.add(id, horizon::gameplay::ScriptBinding::new("Mover", Vec::new())).unwrap();
    world.initialize_all();
    for _ in 0..10 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let t = world.transform(id).unwrap();
    assert_eq!((t.position, t.scale), (glam::Vec2::new(10.0, 42.0), glam::Vec2::new(2.0, 3.0)));
}

/// The most usual line of a game script. The rest of the place stays, and the entity moves.
#[test]
fn one_part_of_a_place_can_be_changed() {
    let script = ScriptSource::new(
        "scripts/Mover.hor",
        r#"
behaviour Mover for prefabs.Unit {
    var speed: vec2 = vec2(60, 0);
    on ready { me.position.y = 7; }
    on fixed_tick(dt) {
        this.speed.y += 60;
        me.position.x += this.speed.x * dt;
        me.position.y -= this.speed.y * dt;
        me.scale.y *= 2;
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let id = world.spawn("Unit");
    world.add(id, horizon::gameplay::ScriptBinding::new("Mover", Vec::new())).unwrap();
    world.initialize_all();
    for _ in 0..3 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let t = world.transform(id).unwrap();
    assert!((t.position - glam::Vec2::new(3.0, 1.0)).length() < 0.001, "{:?}", t.position);
    assert_eq!(t.scale, glam::Vec2::new(1.0, 8.0));
}

#[test]
fn character_body_sweeps_floor_and_wall_colliders() {
    let script = ScriptSource::new(
        "scripts/Walker.hor",
        r#"
behaviour Walker for prefabs.Hero {
    expects { body: CharacterBody2D }
    var hit_floor: bool = false;
    var hit_wall: bool = false;
    on fixed_tick(dt) {
        if (me.body.on_floor()) { this.hit_floor = true; }
        if (me.body.on_wall()) { this.hit_wall = true; }
        me.body.velocity = (180.0, -300.0);
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let floor = world.spawn("Floor");
    world.transform_mut(floor).unwrap().position = glam::Vec2::new(0.0, -20.0);
    world.transform_mut(floor).unwrap().size = glam::Vec2::new(400.0, 20.0);
    let mut floor_col = horizon::components2d::Collider2D::default();
    floor_col.size = glam::Vec2::new(400.0, 20.0);
    world.add(floor, floor_col).unwrap();

    let wall = world.spawn("Wall");
    world.transform_mut(wall).unwrap().position = glam::Vec2::new(40.0, 40.0);
    world.transform_mut(wall).unwrap().size = glam::Vec2::new(20.0, 200.0);
    let mut wall_col = horizon::components2d::Collider2D::default();
    wall_col.size = glam::Vec2::new(20.0, 200.0);
    world.add(wall, wall_col).unwrap();

    let hero = world.spawn("Hero");
    world.transform_mut(hero).unwrap().position = glam::Vec2::new(0.0, 30.0);
    world.transform_mut(hero).unwrap().size = glam::Vec2::new(20.0, 20.0);
    let mut hero_col = horizon::components2d::Collider2D::default();
    hero_col.size = glam::Vec2::new(20.0, 20.0);
    world.add(hero, hero_col).unwrap();
    world
        .add(
            hero,
            horizon::physics2d::CharacterControllerComponent2D::new(
                glam::Vec2::new(20.0, 20.0),
                false,
            ),
        )
        .unwrap();
    let mut names = horizon::assets2d::ComponentNames::default();
    names.entries.push((
        "body".into(),
        "Horizon.Physics.CharacterControllerComponent2D".into(),
    ));
    world.add(hero, names).unwrap();
    world
        .add(hero, horizon::gameplay::ScriptBinding::new("Walker", Vec::new()))
        .unwrap();
    world.initialize_all();

    for _ in 0..30 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let pos = world.transform(hero).unwrap().position;
    // Resting flush on top of floor (-20 + 10 + 10 = 0) and left of wall (40 - 10 - 10 = 20).
    assert!((pos.y - 0.0).abs() < 0.1, "expected y=0 on floor, got {pos:?}");
    assert!((pos.x - 20.0).abs() < 0.1, "expected x=20 at wall, got {pos:?}");
    assert_eq!(
        host.script_field(hero, "walker", "hit_floor"),
        Some(horizon::hidl::Value::Bool(true))
    );
    assert_eq!(
        host.script_field(hero, "walker", "hit_wall"),
        Some(horizon::hidl::Value::Bool(true))
    );
}

fn box2d(width: f32, height: f32) -> horizon::components2d::Collider2D {
    let mut collider = horizon::components2d::Collider2D::default();
    collider.size = glam::Vec2::new(width, height);
    collider
}

/// A world with the project's gravity in which one script sets the speed of a body once, and never again.
struct Thrown {
    host: GameplayHost,
    world: World,
    hero: EntityId,
}

impl Thrown {
    fn new(gravity: f32, at: (f32, f32), velocity: (f32, f32), body: horizon::physics2d::CharacterControllerComponent2D) -> Self {
        Self::with(gravity, at, velocity, body, box2d(20.0, 20.0))
    }

    fn with(
        gravity: f32,
        at: (f32, f32),
        velocity: (f32, f32),
        body: horizon::physics2d::CharacterControllerComponent2D,
        collider: horizon::components2d::Collider2D,
    ) -> Self {
        let script = ScriptSource::new(
            "scripts/Thrown.hor",
            format!(
                "behaviour Thrown for prefabs.Hero {{\n    expects {{ body: CharacterBody2D }}\n    var thrown: bool = false;\n    \
                 on fixed_tick(dt) {{\n        if (!this.thrown) {{ me.body.velocity = ({:.1}, {:.1}); this.thrown = true; }}\n    }}\n}}\n",
                velocity.0, velocity.1
            ),
        );
        let host = GameplayHost::new(vec![script], None, Vec::new()).unwrap_or_else(|e| panic!("{e}"));
        let mut world = World::new();
        let mut physics = horizon::physics2d::PhysicsWorld2D::new();
        physics.world.set_gravity(glam::Vec2::new(0.0, gravity));
        world.resources.insert(physics);
        let hero = world.spawn("Hero");
        world.transform_mut(hero).unwrap().position = glam::Vec2::new(at.0, at.1);
        world.add(hero, collider).unwrap();
        world.add(hero, body).unwrap();
        let mut names = horizon::assets2d::ComponentNames::default();
        names.entries.push(("body".into(), "Horizon.Physics.CharacterControllerComponent2D".into()));
        world.add(hero, names).unwrap();
        world.add(hero, horizon::gameplay::ScriptBinding::new("Thrown", Vec::new())).unwrap();
        world.initialize_all();
        Self { host, world, hero }
    }

    fn body() -> horizon::physics2d::CharacterControllerComponent2D {
        horizon::physics2d::CharacterControllerComponent2D::new(glam::Vec2::splat(20.0), false)
    }

    fn block(&mut self, name: &str, at: (f32, f32), collider: horizon::components2d::Collider2D, body: Option<horizon::physics2d::RigidBody2D>) {
        let id = self.world.spawn(name);
        self.world.transform_mut(id).unwrap().position = glam::Vec2::new(at.0, at.1);
        self.world.add(id, collider).unwrap();
        if let Some(body) = body {
            self.world.add(id, body).unwrap();
        }
        self.world.initialize_all();
    }

    fn run(&mut self, ticks: u32) -> glam::Vec2 {
        for _ in 0..ticks {
            self.host.step(&mut self.world, DT, &TickInput::default()).unwrap();
        }
        self.world.world_position(self.hero).unwrap()
    }
}

/// `velocity` is in units a second: a body with a speed of 100 is 100 units further after 60 ticks, not 200.
#[test]
fn a_scripted_body_moves_its_velocity_every_second() {
    let mut thrown = Thrown::new(0.0, (0.0, 0.0), (100.0, 40.0), Thrown::body());
    let at = thrown.run(60);
    println!("velocity (100, 40) for 60 ticks: {at:?}");
    assert!((at - glam::Vec2::new(100.0, 40.0)).length() < 0.05, "{at:?}");
}

/// The world's gravity pulls a scripted body, as much of it as `gravity_scale` says, and nothing else does.
#[test]
fn a_scripted_body_falls_with_the_worlds_gravity() {
    for scale in [1.0, 0.9, 0.0, 2.0] {
        let mut body = Thrown::body();
        body.gravity_scale = scale;
        let mut thrown = Thrown::new(-980.0, (0.0, 0.0), (0.0, 0.0), body);
        let at = thrown.run(60);
        let falls = -0.5 * 980.0 * scale;
        println!("gravity scale {scale}: {at:?}, by the formula {falls}");
        // A step of a sixtieth is up to half a tick of speed away from the formula.
        assert!((at.y - falls).abs() <= 980.0 * scale * DT * 0.5 + 0.05, "scale {scale}: {at:?} instead of {falls}");
        assert!(at.x.abs() < 0.001);
    }
}

/// A jump goes as high as the arc that Hex draws from the script's own numbers, v * t - g * t * t / 2.
#[test]
fn a_jump_follows_the_arc_of_its_numbers() {
    let (speed, gravity) = (420.0_f32, 980.0_f32);
    let mut thrown = Thrown::new(-gravity, (0.0, 0.0), (0.0, speed), Thrown::body());
    let (mut top, mut worst) = (0.0_f32, 0.0_f32);
    for tick in 1..=50 {
        let y = thrown.run(1).y;
        let t = tick as f32 * DT;
        worst = worst.max((y - (speed * t - gravity * t * t * 0.5)).abs());
        top = top.max(y);
    }
    println!("jump: top {top}, by the formula {}, furthest off {worst}", speed * speed / (2.0 * gravity));
    assert!((top - speed * speed / (2.0 * gravity)).abs() < 4.0, "{top}");
    assert!(worst < 7.0, "{worst}");
}

/// A scripted body is stopped only by the layers its filter collides with.
#[test]
fn a_scripted_body_goes_by_its_layers() {
    let mut landed = vec![];
    for layer in [1, 2] {
        let mut body = Thrown::body();
        body.filter = horizon::physics2d::CollisionFilter { layer: 1, mask: 1, group: 0 };
        let mut thrown = Thrown::new(-980.0, (0.0, 60.0), (0.0, 0.0), body);
        let floor = horizon::physics2d::RigidBody2D::new(horizon::physics2d::BodyKind::Static)
            .with_filter(horizon::physics2d::CollisionFilter { layer, mask: u32::MAX, group: 0 });
        thrown.block("Floor", (0.0, 0.0), box2d(400.0, 20.0), Some(floor));
        landed.push(thrown.run(60).y);
    }
    println!("floor on a layer of the mask: {}, on another: {}", landed[0], landed[1]);
    assert!((landed[0] - 20.0).abs() < 0.1, "{landed:?}");
    assert!(landed[1] < -300.0, "{landed:?}");
}

/// A round collider is round for a scripted body: it comes further down beside the top of a ball than a box would.
#[test]
fn a_scripted_body_meets_round_colliders_as_round() {
    let round = |size: f32| {
        let mut collider = box2d(size, size);
        collider.shape = horizon::components2d::HitShape2D::Circle;
        collider
    };
    let mut thrown = Thrown::with(0.0, (30.0, 200.0), (0.0, -300.0), Thrown::body(), round(40.0));
    thrown.block("Ball", (0.0, 0.0), round(60.0), None);
    // Two balls of radius 20 and 30 that are 30 apart sideways meet 40 above each other, two boxes 50.
    let mut lowest = f32::MAX;
    let mut nearest = f32::MAX;
    for _ in 0..90 {
        let at = thrown.run(1);
        nearest = nearest.min(at.length());
        if at.x < 30.5 {
            lowest = lowest.min(at.y);
        }
    }
    println!("nearest {nearest}, lowest while beside the top {lowest}");
    assert!(nearest > 49.8, "{nearest}");
    assert!(lowest < 45.0, "{lowest}");
}

/// Going back to a tick and running on ends in the same place, speed and footing included.
#[test]
fn a_scripted_body_runs_the_same_after_going_back() {
    let mut thrown = Thrown::new(-980.0, (0.0, 60.0), (90.0, 200.0), Thrown::body());
    thrown.block("Floor", (0.0, 0.0), box2d(400.0, 20.0), None);
    thrown.host.record_history(256);
    thrown.run(20);
    let back = thrown.host.tick();
    let middle = thrown.run(0);
    let first: Vec<_> = (0..60).map(|_| thrown.run(1)).collect();
    thrown.host.rewind_to_tick(&mut thrown.world, back).unwrap();
    assert_eq!(thrown.run(0), middle);
    let second: Vec<_> = (0..60).map(|_| thrown.run(1)).collect();
    assert_eq!(first, second);
    assert!((first[59].y - 20.0).abs() < 0.1, "{:?}", first[59]);
}

#[test]
fn runtime_sprite_asset_path_swap_updates_source_and_frame() {
    let dir = std::env::temp_dir().join(format!("horizon-sprite-swap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("assets")).unwrap();
    let make_png = |path: &std::path::Path, rgba: [u8; 4]| {
        let mut img = image::RgbaImage::new(8, 8);
        for p in img.pixels_mut() {
            *p = image::Rgba(rgba);
        }
        img.save(path).unwrap();
    };
    make_png(&dir.join("assets/a.png"), [255, 0, 0, 255]);
    make_png(&dir.join("assets/b.png"), [0, 255, 0, 255]);

    let script = ScriptSource::new(
        "scripts/Swapper.hor",
        r#"
behaviour Swapper for prefabs.Unit {
    expects { sprite: Sprite2D }
    on fixed_tick(dt) {
        me.sprite.asset = "assets/b.png";
    }
}
"#,
    );
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(
        horizon::content::DiskSource::with_root(dir.clone()),
    ))));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let mut host = GameplayHost::new(vec![script], Some(scope.clone()), Vec::new()).unwrap();
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let id = world.spawn("Unit");
    let img_a = scope.image("assets/a.png", horizon::graphics::Filter::Nearest).unwrap();
    let mut sr = horizon::components2d::SpriteRenderer::default();
    sr.frame = Some(horizon::components2d::SpriteFrame::whole(img_a.into()));
    world.add(id, sr).unwrap();
    world
        .add(
            id,
            horizon::assets2d::SpriteSource {
                asset_path: "assets/a.png".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mut names = horizon::assets2d::ComponentNames::default();
    names.entries.push(("sprite".into(), horizon::assets2d::SPRITE_RENDERER.into()));
    world.add(id, names).unwrap();
    world
        .add(id, horizon::gameplay::ScriptBinding::new("Swapper", Vec::new()))
        .unwrap();
    world.initialize_all();

    host.step(&mut world, DT, &TickInput::default()).unwrap();
    let src = world.get::<horizon::assets2d::SpriteSource>(id).unwrap();
    assert_eq!(src.asset_path, "assets/b.png");
    let frame = world
        .get::<horizon::components2d::SpriteRenderer>(id)
        .unwrap()
        .frame
        .as_ref()
        .unwrap();
    assert_eq!(frame.frame_size, glam::Vec2::new(8.0, 8.0));
    let _ = fs::remove_dir_all(&dir);
}

/// A script on a child entity reads and writes the pose the child has within its parent, so
/// adding to `me.position` adds that much. `me.world_position` is where it is in the world.
#[test]
fn a_parented_entity_moves_in_its_own_space() {
    let script = ScriptSource::new(
        "scripts/Rider.hor",
        r#"
behaviour Rider for prefabs.Unit {
    var seen_x: f64 = 0.0;
    var seen_y: f64 = 0.0;
    on fixed_tick(dt) {
        me.position = me.position + (1.0, 0.0);
        me.rotation = me.rotation + 1deg;
        me.scale = me.scale + (0.5, 0.0);
    }
    on tick(dt) {
        this.seen_x = me.world_position.x;
        this.seen_y = me.world_position.y;
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let parent = world.spawn("Parent");
    {
        let t = world.transform_mut(parent).unwrap();
        t.position = glam::Vec2::new(100.0, 50.0);
        t.scale = glam::Vec2::new(2.0, 3.0);
        t.rotation = 30.0;
    }
    let child = world.spawn("Unit");
    world.set_parent(child, Some(parent)).unwrap();
    world.transform_mut(child).unwrap().position = glam::Vec2::new(10.0, 4.0);
    world.add(child, horizon::gameplay::ScriptBinding::new("Rider", Vec::new())).unwrap();
    world.initialize_all();
    for _ in 0..10 {
        host.step(&mut world, DT, &TickInput::default()).unwrap();
    }
    let local = *world.entity(child).unwrap().transform();
    assert!((local.position - glam::Vec2::new(20.0, 4.0)).length() < 1e-3, "{local:?}");
    assert!((local.rotation - 10.0).abs() < 1e-3, "{local:?}");
    assert!((local.scale - glam::Vec2::new(6.0, 1.0)).length() < 1e-3, "{local:?}");
    let at = world.world_position(child).unwrap();
    assert!((at - glam::Vec2::new(100.0, 50.0)).length() > 30.0, "the parent's pose is applied: {at:?}");
    let seen = |field| match host.script_field(child, "rider", field) {
        Some(horizon::hidl::Value::Number(n)) => n as f32,
        other => panic!("{field}: {other:?}"),
    };
    let seen = glam::Vec2::new(seen("seen_x"), seen("seen_y"));
    assert!((seen - at).length() < 1e-2, "script saw {seen:?}, world has {at:?}");
}

/// The bits are `hidl-std`'s, so a replay recorded on one system is the same on another, and in
/// a script compiled ahead of time. Its own tests hold the same numbers.
#[test]
fn trigonometry_gives_the_pinned_bits_at_the_width_of_its_operand() {
    let script = ScriptSource::new(
        "scripts/Trig.hor",
        r#"
behaviour Trig(one: f64 = 1.0, half: f64 = 0.5, zero: f64 = 0.0) for prefabs.Unit {
    var s: f64 = 0.0;
    var c: f64 = 0.0;
    var t: f64 = 0.0;
    var a: angle = 0deg;
    var n: f64 = 0.0;
    on ready {
        this.s = sin(this.one);
        this.c = cos(this.one);
        this.t = tan(this.half);
        this.a = atan2(this.one, this.zero - this.one);
        this.n = sin(this.one / this.zero);
    }
}
behaviour Narrow(one: f32 = 1.0, half: f32 = 0.5, zero: f32 = 0.0) for prefabs.Unit {
    var s: f32 = 0.0;
    var c: f32 = 0.0;
    var t: f32 = 0.0;
    var a: angle = 0deg;
    var n: f32 = 0.0;
    on ready {
        this.s = sin(this.one);
        this.c = cos(this.one);
        this.t = tan(this.half);
        this.a = atan2(this.one, this.zero - this.one);
        this.n = sin(this.one / this.zero);
    }
}
"#,
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let id = world.spawn("Unit");
    world.add(id, horizon::gameplay::ScriptBinding::new("Trig", Vec::new())).unwrap();
    let narrow = world.spawn("Unit");
    world.add(narrow, horizon::gameplay::ScriptBinding::new("Narrow", Vec::new())).unwrap();
    world.initialize_all();
    host.step(&mut world, DT, &TickInput::default()).unwrap();
    let read = |id, instance, field| match host.script_field(id, instance, field) {
        Some(horizon::hidl::Value::Number(n) | horizon::hidl::Value::Measure(n, _)) => n,
        other => panic!("{instance}.{field}: {other:?}"),
    };
    for (field, wide, single) in [
        ("s", 0x3fea_ed54_8f09_0cee_u64, 0x3f57_6aa4_u32),
        ("c", 0x3fe1_4a28_0fb5_068c, 0x3f0a_5140),
        ("t", 0x3fe1_7b4f_5bf3_474a, 0x3f0b_da7b),
        ("n", 0x7ff8_0000_0000_0000, 0x7fc0_0000),
    ] {
        assert_eq!(read(id, "trig", field).to_bits(), wide, "f64 {field}");
        assert_eq!((read(narrow, "narrow", field) as f32).to_bits(), single, "f32 {field}");
    }
    // An angle has all its digits, whatever it was made of.
    assert_eq!([read(id, "trig", "a"), read(narrow, "narrow", "a")], [135.0; 2]);
}

/// Entities that nothing touched cost a comparison a tick, not an allocation.
#[cfg(feature = "allocation-counts")]
#[test]
#[ignore = "counts allocations and is known to fail: 2,998 in ten ticks of 500 entities, 2,729 with release 17"]
fn a_steady_tick_does_not_allocate_per_entity() {
    let script = ScriptSource::new(
        "scripts/Mover.hor",
        "behaviour Mover for prefabs.Unit {\n on fixed_tick(dt) { me.position = me.position + (1.0 * dt, 0.0); }\n}",
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    for i in 0..500 {
        let id = world.spawn(format!("U{i}"));
        world.add(id, horizon::components2d::SpriteRenderer::default()).unwrap();
        let mut names = horizon::assets2d::ComponentNames::default();
        names.entries.push(("sprite".into(), horizon::assets2d::SPRITE_RENDERER.into()));
        world.add(id, names).unwrap();
        if i % 2 == 0 {
            world.add(id, horizon::gameplay::ScriptBinding::new("Mover", Vec::new())).unwrap();
        }
    }
    world.initialize_all();
    let input = TickInput::default();
    for _ in 0..5 {
        host.step(&mut world, DT, &input).unwrap();
    }
    let counts = horizon::measure_thread_allocations(|| {
        for _ in 0..10 {
            host.step(&mut world, DT, &input).unwrap();
        }
    })
    .unwrap();
    assert!(counts.count <= 20, "{} allocations in 10 ticks of 500 entities", counts.count);
}

/// A lit scene with one sprite that has maps, and the script `source` on it.
fn pipeline_project(root: &Path, pipeline: &str, source: &str) -> (GameplayHost, World) {
    for name in ["idle", "idle_n", "idle_orm", "run", "run_n", "other"] {
        write_file(root, &format!("{name}.png"), tiny_png());
    }
    write_file(root, "scripts/Look.hor", source);
    write_file(
        root,
        "scenes/Main.scene.hor",
        format!(
            r#"scene 2d
{pipeline}
entity Hero {{
  Sprite2D sprite {{
    asset: "idle.png",
    normal_map: "idle_n.png",
    orm_map: "idle_orm.png",
    roughness: 0.4,
  }},
  Light2D lamp {{ range: 90, height: 30, softness: 4, bounce: 0.5, cast_shadows: false }},
  Look look {{}},
}}
"#
        ),
    );
    let project = ScriptProject::scan(&DirFiles(root.to_path_buf()));
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(root)))));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let host = GameplayHost::new(project.scripts, Some(scope.clone()), project.prefabs)
        .unwrap_or_else(|e| panic!("{e}"));
    let mut world = World::new();
    world.resources.insert(scope.clone());
    let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
    let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    (host, world)
}

const LOOK: &str = r#"namespace Demo;
behaviour Look() {
    var tick_count: int = 0;
    var seen: text = "";
    on fixed_tick(dt) {
        this.tick_count += 1;
        let t = this.tick_count;
        if (t == 1) {
            this.seen = pipeline.preset;
        } else if (t == 2) {
            pipeline.set_preset(cinematic);
            pipeline.set_ambient(0x203060, 0.4);
            pipeline.set_shadows(true, 6.0);
            pipeline.set_pathtracing(true, 16, 3);
            pipeline.set_bloom(true, 0.9, 0.5);
            pipeline.set_exposure(1.5);
            pipeline.set_tonemap(agx);
        } else if (t == 3) {
            pipeline.exposure += 0.25;
            me.sprite.roughness = 0.1;
            me.sprite.metallic = 0.9;
            me.sprite.emissive = 0x003366;
            me.lamp.height = 12.0;
            me.lamp.softness = 9.0;
            me.lamp.cast_shadows = true;
            me.lamp.color = (1.0, 0.5, 0.25);
        } else if (t == 4) {
            me.sprite.asset = "run.png";
        } else if (t == 5) {
            me.sprite.emissive_map = "other.png";
            me.sprite.normal_map = "";
        } else if (t == 6) {
            if (pipeline.is_preset(cinematic)) { pipeline.set_preset(unlit); }
        } else if (t == 7) {
            if (!pipeline.set_preset("no such preset")) { pipeline.set_preset(pathtraced); }
        } else if (t == 8) {
            pipeline.set_lighting_mode(direct);
        }
    }
}
"#;

#[test]
fn scripts_change_the_render_pipeline_and_the_surface_of_a_sprite() {
    use horizon::assets2d::SpriteSource;
    use horizon::components2d::{
        LightingMode2D, PipelinePreset2D, PipelineSettings2D, SceneLight2D, SpriteRenderer,
    };
    let root = temp_dir("pipeline");
    let (mut host, mut world) = pipeline_project(
        &root,
        r#"entity Look2D { RenderPipeline2D settings { exposure: 1.2, preset: pathtraced, gi_rays: 16 } }"#,
        LOOK,
    );
    let hero = hero(&world);
    let settings = |world: &World| PipelineSettings2D::active(world).unwrap().clone();
    let first = settings(&world);
    // The preset is applied before the settings beside it, wherever the scene has it.
    assert_eq!(first.lighting_mode, LightingMode2D::PathTraced);
    assert_eq!((first.exposure, first.gi_rays), (1.2, 16));
    let lamp = world.get::<SceneLight2D>(hero).unwrap().0;
    assert_eq!((lamp.height, lamp.size, lamp.bounce, lamp.cast_shadows), (30.0, 4.0, 0.5, false));
    let sprite = world.get::<SpriteRenderer>(hero).unwrap();
    assert!(sprite.pbr_map.as_ref().is_some_and(|map| map.orm_map().is_some()));
    assert_eq!((sprite.roughness, sprite.surface_factors().metallic), (0.4, 1.0));

    host.record_history(32);
    let input = TickInput::default();
    host.begin_tick(&mut world, &input).unwrap();
    let step = |host: &mut GameplayHost, world: &mut World| {
        host.step(world, DT, &input).unwrap_or_else(|e| panic!("{e}"));
    };
    step(&mut host, &mut world);
    let seen = host.script_field(hero, "look", "seen");
    assert_eq!(seen, Some(horizon::hidl::Value::String("pathtraced".into())));
    assert_eq!(settings(&world), first, "reading changes nothing");

    step(&mut host, &mut world);
    let now = settings(&world);
    assert_eq!(now.preset, PipelinePreset2D::Cinematic);
    assert_eq!((now.gi_rays, now.gi_bounces), (16, 3));
    assert_eq!((now.bloom, now.bloom_intensity, now.bloom_threshold), (true, 0.9, 0.5));
    assert_eq!((now.exposure, now.shadow_softness, now.ambient_intensity), (1.5, 6.0, 0.4));
    assert_eq!(now.tone_map, horizon::graphics::ToneMap::Agx);
    assert_eq!(now.ambient, horizon::core::Color::rgb8(0x20, 0x30, 0x60));

    step(&mut host, &mut world);
    assert_eq!(settings(&world).exposure, 1.75);
    let sprite = world.get::<SpriteRenderer>(hero).unwrap();
    assert_eq!((sprite.roughness, sprite.metallic, sprite.emissive), (0.1, Some(0.9), horizon::core::Color::rgb8(0, 0x33, 0x66)));
    let lamp = world.get::<SceneLight2D>(hero).unwrap().0;
    assert_eq!((lamp.height, lamp.size, lamp.cast_shadows), (12.0, 9.0, true));
    assert_eq!(lamp.color.to_array(), [1.0, 0.5, 0.25]);

    // Maps that are named after the picture go along with it, one that is not there is dropped.
    step(&mut host, &mut world);
    let source = world.get::<SpriteSource>(hero).unwrap();
    assert_eq!((source.normal_path.as_str(), source.orm_path.as_str()), ("run_n.png", ""));
    let sprite = world.get::<SpriteRenderer>(hero).unwrap();
    assert!(sprite.pbr_map.as_ref().is_some_and(|map| map.orm_map().is_none()));

    step(&mut host, &mut world);
    let source = world.get::<SpriteSource>(hero).unwrap();
    assert_eq!((source.normal_path.as_str(), source.emissive_path.as_str()), ("", "other.png"));
    assert!(world.get::<SpriteRenderer>(hero).unwrap().pbr_map.is_some());

    step(&mut host, &mut world);
    let now = settings(&world);
    assert_eq!((now.preset, now.lighting_mode), (PipelinePreset2D::Unlit, LightingMode2D::Unlit));
    assert!(!now.bloom && now.exposure == 1.75, "{now:?}");
    step(&mut host, &mut world);
    assert_eq!(settings(&world).preset, PipelinePreset2D::PathTraced);
    step(&mut host, &mut world);
    assert_eq!(settings(&world).lighting_mode, LightingMode2D::Direct);

    // Rewinding takes the pipeline and the maps back too.
    let end = host.state_digest(&world).unwrap();
    host.rewind_to_tick(&mut world, 3).unwrap();
    assert_eq!(settings(&world).exposure, 1.75);
    assert_eq!(world.get::<SpriteSource>(hero).unwrap().normal_path, "idle_n.png");
    for _ in 3..8 {
        step(&mut host, &mut world);
    }
    // What follows the values is how often each line ran, which counts the rewound ticks twice.
    let cut = |bytes: &[u8]| bytes.windows(6).position(|w| w == b"}line ").unwrap_or(bytes.len());
    let again = host.state_digest(&world).unwrap();
    assert_eq!(end[..cut(&end)], again[..cut(&again)]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_script_has_a_pipeline_where_the_scene_has_none() {
    use horizon::components2d::{LightingMode2D, PipelineSettings2D};
    let root = temp_dir("own-pipeline");
    let (mut host, mut world) = pipeline_project(&root, "", LOOK);
    let count = world.iter().count();
    assert!(PipelineSettings2D::active(&world).is_none());
    host.fixed_tick(&mut world, DT, &TickInput::default()).unwrap();
    // The scene has a lamp, so it goes on as it was rendered before anything named a pipeline.
    let made = PipelineSettings2D::active(&world).unwrap();
    assert_eq!(made.lighting_mode, LightingMode2D::Direct);
    assert_eq!(world.iter().count(), count + 1);
    host.fixed_tick(&mut world, DT, &TickInput::default()).unwrap();
    assert_eq!(world.iter().count(), count + 1);
    let now = PipelineSettings2D::active(&world).unwrap();
    assert_eq!(now.lighting_mode, LightingMode2D::PathTraced);
    let _ = fs::remove_dir_all(root);
}

/// How long a changed script takes to run, from the text that arrives in the game on. `SCRIPTS=100` and other
/// numbers for other sizes, each script has 70 lines.
#[test]
#[ignore = "a measurement"]
fn the_cost_of_a_reload() {
    use std::time::Duration;

    let script = |i: usize, step: i32| {
        let mut text = format!(
            "component Health{i} {{\n    max: int = 120,\n    current: int = 100\n}}\n\n\
             behaviour Foe{i}(speed: f32 = 180.0) for prefabs.Hero {{\n    var ticks: int = 0;\n    \
             var heat: f32 = 0.0;\n    var mode: text = \"idle\";\n"
        );
        for n in 0..4 {
            text += &format!(
                "    func plan{n}(near: f32, far: f32): f32 {{\n        var best = near;\n        \
                 for (k in 0..4) {{\n            let step = near + (far - near) * (k as f32) * 0.25;\n            \
                 if (step * step > best) {{\n                best = step * 0.5 + this.heat;\n            }} else {{\n                \
                 best -= 0.125;\n            }}\n        }}\n        best\n    }}\n"
            );
        }
        text += &format!(
            "    on fixed_tick(dt) {{\n        this.ticks += {step};\n        this.heat = this.heat * 0.9 + dt;\n        \
             let near = this.plan0(this.speed, 4.0) + this.plan1(2.0, this.heat);\n        \
             let far = this.plan2(near, 1.0) - this.plan3(near, 8.0);\n        \
             if (far > 100.0) {{ this.mode = \"run\"; }} else {{ this.mode = \"idle\"; }}\n        \
             me.position = me.position + (this.speed * dt, 0);\n    }}\n}}\n"
        );
        ScriptSource::new(format!("scripts/Foe{i}.hor"), text)
    };
    let ms = |time: Duration| time.as_secs_f64() * 1e3;
    let sizes = std::env::var("SCRIPTS").map_or(vec![1, 15, 106], |n| vec![n.parse().unwrap()]);
    for scripts in sizes {
        let sources: Vec<_> = (0..scripts).map(|i| script(i, 1)).collect();
        let lines: usize = sources.iter().map(|source| source.text.lines().count()).sum();
        let start = Instant::now();
        let mut host = GameplayHost::new(sources, None, Vec::new()).unwrap();
        let boot = start.elapsed();
        assert!(host.vm_mut().await_native(Duration::from_secs(60)));
        let native = start.elapsed();
        host.record_history(256);
        let mut world = World::new();
        for i in 0..scripts {
            let foe = world.spawn(format!("Foe{i}"));
            let binding = horizon::gameplay::ScriptBinding::new(format!("Foe{i}"), Vec::new());
            world.add(foe, binding).unwrap();
        }
        world.initialize_all();
        let tick = |host: &mut GameplayHost, world: &mut World| {
            let start = Instant::now();
            host.step(world, DT, &TickInput::default()).unwrap();
            start.elapsed()
        };
        let steady = (0..100).map(|_| tick(&mut host, &mut world)).min().unwrap();
        let mut times = Vec::new();
        for round in 0..9 {
            let start = Instant::now();
            host.reload_scripts(&mut world, &[script(0, round + 2)]).unwrap();
            let reload = start.elapsed();
            let first = tick(&mut host, &mut world);
            let runs = start.elapsed();
            assert!(host.vm_mut().await_native(Duration::from_secs(60)));
            times.push([reload, first, runs, start.elapsed()]);
        }
        let middle = |at: usize| {
            let mut all: Vec<_> = times.iter().map(|t| t[at]).collect();
            all.sort();
            ms(all[all.len() / 2])
        };
        println!(
            "{scripts} scripts, {lines} lines: start {:.1} ms, compiled after {:.1}, a tick {:.3}; \
             reload {:.1}, first tick {:.3}, the changed line ran after {:.1}, compiled after {:.1}",
            ms(boot), ms(native), ms(steady), middle(0), middle(1), middle(2), middle(3)
        );
    }
}

/// Changes the animator beside it, but only in one of its steps.
struct Hurry {
    steps: u32,
}

impl horizon::scene::Component for Hurry {
    fn fixed_update(&mut self, ctx: &mut horizon::scene::Context<'_>, _dt: f32) {
        self.steps += 1;
        if self.steps == 6 {
            let id = ctx.entity;
            ctx.commands.defer(move |world| {
                world.get_mut::<horizon::components2d::SpriteAnimator>(id).unwrap().speed = 3.0;
            });
        }
    }
}

/// The host only reads again what the world says has changed. A change from outside and one that another component
/// makes in its own step are both there for the script in the next tick, and stay.
#[test]
fn a_script_sees_what_others_do_to_a_component() {
    let script = ScriptSource::new(
        "scripts/Watcher.hor",
        "behaviour Watcher for prefabs.Unit {
    expects { animator: SpriteAnimatorComponent }
    var seen: f64 = 0.0;
    on fixed_tick(dt) { this.seen = me.animator.speed; }
}",
    );
    let mut host = GameplayHost::new(vec![script], None, Vec::new()).unwrap();
    let mut world = World::new();
    let id = world.spawn("Unit");
    world.add(id, horizon::components2d::SpriteAnimator::new()).unwrap();
    world.add(id, Hurry { steps: 0 }).unwrap();
    let mut names = horizon::assets2d::ComponentNames::default();
    names.entries.push(("animator".into(), horizon::assets2d::SPRITE_ANIMATOR.into()));
    world.add(id, names).unwrap();
    world.add(id, horizon::gameplay::ScriptBinding::new("Watcher", Vec::new())).unwrap();
    world.initialize_all();
    let mut seen = Vec::new();
    for tick in 1..=9 {
        if tick == 3 {
            world.get_mut::<horizon::components2d::SpriteAnimator>(id).unwrap().speed = 2.0;
        }
        host.step(&mut world, DT, &TickInput::default()).unwrap();
        match host.script_field(id, "watcher", "seen") {
            Some(horizon::hidl::Value::Number(speed)) => seen.push(speed),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(seen, [1.0, 1.0, 2.0, 2.0, 2.0, 2.0, 3.0, 3.0, 3.0]);
}
