//! Going from scene to scene, what stays and what ends, and `on quit`.
#![cfg(feature = "scripting")]

use std::{collections::BTreeMap, io, time::Duration, time::Instant};

use horizon::{
    assets2d::SceneSpec,
    gameplay::{GameplayHost, ProjectFiles, SceneChange, ScriptProject, TickInput, build_native_image_for},
    scene::World,
};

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
    assert_eq!(game.play(3), "fault: change_scene needs a scene, such as scenes.menu\n");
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
