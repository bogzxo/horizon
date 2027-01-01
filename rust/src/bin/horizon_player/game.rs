//! What the player of the desktop and the page of a browser have in common: a game's files, its scene and scripts, and the
//! steps it takes.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;

use horizon::EngineConfig;
#[cfg(feature = "scripting")]
use crate::kept_inputs::Keeper;
#[cfg(feature = "scripting")]
use horizon::{SceneTransition, input::{Key, MouseButton}, layouts::SceneLayouts};
use horizon::assets2d::{Assets2D, Registry, SceneAssets, SceneSpec, project_layers};
use horizon::content::{ContentSource, ContentStore};
use horizon::hidl::Value;
use horizon::scene2d::{Scene2D, Scene2DApp, Scene2DContext};
#[cfg(feature = "scripting")]
use horizon::gameplay::{
    GameplayHost, InputBinder, Pack, ProjectFiles, SceneChange, ScriptFault, ScriptProject, TickInput, Went, native_image,
    parse_manifest_actions,
};

/// What a game is read from.
pub struct Files {
    pub source: Arc<dyn ContentSource>,
    /// The scene it begins with.
    pub scene: String,
    pub name: Option<String>,
    #[cfg(feature = "scripting")]
    pub scripts: ScriptProject,
    /// The names of the game's own inputs.
    #[cfg(feature = "scripting")]
    pub actions: Vec<String>,
    /// The scripts as machine code of this processor.
    #[cfg(feature = "scripting")]
    pub image: Option<Vec<u8>>,
}

#[cfg(feature = "scripting")]
impl Files {
    pub fn of_pack(pack: &Pack, scene: Option<String>, wants_native: bool) -> Result<Self, Box<dyn Error>> {
        let scene = scene
            .or_else(|| pack.entry_scene())
            .or_else(|| entry_scene_from_manifest(pack))
            .ok_or("pack does not specify an entry_scene (pass --scene)")?;
        let manifest = pack.read("project.hor").ok().and_then(|bytes| String::from_utf8(bytes).ok());
        Ok(Self {
            source: pack.source().content(),
            scene,
            name: pack.name(),
            scripts: ScriptProject::scan(pack),
            actions: manifest.as_deref().map(parse_manifest_actions).unwrap_or_default(),
            image: wants_native.then(|| native_image(pack)).flatten(),
        })
    }

    /// What the scripts save goes to the user's own folder, or to the storage of the browser. Without this, as in a run
    /// that nobody plays, the game forgets it when it ends.
    pub fn keep_saves(&mut self) {
        match horizon::gameplay::save_file(&self.scripts.manifest) {
            Ok(file) => self.scripts.saves = Some(file),
            Err(error) => complain(&format!("this game can't save: {error}")),
        }
    }
}

/// A game that is read and has not begun.
pub struct Game {
    pub title: String,
    pub config: EngineConfig,
    pub assets: SceneAssets,
    #[cfg(feature = "scripting")]
    pub scripts: Option<Rc<RefCell<GameplayHost>>>,
    name: Option<String>,
    scene: Arc<SceneSpec>,
    registry: Registry,
    #[cfg(feature = "scripting")]
    pub actions: Vec<String>,
    #[cfg(any(feature = "scripting", feature = "nanite"))]
    pub is_3d: bool,
    /// Who plays a game that nobody hears.
    #[cfg(feature = "scripting")]
    pub made_up: Option<MadeUp>,
    /// Writes down what is pressed.
    #[cfg(feature = "scripting")]
    pub keeper: Option<Rc<RefCell<Keeper>>>,
    /// The entity that whoever plays begins at.
    #[cfg(feature = "scripting")]
    pub from: Option<String>,
    /// Somebody may play from outside.
    #[cfg(feature = "scripting")]
    pub pushed: Option<Rc<RefCell<Pushed>>>,
}

/// What somebody presses who plays from outside, see `driver.rs`. It comes on top of the keys.
#[cfg(feature = "scripting")]
#[derive(Default)]
pub struct Pushed {
    /// The actions that are held, how far, and whether that is new in this tick.
    pub actions: Vec<(String, f32, bool)>,
    /// How many ticks the game has made.
    pub ticks: u64,
}

#[cfg(feature = "scripting")]
impl Pushed {
    fn press(&mut self, input: &mut TickInput) {
        for (action, axis, is_new) in &mut self.actions {
            input.actions.retain(|(name, ..)| name != action);
            input.actions.push((action.clone(), *axis, *axis != 0.0, std::mem::take(is_new)));
        }
    }
}

/// Gives the input of the tick after so many others, or nothing where it leaves that to whoever plays.
#[cfg(feature = "scripting")]
pub type MadeUp = Rc<RefCell<dyn FnMut(u64) -> Option<TickInput>>>;

/// What a game that runs tells about itself.
pub struct Progress {
    /// Why the scene could not be made.
    pub result: Rc<RefCell<Result<(), String>>>,
    pub ticks: Rc<Cell<u32>>,
    /// Set by who wants the game to end. It ends with its next frame.
    pub leave: Rc<Cell<bool>>,
}

impl Game {
    pub fn read(files: Files) -> Result<Self, Box<dyn Error>> {
        let mut registry = Registry::standard();
        let mut first = EngineConfig::default();
        if let Ok(mut manifest) = files.source.open_read("project.hor") {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut manifest, &mut text)?;
            registry.set_layers(project_layers(&text));
            #[cfg(feature = "scripting")]
            {
                let module = hidl_compiler::Module { path: "project.hor", source: &text };
                // What is wrong in it is said when the scripts are compiled.
                if let Ok(manifest) = hidl_compiler::packages::parse_manifest(module) {
                    first.simulate_ahead = manifest.simulate_ahead;
                    first.soft_motion = manifest.soft_motion;
                    first.window.fullscreen = manifest.fullscreen;
                    if let Some(share) = manifest.fixed_update_budget_share() {
                        first.fixed_update_budget_share = share;
                    }
                }
            }
        }
        let store = Assets2D::new(Arc::new(ContentStore::new(files.source)));
        let Opened { title, config, assets, scene } =
            Opened::read(&store, &files.scene, files.name.as_deref(), first)?;
        // The renderer compiles its shaders while the scene loads, and those of a landscape are others.
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        if scene.uses("Landscape3D") {
            horizon::render3d::trial::landscape(true);
        }
        #[cfg(feature = "scripting")]
        let is_3d = files.scripts.is_3d;
        #[cfg(all(feature = "nanite", not(feature = "scripting")))]
        let is_3d = scene.is_3d();
        #[cfg(feature = "scripting")]
        let scripts = if files.scripts.scripts.is_empty() {
            None
        } else {
            let scope = Some(assets.clone());
            let host = match &files.image {
                Some(image) => GameplayHost::for_project_with_image(files.scripts, scope, image)?,
                None => GameplayHost::for_project(files.scripts, scope)?,
            };
            Some(Rc::new(RefCell::new(host)))
        };
        Ok(Self {
            title,
            config,
            assets,
            #[cfg(feature = "scripting")]
            scripts,
            name: files.name,
            scene,
            registry,
            #[cfg(feature = "scripting")]
            actions: files.actions,
            #[cfg(any(feature = "scripting", feature = "nanite"))]
            is_3d,
            #[cfg(feature = "scripting")]
            made_up: None,
            #[cfg(feature = "scripting")]
            keeper: None,
            #[cfg(feature = "scripting")]
            from: None,
            #[cfg(feature = "scripting")]
            pushed: None,
        })
    }

    /// The scene for the engine. `hears` whether the scripts get what the player presses, and `is_seen` whether there is a window.
    /// Without one the next scene is read at once, so that every run has the same ticks.
    pub fn begin(self, hears: bool, is_seen: bool) -> (Scene2D<Player>, Progress) {
        #[cfg(not(feature = "scripting"))]
        let _ = (hears, is_seen);
        let progress = Progress { result: Rc::new(RefCell::new(Ok(()))), ticks: Rc::new(Cell::new(0)), leave: Rc::default() };
        #[cfg(feature = "scripting")]
        let input_binder = hears.then(|| {
            let binder = InputBinder::new(self.actions);
            let mut binder = if self.is_3d { binder.in_3d() } else { binder };
            if let Some(buttons) = self.scripts.as_ref().and_then(|host| host.borrow_mut().take_buttons()) {
                binder.set_buttons(&buttons);
            }
            binder
        });
        let player = Player {
            title: self.title,
            assets: self.assets,
            scene: self.scene,
            registry: self.registry,
            #[cfg(feature = "scripting")]
            gameplay: self.scripts,
            #[cfg(feature = "scripting")]
            input_binder,
            #[cfg(feature = "scripting")]
            has_mouse: false,
            #[cfg(feature = "scripting")]
            mid_tick: false,
            #[cfg(feature = "scripting")]
            pushed: self.pushed,
            #[cfg(feature = "scripting")]
            is_seen,
            #[cfg(feature = "scripting")]
            way: Way { name: self.name, config: self.config.clone(), hears: hears && is_seen, made_up: self.made_up, keeper: self.keeper, from: self.from, ..Way::default() },
            result: progress.result.clone(),
            leave: progress.leave.clone(),
            fixed_ticks: progress.ticks.clone(),
        };
        (Scene2D::new(player, &self.config).with_render_extraction(), progress)
    }
}

/// Gets what the scripts print, and says whether it took it. Without one it goes to standard output.
#[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
pub static LISTENER: std::sync::OnceLock<fn(&str) -> bool> = std::sync::OnceLock::new();

/// What the game said, for somebody who plays from outside.
#[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
#[derive(Default)]
pub struct Heard {
    /// Whether anybody may ask for it.
    pub listens: bool,
    /// The tick that the game is in.
    tick: u64,
    /// The newest lines, each with its tick and whether it was a complaint.
    pub lines: std::collections::VecDeque<(u64, bool, String)>,
    /// Older ones that had no room any more.
    pub left_out: usize,
}

#[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
static HEARD: std::sync::Mutex<Heard> =
    std::sync::Mutex::new(Heard { listens: false, tick: 0, lines: std::collections::VecDeque::new(), left_out: 0 });

#[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
pub fn heard() -> std::sync::MutexGuard<'static, Heard> {
    HEARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
fn hear(is_complaint: bool, text: &str) {
    /// Nobody reads more than that in one answer.
    const MOST: usize = 2000;
    let mut heard = heard();
    if heard.listens {
        let tick = heard.tick;
        heard.lines.extend(text.lines().map(|line| (tick, is_complaint, line.to_owned())));
        let over = heard.lines.len().saturating_sub(MOST);
        heard.lines.drain(..over);
        heard.left_out += over;
    }
}

/// What is said from here on belongs to this tick.
#[cfg(feature = "scripting")]
fn hear_in(tick: u64) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        heard().tick = tick;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = tick;
}

/// What a script printed, as it is.
#[cfg(feature = "scripting")]
fn say(text: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    hear(false, text);
    #[cfg(not(target_arch = "wasm32"))]
    if !LISTENER.get().is_some_and(|takes| takes(text)) {
        use std::io::Write;
        print!("{text}");
        // A line that hasn't ended would wait for its end otherwise.
        if !text.is_empty() && !text.ends_with('\n') {
            _ = std::io::stdout().flush();
        }
    }
    #[cfg(target_arch = "wasm32")]
    if !text.is_empty() {
        web_sys::console::log_1(&text.trim_end().into());
    }
}

/// Something went wrong.
pub fn complain(text: &str) {
    #[cfg(all(feature = "scripting", not(target_arch = "wasm32")))]
    hear(true, text);
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("horizon-player: {text}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::error_1(&text.into());
}

/// The game itself, as a scene of the engine.
pub struct Player {
    title: String,
    assets: SceneAssets,
    scene: Arc<SceneSpec>,
    /// For a game without scripts, whose host has one of its own.
    registry: Registry,
    #[cfg(feature = "scripting")]
    gameplay: Option<Rc<RefCell<GameplayHost>>>,
    #[cfg(feature = "scripting")]
    input_binder: Option<InputBinder>,
    /// Whether the scripts have the mouse locked. It is free while one of them is stopped.
    #[cfg(feature = "scripting")]
    has_mouse: bool,
    /// Whether the scripts did the half of a tick that comes before the world's step.
    #[cfg(feature = "scripting")]
    mid_tick: bool,
    #[cfg(feature = "scripting")]
    pushed: Option<Rc<RefCell<Pushed>>>,
    /// Whether there is a window, which can hold the mouse.
    #[cfg(feature = "scripting")]
    is_seen: bool,
    #[cfg(feature = "scripting")]
    way: Way,
    result: Rc<RefCell<Result<(), String>>>,
    leave: Rc<Cell<bool>>,
    fixed_ticks: Rc<Cell<u32>>,
}

impl Player {
    fn count_tick(&self) {
        self.fixed_ticks.set(self.fixed_ticks.get().saturating_add(1));
        #[cfg(feature = "scripting")]
        if let Some(pushed) = &self.pushed {
            pushed.borrow_mut().ticks += 1;
        }
    }
}

#[cfg(feature = "scripting")]
impl Player {
    /// What the scripts printed up to there comes first. After a fault no tick ends any more that would print it.
    fn fault(&self, host: &mut GameplayHost, fault: ScriptFault) {
        hear_in(host.tick());
        say(&host.take_output());
        complain(&format!("script fault: {fault}"));
    }

    /// Goes on with the tick a debugger stopped in. Returns whether a new one may begin.
    fn go_on(&mut self, host: &mut GameplayHost, ctx: &mut Scene2DContext<'_>) -> bool {
        let went = host.go_on(ctx.world);
        if self.has_mouse && !host.is_stopped() {
            ctx.commands.grab_pointer(true);
        }
        match went {
            Ok(Went::Stopped) => self.hold(ctx),
            Ok(Went::ToWorld) => {
                self.mid_tick = true;
                self.count_tick();
            }
            Ok(Went::ToEnd) => {
                self.tick_done(host, ctx);
                return true;
            }
            Err(fault) => self.fault(host, fault),
        }
        false
    }

    /// A debugger stopped a script. The player draws on and answers it, and nothing in the game moves.
    fn hold(&self, ctx: &mut Scene2DContext<'_>) {
        ctx.commands.hold_step();
        if self.has_mouse {
            ctx.commands.grab_pointer(false);
        }
    }

    fn tick_done(&mut self, host: &mut GameplayHost, ctx: &mut Scene2DContext<'_>) {
        hear_in(host.tick());
        let printed = host.take_output();
        if !printed.is_empty() {
            say(&printed);
        }
        if host.take_quit() {
            if host.is_debugged() {
                self.way.ending = Some(Ending::Game);
                ctx.commands.request_frame();
            } else {
                ctx.commands.exit();
            }
        } else if let Some(change) = host.take_scene() {
            self.way.next = Some(Next::begin(change, &self.assets, &self.way));
            ctx.commands.request_frame();
        }
        #[cfg(feature = "nanite")]
        {
            // The scene before may have left it locked. Letting go of it first would let it show for a moment.
            let left = std::mem::take(&mut self.way.brought_mouse).then_some(false);
            if let Some(on) = host.take_mouse_capture().or(left) {
                self.has_mouse = on;
                ctx.commands.grab_pointer(on);
            }
            let look = host.pipeline3d();
            let resources = &mut ctx.world.resources;
            if resources.get::<horizon::gameplay::Pipeline3D>().copied().unwrap_or_default() != look {
                resources.insert(look);
            }
        }
        if let Some(on) = host.take_fullscreen() {
            ctx.commands.set_fullscreen(on);
        }
        if let Some(on) = host.take_simulate_ahead() {
            if self.way.config.simulate_ahead {
                ctx.commands.set_simulate_ahead(on);
            } else if on && !std::mem::replace(&mut self.way.told_ahead, true) {
                complain("simulate_ahead(true) has no effect. Add `simulate_ahead: true,` to project.hor, then restart the game");
            }
        }
        host.play_sounds(ctx.world);
        if let Some((strength, seconds)) = host.take_rumble() {
            ctx.commands.rumble(strength, seconds);
        }
        // Where it leads to another scene, that one is read behind the same cover.
        self.way.skips = self.way.hears && (host.is_skipping() || self.way.skips && self.way.next.is_some());
        if self.way.skips && self.way.next.is_none() {
            ctx.commands.run_ahead(SceneTransition::fade(SKIPPING));
        }
        if let Some(binder) = &mut self.input_binder {
            binder.listen(host.wants_button());
            if let Some(buttons) = host.take_buttons() {
                binder.set_buttons(&buttons);
            }
        }
    }
}

impl Scene2DApp for Player {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        if !self.title.is_empty() {
            ctx.commands.set_title(self.title.clone());
        }
        ctx.world.resources.insert(self.assets.clone());
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        if let Some(path) = std::env::var_os("HORIZON_STREAMING") {
            let read = || -> Result<_, Box<dyn Error>> {
                let bytes = std::fs::read(path)?;
                let biome: horizon::scene3d::streaming::Biome = serde_json::from_slice(&bytes)?;
                Ok(biome.streaming()?)
            };
            match read() {
                Ok(streaming) => { ctx.world.resources.insert(streaming); }
                Err(error) => {
                    *self.result.borrow_mut() = Err(format!("Streaming input failed: {error}"));
                    return ctx.commands.exit();
                }
            }
        }
        #[cfg(feature = "scripting")]
        if self.way.followed {
            ctx.commands.set_tick_rate(self.way.config.physics_hz);
            if let Some(host) = &self.gameplay {
                let begun = host.borrow_mut().begin_scene(Some(self.assets.clone()));
                if let Err(error) = begun {
                    let error = format!("the scripts can't go on: {error}");
                    complain(&error);
                    *self.result.borrow_mut() = Err(error);
                    return ctx.commands.exit();
                }
            }
        }
        #[cfg(feature = "scripting")]
        let host = self.gameplay.as_ref().map(|host| host.borrow());
        #[cfg(feature = "scripting")]
        let registry = host.as_ref().map_or(&self.registry, |host| host.registry());
        #[cfg(not(feature = "scripting"))]
        let registry = &self.registry;
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        let report = {
            use horizon::scene3d::streaming::authored;
            #[cfg(feature = "scripting")]
            let uses = if self.scene.is_3d() && !ctx.world.resources.contains::<horizon::scene3d::streaming::Streaming3D>() {
                horizon::gameplay::script_uses(host.as_ref().map_or(&[], |h| h.sources()), &self.scene, Some(&self.assets))
            } else {
                authored::ScriptUses::default()
            };
            #[cfg(not(feature = "scripting"))]
            let uses = authored::ScriptUses::default();
            authored::apply(ctx.world, &self.scene, registry, Some(&self.assets), &uses)
        };
        #[cfg(not(all(feature = "nanite", not(target_arch = "wasm32"))))]
        let report = self.scene.apply_with(ctx.world, registry, Some(&self.assets));
        #[cfg(feature = "nanite")]
        if self.scene.is_3d() {
            // The first scene frame can be drawn before the script host's first fixed update.
            #[cfg(feature = "scripting")]
            let problems = match &host {
                Some(host) => host.prepare_scene_looks(ctx.world),
                None => horizon::scene3d::provide_scene_looks(ctx.world, registry, &self.assets),
            };
            #[cfg(not(feature = "scripting"))]
            let problems = horizon::scene3d::provide_scene_looks(ctx.world, registry, &self.assets);
            problems.iter().for_each(|problem| complain(problem));
        }
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        if self.scene.is_3d() && self.starts_landscape(ctx.world, registry) {
            horizon::components3d::Environment3D::streamed_scene_daylight(ctx.world, &self.scene);
        }
        #[cfg(feature = "gameplay")]
        if let Some(Value::Vector(xy)) = setting(&self.scene, "gravity")
            && let [x, y] = xy.as_slice()
        {
            ctx.world
                .resources
                .get_or_default::<horizon::physics2d::PhysicsWorld2D>()
                .world
                .set_gravity(horizon::glam::Vec2::new(*x, *y));
        }
        #[cfg(all(feature = "nanite", feature = "scripting"))]
        horizon::gameplay::set_scene_gravity(ctx.world, &self.scene);
        // The rest of the scene is there, as after a `change_scene`.
        #[cfg(feature = "scripting")]
        for problem in horizon::gameplay::scene_problems(&report) {
            complain(&problem);
        }
        #[cfg(not(feature = "scripting"))]
        if !report.is_clean() {
            complain(&format!("{report:?}"));
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32) {
        if self.leave.get() {
            ctx.commands.exit();
        }
        #[cfg(feature = "scripting")]
        if let Some(binder) = &mut self.input_binder {
            binder.observe(ctx.input);
            SceneLayouts::be_deaf(ctx.world, binder.listens());
            let used = SceneLayouts::take_used(ctx.world);
            binder.leave_out(&used.keys, &used.buttons, &used.pads);
            if self.has_mouse && self.is_seen && !ctx.commands.has_pointer() {
                binder.ignore_look();
                // A browser locks the mouse only right after a click.
                if ctx.input.button(MouseButton::Left).pressed {
                    ctx.commands.grab_pointer(true);
                }
            } else if self.has_mouse && !binder.listens() && ctx.input.key(Key::Escape).pressed {
                binder.leave_out(&[Key::Escape], &[], &[]);
                ctx.commands.grab_pointer(false);
            }
            let is_held = self.has_mouse && (ctx.commands.has_pointer() || !self.is_seen);
            binder.point_in((!is_held).then_some(ctx.viewport), ctx.input);
        }
        #[cfg(feature = "scripting")]
        {
            // Whoever looks at a moment of the past sees each frame before the next one is made.
            let rests = self.gameplay.as_ref().is_some_and(|host| host.borrow().is_paused());
            ctx.commands.set_resting(rests);
            self.go_to_next_scene(ctx);
            // After a fault, or while a debugger holds a script, no tick says that it is over.
            let goes_on = self.gameplay.as_ref().is_some_and(|host| host.borrow().is_skipping());
            self.way.skips &= goes_on || self.way.next.is_some() || self.way.replaced;
            if self.way.skips {
                ctx.commands.run_ahead(SceneTransition::fade(SKIPPING));
            }
        }
    }

    #[cfg(feature = "scripting")]
    fn on_replacing(&mut self, ctx: &mut Scene2DContext<'_>) {
        self.way.gone = true;
        if let Some(host) = &self.gameplay {
            let mut host = host.borrow_mut();
            if !std::mem::take(&mut self.way.left) {
                host.leave_scene(ctx.world);
            }
            say(&host.take_output());
        }
    }

    #[cfg(feature = "scripting")]
    fn on_exit(&mut self, ctx: &mut Scene2DContext<'_>) {
        // The scene that took this one's place has the scripts by now.
        if self.way.gone {
            return;
        }
        if let Some(host) = &self.gameplay
            && let Ok(mut host) = host.try_borrow_mut()
        {
            host.end_game(ctx.world, LAST_WORDS);
            say(&host.take_output());
        }
    }

    /// With a debugger the scripts say goodbye while there still is a picture, as it may stop them there. Who asks once
    /// more doesn't want to wait for that.
    #[cfg(feature = "scripting")]
    fn close_requested(&mut self, ctx: &mut Scene2DContext<'_>) -> bool {
        let is_debugged = self.gameplay.as_ref().is_some_and(|host| {
            let host = host.borrow();
            host.is_debugged() && !host.is_stopped()
        });
        if !is_debugged || matches!(self.way.ending, Some(Ending::Game)) {
            return true;
        }
        self.way.ending = Some(Ending::Game);
        // A paused game has no ticks, and it is in one that the end goes on.
        ctx.commands.set_paused(false);
        ctx.commands.request_frame();
        false
    }

    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, _: &mut horizon::Frame) {
        if horizon::scene3d::streaming::authored::preparing(ctx.world) {
            self.update_cells(ctx);
        }
    }

    fn fixed_update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        self.update_cells(ctx);
        #[cfg(feature = "scripting")]
        if self.way.ending.is_some() {
            return self.go_on_ending(ctx);
        }
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone()
            && self.way.next.is_none()
            && !self.way.replaced
        {
            let mut host = gameplay.borrow_mut();
            if host.awaits_debugger() {
                return ctx.commands.hold_step();
            }
            if let Some(place) = self.way.from.take() {
                match horizon::gameplay::begin_from(ctx.world, &place) {
                    Ok(true) => {}
                    Ok(false) => self.way.from = Some(place),
                    Err(problem) => complain(&problem),
                }
            }
            if host.is_stopped() {
                if !self.go_on(&mut host, ctx) {
                    return;
                }
                // The tick that is over now may have been the last one of this scene or of the game.
                if self.way.ending.is_some() {
                    drop(host);
                    return self.go_on_ending(ctx);
                }
                if self.way.next.is_some() {
                    return self.count_tick();
                }
            }
            // What is pressed while the game stands still is lost, as it is with keys.
            let said = SceneLayouts::take_said(ctx.world);
            if host.is_paused() || host.fault().is_some() {
                return;
            }
            let tick = host.tick();
            let made_up = self.way.made_up.as_ref().and_then(|player| player.borrow_mut()(tick));
            let mut input = match (made_up, &mut self.input_binder) {
                (Some(input), _) => input,
                (None, Some(binder)) => binder.take_tick_input_for(ctx.input, dt),
                (None, None) => TickInput::default(),
            };
            input.said.extend(said);
            // One that is played again says how the window was.
            input.fullscreen |= self.way.made_up.is_none() && ctx.commands.is_fullscreen();
            if let Some(pushed) = &self.pushed {
                pushed.borrow_mut().press(&mut input);
            }
            if let Some(keeper) = &self.way.keeper {
                keeper.borrow_mut().note(tick, &input);
            }
            if let Err(fault) = host.begin_tick(ctx.world, &input) {
                return self.fault(&mut host, fault);
            }
            if let Err(fault) = host.fixed_tick(ctx.world, dt, &input) {
                return self.fault(&mut host, fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.mid_tick = true;
        }
        self.count_tick();
    }

    fn fixed_step_done(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone()
            && std::mem::take(&mut self.mid_tick)
        {
            let mut host = gameplay.borrow_mut();
            if let Err(fault) = host.end_tick(ctx.world, dt) {
                self.fault(&mut host, fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.tick_done(&mut host, ctx);
        }
    }
}

/// The scene that `project.hor` names as the first, if it names one.
#[cfg(feature = "scripting")]
pub fn entry_scene_from_manifest(files: &dyn ProjectFiles) -> Option<String> {
    let source = String::from_utf8(files.read("project.hor").ok()?).ok()?;
    let module = hidl_compiler::Module { path: "project.hor", source: &source };
    hidl_compiler::packages::parse_manifest(module).ok()?.entry_scene.filter(|scene| !scene.is_empty())
}

/// Gives the engine the loading screen that `project.hor` asks for.
#[cfg(feature = "scripting")]
pub fn take_loading_screen(engine: &mut horizon::GameEngine, assets: &SceneAssets) {
    use horizon::{core::Color, loading::LoadingExt};
    let Ok(source) = assets.text("project.hor") else { return };
    let module = hidl_compiler::Module { path: "project.hor", source: &source };
    // What is wrong in it was said when the scripts were compiled.
    let Ok(manifest) = hidl_compiler::packages::parse_manifest(module) else { return };
    let wanted = manifest.loading;
    if wanted.is_shown && wanted.image.is_none() && wanted.color.is_none() {
        return;
    }
    engine.loading().with_assets(assets.assets().clone()).configure_screen(|screen| {
        screen.enabled = wanted.is_shown;
        screen.image = wanted.image;
        screen.color = wanted.color.map(|[r, g, b]| Color::rgb8(r, g, b));
    });
}

/// A scene that is read and not yet in a world.
struct Opened {
    title: String,
    config: EngineConfig,
    assets: SceneAssets,
    scene: Arc<SceneSpec>,
}

impl Opened {
    /// `config` is what stays from scene to scene.
    fn read(store: &Assets2D, path: &str, name: Option<&str>, config: EngineConfig) -> Result<Self, Box<dyn Error>> {
        let assets = SceneAssets::new(store, path);
        let scene = assets.scene_spec(path)?;
        let title = clean_window_title(name, scene.name.as_str());
        let mut new = EngineConfig::new(&title, 1280, 720);
        new.window.fullscreen = config.window.fullscreen;
        let mut config = EngineConfig { window: new.window, physics_hz: new.physics_hz, clear_color: new.clear_color, ..config };
        if let Some(tick_rate) = setting(&scene, "tick_rate").and_then(Value::as_f64) {
            if !(1.0..=1000.0).contains(&tick_rate) || tick_rate.fract() != 0.0 {
                return Err("tick_rate must be an integer between 1 and 1000".into());
            }
            config.physics_hz = tick_rate as u32;
        }
        if let Some(clear) = scene.clear_color()? {
            config.clear_color = clear;
        }
        Ok(Self { title, config, assets, scene })
    }
}

/// How long the scripts have for what they do when the game ends.
#[cfg(feature = "scripting")]
const LAST_WORDS: std::time::Duration = std::time::Duration::from_secs(1);

/// How long the last picture takes to turn into the first whole one of the next scene, unless the script says how long the
/// change takes.
#[cfg(feature = "scripting")]
const DISSOLVE: f32 = 0.2;

/// Seconds in which the view goes black when somebody skips a cutscene, and comes back, taken together.
#[cfg(feature = "scripting")]
const SKIPPING: f32 = 0.4;

/// What a game takes along from scene to scene, and where it is on its way to the next.
#[cfg(feature = "scripting")]
#[derive(Default)]
struct Way {
    name: Option<String>,
    config: EngineConfig,
    /// Whether somebody was told that the project has no `simulate_ahead`.
    told_ahead: bool,
    /// Whether somebody plays. Otherwise a scene is read at once, so that every run has the same ticks.
    hears: bool,
    made_up: Option<MadeUp>,
    keeper: Option<Rc<RefCell<Keeper>>>,
    /// The entity that whoever plays begins at, until they are there.
    from: Option<String>,
    /// Whether there was a scene before this one.
    followed: bool,
    /// Whether that one had the mouse locked, and this one hasn't said yet what it wants.
    brought_mouse: bool,
    next: Option<Next>,
    /// Whether somebody skipped a cutscene, whose rest runs without being seen.
    skips: bool,
    /// Whether another scene has been given to the engine to take this one's place.
    replaced: bool,
    /// Whether that has happened.
    gone: bool,
    /// What the scripts are held in by a debugger, or may be.
    ending: Option<Ending>,
    /// Whether the scripts have left this scene already, ahead of the change.
    left: bool,
}

/// What ends while a debugger looks on. The scene stays in the picture and nothing in it moves until its scripts are done.
#[cfg(feature = "scripting")]
enum Ending {
    Scene(SceneChange, Box<Opened>),
    Game,
}

/// A scene that a script asked for. The one before stays in the picture while this one is read, without its scripts.
#[cfg(feature = "scripting")]
struct Next {
    change: SceneChange,
    coming: Coming,
}

#[cfg(feature = "scripting")]
enum Coming {
    Read(Result<Opened, String>),
    #[cfg(not(target_arch = "wasm32"))]
    Reading(std::thread::JoinHandle<Result<Opened, String>>),
}

#[cfg(feature = "scripting")]
impl Next {
    fn begin(change: SceneChange, assets: &SceneAssets, way: &Way) -> Self {
        let (store, path) = (assets.assets().clone(), change.path.clone());
        let (name, config) = (way.name.clone(), way.config.clone());
        let read = move || Opened::read(&store, &path, name.as_deref(), config).map_err(|error| error.to_string());
        #[cfg(not(target_arch = "wasm32"))]
        if way.hears {
            let read = move || {
                let opened = read()?;
                // Its pictures and sounds stay in its assets, so making the scene has no file to wait for. What only
                // the scripts know is missing here, which nobody has to hear of.
                let mut world = horizon::scene::World::new();
                opened.scene.apply_with(&mut world, &Registry::standard(), Some(&opened.assets));
                Ok(opened)
            };
            let thread = std::thread::Builder::new().name("next-scene".into()).spawn(read);
            let coming = match thread {
                Ok(thread) => Coming::Reading(thread),
                Err(error) => Coming::Read(Err(error.to_string())),
            };
            return Self { change, coming };
        }
        Self { change, coming: Coming::Read(read()) }
    }

    fn is_read(&self) -> bool {
        match &self.coming {
            Coming::Read(_) => true,
            #[cfg(not(target_arch = "wasm32"))]
            Coming::Reading(thread) => thread.is_finished(),
        }
    }

    fn take(self) -> (SceneChange, Result<Opened, String>) {
        let opened = match self.coming {
            Coming::Read(opened) => opened,
            #[cfg(not(target_arch = "wasm32"))]
            Coming::Reading(thread) => thread.join().unwrap_or_else(|_| Err("read error".into())),
        };
        (self.change, opened)
    }
}

#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
impl Player {
    /// Whether the world is a landscape in cells, whose daylight has defaults of its own.
    fn starts_landscape(&self, world: &mut horizon::scene::World, registry: &Registry) -> bool {
        use horizon::scene3d::streaming::{Streaming3D, landscape};
        if world.resources.contains::<Streaming3D>() {
            return true;
        }
        let starts = landscape::start(world, registry, &self.assets).unwrap_or_else(|error| {
            complain(&error);
            false
        });
        if let Some(warning) = landscape::take_warning(world) {
            complain(&warning);
        }
        horizon::render3d::trial::landscape(starts);
        starts
    }

    fn update_cells(&self, ctx: &mut Scene2DContext<'_>) {
        #[cfg(feature = "scripting")]
        let host = self.gameplay.as_ref().map(|host| host.borrow());
        #[cfg(feature = "scripting")]
        let registry = host.as_ref().map_or(&self.registry, |host| host.registry());
        #[cfg(not(feature = "scripting"))]
        let registry = &self.registry;
        horizon::scene3d::streaming::authored::update(ctx.world, registry, Some(&self.assets));
        #[cfg(feature = "scripting")]
        if let Some(host) = &host {
            for problem in host.prepare_scene_looks(ctx.world) {
                complain(&problem);
            }
        }
    }
}

#[cfg(feature = "scripting")]
impl Player {
    fn go_to_next_scene(&mut self, ctx: &mut Scene2DContext<'_>) {
        if self.way.next.is_none() {
            return;
        }
        let Some(next) = self.way.next.take_if(|next| next.is_read()) else {
            return ctx.commands.request_frame();
        };
        let (change, opened) = next.take();
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => return complain(&format!("{} can't be shown, the game stays where it is: {error}", change.path)),
        };
        if self.gameplay.as_ref().is_some_and(|host| host.borrow().is_debugged()) {
            self.way.ending = Some(Ending::Scene(change, Box::new(opened)));
            return ctx.commands.request_frame();
        }
        self.replace(ctx, change, opened);
    }

    /// Lets the scripts of a scene or a game do what they end with, as far as the debugger allows it. While it holds them
    /// this is asked again whenever it lets go.
    fn go_on_ending(&mut self, ctx: &mut Scene2DContext<'_>) {
        let (Some(ending), Some(host)) = (self.way.ending.take(), self.gameplay.clone()) else { return };
        let mut host = host.borrow_mut();
        let is_over = match &ending {
            Ending::Scene(..) => host.leave_scene(ctx.world),
            Ending::Game => host.end_game(ctx.world, LAST_WORDS),
        };
        say(&host.take_output());
        if !is_over {
            self.way.ending = Some(ending);
            return self.hold(ctx);
        }
        match ending {
            Ending::Scene(change, opened) => {
                self.way.left = true;
                self.replace(ctx, change, *opened);
            }
            Ending::Game => ctx.commands.exit(),
        }
    }

    fn replace(&mut self, ctx: &mut Scene2DContext<'_>, change: SceneChange, opened: Opened) {
        let transition = match change.fade {
            Some(seconds) if seconds > 0.0 && seconds.is_finite() => Some(SceneTransition::fade(seconds)),
            // The last picture stays until there is one of the new scene, which takes as long as that has to load.
            None => Some(SceneTransition::crossfade(DISSOLVE)),
            Some(_) => self.way.hears.then(|| SceneTransition::crossfade(0.0)),
        };
        let has_mouse = self.has_mouse;
        let player = Self {
            title: opened.title,
            assets: opened.assets,
            scene: opened.scene,
            registry: Registry::standard(),
            gameplay: self.gameplay.clone(),
            input_binder: self.input_binder.as_ref().map(InputBinder::anew),
            has_mouse,
            mid_tick: false,
            pushed: self.pushed.clone(),
            is_seen: self.is_seen,
            result: self.result.clone(),
            leave: self.leave.clone(),
            fixed_ticks: self.fixed_ticks.clone(),
            way: Way {
                name: self.way.name.clone(),
                config: opened.config,
                hears: self.way.hears,
                made_up: self.way.made_up.clone(),
                keeper: self.way.keeper.clone(),
                told_ahead: self.way.told_ahead,
                followed: true,
                brought_mouse: has_mouse,
                ..Way::default()
            },
        };
        let config = player.way.config.clone();
        let scene = Scene2D::new(player, &config).with_render_extraction();
        ctx.commands.replace(scene, transition);
        self.way.replaced = true;
    }
}

fn clean_window_title(project_name: Option<&str>, scene_name: &str) -> String {
    fn strip_verbatim(s: &str) -> &str {
        s.strip_prefix(r"\\?\").unwrap_or(s).trim()
    }
    if let Some(name) = project_name.map(strip_verbatim).filter(|s| !s.is_empty()) {
        return name.to_owned();
    }
    let scene = strip_verbatim(scene_name);
    if !scene.is_empty() {
        return scene.to_owned();
    }
    "Horizon Player".to_owned()
}

fn setting<'a>(scene: &'a SceneSpec, name: &str) -> Option<&'a Value> {
    scene
        .properties
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

#[cfg(all(test, feature = "nanite"))]
mod tests {
    use super::*;
    use horizon::components3d::{AssetPath, EnvironmentPresets3D, Garments3D, Material3D, Materials3D};
    use horizon::content::MemorySource;
    use horizon::core::Rect;
    use horizon::scene::World;
    use horizon::{Scene, SceneContext};

    #[test]
    fn the_player_loads_look_files_in_a_scene_without_scripts() {
        look_files_at_start(false);
    }

    #[cfg(feature = "scripting")]
    #[test]
    fn the_player_loads_look_files_before_running_scene_scripts() {
        look_files_at_start(true);
    }

    fn look_files_at_start(scripted: bool) {
        let scene = r#"scene 3d
entity Wall {
    Mesh3D mesh { asset: "models/wall.glb" },
    Material3D surface { material: "materials/Brick.material.hor" },
}
entity Figure {
    Garment3D shirt { garment: "clothes/Shirt.garment.hor" },
}
entity Cellar {
    EnvironmentVolume3D volume { preset: "environments/Cellar.environment.hor" },
}
"#;
        let source = MemorySource::from_embedded(&[
            ("project.hor", b"project { name: \"Yard\", soft_motion: false }"),
            ("scenes/Yard.scene.hor", scene.as_bytes()),
            ("materials/Brick.material.hor", b"material Brick { roughness: 0.3 }"),
            ("clothes/Shirt.garment.hor", b"let garment = { slot: \"top\", model: \"models/shirt.glb\" };"),
            ("environments/Cellar.environment.hor", b"environment Cellar { fog: { density: 0.02 } }"),
        ]).unwrap();
        #[cfg(feature = "scripting")]
        let scripts = if scripted {
            ScriptProject {
                scripts: vec![horizon::gameplay::ScriptSource::new("scripts/Probe.hor", "behaviour Probe {}")],
                is_3d: true,
                materials: vec![("Brick".to_owned(), "materials/Brick.material.hor".to_owned())],
                garments: vec![("Shirt".to_owned(), "clothes/Shirt.garment.hor".to_owned())],
                environments: vec![("Cellar".to_owned(), "environments/Cellar.environment.hor".to_owned())],
                manifest: r#"project { name: "Looks", namespace: Looks, version: 0.1.0, typing: loose }"#.to_owned(),
                ..ScriptProject::default()
            }
        } else {
            ScriptProject::default()
        };
        #[cfg(not(feature = "scripting"))]
        assert!(!scripted);
        let game = Game::read(Files {
            source: Arc::new(source),
            scene: "scenes/Yard.scene.hor".to_owned(),
            name: None,
            #[cfg(feature = "scripting")]
            scripts,
            #[cfg(feature = "scripting")]
            actions: Vec::new(),
            #[cfg(feature = "scripting")]
            image: None,
        }).unwrap();
        #[cfg(feature = "scripting")]
        {
            assert_eq!(game.scripts.is_some(), scripted);
            assert!(!game.config.soft_motion);
        }
        let (mut scene, progress) = game.begin(false, false);
        let mut world = World::new();
        scene.initialize(&mut SceneContext {
            world: &mut world, resources: &mut Default::default(), input: &Default::default(), commands: &mut Default::default(),
            viewport: Rect::new(0.0, 0.0, 1280.0, 720.0), scale_factor: 1.0, time: 0.0, runtime: 0.0,
            suspended: false, can_return: false,
        });
        assert!(progress.result.borrow().is_ok());
        assert_eq!(progress.ticks.get(), 0);
        let brick = AssetPath::new("materials/Brick.material.hor");
        assert_eq!(world.resources.get::<Materials3D>().unwrap().get(&brick).unwrap().roughness, 0.3);
        let (_, surface) = world.query::<Material3D>().find(|(_, material)| material.material == brick).unwrap();
        assert_eq!(surface.roughness, 0.3);
        let shirt = AssetPath::new("clothes/Shirt.garment.hor");
        assert_eq!(world.resources.get::<Garments3D>().unwrap().get(&shirt).unwrap().model.as_str(), "models/shirt.glb");
        let cellar = AssetPath::new("environments/Cellar.environment.hor");
        let presets = world.resources.get::<EnvironmentPresets3D>().unwrap();
        assert_eq!(presets.get(&cellar).unwrap().get("fog.density"), Some(&Value::Number(0.02)));
    }
}
