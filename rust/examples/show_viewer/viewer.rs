//! The project as an ordinary scene, drawn by the engine, with a camera that flies.

use std::collections::BTreeSet;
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
use horizon::render3d::{DebugView, Settings3D, Stats3D};
use horizon::scene::{Spatial, Transform3D};
use horizon::scene3d::{Meshes3D, Pipeline3D};
use horizon::ui::{Ui, WidgetId, controls::Label};

use crate::show::{Light, Model, Place, Show};

/// Metres a second, until the wheel changes it.
const SPEED: f32 = 2.5;
const FASTER: f32 = 4.0;
/// Radians for each count of the mouse.
const TURN: f32 = 0.0022;
const HELP: &str = "WASD: move    E, Q: up and down    Shift: faster    Right mouse button: look around    F1: clusters    L: light";
/// How long the numbers stay before new ones are shown, in seconds.
const NUMBERS: f32 = 0.25;

type Library = Arc<Mutex<CookService>>;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let project = match std::env::args_os().nth(1) {
        Some(folder) => PathBuf::from(folder),
        None => std::env::current_exe()?.with_file_name("project"),
    };
    let show = Show::read(&project, &std::env::args().nth(2).unwrap_or_else(|| "show.json".into()))?;
    let service = CookService::new(project, WorkScheduler::new(4));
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
    /// The models, and which light each belongs to.
    models: Vec<(EntityId, Option<String>)>,
    lamps: Vec<EntityId>,
    sun: Option<EntityId>,
    environment: Option<EntityId>,
    camera: Option<EntityId>,
    fly: Fly,
    /// The mouse is caught, to look around.
    looking: bool,
    /// Escape was pressed while the button is still held.
    released: bool,
    ui: Ui,
    numbers: WidgetId,
    clock: Clock,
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
        let style =
            Style { position: vec2(24.0, 22.0), anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), ..Style::default() };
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
        let first = &show.cameras[0];
        Self {
            fly: Fly::towards(first.from, first.to),
            show,
            library,
            pieces,
            cooking: vec![],
            failures: vec![],
            light: 0,
            models: vec![],
            lamps: vec![],
            sun: None,
            environment: None,
            camera: None,
            looking: false,
            released: false,
            ui,
            numbers,
            clock: Clock { since: Instant::now(), frames: 0 },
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
                    world.add(id, NaniteMesh3D { asset, cast_shadows: !model.backdrop, ..Default::default() });
                    self.models.push((id, model.light.clone()));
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
            let id = place(world, "lamp", Transform3D::at(lamp.at));
            world.add(id, OmniLight3D {
                color: lamp.color(),
                range: lamp.range,
                source_radius: lamp.radius,
                ..Default::default()
            });
            self.lamps.push(id);
        }
        let sun = place(world, "sun", Transform3D::default());
        world.add(sun, DirectionalLight3D::default());
        let environment = place(world, "environment", Transform3D::default());
        world.add(environment, WorldEnvironment3D::default());
        let camera = place(world, "camera", Transform3D::default());
        world.add(camera, Camera3D { fov: self.show.cameras[0].fov.max(55.0), ..Default::default() });
        (self.sun, self.environment, self.camera) = (Some(sun), Some(environment), Some(camera));
        self.shine(world);
    }

    /// Sets the scene's lights to the chosen hour.
    fn shine(&self, world: &mut World) {
        let light = &self.show.lights[self.light];
        for (id, belongs) in &self.models {
            if let Some(mut mesh) = world.get_mut::<NaniteMesh3D>(*id) {
                mesh.visible = belongs.as_ref().is_none_or(|name| *name == light.name);
            }
        }
        for (id, lamp) in self.lamps.iter().zip(&self.show.lamps) {
            if let Some(mut omni) = world.get_mut::<OmniLight3D>(*id) {
                omni.intensity = lamp.candela() * light.lamps;
                omni.cast_shadows = light.lamp_shadows;
            }
        }
        if let Some(id) = self.sun {
            let rotation = Fly::towards(Vec3::ZERO, light.direction()).rotation();
            turn(world, id, |transform| transform.rotation = rotation);
            if let Some(mut sun) = world.get_mut::<DirectionalLight3D>(id) {
                (sun.illuminance, sun.cast_shadows) = (light.sun_lux, light.sun_shadows);
            }
        }
        if let Some(mut environment) = self.environment.and_then(|id| world.get_mut::<WorldEnvironment3D>(id)) {
            *environment = surroundings(light);
        }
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
        for typed in ctx.input.text.chars() {
            let shot = typed.to_digit(10).and_then(|number| self.show.cameras.get((number as usize).checked_sub(1)?));
            if let Some(shot) = shot {
                self.fly = Fly { speed: self.fly.speed, ..Fly::towards(shot.from, shot.to) };
                ctx.commands.cut_3d();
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
            Some(CookState::Ready(_)) | None => false,
        });
        let mut lines = vec![];
        if !self.cooking.is_empty() {
            lines.push(format!("Preparing meshes, {} left", self.cooking.len()));
        }
        if let Some(first) = self.failures.first() {
            lines.push(format!("{} meshes are missing. {first}", self.failures.len()));
        }
        lines.push(format!("Frame {ms:.1} ms, {:.0} a second", 1e3 / ms));
        lines.push(match stats.gpu_ms.len() {
            0 => "GPU not measured".into(),
            _ => format!("GPU {:.1} ms", stats.gpu_ms.iter().map(|step| step.1).sum::<f32>()),
        });
        lines.push(format!("Clusters {}", grouped(stats.clusters_hardware + stats.clusters_software)));
        lines.push(format!("Triangles {}", grouped(stats.triangles)));
        lines.push(format!("Light: {}", self.show.lights[self.light].name));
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

fn surroundings(light: &Light) -> WorldEnvironment3D {
    let strongest = light.ambient.max_element();
    let ambient = light.ambient / strongest.max(1e-6);
    WorldEnvironment3D {
        ambient: Color::rgb(ambient.x, ambient.y, ambient.z).srgb(),
        // The file has what comes from each direction, and the component what arrives on a surface.
        ambient_intensity: strongest * std::f32::consts::PI,
        // `ambient` stands in for the light that bounces.
        gi: Gi3D::Off,
        white_temperature: light.white,
        tonemap: ToneMap3D::Agx,
        ..Default::default()
    }
}

/// 1234567 as "1,234,567".
fn grouped(number: u32) -> String {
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
        self.mouse(ctx);
        // After a long frame the camera shall not jump.
        self.fly.walk(ctx.input, dt.min(0.1));
        if let Some(id) = self.camera {
            let fly = self.fly;
            turn(ctx.world, id, |transform| (transform.position, transform.rotation) = (fly.at, fly.rotation()));
        }
        if let Some(ms) = self.clock.frame() {
            let text = ctx.resources.get::<Stats3D>().cloned().map(|stats| self.report(ms, &stats));
            if let Some(label) = self.ui.get_mut::<Label>(self.numbers) {
                label.set_text(text.unwrap_or_default());
            }
        }
        ctx.update_ui(&mut self.ui, dt);
    }

    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        let panel = Rect::new(12.0, 12.0, 300.0, 116.0);
        frame.ui_canvas.rounded_rect(panel, 8.0, Color::rgba(0.0, 0.0, 0.0, 0.55));
        frame.draw_ui(&mut self.ui);
    }
}
