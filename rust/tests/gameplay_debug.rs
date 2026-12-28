//! A debugger in a game that runs, in 2D and in 3D. The scripts stop in the middle of a tick, the world stands
//! still, and when it all goes on the game is where it would have been without.
#![cfg(all(feature = "scripting", feature = "nanite"))]

use std::{collections::BTreeMap, io, sync::Arc, time::Duration};

use horizon::{
    assets2d::{Assets2D, SceneAssets, SpawnContext, SpawnReport},
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, ProjectFiles, ReplayChange, ScriptProject, ScriptSource, TickInput, Went, set_scene_gravity},
    scene::World,
};
use serde_json::{Value as Json, json};

const DT: f32 = 1.0 / 60.0;
const MANIFEST: &str = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose, layers: [world, actors], tags: [drone] }";
const SHARED: &str = r#"thread func twice(n: int): int { n * 2 }
var total: int = 0;
func note(n: int): int {
    total = (total * 31 + n) % 1000003;
    total
}
func first(n: int): int {
    note(n);
    n * 3
}
component Marks {
    count: int = 2,
    next: int = 5
}
behaviour Walker(stride: int = 1) {
    var begun: int = first(4);
    var count: int = 0;
    var seen: int = 0;
    on ready {
        this.count = note(this.stride + this.begun);
        await 2fr;
        note(23);
    }
    on enable { note(20); }
    on disable { note(21); }
    on destroy {
        println($"gone {total}");
        note(22);
    }
    on fixed_tick(dt) {
        this.count += 1;
        let v = note(this.count) % 5;
        me.position = me.position + MOVE;
        if (this.count % 9 == 4) { scene.Lamp.enabled = false; }
        if (this.count % 9 == 7) { scene.Lamp.enabled = true; }
        if (this.count % 8 == 1 && world.query(drone).length < 4) { spawn(prefabs.Drone, at: me.position); }
        if (this.count % 8 == 5) {
            let all = world.query(drone);
            if (all.length > 0) { destroy(all[0]); }
        }
    }
    on tick(dt) {
        this.seen += note(this.seen) % 7;
        println($"{total}");
    }
    func on_hit(hit) { note(hit.damage); }
    func on_contact(contact: dynamic) { note(contact.began ? 71 : 72); }
}
behaviour Patrol(pace: int = 3) {
    on ready {
        var round = 0;
        while (round < 400) {
            await 2fr;
            round += 1;
            note(round * this.pace);
            let far = await twice(round);
            note(far as int);
        }
    }
    on enable { note(30 + this.pace); }
    on disable { note(40 + this.pace); }
}
// Starts what it calls beside itself, which wins, loses or runs out of time.
behaviour Racer(pace: int = 2) {
    var level: float = 0.0;
    on change level(old) {
        note(this.level > old ? 81 : 82);
        await 1fr;
        note(83);
    }
    on ready {
        var round = 0;
        while (round < 400) {
            round += 1;
            if (round % 4 == 1) { tween(this.level, to: round as float, time: 100ms); }
            if (round % 7 == 0) { this.level = 0.0; }
            let won = await race(this.walk(round % 4, 80), this.nested(round), 3fr);
            note(won == null ? 1 : won as int);
            let (a, b) = await all(this.walk(1, 90), twice(round));
            note(a as int + b as int);
            let late = try await this.nested(round) within 2fr else 7;
            note(late as int);
            let beside = this.beside(round);
            if (round % 3 == 0) { beside.paused = true; await 2fr; beside.paused = false; }
            if (round % 5 == 0) { beside.stop(); }
            note((try await beside else 9) as int);
        }
    }
    async func beside(n: int): int { note(this.walk(n % 2, n)); await 1fr; this.pace + n }
    func walk(frames: int, what: int): int {
        for (i in 0..frames) {
            await 1fr;
            note(what + i);
        }
        what * this.pace
    }
    func nested(n: int): int {
        let one = await race(this.walk(4, n), this.walk(n % 5, n + 3));
        note(one as int);
        one as int
    }
}
"#;
const FLAT: &str = r#"scene 2d
entity Hero { position: (100, 50), Walker walker { stride: 2 }, Marks marks {}, Hurtbox2D body { size: (20, 20), layer: 2, mask: 1 } }
entity Claw { position: (100, 50), Patrol patrol {}, Hitbox2D claw { size: (90, 20), layer: 1, mask: 2 } }
entity Lamp { Patrol patrol { pace: 5 }, Walker walker {}, Racer racer {} }
"#;
const SPACE: &str = r#"scene 3d
entity Floor { position: (0, -0.5, 0), layer: world, PrototypeBlock3D block { size: (40, 1, 40) } }
entity Hero { position: (0, 0.6, 0), Walker walker { stride: 2 }, Marks marks {}, RigidBody3D body {}, Collider3D hull {} }
entity Guard { position: (3, 1, 0), Patrol patrol {}, RigidBody3D body {}, Collider3D hull {} }
entity Lamp { position: (0, 9, 0), Patrol patrol { pace: 5 }, Walker walker {}, Racer racer {} }
"#;
const DRONE: &str = "prefab 3d\nentity Drone { tags: [drone], Patrol patrol { pace: 7 }, Walker walker { stride: 4 }, Racer racer { pace: 3 } }\n";

struct Files(BTreeMap<String, Vec<u8>>);
impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
}

struct Game {
    host: GameplayHost,
    world: World,
    source: String,
    seq: u64,
    said: Vec<Json>,
}

impl Game {
    fn new(in_space: bool) -> Self {
        let by = if in_space { "vec3(0.01 * v, 0.0, 0.0)" } else { "(0.1 * v, 0.0)" };
        Self::of(in_space, &SHARED.replace("MOVE", by))
    }
    fn of(in_space: bool, source: &str) -> Self {
        Self::in_scene(in_space, source, if in_space { SPACE } else { FLAT })
    }
    fn in_scene(in_space: bool, source: &str, scene: &str) -> Self {
        Self::with(in_space, source, scene, &[])
    }
    /// With scripts of its own beside the one all have.
    fn with(in_space: bool, source: &str, scene: &str, scripts: &[(&str, &str)]) -> Self {
        let mut game = Self::without_history(in_space, source, scene, scripts);
        game.host.record_history(64);
        game
    }
    fn without_history(in_space: bool, source: &str, scene: &str, scripts: &[(&str, &str)]) -> Self {
        let source = source.to_owned();
        let drone = if in_space { DRONE.to_owned() } else { DRONE.replace("3d", "2d") };
        let files = [
            ("project.hor", MANIFEST),
            ("scripts/Game.hor", source.as_str()),
            ("scenes/Main.scene.hor", scene),
            ("prefabs/Drone.prefab.hor", drone.as_str()),
        ];
        let files = files.iter().chain(scripts).map(|(path, text)| ((*path).to_owned(), (*text).into()));
        let files = Files(files.collect());
        let store = MemorySource::from_entries(files.0.clone()).unwrap();
        let store = Assets2D::new(Arc::new(ContentStore::new(Arc::new(store))));
        let path = "scenes/Main.scene.hor";
        let assets = SceneAssets::new(&store, path);
        let project = ScriptProject::scan(&files);
        assert_eq!(project.is_3d, in_space);
        let host = GameplayHost::for_project(project, Some(assets.clone()));
        let host = host.unwrap_or_else(|e| panic!("{e}"));
        let spec = assets.scene_spec(path).unwrap();
        let mut world = World::new();
        world.resources.insert(assets.clone());
        let report = spec.apply_with(&mut world, host.registry(), Some(&assets));
        assert!(report.is_clean(), "{report:?}");
        set_scene_gravity(&mut world, &spec);
        world.initialize_all();
        Self {
            host,
            world,
            source,
            seq: 0,
            said: vec![],
        }
    }
    fn line(&self, text: &str) -> usize {
        let at = self.source.lines().position(|l| l.contains(text));
        at.unwrap_or_else(|| panic!("no line has {text}")) + 1
    }

    /// One tick, or what runs of it until a script stops.
    fn step(&mut self) {
        // However fast the workers are.
        self.host.vm_mut().settle_worker_telemetry(Duration::from_secs(20));
        let step = self.host.step(&mut self.world, DT, &TickInput::default());
        step.unwrap_or_else(|fault| panic!("{fault}"));
        self.said.extend(self.host.take_debug_messages());
    }
    fn answer(&mut self, command: &str, arguments: Json) -> Json {
        self.seq += 1;
        let message = json!({"type":"request","seq":self.seq,"command":command,"arguments":arguments});
        self.host.debug_message(Some("/games/one"), &message);
        let new = self.host.take_debug_messages();
        self.said.extend(new);
        let mine = |m: &&Json| m["type"] == "response" && m["request_seq"] == self.seq;
        self.said.iter().rev().find(mine).expect("an answer").clone()
    }
    fn ask(&mut self, command: &str, arguments: Json) -> Json {
        let answer = self.answer(command, arguments);
        assert_eq!(answer["success"], true, "{answer}");
        answer["body"].clone()
    }
    fn attach(&mut self) {
        self.ask("initialize", json!({}));
        self.ask("attach", json!({}));
        self.ask("configurationDone", json!({}));
    }
    fn breakpoints(&mut self, lines: &[usize]) {
        let lines: Vec<Json> = lines.iter().map(|line| json!({"line":line})).collect();
        let source = json!({"path":"/games/one/scripts/Game.hor"});
        let body = self.ask("setBreakpoints", json!({"source":source,"breakpoints":lines}));
        for on in body["breakpoints"].as_array().unwrap() {
            assert_eq!(on["verified"], true, "{on}");
        }
    }
    fn stop(&self) -> (String, usize) {
        let stop = self.said.iter().rev().find(|m| m["event"] == "stopped").expect("a stop");
        let line = stop["body"]["hidl"]["line"].as_u64().unwrap() as usize;
        (stop["body"]["reason"].as_str().unwrap().into(), line)
    }
    fn value(&mut self, expression: &str) -> String {
        let trace = self.ask("stackTrace", json!({"threadId":1}));
        let frame = trace["stackFrames"][0]["id"].clone();
        let body = self.ask("evaluate", json!({"expression":expression,"frameId":frame}));
        body["result"].as_str().unwrap().into()
    }
    /// Where everything is, what the scripts hold and wait for, and what they printed.
    fn state(&mut self) -> (String, String) {
        let mut text: String = self
            .world
            .iter()
            .map(|(id, entity)| {
                let matrix = self.world.world_matrix(id).map(|m| m.to_cols_array().map(f32::to_bits));
                format!("{} {} {matrix:?}\n", entity.name, self.world.hierarchy_enabled(id))
            })
            .collect();
        // How often a line ran is counted from the time the debugger came.
        let image = self.host.vm_image().unwrap();
        text.extend(image.lines().filter(|l| !l.starts_with("line ")).flat_map(|l| [l, "\n"]));
        (text, self.host.take_output())
    }
}

/// The state after each of `ticks`, of a game nobody disturbs, whose host relies on nobody to tell what changed.
fn undisturbed(in_space: bool, ticks: usize) -> Vec<(String, String)> {
    let mut game = Game::new(in_space);
    game.host.look_at_everything(true);
    (0..ticks)
        .map(|_| {
            game.step();
            game.state()
        })
        .collect()
}
fn same(tick: usize, is: &(String, String), was: &(String, String)) {
    assert_eq!(is.1, was.1, "what tick {tick} printed");
    if is.0 != was.0 {
        let at = is.0.bytes().zip(was.0.bytes()).take_while(|(a, b)| a == b).count();
        let part = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(200)..(at + 80).min(s.len())]).into_owned();
        panic!("tick {tick} differs:\n{}\n\n{}", part(&is.0), part(&was.0));
    }
}

#[test]
fn a_game_that_stops_anywhere_ends_up_in_the_same_place() {
    const TICKS: usize = 60;
    for in_space in [false, true] {
        let was = undisturbed(in_space, TICKS);
        let mut game = Game::new(in_space);
        for (tick, was) in was.iter().enumerate() {
            game.step();
            same(tick, &game.state(), was);
        }
        let mut lines = std::collections::BTreeSet::new();
        for seed in 0..12u64 {
            let mut random = Random(seed * 77 + 5);
            let mut game = Game::new(in_space);
            let begins = [0, 0, 1, 7][random.below(4)];
            let all: Vec<usize> = game.source.lines().enumerate().filter(|(_, l)| {
                ["note(", "println", "this.count", "round += 1", "await", "n * 3"].iter().any(|t| l.contains(t)) && !l.contains("func ")
            }).map(|(at, _)| at + 1).collect();
            for (tick, was) in was.iter().enumerate() {
                if tick == begins {
                    game.attach();
                }
                if tick >= begins && random.below(3) == 0 {
                    let some: Vec<usize> = (0..random.below(5)).map(|_| all[random.below(all.len())]).collect();
                    game.breakpoints(&some);
                }
                if tick >= begins && random.below(9) == 0 {
                    game.ask("pause", json!({"threadId":1}));
                }
                game.step();
                while game.host.is_stopped() {
                    lines.insert(game.stop());
                    // The world waits for as long as it takes.
                    game.step();
                    assert!(game.host.is_stopped());
                    assert!(game.host.rewind_to_tick(&mut World::new(), 1_000_000).is_err());
                    let trace = game.ask("stackTrace", json!({"threadId":1}));
                    assert!(trace["totalFrames"].as_u64() > Some(0));
                    let how = ["continue", "continue", "next", "stepIn", "stepOut"][random.below(5)];
                    game.ask(how, json!({"threadId":1}));
                    game.step();
                }
                same(tick, &game.state(), was);
            }
        }
        assert!(lines.len() > 25, "{lines:?}");
    }
}

/// Everything about an entity is known once a script's write to its component is in the world, but not what somebody
/// else changed in the meantime.
#[test]
fn a_tag_that_is_set_during_a_stop_is_seen_afterwards() {
    const SOURCE: &str = r#"component Marks { count: int = 2, next: int = 5 }
behaviour Walker(stride: int = 1) {
    on fixed_tick(dt) {
        if (this.stride == 2) {
            me.marks.count += 1;
            println("here");
            println($"{world.query(drone).length} {drone in me.tags}");
        }
    }
}
behaviour Patrol(pace: int = 3) { on ready { } }
behaviour Racer(pace: int = 2) { on ready { } }
"#;
    for in_space in [false, true] {
        let mut game = Game::of(in_space, SOURCE);
        (0..3).for_each(|_| game.step());
        assert!(game.host.take_output().ends_with("here\n0 false\n"));
        game.attach();
        game.breakpoints(&[game.line("here")]);
        game.step();
        assert!(game.host.is_stopped());
        let hero = game.world.find("Hero").unwrap();
        game.world.entity_mut(hero).unwrap().tags = vec!["fast".into(), "drone".into()];
        game.breakpoints(&[]);
        game.ask("continue", json!({"threadId":1}));
        game.step();
        assert!(!game.host.is_stopped());
        game.host.take_output();
        game.step();
        assert_eq!(game.host.take_output(), "here\n1 true\n");
    }
}

/// Which script costs what, over as many ticks as somebody wants to know about.
#[test]
fn a_debugger_counts_what_many_ticks_cost() {
    // One that is there in every tick, beside those that come and go.
    const CLOCK: &str = "behaviour Clock {\n    var ticks: int = 0;\n    on fixed_tick(dt) { this.ticks += 1; }\n}\n";
    let source = SHARED.replace("MOVE", "(0.1 * v, 0.0)") + CLOCK;
    let mut game = Game::in_scene(false, &source, &format!("{FLAT}entity Clock {{ Clock clock {{}} }}\n"));
    game.attach();
    (0..3).for_each(|_| game.step());
    // The editor counts the lines as well, and nobody asks it again.
    game.host.heatmap();
    game.ask("hidl/countCosts", json!({}));
    let hook = game.line("behaviour Clock") + 2;
    let calls = |game: &mut Game| {
        let body = game.ask("hidl/functionCosts", json!({}));
        let rows = body["functions"].as_array().unwrap();
        for row in rows {
            assert_eq!(row["path"], "/games/one/scripts/Game.hor", "{row}");
        }
        rows.iter().find(|row| row["line"] == hook).map_or(0, |row| row["calls"].as_u64().unwrap())
    };
    assert_eq!(calls(&mut game), 0);
    (0..20).for_each(|_| game.step());
    assert_eq!(calls(&mut game), 20);

    // Ticks that only run to get back to a place are not counted twice.
    let tick = game.host.tick();
    game.host.rewind_to_tick(&mut game.world, tick - 5).unwrap();
    assert_eq!(calls(&mut game), 20);
    // The editor's counting ends after five seconds.
    std::thread::sleep(Duration::from_millis(5_050));
    (0..10).for_each(|_| game.step());
    assert_eq!(calls(&mut game), 30);

    // Both are done by now.
    game.ask("hidl/countCosts", json!({"on":false}));
    game.step();
    assert!(!game.host.vm().counters_enabled());
}

#[test]
fn the_world_waits_and_the_editor_is_heard() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.host.await_debugger(true);
        assert!(game.host.awaits_debugger());
        game.attach();
        assert!(!game.host.awaits_debugger());
        // The first line of the first tick.
        game.breakpoints(&[game.line("this.count = note(this.stride")]);
        game.step();
        assert_eq!(game.stop(), ("breakpoint".into(), game.line("this.count = note(this.stride")));
        assert_eq!(game.value("this.stride"), "2");
        let trace = game.ask("stackTrace", json!({"threadId":1}));
        assert_eq!(trace["stackFrames"][0]["source"]["path"], "/games/one/scripts/Game.hor");
        assert_eq!(game.host.go_on(&mut game.world).unwrap(), Went::Stopped);

        // A question about the history has to wait, a saved script is taken after the tick.
        assert!(game.host.step_forward(&mut game.world, DT, &TickInput::default()).is_err());
        let next = game.source.replace("println($\"{total}\");", "println($\"new {total}\");");
        game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", next)]).unwrap();
        game.breakpoints(&[]);
        game.ask("continue", json!({"threadId":1}));
        game.step();
        assert!(!game.host.is_stopped());
        assert!(!game.host.take_output().contains("new"));
        game.step();
        assert!(game.host.take_output().contains("new"));

        // A breakpoint in the new code, then the game goes back in time instead of on.
        game.breakpoints(&[game.line("this.seen +=")]);
        game.step();
        assert!(game.host.is_stopped());
        let tick = game.host.tick();
        game.host.rewind_to_tick(&mut game.world, tick - 1).unwrap();
        assert!(!game.host.is_stopped());
        game.step();
        assert!(game.host.is_stopped(), "the breakpoints are still there");

        // The debugger leaves in the middle.
        game.ask("disconnect", json!({}));
        assert!(game.host.is_debugged());
        for _ in 0..5 {
            game.step();
            assert!(!game.host.is_stopped());
        }
        assert!(!game.host.is_debugged());
        assert!(game.host.take_output().contains("new"));
    }
}

#[test]
fn a_rewind_to_before_the_debugger_came_keeps_it() {
    let mut game = Game::new(false);
    let mut states = vec![];
    for _ in 0..10 {
        game.step();
        states.push(game.state());
    }
    game.attach();
    game.breakpoints(&[game.line("this.seen +=")]);
    game.host.rewind_to_tick(&mut game.world, 4).unwrap();
    game.step();
    assert_eq!(game.stop(), ("breakpoint".into(), game.line("this.seen +=")));
    game.breakpoints(&[]);
    game.ask("continue", json!({"threadId":1}));
    game.step();
    same(5, &game.state(), &states[4]);
}

/// Its name comes before all others, so every file and variable of the scripts gets another number.
#[test]
fn a_new_script_leaves_the_breakpoints_and_the_history_alone() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.attach();
        game.breakpoints(&[game.line("this.seen +=")]);
        game.step();
        let there = ("breakpoint".into(), game.line("this.seen +="));
        assert_eq!(game.stop(), there);
        while game.host.is_stopped() {
            game.ask("continue", json!({"threadId":1}));
            game.host.go_on(&mut game.world).unwrap();
        }
        let first = game.host.tick();
        // The editor can know a script and its breakpoints before the game does.
        let source = json!({"path":r"\\?\C:\games\one\A\first.hor"});
        let early = game.ask("setBreakpoints", json!({"source":source,"breakpoints":[{"line":3}]}));
        assert_eq!(early["breakpoints"][0]["verified"], false);
        let new = ScriptSource::new("a/First.hor", "var most: int = 3;\nfunc least(): int {\n    return 1;\n}\n");
        game.host.reload_scripts(&mut game.world, &[new]).unwrap();
        game.step();
        let told = game.said.iter().find(|m| m["event"] == "breakpoint").expect("the breakpoint is there now");
        let set = &told["body"]["breakpoint"];
        assert_eq!((&set["id"], &set["verified"]), (&early["breakpoints"][0]["id"], &json!(true)));
        game.breakpoints(&[]);
        game.ask("continue", json!({"threadId":1}));
        game.step();
        game.breakpoints(&[game.line("this.seen +=")]);
        for back in [false, true] {
            if back {
                game.host.rewind_to_tick(&mut game.world, first).unwrap();
            }
            game.said.clear();
            game.step();
            assert!(game.host.is_stopped(), "back: {back}");
            assert_eq!(game.stop(), there);
            assert_eq!(game.value("this.stride + total * 0"), "2");
            game.breakpoints(&[]);
            game.ask("continue", json!({"threadId":1}));
            for _ in 0..12 {
                game.step();
            }
            game.breakpoints(&[game.line("this.seen +=")]);
        }
    }
}

/// What is compiled while a script stands still waits for the end of the tick, but what is wrong with it is told at once.
#[test]
fn a_script_that_stands_still_ends_its_tick_as_it_was() {
    let mut game = Game::new(false);
    game.attach();
    game.breakpoints(&[game.line("this.seen +=")]);
    game.step();
    assert!(game.host.is_stopped());
    let told = |game: &mut Game| {
        let begun = std::time::Instant::now();
        while game.host.is_reloading() {
            assert!(begun.elapsed().as_secs() < 60);
            game.host.finish_reloads(&mut game.world);
            std::thread::sleep(Duration::from_millis(1));
        }
        game.host.take_reloaded()
    };
    let save = |game: &mut Game, text: String| game.host.save_scripts(&[ScriptSource::new("scripts/Game.hor", text)]).unwrap();
    let wrong = save(&mut game, "behaviour {".into());
    let said = told(&mut game);
    assert!(matches!(&said[..], [done] if done.save == wrong && done.result.is_err()), "{said:?}");

    let next = game.source.replace("println($\"{total}\");", "println($\"new {total}\");");
    let right = save(&mut game, next);
    assert!(told(&mut game).is_empty(), "the tick isn't over");
    assert!(game.host.is_stopped());
    game.breakpoints(&[]);
    game.ask("continue", json!({"threadId":1}));
    game.step();
    assert!(!game.host.take_output().contains("new"));
    game.step();
    assert!(game.host.take_output().contains("new"));
    let said = game.host.take_reloaded();
    assert!(matches!(&said[..], [done] if done.save == right && done.result.is_ok()), "{said:?}");
}

#[test]
fn a_fault_shows_where_it_is_and_then_ends_the_scripts() {
    let mut game = Game::new(false);
    let source = game.source.replace("this.seen += note(this.seen) % 7;", "this.seen += this.count / (4 - this.count);");
    let source = source.replace("this.count = note(this.stride + this.begun);", "this.count = 0;");
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    game.attach();
    // Variables are there as soon as the scripts are looked at line by line.
    game.breakpoints(&[game.line("println($\"gone")]);
    for _ in 0..4 {
        assert!(!game.host.is_stopped());
        game.step();
    }
    assert_eq!(game.stop(), ("exception".into(), game.line("this.seen +=")));
    assert_eq!(game.value("this.count"), "4");
    assert!(game.host.fault().is_none());
    game.ask("continue", json!({"threadId":1}));
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).unwrap_err();
    assert_eq!((fault.hook, fault.line), ("on tick", game.line("this.seen +=")));
    assert!(game.host.fault().is_some() && !game.host.is_stopped());
}

/// Without a breakpoint the scripts run as compiled code, which the debugger leaves alone until something fails.
#[test]
fn a_fault_stops_a_game_that_runs_at_full_speed() {
    let mut game = Game::new(false);
    // Another function fails, which one with many turns calls.
    let source = game.source.replace("this.seen += note(this.seen) % 7;", "var turn = 0;\nwhile (turn < 300) { turn += 1; this.seen += share(this.count, turn); }");
    let source = source.replace("this.count = note(this.stride + this.begun);", "this.count = 0;");
    let source = format!("{source}\nfunc share(count: int, turn: int): int {{\n    return turn / (90 - count);\n}}\n");
    game.source = source.clone();
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    game.host.go_on_after_faults();
    game.attach();
    for _ in 0..90 {
        assert!(!game.host.is_stopped());
        game.step();
        // So that the compiled code is there before it fails.
        std::thread::sleep(Duration::from_millis(10));
    }
    let (reason, _) = game.stop();
    assert_eq!(reason, "exception");
    let trace = game.ask("stackTrace", json!({"threadId":1}));
    let lines: Vec<usize> = trace["stackFrames"].as_array().unwrap().iter().map(|frame| frame["line"].as_u64().unwrap() as usize).collect();
    assert_eq!(lines, [game.line("return turn /"), game.line("while (turn < 300)")], "{trace}");
    let scopes = game.ask("scopes", json!({"frameId":trace["stackFrames"][0]["id"]}));
    let locals = game.ask("variables", json!({"variablesReference":scopes["scopes"][0]["variablesReference"]}));
    // The tick ran once more for them.
    let locals = locals["variables"].as_array().unwrap().iter();
    let locals: Vec<_> = locals.map(|v| (v["name"].as_str().unwrap(), v["value"].as_str().unwrap())).collect();
    assert_eq!(locals, [("count", "90"), ("turn", "1")]);
    assert_eq!(game.value("90 - count"), "0");
    assert_eq!(game.said.iter().filter(|m| m["event"] == "stopped").count(), 1);
    assert!(!game.said.iter().any(|m| m["event"] == "continued" || m["event"] == "output"), "{:?}", game.said);

    // One that is set now holds from the next tick on, with its variables.
    game.breakpoints(&[game.line("return turn /")]);
    game.ask("continue", json!({"threadId":1}));
    game.step();
    while !game.host.is_stopped() {
        game.step();
    }
    assert_eq!(game.stop(), ("breakpoint".into(), game.line("return turn /")));
    assert_eq!(game.value("turn"), "1");
}

/// The tick of a fault runs a second time to show the variables. What it did the first time is not there twice, and
/// the scripts are as fast as before once the game goes on.
#[test]
fn a_tick_that_runs_again_for_its_variables_happens_once() {
    for in_space in [false, true] {
        for hook in ["this.count += 1;", "this.seen += note(this.seen) % 7;"] {
            let source = Game::new(in_space).source;
            let fails = format!("{hook}\nlet bad = [1, 2][this.count % 30 == 7 && me.name == \"Hero\" ? 9 : 0];");
            let source = source.replace(hook, &fails);
            let (mut alone, mut game) = (Game::of(in_space, &source), Game::of(in_space, &source));
            for game in [&mut alone, &mut game] {
                game.host.go_on_after_faults();
            }
            game.attach();
            let mut faults = 0;
            // It fails in ticks 19, 49 and 79, and the symbols go with the tick after that.
            for tick in 1..90 {
                alone.step();
                game.step();
                while game.host.is_stopped() {
                    faults += 1;
                    assert_eq!(game.stop(), ("exception".into(), game.line("let bad =")));
                    assert_eq!(game.value("this.count % 30"), "7");
                    assert!(game.host.vm().program().symbols().is_some());
                    // The game does as without a debugger then.
                    game.ask("continue", json!({"threadId":1}));
                    game.step();
                }
                same(tick, &game.state(), &alone.state());
            }
            assert!(faults >= 2, "{faults}");
            assert!(game.host.vm().program().symbols().is_none());
            assert_eq!(game.said.iter().filter(|m| m["event"] == "stopped").count(), faults);
        }
    }
}

/// A routine that began before a script was saved fails after it. The saved scripts are there already when its tick runs
/// again for the variables, so they don't take the place of the old ones once more.
#[test]
fn a_fault_in_an_older_routine_reloads_nothing() {
    let late = "behaviour Late {
    on ready { await 6fr; let bad = [1, 2][9]; }
    on reload(old) { println(\"reloaded\"); }
}
";
    let source = format!("{}{late}", Game::new(false).source);
    let scene = format!("{FLAT}entity Late {{ Late late {{}} }}\n");
    for debugger in [false, true] {
        let mut game = Game::in_scene(false, &source, &scene);
        game.host.go_on_after_faults();
        if debugger {
            game.attach();
        }
        let (mut said, mut stops) = (String::new(), 0);
        for tick in 1..12 {
            if tick == 4 {
                let saved = source.replace("println($\"gone {total}\");", "println($\"left {total}\");");
                assert_ne!(saved, source);
                game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", saved)]).unwrap();
            }
            game.step();
            while game.host.is_stopped() {
                stops += 1;
                assert_eq!(game.stop(), ("exception".into(), game.line("let bad =")));
                game.ask("continue", json!({"threadId":1}));
                game.step();
            }
            said += &game.host.take_output();
        }
        assert_eq!((stops, said.matches("reloaded").count()), (usize::from(debugger), 1), "{said}");
    }
}

/// A game after three ticks, which fails as soon as the `stride` of the hero is 0. `hook` is the line it fails behind.
fn game_that_shares(hook: &str, debugger: bool) -> Game {
    let mut game = Game::new(false);
    let source = game.source.replace(hook, &format!("{hook}\nlet share = 10 / this.stride;"));
    game.source = source.clone();
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    if debugger {
        game.attach();
    }
    for _ in 0..3 {
        game.step();
    }
    assert!(!game.host.is_stopped());
    game
}

/// Another `stride` for the hero, as the inspector of Hex sets it.
fn set_stride(game: &mut Game, stride: u32) {
    let hero = game.world.find("Hero").unwrap();
    let fields = horizon::assets2d::parse_fields(&format!("stride: {stride}")).unwrap();
    let (mut ctx, mut report) = (SpawnContext::new(None), SpawnReport::default());
    game.host.registry().update_or_add_component(&mut game.world, hero, &mut ctx, "Walker", &fields, &mut report);
    game.world.resources.insert(horizon::scene2d::EditedByHand);
}

fn stride(game: &Game) -> Option<horizon::hidl::Value> {
    game.host.script_field(game.world.find("Hero").unwrap(), "walker", "stride")
}

/// Without a debugger a fault just ends the tick. Whoever puts the value right that caused it and saves a script then has the
/// game go on with that value.
#[test]
fn a_value_that_was_put_right_after_a_fault_stays() {
    let mut game = game_that_shares("this.count += 1;", false);
    set_stride(&mut game, 0);
    let input = TickInput::default();
    assert!(game.host.step(&mut game.world, DT, &input).is_err());
    let source = [ScriptSource::new("scripts/Game.hor", game.source.clone())];

    // Twice, as the tick before has the 0 by now.
    for right in [5, 6] {
        set_stride(&mut game, right);
        game.host.reload_scripts(&mut game.world, &source).unwrap();
        game.host.step(&mut game.world, DT, &input).unwrap_or_else(|fault| panic!("{right}: {fault}"));
        assert_eq!(stride(&game), Some(horizon::hidl::Value::Number(right.into())));
        set_stride(&mut game, 0);
        assert!(game.host.step(&mut game.world, DT, &input).is_err());
    }

    set_stride(&mut game, 7);
    game.host.fix_and_resume(&mut game.world, DT, &source).unwrap();
    assert_eq!(stride(&game), Some(horizon::hidl::Value::Number(7.0)));
}

/// Somebody may change something before the scripts begin, or while one stands at a line.
#[test]
fn a_change_of_an_editor_is_no_fault_wherever_the_game_stands() {
    let mut game = Game::new(false);
    set_stride(&mut game, 3);
    game.step();
    game.step();
    assert_eq!(stride(&game), Some(horizon::hidl::Value::Number(3.into())));

    game.attach();
    game.breakpoints(&[game.line("this.seen +=")]);
    game.step();
    assert!(game.host.is_stopped());
    set_stride(&mut game, 5);
    game.breakpoints(&[]);
    game.ask("continue", json!({"threadId":1}));
    game.step();
    assert!(!game.host.is_stopped());
    let tick = game.host.tick();
    game.step();
    assert_eq!(stride(&game), Some(horizon::hidl::Value::Number(5.into())));
    game.host.rewind_to_tick(&mut game.world, tick).unwrap();
}

/// A step after a change shows what the change does, and not what is in the history from before it.
#[test]
fn a_step_forward_goes_on_with_what_an_editor_changed() {
    let mut game = Game::new(false);
    for _ in 0..6 {
        game.step();
    }
    let input = TickInput::default();
    let from = game.host.tick() - 3;
    // Whoever goes back has taken the change back too, and the history stays.
    set_stride(&mut game, 5);
    game.host.rewind_to_tick(&mut game.world, from).unwrap();
    game.host.step_forward(&mut game.world, DT, &input).unwrap();
    game.host.rewind_to_tick(&mut game.world, from + 3).unwrap();

    game.host.rewind_to_tick(&mut game.world, from).unwrap();
    set_stride(&mut game, 5);
    game.host.step_forward(&mut game.world, DT, &input).unwrap();
    assert_eq!(game.host.tick(), from + 1);
    assert_eq!(stride(&game), Some(horizon::hidl::Value::Number(5.into())));
    assert!(game.host.rewind_to_tick(&mut game.world, from + 2).is_err());
}

/// Looking at how it would have been doesn't make the game forget that somebody changed it.
#[test]
fn a_preview_leaves_what_an_editor_changed() {
    let mut game = game_that_shares("this.count += 1;", true);
    let hero = game.world.find("Hero").unwrap();
    let from = game.host.tick() - 2;
    set_stride(&mut game, 0);
    game.host.preview_replay(&mut game.world, DT, hero, from, &ReplayChange::default()).unwrap();
    game.step();
    assert!(game.host.is_stopped());
    assert_eq!(game.value("this.stride"), "0");
}

/// A tick that is kept once more, as something was changed after going back to it, still has its own input.
#[test]
fn a_tick_of_the_history_keeps_its_input() {
    let mut game = Game::new(false);
    let input = |pressed| TickInput::default().with("jump", 0.0, pressed, pressed);
    for pressed in [false, true, false, true] {
        game.host.step(&mut game.world, DT, &input(pressed)).unwrap();
    }
    let last = game.host.tick();
    assert_eq!(game.host.pressed_ticks(0), [last - 2, last]);
    game.host.rewind_to_tick(&mut game.world, last - 1).unwrap();
    set_stride(&mut game, 3);
    game.host.step(&mut game.world, DT, &input(false)).unwrap();
    let pressed = game.host.pressed_ticks(0);
    assert!(pressed.contains(&(last - 2)) && !pressed.contains(&(last - 1)), "{pressed:?}");
}

/// A value from the editor that makes the next tick fail is still there when that tick has run again.
#[test]
fn a_value_that_an_editor_changed_stays_when_the_tick_runs_again() {
    for hook in ["this.count += 1;", "this.seen += note(this.seen) % 7;"] {
        let mut game = game_that_shares(hook, true);
        set_stride(&mut game, 0);
        game.step();
        assert!(game.host.is_stopped(), "{hook}");
        assert_eq!(game.stop(), ("exception".into(), game.line("let share =")));
        assert_eq!(game.value("this.stride"), "0");
    }
}

/// Whoever doesn't want to stop at faults has the game go on without the call that failed.
#[test]
fn a_fault_passes_a_debugger_that_does_not_want_it() {
    let mut game = Game::new(true);
    let source = game.source.replace("this.seen += note(this.seen) % 7;", "this.seen += this.count / (4 - this.count);");
    let source = source.replace("this.count = note(this.stride + this.begun);", "this.count = 0;");
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    game.attach();
    game.ask("setExceptionBreakpoints", json!({"filters":[]}));
    let mut said = String::new();
    for _ in 0..30 {
        game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
        assert!(!game.host.is_stopped() && game.host.fault().is_none());
        said += &game.host.take_output();
    }
    // It is said once, with its place.
    let place = format!("scripts/Game.hor:{}: ", game.line("this.seen +="));
    assert_eq!(said.matches(&place).count(), 1, "{said}");
}

/// Two entities have the script. The debugger hears which of them stands still.
#[test]
fn a_stop_says_whose_script_it_is() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.attach();
        game.breakpoints(&[game.line("me.position = me.position + ")]);
        let mut whose = vec![];
        for _ in 0..8 {
            game.step();
            if !game.host.is_stopped() {
                continue;
            }
            let (entity, name) = game.host.stopped_in().expect("an entity");
            assert_eq!(game.world.entity(entity).unwrap().name, name);
            let stop = game.said.iter().rev().find(|m| m["event"] == "stopped").unwrap()["body"].clone();
            assert_eq!((stop["entity"]["name"].as_str(), stop["text"].as_str()), (Some(name.as_str()), Some(format!("in {name}").as_str())));
            assert_eq!(stop["entity"]["id"], (u64::from(entity.generation()) << 32) | entity.index() as u64);
            assert_eq!(game.ask("threads", json!({}))["threads"][0]["name"], name.as_str());
            whose.push(name);
            game.ask("continue", json!({"threadId":1}));
        }
        assert!(whose.iter().any(|name| name == "Hero") && whose.iter().any(|name| name == "Lamp"), "{whose:?}");
        assert!(game.host.stopped_in().is_none() || game.host.is_stopped());
    }
}

/// Whatever moves one entity can be looked for, among many that have the same script.
#[test]
fn a_game_stops_where_the_place_of_one_entity_changes() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.attach();
        let moves = game.line("me.position = me.position + ");
        let when = json!([{"line":moves,"condition":"me.name == \"Lamp\""}]);
        game.ask("setBreakpoints", json!({"source":{"path":"/games/one/scripts/Game.hor"},"breakpoints":when}));
        while !game.host.is_stopped() {
            game.step();
        }
        let frame = game.ask("stackTrace", json!({"threadId":1}))["stackFrames"][0]["id"].clone();
        let locals = game.ask("scopes", json!({"frameId":frame}))["scopes"][0]["variablesReference"].clone();
        let all = game.ask("variables", json!({"variablesReference":locals}));
        let me = all["variables"].as_array().unwrap().iter().find(|v| v["name"] == "me").expect("me").clone();
        let of = json!({"variablesReference":me["variablesReference"],"name":"position"});
        let data = game.ask("dataBreakpointInfo", of)["dataId"].clone();
        let set = game.ask("setDataBreakpoints", json!({"breakpoints":[{"dataId":data,"accessType":"write"}]}));
        assert_eq!(set["breakpoints"][0]["verified"], true);
        game.breakpoints(&[]);
        for _ in 0..3 {
            game.ask("continue", json!({"threadId":1}));
            for _ in 0..12 {
                game.step();
                if game.host.is_stopped() {
                    break;
                }
            }
            assert_eq!(game.stop().0, "data breakpoint");
            assert_eq!(game.host.stopped_in().expect("an entity").1, "Lamp");
        }
    }
}

/// Nobody is there any more who could let it go on.
#[test]
fn a_fault_after_the_debugger_left_does_not_stop_the_game() {
    let mut game = Game::new(false);
    let fails = "let left = 4 - this.count; this.seen += this.count / left;";
    let source = game.source.replace("this.seen += note(this.seen) % 7;", &fails.replace("; ", ";\n"));
    let source = source.replace("this.count = note(this.stride + this.begun);", "this.count = 0;");
    game.source = source.clone();
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    for _ in 0..3 {
        game.step();
    }
    game.attach();
    game.breakpoints(&[game.line("let left")]);
    game.step();
    assert_eq!(game.stop(), ("breakpoint".into(), game.line("let left")));
    game.ask("disconnect", json!({}));
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).unwrap_err();
    assert_eq!((fault.hook, fault.line), ("on tick", game.line("this.seen +=")));
    assert!(game.host.fault().is_some() && !game.host.is_stopped());
}

#[test]
fn a_rewound_game_goes_the_same_way_again() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        let mut was = vec![];
        for _ in 0..40 {
            game.step();
            was.push(game.state());
        }
        for back_to in [39, 31, 12, 3] {
            game.host.rewind_to_tick(&mut game.world, back_to as u64).unwrap();
            for tick in back_to..40 {
                game.step();
                same(tick + 1, &game.state(), &was[tick]);
            }
        }
    }
}

/// Messages of one of several debuggers that follow each other on one line, as `bridge::debug::over` numbers them.
struct Client(u64, u64);
impl Client {
    fn send(&mut self, game: &mut Game, command: &str, arguments: Json) -> u64 {
        self.1 += 1;
        let message = json!({"type":"request","seq":self.1,"command":command,"arguments":arguments,"session":self.0});
        game.host.debug_message(Some("/games/one"), &message);
        self.1
    }
    /// All that a debugger says before the game may stop for it.
    fn come(&mut self, game: &mut Game, line: usize) {
        self.send(game, "initialize", json!({}));
        self.send(game, "attach", json!({}));
        let source = json!({"path":"/games/one/scripts/Game.hor"});
        self.send(game, "setBreakpoints", json!({"source":source,"breakpoints":[{"line":line}]}));
        self.send(game, "configurationDone", json!({}));
    }
    /// What it hears: only its own.
    fn hears<'a>(&self, game: &'a Game) -> Vec<&'a Json> {
        game.said.iter().filter(|m| m["session"] == self.0).collect()
    }
    fn assert_all_answered(&self, game: &Game) {
        let said = self.hears(game);
        for seq in 1..=self.1 {
            let mut answers = said.iter().filter(|m| m["type"] == "response" && m["request_seq"] == seq);
            let answer = answers.next().unwrap_or_else(|| panic!("no answer to {seq} in {said:?}"));
            assert_eq!(answer["success"], true, "{answer}");
            assert!(answers.next().is_none(), "two answers to {seq}");
        }
    }
    fn ends(&self, game: &Game) -> usize {
        self.hears(game).iter().filter(|m| m["event"] == "terminated").count()
    }
}

/// The old one says goodbye in time, too late, or never, while a script stands still and while none does.
#[test]
fn a_debugger_that_comes_when_another_leaves_stops_where_it_wants() {
    for in_space in [false, true] {
        for stopped in [false, true] {
            for goodbye in ["before", "among", "after", "late", "never"] {
                let what = format!("stopped {stopped}, goodbye {goodbye}");
                let mut game = Game::new(in_space);
                let (tick, seen) = (game.line("this.count += 1;"), game.line("this.seen +="));
                let (mut old, mut new) = (Client(4, 0), Client(5, 0));
                old.come(&mut game, if stopped { tick } else { 1 });
                game.step();
                assert_eq!(game.host.is_stopped(), stopped);
                if goodbye == "before" {
                    old.send(&mut game, "disconnect", json!({}));
                }
                new.send(&mut game, "initialize", json!({}));
                if goodbye == "among" {
                    old.send(&mut game, "disconnect", json!({}));
                }
                new.send(&mut game, "attach", json!({}));
                let source = json!({"path":"/games/one/scripts/Game.hor"});
                new.send(&mut game, "setBreakpoints", json!({"source":source,"breakpoints":[{"line":seen}]}));
                new.send(&mut game, "configurationDone", json!({}));
                if goodbye == "after" {
                    old.send(&mut game, "disconnect", json!({}));
                }
                // The tick that stopped may be over before the new one is heard.
                game.step();
                if !game.host.is_stopped() {
                    game.step();
                }
                assert!(game.host.is_stopped(), "{what}");
                if goodbye == "late" {
                    old.send(&mut game, "disconnect", json!({}));
                }
                game.step();
                assert!(game.host.is_stopped(), "{what}");
                let said = new.hears(&game);
                let stop = said.iter().find(|m| m["event"] == "stopped").unwrap_or_else(|| panic!("{what}: {said:?}"));
                assert_eq!(stop["body"]["hidl"]["line"], seen, "{what}");
                assert!(game.said.iter().all(|m| m["session"] == 4 || m["session"] == 5), "{:?}", game.said);
                old.assert_all_answered(&game);
                new.assert_all_answered(&game);
                assert_eq!((old.ends(&game), new.ends(&game)), (1, 0), "{what}");

                new.send(&mut game, "disconnect", json!({}));
                for _ in 0..3 {
                    game.step();
                    assert!(!game.host.is_stopped());
                }
                assert!(!game.host.is_debugged());
                assert_eq!(new.ends(&game), 1);
            }
        }
    }
}

/// One that is gone again before the game could hear it, and what a debugger asks after its end.
#[test]
fn a_debugger_that_is_not_the_newest_gets_an_answer_and_changes_nothing() {
    let mut game = Game::new(false);
    let (tick, seen) = (game.line("this.count += 1;"), game.line("this.seen +="));
    let (mut first, mut second, mut third) = (Client(1, 0), Client(2, 0), Client(3, 0));
    first.come(&mut game, tick);
    game.step();
    assert!(game.host.is_stopped());
    first.send(&mut game, "disconnect", json!({}));
    second.come(&mut game, tick);
    third.come(&mut game, seen);
    let late = first.send(&mut game, "setBreakpoints", json!({"source":{"path":"/games/one/scripts/Game.hor"},"breakpoints":[]}));
    let later = second.send(&mut game, "continue", json!({"threadId":1}));
    for _ in 0..3 {
        game.step();
    }
    for (client, seq) in [(&first, late), (&second, later)] {
        let said = client.hears(&game);
        let answers: Vec<_> = said.iter().filter(|m| m["request_seq"] == seq).collect();
        assert!(matches!(answers[..], [one] if one["success"] == false), "{answers:?}");
    }
    assert!(second.hears(&game).iter().all(|m| m["event"] != "stopped"));
    assert!((1..=second.1).all(|seq| second.hears(&game).iter().any(|m| m["request_seq"] == seq)));
    third.assert_all_answered(&game);
    let stops: Vec<_> = third.hears(&game).iter().filter(|m| m["event"] == "stopped").map(|m| m["body"]["hidl"]["line"].clone()).collect();
    assert_eq!(stops, [json!(seen)]);
}
/// What somebody wants to know of a script that stands still.
#[test]
fn a_stopped_script_shows_what_it_has_and_answers_questions() {
    for in_space in [false, true] {
        let source = Game::new(in_space).source.replace(
            "component Marks {",
            r#"const LIMIT: int = 9;
union Mood { calm, angry(level: int) }
struct Point { x: int = 1, y: float = 2.5 }
class Bag { var items: list<int> = [1, 2]; var weight: float = 1.5; }
component Marks {"#,
        );
        let source = source.replace("var seen: int = 0;", "var seen: int = 0; var bag: Bag = Bag(); var spot: Point = Point {}; var mood: Mood = Mood.angry(3); var friend: dynamic = null;");
        let source = source.replace("let v = note(this.count) % 5;", "let v = note(this.count) % 5; let place = me.position; let twice_v = (n: int) => n * 2 + v; this.friend = scene.Lamp;");
        let source = source.replace("    func on_hit(hit)", "    func reset(n: int): int { this.seen = n; return this.seen; }\n    func on_hit(hit)");
        let mut game = Game::of(in_space, &source);
        game.attach();
        let when = json!([{"line":game.line("me.position = me.position + "),"condition":"me.name == \"Hero\""}]);
        game.ask("setBreakpoints", json!({"source":{"path":"/games/one/scripts/Game.hor"},"breakpoints":when}));
        game.step();
        assert!(game.host.is_stopped());
        let count = game.value("this.count");
        let trace = game.ask("stackTrace", json!({"threadId":1}));
        assert_eq!(trace["stackFrames"][0]["name"], "Walker.fixed_tick");
        let scopes = game.ask("scopes", json!({"frameId":trace["stackFrames"][0]["id"]}));
        let locals = scopes["scopes"][0]["variablesReference"].clone();
        let part = |game: &mut Game, of: &Json, name: &str| {
            let all = game.ask("variables", json!({"variablesReference":of}));
            let all = all["variables"].as_array().unwrap().clone();
            let found = all.iter().find(|v| v["name"] == name).cloned();
            found.unwrap_or_else(|| panic!("no {name} in {all:?}"))
        };
        let this = part(&mut game, &locals, "this");
        assert_eq!(this["type"], "Walker");
        let text = this["value"].as_str().unwrap();
        assert!(text.starts_with(&format!("Walker {{ stride: 2, begun: 12, count: {count}, seen: ")), "{text}");
        let fields = game.ask("variables", json!({"variablesReference":this["variablesReference"]}));
        let names: Vec<_> = fields["variables"].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["stride", "begun", "count", "seen", "bag", "spot", "mood", "friend"]);
        assert!(part(&mut game, &locals, "me")["value"].as_str().unwrap().starts_with("\"Hero\" {"));

        for (question, answer) in [
            ("this.count", count.as_str()),
            ("this.bag", "Bag { items: [1, 2], weight: 1.5 }"),
            ("this.bag.items[1]", "2"),
            ("this.bag.items.length", "2"),
            ("this.spot", "Point { x: 1, y: 2.5 }"),
            ("this.mood", "Mood.angry(3)"),
            ("this.mood == Mood.calm", "false"),
            ("this.friend.name", "\"Lamp\""),
            ("scene.Lamp.enabled", "true"),
            ("world.query(drone).length < 9", "true"),
            ("LIMIT + 1", "10"),
            ("LIMIT > 5 ? 1 : 2", "1"),
            ("clamp(100, 0, LIMIT)", "9"),
            ("$\"{LIMIT}!\"", "\"9!\""),
            ("twice_v(10) - v", "20"),
            ("Point { x: 7 }", "Point { x: 7, y: 2.5 }"),
            ("[1, 2, 3]", "[1, 2, 3]"),
            ("me.marks.count", "2"),
        ] {
            assert_eq!(game.value(question), answer, "{question}");
        }
        // It may call what changes things, and nothing changes.
        let before = game.value("total");
        assert_ne!(game.value("note(1)"), before);
        assert_eq!(game.value("total"), before);
        let seen = game.value("this.seen");
        assert_eq!(game.value("this.reset(7)"), "7");
        assert_eq!((game.value("this.reset(7) + 1"), game.value("this.seen")), ("8".into(), seen));
        let frame = trace["stackFrames"][0]["id"].clone();
        for (question, why) in [
            ("nothere", "Unknown name 'nothere'"),
            ("this.nothere", "Walker has no member 'nothere'."),
            ("this.count = 3", "a watch changes nothing, set the value of the variable instead"),
            ("1 +", "Expected an expression"),
            ("LIMIT / 0", "Nothing can be divided by 0."),
            ("LIMIT / (me.marks.count - 2)", "Division by zero: 9 / 0"),
        ] {
            let answer = game.answer("evaluate", json!({"expression":question,"frameId":frame}));
            assert_eq!(answer["message"], why, "{question}");
        }

        // Setting is for real, with the types the script has.
        let set = |game: &mut Game, of: &Json, name: &str, value: &str| {
            let answer = game.answer("setVariable", json!({"variablesReference":of,"name":name,"value":value}));
            answer["body"]["value"].as_str().or(answer["message"].as_str()).unwrap().to_owned()
        };
        let object = this["variablesReference"].clone();
        assert_eq!(set(&mut game, &object, "count", "9 * 5 - 5"), "40");
        assert_eq!(set(&mut game, &object, "count", "\"x\""), "Field 'count' of Walker is int, not text");
        assert_eq!(set(&mut game, &object, "mood", "Mood.calm"), "a new object exists only for the watch, not in the script");
        assert_eq!(game.value("this.count"), "40");
        let bag = part(&mut game, &object, "bag")["variablesReference"].clone();
        assert_eq!(set(&mut game, &bag, "weight", "3"), "3");
        let items = part(&mut game, &bag, "items")["variablesReference"].clone();
        assert_eq!(set(&mut game, &items, "1", "50"), "50");
        assert_eq!(game.value("this.bag"), "Bag { items: [1, 50], weight: 3 }");
        let spot = part(&mut game, &object, "spot")["variablesReference"].clone();
        assert!(set(&mut game, &spot, "x", "5").contains("set the variable that has it"));
        assert_eq!(set(&mut game, &locals, "v", "4"), "4");
        assert_eq!(set(&mut game, &locals, "v", "\"four\""), "the variable has a value of type int, not text");
        let place = if in_space { ("(1, 2, 3)", "vec3(1, 2, 3)") } else { ("(1, 2)", "vec2(1, 2)") };
        assert_eq!(set(&mut game, &locals, "place", place.0), place.1);
        game.breakpoints(&[]);
        game.ask("continue", json!({"threadId":1}));
        game.step();
        game.step();
        assert!(game.said.iter().all(|m| m["event"] != "stopped" || m["body"]["reason"] == "breakpoint"));
    }
}

const GUARD: &str = r#"union Order { idle, go(steps: int), home }
behaviour Guard {
    var order: Order = Order.idle;
    var seen: int = 0;
    on ready {
        await 3fr;
        this.order = Order.go(4);
        await 4fr;
        this.order = Order.home;
    }
    on fixed_tick(dt) {
        match this.order {
            idle => {},
            go(steps) => {
                this.seen += steps;
            },
            home => {
                let heavy = [1, 2, 3].filter(n => {
                    let own = n * 2;
                    return own > 2;
                });
                this.seen = scene.Post.helper.help(heavy.length);
            },
        }
    }
}
"#;
const HELPER: &str = r#"behaviour Helper {
    var helped: int = 0;
    func help(n: int): int {
        this.helped += n;
        return this.helped * 100;
    }
}
"#;

/// In an arm, in a function without a name, behind a wait, and from one script into another whose file has the same
/// name.
#[test]
fn a_debugger_finds_every_kind_of_line() {
    let (near, far) = ("scripts/near/Mind.hor", "scripts/far/Mind.hor");
    for in_space in [false, true] {
        let (base, place) = if in_space { (SPACE, "(9, 9, 9)") } else { (FLAT, "(9, 9)") };
        let scene = format!(
            "{base}entity Sentry {{ position: {place}, Guard guard {{}} }}\nentity Post {{ position: {place}, Helper helper {{}} }}\n"
        );
        let source = Game::new(in_space).source;
        let mut game = Game::with(in_space, &source, &scene, &[(near, GUARD), (far, HELPER)]);
        game.attach();
        let line = |text: &str| 1 + GUARD.lines().position(|l| l.contains(text)).unwrap();
        let set = |game: &mut Game, lines: &[&str]| {
            let lines: Vec<_> = lines.iter().map(|text| json!({"line":line(text)})).collect();
            let source = json!({"path":format!("/games/one/{near}")});
            let body = game.ask("setBreakpoints", json!({"source":source,"breakpoints":lines}));
            assert!(body["breakpoints"].as_array().unwrap().iter().all(|b| b["verified"] == true), "{body}");
        };
        let on = |game: &mut Game, command: &str| {
            // Before the first stop the game runs already, and there is nothing to continue.
            if game.host.is_stopped() {
                game.ask(command, json!({"threadId":1}));
            }
            for _ in 0..12 {
                game.step();
                if game.host.is_stopped() {
                    break;
                }
            }
            assert!(game.host.is_stopped(), "{command}");
            let trace = game.ask("stackTrace", json!({"threadId":1}))["stackFrames"][0].clone();
            let path = trace["source"]["path"].as_str().unwrap().replace('\\', "/");
            let path = path.strip_prefix("/games/one/").unwrap_or(&path).to_owned();
            (path, trace["line"].as_u64().unwrap() as usize)
        };
        let begins = |text: &str| (near.to_owned(), line(text));

        set(&mut game, &["this.order = Order.go(4);", "this.seen += steps;"]);
        assert_eq!(on(&mut game, "continue"), begins("this.order = Order.go(4);"));
        assert_eq!(game.value("this.order"), "Order.idle");
        // The same question at one stop after the other.
        for seen in ["0", "4", "8"] {
            assert_eq!(on(&mut game, "continue"), begins("this.seen += steps;"));
            assert_eq!((game.value("steps"), game.value("this.seen")), ("4".into(), seen.into()));
        }

        set(&mut game, &["let own = n * 2;"]);
        for n in ["1", "2", "3"] {
            assert_eq!(on(&mut game, "continue"), begins("let own = n * 2;"));
            assert_eq!(game.value("n"), n);
        }
        set(&mut game, &["this.seen = scene.Post"]);
        assert_eq!(on(&mut game, "continue"), begins("this.seen = scene.Post"));
        assert_eq!(game.value("heavy"), "[2, 3]");
        let help = 1 + HELPER.lines().position(|l| l.contains("this.helped += n;")).unwrap();
        assert_eq!(on(&mut game, "stepIn"), (far.to_owned(), help));
        assert_eq!((game.value("n"), game.value("this.helped")), ("2".into(), "0".into()));
        assert_eq!(on(&mut game, "next"), (far.to_owned(), help + 1));
        assert_eq!(game.value("this.helped"), "2");
        assert_eq!(on(&mut game, "stepOut").0, near);
        assert_eq!(game.host.stopped_in().expect("an entity").1, "Sentry");
    }
}

#[test]
fn a_breakpoint_asks_whatever_the_script_could() {
    for in_space in [false, true] {
        let source = Game::new(in_space).source;
        let source = source.replace("component Marks", "func half(n: int): int { total = 0; return n / 2; }\ncomponent Marks");
        let mut game = Game::of(in_space, &source);
        game.attach();
        let when = json!([{"line":game.line("this.seen +="),"condition":"half(this.count) > 0 && me.name == \"Lamp\""}]);
        game.ask("setBreakpoints", json!({"source":{"path":"/games/one/scripts/Game.hor"},"breakpoints":when}));
        for _ in 0..200 {
            game.step();
            if game.host.is_stopped() {
                break;
            }
        }
        assert!(game.host.is_stopped());
        assert_eq!(game.value("me.name"), "\"Lamp\"");
        assert_ne!(game.value("total"), "0");
        assert!(game.said.iter().all(|m| m["event"] != "output"), "{:?}", game.said);
    }
}

/// How much longer scripts take while a debugger is there that only waits for faults. To be read, in a release build:
/// `cargo test --release --features nanite --test gameplay_debug what_a_debugger_costs -- --ignored --nocapture`
#[test]
#[ignore]
fn what_a_debugger_costs() {
    const WORK: &str = r#"behaviour Patrol(pace: int = 3) { on enable { me.enabled = true; } }
behaviour Walker(stride: int = 1) {
    var count: int = 0;
    var sum: float = 0.0;
    on fixed_tick(dt) {
        this.count += this.stride;
        me.position = me.position + vec3(0.0001 * (this.count % 7), 0.0, 0.0);
    }
    on tick(dt) {
        var i = 0;
        while (i < TURNS) {
            i += 1;
            this.sum = sin(this.sum + dt * i);
        }
    }
}
"#;
    // Many scripts that do little, and few that do much.
    for (name, many, turns) in [("2000 small ones", 2000, 1), ("20 large ones", 20, 5000)] {
        let source = WORK.replace("TURNS", &turns.to_string());
        let scene: String = (0..many).map(|n| format!("entity E{n} {{ position: ({n}, 1, 0), Walker walker {{}} }}\n")).collect();
        let scene = format!("scene 3d\n{scene}");
        let mut games = [false, true].map(|debugged| {
            let mut game = Game::in_scene(true, &source, &scene);
            if debugged {
                game.attach();
            }
            // Machine code comes from another thread and takes the scripts over when it is there.
            let until = std::time::Instant::now() + Duration::from_secs(4);
            while std::time::Instant::now() < until {
                game.step();
            }
            game
        });
        let mut took = [vec![], vec![]];
        // In turns, so that whatever else the computer does meets both.
        for _ in 0..40 {
            for (game, took) in games.iter_mut().zip(&mut took) {
                game.host.take_script_time();
                (0..10).for_each(|_| game.step());
                took.push(game.host.take_script_time() / 10);
            }
        }
        let [without, with] = took.map(|mut took| {
            took.sort();
            took[took.len() / 2]
        });
        let more = (with.as_secs_f64() / without.as_secs_f64() - 1.0) * 100.0;
        println!("{name}: {without:?} a tick without a debugger, {with:?} with one, {more:+.1} %");
    }
}

/// How long a game stands still when one of its scripts is saved, for a small game and larger ones. To be read, in a
/// release build:
/// `cargo test --release --features nanite --test gameplay_debug what_a_new_script_costs -- --ignored --nocapture`
#[test]
#[ignore = "measures"]
fn what_a_new_script_costs() {
    for files in [0, 10, 40] {
        let more: Vec<_> = (0..files)
            .map(|n| {
                let methods: String = (0..20)
                    .map(|m| {
                        format!(
                            "    func act{m}(n: int): int {{\n        var sum = this.count;\n        for i in 0..n {{\n            sum += i * {m} + this.pace;\n        }}\n        return sum;\n    }}\n"
                        )
                    })
                    .collect();
                let text = format!("behaviour Extra{n}(pace: int = {n}) {{\n    var count: int = 0;\n{methods}}}\n");
                (format!("scripts/Extra{n}.hor"), text)
            })
            .collect();
        let lines: usize = more.iter().map(|(_, text)| text.lines().count()).sum();
        let more: Vec<_> = more.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
        let source = Game::new(false).source;
        let mut game = Game::with(false, &source, FLAT, &more);
        let mut took: Vec<f64> = (0..15)
            .map(|round| {
                game.step();
                let text = source.replace("total * 31", &format!("total * {}", 33 + round));
                let edit = [ScriptSource::new("scripts/Game.hor", text)];
                let begun = std::time::Instant::now();
                game.host.reload_scripts(&mut game.world, &edit).unwrap_or_else(|e| panic!("{e}"));
                begun.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        took.sort_by(f64::total_cmp);
        println!("{} lines: {:.1} ms, at worst {:.1}", lines + source.lines().count(), took[7], took[14]);
    }
}

/// The scripts of these tests push bodies about, let copies come and go, and wait for work on other threads.
#[test]
fn the_history_plays_its_ticks_again_as_they_were() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.host.keep_whole_every(60);
        let mut states = vec![];
        for _ in 0..55 {
            game.step();
            states.push(game.state().0);
        }
        assert_eq!(game.host.whole_ticks(), [0], "in space: {in_space}");
        for tick in [54, 3, 4, 5, 40, 21, 55] {
            game.host.rewind_to_tick(&mut game.world, tick).unwrap();
            assert!(game.state().0 == states[tick as usize - 1], "tick {tick} is another one, in space: {in_space}");
        }
    }
}

/// Without a history nobody knows how the tick began that a debugger holds.
#[test]
fn a_state_of_a_breakpoint_without_a_history_is_made_when_the_tick_is_over() {
    let mut game = Game::without_history(false, &SHARED.replace("MOVE", "(0.1 * v, 0.0)"), FLAT, &[]);
    assert!(!game.host.time_travel_status().is_kept, "an editor says that there is none");
    game.host.allow_states(true);
    (0..4).for_each(|_| game.step());
    game.attach();
    game.breakpoints(&[game.line("this.seen +=")]);
    game.step();
    for _ in 0..2 {
        assert_eq!(game.host.save_state(&mut game.world, "later").unwrap(), None);
    }
    assert_eq!(game.host.wanted_states().collect::<Vec<_>>(), ["later"]);
    assert!(!game.host.take_states_news() && game.host.states().next().is_none());
    game.breakpoints(&[]);
    game.ask("continue", json!({"threadId":1}));
    game.step();
    assert!(game.host.take_states_news() && !game.host.take_states_news());
    assert_eq!(game.host.wanted_states().count(), 0);
    let made = game.host.states().next().expect("it is there now").tick;
    (0..10).for_each(|_| game.step());
    assert_eq!(game.host.load_state(&mut game.world, "later").unwrap().tick, made);
    assert_eq!(game.host.tick(), made);
}

/// It is a whole state and the ticks after it, and those lead elsewhere with what was loaded since.
#[test]
fn a_state_of_a_breakpoint_that_may_be_another_one_says_so() {
    let mut game = Game::new(false);
    game.host.keep_whole_every(60);
    game.host.allow_states(true);
    let line = game.line("this.seen +=");
    (0..5).for_each(|_| game.step());
    game.attach();
    game.breakpoints(&[line]);
    game.step();
    assert!(game.host.save_state(&mut game.world, "here").unwrap().is_some());
    game.breakpoints(&[]);
    game.ask("continue", json!({"threadId":1}));
    (0..3).for_each(|_| game.step());
    for is_new in [false, true] {
        if is_new {
            game.world.note_given();
        }
        game.host.take_output();
        assert_eq!(game.host.load_state(&mut game.world, "here").unwrap().tick, 5);
        let said = game.host.take_output();
        assert_eq!(said.contains("may not be exactly what it was"), is_new, "{said}");
        (0..3).for_each(|_| game.step());
    }
    game.breakpoints(&[line]);
    game.step();
    // Nobody can say how this tick began, so the state has to wait for its end.
    game.world.note_given();
    assert_eq!(game.host.save_state(&mut game.world, "later").unwrap(), None);
}

#[test]
fn a_state_of_a_breakpoint_stops_there_again() {
    for in_space in [false, true] {
        let mut game = Game::new(in_space);
        game.host.allow_states(true);
        (0..5).for_each(|_| game.step());
        game.attach();
        game.breakpoints(&[game.line("this.seen +=")]);
        game.step();
        let there = ("breakpoint".into(), game.line("this.seen +="));
        assert_eq!(game.stop(), there);
        let seen = game.value("total * 1000 + this.seen");
        let made = game.host.save_state(&mut game.world, "here").unwrap().expect("the history knows how the tick began");
        assert_eq!(made.tick, 5);
        assert!(game.host.is_stopped(), "making it changes nothing");
        game.breakpoints(&[]);
        game.ask("continue", json!({"threadId":1}));
        (0..100).for_each(|_| game.step());
        game.breakpoints(&[game.line("this.seen +=")]);
        for _ in 0..2 {
            game.host.load_state(&mut game.world, "here").unwrap();
            assert_eq!((game.host.tick(), game.host.is_stopped()), (5, false));
            game.said.clear();
            game.step();
            assert_eq!(game.stop(), there);
            assert_eq!(game.value("total * 1000 + this.seen"), seen);
        }
    }
}
