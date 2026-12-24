//! What the player of the desktop and the page of a browser have in common: a game's files, its scene and scripts, and the
//! steps it takes.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;

use horizon::EngineConfig;
use horizon::assets2d::{Assets2D, Registry, SceneAssets, SceneSpec, project_layers};
use horizon::content::{ContentSource, ContentStore};
use horizon::core::Color;
use horizon::hidl::Value;
use horizon::scene2d::{Scene2D, Scene2DApp, Scene2DContext};
#[cfg(feature = "scripting")]
use horizon::gameplay::{
    GameplayHost, InputBinder, Pack, ProjectFiles, ScriptFault, ScriptProject, TickInput, Went, native_image,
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
}

/// A game that is read and has not begun.
pub struct Game {
    pub title: String,
    pub config: EngineConfig,
    pub assets: SceneAssets,
    #[cfg(feature = "scripting")]
    pub scripts: Option<Rc<RefCell<GameplayHost>>>,
    scene: Arc<SceneSpec>,
    registry: Registry,
    #[cfg(feature = "scripting")]
    actions: Vec<String>,
    #[cfg(feature = "scripting")]
    is_3d: bool,
}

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
        if let Ok(mut manifest) = files.source.open_read("project.hor") {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut manifest, &mut text)?;
            registry.set_layers(project_layers(&text));
        }
        let store = Assets2D::new(Arc::new(ContentStore::new(files.source)));
        let assets = SceneAssets::new(&store, &files.scene);
        let scene = assets.scene_spec(&files.scene)?;
        #[cfg(feature = "scripting")]
        let is_3d = files.scripts.is_3d;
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
        let title = clean_window_title(files.name.as_deref(), scene.name.as_str());
        let mut config = EngineConfig::new(&title, 1280, 720);
        if let Some(tick_rate) = setting(&scene, "tick_rate").and_then(Value::as_f64) {
            if !(1.0..=1000.0).contains(&tick_rate) || tick_rate.fract() != 0.0 {
                return Err("tick_rate must be an integer between 1 and 1000".into());
            }
            config.physics_hz = tick_rate as u32;
        }
        if let Some(clear) = setting(&scene, "clear").and_then(Value::as_f64) {
            if !(0.0..=16_777_215.0).contains(&clear) || clear.fract() != 0.0 {
                return Err("clear must be an RGB color from 0x000000 to 0xffffff".into());
            }
            let clear = clear as u32;
            config.clear_color = Color::rgb8((clear >> 16) as u8, (clear >> 8) as u8, clear as u8);
        }
        Ok(Self {
            title,
            config,
            assets,
            #[cfg(feature = "scripting")]
            scripts,
            scene,
            registry,
            #[cfg(feature = "scripting")]
            actions: files.actions,
            #[cfg(feature = "scripting")]
            is_3d,
        })
    }

    /// The scene for the engine. `hears` whether the scripts get what the player presses.
    pub fn begin(self, hears: bool) -> (Scene2D<Player>, Progress) {
        #[cfg(not(feature = "scripting"))]
        let _ = hears;
        let progress = Progress { result: Rc::new(RefCell::new(Ok(()))), ticks: Rc::new(Cell::new(0)), leave: Rc::default() };
        let player = Player {
            title: self.title,
            assets: self.assets,
            scene: self.scene,
            registry: self.registry,
            #[cfg(feature = "scripting")]
            gameplay: self.scripts,
            #[cfg(feature = "scripting")]
            input_binder: hears
                .then(|| InputBinder::new(self.actions))
                .map(|binder| if self.is_3d { binder.in_3d() } else { binder }),
            #[cfg(feature = "scripting")]
            has_mouse: false,
            #[cfg(feature = "scripting")]
            mid_tick: false,
            result: progress.result.clone(),
            leave: progress.leave.clone(),
            fixed_ticks: progress.ticks.clone(),
        };
        (Scene2D::new(player, &self.config).with_render_extraction(), progress)
    }
}

/// What a script printed, as it is.
#[cfg(feature = "scripting")]
fn say(text: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    print!("{text}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&text.trim_end().into());
}

/// Something went wrong.
pub fn complain(text: &str) {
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
    result: Rc<RefCell<Result<(), String>>>,
    leave: Rc<Cell<bool>>,
    fixed_ticks: Rc<Cell<u32>>,
}

#[cfg(feature = "scripting")]
impl Player {
    fn fault(&self, fault: ScriptFault) {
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
                self.fixed_ticks.set(self.fixed_ticks.get().saturating_add(1));
            }
            Ok(Went::ToEnd) => {
                self.tick_done(host, ctx);
                return true;
            }
            Err(fault) => self.fault(fault),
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
        let printed = host.take_output();
        if !printed.is_empty() {
            say(&printed);
        }
        if host.take_quit() {
            ctx.commands.exit();
        }
        #[cfg(feature = "nanite")]
        {
            if let Some(on) = host.take_mouse_capture() {
                self.has_mouse = on;
                ctx.commands.grab_pointer(on);
            }
            let look = host.pipeline3d();
            let resources = &mut ctx.world.resources;
            if resources.get::<horizon::gameplay::Pipeline3D>().copied().unwrap_or_default() != look {
                resources.insert(look);
            }
            let sounds = host.take_sounds();
            if !sounds.is_empty() {
                let requests = ctx.world.resources.get_or_default::<horizon::sound3d::SoundRequests3D>();
                for sound in sounds {
                    if sound.play { requests.play(sound.entity) } else { requests.stop(sound.entity) }
                }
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
        #[cfg(feature = "scripting")]
        let host = self.gameplay.as_ref().map(|host| host.borrow());
        #[cfg(feature = "scripting")]
        let registry = host.as_ref().map_or(&self.registry, |host| host.registry());
        #[cfg(not(feature = "scripting"))]
        let registry = &self.registry;
        let report = self.scene.apply_with(ctx.world, registry, Some(&self.assets));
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
        if !report.is_clean() {
            let error = format!("scene application failed: {report:?}");
            complain(&error);
            *self.result.borrow_mut() = Err(error);
            ctx.commands.exit();
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32) {
        if self.leave.get() {
            ctx.commands.exit();
        }
        #[cfg(feature = "scripting")]
        if let Some(binder) = &mut self.input_binder {
            binder.observe(ctx.input);
        }
    }

    fn fixed_update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone() {
            let mut host = gameplay.borrow_mut();
            if host.awaits_debugger() {
                return ctx.commands.hold_step();
            }
            if host.is_stopped() && !self.go_on(&mut host, ctx) {
                return;
            }
            if host.time_travel_status().paused || host.fault().is_some() {
                return;
            }
            let input = match &mut self.input_binder {
                Some(binder) => binder.take_tick_input_for(ctx.input, dt),
                None => TickInput::default(),
            };
            if let Err(fault) = host.begin_tick(ctx.world, &input) {
                return self.fault(fault);
            }
            if let Err(fault) = host.fixed_tick(ctx.world, dt, &input) {
                return self.fault(fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.mid_tick = true;
        }
        self.fixed_ticks
            .set(self.fixed_ticks.get().saturating_add(1));
    }

    fn fixed_step_done(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        #[cfg(feature = "scripting")]
        if let Some(gameplay) = self.gameplay.clone()
            && std::mem::take(&mut self.mid_tick)
        {
            let mut host = gameplay.borrow_mut();
            if let Err(fault) = host.end_tick(ctx.world, dt) {
                self.fault(fault);
            }
            if host.is_stopped() {
                return self.hold(ctx);
            }
            self.tick_done(&mut host, ctx);
        }
    }
}

/// Extracts `entry_scene: "..."` from a `project.hor` manifest if present.
#[cfg(feature = "scripting")]
pub fn entry_scene_from_manifest(files: &dyn ProjectFiles) -> Option<String> {
    let bytes = files.read("project.hor").ok()?;
    let text = String::from_utf8(bytes).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("entry_scene") else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        let value = rest.trim().trim_end_matches(',').trim();
        let unquoted = value.strip_prefix('"').and_then(|s| s.strip_suffix('"'))?;
        if !unquoted.is_empty() {
            return Some(unquoted.to_owned());
        }
    }
    None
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
