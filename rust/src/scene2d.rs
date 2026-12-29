use std::path::PathBuf;
use std::time::Duration;

use glam::{Affine2, Vec2};
use horizon_camera::{ActiveCamera2D, Camera2D, CameraFade2D, Letterbox};
use horizon_core::{Color, Rect};
use horizon_scene::{ComponentId, EntityId, HeldFrame, World};
#[cfg(feature = "effects")]
use horizon_scene::Holders;

use crate::{EngineConfig, Frame, Scene, SceneCommands, SceneContext};

#[cfg(feature = "assets")]
mod canvas_layers;
mod pick;
mod render_world;
pub use render_world::RenderWorld;
pub use pick::{Pick, Pick2D, Projection};

/// Hooks for 2D app logic owned by a [`Scene2D`] facade.
pub trait Scene2DApp: 'static {
    fn init(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    fn fixed_update(&mut self, _ctx: &mut Scene2DContext<'_>, _dt: f32) {}
    fn update(&mut self, _ctx: &mut Scene2DContext<'_>, _dt: f32) {}
    /// After each fixed step: the world has stepped and its transforms are captured.
    fn fixed_step_done(&mut self, _ctx: &mut Scene2DContext<'_>, _dt: f32) {}
    /// Draw world content. Called inside the camera transform, before the scene's
    /// entities unless [`Scene2DContext::draw_world`] is called to place them.
    fn render_world(&mut self, _ctx: &mut Scene2DContext<'_>, _frame: &mut Frame) {}
    /// Draw screen-space/UI overlay content after world rendering. Draws into the
    /// frame's overlay, which the pipeline layers over the lit and post-processed world.
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        frame.draw_ui(&mut ctx.ui);
    }
    fn on_shown(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    fn on_hidden(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    fn on_exit(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    /// Another scene takes this one's place next, see [`Scene::on_replacing`].
    fn on_replacing(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    /// The window asked to close. Return false, or call `commands.veto_close()`, to refuse.
    fn close_requested(&mut self, _ctx: &mut Scene2DContext<'_>) -> bool {
        true
    }
    /// Files are held over the window, `None` once they are gone.
    fn file_hovered(&mut self, _ctx: &mut Scene2DContext<'_>, _path: Option<PathBuf>) {}
    fn file_dropped(&mut self, _ctx: &mut Scene2DContext<'_>, _path: PathBuf) {}
    /// A file dropped where there are no paths, the contents read by the host.
    fn file_dropped_data(&mut self, _ctx: &mut Scene2DContext<'_>, _name: String, _data: Vec<u8>) {}
}

/// Mutable runtime context passed to [`Scene2DApp`] hooks.
pub struct Scene2DContext<'a> {
    pub world: &'a mut World,
    pub camera: &'a mut Camera2D,
    pub ui: &'a mut horizon_ui::Ui,
    pub input: &'a crate::input::InputState,
    pub commands: &'a mut SceneCommands,
    pub viewport: Rect,
    pub scale_factor: f32,
    pub time: f64,
    pub runtime: f64,
    pub dt: f32,
    pub fixed_dt: f32,
    pub interpolation: f32,
    pub paused: bool,
    pub visible: bool,
    world_drawn: bool,
    /// Camera transform already pushed on `frame.canvas` during `Scene2D::draw`'s world pass.
    drawn_camera: Option<Affine2>,
}

impl Scene2DContext<'_> {
    pub fn request_redraw(&mut self) {
        self.commands.request_redraw();
    }
    pub fn request_redraw_after(&mut self, delay: Duration) {
        self.commands.request_redraw_after(delay);
    }
    pub fn update_ui(&mut self, dt: f32) {
        self.ui.set_scales(self.scale_factor, self.scale_factor);
        self.ui.update(self.input, self.viewport, dt);
        self.commands.ui_smooth |= self.ui.take_smooth_requested();
        if self.ui.needs_redraw() {
            self.commands.request_redraw();
        }
        if let Some(after) = self.ui.redraw_after_seconds() {
            self.commands
                .request_redraw_after(Duration::from_secs_f32(after.max(0.0)));
        }
        if let Some(text) = self.ui.clipboard_text() {
            self.commands.copy_text(text.to_owned());
        }
        self.commands
            .set_cursor(crate::keys::cursor_icon(self.ui.cursor()));
        self.commands
            .set_ui_ime(self.ui.ime_enabled(), self.ui.soft_keyboard_requested());
        if let Some(area) = self.ui.ime_area() {
            self.commands.set_ime_cursor_area(area, area);
        }
    }
    pub fn screen_to_world(&self, screen: Vec2) -> Vec2 {
        self.camera.screen_to_world(screen, self.viewport)
    }
    pub fn world_to_screen(&self, world: Vec2) -> Vec2 {
        self.camera.world_to_screen(world, self.viewport)
    }
    /// Draws the scene's entities at this point of `render_world`, using the
    /// transforms captured after the last fixed step. Entities are otherwise drawn
    /// after `render_world` returns. Draws once a frame.
    pub fn draw_world(&mut self, frame: &mut Frame) {
        if !std::mem::replace(&mut self.world_drawn, true) {
            // The sorted drawables and debug shapes of the components are flushed in
            // the canvas state the world was drawn in, the camera's.
            let alpha = self.interpolation;
            self.with_draw_camera(|world| crate::components2d::draw_world(world, frame, alpha));
        }
    }

    /// Runs `f` with the world's components able to see the camera it is drawn with.
    fn with_draw_camera<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        #[cfg(feature = "assets")]
        let prior = self.world.resources.insert(DrawCamera(*self.camera));
        let out = f(self.world);
        #[cfg(feature = "assets")]
        if let Some(camera) = prior {
            self.world.resources.insert(camera);
        } else {
            self.world.resources.remove::<DrawCamera>();
        }
        out
    }

    /// Holds the scene's world as [`draw_world`](Self::draw_world) would draw it now, to draw
    /// again after the world has moved on: see [`World::hold_frame`]. Call it after the
    /// poses of the step are captured, for instance from `render_world`. Components that
    /// keep a payload ([`Component::capture`](horizon_scene::Component::capture)) are held
    /// with the camera and interpolation of this moment. Nothing is held unless this is called.
    pub fn hold_world(&mut self) -> HeldWorld2D {
        let frame = self.with_draw_camera(|world| world.hold_frame());
        HeldWorld2D {
            frame,
            camera: *self.camera,
            interpolation: self.interpolation,
        }
    }

    /// Draws a held world into `frame` through the camera it was held with, in the
    /// viewport of now. Like `draw_world` it belongs in `render_world`, and it does not count
    /// as having drawn the live world, so the scene's entities are still drawn after
    /// `render_world` returns unless `draw_world` is called too. When called inside
    /// `render_world`, the live camera transform already pushed onto `frame.canvas` is
    /// replaced with `held.camera`'s transform rather than composed on top of it.
    pub fn draw_held_world(&mut self, held: &HeldWorld2D, frame: &mut Frame) {
        let target = held.camera.transform(self.viewport);
        let transform = match self.drawn_camera {
            Some(active) if active == target => None,
            Some(active) if active.matrix2.determinant().abs() > 1e-12 => {
                Some(active.inverse() * target)
            }
            Some(_) => None,
            None => Some(target),
        };
        let resources = &self.world.resources;
        match transform {
            Some(transform) => frame.transformed(transform, |world| {
                crate::components2d::draw_held(&held.frame, resources, world, held.interpolation);
            }),
            None => {
                crate::components2d::draw_held(&held.frame, resources, frame, held.interpolation);
            }
        }
    }
}

/// A scene's world held with the camera and interpolation it was drawn with, made by
/// [`Scene2DContext::hold_world`] and drawn by [`Scene2DContext::draw_held_world`]. It is
/// independent of the world: dropping it releases what it kept.
#[derive(Clone, Debug)]
pub struct HeldWorld2D {
    pub frame: HeldFrame,
    pub camera: Camera2D,
    pub interpolation: f32,
}

/// A reusable 2D scene facade: camera + world + UI + lifecycle hooks.
/// Fixed-step timing is owned by the engine (`Scene::fixed_update`), which also
/// captures the world's transforms after each step for interpolated drawing.
///
/// Unlike the C# `Scene2D` there is no renderer entity to own. The pipeline the
/// host presents with is the renderer, `Frame::canvas` is its world layer and
/// `Frame::ui_canvas` the UI layer over it.
pub struct Scene2D<A: Scene2DApp> {
    pub app: A,
    pub camera: Camera2D,
    pub ui: horizon_ui::Ui,
    pub clear_color: Color,
    pub paused: bool,
    /// Whether the world is drawn. The UI is drawn either way.
    pub visible: bool,
    /// Lights the world, with the camera's view as the lit area.
    #[cfg(feature = "effects")]
    pub lighting: Option<crate::lighting::Lighting2D>,
    /// Whether the scene's own `RenderPipeline2D` last said which effects the frame has.
    #[cfg(feature = "effects")]
    applies_pipeline: bool,
    /// Who has settings for the picture and who has a lamp, kept from frame to frame.
    #[cfg(feature = "effects")]
    settings: Holders<crate::components2d::PipelineSettings2D>,
    #[cfg(feature = "effects")]
    lamps: Holders<crate::components2d::SceneLight2D>,
    design_size: Option<Vec2>,
    extract_render_world: bool,
    #[cfg(feature = "assets")]
    canvas_layers: canvas_layers::CanvasLayers,
    fixed_dt: f32,
    /// The scene's camera component, as it was after the last two fixed steps, so the
    /// camera is drawn interpolated like the entities. `None` without one.
    followed: Option<Followed>,
}

/// What a `Camera2DControllerComponent` published at the last fixed steps.
#[derive(Clone, Copy)]
struct Followed {
    previous: Camera2D,
    current: Camera2D,
    /// Which component published it and how often it was snapped: a change is a cut,
    /// not a movement to draw in between.
    seen: (ComponentId, u32),
}

impl<A: Scene2DApp> Scene2D<A> {
    pub fn new(app: A, config: &EngineConfig) -> Self {
        let size = Vec2::new(config.window.size[0] as f32, config.window.size[1] as f32);
        let fixed_hz = config.physics_hz.max(1);
        Self {
            app,
            camera: Camera2D::new(size),
            ui: horizon_ui::Ui::new(),
            clear_color: config.clear_color,
            paused: false,
            visible: true,
            #[cfg(feature = "effects")]
            lighting: None,
            #[cfg(feature = "effects")]
            applies_pipeline: false,
            #[cfg(feature = "effects")]
            settings: Holders::default(),
            #[cfg(feature = "effects")]
            lamps: Holders::default(),
            design_size: None,
            extract_render_world: false,
            #[cfg(feature = "assets")]
            canvas_layers: canvas_layers::CanvasLayers::default(),
            fixed_dt: 1.0 / fixed_hz as f32,
            followed: None,
        }
    }

    pub fn with_design_size(mut self, size: Vec2) -> Self {
        self.design_size = Some(size);
        self.camera.view_size = size;
        self
    }

    /// Render entities through their immutable capture payloads. Components with no
    /// capture implementation need to opt into capture to participate in this path.
    pub fn with_render_extraction(mut self) -> Self {
        self.extract_render_world = true;
        self
    }

    pub fn with_clear_color(mut self, color: Color) -> Self {
        self.clear_color = color;
        self
    }

    #[cfg(feature = "effects")]
    pub fn with_lighting(mut self, lighting: crate::lighting::Lighting2D) -> Self {
        self.lighting = Some(lighting);
        self
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Takes the camera of the scene's active camera component (`ActiveCamera2D` in the
    /// world's resources) as the scene's camera. Without one, `self.camera` stays what the
    /// program makes it. Returns whether a component drives the camera.
    fn follow_active_camera(&mut self, world: &World) -> bool {
        match ActiveCamera2D::shown(world) {
            Some(active) => {
                self.camera = active.camera;
                true
            }
            None => {
                self.followed = None;
                false
            }
        }
    }
    /// After a fixed step: remembers the active camera, and the one before it to draw between.
    fn capture_active_camera(&mut self, world: &World) {
        if !self.follow_active_camera(world) {
            return;
        }
        let Some(active) = ActiveCamera2D::shown(world) else {
            return;
        };
        let seen = (active.source, active.snaps);
        // During a fade the view goes on from the camera before.
        let fades = world.resources.contains::<CameraFade2D>();
        let previous = match self.followed {
            Some(old) if fades || old.seen == seen => old.current,
            _ => active.camera,
        };
        self.followed = Some(Followed {
            previous,
            current: active.camera,
            seen,
        });
    }
    /// The camera to draw with: the active camera component's, between its last two
    /// fixed steps by `alpha`, or the scene's own.
    fn render_camera(&self, world: &World, alpha: f32) -> Camera2D {
        if let Some(camera) = world.resources.get::<EditorCamera2D>() {
            return camera.apply_to(self.camera);
        }
        match (&self.followed, ActiveCamera2D::shown(world)) {
            (Some(f), Some(active)) if f.seen == (active.source, active.snaps) => {
                f.current.interpolated(&f.previous, alpha)
            }
            // A newly selected or snapped camera must not interpolate from the old view.
            (_, Some(active)) => active.camera,
            _ => self.camera,
        }
    }
    fn sync_camera(&mut self, viewport: Rect) {
        if self.followed.is_some() {
            // The camera component's size is its own to set.
            return;
        }
        if let Some(size) = self.design_size {
            if self.camera.view_size != size {
                self.camera.view_size = size;
            }
        } else if !viewport.is_empty() && self.camera.view_size != viewport.size() {
            self.camera.view_size = viewport.size();
        }
    }
}

macro_rules! ctx {
    ($self:ident, $ctx:ident, $dt:expr, $interp:expr) => {
        Scene2DContext {
            world: $ctx.world,
            camera: &mut $self.camera,
            ui: &mut $self.ui,
            input: $ctx.input,
            commands: $ctx.commands,
            viewport: $ctx.viewport,
            scale_factor: $ctx.scale_factor,
            time: $ctx.time,
            runtime: $ctx.runtime,
            dt: $dt,
            fixed_dt: $self.fixed_dt,
            interpolation: $interp,
            paused: $self.paused,
            visible: $self.visible,
            world_drawn: false,
            drawn_camera: None,
        }
    };
}

/// Where an entity is in `view`, as its scene is seen now. `None` for one that is out of sight.
pub fn screen_place(world: &World, entity: EntityId, view: Rect) -> Option<Vec2> {
    #[cfg(feature = "nanite")]
    {
        use crate::components3d::{Camera3D, SeenView3D};
        let is_on = |id: &EntityId| world.get::<Camera3D>(*id).is_some_and(|camera| camera.active) && world.hierarchy_enabled(*id);
        if let Some(seen) = world.iter().map(|(id, _)| id).find(is_on).and_then(|id| SeenView3D::of(world, id, 1.0)) {
            let camera = seen.as_drawn();
            let place: glam::Vec3 = world.world_matrix(entity)?.translation.into();
            let from_eye = camera.rotation.inverse() * (place - camera.position);
            let (up, shrinks) = match camera.projection {
                crate::render3d::Projection3D::Perspective { fov } => ((fov.to_radians() * 0.5).tan(), true),
                crate::render3d::Projection3D::Orthographic { height } => (height * 0.5, false),
            };
            let far = if shrinks { -from_eye.z } else { 1.0 };
            if far <= 0.0 || up <= 0.0 {
                return None;
            }
            let at = Vec2::new(from_eye.x, -from_eye.y) / (far * up) * view.height * 0.5 + view.center();
            return view.contains(at).then_some(at);
        }
    }
    let camera = ActiveCamera2D::shown(world).map_or_else(|| Camera2D::new(view.size()), |active| active.camera);
    let at = camera.world_to_screen(world.world_position(entity)?, view);
    view.contains(at).then_some(at)
}

impl<A: Scene2DApp> Scene for Scene2D<A> {
    #[cfg(feature = "assets")]
    fn part_of_a_layout(&self, viewport: Rect, says: &str) -> Option<Rect> {
        self.canvas_layers.part(viewport, says)
    }

    #[cfg(feature = "assets")]
    fn parts_to_click(&self) -> Option<Vec<String>> {
        self.canvas_layers.parts_to_click()
    }

    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        // Components queue what they draw and the world flushes it in camera order.
        crate::components2d::enable_sorting(ctx.world);
        self.sync_camera(ctx.viewport);
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.init(&mut sctx);
        ctx.world.capture_transforms();
        self.capture_active_camera(ctx.world);
    }

    fn fixed_step_captured(&mut self, ctx: &mut SceneContext<'_>) {
        self.capture_active_camera(ctx.world);
        if !self.paused {
            let dt = self.fixed_dt;
            let mut sctx = ctx!(self, ctx, dt, 0.0);
            self.app.fixed_step_done(&mut sctx, dt);
        }
    }

    fn on_shown(&mut self, ctx: &mut SceneContext<'_>) {
        self.visible = true;
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.on_shown(&mut sctx);
    }

    fn on_replacing(&mut self, ctx: &mut SceneContext<'_>) {
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.on_replacing(&mut sctx);
    }

    // A scene suspended under another may still be drawn, see `SceneBelow`. Only the
    // hook says it is hidden, `visible` stays what the program set.
    fn on_suspended(&mut self, ctx: &mut SceneContext<'_>) {
        self.ui.cancel_capture();
        #[cfg(feature = "assets")]
        self.canvas_layers.cancel_capture();
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        sctx.visible = false;
        self.app.on_hidden(&mut sctx);
    }

    // SceneManager sends on_shown after on_resumed. Forward it only once.
    fn on_retired(&mut self, ctx: &mut SceneContext<'_>) {
        self.ui.cancel_capture();
        #[cfg(feature = "assets")]
        self.canvas_layers.cancel_capture();
        self.on_left(ctx);
    }

    fn on_left(&mut self, ctx: &mut SceneContext<'_>) {
        self.visible = false;
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.on_hidden(&mut sctx);
        self.app.on_exit(&mut sctx);
    }

    fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        if self.paused {
            return;
        }
        let mut sctx = ctx!(self, ctx, dt, 0.0);
        self.app.fixed_update(&mut sctx, dt);
    }

    fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
        self.follow_active_camera(ctx.world);
        self.sync_camera(ctx.viewport);
        #[cfg(feature = "assets")]
        self.canvas_layers.update(ctx, dt, self.paused);
        ctx.update_ui(&mut self.ui, dt);
        let mut sctx = ctx!(self, ctx, dt, 1.0);
        self.app.update(&mut sctx, dt);
    }

    fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
        // The engine cleared the frame. A scene stacked over another draws over
        // what is below it, and only the bottom one picks the clear color.
        if !ctx.can_return {
            frame.clear_color = self.clear_color;
        }
        self.sync_camera(ctx.viewport);
        let mut view = self.render_camera(ctx.world, frame.interpolation);
        let camera = view.transform(ctx.viewport);
        let extract_view = view;
        #[cfg(feature = "effects")]
        {
            use crate::components2d::{PipelineSettings2D, SceneLight2D};
            let settings = PipelineSettings2D::active_among(ctx.world, self.settings.find(ctx.world));
            let mut lighting = self.lighting.clone();
            for (id, entity) in self.lamps.find(ctx.world).filter(|(id, _)| ctx.world.hierarchy_enabled(*id)) {
                for info in entity.component_infos().filter(|info| info.enabled) {
                    if let Some(light) = ctx.world.component::<SceneLight2D>(info.id)
                        && light.0.enabled
                        && let Some(pose) = ctx.world.interpolated_transform(id, frame.interpolation)
                    {
                        let mut light = light.0;
                        light.position = pose.transform_point(light.position);
                        light.direction += pose.rotation.to_radians();
                        lighting.get_or_insert_with(Default::default).add_light(light);
                    }
                }
            }
            if let Some(settings) = settings {
                // The effects stay on the frame between draws, so what the settings of this
                // scene put there is put there again, and taken away when they are gone.
                settings.post(&mut frame.presentation.post);
                frame.switches_lighting = true;
                self.applies_pipeline = true;
                let lit = lighting.get_or_insert_with(Default::default);
                if !settings.light(lit) {
                    lighting = None;
                }
            } else if std::mem::take(&mut self.applies_pipeline) {
                frame.presentation.post.bloom = None;
                frame.presentation.post.exposure = None;
            }
            if let Some(mut lighting) = lighting {
                // The flicker of the lamps and the memory of the traced light go by it.
                if lighting.time == 0.0 {
                    lighting.time = frame.time as f32;
                }
                frame.lighting = Some((lighting, view.bounds()));
            }
        }
        let mut sctx = ctx!(self, ctx, 0.0, frame.interpolation);
        // Keep the simulation camera at the fixed-step endpoint. Render hooks see
        // the same interpolated camera as the canvas, including UI hit testing.
        if sctx.world.resources.contains::<ActiveCamera2D>()
            || sctx.world.resources.contains::<EditorCamera2D>()
        {
            sctx.camera = &mut view;
        }
        if self.visible {
            let app = &mut self.app;
            frame.transformed(camera, |world| {
                sctx.drawn_camera = Some(camera);
                app.render_world(&mut sctx, world);
                if !self.extract_render_world {
                    sctx.draw_world(world);
                }
            });
            sctx.drawn_camera = None;
            if self.extract_render_world && !sctx.world_drawn {
                let extracted = RenderWorld::extract_from(sctx.world, extract_view, frame);
                extracted.draw_into(frame);
            }
        }
        // Over the world, and below what the game writes on the screen.
        if let Some(bars) = sctx.world.resources.get::<Letterbox>() {
            let view = sctx.viewport;
            let height = bars.height(view.size(), frame.interpolation);
            if height > 0.0 {
                for y in [view.y, view.y + view.height - height] {
                    frame.fill_rect(Rect::new(view.x, y, view.width, height), Color::BLACK);
                }
            }
        }
        self.app.render_ui(&mut sctx, frame);
        #[cfg(feature = "assets")]
        self.canvas_layers.draw(frame);
    }

    fn close_requested(&mut self, ctx: &mut SceneContext<'_>) -> bool {
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.close_requested(&mut sctx)
    }

    fn file_hovered(&mut self, ctx: &mut SceneContext<'_>, path: Option<PathBuf>) {
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.file_hovered(&mut sctx, path);
    }

    fn file_dropped(&mut self, ctx: &mut SceneContext<'_>, path: PathBuf) {
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.file_dropped(&mut sctx, path);
    }

    fn file_dropped_data(&mut self, ctx: &mut SceneContext<'_>, name: String, data: Vec<u8>) {
        let mut sctx = ctx!(self, ctx, 0.0, 1.0);
        self.app.file_dropped_data(&mut sctx, name, data);
    }

    fn draws_world(&self) -> bool {
        true
    }

    fn interpolates(&self) -> bool {
        true
    }
}

#[cfg(feature = "assets")]
pub(crate) struct DrawCamera(pub Camera2D);


/// A resource of a world that an editor has changed since the last tick, or whose scripts it has. The history of the
/// scripts has the tick only as the game left it, so it keeps the tick once more before the next one begins. Then going
/// back doesn't undo the change.
#[derive(Clone, Copy, Debug, Default)]
pub struct EditedByHand;

/// Independent viewport used while a local editor has ejected from the gameplay camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorCamera2D {
    pub position: Vec2,
    pub zoom: f32,
}

impl EditorCamera2D {
    pub fn apply_to(self, mut camera: Camera2D) -> Camera2D {
        camera.position = self.position;
        camera.zoom = self.zoom;
        camera.rotation = 0.0;
        camera
    }
}
