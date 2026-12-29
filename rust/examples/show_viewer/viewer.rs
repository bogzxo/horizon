//! The project as an ordinary scene, drawn by the engine, with a camera that flies.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use glam::{Affine3A, Quat, Vec2, Vec3, vec2};
use horizon::assets3d::{AssetPath, CookService, CookState, CookTicket, MeshSource};
use horizon::components3d::*;
use horizon::core::threading::WorkScheduler;
use horizon::layout::Style;
use horizon::prelude::*;
use horizon::render3d::nanite::CookOptions;
use horizon::render3d::{DebugView, Settings3D, Stats3D, trial};
use horizon::scene::{Spatial, Transform3D};
use horizon::scene3d::{Meshes3D, Pipeline3D};
use horizon::ui::{
    Ui, WidgetId,
    controls::{Label, Slider},
};

use crate::show::{Light, Model, Place, Show};
use crate::walk::{Fill, Room, Way};

/// Metres a second, until the wheel changes it.
const SPEED: f32 = 2.5;
const FASTER: f32 = 4.0;
/// Radians for each count of the mouse.
const TURN: f32 = 0.0022;
const HELP: &str = "WASD: move    E, Q: up and down    Shift: faster    Right mouse button: look around    F1: clusters    L: light    1 to 9: cameras    Space: walk";
/// How long the numbers stay before new ones are shown, in seconds.
const NUMBERS: f32 = 0.25;
/// Pictures in a row at the start of the walk in which nothing is built or loaded, before it begins. The textures
/// don't tell when they are there, and they come right after the meshes.
const WAIT: u32 = 240;

/// Pictures in a row before missing light counts as missing. Light that was kept on the disk is there sooner.
const PATIENCE: u32 = 10;
/// Milliseconds a picture between which the light probes get as much of it as they have. Slower ones give them less.
const QUICK: f32 = 25.0;
const SLOW: f32 = 33.0;
/// Cube faces of light probes a picture, at first and at most.
const FACES: [u32; 2] = [2, 24];

type Library = Arc<Mutex<CookService>>;

/// The place of the sliders, from the right edge, and how far one is below the other.
const SLIDERS: Vec2 = vec2(330.0, 46.0);

/// What the sliders stand for. Further right is always finer.
#[derive(Clone, Copy, PartialEq)]
enum Knob {
    /// Pixels, as a power of two.
    Error,
    /// Thousands of triangles. The right end is no budget.
    Budget,
    /// Metres, as a power of two. The right end is no such distance.
    Distance,
    /// One of [`trial::ALL`]. The left end is what the engine did before.
    Trial(usize),
}

impl Knob {
    fn all() -> impl Iterator<Item = Self> {
        [Self::Error, Self::Budget, Self::Distance].into_iter().chain((0..trial::ALL.len()).map(Self::Trial))
    }

    /// The ends, the step and where it stands at first.
    fn range(self) -> [f32; 4] {
        match self {
            Self::Error => [-4.0, 1.0, 0.25, 0.0],
            Self::Budget => [50.0, 1550.0, 50.0, 1550.0],
            Self::Distance => [0.0, 7.5, 0.5, 7.5],
            Self::Trial(at) => {
                let [min, max, step] = trial::ALL[at].range;
                [min, max, step, trial::ALL[at].get()]
            }
        }
    }

    fn set(self, value: f32, settings: &mut Settings3D) {
        let off = value >= self.range()[1];
        match self {
            Self::Error => settings.threshold_px = (-value).exp2(),
            Self::Budget => settings.triangle_budget = if off { 0 } else { value as u32 * 1000 },
            Self::Distance => settings.lod_distance = if off { 0.0 } else { value.exp2() },
            Self::Trial(at) => trial::ALL[at].set(value),
        }
    }

    fn text(self, settings: &Settings3D) -> String {
        match self {
            Self::Error => format!("Detail: {:.2} pixels off at most", settings.threshold_px),
            Self::Budget if settings.triangle_budget == 0 => "Triangle budget: none".into(),
            Self::Budget => format!("Triangle budget: {}", grouped(settings.triangle_budget.into())),
            Self::Distance if settings.lod_distance == 0.0 => "Coarser with distance: no".into(),
            Self::Distance => format!("Coarser from {:.1} m on", settings.lod_distance),
            Self::Trial(at) => format!("Trial {}: {}", trial::ALL[at].name, trial::ALL[at].get()),
        }
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let project = match std::env::args_os().nth(1) {
        Some(folder) => PathBuf::from(folder),
        None => std::env::current_exe()?.with_file_name("project"),
    };
    let show = Show::read(&project, &std::env::args().nth(2).unwrap_or_else(|| "show.json".into()))?;
    let service = CookService::new(project, WorkScheduler::new(0));
    let pieces = show.models.iter().map(|model| pieces(&service, model)).collect::<Result<Vec<_>, _>>()?;
    let library: Library = Arc::new(Mutex::new(service));
    let mut engine = GameEngine::new(EngineConfig::new("Horizon 3D", 1600, 900));
    engine.resources.insert(Meshes3D::shared(library.clone()));
    engine.resources.insert(Stats3D::default());
    engine.resources.insert(Pipeline3D {
        settings: Settings3D {
            geometry_heap_bytes: 512 << 20,
            // Many lamps shine to all sides, and each has six maps.
            shadow_pool: [8192, 8192],
            ..Settings3D::default()
        },
        time_steps: true,
        ..Default::default()
    });
    engine.run(Viewer::new(show, pieces, library))?;
    Ok(())
}

struct Viewer {
    show: Show,
    library: Library,
    /// For each model.
    pieces: Vec<Vec<Piece>>,
    /// The meshes that aren't ready yet, only to tell how far they are.
    cooking: Vec<(AssetPath, CookTicket)>,
    failures: Vec<String>,
    light: usize,
    /// The models, which light each belongs to, and its mesh.
    models: Vec<(EntityId, Option<String>, AssetPath)>,
    /// The triangles of the meshes that are ready.
    triangles: BTreeMap<AssetPath, u64>,
    /// Pictures in a row in which something was missing for the light of the probes.
    unlit: u32,
    /// Cube faces that were drawn for them since then.
    faces: u32,
    lamps: Vec<EntityId>,
    sun: Option<EntityId>,
    environment: Option<EntityId>,
    camera: Option<EntityId>,
    fly: Fly,
    /// Degrees from the bottom of the picture to its top, and what is added to the light's EV. Each camera of the
    /// show has its own.
    lens: (f32, f32),
    /// The mouse is caught, to look around.
    looking: bool,
    /// Escape was pressed while the button is still held.
    released: bool,
    ui: Ui,
    numbers: WidgetId,
    /// The label and the slider of each.
    knobs: Vec<(Knob, WidgetId, WidgetId)>,
    /// Where the sliders of [`trial::ALL`] stood in the last frame.
    trials: Vec<f32>,
    clock: Clock,
    walk: Option<Going>,
    /// What the last walk took.
    walked: Vec<String>,
    /// Of the panel.
    lines: usize,
}

/// On the walk.
struct Going {
    way: Way,
    steps: u32,
    /// Pictures since it began. It waits while this is 0.
    step: u32,
    /// Pictures in a row in which nothing was built or loaded, and the pages in memory then.
    quiet: (u32, u32),
    last: Instant,
    /// Milliseconds of each picture.
    times: Vec<f32>,
    triangles: u32,
}

impl Going {
    /// Lines for the panel.
    fn sum(mut self) -> Vec<String> {
        if self.times.is_empty() {
            return vec![];
        }
        let count = self.times.len();
        let mean = self.times.iter().sum::<f32>() / count as f32;
        self.times.sort_by(f32::total_cmp);
        let at = |share: f32| self.times[((count - 1) as f32 * share) as usize];
        vec![
            format!("Walk: {count} pictures, {mean:.1} ms in the mean"),
            format!("  {:.1} the middle, {:.1} for 95 of 100, {:.1} the slowest", at(0.5), at(0.95), at(1.0)),
            format!("  at most {} triangles", grouped(self.triangles.into())),
        ]
    }
}

/// A mesh at its place in a model.
struct Piece {
    asset: AssetPath,
    place: Affine3A,
}

/// The whole model, or all it is put together from.
fn pieces(service: &CookService, model: &Model) -> Result<Vec<Piece>, String> {
    let file = AssetPath::new(&model.file);
    if !model.parts {
        return Ok(vec![Piece { asset: file, place: Affine3A::IDENTITY }]);
    }
    let outline = service.outline(&file).map_err(|why| format!("{}: {why}", model.file))?;
    let (mut places, mut pieces) = (Vec::<Affine3A>::new(), vec![]);
    for node in &outline.nodes {
        let place = node.parent.map_or(Affine3A::IDENTITY, |parent| places[parent]) * node.transform;
        places.push(place);
        if let Some(mesh) = node.mesh {
            pieces.push(Piece { asset: file.with_part(&outline.parts[mesh]), place });
        }
    }
    Ok(pieces)
}

/// Where the camera is and looks.
#[derive(Clone, Copy)]
struct Fly {
    at: Vec3,
    /// To the left, and up, in radians.
    turn: Vec2,
    /// Metres a second.
    speed: f32,
}

impl Fly {
    fn towards(from: Vec3, to: Vec3) -> Self {
        let d = to - from;
        Self { at: from, turn: vec2((-d.x).atan2(-d.z), d.y.atan2(d.x.hypot(d.z))), speed: SPEED }
    }

    fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.turn.x) * Quat::from_rotation_x(self.turn.y)
    }

    fn look(&mut self, motion: Vec2) {
        self.turn -= motion * TURN;
        self.turn.x = self.turn.x.rem_euclid(std::f32::consts::TAU);
        self.turn.y = self.turn.y.clamp(-1.55, 1.55);
    }

    fn walk(&mut self, input: &InputState, dt: f32) {
        let way = Vec3::new(input.axis(Key::A, Key::D), 0.0, input.axis(Key::W, Key::S));
        let way = self.rotation() * way + Vec3::Y * input.axis(Key::Q, Key::E);
        let speed = if input.modifiers.shift { self.speed * FASTER } else { self.speed };
        self.at += way.normalize_or_zero() * speed * dt;
    }
}

/// Counts frames, and says every now and then how long they took.
struct Clock {
    since: Instant,
    frames: u32,
}

impl Clock {
    /// Milliseconds a frame, when it is time for a new number.
    fn frame(&mut self) -> Option<f32> {
        self.frames += 1;
        let passed = self.since.elapsed().as_secs_f32();
        (passed >= NUMBERS).then(|| {
            let ms = passed * 1e3 / self.frames as f32;
            *self = Self { since: Instant::now(), frames: 0 };
            ms
        })
    }
}

fn place(world: &mut World, name: &str, transform: Transform3D) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(transform));
    id
}

impl Viewer {
    fn new(show: Show, pieces: Vec<Vec<Piece>>, library: Library) -> Self {
        let mut ui = Ui::new();
        let mut label = Label::new("");
        (label.size, label.color) = (14.0, Some(Color::WHITE));
        let numbers = ui.add(label);
        let style = Style {
            position: vec2(24.0, 22.0),
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Style::default()
        };
        ui.set_style(numbers, style);
        let mut label = Label::new(HELP);
        (label.size, label.color) = (13.0, Some(Color::rgba(1.0, 1.0, 1.0, 0.8)));
        let help = ui.add(label);
        let style = Style {
            position: vec2(24.0, -16.0),
            anchor: Origin::BottomLeft,
            pivot: Some(Origin::BottomLeft),
            ..Style::default()
        };
        ui.set_style(help, style);
        let mut row = 0.0;
        let knobs = Knob::all().map(|knob| {
            let at = |down: f32, size: Vec2| Style {
                position: vec2(-SLIDERS.x + 12.0, 22.0 + SLIDERS.y * row + down),
                anchor: Origin::TopRight,
                pivot: Some(Origin::TopLeft),
                size,
                ..Style::default()
            };
            let mut label = Label::new("");
            (label.size, label.color) = (14.0, Some(Color::WHITE));
            let label = ui.add(label);
            ui.set_style(label, at(0.0, Vec2::ZERO));
            let [min, max, step, value] = knob.range();
            let mut slider = Slider::new(min, max, value);
            slider.step = step;
            let slider = ui.add(slider);
            ui.set_style(slider, at(20.0, vec2(SLIDERS.x - 36.0, 18.0)));
            row += 1.0;
            (knob, label, slider)
        });
        let knobs = knobs.collect();
        let first = &show.cameras[0];
        Self {
            fly: Fly::towards(first.from, first.to),
            lens: (first.fov.max(55.0), first.ev),
            show,
            library,
            pieces,
            cooking: vec![],
            failures: vec![],
            light: 0,
            models: vec![],
            triangles: BTreeMap::new(),
            lamps: vec![],
            sun: None,
            environment: None,
            camera: None,
            looking: false,
            released: false,
            ui,
            numbers,
            knobs,
            trials: trial::ALL.iter().map(|switch| switch.get()).collect(),
            clock: Clock { since: Instant::now(), frames: 0 },
            walk: None,
            walked: vec![],
            unlit: PATIENCE + 1,
            faces: 0,
            lines: 0,
        }
    }

    fn build(&mut self, world: &mut World) {
        for (model, pieces) in self.show.models.iter().zip(&self.pieces) {
            for at in if model.places.is_empty() { &[Place::ORIGIN][..] } else { &model.places } {
                let whole = Affine3A::from_scale_rotation_translation(Vec3::splat(at.scale), at.rotation(), at.at);
                for piece in pieces {
                    let (scale, rotation, position) = (whole * piece.place).to_scale_rotation_translation();
                    let id = place(world, piece.asset.as_str(), Transform3D { position, rotation, scale });
                    let asset = piece.asset.clone();
                    self.models.push((id, model.light.clone(), asset.clone()));
                    world.add(
                        id,
                        Mesh3D {
                            asset,
                            cast_shadows: if model.backdrop { CastShadows3D::Off } else { CastShadows3D::On },
                            ..Default::default()
                        },
                    );
                }
            }
        }
        let assets: BTreeSet<_> = self.pieces.iter().flatten().map(|piece| piece.asset.as_str()).collect();
        let mut library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        for asset in assets.into_iter().map(AssetPath::new) {
            // The same request as the engine's own, so nothing is cooked twice.
            let ticket = library.request(MeshSource::File(asset.clone()), CookOptions::default());
            self.cooking.push((asset, ticket));
        }
        drop(library);
        for lamp in &self.show.lamps {
            let rotation = lamp.towards.map_or(Quat::IDENTITY, |towards| Fly::towards(Vec3::ZERO, towards).rotation());
            let id = place(world, "lamp", Transform3D { rotation, ..Transform3D::at(lamp.at) });
            let (color, range, source_radius) = (lamp.color(), lamp.range, lamp.radius);
            if lamp.towards.is_some() {
                let (inner_angle, outer_angle) = (lamp.angle * 0.6, lamp.angle);
                world.add(
                    id,
                    SpotLight3D { color, range, source_radius, inner_angle, outer_angle, ..Default::default() },
                );
            } else {
                world.add(id, OmniLight3D { color, range, source_radius, ..Default::default() });
            }
            self.lamps.push(id);
        }
        let sun = place(world, "sun", Transform3D::default());
        world.add(sun, DirectionalLight3D::default());
        let environment = place(world, "environment", Transform3D::default());
        world.add(environment, Environment3D::default());
        let camera = place(world, "camera", Transform3D::default());
        world.add(camera, Camera3D { fov: self.lens.0, ..Default::default() });
        (self.sun, self.environment, self.camera) = (Some(sun), Some(environment), Some(camera));
        if let Some(volume) = self.show.room.as_ref().and_then(Room::light_probes) {
            let id = place(world, "light probes", Transform3D::at(volume.position));
            let (size, spacing, blend) = (volume.half_extent * 2.0, volume.spacing, volume.blend);
            world.add(id, LightProbeVolume3D { size, spacing, blend, priority: volume.priority });
        }
        for volume in &self.show.light_probes {
            let id = place(world, "light probes", Transform3D { rotation: volume.rotation(), ..Transform3D::at(volume.at) });
            world.add(id, volume.component());
        }
        for mirrored in &self.show.boxes {
            let at = Transform3D { rotation: mirrored.rotation(), ..Transform3D::at(mirrored.at) };
            let id = place(world, "reflections", at);
            world.add(id, mirrored.component());
        }
        self.shine(world);
    }

    /// Sets the scene's lights to the chosen hour.
    fn shine(&self, world: &mut World) {
        let light = &self.show.lights[self.light];
        for (id, belongs, _) in &self.models {
            if let Some(mut mesh) = world.get_mut::<Mesh3D>(*id) {
                mesh.visible = belongs.as_ref().is_none_or(|name| *name == light.name);
            }
        }
        for (id, lamp) in self.lamps.iter().zip(&self.show.lamps) {
            let there = lamp.light.as_ref().is_none_or(|name| *name == light.name) && light.lamps > 0.0;
            world.set_entity_enabled(*id, there);
            let (intensity, shadows) = (lamp.candela() * light.lamps, light.lamp_shadows && lamp.shadows);
            if let Some(omni) = world.get_mut::<OmniLight3D>(*id) {
                (omni.intensity, omni.cast_shadows) = (intensity, shadows);
            }
            if let Some(spot) = world.get_mut::<SpotLight3D>(*id) {
                (spot.intensity, spot.cast_shadows) = (intensity, shadows);
            }
        }
        if let Some(id) = self.sun {
            let rotation = Fly::towards(Vec3::ZERO, light.direction()).rotation();
            turn(world, id, |transform| transform.rotation = rotation);
            if let Some(mut sun) = world.get_mut::<DirectionalLight3D>(id) {
                (sun.illuminance, sun.cast_shadows) = (light.sun_lux, light.sun_shadows);
            }
        }
        self.surround(world);
    }

    /// The light from everywhere, for the place of the eye.
    fn surround(&self, world: &mut World) {
        let light = &self.show.lights[self.light];
        let wanted = light.fill(self.show.room.as_ref(), self.fly.at);
        let ev = if self.walk.is_some() { 0.0 } else { self.lens.1 };
        let probes = self.show.has_probes();
        // Until they are drawn the sky lights the room as if it had no roof, and the EV of the room would show only white.
        let ev = if probes && self.unlit > PATIENCE { f32::NAN } else { wanted.ev + ev };
        let wanted = surroundings(light, Fill { ev, ..wanted }, probes);
        if let Some(environment) = self.environment.and_then(|id| world.get_mut::<Environment3D>(id))
            && *environment != wanted
        {
            *environment = wanted;
        }
    }

    /// Starts the show's walk, or ends it. Each picture is one step, however long it takes.
    fn start_walk(&mut self, ctx: &mut SceneContext<'_>) {
        let walk = self.show.walk.as_ref().filter(|_| self.walk.is_none());
        self.walk = walk.map(|walk| Going {
            way: walk.way(),
            steps: walk.steps,
            step: 0,
            quiet: (0, 0),
            last: Instant::now(),
            times: Vec::with_capacity(walk.steps as usize + 1),
            triangles: 0,
        });
        // The time of each step makes frames slower.
        if let Some(pipeline) = ctx.resources.get_mut::<Pipeline3D>() {
            pipeline.time_steps = self.walk.is_none();
        }
        ctx.commands.cut_3d();
    }

    fn go(&mut self, ctx: &mut SceneContext<'_>) {
        let Some(walk) = &mut self.walk else { return };
        let stats = ctx.resources.get::<Stats3D>().cloned().unwrap_or_default();
        if walk.step == 0 {
            // A time counts only when nothing else is going on.
            let made = self.cooking.is_empty() && stats.light_probes_left == 0;
            let quiet = made && stats.pages_missing == 0 && stats.pages_resident == walk.quiet.1;
            walk.quiet = (if quiet { walk.quiet.0 + 1 } else { 0 }, stats.pages_resident);
        } else {
            walk.times.push(walk.last.elapsed().as_secs_f32() * 1e3);
            walk.triangles = walk.triangles.max(stats.triangles);
        }
        let step = walk.step;
        walk.step += u32::from(walk.quiet.0 >= WAIT);
        walk.last = Instant::now();
        let eye = (step <= walk.steps).then(|| walk.way.eye(step as f32 / walk.steps.max(1) as f32)).flatten();
        if let Some(eye) = eye {
            self.fly = Fly { speed: self.fly.speed, ..Fly::towards(eye.at, eye.to) };
        } else if let Some(walk) = self.walk.take() {
            self.walked = walk.sum();
            println!("Light: {}\n{}", self.show.lights[self.light].name, self.walked.join("\n"));
            if let Some(pipeline) = ctx.resources.get_mut::<Pipeline3D>() {
                pipeline.time_steps = true;
            }
        }
    }

    /// Triangles of everything that is there in this light, and whether some are still missing.
    fn whole(&self) -> (u64, bool) {
        let name = &self.show.lights[self.light].name;
        let there = self.models.iter().filter(|(_, belongs, _)| belongs.as_ref().is_none_or(|only| only == name));
        let known = there.map(|(.., asset)| self.triangles.get(asset));
        known.fold((0, false), |(sum, missing), count| (sum + count.unwrap_or(&0), missing || count.is_none()))
    }

    fn keys(&mut self, ctx: &mut SceneContext<'_>) {
        if ctx.input.pressed(Key::F1)
            && let Some(pipeline) = ctx.resources.get_mut::<Pipeline3D>()
        {
            let clusters = pipeline.debug == DebugView::Clusters;
            pipeline.debug = if clusters { DebugView::Lit } else { DebugView::Clusters };
        }
        if ctx.input.pressed(Key::L) {
            self.light = (self.light + 1) % self.show.lights.len();
            self.shine(ctx.world);
        }
        if ctx.input.pressed(Key::Space) {
            self.start_walk(ctx);
        }
        for typed in ctx.input.text.chars() {
            let shot = typed.to_digit(10).and_then(|number| self.show.cameras.get((number as usize).checked_sub(1)?));
            if let Some(shot) = shot {
                self.walk = None;
                self.fly = Fly { speed: self.fly.speed, ..Fly::towards(shot.from, shot.to) };
                self.lens = (shot.fov, shot.ev);
                ctx.commands.cut_3d();
            }
        }
    }

    /// Takes what the sliders say into the settings of the next frame.
    fn turn_knobs(&mut self, ctx: &mut SceneContext<'_>) {
        let Some(pipeline) = ctx.resources.get_mut::<Pipeline3D>() else { return };
        for &(knob, label, slider) in &self.knobs {
            if let Some(slider) = self.ui.get_mut::<Slider>(slider) {
                match knob {
                    // A file or a variable can set it as well, and then the slider follows.
                    Knob::Trial(at) if slider.value == self.trials[at] => slider.value = trial::ALL[at].get(),
                    _ => knob.set(slider.value, &mut pipeline.settings),
                }
                if let Knob::Trial(at) = knob {
                    self.trials[at] = slider.value;
                }
            }
            let text = knob.text(&pipeline.settings);
            if let Some(label) = self.ui.get_mut::<Label>(label) {
                label.set_text(text);
            }
        }
    }

    fn mouse(&mut self, ctx: &mut SceneContext<'_>) {
        let held = ctx.input.button(MouseButton::Right).down && ctx.input.focused;
        self.released = held && (self.released || ctx.input.pressed(Key::Escape));
        let looking = held && !self.released;
        if looking != self.looking {
            self.looking = looking;
            ctx.commands.grab_pointer(looking);
        } else if looking {
            self.fly.look(ctx.input.relative_motion);
            self.fly.speed = (self.fly.speed * 1.2f32.powf(ctx.input.scroll.y)).clamp(0.2, 50.0);
        }
    }

    /// What the models still wait for, or what the last frames took.
    fn report(&mut self, ms: f32, stats: &Stats3D) -> String {
        let library = self.library.lock().unwrap_or_else(PoisonError::into_inner);
        self.cooking.retain(|(asset, ticket)| match library.state(*ticket) {
            Some(CookState::Waiting | CookState::Cooking { .. }) => true,
            Some(CookState::Failed(why)) => {
                let failure = format!("{}: {why}", asset.as_str());
                eprintln!("{failure}");
                self.failures.push(failure);
                false
            }
            Some(CookState::Ready(cooked)) => {
                self.triangles.insert(asset.clone(), cooked.mesh.header().source_triangles);
                false
            }
            None => false,
        });
        let mut lines = vec![];
        if !self.cooking.is_empty() {
            let all = self.models.iter().map(|(.., asset)| asset).collect::<BTreeSet<_>>().len();
            lines.push(format!("Meshes still being built {} of {all}", self.cooking.len()));
        }
        if let Some(first) = self.failures.first() {
            lines.push(format!("{} meshes are missing. {first}", self.failures.len()));
        }
        if stats.pages_missing > 0 {
            lines.push(format!("Pages still being loaded {}", stats.pages_missing));
        }
        if stats.light_probes_left > 0 {
            // Each is drawn a few times, and the number of those that are left only falls in the last round.
            let faces = grouped(self.faces.into());
            lines.push(format!("Light probes still being drawn, {faces} pictures so far"));
        }
        lines.push(format!("Frame {ms:.1} ms, {:.0} a second", 1e3 / ms));
        // Metal has no timestamps inside of a pass, and all its steps say 0.
        let gpu: f32 = stats.gpu_ms.iter().map(|step| step.1).sum();
        lines.push(if gpu > 0.0 { format!("GPU {gpu:.1} ms") } else { "GPU not measured".into() });
        drop(library);
        let (whole, missing) = self.whole();
        lines.push(format!("Triangles in the scene {}{}", grouped(whole), if missing { " so far" } else { "" }));
        lines.push(format!("Triangles drawn {}", grouped(stats.triangles.into())));
        lines.push(format!("Pixel error drawn {:.2}", stats.error_px));
        lines.push(format!("Clusters {}", grouped((stats.clusters_hardware + stats.clusters_software).into())));
        lines.push(format!("Light: {}", self.show.lights[self.light].name));
        if let Some(walk) = &self.walk {
            lines.push(match walk.step.checked_sub(1) {
                None => "The walk begins when everything is built and loaded".into(),
                Some(step) => format!("Walk, step {step} of {}", walk.steps),
            });
        } else {
            lines.extend(self.walked.iter().cloned());
        }
        self.lines = lines.len();
        lines.join("\n")
    }
}

fn turn(world: &mut World, id: EntityId, change: impl FnOnce(&mut Transform3D)) {
    if let Some(mut entity) = world.entity_mut(id)
        && let Some(transform) = entity.transform3d_mut()
    {
        change(transform);
    }
}

fn surroundings(light: &Light, mut fill: Fill, probes: bool) -> Environment3D {
    if probes {
        // They know what the walls send back and how much of the sky reaches each place. All of them would be drawn again
        // if this changed with the place of the eye, so only the EV does.
        (fill.ambient, fill.sky) = (Vec3::ZERO, 1.0);
    }
    let strongest = fill.ambient.max_element();
    let ambient = fill.ambient / strongest.max(1e-6);
    Environment3D {
        gi: EnvironmentGi3D {
            mode: match probes {
                true => Gi3D::Probes,
                false if fill.sky > 0.0 => Gi3D::Sky,
                false => Gi3D::Off,
            },
            intensity: fill.sky,
            // Without probes it stands in for the light that bounces.
            ambient_color: Color::rgb(ambient.x, ambient.y, ambient.z).srgb(),
            // The file has what comes from each direction, and the component what arrives on a surface.
            ambient_intensity: strongest * std::f32::consts::PI,
        },
        fog: EnvironmentFog3D { density: light.fog[0], height: light.fog[1], falloff: light.fog[2], anisotropy: 0.6, ..Default::default() },
        grading: EnvironmentGrading3D { white_temperature: light.white, tonemap: ToneMap3D::Agx, ..Default::default() },
        exposure: EnvironmentExposure3D {
            mode: if fill.ev.is_nan() { Exposure3D::Auto } else { Exposure3D::Manual },
            // The file counts with 1 / (1.2 * 2^EV), and the engine makes 0.125 * 2^EV cd/m² middle grey.
            ev100: if fill.ev.is_nan() { 15.0 } else { fill.ev + (1.2f32 * 0.18 / 0.125).log2() },
            ..Default::default()
        },
        bloom: EnvironmentBloom3D { intensity: 0.05, ..Default::default() },
        ..Default::default()
    }
}

/// 1234567 as "1,234,567".
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

impl Scene for Viewer {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        self.build(ctx.world);
    }

    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        self.keys(ctx);
        if self.walk.is_some() {
            self.go(ctx);
        } else {
            self.mouse(ctx);
            // After a long frame the camera shall not jump.
            self.fly.walk(ctx.input, dt.min(0.1));
        }
        let (all, left, missing) = ctx.resources.get::<Stats3D>().map_or((0, 0, 0), |stats| {
            self.faces += stats.light_probe_faces;
            (stats.light_probes, stats.light_probes_left, stats.pages_missing)
        });
        // At the start all of it has to be there. Later pages come and go with every step.
        let starting = self.unlit > PATIENCE && (all == 0 || missing > 0 || !self.cooking.is_empty());
        (self.unlit, self.faces) =
            if starting || left > 0 { (self.unlit.saturating_add(1), self.faces) } else { (0, 0) };
        self.surround(ctx.world);
        if let Some(id) = self.camera {
            let fly = self.fly;
            turn(ctx.world, id, |transform| (transform.position, transform.rotation) = (fly.at, fly.rotation()));
            // The walk has its own, so that it draws what `show3d` draws.
            let walk = self.show.walk.as_ref().filter(|_| self.walk.is_some());
            let fov = walk.map_or(self.lens.0, |walk| walk.fov);
            if let Some(camera) = ctx.world.get_mut::<Camera3D>(id) {
                camera.fov = fov;
            }
        }
        if let Some(ms) = self.clock.frame() {
            if let Some(pipeline) = ctx.resources.get_mut::<Pipeline3D>() {
                let faces = &mut pipeline.settings.light_probe_faces;
                *faces = match ms {
                    _ if left == 0 => FACES[0],
                    SLOW.. => (*faces / 2).max(1),
                    ..QUICK => (*faces + 1).min(FACES[1]),
                    _ => *faces,
                };
            }
            let text = ctx.resources.get::<Stats3D>().cloned().map(|stats| self.report(ms, &stats));
            if let Some(label) = self.ui.get_mut::<Label>(self.numbers) {
                label.set_text(text.unwrap_or_default());
            }
        }
        ctx.update_ui(&mut self.ui, dt);
        self.turn_knobs(ctx);
    }

    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        let panel = Rect::new(12.0, 12.0, 400.0, 20.0 + 19.0 * self.lines.max(4) as f32);
        frame.ui_canvas.rounded_rect(panel, 8.0, Color::rgba(0.0, 0.0, 0.0, 0.55));
        let sliders = Rect::new(ctx.viewport.right() - SLIDERS.x, 12.0, SLIDERS.x - 12.0, 18.0 + SLIDERS.y * self.knobs.len() as f32);
        frame.ui_canvas.rounded_rect(sliders, 8.0, Color::rgba(0.0, 0.0, 0.0, 0.55));
        frame.draw_ui(&mut self.ui);
    }
}
