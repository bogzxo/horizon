//! [`SceneView`], a viewport in 3D as a control of Horizon UI: any world, drawn by the engine's renderer, and the camera it is
//! seen through.
//!
//! A game shows a second look at its level with it, a map from above, or a hero to turn around. Every viewport of an editor is
//! one too, so that all of them look and steer alike.
//!
//! It doesn't hold the world. Add it to a `Ui`, and lend it one for each frame that it should be seen in:
//!
//! ```ignore
//! let id = ui.add(SceneView::new(&meshes).with_steering(Steering::TURN));
//! // In each frame, after the Ui was drawn:
//! if let Some(view) = ui.get_mut::<SceneView>(id) {
//!     view.show(&world, None, frame);
//! }
//! ```
//!
//! A frame holds one world, so of two views on two worlds only the one that is shown last is drawn. Several cameras on the same
//! world are [`SecondaryView`]s of one view.
//!
//! What a tool draws over the scene, such as handles, is in `horizon_ui::overlay`, for which [`SceneView::sight`] says where
//! everything is.

mod camera;
mod loading;
#[cfg(test)]
mod tests;

use std::cell::Cell;

use glam::{Vec2, Vec3};
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_ui::accessibility::{AccessNode, Role};
use horizon_ui::look::parts;
use horizon_ui::{Action, Cursor, EventCtx, Paint, Widget};
use web_time::Instant;

pub use camera::{CameraSight, FlyKeys, ViewCamera};
use loading::Loading;

use crate::Frame;
use crate::components3d::{ByHand3D, Quality3D};
use crate::graphics::{Card, Font, OwnLayer};
use crate::loading::progress::Seen;
use crate::render3d::{Camera, DebugView, GpuLayer, PickAnswer, PickTicket, Settings3D};
use crate::scene::{EntityId, World};
use crate::scene3d::{Detail3D, Extractor3D, Meshes3D, ViewRequest3D};

/// How soon it looks again whether a mesh or texture is ready, in seconds.
pub const LOADING: f32 = 0.05;
/// Seconds from one frame to the next while the wind moves something and nothing else happens.
pub const SWAYING: f32 = 1.0 / 30.0;
/// Logical pixels that the pointer may move while a button is held and still have clicked.
pub const CLICK: f32 = 4.0;
/// The first step after a rest: how long the rest was says nothing about the movement.
const FIRST_STEP: f32 = 1.0 / 60.0;
/// The line round what is marked. It has to be seen on every ground, so it is the same in every theme.
const OUTLINE: [f32; 3] = [1.0, 0.6, 0.12];
/// The pixels of a trackpad that are one notch of a wheel.
const NOTCH: f32 = 72.0;
/// How far an arrow key turns the camera, as so many pixels of the pointer.
const ARROW: f32 = 24.0;

/// The wind of a view. It counts its own seconds, so that nothing jumps when it blows again.
pub struct Wind {
    pub on: bool,
    /// Nobody looks at a window behind the others, so everything holds still there.
    pub in_front: bool,
    seconds: f64,
    last: Option<Instant>,
}

impl Default for Wind {
    fn default() -> Self {
        Self { on: true, in_front: true, seconds: 0.0, last: None }
    }
}

impl Wind {
    pub const fn blows(&self) -> bool {
        self.on && self.in_front
    }

    /// The seconds of the next frame, `None` while everything holds still.
    fn time(&mut self, now: Instant) -> Option<f64> {
        let next = self.blows().then_some(now);
        let last = std::mem::replace(&mut self.last, next);
        self.last?;
        // A view that wasn't drawn for a while goes on from where it was.
        self.seconds += last.map_or(0.0, |last| now.duration_since(last).as_secs_f64().min(0.25));
        Some(self.seconds)
    }
}

/// How somebody steers the camera.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steering {
    /// The left button turns it around what is ahead, and a click finds what is under the pointer, see
    /// [`SceneView::take_click`]. The arrow keys turn it too, plus and minus zoom. Without it the left button belongs to the
    /// program, for what it selects and drags.
    pub turns: bool,
    /// The right button looks around, and W, A, S, D, E and Q fly meanwhile.
    pub flies: bool,
}

impl Steering {
    /// The camera goes where the program puts it.
    pub const NONE: Self = Self { turns: false, flies: false };
    /// Somebody turns the scene and zooms, as with a model or a hero.
    pub const TURN: Self = Self { turns: true, flies: false };
    /// Somebody flies through the scene, and the left button is for the tools of the program.
    pub const EDIT: Self = Self { turns: false, flies: true };
    /// Both, for looking around in a scene that is only shown.
    pub const EXPLORE: Self = Self { turns: true, flies: true };

    const fn is_on(self) -> bool {
        self.turns || self.flies
    }
}

/// What the pointer does while a button is held.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    /// Looks around, and the keys fly.
    Look,
    /// Turns about a place.
    Orbit(Vec3),
    Pan,
    /// Something of the program, such as a handle or a brush. The camera leaves the pointer alone until it is let go.
    Other,
}

/// What came of an event that was offered to the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraInput {
    /// The camera has it, and nothing else may.
    Taken,
    /// The right button was let go where it went down, at this point of the window. That is no look around but a click, and
    /// what is there can open its menu. Nothing else may have the event.
    Clicked(Vec2),
    /// It isn't for the camera.
    Nothing,
}

/// Another camera on the same world, shown in an area of its own, such as a map or a preview in the corner. It has no outline and
/// nothing is picked in it. [`paint_layer`] shows it.
pub struct SecondaryView {
    /// One of its own, as each view has, see [`OwnLayer`].
    pub layer: GpuLayer,
    pub area: Rect,
    pub camera: Camera,
    /// `Auto` takes what the view has.
    pub quality: Quality3D,
}

/// A viewport in 3D.
pub struct SceneView {
    layer: OwnLayer,
    /// What the renderer gets from the world, and what it says about it.
    pub extractor: Extractor3D,
    pub camera: ViewCamera,
    /// Where it was put to look at a world for the first time, until the meshes are there and say how large
    /// everything is. Somebody who has moved it since isn't taken back.
    first: Option<ViewCamera>,
    pub steering: Steering,
    hold: Option<(Hold, Vec2)>,
    keys: FlyKeys,
    moving: bool,
    /// Where the pointer went down, as long as it hasn't left the place and no key flew.
    pressed: Option<Vec2>,
    /// The left button moves the scene along, because the hand is chosen or Space is held.
    pub hand: bool,
    /// The size of the frame in pixels, which picks count in.
    pub extent: [u32; 2],
    pub wind: Wind,
    pub debug: DebugView,
    /// What is culled stays as it is while the camera moves on.
    pub frozen: bool,
    /// Frustum and occlusion culling. Off is for looking at what they save.
    pub culls: [bool; 2],
    /// Counts what is culled and why.
    pub counts: bool,
    pub pick_strands: bool,
    /// The quality of this view, which goes before the one that the world asks for. `Auto` leaves it to the world.
    pub quality: Quality3D,
    /// What the card is good for, for a world that asks for nothing. `Auto` before the first frame.
    pub for_card: Quality3D,
    /// Goes before any quality.
    pub detail: Option<Detail3D>,
    /// Per-view overrides. Changing them never edits the scene or the player.
    pub by_hand: ByHand3D,
    /// What is still on its way.
    loading: Loading,
    /// How many pixels a logical one is, for what is drawn in whole pixels.
    scale: f32,
    /// What a click has asked the renderer, and what it has found.
    asked: Option<PickTicket>,
    found: Option<Option<EntityId>>,
    name: String,
    /// Where it was painted last as a control.
    area: Cell<Rect>,
}

/// The box round an entity and everything below it.
fn bounds_of(world: &World, extractor: &Extractor3D, id: EntityId) -> Option<(Vec3, Vec3)> {
    let own = extractor.bounds(id);
    let below = world.children_of(id).unwrap_or_default().iter();
    join(own.into_iter().chain(below.filter_map(|child| bounds_of(world, extractor, *child))))
}

/// The box round all of these.
pub fn join(boxes: impl Iterator<Item = (Vec3, Vec3)>) -> Option<(Vec3, Vec3)> {
    boxes.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// Shows a layer that a view or a [`SecondaryView`] has filled by the time the canvas is drawn.
pub fn paint_layer(ctx: &mut Paint<'_>, layer: GpuLayer, area: Rect) {
    ctx.canvas.fill_rect(area, ctx.theme.field());
    ctx.canvas.gpu_layer(layer, area);
}

/// Whether the models of a landscape are still read or its cells planned.
fn awaits_landscape(world: &World) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::scene3d::streaming::landscape::waits(world);
    #[cfg(target_arch = "wasm32")]
    {
        _ = world;
        false
    }
}

/// Another frame is due in so many seconds, or sooner if somebody else wants one.
pub fn wake(frame: &mut Frame, after: f32) {
    frame.wake_after = Some(frame.wake_after.map_or(after, |before| before.min(after)));
}

impl SceneView {
    /// Its meshes and textures come from the project's `meshes`. Nobody steers it, and it looks through the camera of the world or,
    /// without one, at all there is.
    #[must_use]
    pub fn new(meshes: &Meshes3D) -> Self {
        Self::on_layer(meshes, OwnLayer::new())
    }

    /// One that takes the place of another on the same layer, whose last frame is seen until its own is there.
    #[must_use]
    pub fn on_layer(meshes: &Meshes3D, layer: OwnLayer) -> Self {
        let mut extractor = Extractor3D::default();
        extractor.set_library(Some(meshes));
        extractor.rest_when_still(true);
        extractor.wait_for_renderer(true);
        Self {
            layer,
            extractor,
            camera: ViewCamera::default(),
            first: Some(ViewCamera::default()),
            steering: Steering::NONE,
            hold: None,
            keys: FlyKeys::default(),
            moving: false,
            pressed: None,
            hand: false,
            extent: [1, 1],
            wind: Wind::default(),
            debug: DebugView::Lit,
            frozen: false,
            culls: [true; 2],
            counts: false,
            pick_strands: false,
            quality: Quality3D::Auto,
            for_card: Quality3D::Auto,
            detail: None,
            by_hand: ByHand3D::default(),
            loading: Loading::default(),
            scale: 1.0,
            asked: None,
            found: None,
            name: "3D view".into(),
            area: Cell::default(),
        }
    }

    #[must_use]
    pub const fn with_steering(mut self, steering: Steering) -> Self {
        self.steering = steering;
        self
    }

    /// What a screen reader calls it, such as "Your hero".
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    #[must_use]
    pub fn layer(&self) -> GpuLayer {
        self.layer.get()
    }

    /// Where it was painted last as a control, in logical pixels. Nothing before that.
    #[must_use]
    pub const fn area(&self) -> Rect {
        self.area.get()
    }

    /// Takes the place of another one. How things are shown was chosen for both, and the wind goes on from where it was.
    pub fn take_over(&mut self, before: &mut Self) {
        std::mem::swap(&mut self.wind, &mut before.wind);
        (self.debug, self.frozen, self.detail) = (before.debug, before.frozen, before.detail);
        (self.quality, self.for_card) = (before.quality, before.for_card);
        self.by_hand = before.by_hand;
        (self.culls, self.counts) = (before.culls, before.counts);
        before.let_go();
        self.let_go();
        self.extractor.cut();
    }

    /// Puts `world` into the frame, as it is seen where the control was drawn. Nothing happens before that. See
    /// [`draw`](Self::draw).
    pub fn show(&mut self, world: &World, card: Option<&Card>, frame: &mut Frame) {
        let area = self.area();
        if area.width >= 1.0 && area.height >= 1.0 {
            self.draw(world, area, &[], card, frame);
        }
    }

    /// Puts `world` into the frame, for the renderer, as it is seen in `area`. One that names no quality is drawn as the game
    /// draws it on this `card`. The first frame looks through the camera of the world or, without one, at all there is. The
    /// `others` may be different ones in each frame, that changes nothing here.
    pub fn draw(&mut self, world: &World, area: Rect, others: &[SecondaryView], card: Option<&Card>, frame: &mut Frame) {
        self.look_as_the_game(world);
        let scale = frame.scale_factor;
        let extent = |area: Rect| (area.size() * scale).round().max(Vec2::ONE).as_uvec2().to_array();
        self.extent = extent(area);
        self.scale = scale;
        self.for_card = card.map_or(Quality3D::Auto, Quality3D::for_card);
        let own = ViewRequest3D {
            layer: self.layer(),
            extent: self.extent,
            camera: Some(self.camera.render_camera()),
            quality: self.quality,
            for_card: self.for_card,
            mesh_room: card.map_or(0, Quality3D::mesh_room),
            detail: self.detail,
            by_hand: self.by_hand,
            debug: self.debug,
            freeze_culling: self.frozen,
            count_culling: self.counts,
            pick_strands: self.pick_strands,
            settings: Settings3D { view_culling: self.culls[0], occlusion_culling: self.culls[1], ..Settings3D::default() },
            outline: Some(OUTLINE),
            ..ViewRequest3D::default()
        };
        // The one of the view stays the first, because the renderer goes by the number for what it keeps of the last frame.
        let further = others.iter().map(|other| ViewRequest3D {
            layer: other.layer,
            extent: extent(other.area),
            camera: Some(other.camera),
            quality: if other.quality == Quality3D::Auto { self.quality } else { other.quality },
            debug: DebugView::Lit,
            freeze_culling: false,
            count_culling: false,
            pick_strands: false,
            settings: Settings3D::default(),
            outline: None,
            ..own.clone()
        });
        let mut views: Vec<_> = std::iter::once(own.clone()).chain(further).collect();
        if let Some(seconds) = self.wind.time(Instant::now()) {
            self.extractor.set_time(seconds);
        }
        let mut shown = self.extractor.extract(world, 1.0, &views);
        if !self.extractor.is_loading() && self.look_at_all(world, area.size()) {
            self.extractor.cut();
            views[0].camera = Some(self.camera.render_camera());
            shown = self.extractor.extract(world, 1.0, &views);
        }
        frame.world3d = Some(shown);
        let (models, textures) = self.extractor.left_to_load();
        let seen = Seen {
            models,
            work: if models > 0 { self.extractor.work_to_load() } else { [0.0; 2] },
            textures,
            landscape: awaits_landscape(world) || self.extractor.awaits_cells(),
            compiled: crate::graphics::pipeline_store::compiled(),
            drawn: self.extractor.was_drawn(),
            makes: self.extractor.lacks_pipelines(),
            // Somebody works in it before the last of these is there.
            light: 1.0,
            ..Seen::default()
        };
        self.loading.next(seen, Instant::now());
        frame.loads |= self.loading.is_going();
        if let Some(next) = self.next_frame() {
            wake(frame, next);
        }
    }

    /// In how many seconds another frame is due although nobody does anything.
    pub fn next_frame(&self) -> Option<f32> {
        if self.loading.is_ending() {
            return Some(0.0);
        }
        let sways = (self.wind.blows() && self.extractor.sways()).then_some(SWAYING);
        sways.or((self.loading.is_going() || self.extractor.is_settling()).then_some(LOADING))
    }

    /// Whether anything of the scene isn't there yet.
    pub fn is_loading(&self) -> bool {
        self.loading.is_going()
    }

    /// Whether the loading screen is there in place of the scene, so that nothing that belongs to the scene is to be painted over it.
    /// It has the name of the scene in this `file`.
    pub fn shows_loading(&mut self, file: &std::path::Path) -> bool {
        let name = file.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let title = name.split('.').next().unwrap_or_default();
        if self.loading.title != title {
            title.clone_into(&mut self.loading.title);
        }
        self.loading.covers()
    }

    /// Shows the layer that [`draw`](Self::draw) has filled by the time the canvas is drawn, and what is still on its way.
    pub fn paint_in(&self, ctx: &mut Paint<'_>, area: Rect) {
        paint_layer(ctx, self.layer(), area);
        self.loading.paint(ctx, area, self.scale);
    }

    /// The box round an entity and everything below it, `None` while nothing of it is ready.
    pub fn bounds(&self, world: &World, id: EntityId) -> Option<(Vec3, Vec3)> {
        bounds_of(world, &self.extractor, id)
    }

    /// The box round everything in the world.
    pub fn bounds_of_all(&self, world: &World) -> Option<(Vec3, Vec3)> {
        let roots = world.iter().filter(|(_, entity)| entity.parent().is_none());
        #[cfg(not(target_arch = "wasm32"))]
        let roots = roots.filter(|(id, _)| !crate::scene3d::streaming::landscape::is_template(world, *id));
        join(roots.filter_map(|(id, _)| self.bounds(world, id)))
    }

    /// Whether it still stands where it was put when the world was shown for the first time.
    fn is_untouched(&self) -> bool {
        self.hold.is_none() && self.first.as_ref() == Some(&self.camera)
    }

    /// Starts where the world's own camera is. That is known before any mesh is there.
    pub fn look_as_the_game(&mut self, world: &World) {
        if !self.is_untouched() {
            return;
        }
        let Some((_, own)) = self.extractor.own_camera(world, 1.0) else { return };
        let ahead = own.rotation * Vec3::NEG_Z;
        let mut camera = ViewCamera::towards(own.position, own.position + ahead);
        (camera.speed, camera.distance) = (self.camera.speed, self.camera.distance);
        if camera != self.camera {
            self.extractor.cut();
        }
        self.first = Some(camera.clone());
        self.camera = camera;
    }

    /// All meshes are there, so a world without a camera can be shown whole, and one with a camera is turned about its
    /// middle from now on. Whether it jumped.
    pub fn look_at_all(&mut self, world: &World, size: Vec2) -> bool {
        let untouched = self.is_untouched();
        if self.first.take().is_none() || !untouched {
            return false;
        }
        let Some((low, high)) = self.bounds_of_all(world) else { return false };
        if self.extractor.active_camera(world).is_some() {
            self.camera.distance = self.camera.position.distance((low + high) * 0.5).max(1.0);
            return false;
        }
        self.camera.frame(low, high, size);
        self.camera.arrive();
        // So that a hall and a cup are both crossed in some seconds.
        self.camera.speed = ((high - low).length() * 0.25).clamp(0.5, 20.0);
        true
    }

    /// Glides to where an entity fills the view, or everything without one.
    pub fn frame(&mut self, world: &World, entity: Option<EntityId>, size: Vec2) {
        let boxed = match entity {
            Some(id) => self.bounds(world, id).or_else(|| {
                // A lamp or an empty has a place and no size.
                let at: Vec3 = world.world_matrix(id)?.translation;
                Some((at - Vec3::splat(0.5), at + Vec3::splat(0.5)))
            }),
            None => self.bounds_of_all(world),
        };
        if let Some((low, high)) = boxed {
            self.camera.frame(low, high, size);
        }
    }

    /// Asks the renderer what is under a point of the window. The answer comes some frames later, see
    /// [`Extractor3D::picked`].
    pub fn pick(&self, point: Vec2, area: Rect) -> PickTicket {
        let share = (point - area.min()) / area.size();
        let [x, y] = self.extent;
        self.extractor.pick(0, [(share.x * x as f32) as u32, (share.y * y as f32) as u32])
    }

    /// Turns places of the scene into points of the window and back.
    #[must_use]
    pub fn sight(&self, area: Rect) -> CameraSight {
        self.camera.sight(area)
    }

    /// Where a point of the window looks from, and the direction.
    pub fn ray(&self, point: Vec2, area: Rect) -> (Vec3, Vec3) {
        self.camera.ray(point - area.min(), area.size())
    }

    /// Whether something in it moves, and it needs another frame soon.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = if self.moving { dt } else { dt.min(FIRST_STEP) };
        self.moving = self.camera.step(self.keys, dt);
        self.moving
    }

    /// Goes on with a movement of the camera, and hears what a click has found. A program that holds the view itself calls it in
    /// each tick, for one in a `Ui` that happens by itself.
    pub fn advance(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.step(dt) {
            ctx.redraw();
            ctx.request_smooth();
        }
        let Some(ticket) = self.asked else { return };
        self.found = Some(match self.extractor.picked(ticket) {
            // It comes a few frames after the question.
            PickAnswer::Pending => return ctx.redraw(),
            PickAnswer::Nothing => None,
            PickAnswer::Hit(hit) => self.extractor.entity_at(&hit),
        });
        self.asked = None;
        ctx.emit(Action::Changed);
    }

    /// What a click has found, once: an entity, or `Some(None)` beside all of them. With [`Steering::turns`] a click of the left
    /// button asks for it, and the control says [`Action::Changed`] when the answer is there.
    pub fn take_click(&mut self) -> Option<Option<EntityId>> {
        self.found.take()
    }

    /// The program holds something with the pointer from here on, until [`let_go`](Self::let_go). The wheel doesn't zoom
    /// meanwhile, or what is held would be torn away.
    pub fn hold(&mut self) {
        self.hold = Some((Hold::Other, Vec2::ZERO));
    }

    pub const fn is_held(&self) -> bool {
        self.hold.is_some()
    }

    /// Whether the pointer looks around. Every key flies then.
    pub const fn looks_around(&self) -> bool {
        matches!(self.hold, Some((Hold::Look, _)))
    }

    /// Opt in after drawing the stage. Orbit, pan, selection and handle
    /// manipulation keep the exact camera used to hit-test the viewport.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn late_look(&self, frame: &mut Frame, maximum_degrees: f32) {
        let Some((Hold::Look, pointer)) = self.hold else {return;};
        let Some(view) = frame.world3d.as_ref().and_then(|world| world.views.first()) else {return;};
        if view.layer != self.layer() || self.pressed.is_some() { return; }
        frame.late_view = crate::video::LateView::viewport(view, pointer, crate::video::LateLook {
            degrees_per_count: Vec2::splat(camera::TURN.to_degrees()),
            pitch_limit_degrees: camera::STEEPEST.to_degrees(),
            maximum_degrees,
        });
    }

    pub fn let_go(&mut self) {
        (self.hold, self.keys, self.pressed) = (None, FlyKeys::default(), None);
    }

    /// What an orbit turns about: this place, or what is ahead.
    fn pivot(&self, about: Option<Vec3>) -> Vec3 {
        // Something behind the camera would make the view jump.
        about
            .filter(|place| (*place - self.camera.position).dot(self.camera.ahead()) > 0.05)
            .unwrap_or(self.camera.position + self.camera.ahead() * self.camera.distance)
    }

    fn fly(&mut self, key: Key, down: bool) {
        let keys = &mut self.keys;
        let held = match key {
            Key::W | Key::Up => &mut keys.forward,
            Key::S | Key::Down => &mut keys.back,
            Key::A | Key::Left => &mut keys.left,
            Key::D | Key::Right => &mut keys.right,
            Key::E => &mut keys.up,
            Key::Q => &mut keys.down,
            _ => return,
        };
        *held = down;
    }

    /// Whether a key moved the camera while nothing is held.
    fn key(&mut self, key: Key, size: Vec2, about: impl FnOnce(&Self) -> Option<Vec3>) -> bool {
        let by = match key {
            Key::Keypad1 => {
                self.camera.look_from(2, true);
                return true;
            }
            Key::Keypad3 => {
                self.camera.look_from(0, true);
                return true;
            }
            Key::Keypad7 => {
                self.camera.look_from(1, true);
                return true;
            }
            Key::Keypad5 => {
                self.camera.is_orthographic = !self.camera.is_orthographic;
                return true;
            }
            _ if !self.steering.turns => return false,
            Key::Equal | Key::KeypadAdd | Key::Minus | Key::KeypadSubtract => {
                let steps = if matches!(key, Key::Equal | Key::KeypadAdd) { 1.0 } else { -1.0 };
                self.camera.zoom(steps, size * 0.5, size);
                return true;
            }
            Key::Left => Vec2::X,
            Key::Right => Vec2::NEG_X,
            Key::Up => Vec2::Y,
            Key::Down => Vec2::NEG_Y,
            _ => return false,
        };
        let about = self.pivot(about(self));
        self.camera.orbit(by * ARROW, about);
        true
    }

    /// Offers an event to the camera, which is steered in the same way everywhere, as far as [`steering`](Self::steering) allows:
    ///
    /// - Dragging with the right button looks around, and W, A, S, D, E and Q fly meanwhile. Shift is faster, the wheel
    ///   changes the speed.
    /// - Dragging with the middle button moves the scene along, and so does the left one while [`hand`](Self::hand) is set.
    /// - Dragging with the left button and Alt turns `about` a place, or about what is ahead if there is none. It is only
    ///   asked for when it is needed. With [`Steering::turns`] it does that without Alt.
    /// - The wheel and a pinch zoom to the pointer. Two fingers move the scene along, with Alt they turn it.
    /// - 1, 3 and 7 of the keypad look from the front, the side and the top, 5 switches the perspective off and on.
    ///
    /// Any other event of the left button is left to the program. It offers an event once its own handles and buttons didn't want
    /// it. While it [holds](Self::hold) something itself, the pointer is its own.
    pub fn event_in(&mut self, ctx: &mut EventCtx, event: &Event, area: Rect, about: impl FnOnce(&Self) -> Option<Vec3>) -> CameraInput {
        if !self.steering.is_on() {
            return CameraInput::Nothing;
        }
        let mut came = CameraInput::Taken;
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down => {
                if self.is_held() || !area.contains(p.position) {
                    return CameraInput::Nothing;
                }
                let turns = event.modifiers.alt || self.steering.turns;
                let hold = match p.button {
                    MouseButton::Right if self.steering.flies => Hold::Look,
                    MouseButton::Middle => Hold::Pan,
                    MouseButton::Left if self.hand && !event.modifiers.alt => Hold::Pan,
                    MouseButton::Left if turns => Hold::Orbit(self.pivot(about(self))),
                    _ => return CameraInput::Nothing,
                };
                let can_click = hold == Hold::Look || (self.steering.turns && matches!(hold, Hold::Orbit(_)));
                self.pressed = can_click.then_some(p.position);
                self.hold = Some((hold, p.position));
                self.keys.fast = event.modifiers.shift;
                ctx.focus();
                ctx.capture();
            }
            InputEvent::Pointer(p) if p.phase == Phase::Move => {
                let Some((hold, last)) = &mut self.hold else { return CameraInput::Nothing };
                let by = p.position - std::mem::replace(last, p.position);
                match *hold {
                    Hold::Look => self.camera.look(by),
                    Hold::Orbit(about) => self.camera.orbit(by, about),
                    Hold::Pan => self.camera.pan(by, area.height),
                    Hold::Other => return CameraInput::Nothing,
                }
                self.pressed = self.pressed.filter(|from| from.distance(p.position) < CLICK);
                ctx.request_smooth();
            }
            InputEvent::Pointer(p) if matches!(p.phase, Phase::Up | Phase::Cancel) => {
                let hold = match self.hold {
                    None | Some((Hold::Other, _)) => return CameraInput::Nothing,
                    Some((hold, _)) => hold,
                };
                // Nothing was looked at or flown to, so it was a click.
                if let Some(at) = self.pressed.filter(|_| p.phase == Phase::Up) {
                    if hold == Hold::Look {
                        came = CameraInput::Clicked(at);
                    } else {
                        self.asked = Some(self.pick(at, area));
                    }
                }
                self.let_go();
                ctx.release();
                // What it flew with comes to rest softly.
                ctx.request_smooth();
            }
            InputEvent::Scroll(scroll) => {
                let held = self.is_held();
                if !held && !area.contains(event.mouse) {
                    return CameraInput::Nothing;
                }
                let pixels = scroll.pixels(area.size());
                let steps = match scroll.unit {
                    ScrollUnit::Lines => scroll.delta.y,
                    _ => pixels.y / NOTCH,
                };
                // Two fingers move the scene along with them, and turn it with Alt held. A wheel counts in lines.
                let fingers = scroll.unit != ScrollUnit::Lines
                    && !(event.modifiers.control || event.modifiers.primary());
                if (held || !fingers) && scroll.glides() {
                    // The fingers are up. Only moving goes on by itself, no zoom and no speed.
                } else if held {
                    self.pressed = None;
                    self.camera.change_speed(steps);
                } else if fingers && event.modifiers.alt {
                    let about = self.pivot(about(self));
                    self.camera.orbit(pixels, about);
                } else if fingers {
                    self.camera.pan(pixels, area.height);
                } else {
                    self.camera.zoom(steps, event.mouse - area.min(), area.size());
                }
                ctx.request_smooth();
            }
            InputEvent::Magnify(amount) if area.contains(event.mouse) => {
                // As many steps of the wheel as make the scene larger by the same share.
                let steps = *amount / -0.85_f32.ln();
                self.camera.zoom(steps, event.mouse - area.min(), area.size());
                ctx.request_smooth();
            }
            InputEvent::Key { key, down, .. } if self.looks_around() => {
                self.keys.fast = event.modifiers.shift;
                self.fly(*key, *down);
                self.pressed = None;
                ctx.request_smooth();
            }
            InputEvent::Key { key, down: true, .. } if !event.modifiers.primary() => {
                if !self.key(*key, area.size(), about) {
                    return CameraInput::Nothing;
                }
                ctx.request_smooth();
            }
            InputEvent::Focus(false) => {
                self.let_go();
                return CameraInput::Nothing;
            }
            _ => return CameraInput::Nothing,
        }
        ctx.consume();
        ctx.redraw();
        came
    }
}

impl Widget for SceneView {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        self.steering.is_on()
    }

    fn accepts_scroll(&self) -> bool {
        self.steering.is_on()
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.is_held().then_some(Cursor::Grabbing)
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let node = AccessNode::new(Role::Canvas, &*self.name, bounds);
        Some(node.with_value(self.loading.read_out()))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.area.replace(ctx.bounds) != ctx.bounds {
            // The world is lent after this, and the layer has another size from then on.
            ctx.redraw_after(0.0);
        }
        self.paint_in(ctx, ctx.bounds);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, ctx.theme, ctx.bounds.expand(-horizon_ui::look::line::MARK), 0.0);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if ctx.enabled {
            self.event_in(ctx, event, ctx.bounds, |_| None);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.advance(ctx, dt);
    }
}
