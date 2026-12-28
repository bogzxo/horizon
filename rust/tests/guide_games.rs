//! The two games of HIDL's guide, `docs/guide` in `hidl`, and the one of its page for agents. After each section of a chapter the project has to load
//! and run without a word, and at the end the game is played.
#![cfg(all(feature = "scripting", feature = "nanite"))]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use hidl_compiler::packages;
use horizon::{
    assets2d::{Assets2D, SceneAssets},
    content::{ContentStore, DiskSource},
    gameplay::{DirFiles, GameplayHost, ScriptProject, TestEnd, TickInput, set_scene_gravity},
    glam::Vec2,
    hidl::Value,
    physics2d::PhysicsWorld2D,
    scene::{EntityId, World},
    ui::layout_script::Said,
};

const DT: f32 = 1.0 / 60.0;
const SCENE: &str = "scenes/Main.scene.hor";

/// The files of the project after each section that wrote some.
fn sections(chapter: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hidl/docs/guide");
    let text = fs::read_to_string(guide.join(chapter)).unwrap();
    let (mut files, mut sections) = (BTreeMap::new(), Vec::new());
    for section in text.split("\n## ").skip(1) {
        let title = section.lines().next().unwrap().to_owned();
        let mut fences = section.split("\n```");
        let mut wrote = false;
        while let Some(fence) = fences.next() {
            let Some(rest) = fence.strip_prefix("hor") else { continue };
            let (file, text) = rest.split_once('\n').unwrap();
            // The end of the fence.
            fences.next();
            // One without a file is a part to look at.
            if let Some(file) = file.strip_prefix(" file=") {
                files.insert(file.to_owned(), format!("{text}\n"));
                wrote = true;
            }
        }
        if wrote {
            sections.push((title, files.clone()));
        }
    }
    sections
}

struct Game {
    root: PathBuf,
    host: GameplayHost,
    world: World,
    said: String,
    /// The scene it is in.
    scene: String,
}

impl Drop for Game {
    fn drop(&mut self) {
        if !self.root.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

impl Game {
    fn new(name: &str, files: &BTreeMap<String, String>) -> Self {
        let root = std::env::temp_dir().join(format!("horizon-guide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (file, text) in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let sprites = root.join("assets/sprites");
        fs::create_dir_all(&sprites).unwrap();
        for picture in ["player_idle", "coin", "tiles"] {
            image::RgbaImage::new(8, 8).save(sprites.join(format!("{picture}.png"))).unwrap();
        }
        Self::open(root, name)
    }

    /// The game in this folder, as somebody starts it. What it saves stays in the folder.
    fn open(root: PathBuf, name: &str) -> Self {
        let mut project = ScriptProject::scan(&DirFiles(root.clone()));
        project.saves = Some(root.join("saves/save.json"));
        let entry = project.manifest.lines().find_map(|line| line.trim().strip_prefix("entry_scene: \"")?.strip_suffix("\","));
        let scene = entry.unwrap_or(SCENE).to_owned();
        let assets = Self::assets(&root, &scene);
        let host = GameplayHost::for_project(project, Some(assets.clone())).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut game = Self { root, host, world: World::new(), said: String::new(), scene: String::new() };
        game.host.vm_mut().heap_mut().seed_random(7);
        game.enter(&scene, assets);
        game
    }

    fn assets(root: &Path, scene: &str) -> SceneAssets {
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(root)))));
        SceneAssets::new(&assets, scene)
    }

    fn enter(&mut self, scene: &str, assets: SceneAssets) {
        let Self { host, .. } = self;
        let name = scene;
        let spec = assets.scene_spec(scene).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut world = World::new();
        world.resources.insert(assets.clone());
        let report = spec.apply_with(&mut world, host.registry(), Some(&assets));
        assert!(report.is_clean(), "{name}: {report:?}");
        set_scene_gravity(&mut world, &spec);
        if let Some((_, Value::Vector(g))) = spec.properties.iter().find(|(name, _)| name == "gravity")
            && let [x, y] = g[..]
        {
            world.resources.get_or_default::<PhysicsWorld2D>().world.set_gravity(Vec2::new(x, y));
        }
        world.initialize_all();
        self.world = world;
        self.scene = scene.to_owned();
    }

    fn step(&mut self, input: &TickInput) {
        self.host.step(&mut self.world, DT, input).unwrap_or_else(|fault| panic!("{fault}"));
        self.said += &self.host.take_output();
        if let Some(change) = self.host.take_scene() {
            let assets = Self::assets(&self.root, &change.path);
            self.host.leave_scene(&mut self.world);
            self.host.begin_scene(Some(assets.clone())).unwrap();
            self.enter(&change.path, assets);
        }
    }

    /// What the player does when somebody closes the window.
    fn end(&mut self) {
        self.host.end_game(&mut self.world, std::time::Duration::from_secs(1));
        self.said += &self.host.take_output();
    }

    /// Plays until `done`, at most for `seconds`, with what `keys` presses.
    fn until(&mut self, what: &str, seconds: f32, keys: impl Fn(&Self) -> TickInput, done: impl Fn(&Self) -> bool) {
        for _ in 0..(seconds / DT) as usize {
            if done(self) {
                return;
            }
            let input = keys(self);
            self.step(&input);
        }
        let at = self.world.world_position(self.find("Hero"));
        panic!("not after {seconds} s: {what}, the hero is at {at:?}\n{}", self.said);
    }

    fn find(&self, name: &str) -> EntityId {
        self.world.find(name).unwrap_or_else(|| panic!("no {name}"))
    }

    fn field(&self, entity: &str, component: &str, field: &str) -> Value {
        let value = self.host.script_field(self.find(entity), component, field);
        value.unwrap_or_else(|| panic!("no {entity}.{component}.{field}"))
    }
}

/// Every section by itself, and the files at the end.
fn chapter(name: &str, chapter: &str, wanted: usize) -> BTreeMap<String, String> {
    let sections = sections(chapter);
    assert_eq!(sections.len(), wanted, "sections of {chapter} with files");
    for (title, files) in &sections {
        let mut game = Game::new(name, files);
        for _ in 0..240 {
            game.step(&TickInput::default());
        }
        assert_eq!(game.said, "", "{chapter}, {title}");
    }
    sections.into_iter().last().unwrap().1
}

fn walk(x: f32, jump: bool) -> TickInput {
    TickInput::default().with("move_x", x, x != 0.0, false).with("jump", 0.0, jump, jump)
}

/// The first button of the menu.
fn play() -> TickInput {
    TickInput { said: vec![Said { name: "play".into(), value: None, is_secret: false }], ..Default::default() }
}

fn purse(game: &Game, field: &str) -> f64 {
    let Value::Number(n) = game.field("Hero", "purse", field) else { panic!("{field} is no number") };
    n
}

#[test]
fn the_2d_game_can_be_won() {
    let files = chapter("2d", "4-game-2d.md", 7);
    let mut game = Game::new("2d-played", &files);
    let news = |game: &Game| match game.field("Menu", "menu", "news") {
        Value::String(news) => news.to_string(),
        other => panic!("{other:?}"),
    };
    game.step(&TickInput::default());
    assert_eq!(game.scene, "scenes/Menu.scene.hor");
    assert_eq!(news(&game), "0 coins in 0 seconds");
    game.step(&play());
    assert_eq!(game.scene, SCENE);
    game.step(&TickInput::default());
    let x = |game: &Game| game.world.world_position(game.find("Hero")).unwrap().x;
    for (at, wanted) in [(-120.0_f32, 1.0), (-20.0, 2.0), (140.0, 3.0)] {
        // Over the block it takes a jump, and one more where the hero stands still.
        let keys = |game: &Game| walk((at - x(game)).signum(), game.host.tick() % 50 == 0);
        game.until(&format!("coin {wanted}"), 12.0, keys, |game| purse(game, "coins") == wanted);
    }
    // The slime lives beside the last coin.
    let bitten = |game: &Game| purse(game, "lives") < 3.0;
    game.until("the slime bites", 8.0, |game| walk((90.0 - x(game)).signum(), false), bitten);
    let gate = |game: &Game| game.field("Gate", "gate", "won") == Value::Bool(true);
    game.until("through the gate", 12.0, |_| walk(1.0, false), gate);
    let in_cave = |game: &Game| game.scene == "scenes/Cave.scene.hor";
    game.until("the second level", 3.0, |_| walk(0.0, false), in_cave);
    game.step(&TickInput::default());
    assert_eq!((purse(&game, "coins"), purse(&game, "lives")), (0.0, 3.0), "another hero");

    // Somebody leaves here and comes back the next day.
    for _ in 0..30 {
        game.step(&TickInput::default());
    }
    assert!(!game.host.take_quit());
    game.step(&TickInput::default().with("quit", 1.0, true, true));
    assert!(game.host.take_quit(), "Escape ends the game");
    game.end();
    assert_eq!(game.said, "");
    let mut game = Game::open(std::mem::take(&mut game.root), "2d-again");
    game.step(&TickInput::default());
    let before = news(&game);
    assert!(before.starts_with("3 coins in ") && !before.contains(" in 0 "), "{before}");
    game.step(&play());
    assert!(in_cave(&game), "it goes on where it was");
    game.step(&TickInput::default());
    for (at, wanted) in [(-100.0_f32, 1.0), (100.0, 2.0)] {
        // Over the slime.
        let keys = |game: &Game| walk((at - x(game)).signum(), game.host.tick() % 50 == 0);
        game.until(&format!("coin {wanted} of the cave"), 20.0, keys, |game| purse(game, "coins") == wanted);
    }
    game.until("through the second gate", 20.0, |_| walk(1.0, false), |game| gate(game));
    game.until("the menu", 3.0, |_| walk(0.0, false), |game| game.scene == "scenes/Menu.scene.hor");
    game.step(&TickInput::default());
    assert_eq!(game.field("Menu", "menu", "title"), Value::String("YOU MADE IT!".into()));
    assert!(news(&game).starts_with("5 coins in "), "{}", news(&game));
    game.step(&TickInput::default().with("forget", 1.0, true, true));
    assert_eq!(news(&game), "All is forgotten");
    game.end();
    let mut game = Game::open(std::mem::take(&mut game.root), "2d-forgotten");
    game.step(&TickInput::default());
    assert_eq!(news(&game), "0 coins in 0 seconds");
    assert_eq!(game.said, "");
}

/// The chapter shows a test and what it says when the hero is too slow.
#[test]
fn the_test_of_the_2d_game_plays_it() {
    let sections = sections("4-game-2d.md");
    let (_, files) = sections.iter().find(|(title, _)| title == "A test that plays").unwrap();
    let ends = |name: &str, files: &BTreeMap<String, String>| {
        let mut game = Game::new(name, files);
        game.host.run_test("the hero takes a coin").unwrap();
        for _ in 0..240 {
            // An `assert` that isn't so ends the tick with a fault, and the end of the test says what it told.
            let ran = game.host.step(&mut game.world, DT, &TickInput::default());
            if let Some(end) = game.host.test_end(&game.world) {
                assert!((60..=62).contains(&game.host.tick()), "{} ticks", game.host.tick());
                return end;
            }
            ran.unwrap_or_else(|fault| panic!("{fault}"));
        }
        panic!("the test doesn't end")
    };
    assert_eq!(ends("2d-test", files), TestEnd::Passed);
    let mut slow = files.clone();
    let hero = slow.get_mut("scripts/PlayerController.hor").unwrap();
    let (before, behind) = hero.split_once("speed: f32 in 10 to 600 = 180,").expect("the speed of the hero");
    *hero = format!("{before}speed: f32 in 10 to 600 = 18,{behind}");
    let why = "`scene.Hero.purse.coins == 1` isn't so\n  left:  0\n  right: 1".into();
    let failed = TestEnd::Failed { why, at: Some(("scripts/Tests.hor".into(), 9)) };
    assert_eq!(ends("2d-test-slow", &slow), failed);
}

#[test]
fn the_3d_game_can_be_won() {
    let files = chapter("3d", "5-game-3d.md", 4);
    let mut game = Game::new("3d-played", &files);
    let hero = game.find("Hero");
    game.step(&TickInput::default());
    let at = |game: &Game| game.world.world_matrix(hero).unwrap().translation;
    // The camera looks along -Z from the start, so the keys are the directions of the yard.
    let to = |game: &Game, x: f32, z: f32| {
        let way = Vec2::new(x - at(game).x, at(game).z - z).clamp_length_max(1.0);
        TickInput::default().with("move_x", way.x, true, false).with("move_y", way.y, true, false)
    };
    let lamps = |game: &Game| match game.field("Hero", "hero", "lamps") {
        Value::Number(n) => n,
        other => panic!("lamps are {other:?}"),
    };
    // It says what is missing.
    let near = |game: &Game| at(game).z < -8.0;
    game.until("the door", 8.0, |game| to(game, 0.0, -9.0), near);
    game.step(&TickInput::default().with("interact", 0.0, true, true));
    assert_eq!(game.field("Door", "door", "news"), Value::String("3 more, please.".into()));
    for (count, x, z) in [(1.0, -5.0, -6.0), (2.0, 6.0, 0.0), (3.0, -6.0, 4.0)] {
        game.until(&format!("lamp {count}"), 8.0, |game| to(game, x, z), |game| lamps(game) == count);
    }
    game.until("the door again", 8.0, |game| to(game, 0.0, -9.0), near);
    game.step(&TickInput::default().with("interact", 0.0, true, true));
    assert_eq!(game.field("Door", "door", "open"), Value::Bool(true));
    game.until("out of the yard", 8.0, |game| to(game, 0.0, -13.0), |game| at(game).z < -10.5);
    assert_eq!(game.said, "");
}

/// The game that the skill page shows to agents, played until it is lost and once more.
#[test]
fn the_game_of_the_skill_can_be_played() {
    let sections = sections("../../.agents/skills/hidl/SKILL.md");
    let (_, files) = sections.iter().find(|(title, _)| title == "A game").unwrap();
    let files = files.iter().filter_map(|(file, text)| Some((file.strip_prefix("stars/")?.to_owned(), text.clone())));
    let mut game = Game::new("skill", &files.collect());
    let number = |game: &Game, field: &str| match game.field("Game", "sky", field) {
        Value::Number(n) => n,
        other => panic!("{field} is {other:?}"),
    };
    let lowest = |game: &Game| {
        let stars = game.world.entities_with_tag("star").map(|id| game.world.world_position(id).unwrap());
        stars.min_by(|a, b| a.y.total_cmp(&b.y)).map(|star| star.x)
    };
    let after = |game: &Game| {
        let x = game.world.world_position(game.find("Basket")).unwrap().x;
        walk(lowest(game).map_or(0.0, |star| (star - x).signum()), false)
    };
    game.step(&TickInput::default());
    while number(&game, "caught") < 5.0 {
        game.step(&after(&game));
        assert!(game.host.tick() < 3600 && number(&game, "lost") < 3.0, "{} caught", number(&game, "caught"));
    }
    while number(&game, "lost") < 3.0 {
        let away = if lowest(&game).unwrap_or(1.0) > 0.0 { -1.0 } else { 1.0 };
        game.step(&walk(away, false));
        assert!(game.host.tick() < 7200, "nothing is lost");
    }
    for _ in 0..120 {
        game.step(&TickInput::default());
    }
    game.step(&walk(0.0, true));
    game.step(&TickInput::default());
    assert_eq!((number(&game, "caught"), number(&game, "lost")), (0.0, 0.0), "Space begins it again");
    game.end();
    let saved = fs::read_to_string(game.root.join("saves/save.json")).unwrap();
    assert!(saved.contains("best") && saved.contains("caught"), "{saved}");
    assert_eq!(game.said, "");
}

/// The table of actions in the reference has the keys that the engine has.
#[test]
fn the_reference_has_the_keys_of_every_action() {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hidl/docs/guide/reference.md");
    let text = fs::read_to_string(guide).unwrap();
    let table = text.split("## Actions").nth(1).unwrap().split("\n## ").next().unwrap();
    let mut written = [false, true].map(packages::engine_actions);
    for row in table.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        for name in cells[1].split(", ").map(|name| name.trim_matches('`')) {
            let keys = |cell: &str| packages::action(&format!("{name}: {}", cell.trim_matches('`')));
            for (known, is_3d) in written.iter_mut().zip([false, true]) {
                let cell = match cells[2].split_once(", in 3D") {
                    _ if ["look", "pointer"].iter().any(|of| name.starts_with(of)) => continue,
                    Some((_, "")) if !is_3d => continue,
                    Some((_, own)) if is_3d && !own.is_empty() => own.trim(),
                    Some((all, _)) => all,
                    None => cells[2],
                };
                let at = known.iter().position(|action| action.name == name);
                assert_eq!(keys(cell).as_ref(), at.map(|at| &known[at]), "{name}, 3D {is_3d}");
                known.remove(at.unwrap());
            }
        }
    }
    let missing: Vec<_> = written.iter().flatten().map(|action| &action.name[..]).collect();
    assert_eq!(missing, ["pointer_x", "pointer_y", "pointer_x", "pointer_y", "look_x", "look_y"]);
}
