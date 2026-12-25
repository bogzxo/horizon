//! What a script may write that `hidl check` accepts must run in a `GameplayHost`: frame waits, the
//! standard output and math functions, and waits that outlive or end with their entity.
#![cfg(feature = "scripting")]

use horizon::{
    gameplay::{
        FieldOverride, GameplayHost, ReplayChange, ScriptBinding, ScriptSource, TickInput,
    },
    hidl::Value,
    scene::{EntityId, World},
};

const DT: f32 = 1.0 / 60.0;

fn boot(script: &str, units: &[(&str, &str)]) -> (GameplayHost, World, Vec<EntityId>) {
    let host = GameplayHost::new(
        vec![ScriptSource::new("scripts/Probe.hor", script)],
        None,
        Vec::new(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut world = World::new();
    let ids = units
        .iter()
        .map(|(name, behaviour)| {
            let unit = world.spawn(*name);
            if !behaviour.is_empty() {
                world
                    .add(unit, ScriptBinding::new(*behaviour, Vec::new()))
                    .unwrap();
            }
            unit
        })
        .collect();
    world.initialize_all();
    (host, world, ids)
}

fn tick(host: &mut GameplayHost, world: &mut World) {
    host.step(world, DT, &TickInput::default())
        .unwrap_or_else(|f| panic!("{f}"));
}

fn number(host: &GameplayHost, unit: EntityId, instance: &str, field: &str) -> f64 {
    match host.script_field(unit, instance, field) {
        Some(Value::Number(n)) => n,
        other => panic!("{instance}.{field}: {other:?}"),
    }
}

#[test]
fn a_bare_frame_literal_waits_as_long_as_wait_does() {
    let (mut host, mut world, ids) = boot(
        r#"
behaviour Bare() {
    var woke: int = 0;
    var now: int = 0;
    on ready { await 30fr; this.woke = this.now; }
    on fixed_tick(dt) { this.now += 1; }
}
behaviour Wrapped() {
    var woke: int = 0;
    var now: int = 0;
    on ready { await wait(30fr); this.woke = this.now; }
    on fixed_tick(dt) { this.now += 1; }
}
behaviour Timed() {
    var woke: int = 0;
    var now: int = 0;
    on ready { await 500ms; this.woke = this.now; }
    on fixed_tick(dt) { this.now += 1; }
}
"#,
        &[("a", "Bare"), ("b", "Wrapped"), ("c", "Timed")],
    );
    for _ in 0..45 {
        tick(&mut host, &mut world);
    }
    let bare = number(&host, ids[0], "bare", "woke");
    assert_eq!(bare, number(&host, ids[1], "wrapped", "woke"));
    assert!((29.0..=31.0).contains(&bare), "{bare}");
    let timed = number(&host, ids[2], "timed", "woke");
    assert!((29.0..=31.0).contains(&timed), "{timed}");
}

#[test]
fn print_and_every_math_function_run() {
    let (mut host, mut world, ids) = boot(
        r#"
behaviour Sums(x: f32 = 0.5, two: f32 = 2.0) {
    var total: f32 = 0.0;
    var done: int = 0;
    on ready {
        println("hello");
        print("there ");
        let x = this.x;
        let a = sin(x) + cos(x) + atan2(x, this.two) / 1deg + sqrt(this.two);
        let b = abs(x) + min(x, this.two) + max(x, this.two) + clamp(this.two, x, x);
        let c = floor(x) + ceil(x) + round(this.two) + lerp(x, this.two, x);
        let d = sin(x) + cos(x) + atan2(x, this.two) / 1deg + sqrt(this.two);
        let e = abs(x) + min(x, this.two) + max(x, this.two) + clamp(this.two, x, x);
        let f = floor(x) + ceil(x) + round(this.two) + lerp(x, this.two, x);
        this.total = (a + b + c) - (d + e + f);
        this.done = 1;
    }
}
"#,
        &[("a", "Sums")],
    );
    tick(&mut host, &mut world);
    assert_eq!(number(&host, ids[0], "sums", "done"), 1.0);
    assert!(number(&host, ids[0], "sums", "total").abs() < 1e-4);
    assert_eq!(host.take_output(), "hello\nthere ");
    assert_eq!(host.take_output(), "");
}

/// Both tasks finish before the same tick, so the VM resumes one waiter along with the other and
/// only reports the next wait of one. The entity of either must still take its wait with it.
#[test]
fn destroying_an_entity_ends_its_wait_when_two_tasks_finish_together() {
    const SCRIPT: &str = r#"
thread func twice(n: int): int { n * 2 }

behaviour First() {
    on ready {
        await twice(1);
        await wait(20fr);
        destroy(world.query(victim_a)[0]);
    }
}
behaviour Second() {
    on ready {
        await twice(2);
        await wait(20fr);
        destroy(world.query(victim_b)[0]);
    }
}
"#;
    for doomed in [0, 1] {
        let (mut host, mut world, ids) = boot(SCRIPT, &[("a", "First"), ("b", "Second")]);
        let victims: Vec<_> = ["victim_a", "victim_b"]
            .into_iter()
            .map(|tag| {
                let id = world.spawn(tag);
                world.entity_mut(id).unwrap().tags = vec![tag.to_owned()];
                id
            })
            .collect();
        tick(&mut host, &mut world);
        std::thread::sleep(std::time::Duration::from_millis(100));
        tick(&mut host, &mut world);
        world.destroy(ids[doomed]);
        // On a busy computer the tasks take longer than the wait above.
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while world.contains(victims[1 - doomed]) && std::time::Instant::now() < patience {
            tick(&mut host, &mut world);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for _ in 0..60 {
            tick(&mut host, &mut world);
        }
        assert!(world.contains(victims[doomed]), "destroyed {doomed} still acted");
        assert!(!world.contains(victims[1 - doomed]), "the other went on");
    }
}

const RUNNER: &str = r#"
behaviour Runner(speed: f32 = 60.0) {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        me.at = me.at + (this.speed * dt + input.axis(move), 0.0);
    }
}
"#;

fn run_recorded(ticks: u32) -> (GameplayHost, World, EntityId) {
    let (mut host, mut world, ids) = boot(RUNNER, &[("Hero", "Runner")]);
    host.record_history(64);
    for i in 0..ticks {
        let axis = if i >= 10 { 1.0 } else { 0.0 };
        host.step(&mut world, DT, &TickInput::default().with("move", axis, axis != 0.0, false))
            .unwrap_or_else(|f| panic!("{f}"));
    }
    (host, world, ids[0])
}

#[test]
fn a_counterfactual_run_shows_both_paths_and_changes_nothing() {
    let (mut host, mut world, hero) = run_recorded(20);
    let x = world.transform(hero).unwrap().position.x;
    let trail = host.entity_trail(&mut world, hero);
    assert_eq!(trail.last().unwrap().tick, 20);
    assert_eq!(trail.last().unwrap().position.x, x);

    let change = ReplayChange {
        fields: vec![FieldOverride {
            instance: "runner".into(),
            field: "speed".into(),
            value: Value::Number(120.0),
        }],
        ..ReplayChange::default()
    };
    let preview = host
        .preview_replay(&mut world, DT, hero, 5, &change)
        .unwrap();
    assert_eq!(preview.before.last().unwrap().position.x, x);
    assert_eq!(preview.after.len(), preview.before.len());
    // Fifteen ticks at one unit more each, with the same input.
    let further = preview.after.last().unwrap().position.x - x;
    assert!((further - 15.0).abs() < 1e-3, "{further}");
    assert_eq!(host.tick(), 20);
    assert_eq!(world.transform(hero).unwrap().position.x, x);
    assert_eq!(number(&host, hero, "runner", "speed"), 60.0);
    assert_eq!(host.entity_trail(&mut world, hero), trail);

    // A changed script, from the same tick.
    let script = ScriptSource::new("scripts/Probe.hor", RUNNER.replace("this.speed * dt", "0.0"));
    let change = ReplayChange {
        scripts: vec![script],
        ..ReplayChange::default()
    };
    let preview = host
        .preview_replay(&mut world, DT, hero, 5, &change)
        .unwrap();
    assert!(preview.after.last().unwrap().position.x < x);
    assert_eq!(host.sources()[0].text, RUNNER);
    tick(&mut host, &mut world);
    assert!((world.transform(hero).unwrap().position.x - x - 1.0).abs() < 1e-3);

    // Keeping the new run replaces the history.
    let change = ReplayChange {
        fields: vec![FieldOverride {
            instance: "runner".into(),
            field: "speed".into(),
            value: Value::Number(0.0),
        }],
        ..ReplayChange::default()
    };
    let kept = host
        .replay_from_tick(&mut world, DT, hero, 5, &change)
        .unwrap();
    assert_eq!(host.tick(), 21);
    assert_eq!(
        host.entity_trail(&mut world, hero).last().unwrap(),
        kept.after.last().unwrap()
    );
}

#[test]
fn a_moved_entity_names_the_line_that_moved_it() {
    let (mut host, mut world, hero) = run_recorded(3);
    let before = host.state_digest(&world).unwrap();
    let writer = host.last_pose_writer(&mut world, DT, hero).expect("the script moved it");
    assert_eq!(writer.path, "scripts/Probe.hor");
    assert_eq!(writer.line, 6);
    assert_eq!(writer.hook, "on fixed_tick");
    assert_eq!(writer.tick, 3);
    assert_eq!(host.scene_path(hero), Some("Hero"));
    assert!(host.state_digest(&world).unwrap() == before, "asking changed something");
}

#[test]
fn the_line_that_moved_it_is_one_that_ran() {
    let source = "behaviour Turner() {
    on fixed_tick(dt) {
        if (input.axis(move) > 5.0) { this.leap(); }
        this.walk();
    }
    func leap() {
        me.at = (100.0, 0.0);
    }
    func walk() {
        me.at = me.at + (1.0, 0.0);
    }
}
";
    let (mut host, mut world, ids) = boot(source, &[("Hero", "Turner")]);
    host.record_history(64);
    for _ in 0..3 {
        tick(&mut host, &mut world);
    }
    assert!(host.line_counts().is_empty(), "recording alone counts nothing");
    let writer = host.last_pose_writer(&mut world, DT, ids[0]).expect("the script moved it");
    assert_eq!(writer.line, 10);
    assert!(!host.vm().counters_enabled());
}

#[test]
fn lines_are_counted_while_somebody_asks() {
    let (mut host, mut world, _) = run_recorded(3);
    assert!(host.heatmap().is_empty(), "asking starts it");
    for _ in 0..4 {
        tick(&mut host, &mut world);
    }
    let heat = host.heatmap();
    assert!(heat.iter().any(|l| l.line == 6 && l.executions == 4), "{heat:?}");

    // Going back plays ticks again that were counted already.
    let last = host.tick();
    host.rewind_to_tick(&mut world, last - 1).unwrap();
    host.rewind_to_tick(&mut world, last).unwrap();
    assert_eq!(host.heatmap(), heat);
    tick(&mut host, &mut world);
    let heat = host.heatmap();
    assert!(heat.iter().any(|l| l.line == 6 && l.executions == 5), "{heat:?}");
}

#[test]
fn a_behaviour_names_its_prefab_however_its_header_is_laid_out() {
    let (mut host, mut world, ids) = boot(
        "behaviour Follow(\n    speed: f32 = 1.0,\n) for prefabs.coin {\n    on fixed_tick(dt) { me.rotation = 1deg; }\n}\n",
        &[("a", "Follow")],
    );
    tick(&mut host, &mut world);
    assert_eq!(host.declared_prefab(ids[0]).as_deref(), Some("coin"));
}
