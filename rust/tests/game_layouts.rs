//! The layouts a scene shows over itself, run by the engine with scripts: the values of the game are in them, they are
//! laid out as the preview of an editor lays them out, and an edited file is shown at once.
#![cfg(feature = "scripting")]

use std::{cell::RefCell, fs, path::PathBuf, rc::Rc, sync::Arc};

use horizon::{
    EngineConfig, GameEngine,
    assets2d::{Assets2D, SceneAssets},
    content::{ContentStore, DiskSource},
    core::{Rect, Vec2},
    gameplay::{DirFiles, GameplayHost, ScriptProject, TickInput},
    hidl::Value,
    graphics::{Canvas, Color, GraphicsDevice, Renderer2D},
    input::{GamepadInput, InputEvent, InputState, Key, MouseButton, Phase, Pointer},
    layouts::{SceneLayouts, Used},
    scene::World,
    scene2d::{EditorCamera2D, Scene2D, Scene2DApp, Scene2DContext},
    ui::{
        Ui,
        layout_script::{LayoutDocument, LayoutView, Said},
    },
};

const DT: f32 = 1.0 / 60.0;
const HUD: &str = "layouts/hud.layout.hor";

const PROJECT: &str = "project { name: \"HUD\", namespace: Hud, version: 0.1.0, typing: checked, \
                       layers: [actors], tags: [coin] }\n";
const SCRIPT: &str = r#"namespace Hud;

enum Mood { calm, angry }

component Stats {
    coins: int = 0,
    speed: f32 = 0.0,
    lives: int = 3,
}

behaviour Collect() {
    var keys: int = 0;
    var mood: Mood = Mood.calm;
    on fixed_tick(dt) {
        me.stats.coins += 1;
        me.stats.speed += 0.1;
        if (me.stats.coins == 3) {
            this.keys = 2;
            this.mood = Mood.angry;
            destroy(scene.Coin);
        }
    }
}
"#;
const LAYOUT: &str = r#"layout
style warning { color: 0xff6b5e, bold }
@preview {
    scene.Hero.stats.coins: 5,
    scene.Hero.stats.speed: 0.5,
    scene.Hero.stats.lives: 3,
    scene.Hero.control.keys: 2,
}
stack hud {
    anchor: top_left,
    direction: horizontal,
    fill: horizontal,
    padding: 10,
    spacing: 22,
    color: 0x0f1729b8,
    label coins { text: $"COINS {scene.Hero.stats.coins}", if scene.Hero.stats.coins > 4 { ...warning } },
    label speed { text: $"{scene.Hero.stats.speed} KM/H" },
    progress_bar lives { size: 80x12, progress: scene.Hero.stats.lives / 4.0 },
    label keys { text: $"KEYS {scene.Hero.control.keys}" },
}
"#;

/// A project in a folder of its own, gone with the test.
struct Project(PathBuf, Assets2D);

impl Project {
    fn new(name: &str, dimension: &str, layout: &str) -> Self {
        let root = std::env::temp_dir().join(format!("horizon-layouts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for folder in ["scenes", "scripts", "layouts"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let at = if dimension == "3d" { "(0, 0, 0)" } else { "(0, 0)" };
        let camera = if dimension == "3d" { "Camera3D view { }" } else { "Camera2D view { }" };
        let scene = format!(
            "scene {dimension}\nentity Hero {{ position: {at}, Stats stats {{ }}, Collect control {{ }} }}\n\
             entity Coin {{ position: {at}, tags: [coin] }}\nentity View {{ position: {at}, {camera} }}\n\
             entity Hud {{ CanvasLayer layer {{ layout: \"{HUD}\", order: 10 }} }}\n"
        );
        fs::write(root.join("project.hor"), PROJECT).unwrap();
        fs::write(root.join("scripts/hero.hor"), SCRIPT).unwrap();
        fs::write(root.join("scenes/main.scene.hor"), scene).unwrap();
        fs::write(root.join(HUD), layout).unwrap();
        let store = ContentStore::new(Arc::new(DiskSource::with_root(root.clone())));
        Self(root, Assets2D::new(Arc::new(store)))
    }

    fn write(&self, layout: &str) {
        fs::write(self.0.join(HUD), layout).unwrap();
        self.1.reload(HUD);
    }

    fn boot(&self) -> (GameplayHost, World) {
        let assets = SceneAssets::new(&self.1, "main");
        let host =
            GameplayHost::for_project(ScriptProject::scan(&DirFiles(self.0.clone())), Some(assets.clone())).unwrap();
        let mut world = World::new();
        self.apply(&host, &mut world);
        (host, world)
    }

    fn apply(&self, host: &GameplayHost, world: &mut World) {
        let assets = SceneAssets::install(world, &self.1, "main");
        let scene = assets.scene_spec("scenes/main.scene.hor").unwrap();
        let report = scene.apply_with(world, host.registry(), Some(&assets));
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn step(host: &mut GameplayHost, world: &mut World) {
    host.step(world, DT, &TickInput::default()).unwrap_or_else(|fault| panic!("{fault}"));
}

/// The texts of the first layout that is shown.
fn texts(world: &World) -> Vec<String> {
    let layouts = world.resources.get::<SceneLayouts>().expect("layouts");
    let shown = layouts.shown().next().expect("a layout that is shown");
    let texts = shown.tree.root.children.iter().filter_map(|part| part.property("text"));
    texts.map(|text| text.as_str().unwrap().to_owned()).collect()
}

/// The game as the player runs it, with a switch that pauses its scripts.
struct Player {
    project: Rc<Project>,
    host: Rc<RefCell<GameplayHost>>,
    paused: Rc<RefCell<bool>>,
    /// What the last frame kept from the actions.
    used: Rc<RefCell<Used>>,
    edited: bool,
}

impl Scene2DApp for Player {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        self.project.apply(&self.host.borrow(), ctx.world);
        if self.edited {
            ctx.world.resources.insert(EditorCamera2D { position: Vec2::ZERO, zoom: 1.0 });
        }
    }
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32) {
        self.used.replace(SceneLayouts::take_used(ctx.world));
    }
    fn fixed_update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        if !*self.paused.borrow() {
            let input = TickInput { said: SceneLayouts::take_said(ctx.world), ..Default::default() };
            let mut host = self.host.borrow_mut();
            host.begin_tick(ctx.world, &input).unwrap();
            host.fixed_tick(ctx.world, dt, &input).unwrap();
        }
    }
    fn fixed_step_done(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        if !*self.paused.borrow() {
            self.host.borrow_mut().end_tick(ctx.world, dt).unwrap();
        }
    }
}

struct Run {
    engine: GameEngine,
    project: Rc<Project>,
    host: Rc<RefCell<GameplayHost>>,
    paused: Rc<RefCell<bool>>,
    used: Rc<RefCell<Used>>,
}

impl Run {
    fn new(name: &str, dimension: &str) -> Self {
        Self::with(name, dimension, false, false)
    }

    /// `edited` as in the scene view of an editor, `paused` before the first tick.
    fn with(name: &str, dimension: &str, edited: bool, paused: bool) -> Self {
        Self::of(Project::new(name, dimension, LAYOUT), edited, paused)
    }

    fn of(project: Project, edited: bool, paused: bool) -> Self {
        let project = Rc::new(project);
        let host = Rc::new(RefCell::new(project.boot().0));
        let paused = Rc::new(RefCell::new(paused));
        let used = Rc::new(RefCell::new(Used::default()));
        let player =
            Player { project: project.clone(), host: host.clone(), paused: paused.clone(), used: used.clone(), edited };
        let config = EngineConfig::new("HUD", 1280, 720).application();
        let scene = Scene2D::new(player, &config);
        let mut engine = GameEngine::new(config);
        engine.start(scene);
        Self { engine, project, host, paused, used }
    }

    /// Runs until the scripts did `ticks` ticks, and gives what was drawn over the last frame.
    fn until(&mut self, ticks: u64) -> String {
        self.paused.replace(false);
        while self.host.borrow().tick() < ticks {
            self.engine.tick(DT);
        }
        self.frame()
    }

    /// One more frame, in which no script runs.
    fn frame(&mut self) -> String {
        recorded(&self.drawn())
    }

    fn drawn(&mut self) -> Canvas {
        let was = self.paused.replace(true);
        let canvas = self.engine.tick(DT).ui_canvas.clone();
        self.paused.replace(was);
        canvas
    }
}

/// What a canvas was given to draw, in a form two canvases can be compared by. The page of letters
/// is left out: every test of this process writes into the same one, and what is taken from it says
/// each quad.
fn recorded(canvas: &Canvas) -> String {
    let quads: Vec<_> = canvas.quad_geometry().collect();
    let all = format!("{canvas:?}");
    let mut parts = all.split("pixels: RwLock {");
    let mut drawn = format!("{} quads, {} batches: {quads:?} ", canvas.len(), canvas.batch_count());
    drawn.push_str(parts.next().unwrap());
    for part in parts {
        drawn.push_str(part.split_once("poisoned: ").unwrap().1);
    }
    drawn
}

/// The pixels of a canvas, on a GPU without a window. `None` on a machine without one.
fn picture(canvas: &Canvas) -> Option<Vec<u8>> {
    pollster::block_on(async {
        let gpu = GraphicsDevice::headless().await.ok()?;
        let target = gpu.target(1280, 720).unwrap();
        let sky = Color { r: 0.3, g: 0.5, b: 0.8, a: 1.0 };
        Renderer2D::offscreen(&gpu).render(&target, canvas, Some(sky)).unwrap();
        Some(target.read_rgba(&gpu).await.unwrap())
    })
}

/// A layout as an editor shows it, with the values of its `@preview`.
fn previewed(layout: &str) -> String {
    recorded(&preview(layout))
}

fn preview(layout: &str) -> Canvas {
    let document = LayoutDocument::parse(layout).unwrap();
    let tree = document.preview(&|_| Err(String::new())).unwrap();
    let mut ui = Ui::new();
    LayoutView::build(&mut ui, tree, None).unwrap();
    ui.set_scales(1.0, 1.0);
    ui.update(&InputState::default(), Rect::new(0.0, 0.0, 1280.0, 720.0), DT);
    let mut canvas = Canvas::new();
    canvas.set_pixel_scale(1.0);
    ui.draw(&mut canvas, 1.0);
    canvas
}

#[test]
fn a_layout_reads_the_game_after_every_tick() {
    let layout = LAYOUT.replace(
        "    label keys",
        "    label rest { text: $\"{world.query(coin).length} left, {scene.Hero.control.mood}\" },\n    label keys",
    );
    let project = Project::new("reads", "2d", &layout);
    let (mut host, mut world) = project.boot();
    step(&mut host, &mut world);
    assert_eq!(texts(&world), ["COINS 1", "0.1 KM/H", "1 left, calm", "KEYS 0"]);
    for _ in 0..3 {
        step(&mut host, &mut world);
    }
    assert_eq!(texts(&world), ["COINS 4", "0.4 KM/H", "0 left, angry", "KEYS 2"]);
    assert_eq!(host.take_output(), "");
}

#[test]
fn a_layout_compares_with_the_case_of_an_enum() {
    let layout = "layout\nstack hud {
        label mood { text: scene.Hero.control.mood == angry ? \"ANGRY\" : \"CALM\" },
        label voice { text: scene.Hero.control.mood != angry ? \"QUIET\" : \"LOUD\" },
        label face { text: if (calm == scene.Hero.control.mood) { \"SMILES\" } else { \"FROWNS\" } },
    }";
    let project = Project::new("cases", "2d", layout);
    let (mut host, mut world) = project.boot();
    step(&mut host, &mut world);
    assert_eq!(texts(&world), ["CALM", "QUIET", "SMILES"]);
    for _ in 0..3 {
        step(&mut host, &mut world);
    }
    assert_eq!(texts(&world), ["ANGRY", "LOUD", "FROWNS"]);
}

#[test]
fn going_back_in_time_takes_the_layout_along() {
    let project = Project::new("back", "2d", LAYOUT);
    let (mut host, mut world) = project.boot();
    host.record_history(60);
    for _ in 0..9 {
        step(&mut host, &mut world);
    }
    assert_eq!(texts(&world)[0], "COINS 9");
    host.step_back(&mut world, 4).unwrap();
    assert_eq!(texts(&world)[0], "COINS 5");
}

#[test]
fn what_a_layout_does_wrong_is_said_once() {
    let project = Project::new("wrong", "2d", &LAYOUT.replace("control.keys}", "control.kes}"));
    let (mut host, mut world) = project.boot();
    for _ in 0..5 {
        step(&mut host, &mut world);
    }
    let said = host.take_output();
    assert_eq!(said, "layouts/hud.layout.hor:19:32: There is no 'kes'\n");
    // With a mistake in the file the layout from before stays.
    project.write("layout\nstack hud { colour: 0xffffff }");
    step(&mut host, &mut world);
    assert_eq!(texts(&world)[0], "COINS 6");
    step(&mut host, &mut world);
    let said = host.take_output();
    assert_eq!(said, "layouts/hud.layout.hor:2:13: 'stack' has no property 'colour'. Did you mean 'color'?\n");
}

fn the_game_shows_what_the_preview_shows(name: &str, dimension: &str) {
    let mut run = Run::new(name, dimension);
    let game = run.until(5);
    let preview = previewed(LAYOUT);
    assert!(preview.contains("quads") && !preview.starts_with("0 quads"), "nothing was drawn");
    assert_eq!(game, preview);
    // Another value is another picture, so the two are not equal because nothing counts.
    assert_ne!(run.until(6), preview);
}

#[test]
fn a_game_in_2d_shows_what_the_preview_shows() {
    the_game_shows_what_the_preview_shows("same2d", "2d");
}

#[cfg(feature = "nanite")]
#[test]
fn a_game_in_3d_shows_what_the_preview_shows() {
    the_game_shows_what_the_preview_shows("same3d", "3d");
}

#[test]
fn the_picture_of_a_game_is_the_picture_of_the_preview() {
    let mut run = Run::new("picture", "2d");
    run.until(5);
    let (Some(game), Some(preview)) = (picture(&run.drawn()), picture(&preview(LAYOUT))) else { return };
    if let Ok(folder) = std::env::var("HORIZON_PICTURES") {
        for (name, pixels) in [("game", &game), ("preview", &preview)] {
            let file = PathBuf::from(&folder).join(format!("layout-{name}.png"));
            image::save_buffer(file, pixels, 1280, 720, image::ColorType::Rgba8).unwrap();
        }
    }
    let other = |pixels: &[u8], than: &[u8]| pixels.chunks(4).zip(than.chunks(4)).filter(|(a, b)| a != b).count();
    assert_eq!(other(&game, &preview), 0);
    assert!(other(&game, &picture(&Canvas::new()).unwrap()) > 5000, "nothing can be seen");
}

const MENU: &str = r#"layout
stack menu {
    anchor: top_left,
    padding: 10,
    spacing: 10,
    button play { label: "Play", size: 200x40, on_pressed: "play" },
    toggle sound { label: "Sound", size: 200x40, on_changed: "sound" },
    button mute { label: "Nobody hears this", size: 200x40 },
    label coins { text: $"COINS {scene.Hero.stats.coins}" },
}
"#;
/// Counts what it is told, and says the last of it.
const EARS: &str = r#"
    var heard: int = 0;
    var last: text = "";
    func on_pressed(name) { this.heard += 1; this.last = name; }
    func on_changed(name, value) { this.heard += 1; this.last = $"{name} {value}"; }
"#;

/// Presses the middle of a part, as somebody with a mouse does.
fn press(run: &mut Run, part: &str) {
    let mut ui = Ui::new();
    let tree = LayoutDocument::parse(MENU).unwrap().preview(&|_| Err(String::new())).unwrap();
    let view = LayoutView::build(&mut ui, tree, None).unwrap();
    ui.set_scales(1.0, 1.0);
    ui.update(&InputState::default(), Rect::new(0.0, 0.0, 1280.0, 720.0), DT);
    press_at(run, ui.bounds(view.get(part).unwrap()).unwrap().center());
}

fn press_at(run: &mut Run, at: Vec2) {
    for phase in [Phase::Move, Phase::Down, Phase::Up] {
        run.engine.push_input(InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)));
        run.engine.tick(DT);
    }
    let tick = run.host.borrow().tick();
    run.until(tick + 2);
}

/// A game that shows `layout` and counts what is pressed in it.
fn with_ears(name: &str, layout: &str) -> Run {
    let project = Project::new(name, "2d", layout);
    let script = SCRIPT.replace("    var keys: int = 0;", &format!("    var keys: int = 0;{EARS}"));
    fs::write(project.0.join("scripts/hero.hor"), script).unwrap();
    let mut run = Run::of(project, false, false);
    run.until(5);
    run
}

/// The screen of the test is 1280 to 720, so each of these is shown twice as big. One that is narrower stands in the
/// middle, and with `stretch` it has the whole width.
#[test]
fn a_layout_made_for_another_screen_is_scaled_and_hears_where_it_is_seen() {
    let screens = [
        ("{ size: (640, 360) }", Vec2::new(220.0, 60.0)),
        ("{ size: (320, 360) }", Vec2::new(540.0, 60.0)),
        ("{ size: (320, 360), fit: stretch }", Vec2::new(220.0, 60.0)),
    ];
    for (index, (design, play)) in screens.into_iter().enumerate() {
        let layout = MENU.replacen("layout\n", &format!("layout\n@design {design}\n"), 1);
        let mut run = with_ears(&format!("design{index}"), &layout);
        let heard = |run: &Run| run.host.borrow().named_value("control.heard");
        press_at(&mut run, play + Vec2::new(0.0, 45.0));
        assert_eq!(heard(&run).as_deref(), Some("0"), "{design}: between two buttons");
        press_at(&mut run, play);
        assert_eq!(heard(&run).as_deref(), Some("1"), "{design}");
    }
}

#[test]
fn a_layout_made_for_this_screen_looks_as_one_that_does_not_say_it() {
    let (mut plain, mut made) = (
        Run::new("undesigned", "2d"),
        Run::of(Project::new("designed", "2d", &LAYOUT.replacen("layout\n", "layout\n@design { size: (1280, 720) }\n", 1)), false, false),
    );
    plain.until(5);
    made.until(5);
    let (Some(plain), Some(made)) = (picture(&plain.drawn()), picture(&made.drawn())) else { return };
    assert!(plain == made);
}

#[test]
fn a_script_hears_what_is_pressed_in_a_layout() {
    let mut run = with_ears("menu", MENU);
    let heard = |run: &Run| {
        let host = run.host.borrow();
        (host.named_value("control.heard"), host.named_value("control.last"))
    };
    for (part, wanted) in [("play", ("1", "play")), ("sound", ("2", "sound true")), ("mute", ("2", "sound true")), ("sound", ("3", "sound false"))] {
        press(&mut run, part);
        let (count, last) = heard(&run);
        assert_eq!((count.as_deref(), last.as_deref()), (Some(wanted.0), Some(wanted.1)), "{part}");
    }
}

#[test]
fn the_keys_belong_to_the_highest_menu_and_go_back_to_the_one_below() {
    let page = |names: [&str; 2]| {
        let of = |name| format!("button {name} {{ label: \"{name}\", size: 200x40, on_pressed: \"{name}\" }}");
        format!("layout\nstack page {{ anchor: top_left, spacing: 10, {}, {} }}\n", of(names[0]), of(names[1]))
    };
    let project = Project::new("menus", "2d", &page(["map", "bag"]));
    fs::write(project.0.join("layouts/main.layout.hor"), page(["play", "leave"])).unwrap();
    fs::write(project.0.join("layouts/sure.layout.hor"), page(["no", "yes"])).unwrap();
    let ears = r#"
    var said: text = "";
    func on_pressed(name) {
        this.said = $"{this.said} {name}";
        if name == "leave" { scene.Menus.sure.visible = true; }
        if name == "no" { scene.Menus.sure.visible = false; }
        if name == "play" { scene.Menus.main.visible = false; }
    }
"#;
    let script = SCRIPT.replace("    var keys: int = 0;", &format!("    var keys: int = 0;{ears}"));
    fs::write(project.0.join("scripts/hero.hor"), script).unwrap();
    let scene = project.0.join("scenes/main.scene.hor");
    // The HUD lies over both.
    let menus = r#"entity Menus {
    CanvasLayer main { layout: "layouts/main.layout.hor", order: 1, menu: true },
    CanvasLayer sure { layout: "layouts/sure.layout.hor", order: 2, visible: false, menu: true },
}
"#;
    fs::write(&scene, fs::read_to_string(&scene).unwrap() + menus).unwrap();
    let mut run = Run::of(project, false, false);
    run.until(5);
    let mut tap = |keys: &[Key], wanted: &str| {
        for &key in keys {
            for down in [true, false] {
                run.engine.push_input(InputEvent::key(key, down));
                run.engine.tick(DT);
            }
            let tick = run.host.borrow().tick();
            run.until(tick + 3);
        }
        assert_eq!(run.host.borrow().named_value("control.said").as_deref(), Some(wanted), "after {keys:?}");
        let used = run.used.borrow();
        (used.keys.contains(&Key::Left), used.pads.contains(&GamepadInput::A))
    };
    assert_eq!(tap(&[Key::Down, Key::Enter], " leave"), (true, true));
    // The first entry of the other one, which lies over it now, and then on where it was.
    assert_eq!(tap(&[Key::Enter], " leave no"), (true, true));
    assert_eq!(tap(&[Key::Enter], " leave no leave"), (true, true));
    assert_eq!(tap(&[Key::Down, Key::Space], " leave no leave yes"), (true, true));
    assert_eq!(tap(&[Key::Up, Key::Space, Key::Up, Key::Space], " leave no leave yes no play"), (false, false));
    // The game has them again.
    tap(&[Key::Enter, Key::Space, Key::Down], " leave no leave yes no play");
}

#[test]
fn what_was_pressed_is_pressed_again_when_a_tick_is_played_again() {
    let project = Project::new("again", "2d", MENU);
    let script = SCRIPT.replace("    var keys: int = 0;", &format!("    var keys: int = 0;{EARS}"));
    fs::write(project.0.join("scripts/hero.hor"), script).unwrap();
    let (mut host, mut world) = project.boot();
    host.record_history(60);
    step(&mut host, &mut world);
    let said = vec![Said { name: "play".into(), value: None, index: None, is_secret: false }, Said { name: "volume".into(), value: Some(Value::Number(0.5)), index: None, is_secret: false }];
    host.step(&mut world, DT, &TickInput { said, ..Default::default() }).unwrap();
    for _ in 0..5 {
        step(&mut host, &mut world);
    }
    assert_eq!(host.named_value("control.heard").as_deref(), Some("2"));
    assert_eq!(host.named_value("control.last").as_deref(), Some("volume 0.5"));
    host.step_back(&mut world, 6).unwrap();
    assert_eq!(host.named_value("control.heard").as_deref(), Some("0"));
    host.step_forward(&mut world, DT, &TickInput::default()).unwrap();
    assert_eq!(host.named_value("control.heard").as_deref(), Some("2"));
}

#[test]
fn an_edited_layout_is_shown_at_once() {
    let mut run = Run::new("edited", "2d");
    run.until(5);
    let edited = LAYOUT.replace("COINS", "MONEY").replace("spacing: 22", "spacing: 40");
    // While the game runs and while it is paused.
    run.project.write(&edited);
    assert_eq!(run.frame(), previewed(&edited));
    let running = edited.replace("coins: 5", "coins: 6").replace("speed: 0.5", "speed: 0.6");
    assert_ne!(run.until(6), previewed(&running.replace("MONEY", "COINS")));
    assert_eq!(run.frame(), previewed(&running).as_str());
}

#[test]
fn a_scene_that_is_not_played_shows_the_samples_only_in_the_editor() {
    let mut waiting = Run::with("waiting", "2d", false, true);
    assert!(waiting.frame().starts_with("0 quads"));
    // It is there with the first tick, and with what the game says then.
    assert!(!waiting.until(1).starts_with("0 quads"));
    assert_eq!(Run::with("authored", "2d", true, true).frame(), previewed(LAYOUT));
}
