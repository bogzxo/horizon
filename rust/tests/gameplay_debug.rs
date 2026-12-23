//! A debugger in a game that runs, in 2D and in 3D. The scripts stop in the middle of a tick, the world stands
//! still, and when it all goes on the game is where it would have been without.
#![cfg(all(feature = "scripting", feature = "nanite"))]

use std::{collections::BTreeMap, io, sync::Arc, time::Duration};

use horizon::{
    assets2d::{Assets2D, SceneAssets},
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, ProjectFiles, ScriptProject, ScriptSource, TickInput, Went, set_scene_gravity},
    scene::World,
};
use serde_json::{Value as Json, json};

const DT: f32 = 1.0 / 60.0;
const MANIFEST: &str = "project { layers: [world, actors], tags: [drone], actions: [jump] }";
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
        await wait(2fr);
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
        if (this.count % 8 == 1 && world.query("drone").length < 4) { spawn(prefabs.Drone, at: me.position); }
        if (this.count % 8 == 5) {
            let all = world.query("drone");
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
            await wait(2fr);
            round += 1;
            note(round * this.pace);
            let far = await twice(round);
            note(far as int);
        }
    }
    on enable { note(30 + this.pace); }
    on disable { note(40 + this.pace); }
}
"#;
const FLAT: &str = r#"scene 2d
entity Hero { at: (100, 50) Walker walker { stride: 2 }, Marks marks {}, Hurtbox2D body { size: (20, 20), layer: 2, mask: 1 } }
entity Claw { at: (100, 50) Patrol patrol {}, Hitbox2D claw { size: (90, 20), layer: 1, mask: 2 } }
entity Lamp { Patrol patrol { pace: 5 }, Walker walker {} }
"#;
const SPACE: &str = r#"scene 3d
entity Floor { at: (0, -0.5, 0) layer: world PrototypeBlock3D block { size: (40, 1, 40) } }
entity Hero { at: (0, 0.6, 0) Walker walker { stride: 2 } Marks marks {} RigidBody3D body {} Collider3D hull {} }
entity Guard { at: (3, 1, 0) Patrol patrol {} RigidBody3D body {} Collider3D hull {} }
entity Lamp { at: (0, 9, 0) Patrol patrol { pace: 5 } Walker walker {} }
"#;
const DRONE: &str = "prefab 3d\nentity Drone { tag: \"drone\", Patrol patrol { pace: 7 }, Walker walker { stride: 4 } }\n";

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
        let (scene, by) = match in_space {
            true => (SPACE, "vec3(0.01 * v, 0.0, 0.0)"),
            false => (FLAT, "vec(0.1 * v, 0.0)"),
        };
        let source = SHARED.replace("MOVE", by);
        let drone = if in_space { DRONE.to_owned() } else { DRONE.replace(" 3d", "") };
        let files = [
            ("project.hor", MANIFEST),
            ("scripts/Game.hor", source.as_str()),
            ("scenes/Main.scene.hor", scene),
            ("prefabs/Drone.prefab.hor", drone.as_str()),
        ];
        let files = Files(files.map(|(path, text)| (path.to_owned(), text.into())).into_iter().collect());
        let store = MemorySource::from_entries(files.0.clone()).unwrap();
        let store = Assets2D::new(Arc::new(ContentStore::new(Arc::new(store))));
        let path = "scenes/Main.scene.hor";
        let assets = SceneAssets::new(&store, path);
        let project = ScriptProject::scan(&files);
        assert_eq!(project.is_3d, in_space);
        let host = GameplayHost::for_project(project, Some(assets.clone()));
        let mut host = host.unwrap_or_else(|e| panic!("{e}"));
        host.record_history(64);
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

#[test]
fn a_fault_shows_where_it_is_and_then_ends_the_scripts() {
    let mut game = Game::new(false);
    let source = game.source.replace("this.seen += note(this.seen) % 7;", "this.seen += this.count / (4 - this.count);");
    let source = source.replace("this.count = note(this.stride + this.begun);", "this.count = 0;");
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Game.hor", source)]).unwrap();
    game.attach();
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
