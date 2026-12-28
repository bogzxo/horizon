//! Going from scene to scene, what stays and what ends, and `on quit`.
#![cfg(feature = "scripting")]

use std::{collections::BTreeMap, io, time::Duration, time::Instant};

use horizon::{
    assets2d::SceneSpec,
    gameplay::{GameplayHost, ProjectFiles, SceneChange, ScriptProject, ScriptSource, TickInput, build_native_image_for},
    scene::World,
};
use serde_json::{Value as Json, json};

const DT: f32 = 1.0 / 60.0;

#[derive(Clone)]
struct Files(BTreeMap<String, Vec<u8>>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
}

/// A game as a player runs it, without its window.
struct Game {
    files: Files,
    host: GameplayHost,
    world: World,
    scene: String,
    said: String,
}

impl Game {
    fn new(files: &[(&str, &str)]) -> Self {
        let mut game = Self::unrecorded(files, false);
        game.host.record_history(64);
        game
    }

    fn unrecorded(files: &[(&str, &str)], native: bool) -> Self {
        let mut all = BTreeMap::from([(
            "project.hor".to_owned(),
            b"project { name: \"Doors\", namespace: Doors, version: 1.0.0, typing: strict }".to_vec(),
        )]);
        all.extend(files.iter().map(|(path, text)| (path.to_string(), text.as_bytes().to_vec())));
        let files = Files(all);
        let project = ScriptProject::scan(&files);
        let host = match native {
            true => {
                let image = build_native_image_for(&project).unwrap();
                let host = GameplayHost::for_project_with_image(project, None, &image.image).unwrap();
                assert!(host.rebuilt_image().is_none(), "the image was made again");
                host
            }
            false => GameplayHost::for_project(project, None).unwrap_or_else(|e| panic!("{e}")),
        };
        let mut game = Self { files, host, world: World::new(), scene: "menu".into(), said: String::new() };
        game.enter();
        game
    }

    fn enter(&mut self) {
        let text = String::from_utf8(self.files.read(&format!("scenes/{}.scene.hor", self.scene)).unwrap()).unwrap();
        self.world = World::new();
        let report = SceneSpec::parse(&text).unwrap().apply(&mut self.world, self.host.registry());
        assert!(report.is_clean(), "{report:?}");
        self.world.initialize_all();
    }

    fn go(&mut self, change: SceneChange) {
        self.host.leave_scene(&mut self.world);
        self.host.begin_scene(None).unwrap();
        self.scene = change.path.strip_prefix("scenes/").unwrap().strip_suffix(".scene.hor").unwrap().into();
        self.enter();
    }

    /// Plays `ticks`, goes where the scripts want to, and gives what they said.
    fn play(&mut self, ticks: usize) -> String {
        for _ in 0..ticks {
            if let Err(fault) = self.host.step(&mut self.world, DT, &TickInput::default()) {
                self.said.push_str(&format!("fault: {}\n", fault.message));
                break;
            }
            if let Some(change) = self.host.take_scene() {
                self.go(change);
            }
        }
        self.said.push_str(&self.host.take_output());
        std::mem::take(&mut self.said)
    }
}

const RULES: &str = r#"
namespace Doors;
public var score = 0;
public var last: dynamic = null;
let levels = [scenes.level1, scenes.level2];
public func next(i: int) { change_scene(levels[i], fade: 0s); }
"#;

const SCRIPTS: &str = r#"
namespace Doors;
enum Mood { calm, angry }

behaviour Menu() {
    on ready {
        println($"menu, score {score}");
        if last != null {
            println($"held {last?.enabled}");
            destroy(last);
        }
        await 2fr;
        if score == 0 { next(0); } else { quit(); }
    }
    on quit { println($"bye with {score}"); }
}

behaviour Level(points: int = 10) {
    on ready {
        println($"level gives {this.points}");
        await 1fr;
        score += this.points;
        last = me;
        change_scene(scenes.menu);
        change_scene(scenes.level2, door: "west", speed: 2, mood: angry, place: vec2(3, 4));
        println("still here");
    }
    on fixed_tick(dt) {
        await 4fr;
        println("this must not come");
    }
    on disable { println("off"); }
    on destroy { println("gone"); }
    on quit { println("no level is there"); }
}

behaviour Second(
    door: text = "start",
    speed: f32 = 1,
    mood: Mood = calm,
    place: vec2 = vec2(0, 0),
    more: int = 1,
) for scenes.level2 {
    on ready {
        println($"{this.door} {this.speed} {this.mood} {this.place} {this.more}");
        println($"held {last?.enabled} {scene.Second == me}");
        await 1fr;
        score += 1;
        change_scene(scenes.menu);
    }
}
"#;

const MENU: &str = "scene 2d\nentity Menu { Menu menu {} }\n";
const LEVEL1: &str = "scene 2d\nentity Level { Level level { points: 20 } }\n";
const LEVEL2: &str = "scene 2d\nentity Second { Second second { more: 7 } }\n";

const PLAYED: &str = "menu, score 0
level gives 20
still here
off
gone
west 2 Mood.angry vec2(3, 4) 7
held false true
menu, score 21
held false
";

fn flat() -> Vec<(&'static str, &'static str)> {
    vec![
        ("scripts/Rules.hor", RULES),
        ("scripts/Game.hor", SCRIPTS),
        ("scenes/menu.scene.hor", MENU),
        ("scenes/level1.scene.hor", LEVEL1),
        ("scenes/level2.scene.hor", LEVEL2),
    ]
}

fn plays_through(mut game: Game) {
    let ended = |game: &mut Game| {
        for _ in 0..30 {
            game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
            if game.host.take_quit() {
                return true;
            }
            if let Some(change) = game.host.take_scene() {
                game.go(change);
            }
        }
        false
    };
    assert!(ended(&mut game), "{}", game.host.take_output());
    assert_eq!(game.host.take_output(), PLAYED);
    game.host.end_game(&mut game.world, Duration::from_secs(1));
    game.host.end_game(&mut game.world, Duration::from_secs(1));
    assert_eq!(game.host.take_output(), "bye with 21\n");
}

#[test]
fn a_game_goes_through_its_scenes_and_keeps_its_score() {
    plays_through(Game::new(&flat()));
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn a_published_game_goes_through_its_scenes() {
    plays_through(Game::unrecorded(&flat(), true));
}

/// A menu in 2D before levels in 3D is what most 3D games have.
#[cfg(feature = "nanite")]
#[test]
fn scenes_in_2d_and_3d_follow_each_other() {
    let files = |from: usize| {
        let mut files = flat();
        for (_, text) in files[2..].iter_mut().skip(from).step_by(2) {
            *text = match *text {
                MENU => "scene 3d\nentity Menu { Menu menu {} }\n",
                LEVEL1 => "scene 3d\nentity Level { Level level { points: 20 } }\n",
                _ => "scene 3d\nentity Second { Second second { more: 7 } }\n",
            };
        }
        files
    };
    // The levels in turn, then all but the first level.
    plays_through(Game::new(&files(1)));
    plays_through(Game::new(&files(0)));
}

/// The number of the line in a script that has `text`.
fn line(script: &str, text: &str) -> usize {
    script.lines().position(|line| line.contains(text)).unwrap() + 1
}

/// Asks the game something as a debugger does, and gives the answer with all that came before it.
fn ask(game: &mut Game, command: &str, arguments: Json) -> (Json, Vec<Json>) {
    let message = json!({"type":"request","seq":1,"command":command,"arguments":arguments});
    game.host.debug_message(Some("/games/one"), &message);
    let said = game.host.take_debug_messages();
    let answer = said.iter().rev().find(|m| m["type"] == "response" && m["command"] == command).expect("an answer");
    assert_eq!(answer["success"], true, "{answer}");
    (answer["body"].clone(), said)
}

/// Breakpoints and the debugger itself belong to the scripts and not to the scene in which they came.
#[test]
fn a_debugger_goes_along_to_the_next_scene() {
    let mut game = Game::new(&flat());
    for command in ["initialize", "attach", "configurationDone"] {
        ask(&mut game, command, json!({}));
    }
    let wanted = [line(SCRIPTS, "still here"), line(SCRIPTS, "held {last?.enabled} {scene.Second")];
    let lines = json!([{"line":wanted[0]},{"line":wanted[1]}]);
    let source = json!({"path":"/games/one/scripts/Game.hor"});
    let (body, _) = ask(&mut game, "setBreakpoints", json!({"source":source,"breakpoints":lines}));
    assert!(body["breakpoints"].as_array().unwrap().iter().all(|on| on["verified"] == true), "{body}");

    let mut stops = vec![];
    for _ in 0..40 {
        game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
        if game.host.is_stopped() {
            // In the middle of a tick nobody goes anywhere.
            assert_eq!(game.host.take_scene(), None);
            let said = game.host.take_debug_messages();
            let stop = said.iter().rev().find(|m| m["event"] == "stopped").expect("a stop");
            let trace = ask(&mut game, "stackTrace", json!({"threadId":1})).0;
            let frame = trace["stackFrames"][0]["id"].clone();
            let value = |game: &mut Game, text: &str| {
                let answer = ask(game, "evaluate", json!({"expression":text,"frameId":frame})).0;
                answer["result"].as_str().unwrap().to_owned()
            };
            let me = value(&mut game, "me.name");
            stops.push((game.scene.clone(), stop["body"]["hidl"]["line"].as_u64().unwrap() as usize, me, value(&mut game, "score")));
            ask(&mut game, "continue", json!({"threadId":1}));
            continue;
        }
        if game.host.take_quit() {
            break;
        }
        if let Some(change) = game.host.take_scene() {
            game.go(change);
        }
    }
    let stop = |scene: &str, line: usize, me: &str, score: &str| (scene.to_owned(), line, format!("\"{me}\""), score.to_owned());
    assert_eq!(stops, [stop("level1", wanted[0], "Level", "20"), stop("level2", wanted[1], "Second", "20")]);
    assert_eq!(game.host.take_output(), PLAYED, "it plays on as without a debugger");
}

/// Saving a script changes the game in whatever scene it is, and the next scenes have the new one too.
#[test]
fn a_script_is_changed_after_the_scene() {
    let mut game = Game::new(&flat());
    while game.scene != "level1" {
        game.play(1);
    }
    let change = |game: &mut Game, path: &str, text: &str| {
        game.host.reload_scripts(&mut game.world, &[ScriptSource::new(path, text)]).unwrap();
    };
    let new = SCRIPTS.replace("println($\"held {last?.enabled} {scene.Second == me}\");", "println(\"new\"); save(\"score\", score);");
    let new = new.replace("change_scene(scenes.level2, door: \"west\"", "change_scene(scenes.level2, door: \"east\"");
    change(&mut game, "scripts/Game.hor", &new);
    let mut said = String::new();
    while game.scene != "level2" {
        said += &game.play(1);
    }
    said += &game.play(1);
    assert!(said.contains("still here\noff\ngone\neast 2 Mood.angry vec2(3, 4) 7\nnew\n"), "{said}");

    // In the second scene again, with what the first one left.
    let new = new.replace("score += 1;", "let kept: int = load(\"score\") ?? 0;\n        score += kept;").replace("await 1fr;\n        score", "await 3fr;\n        score");
    change(&mut game, "scripts/Game.hor", &new);
    change(&mut game, "scripts/Rules.hor", &format!("{RULES}\npublic var other = 5;\n"));
    // The function that waited ends the way it began.
    let said = game.play(4);
    assert_eq!((game.scene.as_str(), said.as_str()), ("menu", "menu, score 21\nheld false\n"));

    // What the engine hands out takes no new names, whatever was changed.
    let faulty = new.replace("println($\"menu, score {score}\");", "let all: dynamic = scenes; all.cave = 1;");
    change(&mut game, "scripts/Game.hor", &faulty);
    game.host.leave_scene(&mut game.world);
    game.host.begin_scene(None).unwrap();
    game.enter();
    let said = game.play(1);
    assert!(said.contains("fault: ") && said.contains("cave"), "{said}");
}

/// The last tick of the old scene and the ones after belong together for a debugger, but nobody can go back to it.
#[test]
fn the_history_begins_with_the_scene() {
    let mut game = Game::new(&flat());
    game.play(4);
    assert_eq!(game.scene, "level1");
    let status = game.host.time_travel_status();
    let (first, last) = status.range.unwrap();
    assert!(first >= 3 && last == status.tick && last >= 4, "{status:?}");
    game.host.rewind_to_tick(&mut game.world, first).unwrap();
    assert!(game.host.rewind_to_tick(&mut game.world, first - 1).is_err());
    assert_eq!(game.host.take_scene(), None);
    // From there the scene goes as it went, with what came along.
    assert!(game.play(3).contains("level gives 20"));
}

#[test]
fn what_no_scene_is_ends_in_a_fault() {
    let script = "namespace Doors;\nfunc none(): text? => null;\nbehaviour Menu() { on ready { let to: dynamic = none(); change_scene(to); } }";
    let mut game = Game::new(&[("scripts/Game.hor", script), ("scenes/menu.scene.hor", MENU)]);
    assert_eq!(game.play(3), "fault: change_scene requires a scene, for example scenes.menu\n");
    assert_eq!(game.host.take_scene(), None);
}

#[test]
fn a_loop_in_on_quit_does_not_hold_the_game_up() {
    let script = r#"
namespace Doors;
behaviour Menu(endless: bool = true) {
    on quit {
        println("saving");
        if this.endless { while true { score += 1; } }
        await 1fr;
        println("this must not come");
    }
}
public var score = 0;
"#;
    let scene = "scene 2d\nentity A { Menu menu {} }\nentity B { Menu menu { endless: false } }\n";
    for native in [false, true] {
        let mut game = Game::unrecorded(&[("scripts/Game.hor", script), ("scenes/menu.scene.hor", scene)], native);
        game.play(1);
        let start = Instant::now();
        game.host.end_game(&mut game.world, Duration::from_secs(1));
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        let said = game.host.take_output();
        assert!(said.starts_with("saving\n") && !said.contains("must not"), "{said}");
    }
}

/// What a scene and the game end with stops like any other script, while the world and the time wait.
#[test]
fn a_debugger_stops_in_what_a_scene_and_the_game_end_with() {
    let script = r#"
namespace Doors;
behaviour Menu(name: text = "") {
    on ready { println($"in {this.name}"); }
    on disable {
        println($"off {this.name}");
    }
    on destroy {
        println($"gone {this.name}");
    }
    on quit {
        let left = 1;
        println($"bye {this.name} {left}");
    }
}
"#;
    let scene = "scene 2d\nentity A { Menu menu { name: \"a\" } }\nentity B { Menu menu { name: \"b\" } }\n";
    let files = [("scripts/Game.hor", script), ("scenes/menu.scene.hor", scene)];
    let mut game = Game::new(&files);
    let mut plain = Game::new(&files);
    for command in ["initialize", "attach", "configurationDone"] {
        ask(&mut game, command, json!({}));
    }
    let wanted = ["off {", "gone {", "bye {"].map(|text| line(script, text));
    let lines: Vec<_> = wanted.iter().map(|line| json!({"line":line})).collect();
    let source = json!({"path":"/games/one/scripts/Game.hor"});
    ask(&mut game, "setBreakpoints", json!({"source":source,"breakpoints":lines}));
    // Where it stopped and for whom, after some pictures in which nothing moves.
    let stopped = |game: &mut Game, wait: &mut dyn FnMut(&mut Game) -> bool| {
        for _ in 0..3 {
            assert!(!wait(game) && game.host.is_stopped());
        }
        let trace = ask(game, "stackTrace", json!({"threadId":1})).0;
        let frame = &trace["stackFrames"][0];
        let name = ask(game, "evaluate", json!({"expression":"this.name","frameId":frame["id"]})).0;
        (frame["line"].as_u64().unwrap() as usize, name["result"].as_str().unwrap().to_owned())
    };
    let next = SceneChange { path: "scenes/menu.scene.hor".into(), fade: None };
    game.play(2);
    plain.play(2);

    let mut leave = |game: &mut Game| game.host.leave_scene(&mut game.world);
    assert!(!leave(&mut game));
    for (line, name) in [(wanted[0], "\"a\""), (wanted[1], "\"a\""), (wanted[0], "\"b\"")] {
        assert_eq!(stopped(&mut game, &mut leave), (line, name.to_owned()));
        ask(&mut game, "continue", json!({"threadId":1}));
        // The last breakpoint is left by the debugger itself.
        assert!(!leave(&mut game));
    }
    ask(&mut game, "stepOut", json!({"threadId":1}));
    assert!(leave(&mut game) && !game.host.is_stopped());
    game.host.begin_scene(None).unwrap();
    game.enter();
    plain.go(next.clone());
    assert_eq!(game.play(2), plain.play(2), "it goes on as without a debugger");

    let limit = Duration::from_millis(200);
    let mut quit = |game: &mut Game| game.host.end_game(&mut game.world, limit);
    assert!(!quit(&mut game));
    assert_eq!(stopped(&mut game, &mut quit), (wanted[2], "\"a\"".to_owned()));
    std::thread::sleep(limit * 2);
    ask(&mut game, "next", json!({"threadId":1}));
    assert!(!quit(&mut game), "a step is a stop");
    ask(&mut game, "continue", json!({"threadId":1}));
    assert!(!quit(&mut game));
    assert_eq!(stopped(&mut game, &mut quit), (wanted[2], "\"b\"".to_owned()));
    // Without the debugger it goes on.
    ask(&mut game, "disconnect", json!({}));
    assert!(quit(&mut game));
    assert!(plain.host.end_game(&mut plain.world, limit));
    let said = game.host.take_output();
    assert_eq!(said, "bye a 1\nbye b 1\n");
    assert_eq!(said, plain.host.take_output());

    // Whoever doesn't wait for the debugger leaves out the rest, and the game goes on.
    let mut game = Game::new(&files);
    for command in ["initialize", "attach", "configurationDone"] {
        ask(&mut game, command, json!({}));
    }
    ask(&mut game, "setBreakpoints", json!({"source":source,"breakpoints":lines}));
    game.play(2);
    game.go(next);
    assert!(!game.host.is_stopped());
    assert_eq!(game.play(2), "in a\nin b\n");
    assert!(!game.host.leave_scene(&mut game.world));
    assert!(game.host.end_game(&mut game.world, limit), "nobody of the scene is left to say goodbye");
}
