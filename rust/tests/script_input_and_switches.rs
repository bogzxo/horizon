//! Key presses as scripts count them, from the device to a replay, and components that a script switches off.
#![cfg(feature = "scripting")]

use std::{collections::BTreeMap, io};

use horizon::{
    assets2d::{Registry, SceneSpec, SpawnReport},
    components2d::{Hitbox2D, Hurtbox2D},
    gameplay::{GameplayHost, InputBinder, ProjectFiles, ReplayChange, ScriptProject},
    hidl::Value,
    input::{InputEvent, InputState, Key},
    scene::{EntityId, World},
};

const DT: f32 = 1.0 / 60.0;

struct Files(BTreeMap<String, Vec<u8>>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
}

/// A project of one script and one scene, booted.
fn boot(script: &str, scene: &str) -> (GameplayHost, World) {
    let (host, world, report) = boot_with(script, scene);
    assert!(report.is_clean(), "{report:?}");
    (host, world)
}

fn boot_with(script: &str, scene: &str) -> (GameplayHost, World, SpawnReport) {
    let files = [
        ("project.hor", "project { actions: [jump, toggle_view, quit] }"),
        ("scripts/Probe.hor", script),
        ("scenes/Main.scene.hor", scene),
    ];
    let files = Files(files.iter().map(|(path, text)| (path.to_string(), text.as_bytes().to_vec())).collect());
    let mut host = GameplayHost::for_project(ScriptProject::scan(&files), None).unwrap_or_else(|e| panic!("{e}"));
    let mut world = World::new();
    let report = SceneSpec::parse(scene).unwrap().apply(&mut world, host.registry());
    world.initialize_all();
    host.record_history(64);
    (host, world, report)
}

fn number(host: &GameplayHost, entity: EntityId, field: &str) -> f64 {
    match host.script_field(entity, "probe", field) {
        Some(Value::Number(number)) => number,
        other => panic!("{field} is {other:?}"),
    }
}

const COUNTER: &str = r#"
behaviour Probe {
    var presses: int = 0;
    var held: int = 0;
    on fixed_tick(dt) {
        if (input.pressed(jump)) this.presses += 1;
        if (input.held(jump)) this.held += 1;
    }
}
"#;

/// Plays key events through the binder, some frames with two ticks and some with none.
fn a_press_counts_once(scene: &str, is_3d: bool) {
    let (mut host, mut world) = boot(COUNTER, scene);
    let binder = InputBinder::new(Vec::new());
    let mut binder = if is_3d { binder.in_3d() } else { binder };
    let mut input = InputState::default();
    // The events of a frame, and how many ticks it has.
    let frames: &[(&[bool], usize)] = &[
        (&[], 1),
        (&[true], 2),        // the first press, held for five ticks
        (&[], 1),
        (&[], 2),
        (&[false], 1),
        (&[true], 0),        // the second goes down and up between two ticks
        (&[false], 0),
        (&[], 2),
        (&[true, false], 2), // the third within one frame
        (&[], 1),
    ];
    for (keys, ticks) in frames {
        for &down in *keys {
            input.push(InputEvent::key(Key::Space, down));
        }
        binder.observe(&input);
        for _ in 0..*ticks {
            let tick = binder.take_tick_input_for(&input, DT);
            host.step(&mut world, DT, &tick).unwrap_or_else(|fault| panic!("{fault}"));
        }
        input.end_frame();
    }
    let probe = world.find("Probe").unwrap();
    let counts = |host: &GameplayHost| (number(host, probe, "presses"), number(host, probe, "held"));
    let end = host.tick();
    assert_eq!(counts(&host), (3.0, 5.0));

    // Played again from the start with the inputs that were recorded, and stopped in the middle on the way.
    let change = ReplayChange::default();
    host.replay_from_tick(&mut world, DT, probe, 0, &change).unwrap();
    assert_eq!((host.tick(), counts(&host)), (end, (3.0, 5.0)));
    host.rewind_to_tick(&mut world, 2).unwrap();
    assert_eq!(counts(&host), (1.0, 1.0));
    host.rewind_to_tick(&mut world, 3).unwrap();
    assert_eq!(counts(&host), (1.0, 2.0), "the second tick of the frame only sees the key held");
}

#[test]
fn a_press_counts_once_in_2d() {
    a_press_counts_once("scene 2d\nentity Probe { Probe probe {} }\n", false);
}

#[cfg(feature = "nanite")]
#[test]
fn a_press_counts_once_in_3d() {
    a_press_counts_once("scene 3d\nentity Probe { Probe probe {} }\n", true);
}

const QUITTER: &str = r#"
behaviour Probe {
    var ticks: int = 0;
    on fixed_tick(dt) {
        if input.pressed(quit) { quit(); }
        this.ticks += 1;
    }
}
"#;

/// Escape ends the game after its tick, and going back to that tick or over it doesn't.
#[test]
fn a_script_ends_the_game_once() {
    let (mut host, mut world) = boot(QUITTER, "scene 2d\nentity Probe { Probe probe {} }\n");
    let mut binder = InputBinder::new(vec!["quit".into()]);
    let mut input = InputState::default();
    let probe = world.find("Probe").unwrap();
    for tick in 1..=6 {
        input.push(InputEvent::key(Key::Escape, tick == 4));
        binder.observe(&input);
        let given = binder.take_tick_input_for(&input, DT);
        host.step(&mut world, DT, &given).unwrap_or_else(|fault| panic!("{fault}"));
        input.end_frame();
        assert_eq!(number(&host, probe, "ticks"), f64::from(tick), "the tick runs to its end");
        assert_eq!((host.take_quit(), host.take_quit()), (tick == 4, false), "{tick}");
    }
    host.rewind_to_tick(&mut world, 4).unwrap();
    assert!(!host.take_quit());
    host.rewind_to_tick(&mut world, 6).unwrap();
    host.replay_from_tick(&mut world, DT, probe, 0, &ReplayChange::default()).unwrap();
    assert_eq!((host.tick(), host.take_quit()), (6, false));
}

/// A function of that name of the script's own is the one it means.
#[test]
fn a_script_may_have_its_own_quit() {
    let own = QUITTER.replace("on fixed_tick", "func quit() { this.ticks += 100; }\n    on fixed_tick");
    let own = own.replace("if input.pressed(quit) ", "if this.ticks == 2 ");
    let (mut host, mut world) = boot(&own, "scene 2d\nentity Probe { Probe probe {} }\n");
    for _ in 0..3 {
        host.step(&mut world, DT, &Default::default()).unwrap_or_else(|fault| panic!("{fault}"));
    }
    let probe = world.find("Probe").unwrap();
    assert_eq!((number(&host, probe, "ticks"), host.take_quit()), (103.0, false));
}

const SWITCHER: &str = r#"
behaviour Probe {
    var ticks: int = 0;
    var hits: int = 0;
    var was_on: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if (me.claw.enabled) this.was_on += 1;
        if (this.ticks == 3) me.claw.enabled = false;
        if (this.ticks == 6) me.claw.enabled = true;
    }
}
behaviour Target {
    var hits: int = 0;
    func on_hit(hit) { this.hits += 1; }
}
"#;

#[test]
fn a_script_switches_a_hitbox_off_and_on() {
    let scene = r#"scene 2d
entity Probe { Probe probe {}, Hitbox2D claw { size: (20, 20), layer: 1, mask: 2 } }
entity Dummy { Target probe {}, Hurtbox2D body { size: (20, 20), layer: 2, mask: 1 } }
"#;
    let (mut host, mut world) = boot(SWITCHER, scene);
    let (probe, dummy) = (world.find("Probe").unwrap(), world.find("Dummy").unwrap());
    assert!(world.get::<Hitbox2D>(probe).is_some() && world.get::<Hurtbox2D>(dummy).is_some());
    let mut hits = Vec::new();
    for _ in 0..9 {
        host.step(&mut world, DT, &Default::default()).unwrap_or_else(|fault| panic!("{fault}"));
        hits.push(number(&host, dummy, "hits"));
    }
    assert_eq!(host.take_output(), "", "nothing was refused");
    // On for ticks 1, 2, 3 and from 7 on, as the script reads it. A hit arrives one tick after it lands.
    assert_eq!(number(&host, probe, "was_on"), 6.0);
    assert_eq!(hits, [0.0, 1.0, 2.0, 2.0, 2.0, 2.0, 3.0, 4.0, 5.0]);
    // A rewind brings the switch back too.
    let switch = |world: &World| world.entity(probe).unwrap().component_infos().all(|info| info.enabled);
    host.rewind_to_tick(&mut world, 4).unwrap();
    assert!(!switch(&world));
    host.rewind_to_tick(&mut world, 2).unwrap();
    assert!(switch(&world));
}

/// Every type of the engine that a scene can name, whatever properties it has.
#[test]
fn every_component_has_a_switch_for_scripts() {
    let registry = Registry::standard();
    let mut names: Vec<String> = registry.components().into_iter().map(|c| c.short_name).collect();
    names.retain(|name| !name.ends_with("3D") && name != "Transform2D");
    names.sort();
    names.dedup();
    for known in ["Camera2DController", "Hitbox2D", "Collider2D", "CanvasLayer", "AudioSource2D"] {
        assert!(names.iter().any(|name| name == known), "no {known} in {names:?}");
    }
    let mut wrong = Vec::new();
    for name in names {
        let scene = format!("scene 2d\nentity Probe {{ Probe probe {{}}, {name} part {{}} }}\n");
        let script = r#"
behaviour Probe {
    var seen: int = 0;
    on fixed_tick(dt) {
        if (this.seen == 0 && me.part.enabled == true) this.seen = 1;
        else if (this.seen == 1 && me.part.enabled == false) this.seen = 2;
        me.part.enabled = false;
    }
}
"#;
        let (mut host, mut world, report) = boot_with(script, &scene);
        if !report.is_clean() {
            // A map is nothing without its file, and there is none here.
            assert!(name == "TileMap", "{name}: {report:?}");
            continue;
        }
        for _ in 0..2 {
            host.step(&mut world, DT, &Default::default()).unwrap_or_else(|fault| panic!("{name}: {fault}"));
        }
        let probe = world.find("Probe").unwrap();
        let seen = number(&host, probe, "seen");
        let output = host.take_output();
        let read = registry.get_property(&world, probe, &name, "Enabled");
        if seen != 2.0 || !output.is_empty() || read != Some(Value::Bool(false)) {
            wrong.push(format!("{name}: seen {seen}, world {read:?}, printed {output:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
