//! The two games of HIDL's guide, `docs/guide` in `hidl`. After each section of a chapter the project has to load
//! and run without a word, and at the end the game is played.
#![cfg(all(feature = "scripting", feature = "nanite"))]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use horizon::{
    assets2d::{Assets2D, SceneAssets},
    content::{ContentStore, DiskSource},
    gameplay::{DirFiles, GameplayHost, InputBinder, ScriptProject, TickInput, set_scene_gravity},
    glam::Vec2,
    hidl::Value,
    input::{InputEvent, InputState, Key},
    physics2d::PhysicsWorld2D,
    scene::{EntityId, World},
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

fn purse(game: &Game, field: &str) -> f64 {
    let Value::Number(n) = game.field("Hero", "purse", field) else { panic!("{field} is no number") };
    n
}

#[test]
fn the_2d_game_can_be_won() {
    let files = chapter("2d", "4-game-2d.md", 6);
    let mut game = Game::new("2d-played", &files);
    let news = |game: &Game| match game.field("Menu", "menu", "news") {
        Value::String(news) => news.to_string(),
        other => panic!("{other:?}"),
    };
    game.step(&TickInput::default());
    assert_eq!(game.scene, "scenes/Menu.scene.hor");
    assert_eq!(news(&game), "0 coins in 0 seconds");
    game.step(&walk(0.0, true));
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
    game.step(&walk(0.0, true));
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
    assert_eq!(game.said, "");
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
    let number = |game: &Game, field: &str| match game.field("Door", "door", field) {
        Value::Number(n) => n,
        other => panic!("{field} is {other:?}"),
    };
    // It says what is missing.
    let near = |game: &Game| at(game).z < -8.0;
    game.until("the door", 8.0, |game| to(game, 0.0, -9.0), near);
    game.step(&TickInput::default().with("interact", 0.0, true, true));
    assert_eq!(game.field("Door", "door", "news"), Value::String("3 more, please.".into()));
    for (count, x, z) in [(1.0, -5.0, -6.0), (2.0, 6.0, 0.0), (3.0, -6.0, 4.0)] {
        game.until(&format!("lamp {count}"), 8.0, |game| to(game, x, z), |game| number(game, "found") == count);
    }
    game.until("the door again", 8.0, |game| to(game, 0.0, -9.0), near);
    game.step(&TickInput::default().with("interact", 0.0, true, true));
    assert_eq!(game.field("Door", "door", "open"), Value::Bool(true));
    game.until("out of the yard", 8.0, |game| to(game, 0.0, -13.0), |game| at(game).z < -10.5);
    assert_eq!(game.said, "");
}

/// Each key of the table of actions in the reference presses its action, and no other key does.
/// The rules of the specification. Each of its projects prints what stands below it.
#[test]
fn the_specification_of_games() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hidl/docs/spec/v1/games.md");
    let text = fs::read_to_string(path).unwrap();
    let sections = sections("../spec/v1/games.md");
    assert_eq!(sections.len(), 4);
    for (title, files) in &sections {
        let section = text.split("\n## ").find(|section| section.starts_with(title.as_str())).unwrap();
        let wanted = section.split_once("```text\n").unwrap().1.split_once("```").unwrap().0;
        let mut game = Game::new("rules", files);
        for _ in 0..60 {
            game.step(&TickInput::default());
            if game.host.take_quit() {
                game.end();
                break;
            }
        }
        assert_eq!(game.said, wanted, "{title}");
    }
}

#[test]
fn the_reference_has_the_keys_of_every_action() {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hidl/docs/guide/reference.md");
    let text = fs::read_to_string(guide).unwrap();
    let table = text.split("## Actions").nth(1).unwrap().split("\n## ").next().unwrap();
    let mut rows = 0;
    for row in table.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        let (flat, spatial) = cells[2].split_once(". In 3D only ").unwrap_or((cells[2], cells[2]));
        for name in cells[1].split(", ").map(|name| name.trim_matches('`').to_owned()) {
            if name.starts_with("look") {
                continue;
            }
            for (keys, is_3d) in [(flat, false), (spatial, true)] {
                let keys: Vec<_> = keys.split(',').map(str::trim).filter(|key| !key.starts_with("and the")).collect();
                for &key in Key::ALL {
                    let binder = InputBinder::new(vec![name.clone()]);
                    let mut binder = if is_3d { binder.in_3d() } else { binder };
                    let mut input = InputState::default();
                    input.push(InputEvent::key(key, true));
                    binder.observe(&input);
                    let pressed = binder.take_tick_input(&input).actions.iter().any(|action| action.0 == name && action.3);
                    let written = keys.contains(&format!("{key:?}").as_str());
                    assert_eq!(pressed, written, "{name}, {key:?}, 3D {is_3d}");
                }
            }
            rows += 1;
        }
    }
    assert!(rows >= 20, "{rows}");
}
