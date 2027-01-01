mod haptics;
#[cfg(test)]
mod held_draw_tests;
#[cfg(feature = "tools")]
mod local_bridge;
#[cfg(feature = "assets")]
mod replacement;
use crate::capture::{CaptureOptions, Lap, Loop, LoopLog, Schedule};
use crate::core::{
    Color, Rect,
    diagnostics::{EngineDiagnostics, FrameStage},
    threading::{FixedStepAccumulator, PumpWaker, SimulationContext, WorkPump},
};
use crate::graphics::Canvas;
use crate::input::{InputEvent, InputScript, InputState, KeyboardGamepad, ScriptPlayer};
use crate::presentation::{Presentation2D, Transition2D, TransitionSpec2D};
use crate::refused::{self, RefusedFrames, TellsReasons};
use crate::scene::{Resources, World};
use glam::{Affine2, Vec2};
#[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
pub use local_bridge::EditorBridge;
#[cfg(feature = "tools")]
pub use local_bridge::{AddedToScene, LocalBridge};
use std::{
    any::{Any, TypeId},
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RunMode {
    /// Continuously request frames. The surface controls presentation pacing.
    #[default]
    Game,
    /// Only redraw on input, window events, animation or a requested timer.
    Application,
}

#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    /// Logical window dimensions before display scaling.
    pub size: [u32; 2],
    pub resizable: bool,
    pub fullscreen: bool,
    pub decorations: bool,
    pub visible: bool,
    pub vsync: bool,
    /// An existing HTML canvas to use instead of creating one.
    pub canvas_id: Option<String>,
}
impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "Horizon".into(),
            size: [1280, 720],
            resizable: true,
            fullscreen: false,
            decorations: true,
            visible: true,
            vsync: true,
            canvas_id: None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub window: WindowConfig,
    pub mode: RunMode,
    pub clear_color: Color,
    pub physics_hz: u32,
    pub max_catch_up: usize,
    /// Share of the real frame interval available for fixed ticks. Zero disables the time limit.
    pub fixed_update_budget_share: f32,
    pub max_delta: f32,
    /// How often the window of an application looks whether something came that nobody woke it for, while it draws nothing, see
    /// [`GameEngine::look`]. It looks less often if a look takes long. `None`, the usual, trusts everybody to wake it.
    pub look_every: Option<Duration>,
    /// Simulates the next frame of a game while this one is rendered. What the player does shows up to one frame later. In return
    /// a frame takes only as long as the longer of the two parts, where the processor and not the graphics card is the limit.
    ///
    /// It has no effect in an application, a browser, on a phone, in films and while a debugger holds the game.
    pub simulate_ahead: bool,
    /// The initial soft-motion setting of 3D figures in each new scene.
    pub soft_motion: bool,
}
impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            window: WindowConfig::default(),
            mode: RunMode::Game,
            clear_color: Color::rgb8(20, 23, 29),
            physics_hz: 60,
            max_catch_up: 8,
            fixed_update_budget_share: 0.5,
            max_delta: 0.25,
            look_every: None,
            simulate_ahead: false,
            soft_motion: true,
        }
    }
}
impl EngineConfig {
    pub fn new(title: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            window: WindowConfig {
                title: title.into(),
                size: [width, height],
                ..Default::default()
            },
            ..Default::default()
        }
    }
    pub fn application(mut self) -> Self {
        self.mode = RunMode::Application;
        self
    }
}

/// Reused each frame, containing owned draw data that outlives a scene borrow.
///
/// The world layer (`canvas`, which `Frame` derefs to) and the screen-space
/// layer (`ui_canvas`) stay separate so the 2D pipeline can light, scale and
/// post-process the world without touching the UI drawn over it.
#[derive(Debug, Default)]
pub struct Frame {
    /// Real game-frame identity, shared with the presentation thread.
    #[doc(hidden)]
    pub video: Option<crate::video::RealFrame>,
    /// Fresh motion is for one presentation only. Replays and captures
    /// reproduce the original simulation pose.
    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    pub late_view: Option<crate::video::LateView>,
    pub canvas: Canvas,
    /// Screen-space overlay presented over the world, in logical pixels.
    pub ui_canvas: Canvas,
    pub clear_color: Color,
    pub viewport: Rect,
    pub scale_factor: f32,
    pub interpolation: f32,
    /// Seconds since the previous frame, as clamped for the simulation.
    pub dt: f32,
    /// Seconds the engine has run, for animated pipeline effects.
    pub time: f64,
    /// Lights applied to the world layer, with the world rectangle they cover.
    /// Cleared each frame, a scene sets it while drawing.
    #[cfg(feature = "effects")]
    pub lighting: Option<(crate::lighting::Lighting2D, Rect)>,
    /// The scene can switch its lighting on or off at any time, so the shaders are made ready for
    /// it. Cleared each frame, as the lighting is.
    #[cfg(feature = "effects")]
    pub switches_lighting: bool,
    /// How the pipeline presents this frame: scaling, post effects, glass, transitions.
    /// Effects and scaling stay until changed, glass panes and the UI behind them are
    /// cleared each frame. The host applies it to the pipeline before rendering.
    pub presentation: Presentation2D,
    /// The 3D scene of this frame, for the renderer. Set by the engine, `None` for a frame without one.
    /// Its picture is on the canvas already, as a layer the host fills before it draws the canvas.
    #[cfg(feature = "nanite")]
    pub world3d: Option<crate::scene3d::WorldFrame3D>,
    /// The soonest next frame a UI asked for while it was drawn into this one.
    #[doc(hidden)]
    pub wake_after: Option<f32>,
    /// A scene in it is still on its way. It gets further with each frame, so a window goes on with them although nobody sees it.
    #[doc(hidden)]
    pub loads: bool,
}
impl std::ops::Deref for Frame {
    type Target = Canvas;
    fn deref(&self) -> &Canvas {
        &self.canvas
    }
}
impl std::ops::DerefMut for Frame {
    fn deref_mut(&mut self) -> &mut Canvas {
        &mut self.canvas
    }
}
impl Frame {
    /// Retain a completed draw recording for presentation after another tick.
    /// Call on the frame returned by GameEngine::tick, after all layers flush.
    /// Copying is opt-in. Image updates and GPU particle buffers remain live.
    /// Replay consumes no simulation time. It does not re-enter draw callbacks,
    /// rewind device state, or preserve the framebuffer's exact pixel values.
    #[must_use]
    pub fn hold(&self) -> Self {
        let Self {
            canvas,
            ui_canvas,
            clear_color,
            viewport,
            scale_factor,
            interpolation,
            dt: _,
            time,
            #[cfg(feature = "effects")]
            lighting,
            #[cfg(feature = "effects")]
            switches_lighting,
            presentation,
            #[cfg(feature = "nanite")]
            world3d,
            wake_after: _,
            loads: _,
            video: _,
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            late_view: _,
        } = self;
        Self {
            video: None,
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            late_view: None,
            canvas: canvas.clone(),
            ui_canvas: ui_canvas.clone(),
            clear_color: *clear_color,
            viewport: *viewport,
            scale_factor: *scale_factor,
            interpolation: *interpolation,
            dt: 0.,
            time: *time,
            #[cfg(feature = "effects")]
            lighting: lighting.clone(),
            #[cfg(feature = "effects")]
            switches_lighting: *switches_lighting,
            presentation: presentation.clone(),
            #[cfg(feature = "nanite")]
            world3d: world3d.clone(),
            wake_after: None,
            loads: false,
        }
    }
    /// Draws a UI tree into the screen-space overlay, and its panes of glass into
    /// the presentation to be blurred behind it.
    pub fn draw_ui(&mut self, ui: &mut crate::ui::Ui) {
        self.draw_ui_made_for(ui, None);
    }
    /// The same for a tree that [`SceneContext::update_ui_made_for`] has laid out for a screen of its own.
    pub fn draw_ui_made_for(&mut self, ui: &mut crate::ui::Ui, design: Option<crate::ui::layout_script::Design>) {
        // The widget paint path records panes even for a retained tree. A culled
        // or fully transparent widget must not resurrect its pane via a second walk.
        let scale = design.map_or(1.0, |design| design.on(self.viewport).0);
        let density = self.scale_factor * scale;
        ui.set_scales(density, self.scale_factor);
        self.ui_canvas.set_pixel_scale(self.scale_factor);
        if design.is_some() {
            self.ui_canvas.transformed(Affine2::from_scale(Vec2::splat(scale)), |canvas| ui.draw(canvas, density));
        } else {
            ui.draw(&mut self.ui_canvas, density);
        }
        if let Some(after) = ui.redraw_after_seconds() {
            self.wake_after = Some(self.wake_after.map_or(after, |a| a.min(after)));
        }
    }
    /// Draws every enabled module of a UI compositor into the screen-space overlay,
    /// bottom first, then its tooltip and autoscroll marker, and the modules' panes of
    /// glass (moved to where the module sits on the screen) into the presentation.
    /// Draw one compositor once a frame, instead of calling its `draw`.
    ///
    /// A module is painted again only when something that shows in it changed
    /// (`UiCompositor::draw_retained_between`), otherwise what it painted before is appended
    /// to the overlay as it was. A module with `retained` off is painted every frame.
    /// Returns how many modules were painted again.
    pub fn draw_compositor(&mut self, ui: &mut crate::ui::compositor::UiCompositor) -> usize {
        let retained = ui.draw_retained_between(self.interpolation);
        for layer in &retained.layers {
            self.ui_canvas.append(layer);
        }
        retained.repainted
    }
    /// Runs `draw` with the world layer transformed by `matrix`, such as a camera.
    /// The screen-space overlay is not affected.
    pub fn transformed(&mut self, matrix: Affine2, draw: impl FnOnce(&mut Frame)) {
        let mut world = std::mem::take(&mut self.canvas);
        world.transformed(matrix, |canvas| {
            std::mem::swap(canvas, &mut self.canvas);
            draw(self);
            std::mem::swap(canvas, &mut self.canvas);
        });
        self.canvas = world;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SceneBelow {
    #[default]
    Suspended,
    Drawn,
    Updated,
    Running,
}
impl SceneBelow {
    pub fn draws(self) -> bool {
        matches!(self, Self::Running | Self::Drawn)
    }
    pub fn updates(self) -> bool {
        matches!(self, Self::Running | Self::Updated)
    }
}
/// How one scene hands over to the next: the old scene is covered up, the scenes
/// are swapped while nobody can see, and the new one is uncovered. The cover is
/// drawn by the 2D pipeline over the finished frame (C# `SceneTransition` and its
/// fade, crossfade, blur and rot), the engine only moves it along.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneTransition {
    /// What covering looks like, and how long and along which curve it takes.
    pub spec: TransitionSpec2D,
}
impl SceneTransition {
    /// A fade through black, `seconds` in all, half covering and half uncovering.
    pub fn fade(seconds: f32) -> Self {
        Self::fade_through(crate::core::Color::BLACK, seconds * 0.5, seconds * 0.5)
    }
    /// A fade through `color`, covering for `out_time` seconds and uncovering for `in_time`.
    pub fn fade_through(color: Color, out_time: f32, in_time: f32) -> Self {
        TransitionSpec2D::fade(color, out_time, in_time).into()
    }
    /// The old scene is kept and dissolves into the new one over `in_time` seconds.
    pub fn crossfade(in_time: f32) -> Self {
        TransitionSpec2D::crossfade(in_time).into()
    }
    /// The scene blurs out up to `radius` pixels, then the new one blurs in.
    pub fn blur(radius: f32, out_time: f32, in_time: f32) -> Self {
        TransitionSpec2D::blur(radius, out_time, in_time).into()
    }
    /// The picture rots away into `color` and `edge_color`, and the new one grows back.
    pub fn rot(color: Color, edge_color: Color, seed: f32) -> Self {
        TransitionSpec2D::rot(color, edge_color, seed).into()
    }
}
impl From<TransitionSpec2D> for SceneTransition {
    fn from(spec: TransitionSpec2D) -> Self {
        Self { spec }
    }
}

type Within = Box<dyn for<'a> FnOnce(&mut SceneContext<'a>)>;
type Preparation = Box<dyn FnOnce(&mut SceneContext<'_>) -> Result<(), String>>;
struct Replacement {
    scene: Box<dyn Scene>,
    prepare: Preparation,
    rejected: Box<dyn FnOnce(String)>,
}
enum Change {
    Safe(Replacement),
    Replace(Box<dyn Scene>),
    Push(Box<dyn Scene>, SceneBelow),
    Pop,
    Reset(Box<dyn Scene>),
    Restore(TypeId),
    /// A scene set up ahead with [`SceneCommands::preload`], taking the place of the one on screen.
    ReplacePreloaded(TypeId),
    PushPreloaded(TypeId, SceneBelow),
    /// A change inside the scene on screen, made while it is covered.
    Within(Within),
}

/// Where a scene change is in its transition. C# `SceneManager` moves the same
/// four steps with a tween: cover up, one last frame of the old scene, swap, then
/// hold until the new scene has been drawn whole and uncover.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    /// Covering up the old scene, `elapsed` seconds in.
    Covering,
    /// The old scene is drawn once more, all the way covered. A transition that
    /// remembers the old scene (a crossfade) takes its picture of it from this frame.
    LastFrame,
    /// That frame is out, the scenes are swapped at the start of the next tick.
    Swap,
    /// The new scene is covered until it has been drawn whole.
    Holding,
    /// The scene is covered, and its ticks follow each other as fast as they can. See [`SceneCommands::run_ahead`].
    Running,
    /// The cover comes off, `elapsed` seconds in.
    Uncovering,
}
struct Fade {
    change: Option<Change>,
    /// Whether the scene stays and only runs ahead under the cover.
    ahead: bool,
    spec: TransitionSpec2D,
    step: Step,
    elapsed: f32,
}
impl Fade {
    /// The longest a new scene is held covered while it reports itself unfinished.
    const MAX_HOLD: f32 = 0.5;
    /// How long the ticks of a scene that runs ahead go on before the window gets its next frame and hears of its events.
    const AHEAD: Duration = Duration::from_millis(50);
    /// The longest the cover stands still for a 3D scene that loads. The loading picture takes its place, until the scene is
    /// whole.
    #[cfg(feature = "nanite")]
    const MAX_STILL: f32 = 1.0;

    /// How far the scene is hidden, and whether the new one is the one under the cover.
    fn cover(&self) -> (f32, bool) {
        match self.step {
            Step::Covering => {
                let raw = if self.spec.out_time > 0. {
                    (self.elapsed / self.spec.out_time).clamp(0., 1.)
                } else {
                    1.
                };
                (self.spec.out_curve.apply(raw), false)
            }
            Step::LastFrame | Step::Swap => (1., false),
            Step::Holding | Step::Running => (1., true),
            Step::Uncovering => {
                let raw = (self.elapsed / self.spec.in_time.max(f32::EPSILON)).clamp(0., 1.);
                (1. - self.spec.in_curve.apply(raw), true)
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePacing {
    OnDemand,
    Smooth,
    Uncapped,
}

/// Requests are handled in order by the window host after scene drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceCommand {
    Detach,
    ResizeDetached([u32; 2]),
    Reattach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceState {
    Attached,
    Detached,
    DeviceLost,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceStatus {
    pub state: SurfaceState,
    pub device_id: u64,
    pub extent: [u32; 2],
    pub offscreen_frames: u64,
    /// Retained through device recovery so the first update on the replacement can observe loss.
    pub last_device_loss: Option<(u64, String)>,
    pub last_request: u64,
    pub error: Option<String>,
}

/// Snapshot of a real graphics submission. This does not imply GPU completion.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmittedFrame2D {
    pub frame_id: u64,
    pub device_id: u64,
    pub offscreen: bool,
    pub stats: crate::pipeline2d::Pipeline2DStats,
    pub scale_plan: Option<crate::presentation::RenderScalePlan2D>,
}

/// Runtime pacing inputs. Set through engine or scene resources. A zero limit follows the display.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FramePolicy {
    pub limit_hz: f64,
    /// Opt in to host battery and energy-saver observations where available.
    pub observe_power: bool,
    pub battery: bool,
    pub low_power: bool,
    pub thermal: ThermalLevel,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThermalLevel {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

/// Allocation calls and cumulative bytes requested on the calling thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocationCounts {
    pub count: u64,
    pub bytes: u64,
    /// The bytes that are in use afterwards and weren't before. Negative if more was given back.
    pub kept: i64,
}

/// Runs the closure once. Returns None without native `allocation-counts` support.
/// That diagnostic feature installs a process-wide counting allocator and conflicts
/// with an application's own global allocator. Leave it off for performance baselines.
/// Counts exclude work performed on other threads.
#[inline]
pub fn measure_thread_allocations(draw: impl FnOnce()) -> Option<AllocationCounts> {
    #[cfg(all(feature = "allocation-counts", not(target_arch = "wasm32")))]
    {
        let stats = allocation_counter::measure(draw);
        Some(AllocationCounts {
            count: stats.count_total,
            bytes: stats.bytes_total,
            kept: stats.bytes_current,
        })
    }
    #[cfg(not(all(feature = "allocation-counts", not(target_arch = "wasm32"))))]
    {
        draw();
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSize {
    Logical([u32; 2]),
    Physical([u32; 2]),
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeResult {
    #[default]
    Unsupported,
    Invalid,
    Pending,
    Observed,
    Constrained,
}

/// Live client area, independent of any detached rendering target.
/// A pending request may remain pending if the window manager ignores it.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct WindowSizeStatus {
    pub last_request: u64,
    pub physical: [u32; 2],
    pub logical: [f64; 2],
    pub result: ResizeResult,
}

#[derive(Default)]
pub struct SceneCommands {
    preparing: bool,
    warmup: bool,
    rejection: Option<String>,
    factories: HashMap<TypeId, (&'static str, Box<dyn Fn() -> Box<dyn Scene>>)>,
    pub(crate) size_request: Option<(u64, WindowSize)>,
    pub(crate) window_status: WindowSizeStatus,
    pub(crate) expected_size: Option<[u32; 2]>,
    size_sequence: u64,
    pub(crate) streaming: Option<bool>,
    pub(crate) surface_requests: VecDeque<(u64, SurfaceCommand)>,
    surface_request_id: u64,
    pending: VecDeque<(Change, Option<SceneTransition>)>,
    /// What a scene covers itself with that wants to run ahead, since that was looked at last.
    ahead: Option<SceneTransition>,
    /// The transition [`SceneCommands::set_scene`] goes through, as C# `SceneManager.Transition`.
    /// `None` is a hard cut. `replace`, `push` and `pop` take their own.
    pub transition: Option<SceneTransition>,
    to_preload: Option<Box<dyn Scene>>,
    unfinished: bool,
    pub(crate) exit: bool,
    pub(crate) captures: Vec<crate::capture::Sink>,
    pub(crate) presentation: Option<Presentation2D>,
    /// The cursor last given to the window, so it is set when it changes.
    pub(crate) shown_cursor: Option<winit::window::CursorIcon>,
    /// What the window was last told about the input method, so it is told again only on change.
    pub(crate) shown_ime: Option<bool>,
    pub(crate) shown_ime_area: Option<(Rect, Rect)>,
    /// How much larger than the display's own scale the scene draws, see
    /// [`SceneCommands::set_interface_scale`].
    interface_scale: Option<f32>,
    pub(crate) close: bool,
    pub(crate) close_veto: bool,
    pub(crate) next_frame: Option<Duration>,
    pub(crate) frames_requested: u32,
    pub(crate) pacing: Option<FramePacing>,
    pub(crate) ui_smooth: bool,
    pub(crate) pause_request: Option<bool>,
    hold: bool,
    pub(crate) title: Option<String>,
    pub(crate) fullscreen: Option<bool>,
    pub(crate) minimized: Option<bool>,
    pub(crate) maximized: Option<bool>,
    pub(crate) toggle_maximized: bool,
    pub(crate) drag_window: bool,
    pub(crate) movable: Option<bool>,
    pub(crate) shown_movable: Option<bool>,
    pub(crate) begin_resize: Option<winit::window::ResizeDirection>,
    pub(crate) cursor: Option<winit::window::CursorIcon>,
    /// The resize pointer of the border of a frameless window the pointer is on, which wins over
    /// `cursor` (see `route_caption`).
    pub(crate) edge_cursor: Option<winit::window::CursorIcon>,
    pub(crate) grab: Option<bool>,
    /// How strongly and for how many seconds a gamepad is to shake.
    pub(crate) rumble: Option<(f32, f32)>,
    /// Whether the window has the mouse locked, as far as the platform said.
    pub(crate) has_pointer: bool,
    /// Whether the window is in full screen, whoever put it there.
    pub(crate) is_fullscreen: bool,
    #[cfg(target_os = "macos")]
    pointer_lock: crate::platform::pointer_lock::PointerLock,
    tick_rate: Option<u32>,
    pub(crate) copy: Option<String>,
    pub(crate) last_copied: Option<String>,
    pub(crate) ime: Option<bool>,
    pub(crate) soft_keyboard: Option<bool>,
    pub(crate) ime_cursor_area: Option<(Rect, Rect)>,
    #[cfg(feature = "nanite")]
    cut_3d: bool,
    /// What a scene last said about simulating ahead, also one that is gone.
    simulate_ahead: Option<bool>,
    /// The game stands still although its frames go on.
    rests: bool,
    /// How often the game went to another moment, see [`GameEngine::moment`].
    jumps: u64,
}
impl SceneCommands {
    /// Switches [`EngineConfig::simulate_ahead`] off and on in a game that was started with it. It holds until the next call, also
    /// in other scenes.
    pub fn set_simulate_ahead(&mut self, on: bool) {
        self.simulate_ahead = Some(on);
    }

    /// Whether the game stands still although its frames go on, as while somebody looks at its past. No frame is simulated ahead
    /// then. It holds until the next call.
    pub fn set_resting(&mut self, on: bool) {
        self.rests = on;
    }

    /// The game is at another moment now, after a jump in time. A frame from before it that is still to be rendered is left out.
    pub fn jump_in_time(&mut self) {
        self.jumps += 1;
    }

    /// The next 3D frame has nothing to do with the last one, so nothing is blended or remembered across
    /// them. Call it after a snapshot was restored, after the time jumped and when a camera cuts to another
    /// place. Another scene, or a camera on another entity, needs no call.
    #[cfg(feature = "nanite")]
    pub fn cut_3d(&mut self) {
        self.cut_3d = true;
    }

    pub(crate) const CAN_RESIZE: bool = cfg!(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ));
    /// Requests are coalesced until presentation. The latest request wins.
    pub fn request_inner_size(&mut self, size: WindowSize) -> u64 {
        self.size_sequence = self.size_sequence.wrapping_add(1).max(1);
        self.size_request = Some((self.size_sequence, size));
        self.request_frames(2);
        self.size_sequence
    }

    pub fn window_size(&self) -> WindowSizeStatus {
        self.window_status
    }

    pub(crate) fn observe_size(&mut self, physical: [u32; 2], scale: f64) {
        let status = &mut self.window_status;
        status.physical = physical;
        status.logical = physical.map(|n| f64::from(n) / scale);
        if let Some(expected) = self.expected_size.take() {
            status.result = if expected == physical {
                ResizeResult::Observed
            } else {
                ResizeResult::Constrained
            };
        } else if status.last_request == 0 && Self::CAN_RESIZE {
            status.result = ResizeResult::Observed;
        }
    }

    /// Acknowledged by SurfaceStatus::last_request on the next update.
    pub fn surface(&mut self, command: SurfaceCommand) -> u64 {
        self.surface_request_id = self.surface_request_id.wrapping_add(1).max(1);
        self.surface_requests
            .push_back((self.surface_request_id, command));
        self.request_frames(2);
        self.surface_request_id
    }

    /// Register an application-owned factory, including scenes without Default.
    pub fn register_scene<T: Scene>(&mut self, make: impl Fn() -> T + 'static) {
        self.factories.insert(
            TypeId::of::<T>(),
            (
                std::any::type_name::<T>(),
                Box::new(move || Box::new(make())),
            ),
        );
    }
    pub fn change_instance(&mut self, key: TypeId) -> bool {
        let Some((_, factory)) = self.factories.get(&key) else {
            return false;
        };
        self.pending
            .push_back((Change::Replace(factory()), self.transition));
        true
    }
    /// Match a full Rust type name or an unambiguous short name, ignoring ASCII case.
    pub fn try_set_registered_scene(&mut self, name: &str) -> bool {
        let mut matches = self.factories.iter().filter(|(_, (full, _))| {
            full.eq_ignore_ascii_case(name)
                || full
                    .rsplit("::")
                    .next()
                    .is_some_and(|short| short.eq_ignore_ascii_case(name))
        });
        let Some((&key, _)) = matches.next() else {
            return false;
        };
        if matches.next().is_some() {
            return false;
        }
        self.change_instance(key)
    }
    /// Prepare on an isolated world and command list, retaining the live stack until activation.
    /// Failure drops the candidate before reporting the error. External effects and changes to
    /// shared application resources cannot be reversed. Commit those from Scene::on_shown.
    pub fn set_scene_safely(&mut self, next: impl Scene, rejected: impl FnOnce(String) + 'static) {
        self.set_scene_safely_with(next, |_| Ok(()), rejected);
    }
    pub fn set_scene_safely_with(
        &mut self,
        next: impl Scene,
        prepare: impl FnOnce(&mut SceneContext<'_>) -> Result<(), String> + 'static,
        rejected: impl FnOnce(String) + 'static,
    ) {
        self.pending.retain(|(c, _)| !matches!(c, Change::Safe(_)));
        self.pending.push_back((
            Change::Safe(Replacement {
                scene: Box::new(next),
                prepare: Box::new(prepare),
                rejected: Box::new(rejected),
            }),
            None,
        ));
        self.request_frame();
    }
    pub fn is_warmup_draw(&self) -> bool {
        self.warmup
    }
    pub fn is_preparing(&self) -> bool {
        self.preparing
    }
    /// Report a recoverable error from any candidate hook, including on panic-abort targets.
    pub fn reject_preparation(&mut self, error: impl Into<String>) {
        if self.preparing {
            self.rejection.get_or_insert_with(|| error.into());
        }
    }
    fn check_preparation(&mut self) -> Result<(), String> {
        if let Some(error) = self.rejection.take() {
            return Err(error);
        }
        if !self.pending.is_empty() || self.to_preload.is_some() || self.exit || self.close {
            return Err("scene preparation requested a redirect or exit".into());
        }
        Ok(())
    }
    /// Has `next` take over, through [`SceneCommands::transition`] if there is one.
    pub fn set_scene(&mut self, next: impl Scene) {
        self.replace(next, self.transition)
    }
    pub fn replace(&mut self, next: impl Scene, transition: Option<SceneTransition>) {
        self.pending
            .push_back((Change::Replace(Box::new(next)), transition));
    }
    pub fn push(&mut self, scene: impl Scene, below: SceneBelow) {
        self.push_with(scene, below, None)
    }
    pub fn push_with(
        &mut self,
        scene: impl Scene,
        below: SceneBelow,
        transition: Option<SceneTransition>,
    ) {
        self.pending
            .push_back((Change::Push(Box::new(scene), below), transition))
    }
    pub fn pop(&mut self) {
        self.pop_with(None)
    }
    pub fn pop_with(&mut self, transition: Option<SceneTransition>) {
        self.pending.push_back((Change::Pop, transition))
    }
    pub fn reset_to(&mut self, scene: impl Scene) {
        self.pending
            .push_back((Change::Reset(Box::new(scene)), None))
    }
    pub fn restore<T: Scene>(&mut self) {
        self.pending
            .push_back((Change::Restore(TypeId::of::<T>()), None))
    }
    /// Sets a scene up ahead of it being shown (made, initialized, assets loaded) at
    /// the start of the next frame, so that [`SceneCommands::replace_preloaded`] or
    /// [`SceneCommands::push_preloaded`] swaps to it without the wait. One scene is
    /// kept like that at a time: preloading another lets go of the first.
    pub fn preload(&mut self, scene: impl Scene) {
        self.to_preload = Some(Box::new(scene));
        self.request_redraw();
    }
    /// Has the scene [`SceneCommands::preload`] set up take over, through [`SceneCommands::transition`].
    /// Nothing happens if there is no preloaded `T` by then.
    pub fn set_preloaded<T: Scene>(&mut self) {
        self.replace_preloaded::<T>(self.transition)
    }
    pub fn replace_preloaded<T: Scene>(&mut self, transition: Option<SceneTransition>) {
        self.pending
            .push_back((Change::ReplacePreloaded(TypeId::of::<T>()), transition))
    }
    pub fn push_preloaded<T: Scene>(
        &mut self,
        below: SceneBelow,
        transition: Option<SceneTransition>,
    ) {
        self.pending
            .push_back((Change::PushPreloaded(TypeId::of::<T>(), below), transition))
    }
    /// Lets the ticks of the scene follow each other as fast as they can, without a frame for each of them, behind a cover
    /// that comes and goes as `transition` says. They are the ticks it would have had anyway, and only the clock is left
    /// behind. For what somebody doesn't want to look at, but which has to happen.
    ///
    /// A scene says so in every [`update`](Scene::update), and is uncovered as soon as it doesn't. In a frame the ticks go on
    /// for as long as each says so again, from [`fixed_step_captured`](Scene::fixed_step_captured) or `fixed_update`. While
    /// the cover comes they go as always. A change of scenes that is asked for meanwhile is made under the same cover.
    pub fn run_ahead(&mut self, transition: SceneTransition) {
        self.ahead = Some(transition);
        self.request_redraw();
    }
    /// A change inside the scene on screen made through a transition, as a change of
    /// scene would be: the scene is covered, `while_covered` runs with the
    /// simulation standing still, and the scene comes out from under the cover once
    /// it has been updated and drawn after it. For a scene with faces of its own.
    pub fn cover(
        &mut self,
        transition: SceneTransition,
        while_covered: impl for<'a> FnOnce(&mut SceneContext<'a>) + 'static,
    ) {
        self.pending
            .push_back((Change::Within(Box::new(while_covered)), Some(transition)))
    }
    /// For whatever is drawn in a scene and can't show all of itself yet (a UI that
    /// has not been updated once, art on its way to the GPU). Called while drawing. A
    /// scene that was just set stays covered while anything says this, up to half a
    /// second, and frames are drawn until it stops.
    pub fn report_unfinished(&mut self) {
        self.unfinished = true;
        self.request_frames(1);
    }
    pub fn exit(&mut self) {
        self.exit = true;
    }
    /// Pauses or resumes every scene from the next frame, as the debugger's pause does: the
    /// world stands still and `SceneManager::step` runs a single tick.
    pub fn set_paused(&mut self, paused: bool) {
        self.pause_request = Some(paused);
    }
    /// For a script a debugger stopped, from a scene's `fixed_update` or `fixed_step_captured`. The rest of
    /// this fixed step does not happen, and every scene and all sound stand still until
    /// [`SceneManager::release`]. Then `fixed_update` is called again and has to finish what it left.
    pub fn hold_step(&mut self) {
        self.hold = true;
    }
    /// How many fixed steps a second has from the next frame on. A scene that brings its own asks for it in
    /// `initialize`.
    pub fn set_tick_rate(&mut self, hz: u32) {
        self.tick_rate = Some(hz.max(1));
    }
    /// Asks to close the window. The scene's `close_requested` can veto it,
    /// unlike `exit`.
    pub fn close(&mut self) {
        self.close = true;
    }
    /// Refuses a close request while `Scene::close_requested` runs.
    pub fn veto_close(&mut self) {
        self.close_veto = true;
    }
    #[track_caller]
    pub fn request_redraw(&mut self) {
        self.request_redraw_after(Duration::ZERO)
    }
    #[track_caller]
    pub fn request_redraw_after(&mut self, delay: Duration) {
        crate::ui::costs::asked(delay.as_secs_f32());
        self.next_frame = Some(self.next_frame.map_or(delay, |d| d.min(delay)))
    }
    pub fn request_frame(&mut self) {
        self.request_frames(1);
    }
    /// Draws `n` more frames after the current one, then sleeps again.
    pub fn request_frames(&mut self, n: u32) {
        self.frames_requested = self.frames_requested.max(n);
    }
    /// Sustain background updates across long idle gaps until explicitly released.
    pub fn set_streaming(&mut self, active: bool) {
        self.streaming = Some(active);
    }
    pub fn request_smooth(&mut self) {
        self.pacing = Some(FramePacing::Smooth);
    }
    pub fn request_uncapped_frames(&mut self) {
        self.pacing = Some(FramePacing::Uncapped);
    }
    pub fn set_frame_pacing(&mut self, pacing: FramePacing) {
        self.pacing = Some(pacing);
    }
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = Some(title.into())
    }
    pub fn set_fullscreen(&mut self, yes: bool) {
        self.fullscreen = Some(yes)
    }
    /// Whether the window is in full screen now. The player can change that too, with the green button on a Mac.
    pub fn is_fullscreen(&self) -> bool {
        self.is_fullscreen
    }
    pub fn set_minimized(&mut self, yes: bool) {
        self.minimized = Some(yes);
    }
    pub fn set_maximized(&mut self, yes: bool) {
        self.maximized = Some(yes);
    }
    pub fn toggle_maximized(&mut self) {
        self.toggle_maximized = true;
    }
    pub fn drag_window(&mut self) {
        self.drag_window = true;
    }
    /// Takes back the start of a move or of a resize by the pointer when the press for it was let go of in the same frame, or was
    /// the first one of a double click. The system would hold on to a window that nobody holds, and the click that ends it is
    /// lost to the control under the pointer.
    fn forget_ended_drag(&mut self, input: &InputState) {
        let left = input.button(crate::input::MouseButton::Left);
        let is_press = |event: &&crate::input::Event| {
            matches!(&event.event, crate::input::InputEvent::Pointer(p)
                if p.phase == crate::input::Phase::Down && p.button == crate::input::MouseButton::Left)
        };
        if left.released && !left.down || input.events().iter().filter(is_press).count() > 1 {
            self.drag_window = false;
            self.begin_resize = None;
        }
    }
    /// Whether the system moves the window by its own title bar, as it does to begin with. While it does it keeps the
    /// presses there to itself, so a program with controls in the bar says no while the pointer is on one. Only macOS
    /// has such a bar, see [`DesktopConfig::native_chrome`](crate::desktop::DesktopConfig::native_chrome).
    pub fn set_window_movable(&mut self, movable: bool) {
        self.movable = Some(movable);
    }
    pub fn begin_resize(&mut self, direction: winit::window::ResizeDirection) {
        self.begin_resize = Some(direction);
    }
    /// Starts resizing by the given edges of a frameless window, for as long as the left button is
    /// held (C# `BeginResize(WindowEdges)`). Opposite edges, or none, do nothing.
    pub fn begin_resize_edges(&mut self, edges: crate::desktop::WindowEdges) {
        if let Some(direction) = edges.direction() {
            self.begin_resize = Some(direction);
        }
    }
    /// Draws the whole window `scale` times as large as the display alone would, as an
    /// application's "interface size" setting does. It multiplies the display's scale, so
    /// text stays sharp, and takes effect on the next frame. 1 is as the display has it.
    pub fn set_interface_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0. {
            self.interface_scale = Some(scale);
        }
    }
    /// The interface size last asked for, 1 when none was.
    #[must_use]
    pub fn interface_scale(&self) -> f32 {
        self.interface_scale.unwrap_or(1.)
    }
    pub fn set_cursor(&mut self, cursor: winit::window::CursorIcon) {
        self.cursor = Some(cursor)
    }
    /// Replaces how the pipeline presents frames, from the next one on.
    pub fn set_presentation(&mut self, presentation: Presentation2D) {
        self.presentation = Some(presentation);
        self.request_redraw();
    }
    pub fn grab_pointer(&mut self, yes: bool) {
        self.grab = Some(yes)
    }
    /// Shakes the gamepad that was used last, from 0 for not at all to 1, for so many seconds. The next call takes over.
    pub fn rumble(&mut self, strength: f32, seconds: f32) {
        self.rumble = Some((strength, seconds));
    }
    /// Whether the window has the mouse locked now. Asking for it with [`grab_pointer`](Self::grab_pointer) is not
    /// always enough. A browser gives it only after a click, and takes it back when Escape is pressed.
    pub fn has_pointer(&self) -> bool {
        self.has_pointer
    }
    /// Locks or frees the pointer as the last wish and the focus of the window say.
    #[cfg(target_os = "macos")]
    pub(crate) fn settle_pointer(&mut self, window: &winit::window::Window) {
        if let Some(grab) = self.grab.take() {
            self.pointer_lock.want(grab);
        }
        self.has_pointer = self.pointer_lock.settle(window);
    }
    /// Whether a motion of the mouse counts. On a Mac the first one after the lock has the way in it that the pointer was put.
    pub(crate) const fn counts_motion(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.pointer_lock.counts_motion()
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }
    pub fn copy_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.last_copied.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_copied = Some(text.clone());
        self.copy = Some(text);
    }
    pub fn set_ime(&mut self, enabled: bool) {
        self.ime = Some(enabled);
        self.soft_keyboard = None;
    }
    /// Pair text focus with a separate touch keyboard request for hosts
    /// where winit's input-method switch directly controls the keyboard.
    pub(crate) fn set_ui_ime(&mut self, enabled: bool, keyboard: bool) {
        self.set_ime(enabled);
        self.soft_keyboard = Some(keyboard);
    }
    pub fn set_ime_cursor_area(&mut self, position: Rect, bounds: Rect) {
        self.ime_cursor_area = Some((position, bounds));
    }
}

pub struct SceneContext<'a> {
    /// Entity tree and resources private to the scene.
    pub world: &'a mut World,
    /// Services and assets shared across scene changes.
    pub resources: &'a mut Resources,
    pub input: &'a InputState,
    pub commands: &'a mut SceneCommands,
    pub viewport: Rect,
    pub scale_factor: f32,
    pub time: f64,
    pub runtime: f64,
    pub suspended: bool,
    pub can_return: bool,
}
// A detached pane has its own engine but follows the host language.
pub(crate) struct InheritedLocale(pub crate::ui::localization::LocaleSnapshot);
pub(crate) fn game_locale(
    resources: &Resources,
) -> Option<crate::ui::localization::LocaleSnapshot> {
    resources
        .get::<InheritedLocale>()
        .map(|l| l.0.clone())
        .or_else(|| {
            resources
                .get::<crate::ui::localization::Localization>()
                .map(|l| l.snapshot())
        })
}

impl SceneContext<'_> {
    pub fn go_to(&mut self, scene: impl Scene) {
        self.commands.set_scene(scene)
    }
    /// See [`SceneCommands::report_unfinished`].
    pub fn report_unfinished(&mut self) {
        self.commands.report_unfinished()
    }
    /// The timers and coroutines the engine advances every simulated tick, shared by
    /// all scenes. They stand still while paused and follow the time scale.
    #[cfg(feature = "effects")]
    pub fn timers(&mut self) -> &mut crate::tween::TimerScheduler {
        self.resources.get_or_default()
    }
    /// The tweens the engine advances every simulated tick, shared by all scenes.
    /// While one runs, frames come at the display's rate.
    #[cfg(feature = "effects")]
    pub fn tweens(&mut self) -> &mut crate::tween::TweenContext {
        self.resources.get_or_default()
    }
    pub fn open(&mut self, scene: impl Scene, below: SceneBelow) {
        self.commands.push(scene, below)
    }
    pub fn return_to_previous(&mut self) -> bool {
        if self.can_return {
            self.commands.pop()
        }
        self.can_return
    }
    pub fn exit(&mut self) {
        self.commands.exit()
    }
    #[track_caller]
    pub fn request_redraw(&mut self) {
        self.commands.request_redraw()
    }
    /// Saves what the window shows at the end of this frame as a PNG.
    pub fn capture_screenshot(&mut self, path: impl Into<std::path::PathBuf>) {
        self.commands.capture_screenshot(path)
    }
    /// Updates a retained UI tree and forwards host-facing outputs to scene commands.
    pub fn update_ui(&mut self, ui: &mut crate::ui::Ui, dt: f32) {
        self.update_ui_made_for(ui, None, dt);
    }
    /// The same for a tree that is made for a screen of its own and shown on this one as big as it fits. Draw it with
    /// [`Frame::draw_ui_made_for`].
    pub fn update_ui_made_for(&mut self, ui: &mut crate::ui::Ui, design: Option<crate::ui::layout_script::Design>, dt: f32) {
        let scale = crate::ui::localization::with_game(game_locale(self.resources), || {
            let (scale, room) = design.map_or((1.0, self.viewport), |design| design.on(self.viewport));
            ui.set_scales(self.scale_factor * scale, self.scale_factor);
            if design.is_some() {
                ui.update(&self.input.shown_at(scale), room, dt);
            } else {
                ui.update(self.input, room, dt);
            }
            scale
        });
        self.commands.ui_smooth |= ui.take_smooth_requested();
        if ui.needs_redraw() {
            self.commands.request_redraw();
        }
        if let Some(after) = ui.redraw_after_seconds() {
            self.commands
                .request_redraw_after(Duration::from_secs_f32(after.max(0.0)));
        }
        if let Some(text) = ui.clipboard_text() {
            self.commands.copy_text(text.to_owned());
        }
        self.commands
            .set_cursor(crate::keys::cursor_icon(ui.cursor()));
        self.commands
            .set_ui_ime(ui.ime_enabled(), ui.soft_keyboard_requested());
        if let Some(area) = ui.ime_area() {
            let area = Rect::from_corners(area.min() * scale, area.max() * scale);
            self.commands.set_ime_cursor_area(area, area);
        }
    }
    /// Updates a compositor of UI modules and forwards what the window has to be told:
    /// the cursor of the module under the pointer, the clipboard text and input
    /// method of the modules, and when to draw again. The compositor sends the pointer
    /// to the topmost module under it and the keyboard to the one with the focus, so
    /// don't also update the same modules through [`SceneContext::update_ui`]. A scene
    /// underneath another is given no input, as with a single `Ui`.
    pub fn update_compositor(&mut self, ui: &mut crate::ui::compositor::UiCompositor, dt: f32) {
        crate::ui::localization::with_game(game_locale(self.resources), || {
            ui.update(self.input, self.viewport, dt);
        });
        if ui.needs_redraw() {
            self.commands.request_redraw();
        }
        if let Some(after) = ui.redraw_after_seconds() {
            self.commands
                .request_redraw_after(Duration::from_secs_f32(after.max(0.0)));
        }
        self.commands.ui_smooth |= ui.take_smooth_requested();
        let cursor = ui
            .pointer_owner()
            .and_then(|id| ui.module(id))
            .map_or(crate::ui::Cursor::Default, |module| module.ui.cursor());
        self.commands.set_cursor(crate::keys::cursor_icon(cursor));
        for (_, module) in ui.modules() {
            if module.enabled
                && let Some(text) = module.ui.clipboard_text()
            {
                self.commands.copy_text(text.to_owned());
            }
        }
        let focused = ui
            .focus_owner()
            .and_then(|id| ui.module(id))
            .filter(|module| module.ui.ime_enabled());
        self.commands.set_ui_ime(
            focused.is_some(),
            focused.is_some_and(|m| m.ui.soft_keyboard_requested()),
        );
        if let Some(module) = focused
            && let Some(area) = module.ui.ime_area()
        {
            let a = module.to_screen(area.min());
            let b = module.to_screen(Vec2::new(area.x + area.width, area.y + area.height));
            let area = Rect::from_min_size(a, b - a);
            self.commands.set_ime_cursor_area(area, area);
        }
    }
    /// Applies common window actions emitted by UI controls.
    pub fn apply_ui_action(&mut self, action: &crate::ui::Action) -> bool {
        match action {
            crate::ui::Action::Custom(name) => self.apply_window_action(name),
            _ => false,
        }
    }
    pub fn apply_window_action(&mut self, name: &str) -> bool {
        match name {
            "window.drag" => {
                self.commands.drag_window();
                true
            }
            "window.minimize" => {
                self.commands.set_minimized(true);
                true
            }
            "window.maximize" => {
                self.commands.set_maximized(true);
                true
            }
            "window.toggle-maximize" => {
                self.commands.toggle_maximized();
                true
            }
            "window.close" => {
                self.commands.close();
                true
            }
            _ => false,
        }
    }
}

/// A scene owns its application state. Horizon owns its world, and runs the
/// world's matching phase after each scene callback.
pub trait Scene: Any {
    /// What the scene is called, in logs and as the name of the assets it loads.
    fn name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    fn persistent(&self) -> bool {
        false
    }
    fn initialize(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn on_shown(&mut self, _ctx: &mut SceneContext<'_>) {}
    /// Another scene takes this one's place next. Nothing of the other one exists yet, and this one has already
    /// been drawn for the last time.
    fn on_replacing(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn on_suspended(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn on_resumed(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn on_left(&mut self, _ctx: &mut SceneContext<'_>) {}
    /// A nonpersistent scene has left the stack. The world and its assets still exist.
    fn on_retired(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn on_returned(&mut self, _ctx: &mut SceneContext<'_>) {}
    fn update(&mut self, _ctx: &mut SceneContext<'_>, _dt: f32) {}
    fn fixed_update(&mut self, _ctx: &mut SceneContext<'_>, _dt: f32) {}
    fn draw(&mut self, _ctx: &mut SceneContext<'_>, _frame: &mut Frame) {}
    fn close_requested(&mut self, _ctx: &mut SceneContext<'_>) -> bool {
        true
    }
    fn file_hovered(&mut self, _ctx: &mut SceneContext<'_>, _path: Option<std::path::PathBuf>) {}
    fn file_dropped(&mut self, _ctx: &mut SceneContext<'_>, _path: std::path::PathBuf) {}
    /// Files and folders the system opens with the program, from "Open With" or its icon in the Dock.
    fn files_opened(&mut self, ctx: &mut SceneContext<'_>, paths: Vec<std::path::PathBuf>) {
        for path in paths {
            self.file_dropped(ctx, path);
        }
    }
    /// A dropped file whose contents the host read, as a browser has no paths.
    fn file_dropped_data(&mut self, _ctx: &mut SceneContext<'_>, _name: String, _data: Vec<u8>) {}
    /// The world's transforms were captured after a fixed step, for a scene that
    /// [`interpolates`](Scene::interpolates). The place to capture what else is drawn between steps.
    fn fixed_step_captured(&mut self, _ctx: &mut SceneContext<'_>) {}
    /// A desktop service finished or noticed something, see [`GameEngine::desktop_event`].
    fn desktop_event(
        &mut self,
        _ctx: &mut SceneContext<'_>,
        _event: &crate::desktop::DesktopEvent,
    ) {
    }
    /// Whether the scene draws its own world, so the engine doesn't draw it again.
    fn draws_world(&self) -> bool {
        false
    }
    /// Whether the scene draws its world between fixed steps. The engine then
    /// captures the world's transforms after each fixed step, once the scene and
    /// its components have both moved.
    fn interpolates(&self) -> bool {
        false
    }
    /// Where the part of a layout over the scene is that has this name or says this, for somebody who plays from outside.
    fn part_of_a_layout(&self, _viewport: Rect, _says: &str) -> Option<Rect> {
        None
    }
    /// What can be clicked in the layouts over the scene, by name and by what it shows. None while no layout is there.
    fn parts_to_click(&self) -> Option<Vec<String>> {
        None
    }
}

struct Layer {
    scene: Box<dyn Scene>,
    world: World,
    time: f64,
    below: SceneBelow,
    #[cfg(feature = "nanite")]
    scene3d: crate::scene3d::Extractor3D,
    #[cfg(all(feature = "nanite", feature = "audio"))]
    sounds3d: crate::sound3d::Sounds3D,
    #[cfg(all(feature = "nanite", feature = "audio"))]
    weather_sound: crate::weather_sound::WeatherSound,
}
impl Layer {
    fn new(scene: Box<dyn Scene>) -> Self {
        Self {
            scene,
            world: World::new(),
            time: 0.,
            below: SceneBelow::Running,
            #[cfg(feature = "nanite")]
            scene3d: Default::default(),
            #[cfg(all(feature = "nanite", feature = "audio"))]
            sounds3d: Default::default(),
            #[cfg(all(feature = "nanite", feature = "audio"))]
            weather_sound: Default::default(),
        }
    }

    /// Lets the sounds of the scene go out over `seconds`. With `ends` it lets go of them, so they end by themselves when it is
    /// gone. Without, it goes on until the picture has changed.
    #[cfg(feature = "audio")]
    fn fade_sounds_out(&mut self, seconds: f32, ends: bool) {
        /// At once would click.
        const LEAST: f32 = 0.05;
        let seconds = seconds.max(LEAST);
        horizon_audio::fade_sounds_out(&mut self.world, seconds, ends);
        #[cfg(feature = "nanite")]
        self.sounds3d.fade_out(seconds, ends);
    }
}
#[derive(Default)]
pub struct SceneManager {
    layers: Vec<Layer>,
    persistent: HashMap<TypeId, Layer>,
    /// Whether the program lets a scene wait for its first 3D picture, see
    /// [`StartWithRenderer3D`](crate::scene3d::StartWithRenderer3D).
    #[cfg(feature = "nanite")]
    starts_with_3d: bool,
    fade: Option<Fade>,
    /// The scene [`SceneCommands::preload`] set up ahead.
    preloaded: Option<Layer>,
    /// Whether the frame's transition is the engine's, so it is taken off again.
    transition_owned: bool,
    /// Seconds over which the sounds of a scene go out that is let go of.
    sounds_go: f32,
    pub commands: SceneCommands,
    pub paused: bool,
    single_step: bool,
    /// Whether the game was paused when a step was held, see [`SceneCommands::hold_step`].
    held: Option<bool>,
    pub generation: u64,
}
impl SceneManager {
    pub fn depth(&self) -> usize {
        self.layers.len().saturating_sub(1)
    }
    pub fn can_pop(&self) -> bool {
        self.layers.len() > 1
    }
    pub fn active<T: Scene>(&self) -> Option<&T> {
        (&*self.layers.last()?.scene as &dyn Any).downcast_ref()
    }
    pub fn active_mut<T: Scene>(&mut self) -> Option<&mut T> {
        (&mut *self.layers.last_mut()?.scene as &mut dyn Any).downcast_mut()
    }
    pub fn world(&self) -> Option<&World> {
        Some(&self.layers.last()?.world)
    }
    pub fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.layers.last_mut()?.world)
    }
    pub fn time(&self) -> f64 {
        self.layers.last().map_or(0., |s| s.time)
    }
    pub fn is_transitioning(&self) -> bool {
        self.fade.is_some()
    }
    pub fn step(&mut self) {
        self.paused = true;
        self.single_step = true;
    }
    /// Whether a script is stopped in the middle of a step, see [`SceneCommands::hold_step`].
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }
    /// Goes on after [`SceneCommands::hold_step`], with one step however long the game was held.
    pub fn release(&mut self) {
        if let Some(paused) = self.held.take() {
            self.paused = paused;
            self.single_step = true;
            self.commands.request_frame();
        }
    }
}

/// The input of a step that is made behind a loading screen: the pointer is where it is, and nothing is pressed.
fn without_presses(input: &InputState) -> InputState {
    let mut nothing = input.clone();
    nothing.push(InputEvent::Focus(false));
    let pads: Vec<_> = nothing.gamepads.connected().map(|pad| pad.id).collect();
    for id in pads {
        nothing.push(InputEvent::GamepadState { id, state: Default::default() });
    }
    nothing.end_frame();
    nothing.focused = input.focused;
    nothing
}

// The engine alone keeps a registration alive. A worker that copied its
// callback before detach cannot mark the next registration as pending.
struct WorkWake {
    pending: AtomicBool,
    signal: PumpWaker,
}

impl WorkWake {
    fn callback(self: &Arc<Self>) -> PumpWaker {
        let weak = Arc::downgrade(self);
        Arc::new(move || {
            if let Some(wake) = weak.upgrade()
                && !wake.pending.swap(true, Ordering::AcqRel)
            {
                (wake.signal)();
            }
        })
    }
}

pub struct GameEngine {
    pub config: EngineConfig,
    pub scenes: SceneManager,
    pub input: InputState,
    #[cfg(feature = "nanite")]
    graphics_window: Option<Box<crate::graphics_menu::quality::GraphicsWindow3D>>,
    haptics: haptics::Gestures,
    control_click: crate::keys::ControlClick,
    past_edge: crate::keys::PastEdge,
    /// Files are dragged over the window.
    files_held: bool,
    layout: crate::keys::Layout,
    pub resources: Resources,
    pub time_scale: f32,
    pub total_time: f64,
    pub runtime: f64,
    /// When the log heard last what the decoded sounds take, and how many bytes that were.
    #[cfg(all(feature = "assets", feature = "audio"))]
    sounds_told: (f64, usize),
    viewport: Rect,
    /// Physical pixels for one unit of the viewport: the display's scale times
    /// `interface_scale`.
    scale_factor: f32,
    interface_scale: f32,
    /// The window's size in physical pixels.
    pub(crate) physical: [u32; 2],
    frame: Frame,
    inactive: InputState,
    physics: FixedStepAccumulator,
    /// The next frame shows the same moment once more, see [`tick_still`](Self::tick_still).
    stands_still: bool,
    /// Seconds of all frames but those that waited for shaders and meshes.
    loaded_time: f64,
    /// Faces of light probes that such a frame draws. With [`Just`](crate::scene3d::Faces::Just) a scene that begins has no cover either.
    #[cfg(feature = "nanite")]
    pub(crate) still_faces: crate::scene3d::Faces,
    /// Whether a frame may be drawn again, as in a film.
    #[cfg(feature = "nanite")]
    pub(crate) redraw: crate::render3d::Redraw,
    /// A file was changed since the last [`takes_new_files`](Self::takes_new_files).
    #[cfg(feature = "nanite")]
    has_new_files: bool,
    /// The next frame ends a sleep of an application at the time it asked for, and all of that time has passed for it.
    pub(crate) slept_until_asked: bool,
    /// The next tick ends where drawing would begin, see [`look`](Self::look).
    only_looks: bool,
    /// Whether the last frame was held because its 3D scene isn't whole yet.
    pub(crate) waited: bool,
    /// Pending surface growth / plant jobs from the last 3D extraction, and whether a worker is computing them.
    #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
    preparing_3d: (u32, bool),
    /// The loading screen of a 3D scene that is whole now, and for how many more seconds it fades out over it.
    #[cfg(feature = "nanite")]
    loading_ends: Option<(Box<crate::loading::progress::Progress>, f32)>,
    /// Seconds of the game that were made behind the cover of a scene and that no frame has shown yet.
    ahead: f32,
    /// Whether the first step of a scene was made behind its cover, and that is still there. And for how many seconds that was so.
    unseen: bool,
    #[cfg(all(feature = "nanite", feature = "audio"))]
    unheard: f64,
    /// Seconds between two pictures of the display, while it holds the game back and pictures shall follow it.
    pub(crate) refresh: Option<f64>,
    even: crate::even::EvenPicture,
    /// How far whoever listens is under water, and what the mixer was told of it.
    #[cfg(all(feature = "nanite", feature = "audio"))]
    under_water: [f32; 2],
    /// Seconds that the last picture shows the world later than the game is, and the steps of the physics before it.
    pub(crate) last_later: f64,
    pub(crate) last_steps: usize,
    pub(crate) update_us: [u32; 9],
    pub(crate) capture: Schedule,
    #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
    film_sound: Option<crate::film_sound::FilmSound>,
    pub(crate) loops: Option<LoopLog>,
    /// Frame stage timings and the stats the hosts and services supply, for the
    /// performance overlay (`PerformanceOverlay::update_engine`). The host opens and
    /// closes each frame around [`GameEngine::tick`] and presenting it, the engine
    /// times its own stages inside.
    pub diagnostics: Arc<EngineDiagnostics>,
    /// How long one frame spends pumping work schedulers, as in
    /// [`WorkPump::pump_budgeted`]. Callbacks always run, the work yields at the budget.
    pub pump_budget: Duration,
    simulation: Arc<SimulationContext>,
    work_wake: Option<Arc<WorkWake>>,
    pumps: Vec<Arc<dyn WorkPump>>,
    #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
    waker: Option<PumpWaker>,
    script: Option<ScriptPlayer>,
    /// Reads the keys into a gamepad of their own when set, before scenes read input.
    pub keyboard_pad: Option<KeyboardGamepad>,
    /// What the host's display, bounds, backdrop and clipboard services start from.
    pub desktop: crate::desktop::DesktopConfig,
    /// The clear colour the host wants instead of the config's (a translucent backdrop clears to nothing).
    pub(crate) clear_override: Option<Color>,
}
impl Default for GameEngine {
    fn default() -> Self {
        Self::new(EngineConfig::default())
    }
}
fn steps_of(config: &EngineConfig) -> FixedStepAccumulator {
    FixedStepAccumulator::new(1. / config.physics_hz.max(1) as f64).with_max_steps(config.max_catch_up.max(1))
}

impl GameEngine {
    pub fn new(config: EngineConfig) -> Self {
        Self::new_with_render_scale(config, None)
    }

    /// Resolve configured scale and platform defaults once, before scene setup.
    /// Later menu changes, scene transitions and surface recovery do not re-read overrides.
    pub fn new_with_render_scale(
        config: EngineConfig,
        configured: Option<crate::presentation::RenderScaleChoice>,
    ) -> Self {
        let choice = crate::presentation::RenderScaleEnvironment::startup(
            configured,
            cfg!(any(target_os = "android", target_os = "ios")),
            &config.window.title,
            crate::desktop::display::env_var,
            |message| crate::capture::log(&message),
        );
        let [w, h] = config.window.size;
        let physics = steps_of(&config);
        let mut inactive = InputState::default();
        inactive.focused = false;
        let mut resources = Resources::default();
        let diagnostics = Arc::new(EngineDiagnostics::new(60.));
        let simulation = SimulationContext::new();
        resources.insert(simulation.clone());
        resources.insert(diagnostics.clone());
        resources.insert(crate::core::logging::logger());
        resources.insert(FramePolicy::default());
        #[cfg(feature = "assets")]
        resources.insert(crate::content::localization::Localization::new());
        Self {
            config,
            scenes: SceneManager::default(),
            input: InputState::default(),
            #[cfg(feature = "nanite")]
            graphics_window: None,
            haptics: haptics::Gestures::new(),
            control_click: Default::default(),
            past_edge: Default::default(),
            files_held: false,
            layout: Default::default(),
            resources,
            time_scale: 1.,
            total_time: 0.,
            runtime: 0.,
            #[cfg(all(feature = "assets", feature = "audio"))]
            sounds_told: (0., 0),
            viewport: Rect::new(0., 0., w as f32, h as f32),
            scale_factor: 1.,
            interface_scale: 1.,
            physical: [w, h],
            frame: Frame {
                presentation: Presentation2D::default().with_scale_choice(choice),
                ..Default::default()
            },
            inactive,
            physics,
            stands_still: false,
            loaded_time: 0.0,
            #[cfg(feature = "nanite")]
            still_faces: Default::default(),
            #[cfg(feature = "nanite")]
            redraw: Default::default(),
            #[cfg(feature = "nanite")]
            has_new_files: false,
            #[cfg(feature = "nanite")]
            loading_ends: None,
            slept_until_asked: false,
            only_looks: false,
            waited: false,
            #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
            preparing_3d: (0, false),
            ahead: 0.,
            unseen: false,
            #[cfg(all(feature = "nanite", feature = "audio"))]
            unheard: 0.,
            refresh: None,
            even: Default::default(),
            #[cfg(all(feature = "nanite", feature = "audio"))]
            under_water: Default::default(),
            last_later: 0.,
            last_steps: 0,
            update_us: [0; 9],
            capture: Schedule::new(CaptureOptions::default()),
            #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
            film_sound: None,
            loops: None,
            diagnostics,
            pump_budget: Duration::from_millis(4),
            simulation,
            work_wake: None,
            pumps: Vec::new(),
            #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
            waker: None,
            script: None,
            keyboard_pad: None,
            desktop: crate::desktop::DesktopConfig::default(),
            clear_override: None,
        }
        .with_capture(CaptureOptions::from_env())
        .with_input_script_from_environment()
    }
    /// Plays an input script into the game's input from the next frame on, honoring
    /// its `quit`. [`GameEngine::new`] starts the one `HORIZON_INPUT_SCRIPT` names.
    pub fn with_input_script(mut self, script: InputScript) -> Self {
        self.script = Some(ScriptPlayer::new(script));
        self
    }
    /// Where a script is not given in code, the one the environment names (a path, not
    /// on the web, which has no environment).
    fn with_input_script_from_environment(mut self) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        match InputScript::from_environment() {
            Some(Ok((script, problems))) => {
                for problem in problems {
                    eprintln!("[Input] {problem}");
                }
                self.script = Some(ScriptPlayer::new(script));
            }
            Some(Err(error)) => eprintln!("[Input] Can't read the input script: {error}"),
            None => {}
        }
        self
    }
    /// The script being played, if any.
    pub fn input_script(&self) -> Option<&ScriptPlayer> {
        self.script.as_ref()
    }
    /// Has the keys stand in for a gamepad, see [`KeyboardGamepad`].
    pub fn with_keyboard_gamepad(mut self) -> Self {
        self.keyboard_pad = Some(KeyboardGamepad::new());
        self
    }
    /// Has the engine run a work scheduler's completion callbacks (and, where there
    /// are no threads, its work) once every frame, and wake the window when
    /// something is queued for it. `Arc<WorkScheduler>` is one.
    pub fn add_work_pump(&mut self, pump: Arc<dyn WorkPump>) {
        if self.pumps.iter().any(|other| Arc::ptr_eq(other, &pump)) {
            return;
        }
        if let Some(wake) = &self.work_wake {
            let signal = wake.callback();
            pump.set_waker(Some(signal.clone()));
            if pump.has_pending() {
                signal();
            }
        }
        self.pumps.push(pump);
    }

    /// Detach without cancelling the scheduler or draining its queued callbacks.
    pub fn remove_work_pump(&mut self, pump: &Arc<dyn WorkPump>) -> bool {
        let Some(index) = self.pumps.iter().position(|other| Arc::ptr_eq(other, pump)) else {
            return false;
        };
        self.pumps.remove(index).set_waker(None);
        if let Some(wake) = &self.work_wake {
            self.set_work_waker(Some(wake.signal.clone()));
        }
        true
    }

    /// The same queue is available to scenes as an Arc<SimulationContext> resource.
    pub fn simulation_context(&self) -> Arc<SimulationContext> {
        self.simulation.clone()
    }

    /// Includes completions without callbacks, which can change visible work state.
    pub fn pumps_pending(&self) -> bool {
        self.work_wake
            .as_ref()
            .is_some_and(|wake| wake.pending.load(Ordering::Acquire))
            || self.simulation.has_pending()
            || self.pumps.iter().any(|pump| pump.has_pending())
    }

    /// Install a nonblocking event-loop signal. Pass None while suspended.
    /// The host rechecks pumps_pending on receipt, as a queued signal can be stale.
    pub fn set_work_waker(&mut self, signal: Option<PumpWaker>) {
        self.work_wake = signal.map(|signal| {
            Arc::new(WorkWake {
                signal,
                pending: AtomicBool::new(false),
            })
        });
        let callback = self.work_wake.as_ref().map(WorkWake::callback);
        self.simulation.set_waker(callback.clone());
        for pump in &self.pumps {
            pump.set_waker(callback.clone());
        }
        if let Some(callback) = callback
            && self.pumps_pending()
        {
            callback();
        }
    }

    #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
    pub(crate) fn set_waker(&mut self, waker: PumpWaker) {
        self.waker = Some(waker);
    }
    /// Sets what an unattended run asks for: pictures at a time, leaving, vsync
    /// and loop statistics. [`GameEngine::new`] starts from the `HORIZON_*`
    /// environment, this replaces it.
    pub fn with_capture(mut self, options: CaptureOptions) -> Self {
        if let Some(vsync) = options.vsync {
            self.config.window.vsync = vsync;
        }
        if let Some(size) = options.window_size {
            self.config.window.size = size;
        }
        self.loops = options.log_loops_every.map(LoopLog::new);
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        {
            let path = options.film_sound.clone();
            if path.is_some() && options.frame_time.is_none() {
                crate::core::log_warning!("HORIZON_FILM_SOUND requires HORIZON_FRAME_TIME.");
            }
            self.film_sound = path.filter(|_| options.frame_time.is_some()).map(crate::film_sound::FilmSound::new);
        }
        self.capture = Schedule::new(options);
        self
    }
    /// The queue that opens, moves and closes secondary windows, once the host runs.
    /// Scenes reach it as the `SecondaryWindowQueue` resource.
    pub fn secondary_windows(&self) -> Option<&crate::secondary::SecondaryWindowQueue> {
        self.resources.get()
    }
    // A comparison of two fixed-step takes must not count the time
    // spent waiting for pipelines and meshes as part of the flight.
    fn capture_clock(&self) -> f64 {
        #[cfg(feature = "nanite")]
        let use_scene = crate::render3d::trial::SCENE_CLOCK.on();
        #[cfg(not(feature = "nanite"))]
        let use_scene = false;
        self.capture_time(use_scene)
    }

    fn capture_time(&self, use_scene: bool) -> f64 {
        if use_scene && self.capture.options().frame_time.is_some() {
            self.loaded_time
        } else {
            self.runtime
        }
    }

    /// Next screenshot or quit time, in seconds from the start of the run.
    pub fn capture_deadline(&self) -> Option<f64> {
        if self.scenes.commands.exit {
            None
        } else {
            self.capture.deadline().map(|t| t + (self.runtime - self.capture_clock()))
        }
    }
    pub fn capture_options(&self) -> &CaptureOptions {
        self.capture.options()
    }
    /// Whether the frames mix the sound themselves, so that no device may.
    #[cfg(feature = "audio")]
    pub(crate) fn films_sound(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.film_sound.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    pub fn viewport(&self) -> Rect {
        self.viewport
    }
    /// Where the part of a layout is that has this name or says this, in the scene on top.
    pub fn part_of_a_layout(&self, says: &str) -> Option<Rect> {
        self.scenes.layers.last()?.scene.part_of_a_layout(self.viewport, says)
    }
    /// What can be clicked in the layouts of the scene on top. None while it shows none.
    pub fn parts_to_click(&self) -> Option<Vec<String>> {
        self.scenes.layers.last()?.scene.parts_to_click()
    }
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }
    /// `scale_factor` is the display's own; the interface size is applied on top of it.
    pub fn resize(&mut self, physical: [u32; 2], scale_factor: f32) {
        let scale_factor = if scale_factor.is_finite() && scale_factor > 0. {
            scale_factor
        } else {
            1.
        } * self.interface_scale;
        self.physical = physical;
        if self.scale_factor != scale_factor {
            self.input.reset_pointer_origin();
            self.scenes.commands.shown_ime_area = None;
            self.scale_factor = scale_factor;
        }
        self.viewport = Rect::from_min_size(
            Vec2::ZERO,
            Vec2::new(physical[0] as f32, physical[1] as f32) / self.scale_factor,
        );
    }
    pub fn start(&mut self, scene: impl Scene) {
        self.scenes.fade = None;
        self.scenes.commands.pending.clear();
        self.scenes.commands.exit = false;
        let locale = game_locale(&self.resources);
        crate::ui::localization::with_game(locale, || self.apply(Change::Reset(Box::new(scene))));
    }
    pub fn set_scene(&mut self, scene: impl Scene) {
        self.scenes.commands.set_scene(scene)
    }
    /// Sets how the pipeline presents frames, from the next one on.
    pub fn set_presentation(&mut self, presentation: Presentation2D) {
        self.frame.presentation = presentation;
    }
    pub fn exit(&mut self) {
        self.scenes.commands.exit()
    }
    pub fn exiting(&self) -> bool {
        self.scenes.commands.exit
    }
    /// Process one queued close after the frame, as the window host does.
    /// A veto consumes this request and leaves the engine running.
    pub fn process_close_request(&mut self) {
        if std::mem::take(&mut self.scenes.commands.close) && self.close_requested() {
            self.exit();
        }
    }

    pub fn close_requested(&mut self) -> bool {
        let index = self.scenes.depth();
        if self.scenes.layers.is_empty() {
            return true;
        }
        self.scenes.commands.close_veto = false;
        let (scene, mut ctx) = self.context_at(index, false);
        let allow = scene.close_requested(&mut ctx);
        allow && !self.scenes.commands.close_veto
    }
    /// Whether files are dragged over the window or let go there, which hides the moves of the pointer from it.
    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) fn asks_for_the_pointer(&self, event: &winit::event::WindowEvent) -> bool {
        use winit::event::WindowEvent;
        match event {
            WindowEvent::HoveredFile(_) | WindowEvent::DroppedFile(_) => true,
            WindowEvent::RedrawRequested => self.files_held,
            _ => false,
        }
    }
    pub fn file_hovered(&mut self, path: Option<std::path::PathBuf>) {
        self.files_held = path.is_some();
        let _gesture = haptics::Scope::enter(self.input.focused && path.is_some());
        let index = self.scenes.depth();
        if self.scenes.layers.is_empty() {
            return;
        }
        let (scene, mut ctx) = self.context_at(index, false);
        scene.file_hovered(&mut ctx, path);
    }
    pub fn files_opened(&mut self, paths: Vec<std::path::PathBuf>) {
        let index = self.scenes.depth();
        if paths.is_empty() || self.scenes.layers.is_empty() {
            return;
        }
        let (scene, mut ctx) = self.context_at(index, false);
        scene.files_opened(&mut ctx, paths);
    }
    pub fn file_dropped(&mut self, path: std::path::PathBuf) {
        self.files_held = false;
        let index = self.scenes.depth();
        if self.scenes.layers.is_empty() {
            return;
        }
        let (scene, mut ctx) = self.context_at(index, false);
        scene.file_dropped(&mut ctx, path);
    }
    pub fn file_dropped_data(&mut self, name: String, data: Vec<u8>) {
        let index = self.scenes.depth();
        if self.scenes.layers.is_empty() {
            return;
        }
        let (scene, mut ctx) = self.context_at(index, false);
        scene.file_dropped_data(&mut ctx, name, data);
    }
    /// Tells the scene on top what the desktop services did or saw: a clipboard read
    /// that finished, a dialog answered, the monitors or the theme changing.
    pub fn desktop_event(&mut self, event: &crate::desktop::DesktopEvent) {
        let index = self.scenes.depth();
        if self.scenes.layers.is_empty() {
            return;
        }
        let (scene, mut ctx) = self.context_at(index, false);
        scene.desktop_event(&mut ctx, event);
    }
    pub fn push_input(&mut self, event: InputEvent) {
        self.input.push_at(self.runtime, event)
    }
    /// Types for a test, through the code a window's keyboard and input method events take.
    /// A paste it asks for is not answered; push `InputEvent::Paste` for that.
    pub fn push_typed(&mut self, typed: crate::Typed<'_>) {
        crate::keys::route_typed(typed, &mut self.input, self.runtime);
    }
    /// The scene on top, when it is a `T`.
    pub fn top_scene_mut<T: Scene>(&mut self) -> Option<&mut T> {
        let layer = self.scenes.layers.last_mut()?;
        (layer.scene.as_mut() as &mut dyn std::any::Any).downcast_mut()
    }
    pub fn frame(&self) -> &Frame {
        &self.frame
    }
    /// For a host that has no window and wants to sleep as one does: how long until the scene is to be drawn again, or `None`
    /// if it waits for somebody to do something. It says so once.
    pub fn take_next_frame(&mut self) -> Option<Duration> {
        let commands = &mut self.scenes.commands;
        let timed = commands.next_frame.take();
        let frames = std::mem::take(&mut commands.frames_requested) > 0;
        let smooth = std::mem::take(&mut commands.ui_smooth);
        let paced = commands.pacing.take().is_some_and(|pacing| pacing != FramePacing::OnDemand);
        let moves = crate::ui::motion::has_active_motion();
        if frames || smooth || paced || moves || self.pumps_pending() { Some(Duration::ZERO) } else { timed }
    }

    /// Whether the next frame may be simulated while this one is rendered, as far as the game is concerned.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wants_ahead(&self) -> bool {
        let commands = &self.scenes.commands;
        self.config.simulate_ahead
            && commands.simulate_ahead.unwrap_or(true)
            // A debugger, or somebody who looks at the past, sees each frame before the next one is made.
            && !self.scenes.paused
            && !commands.rests
            && self.may_draw_apart()
    }
    /// Whether frames may be rendered on another thread. Frames at set times show just that time, and the host draws them itself.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn may_draw_apart(&self) -> bool {
        self.capture.options().frame_time.is_none() && !self.capture.awaits_pictures()
    }
    /// Counts up when the game goes to another moment or another scene. Older frames have nothing to do with the newer ones then.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn moment(&self) -> u64 {
        self.scenes.generation + self.scenes.commands.jumps
    }
    /// Whether the renderer measures the steps of a frame.
    #[cfg(feature = "nanite")]
    pub(crate) fn times_steps(&self) -> bool {
        let time = |pipeline: &crate::scene3d::Pipeline3D| pipeline.time_steps;
        self.capture_options().time_steps || self.resources.get().is_some_and(time)
    }
    pub(crate) fn clear_scale_sample(&mut self) {
        self.frame.presentation.render_scale.gpu_frame_ms = None;
    }

    fn context_at(&mut self, index: usize, suspended: bool) -> (&mut dyn Scene, SceneContext<'_>) {
        let layer = &mut self.scenes.layers[index];
        (
            &mut *layer.scene,
            SceneContext {
                world: &mut layer.world,
                resources: &mut self.resources,
                input: if suspended {
                    &self.inactive
                } else {
                    &self.input
                },
                commands: &mut self.scenes.commands,
                viewport: self.viewport,
                scale_factor: self.scale_factor,
                time: layer.time,
                runtime: self.runtime,
                suspended,
                can_return: index > 0,
            },
        )
    }
    /// Lets go of all scenes, as at the end of the program. Only whoever ticks the engine himself calls it.
    pub fn finish_scenes(&mut self) {
        self.scenes.sounds_go = 0.;
        while let Some(layer) = self.scenes.layers.pop() {
            self.retire(layer);
        }
        self.scenes.preloaded = None;
        self.scenes.persistent.clear();
    }
    fn retire(&mut self, mut layer: Layer) {
        let key = (*layer.scene).type_id();
        let mut ctx = SceneContext {
            world: &mut layer.world,
            resources: &mut self.resources,
            input: &self.inactive,
            commands: &mut self.scenes.commands,
            viewport: self.viewport,
            scale_factor: self.scale_factor,
            time: layer.time,
            runtime: self.runtime,
            suspended: false,
            can_return: false,
        };
        if layer.scene.persistent() {
            layer.scene.on_left(&mut ctx);
            self.scenes.persistent.insert(key, layer);
        } else {
            layer.scene.on_retired(&mut ctx);
            #[cfg(feature = "audio")]
            layer.fade_sounds_out(self.scenes.sounds_go, true);
        }
    }
    /// A layer for a scene, with the assets it loads kept in its world (C# `Scene.Assets`)
    /// when the engine has [`Assets2D`](crate::assets2d::Assets2D) as a resource.
    fn new_layer(&self, scene: Box<dyn Scene>) -> Layer {
        #[allow(unused_mut)]
        let mut layer = Layer::new(scene);
        #[cfg(feature = "nanite")]
        crate::components3d::SoftBodyMotion3D::set_enabled(&mut layer.world, self.config.soft_motion);
        #[cfg(feature = "assets")]
        if let Some(assets) = self.resources.get::<crate::assets2d::Assets2D>() {
            crate::assets2d::SceneAssets::install(&mut layer.world, assets, layer.scene.name());
        }
        layer
    }
    fn push_layer(&mut self, layer: Layer, below: SceneBelow) {
        if !self.scenes.layers.is_empty() {
            let index = self.scenes.depth();
            self.scenes.layers[index].below = below;
            let (scene, mut ctx) = self.context_at(index, true);
            scene.on_suspended(&mut ctx);
        }
        self.scenes.layers.push(layer);
    }
    /// The scene set up ahead, if it is a `key`.
    fn take_preloaded(&mut self, key: TypeId) -> Option<Layer> {
        let layer = self.scenes.preloaded.take()?;
        if (*layer.scene).type_id() == key {
            Some(layer)
        } else {
            self.scenes.preloaded = Some(layer);
            None
        }
    }
    /// Sets up the scene [`SceneCommands::preload`] asked for, at the start of a
    /// frame with the simulation standing still. Whatever was set up ahead before is let go of.
    fn preload_now(&mut self) {
        let Some(scene) = self.scenes.commands.to_preload.take() else {
            return;
        };
        if let Some(old) = self.scenes.preloaded.take()
            && old.scene.persistent()
        {
            self.scenes.persistent.insert((*old.scene).type_id(), old);
        }
        let mut layer = self.new_layer(scene);
        let mut ctx = SceneContext {
            world: &mut layer.world,
            resources: &mut self.resources,
            input: &self.inactive,
            commands: &mut self.scenes.commands,
            viewport: self.viewport,
            scale_factor: self.scale_factor,
            time: 0.,
            runtime: self.runtime,
            suspended: false,
            can_return: false,
        };
        layer.scene.initialize(&mut ctx);
        ctx.world.initialize_all();
        self.scenes.preloaded = Some(layer);
    }
    fn prepare_replacement(&mut self, replacement: Replacement, dt: f32) -> Option<Layer> {
        let Replacement {
            scene,
            prepare,
            rejected,
        } = replacement;
        let mut layer = self.new_layer(scene);
        let mut commands = SceneCommands {
            preparing: true,
            ..Default::default()
        };
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
                let mut ctx = SceneContext {
                    world: &mut layer.world,
                    resources: &mut self.resources,
                    input: &self.inactive,
                    commands: &mut commands,
                    viewport: self.viewport,
                    scale_factor: self.scale_factor,
                    time: 0.,
                    runtime: self.runtime,
                    suspended: false,
                    can_return: self.scenes.can_pop(),
                };
                let scene = &mut layer.scene;
                scene.initialize(&mut ctx);
                ctx.commands.check_preparation()?;
                ctx.world.initialize_all();
                for _ in 0..8 {
                    scene.update(&mut ctx, dt);
                    ctx.commands.check_preparation()?;
                    ctx.world.update(dt);
                    scene.fixed_update(&mut ctx, dt);
                    ctx.commands.check_preparation()?;
                    ctx.world.fixed_update(dt);
                    if scene.interpolates() {
                        ctx.world.capture_transforms();
                        scene.fixed_step_captured(&mut ctx);
                    }
                    let mut frame = Frame {
                        viewport: ctx.viewport,
                        scale_factor: ctx.scale_factor,
                        dt,
                        time: self.runtime,
                        interpolation: 1.,
                        clear_color: self.config.clear_color,
                        ..Default::default()
                    };
                    ctx.commands.unfinished = false;
                    ctx.commands.warmup = true;
                    scene.draw(&mut ctx, &mut frame);
                    if !scene.draws_world() {
                        ctx.world.draw(&mut frame);
                    }
                    ctx.commands.warmup = false;
                    ctx.commands.check_preparation()?;
                    if !ctx.commands.unfinished {
                        break;
                    }
                }
                prepare(&mut ctx)?;
                ctx.commands.check_preparation()
            }))
            .unwrap_or_else(|panic| {
                Err(panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "scene preparation panicked".into()))
            });
        drop(commands);
        if let Err(error) = result {
            drop(layer);
            rejected(error);
            None
        } else {
            Some(layer)
        }
    }
    fn say_replacing(&mut self) {
        if !self.scenes.layers.is_empty() {
            let (scene, mut ctx) = self.context_at(self.scenes.depth(), false);
            scene.on_replacing(&mut ctx);
        }
    }
    fn apply(&mut self, change: Change) {
        self.apply_timed(change, 0.);
    }
    fn apply_timed(&mut self, change: Change, dt: f32) {
        let mut previous = None;
        let mut reset_layers = Vec::new();
        let mut returned = false;
        let mut popped = false;
        // A scene set up ahead has been initialized, and must not be again.
        let mut ready = false;
        match change {
            Change::Safe(replacement) => {
                let Some(layer) = self.prepare_replacement(replacement, dt) else {
                    return;
                };
                ready = true;
                previous = self.scenes.layers.pop();
                self.scenes.layers.push(layer);
            }
            Change::Pop => {
                if !self.scenes.can_pop() {
                    return;
                }
                previous = self.scenes.layers.pop();
                self.scenes.layers.last_mut().unwrap().below = SceneBelow::Running;
                popped = true;
            }
            Change::Push(scene, below) => {
                let layer = self.new_layer(scene);
                self.push_layer(layer, below)
            }
            Change::PushPreloaded(key, below) => {
                let Some(layer) = self.take_preloaded(key) else {
                    return;
                };
                ready = true;
                self.push_layer(layer, below);
            }
            Change::Restore(key) => {
                let Some(layer) = self.scenes.persistent.remove(&key) else {
                    return;
                };
                previous = self.scenes.layers.pop();
                self.scenes.layers.push(layer);
                returned = true;
            }
            Change::Reset(scene) => {
                self.say_replacing();
                // Keep assets shared with the new scene alive until it has finished setup.
                reset_layers = std::mem::take(&mut self.scenes.layers);
                let layer = self.new_layer(scene);
                self.scenes.layers.push(layer);
            }
            Change::Replace(scene) => {
                self.say_replacing();
                previous = self.scenes.layers.pop();
                let layer = self.new_layer(scene);
                self.scenes.layers.push(layer);
            }
            Change::ReplacePreloaded(key) => {
                let Some(layer) = self.take_preloaded(key) else {
                    return;
                };
                ready = true;
                previous = self.scenes.layers.pop();
                self.scenes.layers.push(layer);
            }
            Change::Within(change) => {
                if !self.scenes.layers.is_empty() {
                    let (_, mut ctx) = self.context_at(self.scenes.depth(), false);
                    change(&mut ctx);
                }
                return;
            }
        }
        self.scenes.generation += 1;
        self.physics.reset();
        // Before the scene initializes, so it finds the mixer and listener in its world.
        crate::sound::sync_scene_audio(self);
        let (scene, mut ctx) = self.context_at(self.scenes.depth(), false);
        if popped {
            scene.on_resumed(&mut ctx)
        } else if returned {
            scene.on_returned(&mut ctx)
        } else if !ready {
            scene.initialize(&mut ctx);
            ctx.world.initialize_all();
        }
        scene.on_shown(&mut ctx);
        #[cfg(feature = "nanite")]
        self.wait_for_next_3d();
        for layer in reset_layers.into_iter().rev() {
            self.retire(layer);
        }
        if let Some(previous) = previous {
            self.retire(previous)
        }
    }
    /// Takes the next scene change and moves the one in progress along. A change
    /// through a transition covers the old scene first, the swap is made at the
    /// start of the tick after the old scene's last frame (see [`Step`]).
    fn changes(&mut self, dt: f32) {
        let ahead = self.scenes.commands.ahead.take();
        if self.scenes.fade.is_none()
            && let Some((change, transition)) = self.scenes.commands.pending.pop_front()
        {
            self.scenes.sounds_go = transition.as_ref().map_or(0., |transition| transition.spec.out_time + transition.spec.in_time);
            match transition {
                Some(transition) if !self.scenes.layers.is_empty() => {
                    let spec = transition.spec;
                    // They begin to go with the picture, and are gone when the new one is there.
                    #[cfg(feature = "audio")]
                    if spec.out_time > 0. {
                        let last = self.scenes.depth();
                        let first = match &change {
                            Change::Reset(_) => 0,
                            Change::Replace(_) => last,
                            _ => last + 1,
                        };
                        for layer in self.scenes.layers[first..].iter_mut().filter(|layer| !layer.scene.persistent()) {
                            layer.fade_sounds_out(self.scenes.sounds_go, false);
                        }
                    }
                    self.scenes.fade = Some(Fade {
                        change: Some(change),
                        ahead: false,
                        spec,
                        step: if spec.out_time > 0. {
                            Step::Covering
                        } else {
                            Step::LastFrame
                        },
                        elapsed: 0.,
                    });
                }
                // Nothing to cover up: the first scene comes out from under the cover.
                Some(transition) => {
                    self.apply(change);
                    self.scenes.fade = Some(Fade {
                        change: None,
                        ahead: false,
                        spec: transition.spec,
                        step: Step::Holding,
                        elapsed: 0.,
                    });
                }
                None => self.apply_timed(change, dt),
            }
        }
        if self.scenes.fade.is_none()
            && let Some(SceneTransition { spec }) = ahead
        {
            let step = if spec.out_time > 0. { Step::Covering } else { Step::LastFrame };
            self.scenes.fade = Some(Fade { change: None, ahead: true, spec, step, elapsed: 0. });
        }
        if let Some(mut fade) = self.scenes.fade.take() {
            let mut over = false;
            match fade.step {
                Step::Covering => {
                    fade.elapsed += dt;
                    if fade.elapsed >= fade.spec.out_time {
                        fade.step = Step::LastFrame;
                    }
                }
                Step::Swap => {
                    if let Some(change) = fade.change.take() {
                        self.apply(change);
                    }
                    fade.step = if fade.ahead { Step::Running } else { Step::Holding };
                    fade.elapsed = 0.;
                }
                Step::Running => {
                    // The scene is covered already, so the next one can take its place at once.
                    if let Some((change, _)) = self.scenes.commands.pending.pop_front() {
                        self.scenes.sounds_go = fade.spec.in_time;
                        self.apply(change);
                        fade.step = Step::Holding;
                        fade.elapsed = 0.;
                    }
                }
                Step::Uncovering => {
                    fade.elapsed += dt;
                    over = fade.elapsed >= fade.spec.in_time;
                }
                Step::LastFrame | Step::Holding => {}
            }
            if !over {
                self.scenes.fade = Some(fade);
            }
        }
        self.preload_now();
    }
    /// After the scenes were drawn: the old scene's last frame is out, or the new one
    /// has been drawn whole and the cover can come off.
    fn after_draw(&mut self, dt: f32, waits: bool) {
        let unfinished = std::mem::take(&mut self.scenes.commands.unfinished);
        let Some(fade) = &mut self.scenes.fade else {
            return;
        };
        match fade.step {
            Step::LastFrame => fade.step = Step::Swap,
            // Its first 3D picture isn't there yet, and that has a limit of its own.
            Step::Holding if waits => {}
            Step::Holding => {
                if unfinished {
                    fade.elapsed += dt;
                }
                if unfinished && fade.elapsed < Fade::MAX_HOLD {
                    return;
                }
                if fade.spec.in_time > 0. {
                    fade.step = Step::Uncovering;
                    fade.elapsed = 0.;
                } else {
                    self.scenes.fade = None;
                }
            }
            _ => {}
        }
    }

    /// Moves the scripted and keyboard-driven inputs on, before any scene reads input.
    fn drive_input(&mut self, elapsed: f32) {
        #[cfg(feature = "tools")]
        if self.resources.contains::<LocalBridge>() {
            let _ = self.pump_local_bridge();
        }
        #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
        if self.resources.contains::<EditorBridge>() {
            self.dispatch_editor_bridge();
        }
        if let Some(script) = &mut self.script {
            script.advance(elapsed as f64, &mut self.input);
            if script.wants_quit() {
                self.scenes.commands.exit = true;
            }
            if !script.is_finished() {
                // A script plays in time, so the frames it plays in keep coming.
                self.scenes.commands.request_smooth();
            }
        }
        if let Some(pad) = &mut self.keyboard_pad {
            pad.update(&mut self.input);
        }
        if !self.unseen
            && let Some((strength, seconds)) = self.scenes.commands.rumble.take()
            && let Some(id) = self.input.gamepads.last_used().map(|pad| pad.id)
            && let Some(pad) = self.input.gamepads.by_id_mut(id)
        {
            pad.vibrate(strength, strength, seconds);
        }
    }
    /// Runs what finished on other threads, and work that has no thread to run on.
    fn pump_work(&mut self, dt: f32) {
        // Files that changed on disk are noticed, and what was cached from them dropped.
        #[cfg(feature = "assets")]
        if let Some(assets) = self.resources.get::<crate::assets2d::Assets2D>() {
            assets.pump(dt);
        }
        #[cfg(not(feature = "assets"))]
        let _ = dt;
        let mut more = false;
        for pump in &self.pumps {
            more |= pump.pump_budgeted(self.pump_budget).more_pending();
        }
        if more {
            // The queue wasn't emptied inside the budget, carry on next frame.
            self.scenes.commands.request_frames(1);
        }
    }
    /// With `HORIZON_LOG_MEMORY` the log says what the decoded sounds take, whenever that is another number. A minute is 10 to
    /// 12 MB, however small its file is.
    #[cfg(all(feature = "assets", feature = "audio"))]
    fn tell_sounds(&mut self) {
        static WANTED: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var("HORIZON_LOG_MEMORY").is_ok_and(|value| !value.is_empty() && value != "0"));
        if !*WANTED || self.runtime < self.sounds_told.0 + 1.0 {
            return;
        }
        let of_2d = self.resources.get::<crate::assets2d::Assets2D>().map(|assets| assets.decoded_sounds()).unwrap_or_default();
        let sounds = of_2d.iter().map(|sound| &**sound);
        #[cfg(feature = "nanite")]
        let sounds = sounds
            .chain(self.scenes.layers.iter().chain(self.scenes.persistent.values()).flat_map(|layer| layer.sounds3d.decoded()))
            .chain(crate::weather_sound::decoded());
        let mut sizes: Vec<(usize, &str)> = sounds.map(|sound| (size_of_val(sound.samples()), sound.name())).collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let all: usize = sizes.iter().map(|(bytes, _)| bytes).sum();
        let is_other = all != self.sounds_told.1;
        self.sounds_told = (self.runtime, all);
        if let Some((most, name)) = sizes.first().filter(|_| is_other) {
            let mb = |bytes: usize| bytes as f64 / 1e6;
            crate::core::log_info!("[Memory] {} decoded sounds use {:.1} MB. Largest: {name} with {:.1} MB.", sizes.len(), mb(all), mb(*most));
        }
    }

    /// Timers, coroutines and tweens ride on the simulation clock: they stand still
    /// while paused and follow the time scale.
    #[cfg(feature = "effects")]
    fn tick_services(&mut self, scaled: f32) {
        use crate::tween::{TimerScheduler, TweenContext};
        if let Some(timers) = self.resources.get_mut::<TimerScheduler>() {
            timers.update(scaled);
            if timers.active_timer_count() + timers.active_coroutine_count() > 0 {
                self.scenes.commands.request_frames(1);
            }
        }
        if let Some(tweens) = self.resources.get_mut::<TweenContext>() {
            tweens.tick(scaled);
            if tweens.needs_smooth_frame() {
                self.scenes.commands.request_smooth();
            } else if tweens.needs_frame() {
                self.scenes.commands.request_frame();
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn simulated(&mut self, video: Option<crate::video::RealFrame>) {
        if let Some(frame) = video {
            #[cfg(feature = "nanite")]
            if frame.settings.warp != crate::video::WarpMode::Off && self.frame.late_view.is_none()
                && self.graphics_window.as_ref().is_none_or(|window| !window.is_open())
                && self.scenes.commands.has_pointer() && self.input.focused {
                self.frame.late_view = crate::video::LateView::game(self, frame);
            }
            frame.simulated(self);
        }
        self.frame.video = video;
    }

    /// Advance one display frame without a window. Native and browser hosts use
    /// this same path. Feed platform events before calling this method.
    pub fn tick(&mut self, elapsed: f32) -> &Frame {
        let locale = game_locale(&self.resources);
        let h = self
            .resources
            .get::<crate::presentation::DisplayColorStatus>()
            .map_or(1., |status| status.ui_headroom);
        horizon_graphics::UiHdr::with_headroom(h, || {
            crate::ui::localization::with_game(locale, || self.tick_frame(elapsed))
        })
    }

    /// The half of a frame that takes in what came and lets everything follow it. Nothing is drawn. Says whether something in it
    /// wants a frame at once, which is then still to be drawn, so [`take_next_frame`](Self::take_next_frame) says it too.
    ///
    /// It is a net for a window at rest. A thread that has an answer has to wake the window, and one that forgets it would
    /// otherwise not be heard before somebody moves the mouse.
    pub fn look(&mut self, elapsed: f32) -> bool {
        self.only_looks = true;
        self.slept_until_asked = true;
        self.tick(elapsed);
        let commands = &self.scenes.commands;
        commands.next_frame.is_some_and(|after| after.is_zero())
            || commands.frames_requested > 0
            || commands.ui_smooth
            || commands.exit
            || commands.presentation.is_some()
            || commands.pacing.is_some_and(|pacing| pacing != FramePacing::OnDemand)
            || !(commands.captures.is_empty() && commands.pending.is_empty() && commands.surface_requests.is_empty())
    }

    /// A frame that shows the same moment as the last one. Nothing of the game runs, only what was loaded meanwhile comes in.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub(crate) fn tick_still(&mut self) -> &Frame {
        self.stands_still = true;
        self.tick(0.);
        self.stands_still = false;
        &self.frame
    }

    /// Every frame counts as `step` seconds from now on, and mixes the sound that belongs to it. That goes into `sound` as soon as
    /// `capture` says that the film has begun.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub(crate) fn begin_film(&mut self, step: f64, sound: std::path::PathBuf) {
        self.config.max_delta = self.config.max_delta.max(step as f32 * 1.01);
        // As many steps of the physics as fit into a long frame, or the game would be slower than its film.
        let steps = (f64::from(self.config.physics_hz) * step).ceil() as usize + 1;
        self.config.max_catch_up = self.config.max_catch_up.max(steps);
        self.physics = steps_of(&self.config);
        self.capture = Schedule::new(CaptureOptions { frame_time: Some(step), ..Default::default() });
        self.capture.is_before = true;
        #[cfg(feature = "audio")]
        {
            self.film_sound = Some(crate::film_sound::FilmSound::new(sound));
        }
        #[cfg(not(feature = "audio"))]
        let _ = sound;
    }

    /// The scene in 3D that the last frame showed.
    #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
    pub(crate) fn seen_3d(&mut self) -> Option<&crate::scene3d::Extractor3D> {
        let layer = self.layer_in_3d()?;
        Some(&self.scenes.layers[layer].scene3d)
    }

    /// Pending surface growth or plant preparation from the last 3D extraction, and whether a worker is actively running.
    #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
    pub(crate) fn preparing_3d(&self) -> (u32, bool) {
        self.preparing_3d
    }

    /// Puts the files that were changed while the game stands still into its scenes. A world gets them ahead of a tick otherwise, and
    /// shows what was there before until then. Whether some are still being read.
    #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
    pub(crate) fn takes_new_files(&mut self) -> bool {
        if !self.has_new_files {
            return false;
        }
        let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>() else { return false };
        self.has_new_files = meshes.is_renewing();
        for layer in &mut self.scenes.layers {
            meshes.provide_collisions(&mut layer.world);
        }
        self.has_new_files
    }

    /// Lets the 3D scene that comes next in a frame be drawn until it is whole, if the renderer hasn't shown it yet. `false` for one
    /// that it knows, or for a game without any.
    #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
    pub(crate) fn awaits_first_3d(&mut self) -> bool {
        let is_new = self.layer_in_3d().is_some_and(|layer| !self.scenes.layers[layer].scene3d.is_in_renderer());
        if is_new {
            self.resources.insert(crate::scene3d::StartWithRenderer3D::default());
        }
        is_new
    }

    /// Nobody sees the game from now on, so none of its scenes waits for its first frame.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub(crate) fn is_seen_no_more(&mut self) {
        #[cfg(feature = "nanite")]
        {
            self.resources.remove::<crate::scene3d::StartWithRenderer3D>();
            self.scenes.starts_with_3d = false;
        }
    }

    /// Doesn't hold the game any longer because its 3D scene lacks something.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub(crate) fn show_as_it_is(&mut self) {
        #[cfg(feature = "nanite")]
        if self.resources.remove::<crate::scene3d::StartWithRenderer3D>().is_some() {
            self.scenes.starts_with_3d = true;
        }
    }

    /// Takes up an interface size a scene asked for since the last frame.
    fn apply_interface_scale(&mut self) {
        let wanted = self.scenes.commands.interface_scale();
        if wanted != self.interface_scale {
            let display = self.scale_factor / self.interface_scale;
            self.interface_scale = wanted;
            self.resize(self.physical, display);
            self.scenes.commands.shown_ime_area = None;
        }
    }

    /// Install an optional in-game graphics window. Hosts that provide their
    /// own settings keep all shortcuts and inputs unless they opt in.
    #[cfg(feature = "nanite")]
    pub fn set_graphics_window(&mut self, window: Option<crate::graphics_menu::quality::GraphicsWindow3D>) {
        self.release_graphics_input();
        self.graphics_window = window.map(Box::new);
        self.scenes.commands.request_redraw();
    }

    #[cfg(feature = "nanite")]
    pub fn graphics_window(&mut self) -> Option<&mut crate::graphics_menu::quality::GraphicsWindow3D> {
        self.graphics_window.as_deref_mut()
    }

    /// What the next real frame will request from the presentation device.
    pub fn video_settings(&self) -> crate::video::VideoSettings {
        let base = self.resources.get::<crate::video::VideoSettings>().copied().unwrap_or_default();
        #[cfg(feature = "nanite")]
        if let Some(window) = &self.graphics_window {
            return window.preview().current().video(base);
        }
        base
    }

    #[cfg(feature = "nanite")]
    fn release_graphics_input(&mut self) {
        if let Some(window) = &mut self.graphics_window {
            if let Some(restore) = window.restore_grab.take() {
                self.scenes.commands.grab_pointer(restore);
            }
            if std::mem::take(&mut window.added_stats) {
                self.resources.remove::<crate::render3d::Stats3D>();
            }
        }
    }

    #[cfg(feature = "nanite")]
    fn graphics_input(&mut self) -> Option<InputState> {
        let window = self.graphics_window.as_mut()?;
        let modal = window.input(self.viewport, &self.input);
        if window.is_open() {
            if window.restore_grab.is_none() {
                window.restore_grab = Some(self.scenes.commands.grab.unwrap_or(self.scenes.commands.has_pointer()));
                if !self.resources.contains::<crate::render3d::Stats3D>() {
                    self.resources.insert(crate::render3d::Stats3D::default());
                    window.added_stats = true;
                }
            }
            if let Some(support) = self.resources.get::<crate::graphics_menu::quality::GraphicsSupport3D>()
                && window.support() != support
            {
                window.set_support(support.clone());
            }
        } else {
            self.release_graphics_input();
        }
        if modal {
            let held = std::mem::take(&mut self.input);
            self.input.focused = false;
            Some(held)
        } else {
            None
        }
    }

    fn tick_frame(&mut self, elapsed: f32) -> &Frame {
        self.apply_interface_scale();
        let diagnostics = std::sync::Arc::clone(&self.diagnostics);
        let stages = &diagnostics.frames;
        let real = if elapsed.is_finite() { elapsed.max(0.) } else { 0. };
        let elapsed = self.capture.options().frame_time.filter(|_| !self.stands_still).map_or(real, |fixed| fixed as f32);
        self.runtime += elapsed as f64;
        // A window that slept until a time it asked for wakes to all of that time.
        let most = if std::mem::take(&mut self.slept_until_asked) { f32::INFINITY } else { self.config.max_delta.max(0.) };
        let dt = elapsed.min(most);
        let _gesture = haptics::Scope::enter(false);
        stages.time(FrameStage::Input, || self.drive_input(elapsed));
        #[cfg(feature = "nanite")]
        let menu_input = self.graphics_input();
        self.haptics.activate(&self.input);
        stages.time(FrameStage::Pump, || {
            // Re-arm before taking the batch so a nested post wakes the next tick.
            if let Some(wake) = &self.work_wake {
                wake.pending.store(false, Ordering::Release);
            }
            self.simulation.run_pending();
            self.pump_work(dt);
            crate::loading::pump_engine(self);
        });
        self.changes(dt);
        if let Some(hz) = self.scenes.commands.tick_rate.take()
            && hz != self.config.physics_hz
        {
            self.config.physics_hz = hz;
            self.physics = steps_of(&self.config);
        }
        if let Some(paused) = self.scenes.commands.pause_request.take() {
            self.scenes.paused = paused;
        }
        crate::sound::sync_scene_audio(self);
        #[cfg(all(feature = "assets", feature = "audio"))]
        self.tell_sounds();
        let single = std::mem::take(&mut self.scenes.single_step);
        #[cfg(feature = "nanite")]
        // Shaders and meshes take their time however long a film says that a frame is.
        let [waits, begins] = if single { [false; 2] } else { self.waits_for_3d(real) };
        #[cfg(not(feature = "nanite"))]
        let [waits, begins] = [false; 2];
        self.waited = waits;
        if !waits {
            self.loaded_time += elapsed as f64;
        }
        // The first step of a game that starts is made behind its cover. What begins in it is heard and seen once that is gone.
        let single = single || begins;
        #[cfg(feature = "nanite")]
        self.keep_unseen(waits);
        #[cfg(all(feature = "nanite", feature = "audio"))]
        if self.unseen {
            self.unheard += elapsed as f64;
        }
        let unseen = self.unseen;
        let paused = self.scenes.paused || waits || self.stands_still;
        if paused && !single && !self.stands_still {
            // Nothing runs, so nothing is to be covered. There may be a menu.
            self.stop_running_ahead();
        }
        let scaled = if single {
            self.physics.step_seconds() as f32
        } else if paused {
            0.
        } else {
            let delta = dt * self.time_scale.max(0.);
            if delta.is_finite() { delta } else { 0. }
        };
        // Its time comes off the first frames that are seen, so the game is as far in each of them as it would be without it.
        let ahead = if single || paused { 0. } else { self.ahead.min(scaled) };
        self.ahead = if begins { scaled } else { self.ahead - ahead };
        let paused = paused || ahead > 0. && ahead == scaled;
        let scaled = scaled - ahead;
        self.total_time += scaled as f64;
        // A film counts every frame as the same time already, and a frame that was too long for the game is no even one.
        let refresh = self.refresh.filter(|_| dt == elapsed && self.capture.options().frame_time.is_none());
        self.last_later = self.even.next(elapsed as f64, refresh) * self.time_scale.max(0.) as f64;
        self.last_steps = 0;
        let updating = stages.stage(FrameStage::Update);
        // Keep the frame's work together, including all catch-up ticks. The
        // next report's since_last_ms describes the interval starting here.
        let mut parts = [0u32; 9];
        let mut stamp = stages.is_enabled().then(web_time::Instant::now);
        let mut mark = |index: usize| {
            if let Some(last) = &mut stamp {
                let now = web_time::Instant::now();
                parts[index] = parts[index].saturating_add(now.duration_since(*last).as_micros() as u32);
                *last = now;
            }
        };
        let pressed = begins.then(|| {
            let nothing = without_presses(&self.input);
            std::mem::replace(&mut self.input, nothing)
        });
        if !paused || single {
            #[cfg(feature = "effects")]
            self.tick_services(scaled);
            mark(0);
            let lap = Lap::start(&self.loops);
            for i in 0..self.scenes.layers.len() {
                if !self.scenes.layers[i].below.updates() {
                    continue;
                }
                self.scenes.layers[i].time += scaled as f64;
                let (scene, mut ctx) = self.context_at(i, i < self.scenes.depth());
                scene.update(&mut ctx, scaled);
                mark(1);
                ctx.world.update(scaled);
                mark(2);
            }
            lap.record(&mut self.loops, Loop::Update);
            let lap = Lap::start(&self.loops);
            if self.scenes.commands.ahead.is_none() {
                self.stop_running_ahead();
            }
            // Behind the cover of a scene that runs ahead the clock says nothing about its ticks.
            let is_ahead = !single && self.scenes.fade.as_ref().is_some_and(|fade| fade.step == Step::Running);
            let until = is_ahead.then(|| web_time::Instant::now() + Fade::AHEAD);
            let steps = if single {
                1
            } else if is_ahead {
                usize::MAX
            } else {
                self.physics.advance(scaled as f64)
            };
            let share = self.config.fixed_update_budget_share.clamp(0.0, 1.0);
            let fixed_budget = if steps > 1 && !is_ahead && self.capture.options().frame_time.is_none() && share > 0.0 {
                Duration::try_from_secs_f64(f64::from(real.min(self.config.max_delta)) * f64::from(share)).ok()
            } else {
                None
            };
            let step = self.physics.step_seconds() as f32;
            // A catch-up tick must not replay a click or a text edit.
            let steady = (steps > 1).then(|| {
                let mut state = self.input.clone();
                state.end_frame();
                state
            });
            mark(0);
            #[cfg(feature = "nanite")]
            if steps > 0
                && let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>()
            {
                for layer in self.scenes.layers.iter_mut().filter(|layer| layer.below.updates()) {
                    meshes.provide_collisions(&mut layer.world);
                    mark(3);
                    #[cfg(not(target_arch = "wasm32"))]
                    crate::scene3d::streaming::provide(&mut layer.world, meshes);
                    mark(4);
                }
            }
            // Terrain height files arrive asynchronously. Keep drawing and
            // pumping the file queue, but never advance a body over a hole.
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            let steps = if steps > 0 && self.resources.get::<crate::scene3d::Meshes3D>().is_some()
                && self.scenes.layers.iter().any(|layer| layer.below.updates()
                    && crate::scene3d::streaming::waiting_for_ground(&layer.world))
            {
                self.last_steps = 0;
                0
            } else {
                steps
            };
            mark(0);
            let deadline = fixed_budget.map(|budget| (web_time::Instant::now(), budget));
            'steps: for turn in 0..steps {
                if let Some(until) = until
                    && turn > 0
                    && (self.scenes.commands.ahead.is_none() || web_time::Instant::now() >= until)
                {
                    break;
                }
                if turn != 0 && deadline.is_some_and(|(started, budget)| started.elapsed() >= budget) {
                    // Drop the remaining whole steps so they cannot create another catch-up frame.
                    break;
                }
                self.last_steps = turn + 1;
                // The last tick says whether there is more to run ahead to.
                self.scenes.commands.ahead = None;
                for i in 0..self.scenes.layers.len() {
                    if !self.scenes.layers[i].below.updates() {
                        continue;
                    }
                    let (scene, mut ctx) = self.context_at(i, i < self.scenes.depth());
                    if turn > 0
                        && !ctx.suspended
                        && let Some(held) = &steady
                    {
                        ctx.input = held;
                    }
                    scene.fixed_update(&mut ctx, step);
                    mark(5);
                    if ctx.commands.hold {
                        break 'steps;
                    }
                    ctx.world.fixed_update(step);
                    mark(6);
                    if scene.interpolates() {
                        ctx.world.capture_transforms();
                        mark(7);
                        // The player runs scripts' on tick handlers here. They
                        // may request a teleport before any new cells arrive.
                        scene.fixed_step_captured(&mut ctx);
                        mark(8);
                        if ctx.commands.hold {
                            break 'steps;
                        }
                    }
                    #[cfg(feature = "nanite")]
                    if until.is_some()
                        && let Some(sounds) = ctx.world.resources.get_mut::<crate::sound3d::SoundRequests3D>()
                    {
                        // Nobody hears a minute of steps at once.
                        sounds.forget_placed();
                    }
                }
            }
            if begins {
                // Nobody saw where anything was before it, so nothing comes from there.
                for layer in self.scenes.layers.iter_mut().filter(|layer| layer.below.updates() && layer.scene.interpolates()) {
                    layer.world.capture_transforms();
                    mark(7);
                }
            }
            if std::mem::take(&mut self.scenes.commands.hold) {
                self.scenes.held.get_or_insert(self.scenes.paused);
                self.scenes.paused = true;
                // A debugger has yet to hear of it.
                self.scenes.commands.request_frame();
            }
            if steps > 0 {
                lap.record(&mut self.loops, Loop::Fixed);
            }
        }
        if let Some(pressed) = pressed {
            self.input = pressed;
        }
        mark(0);
        self.update_us = parts;
        drop(updating);
        if std::mem::take(&mut self.only_looks) {
            #[cfg(feature = "nanite")]
            if let Some(input) = menu_input {
                self.input = input;
            }
            self.scenes.commands.forget_ended_drag(&self.input);
            self.input.end_frame();
            return &self.frame;
        }
        let drawing = stages.stage(FrameStage::Draw);
        let mut frame = std::mem::take(&mut self.frame);
        frame.video = None;
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        { frame.late_view = None; }
        frame.canvas.clear();
        frame.ui_canvas.clear();
        frame.wake_after = None;
        frame.loads = false;
        // Before the next one is made, which may then use its memory again.
        #[cfg(feature = "nanite")]
        {
            frame.world3d = None;
        }
        frame.presentation.clear_frame_overlays();
        if let Some(presentation) = self.scenes.commands.presentation.take() {
            frame.presentation = presentation;
        }
        frame.viewport = self.viewport;
        frame.scale_factor = self.scale_factor;
        frame.clear_color = self.clear_override.unwrap_or(self.config.clear_color);
        frame.interpolation = if self.stands_still && !waits {
            frame.interpolation
        } else if paused || single {
            1.
        } else {
            self.physics.alpha_at(self.last_later)
        };
        // The layouts that came with a step nobody has seen yet begin to move when it is seen.
        frame.dt = if unseen { 0. } else { dt };
        frame.time = self.runtime;
        #[cfg(feature = "effects")]
        {
            frame.lighting = None;
            frame.switches_lighting = false;
        }
        let lap = Lap::start(&self.loops);
        #[cfg(feature = "nanite")]
        let in_3d = self.layer_in_3d();
        #[cfg(all(feature = "nanite", feature = "audio"))]
        {
            self.under_water[0] = 0.0;
        }
        // Loading and update callbacks can switch the language after the tick
        // began. Even a paused scene below an overlay may still be drawn.
        crate::ui::localization::with_game(game_locale(&self.resources), || {
            for i in 0..self.scenes.layers.len() {
                if !self.scenes.layers[i].below.draws() {
                    continue;
                }
                // Under everything else the scene draws.
                #[cfg(feature = "nanite")]
                if in_3d == Some(i) {
                    let whole = frame.viewport;
                    frame.canvas.gpu_layer(crate::scene3d::GAME_LAYER, whole);
                }
                let (scene, mut ctx) = self.context_at(i, i < self.scenes.depth());
                scene.draw(&mut ctx, &mut frame);
                if !scene.draws_world() {
                    ctx.world.draw(&mut frame);
                }
                #[cfg(feature = "nanite")]
                if in_3d == Some(i) {
                    self.extract_3d(i, &mut frame);
                }
            }
        });
        // Also when the scene with the water is gone, or the menu after it would stay dull.
        #[cfg(all(feature = "nanite", feature = "audio"))]
        if let ([now, told], Some(mixer)) = (self.under_water, self.resources.get::<std::sync::Arc<horizon_audio::AudioMixer>>())
            && now != told
        {
            mixer.set_under_water(now);
            self.under_water[1] = now;
        }
        #[cfg(feature = "nanite")]
        if waits {
            // A frame that stands still for longer looks as if the game had crashed.
            if self.held_for_3d() > Fade::MAX_STILL && self.scenes.fade.as_ref().is_some_and(|fade| fade.step == Step::Holding) {
                self.scenes.fade = None;
            }
            self.scenes.commands.request_redraw_after(Duration::from_millis(16));
        }
        #[cfg(feature = "nanite")]
        self.draw_loading_3d(&mut frame, waits, real);
        #[cfg(feature = "nanite")]
        {
            frame.loads |= waits;
        }
        self.after_draw(dt, waits);
        if let Some(after) = frame.wake_after {
            self.scenes
                .commands
                .request_redraw_after(Duration::from_secs_f32(after.max(0.0)));
        }
        // The boot screen comes down once a scene has drawn, and a covering load puts it over the frame.
        if let Some(loading) = self.resources.get::<crate::loading::LoadingService>() {
            if !self.scenes.layers.is_empty() {
                loading.scene_drawn();
            }
            loading.draw(&mut frame);
        }
        #[cfg(feature = "nanite")]
        if let Some(window) = &mut self.graphics_window && window.is_open() {
            if let Some(view) = frame.world3d.as_ref().and_then(|world| world.views.first()) {
                window.observe(&view.settings);
            }
            let elapsed = if self.capture.options().frame_time.is_some() || self.stands_still { 0. } else { real };
            window.draw(&mut frame.ui_canvas, frame.viewport, elapsed, self.resources.get(), self.resources.get());
            self.scenes.commands.grab_pointer(false);
            self.scenes.commands.set_cursor(winit::window::CursorIcon::Default);
            self.scenes.commands.request_smooth();
            self.scenes.commands.request_redraw();
        }
        // Over the loading screen too, which would wait for a scene that can't be drawn.
        let words = self.resources.get::<RefusedFrames>().and_then(|refused| refused.says(self.resources.get::<TellsReasons>()));
        if let Some(words) = words {
            let font = &self.resources.get_or_default::<refused::WordsFont>().0;
            refused::draw(&mut frame.ui_canvas, frame.viewport, font, &words);
        }
        // The cover goes over everything, drawn by the pipeline on the finished frame.
        if let Some(fade) = &self.scenes.fade {
            let (cover, arriving) = fade.cover();
            frame.presentation.transition = Some(Transition2D::manual(fade.spec, cover, arriving));
            self.scenes.transition_owned = true;
        } else if std::mem::take(&mut self.scenes.transition_owned) {
            frame.presentation.transition = None;
        }
        lap.record(&mut self.loops, Loop::Draw);
        drop(drawing);
        if self.scenes.fade.is_some() {
            // The cover moves with every frame the display shows.
            self.scenes.commands.request_smooth();
            self.scenes.commands.request_redraw()
        } else if !self.scenes.commands.pending.is_empty() {
            self.scenes.commands.request_redraw()
        }
        let capture_clock = self.capture_clock();
        #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
        let lacks = self.capture.awaits_pictures() && self.seen_3d().is_some_and(crate::scene3d::Extractor3D::lacks_pipelines);
        #[cfg(not(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))))]
        let lacks = false;
        self.capture.advance(capture_clock, lacks, &mut self.scenes.commands);
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        if let (Some(film), Some(mixer)) =
            (&mut self.film_sound, self.resources.get::<std::sync::Arc<horizon_audio::AudioMixer>>())
        {
            film.frame(mixer, f64::from(elapsed), self.capture.is_filmed());
            if self.capture.has_all_pictures() {
                film.end();
            }
        }
        #[cfg(feature = "nanite")]
        if let Some(input) = menu_input {
            self.input = input;
        }
        self.scenes.commands.forget_ended_drag(&self.input);
        self.input.end_frame();
        self.frame = frame;
        &self.frame
    }

    /// Uncovers a scene that has run ahead as far as it wanted to.
    fn stop_running_ahead(&mut self) {
        if let Some(fade) = self.scenes.fade.as_mut().filter(|fade| fade.step == Step::Running) {
            (fade.step, fade.elapsed) = (Step::Holding, 0.);
            #[cfg(feature = "nanite")]
            self.scenes.commands.cut_3d();
        }
    }

    /// The scene that is seen in 3D: the topmost one that is drawn and has an active camera. A frame has
    /// one such world.
    #[cfg(feature = "nanite")]
    fn layer_in_3d(&mut self) -> Option<usize> {
        if std::mem::take(&mut self.scenes.commands.cut_3d) {
            for layer in &mut self.scenes.layers {
                layer.scene3d.cut();
            }
        }
        let is_seen_from_outside = self.resources.contains::<crate::scene3d::LookFrom3D>();
        let layers = self.scenes.layers.iter_mut().enumerate().rev();
        let own = layers.filter(|(_, layer)| layer.below.draws())
            .find_map(|(i, layer)| layer.scene3d.active_camera(&layer.world).map(|_| i));
        own.or_else(|| is_seen_from_outside.then(|| self.scenes.layers.iter().rposition(|layer| layer.below.draws())).flatten())
    }

    /// The next scene waits for its picture as the first one did, unless the renderer has shown it already: as the one below a
    /// menu that opens, or the one that is seen again when a menu closes.
    #[cfg(feature = "nanite")]
    fn wait_for_next_3d(&mut self) {
        use crate::scene3d::StartWithRenderer3D;
        if !self.scenes.starts_with_3d {
            return;
        }
        let has_picture = self.layer_in_3d().map(|i| self.scenes.layers[i].scene3d.is_in_renderer());
        let held = self.resources.get::<StartWithRenderer3D>().map(|start| start.held);
        match (has_picture, held) {
            // A scene without a camera may still get one from a script. If one that still loads lies below it, that one's wait is
            // there already and goes on when it is seen again.
            (Some(false), _) | (None, None) => _ = self.resources.insert(StartWithRenderer3D::default()),
            // It was for a menu, which has nothing in 3D.
            (Some(true), Some(0.0)) => _ = self.resources.remove::<StartWithRenderer3D>(),
            _ => {}
        }
    }

    /// Whether the game is held because its first 3D picture isn't there yet, see
    /// [`StartWithRenderer3D`](crate::scene3d::StartWithRenderer3D). And whether it makes its first step in this frame all the same. Many
    /// scripts only put the camera into its place then, and what is seen from there would come after the cover is gone.
    #[cfg(feature = "nanite")]
    fn waits_for_3d(&mut self, elapsed: f32) -> [bool; 2] {
        use crate::scene3d::StartWithRenderer3D;
        if !self.resources.contains::<StartWithRenderer3D>() {
            return [false; 2];
        }
        let Some(i) = self.layer_in_3d() else {
            return [false; 2];
        };
        let scene = &mut self.scenes.layers[i].scene3d;
        let (work, building) = scene.preparing_models();
        let (drawn, mut left, whole, light) = (scene.was_drawn(), scene.left_to_load(), scene.is_whole(), scene.lit());
        let (landscape, grooms) = (scene.awaits_cells(), scene.grooms_to_load());
        let ((models, textures), compiled) = (left, crate::graphics::pipeline_store::compiled());
        let title = &self.config.window.title;
        let ([pages, missing], works, lights) = (scene.pages(), scene.is_at_work(), scene.waits_for_light());
        let (goes_without, makes) = (scene.goes_without_pages(), scene.lacks_pipelines());
        let start = self.resources.get_or_default::<StartWithRenderer3D>();
        let growth = start.growth;
        // Without its collision shapes or surface growth a model isn't there yet, and each that is made is a reason to wait on.
        let meshes_left = left.0 + start.shapes.unwrap_or(0);
        left.0 = meshes_left + growth;
        left.1 += grooms;
        let works = works || start.growth_works;
        start.forgives(if lights { elapsed } else { elapsed - elapsed.min(crate::scene3d::STANDS_STILL) });
        let waits = start.waits(drawn, left, pages, whole, works, elapsed);
        let (cooks, shapes, pages_of) = (start.cooks(), start.shapes.unwrap_or(0), [pages, missing]);
        let progress = start.progress.get_or_insert_with(|| Box::new(crate::loading::progress::Progress::new(title, compiled)));
        progress.next(crate::loading::progress::Seen { models, work, cooks, building, shapes, textures, landscape, compiled, drawn, makes, pages: pages_of, light }, elapsed);
        if !waits && drawn && whole && start.begun.is_none() && !self.scenes.paused && !self.stands_still {
            start.begins();
            scene.looks_again();
            return [true; 2];
        }
        if !waits {
            // Who sees half a scene, or a loading picture for a minute, finds here what was missing.
            let (held, textures) = (start.held, left.1);
            let begun = start.begun.map_or(String::new(), |after| format!(" First tick after {after:.1} s."));
            if drawn && whole && goes_without {
                crate::core::log_warning!(
                    "Showing the 3D scene after {held:.1} s with incomplete geometry. Geometry memory is full, or a file can't be read. Missing pages: {missing}, loaded: {pages}.{begun}",
                );
            } else if drawn && whole {
                crate::core::log_info!("[Startup] 3D scene fully loaded after {held:.1} s.{begun}");
            } else {
                let growth_note = if growth > 0 { format!(", {growth} growths") } else { String::new() };
                crate::core::log_warning!(
                    "Showing the 3D scene after {held:.1} s although loading isn't finished. The renderer {}. Still loading: {meshes_left} meshes{growth_note}, {textures} textures. Missing geometry pages: {missing}, loaded: {pages}. Waiting for {}.{begun}",
                    if drawn { "has drawn a frame" } else { "hasn't drawn a frame" }, scene.waiting_for(),
                );
            }
            let is_whole = drawn && whole;
            let was_up = self.shows_loading_3d();
            if let Some(progress) = self.resources.remove::<StartWithRenderer3D>().and_then(|start| start.progress) {
                if is_whole {
                    progress.ends();
                }
                // Each frame of a film counts, also the first ones. And where no time goes by the screen would never be gone.
                let is_seen = was_up && !self.stands_still && self.scenes.fade.is_none() && self.capture.options().frame_time.is_none();
                self.loading_ends = is_seen.then_some((progress, Self::LOADING_ENDS));
            }
            self.scenes.starts_with_3d = true;
        }
        [waits, false]
    }

    /// Keeps back what the first step of a scene began, for as long as its cover is still there. Its sounds wait at their beginning, and
    /// those that played before go on.
    #[cfg(feature = "nanite")]
    fn keep_unseen(&mut self, waits: bool) {
        let start = self.resources.get::<crate::scene3d::StartWithRenderer3D>();
        let unseen = waits && start.is_some_and(|start| start.begun.is_some());
        if std::mem::replace(&mut self.unseen, unseen) != unseen {
            #[cfg(feature = "audio")]
            if let Some(mixer) = self.resources.get::<std::sync::Arc<horizon_audio::AudioMixer>>() {
                mixer.hold_new(unseen);
            }
        }
    }

    /// Seconds in which the loading screen fades out over the first whole frame.
    #[cfg(feature = "nanite")]
    const LOADING_ENDS: f32 = 0.15;

    /// Whether the loading screen shows more than its ground. A wait that is over at once has none. The first one of a program counts
    /// from its start, as somebody has looked at nothing since then.
    #[cfg(feature = "nanite")]
    fn shows_loading_3d(&self) -> bool {
        const NOTICED: f32 = 0.3;
        const LATEST: Duration = Duration::from_millis(800);
        let is_late = !self.scenes.starts_with_3d && crate::core::diagnostics::StartupTrace::age() > LATEST;
        self.scenes.fade.is_none() && (is_late || self.held_for_3d() > NOTICED)
    }

    /// The loading screen of a 3D scene that isn't whole yet, over all that is drawn, and how it goes away. A fade to the scene covers it
    /// itself.
    #[cfg(feature = "nanite")]
    fn draw_loading_3d(&mut self, frame: &mut Frame, waits: bool, elapsed: f32) {
        use crate::loading::{LoadingExt, sunrise::Showing};
        if !waits && self.loading_ends.is_none() {
            return;
        }
        let screen = self.loading();
        let name = &*self.config.window.title;
        if waits {
            self.loading_ends = None;
            if self.scenes.fade.is_some() {
                return;
            }
            let start = self.resources.get::<crate::scene3d::StartWithRenderer3D>();
            let Some(progress) = start.and_then(|start| start.progress.as_ref()) else { return };
            let (says, is_up) = (progress.says(), self.shows_loading_3d());
            if !screen.draw_showing(frame, &Showing { name, says: &says, share: progress.share(), is_up, opacity: 1.0 }) {
                frame.ui_canvas.fill_rect(frame.viewport, self.config.clear_color);
            }
        } else if let Some((progress, left)) = &mut self.loading_ends {
            let (says, opacity) = (progress.says(), *left / Self::LOADING_ENDS);
            screen.draw_showing(frame, &Showing { name, says: &says, share: progress.share(), is_up: true, opacity });
            *left -= elapsed;
            if *left <= 0.0 {
                self.loading_ends = None;
            }
            self.scenes.commands.request_redraw();
        }
    }

    /// For how many seconds the scene has waited for its first 3D picture.
    #[cfg(feature = "nanite")]
    fn held_for_3d(&self) -> f32 {
        self.resources.get::<crate::scene3d::StartWithRenderer3D>().map_or(0.0, |start| start.held)
    }

    #[cfg(feature = "nanite")]
    fn extract_3d(&mut self, i: usize, frame: &mut Frame) {
        use crate::components3d::Quality3D;
        let pipeline = self.resources.get::<crate::scene3d::Pipeline3D>().cloned();
        let card = self.resources.get::<crate::graphics::Card>();
        let mesh_room = card.map_or(0, Quality3D::mesh_room);
        let for_card = card.filter(|_| pipeline.is_none()).map_or(Quality3D::Auto, Quality3D::for_card);
        let mut pipeline = pipeline.unwrap_or_default();
        if let Some(window) = &self.graphics_window {
            (pipeline.quality, pipeline.by_hand) = window.preview().resolve(pipeline.quality, pipeline.by_hand);
        }
        let layer = &mut self.scenes.layers[i];
        layer.scene3d.set_library(self.resources.get::<crate::scene3d::Meshes3D>());
        let starts = self.resources.contains::<crate::scene3d::StartWithRenderer3D>();
        if starts {
            layer.scene3d.wait_for_renderer(true);
        }
        // Behind a cover a scene first gets a good part of its light, for which nobody waits in a single frame.
        layer.scene3d.cover(starts && !matches!(self.still_faces, crate::scene3d::Faces::Just(_)));
        layer.scene3d.light_with(self.still_faces);
        layer.scene3d.redraw(self.redraw);
        #[cfg(feature = "scripting")]
        let (quality, debug, soft_flashes) = {
            let asked = layer.world.resources.get::<crate::gameplay::Pipeline3D>().copied().unwrap_or_default();
            // Who looks for a fault from outside sees what they asked for.
            let debug = if pipeline.debug == Default::default() { asked.debug_view } else { pipeline.debug };
            (asked.preset.map_or(pipeline.quality, Into::into), debug, pipeline.soft_flashes || asked.soft_flashes)
        };
        #[cfg(not(feature = "scripting"))]
        let (quality, debug, soft_flashes) = (pipeline.quality, pipeline.debug, pipeline.soft_flashes);
        let pixels = |logical: f32| (logical * frame.scale_factor).round() as u32;
        layer.scene3d.set_time(layer.time);
        layer.scene3d.set_soft_flashes(soft_flashes);
        layer.scene3d.set_frame_time(self.capture.options().frame_time.map(|seconds| seconds as f32));
        let asked = self.capture.options();
        let named = asked.debug_view.as_deref().and_then(crate::render3d::DebugView::from_name);
        let mut settings = pipeline.settings;
        settings.view_culling &= !asked.without_culling[0];
        settings.occlusion_culling &= !asked.without_culling[1];
        let view = crate::scene3d::ViewRequest3D {
            layer: crate::scene3d::GAME_LAYER,
            extent: [pixels(frame.viewport.width), pixels(frame.viewport.height)],
            camera: self.resources.get::<crate::scene3d::LookFrom3D>().map(|look| look.0),
            settings,
            quality,
            by_hand: pipeline.by_hand,
            for_card,
            mesh_room,
            detail: None,
            debug: named.unwrap_or(debug),
            freeze_culling: pipeline.freeze_culling || asked.freeze_culling.is_some_and(|from| layer.time >= from),
            count_culling: pipeline.count_culling || asked.count_culling,
            outline: None,
            pick_strands: false,
        };
        // Ahead of the first tick too, or a film would begin with the hair cards of its figures.
        if let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>() {
            meshes.provide_looks(&mut layer.world);
        }
        frame.world3d = Some(layer.scene3d.extract(&layer.world, frame.interpolation, &[view]));
        #[cfg(feature = "audio")]
        if let (Some(mixer), Some(ears)) = (
            self.resources.get::<std::sync::Arc<horizon_audio::AudioMixer>>(),
            layer.scene3d.ears(&layer.world, frame.interpolation),
        ) {
            let now = self.runtime - self.unheard;
            layer.sounds3d.update(&mut layer.world, layer.scene3d.sounds(), ears, mixer, now);
            layer.weather_sound.update(&layer.world, ears, mixer, now);
            self.under_water[0] = crate::sound3d::sunk(layer.world.resources.get(), ears.1.translation.into());
        }
        // They are read before the first tick too, or a game that is held until all is there would wait for ever.
        if (layer.scene3d.waits_for_heights()
            || starts && (crate::components3d::has_path_geometry(&layer.world) || crate::components3d::has_buildings(&layer.world)))
            && let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>()
        {
            meshes.provide_collisions(&mut layer.world);
        }
        // The collision shapes of a large level take seconds, which the window would stand still for.
        let asked = self.resources.get::<crate::scene3d::StartWithRenderer3D>().map(|start| start.shapes);
        let meshes = self.resources.get::<crate::scene3d::Meshes3D>();
        let shapes = asked.zip(meshes).map(|(asked, meshes)| {
            #[cfg(not(target_arch = "wasm32"))]
            let remaining = {
                use crate::scene3d::streaming;
                let remaining = streaming::remaining(&layer.world);
                if remaining > 0 {
                    meshes.provide_collisions(&mut layer.world);
                    streaming::provide(&mut layer.world, meshes);
                }
                remaining
            };
            #[cfg(target_arch = "wasm32")]
            let remaining = 0;
            // What isn't cut by then wouldn't break in the first ticks.
            remaining + meshes.prepare_collisions(&layer.world, asked.is_none()) + meshes.provide_pieces(&mut layer.world)
        });
        if let Some(start) = self.resources.get_mut::<crate::scene3d::StartWithRenderer3D>() {
            start.shapes = shapes;
        }
        let has_growth = layer.world.resources.contains::<crate::components3d::Growths3D>();
        let awaits_growth = layer
            .world
            .resources
            .get::<crate::components3d::Growths3D>()
            .is_some_and(crate::components3d::Growths3D::awaits_models);
        if shapes.is_some_and(|models| models > 0) {
            layer.scene3d.lacks_some();
            self.scenes.commands.request_redraw_after(Duration::from_millis(10));
        } else {
            let needs_ground = starts && (!layer.scene3d.grass().is_empty() || layer.scene3d.needs_ground());
            if let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>()
                && (awaits_growth || (has_growth && (starts || !layer.scene3d.was_drawn())) || needs_ground)
            {
                // Physics rests until the game goes on, and without it no field has a ground and growth has no model triangles.
                meshes.provide_collisions(&mut layer.world);
            }
            if needs_ground {
                crate::components3d::Plants3D::find_ground(&mut layer.world);
            }
        }
        // Let growth distinguish a missing/failed model from one that is still cooking.
        {
            let failed: Vec<_> = layer.scene3d.failed_files().map(|(path, why)| (path.clone(), why.to_owned())).collect();
            if !failed.is_empty() {
                let shapes = layer.world.resources.get_or_default::<crate::components3d::MeshShapes3D>();
                for (path, why) in failed {
                    shapes.fail_mesh(&path, why);
                }
            }
        }
        // The next frame shows what has grown.
        let has_library = layer.scene3d.has_library();
        let growth_changed = crate::components3d::Growths3D::grow(&mut layer.world);
        let (growth_pending, growth_working) = layer
            .world
            .resources
            .get::<crate::components3d::Growths3D>()
            .map_or((0, false), |growths| growths.pending(has_library));
        let covers = growth_changed || growth_pending > 0;
        let plants_changed = crate::components3d::Plants3D::grow(&mut layer.world, layer.scene3d.grass());
        let plants_working = layer.world.resources.get::<crate::components3d::Plants3D>().is_some_and(|grass| grass.is_growing());
        let grows = plants_changed || plants_working;
        let pending_total = growth_pending + usize::from(growth_changed || grows);
        let preparing_works = growth_working || plants_working;
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.preparing_3d = (pending_total as u32, preparing_works);
        }
        if let Some(start) = self.resources.get_mut::<crate::scene3d::StartWithRenderer3D>() {
            start.growth = pending_total;
            start.growth_works = preparing_works;
        }
        if covers || grows {
            layer.scene3d.lacks_some();
            self.scenes.commands.request_redraw_after(Duration::ZERO);
        }
        if layer.scene3d.is_settling() {
            // Nobody else notices when a mesh is ready or a texture gets sharper.
            self.scenes.commands.request_redraw_after(Duration::from_millis(50));
        }
    }

    /// A file of the project was written, came or went while the game runs. Pictures, layouts, models, textures, masks
    /// of the ground and sounds that come from it are read again, and what is on the screen stays until they are there.
    /// `path` is relative to the project's folder.
    #[cfg(feature = "assets")]
    pub fn file_changed(&mut self, path: &str) {
        if let Some(assets) = self.resources.get::<crate::assets2d::Assets2D>() {
            assets.written(path);
            assets.reload(path);
        }
        #[cfg(feature = "audio")]
        if let Some(assets) = self.resources.get::<crate::assets2d::Assets2D>() {
            let changed = assets.store().resolve_path(path);
            for layer in self.scenes.layers.iter_mut().chain(self.scenes.persistent.values_mut()) {
                let resources = &mut layer.world.resources;
                let scope = resources.get::<crate::assets2d::SceneAssets>().cloned();
                let read = |path: &str| scope.as_ref()?.sound(path).ok();
                horizon_audio::renew_sounds(resources, |known| assets.store().resolve_path(known) == changed, read);
            }
        }
        // What is wrong with a map stands in its component.
        _ = self.show_edited_maps();
        #[cfg(feature = "nanite")]
        {
            let file = crate::assets3d::AssetPath::new(path);
            if let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>() {
                meshes.changed(&file);
                self.has_new_files = true;
            }
            #[cfg(feature = "scripting")]
            for layer in self.scenes.layers.iter_mut().chain(self.scenes.persistent.values_mut()) {
                crate::scene3d::SceneLooks::notice(&mut layer.world, file.as_str());
            }
            #[cfg(feature = "audio")]
            for layer in self.scenes.layers.iter_mut().chain(self.scenes.persistent.values_mut()) {
                layer.sounds3d.changed(&file);
            }
        }
        self.scenes.commands.request_frame();
    }

    /// Somebody paints a map while the game runs. The text stands for the file at `path` until
    /// [`file_changed`](Self::file_changed) is called for it. Also a game that is paused shows it at once. What is wrong
    /// with the text, if anything, and then the map stays as it was.
    #[cfg(feature = "assets")]
    pub fn map_edited(&mut self, path: &str, text: &str) -> Result<(), String> {
        if let Some(assets) = self.resources.get::<crate::assets2d::Assets2D>() {
            assets.edited(path, text);
        }
        self.scenes.commands.request_frame();
        self.show_edited_maps()
    }

    #[cfg(feature = "assets")]
    fn show_edited_maps(&mut self) -> Result<(), String> {
        use crate::components2d::TileMapComponent;
        let mut done = Ok(());
        for layer in self.scenes.layers.iter_mut().chain(self.scenes.persistent.values_mut()) {
            let maps: Vec<_> = layer.world.query::<TileMapComponent>().map(|(entity, _)| entity).collect();
            let mut is_new = false;
            for entity in maps {
                if let Some(map) = layer.world.get_mut::<TileMapComponent>(entity) {
                    let caught_up = map.catch_up();
                    is_new |= matches!(caught_up, Ok(true));
                    done = done.and(caught_up.map(drop));
                }
            }
            if is_new {
                // A tick that the history has already would show the map as it was.
                layer.world.resources.insert(crate::scene2d::EditedByHand);
            }
        }
        done
    }

    /// Asks for every model in the scenes, also where no camera shows it, and for the pieces of what can break. Says whether any is
    /// still being read or cooked. For whoever holds the game for as long: nothing collides with a model before that, and nothing breaks.
    #[cfg(feature = "nanite")]
    pub fn loads_models(&mut self) -> bool {
        let seen = self.layer_in_3d();
        let Some(meshes) = self.resources.get::<crate::scene3d::Meshes3D>() else { return false };
        let mut loads = false;
        for (i, layer) in self.scenes.layers.iter_mut().enumerate() {
            // A frame asks for the models of the scene that it shows, and of no other one.
            if seen != Some(i) {
                layer.scene3d.set_library(Some(meshes));
                layer.scene3d.extract(&layer.world, 1.0, &[]);
                if layer.scene3d.waits_for_heights() {
                    meshes.provide_collisions(&mut layer.world);
                }
            }
            loads |= meshes.provide_pieces(&mut layer.world) > 0 || layer.scene3d.is_loading_models();
        }
        loads
    }

    /// The entity a pick in the engine's own view hit, unless it is gone.
    #[cfg(feature = "nanite")]
    pub fn entity_at(&self, pick: &crate::render3d::Pick3D) -> Option<crate::scene::EntityId> {
        self.scenes.layers.iter().rev().find_map(|layer| layer.scene3d.entity_at(pick))
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fixed_ticks_keep_up_and_drop_expensive_debt() {
        struct Cheap;
        impl Scene for Cheap {}
        let mut cheap = GameEngine::default();
        cheap.start(Cheap);
        assert_eq!((0..10).map(|_| { cheap.tick(0.1); cheap.last_steps }).sum::<usize>(), 60);
        let frame = 1.0 / 30.0;

        struct Slow;
        impl Scene for Slow {
            fn fixed_update(&mut self, _: &mut SceneContext<'_>, _: f32) {
                std::thread::sleep(Duration::from_millis(36));
            }
        }
        let mut engine = GameEngine::default();
        engine.start(Slow);
        engine.tick(frame);
        assert_eq!(engine.last_steps, 1);
        engine.tick(0.0);
        assert_eq!(engine.last_steps, 0);

        let mut capture = GameEngine::default().with_capture(CaptureOptions { frame_time: Some(f64::from(frame)), ..Default::default() });
        capture.start(Slow);
        capture.tick(frame);
        assert_eq!(capture.last_steps, 2, "a fixed-time capture counts ticks");
        engine.scenes.step();
        engine.tick(frame);
        assert_eq!(engine.last_steps, 1, "time travel steps exactly one tick");
    }

    /// The sounds of a scene go out while its picture goes, and take the time that the change takes.
    #[cfg(feature = "audio")]
    #[test]
    fn sounds_go_with_the_picture_of_their_scene() {
        use horizon_audio::{AudioMixer, AudioSource2D, SceneAudioSource2D, Sound};
        const RATE: u32 = 48_000;
        struct Loud(Arc<AudioMixer>);
        impl Scene for Loud {
            fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
                let sound = Sound::from_levels(&vec![0.5; RATE as usize * 9], RATE, "hum").unwrap();
                let mut source = SceneAudioSource2D::new(AudioSource2D::new(Some(sound)), Some(self.0.clone()));
                source.autoplay = true;
                let owner = ctx.world.spawn("hum");
                ctx.world.add(owner, source).unwrap();
            }
        }
        struct Still;
        impl Scene for Still {}
        let begin = || {
            let mixer = Arc::new(AudioMixer::new(RATE));
            let mut engine = GameEngine::default();
            engine.start(Loud(mixer.clone()));
            engine.tick(0.01);
            engine.tick(0.01);
            (engine, mixer)
        };
        let heard = |mixer: &AudioMixer, seconds: f32| *mixer.render_frames((RATE as f32 * seconds) as usize).last().unwrap();

        // The old picture turns into the new one: the sound begins to go when the scene does.
        let (mut engine, mixer) = begin();
        let full = heard(&mixer, 0.1);
        assert!(full > 0.1, "{full}");
        engine.scenes.commands.replace(Still, Some(SceneTransition::crossfade(0.2)));
        engine.tick(0.01);
        engine.tick(0.01);
        let half = heard(&mixer, 0.1) / full;
        assert!((half - 0.5).abs() < 0.05, "{half}");
        heard(&mixer, 0.15);
        assert_eq!(mixer.playing(), 0);

        // Through black: it goes from the start, and the change of the scenes in the middle is not heard.
        let (mut engine, mixer) = begin();
        let full = heard(&mixer, 0.1);
        engine.scenes.commands.replace(Still, Some(SceneTransition::fade(1.0)));
        engine.tick(0.01);
        let half = heard(&mixer, 0.5) / full;
        assert!((half - 0.5).abs() < 0.05, "{half}");
        for _ in 0..40 {
            engine.tick(1.0 / 60.0);
        }
        let quarter = heard(&mixer, 0.25) / full;
        assert!((quarter - 0.25).abs() < 0.05, "{quarter}");
        heard(&mixer, 0.3);
        assert_eq!(mixer.playing(), 0);

        // At once is not so fast that it clicks.
        let (mut engine, mixer) = begin();
        heard(&mixer, 0.1);
        engine.scenes.commands.replace(Still, None);
        engine.tick(0.01);
        assert!(heard(&mixer, 0.01) > 0.0);
        heard(&mixer, 0.05);
        assert_eq!(mixer.playing(), 0);
    }

    /// A scene that wants to be at a certain tick without anybody looking on until then.
    struct Ahead {
        ticks: u32,
        to: u32,
        next: bool,
    }
    impl Ahead {
        fn ask(&self, ctx: &mut SceneContext<'_>) {
            if self.ticks < self.to {
                ctx.commands.run_ahead(SceneTransition::fade(0.2));
            }
        }
    }
    impl Scene for Ahead {
        fn update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
            self.ask(ctx);
        }
        fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
            self.ticks += 1;
            ctx.resources.insert(self.ticks);
            self.ask(ctx);
            if self.ticks == self.to && self.next {
                ctx.commands.replace(Ahead { ticks: 0, to: 0, next: false }, Some(SceneTransition::crossfade(0.3)));
            }
        }
    }

    fn step_of(engine: &GameEngine) -> Option<Step> {
        engine.scenes.fade.as_ref().map(|fade| fade.step)
    }

    #[test]
    fn a_scene_runs_ahead_behind_a_cover_and_no_tick_further_than_it_wants() {
        const FRAME: f32 = 1.0 / 60.0;
        let mut engine = GameEngine::default();
        engine.start(Ahead { ticks: 0, to: 5_000, next: false });
        engine.tick(FRAME);
        engine.tick(FRAME);
        assert_eq!(step_of(&engine), Some(Step::Covering));
        let ticks = |engine: &GameEngine| *engine.resources.get::<u32>().unwrap();
        let mut frames = 0;
        while step_of(&engine) != Some(Step::Uncovering) {
            let (before, is_running) = (ticks(&engine), step_of(&engine) == Some(Step::Running));
            engine.tick(FRAME);
            if !is_running && step_of(&engine) != Some(Step::Running) {
                assert!(ticks(&engine) <= before + 2, "while the cover comes the ticks go as always");
            }
            assert!(engine.frame.presentation.transition.is_some());
            frames += 1;
            assert!(frames < 3_000, "it is at tick {} in {:?}", ticks(&engine), step_of(&engine));
        }
        assert!((5_000..5_004).contains(&ticks(&engine)), "it went on to {}", ticks(&engine));
        for _ in 0..20 {
            engine.tick(FRAME);
        }
        assert_eq!(step_of(&engine), None);
        assert!(ticks(&engine) < 5_030, "the clock counts again");
    }

    #[test]
    fn the_next_scene_comes_under_the_cover_of_the_one_that_ran_ahead() {
        let mut engine = GameEngine::default();
        engine.start(Ahead { ticks: 0, to: 600, next: true });
        let mut steps = Vec::new();
        for _ in 0..600 {
            engine.tick(1.0 / 60.0);
            let step = step_of(&engine);
            if steps.last() != Some(&step) {
                steps.push(step);
            }
            if steps.len() > 3 && step.is_none() {
                break;
            }
        }
        let uncovered = steps.iter().filter(|step| **step == Some(Step::Uncovering)).count();
        assert_eq!(uncovered, 1, "nobody sees the old scene again: {steps:?}");
        assert!(*engine.resources.get::<u32>().unwrap() < 100, "the next one began");
    }

    #[test]
    fn a_scene_that_is_paused_while_it_runs_ahead_is_uncovered() {
        let mut engine = GameEngine::default();
        engine.start(Ahead { ticks: 0, to: u32::MAX, next: false });
        for _ in 0..200 {
            engine.tick(1.0 / 60.0);
            if step_of(&engine) == Some(Step::Running) {
                break;
            }
        }
        assert_eq!(step_of(&engine), Some(Step::Running));
        engine.scenes.commands.pause_request = Some(true);
        for _ in 0..30 {
            engine.tick(1.0 / 60.0);
        }
        assert_eq!(step_of(&engine), None);
    }

    #[test]
    fn a_look_hears_a_thread_that_wakes_nobody_and_draws_nothing() {
        struct Hears(std::sync::mpsc::Receiver<u32>, u32, u32);
        impl Scene for Hears {
            fn update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
                if let Ok(answer) = self.0.try_recv() {
                    self.1 = answer;
                    ctx.commands.request_redraw();
                } else {
                    // A time of its own is nothing that was forgotten.
                    ctx.commands.request_redraw_after(Duration::from_secs(1));
                }
            }
            fn draw(&mut self, _: &mut SceneContext<'_>, _: &mut Frame) {
                self.2 += 1;
            }
        }
        fn heard(engine: &mut GameEngine) -> (u32, u32) {
            engine.top_scene_mut::<Hears>().map(|scene| (scene.1, scene.2)).expect("the scene")
        }
        let (sender, answers) = std::sync::mpsc::channel();
        let mut engine = GameEngine::new(EngineConfig::default().application());
        engine.start(Hears(answers, 0, 0));
        engine.tick(0.016);
        let (_, drawn) = heard(&mut engine);
        engine.take_next_frame();
        assert!(!engine.look(0.5));
        assert_eq!(engine.take_next_frame(), Some(Duration::from_secs(1)));
        std::thread::spawn(move || sender.send(7)).join().expect("the thread").expect("somebody listens");
        assert!(engine.look(0.5));
        assert_eq!(engine.take_next_frame(), Some(Duration::ZERO));
        assert_eq!(heard(&mut engine), (7, drawn), "heard, and not drawn yet");
        engine.tick(0.016);
        assert_eq!(heard(&mut engine), (7, drawn + 1));
    }

    #[test]
    fn an_interface_size_multiplies_the_display_scale() {
        use winit::{dpi::PhysicalPosition, event::DeviceId, event::WindowEvent};
        let mut engine = GameEngine::default();
        engine.resize([3000, 1500], 1.5);
        assert_eq!(engine.viewport().size(), glam::Vec2::new(2000., 1000.));
        engine.scenes.commands.set_interface_scale(2.);
        engine.tick(0.);
        assert_eq!(engine.scale_factor(), 3.);
        assert_eq!(engine.viewport().size(), glam::Vec2::new(1000., 500.));
        // The display's scale still arrives by itself, and the pointer lands in scene units.
        engine.resize([3000, 1500], 1.);
        assert_eq!(engine.scale_factor(), 2.);
        let motion = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(400., 200.),
        };
        assert!(engine.route_window_input(&motion, 1., 0.).handled);
        assert_eq!(engine.input.mouse, glam::Vec2::new(200., 100.));
    }
    #[test]
    fn mouse_events_of_a_window_reach_the_widget_under_the_pointer_at_twice_the_size() {
        use crate::layout::Style;
        use crate::ui::{Action, Ui, controls::Button};
        use winit::dpi::PhysicalPosition;
        use winit::event::{DeviceId, ElementState, MouseButton, WindowEvent};
        struct Window(Ui, usize);
        impl Scene for Window {
            fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
                ctx.update_ui(&mut self.0, dt);
                let clicks = self.0.drain_actions();
                self.1 += clicks
                    .filter(|(_, action)| matches!(action, Action::Pressed))
                    .count();
                ctx.resources.insert(self.1);
            }
        }
        let mut ui = Ui::new();
        let button = ui.add(Button::new("Run"));
        ui.set_style(
            button,
            Style {
                anchor: crate::core::Origin::TopLeft,
                position: glam::Vec2::new(100., 40.),
                size: glam::Vec2::new(80., 24.),
                ..Default::default()
            },
        );
        let mut engine = GameEngine::default();
        engine.resize([1280, 800], 2.);
        engine.start(Window(ui, 0));
        engine.tick(0.016);
        let mut click = |x: f64, y: f64| {
            let device_id = DeviceId::dummy();
            let button = |state| WindowEvent::MouseInput {
                device_id,
                state,
                button: MouseButton::Left,
            };
            let position = PhysicalPosition::new(x * 2., y * 2.);
            for event in [
                WindowEvent::CursorMoved {
                    device_id,
                    position,
                },
                button(ElementState::Pressed),
                button(ElementState::Released),
            ] {
                assert!(engine.route_window_input(&event, 2., 0.).handled);
                engine.tick(0.016);
            }
            *engine.resources.get::<usize>().unwrap()
        };
        // Just inside two corners, and outside where a point taken for a pixel would land.
        assert_eq!(click(102., 42.), 1);
        assert_eq!(click(178., 62.), 2);
        assert_eq!(click(204., 84.), 2);
        assert_eq!(click(51., 21.), 2);
    }
    #[test]
    fn a_window_is_only_moved_while_the_button_is_held() {
        use crate::input::{InputEvent, MouseButton, Phase, Pointer};
        use crate::layout::Style;
        use crate::ui::{Ui, panels::TitleBar};
        struct Bar(Ui);
        impl Scene for Bar {
            fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
                c.update_ui(&mut self.0, dt);
                for (_, action) in self.0.drain_actions() {
                    c.apply_ui_action(&action);
                }
            }
        }
        let moves_after = |phases: &[Phase]| {
            let mut ui = Ui::new();
            let bar = ui.add(TitleBar::new("A window"));
            ui.set_style(bar, Style { anchor: crate::core::Origin::TopLeft, size: glam::Vec2::new(800., 32.), ..Default::default() });
            let mut engine = GameEngine::default();
            engine.resize([800, 600], 1.);
            engine.start(Bar(ui));
            engine.tick(0.016);
            for phase in phases {
                engine.push_input(InputEvent::Pointer(Pointer::mouse(*phase, glam::Vec2::new(400., 16.), MouseButton::Left)));
            }
            engine.tick(0.016);
            engine.scenes.commands.drag_window
        };
        assert!(moves_after(&[Phase::Down]), "it is held");
        assert!(!moves_after(&[Phase::Down, Phase::Up]), "let go of in the same frame");
        assert!(!moves_after(&[Phase::Down, Phase::Up, Phase::Down]), "a double click changes its size");
        assert!(!moves_after(&[Phase::Down, Phase::Up, Phase::Down, Phase::Up]), "a double click changes its size");
    }
    #[test]
    fn direct_ui_scales_pixel_titles_before_input_and_draw() {
        use crate::ui::{Ui, panels::TitleBar};
        struct Title;
        fn check(mut apply: impl FnMut(&mut Ui)) {
            let mut ui = Ui::new();
            let id = ui.add(TitleBar::new("Window").with_pixel_sized(true));
            ui.set_scales(2., 1.);
            assert_eq!(ui.get::<TitleBar>(id).unwrap().bar_height(), 16.);
            apply(&mut ui);
            assert_eq!(ui.display_scale(), 2.);
            assert_eq!(ui.get::<TitleBar>(id).unwrap().bar_height(), 32.);
        }
        impl Scene for Title {
            fn update(&mut self, ctx: &mut SceneContext<'_>, dt: f32) {
                check(|ui| ctx.update_ui(ui, dt));
                ctx.resources.insert(true);
            }
            fn draw(&mut self, ctx: &mut SceneContext<'_>, frame: &mut Frame) {
                check(|ui| frame.draw_ui(ui));
                ctx.resources.insert(2u8);
            }
        }
        let mut engine = GameEngine::new(Default::default());
        engine.resize([1024, 768], 2.);
        engine.start(Title);
        engine.tick(1. / 60.);
        assert_eq!(engine.resources.get::<bool>(), Some(&true));
        assert_eq!(engine.resources.get::<u8>(), Some(&2));
    }

    #[test]
    fn scene_clock_excludes_startup_at_the_root() {
        struct Root;
        impl Scene for Root {}
        let options = CaptureOptions { frame_time: Some(1. / 30.), ..Default::default() };
        let mut engine = GameEngine::new(Default::default()).with_capture(options);
        engine.runtime = 17.;
        assert_eq!(engine.capture_time(true), 0.);
        engine.start(Root);
        assert_eq!(engine.scenes.depth(), 0);
        engine.tick(0.01);
        assert_eq!(engine.capture_time(true), engine.scenes.time());
        assert!((engine.capture_time(true) - 1. / 30.).abs() < 1e-6);
        assert!(engine.capture_time(false) > 17.);
        // A film of a game that is paused has to end too.
        engine.scenes.paused = true;
        engine.tick(0.01);
        assert!((engine.capture_time(true) - 2. / 30.).abs() < 1e-6);
        assert!((engine.scenes.time() - 1. / 30.).abs() < 1e-6);
    }

    #[test]
    fn catching_up_repeats_held_input_but_not_the_press_and_isolates_the_scene_below() {
        use crate::input::Key;
        struct Observer;
        impl Scene for Observer {
            fn fixed_update(&mut self, c: &mut SceneContext<'_>, _: f32) {
                let sample = (
                    c.suspended,
                    c.input.pressed(Key::Space),
                    c.input.down(Key::Space),
                );
                c.resources
                    .get_or_default::<Vec<(bool, bool, bool)>>()
                    .push(sample);
            }
        }
        let mut engine = GameEngine::new(Default::default());
        engine.start(Observer);
        engine.scenes.commands.push(Observer, SceneBelow::Updated);
        engine.tick(0.);
        engine.push_input(InputEvent::key(Key::Space, true));
        engine.tick((engine.physics.step_seconds() * 2.5) as f32);
        let seen = engine.resources.get::<Vec<(bool, bool, bool)>>().unwrap();
        assert_eq!(
            seen,
            &[
                (true, false, false),
                (false, true, true),
                (true, false, false),
                (false, false, true)
            ]
        );
    }
    struct FactoryScene;
    impl Scene for FactoryScene {
        fn on_shown(&mut self, c: &mut SceneContext<'_>) {
            c.resources
                .get_or_default::<Vec<&'static str>>()
                .push("shown");
        }
        fn on_retired(&mut self, c: &mut SceneContext<'_>) {
            c.resources
                .get_or_default::<Vec<&'static str>>()
                .push("retired");
        }
        fn fixed_update(&mut self, c: &mut SceneContext<'_>, _: f32) {
            *c.resources.get_or_default::<u32>() += 1;
        }
    }
    #[test]
    fn reset_prepares_incoming_before_releasing_old_and_step_draws_current() {
        let mut engine = GameEngine::new(EngineConfig::default());
        engine.start(FactoryScene);
        engine.start(FactoryScene);
        assert_eq!(
            engine.resources.get::<Vec<&str>>().unwrap(),
            &["shown", "shown", "retired"]
        );
        engine.scenes.commands.register_scene(|| FactoryScene);
        assert!(!engine.scenes.commands.try_set_registered_scene("Missing"));
        assert!(
            engine
                .scenes
                .commands
                .try_set_registered_scene("factoryscene")
        );
        engine.tick(0.);
        engine.scenes.step();
        assert_eq!(engine.tick(0.5).interpolation, 1.);
        engine.tick(0.5);
        assert_eq!(engine.resources.get::<u32>(), Some(&1));
        engine.finish_scenes();
        assert!(engine.scenes.layers.is_empty());
    }
}

#[cfg(test)]
mod replacement_tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    struct Live;
    impl Scene for Live {}
    struct Probe {
        drops: Rc<Cell<usize>>,
        draws: Rc<Cell<usize>>,
        redirect: bool,
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }
    impl Scene for Probe {
        fn update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
            if self.redirect {
                ctx.commands.set_scene(Live);
            }
        }
        fn draw(&mut self, ctx: &mut SceneContext<'_>, _: &mut Frame) {
            if ctx.commands.is_warmup_draw() {
                self.draws.set(self.draws.get() + 1);
                if self.draws.get() == 1 {
                    ctx.commands.report_unfinished();
                }
            }
        }
    }
    #[test]
    fn held_load_is_checked_before_activation() {
        use crate::loading::{Load, LoadingExt};
        let mut e = GameEngine::new(Default::default());
        e.start(Live);
        let service = e.loading();
        let load = service.start(
            Load::new("bad redirect")
                .build(|_, _| {
                    Ok(Probe {
                        drops: Default::default(),
                        draws: Default::default(),
                        redirect: true,
                    })
                })
                .hold(),
        );
        e.tick(0.);
        assert!(!service.activate_safely::<Live>(
            &load,
            &mut e.scenes.commands,
            |_| unreachable!()
        ));
        let seen = Rc::new(Cell::new(false));
        let mark = seen.clone();
        assert!(
            service
                .activate_safely::<Probe>(&load, &mut e.scenes.commands, move |_| mark.set(true))
        );
        e.tick(0.);
        assert!(seen.get());
        assert!(e.scenes.active::<Live>().is_some());
        assert!(service.held().is_none());
    }

    #[test]
    fn failed_activation_and_redirect_preserve_the_stack() {
        let mut e = GameEngine::new(Default::default());
        e.start(Live);
        e.scenes.commands.push(Live, SceneBelow::Suspended);
        e.tick(0.);
        let generation = e.scenes.generation;
        for redirect in [false, true] {
            let drops = Rc::new(Cell::new(0));
            let draws = Rc::new(Cell::new(0));
            let seen = Rc::new(Cell::new(false));
            let mark = seen.clone();
            let probe = Probe {
                drops: drops.clone(),
                draws: draws.clone(),
                redirect,
            };
            e.scenes.commands.set_scene_safely_with(
                probe,
                |_| Err("activation".into()),
                move |_| {
                    assert_eq!(drops.get(), 1);
                    mark.set(true);
                },
            );
            e.tick(0.);
            assert!(seen.get());
            assert_eq!(draws.get(), if redirect { 0 } else { 2 });
            assert_eq!(e.scenes.depth(), 1);
            assert_eq!(e.scenes.generation, generation);
            assert!(e.scenes.active::<Live>().is_some());
            assert!(e.scenes.commands.pending.is_empty());
        }
        let draws = Rc::new(Cell::new(0));
        e.scenes.commands.set_scene_safely(
            Probe {
                drops: Default::default(),
                draws: draws.clone(),
                redirect: false,
            },
            |err| panic!("{err}"),
        );
        e.tick(0.);
        assert_eq!(draws.get(), 2);
        assert_eq!(e.scenes.generation, generation + 1);
        assert!(e.scenes.active::<Probe>().is_some());
    }
    #[test]
    fn the_pointer_is_asked_for_while_files_are_held() {
        use winit::event::WindowEvent;
        let mut e = GameEngine::new(Default::default());
        let file = || std::path::PathBuf::from("hero.png");
        let frame = WindowEvent::RedrawRequested;
        assert!(!e.asks_for_the_pointer(&frame));
        for end in [WindowEvent::HoveredFileCancelled, WindowEvent::DroppedFile(file())] {
            assert!(e.asks_for_the_pointer(&WindowEvent::HoveredFile(file())));
            e.file_hovered(Some(file()));
            assert!(e.asks_for_the_pointer(&frame));
            assert!(!e.asks_for_the_pointer(&WindowEvent::Focused(true)));
            match end {
                WindowEvent::DroppedFile(path) => e.file_dropped(path),
                _ => e.file_hovered(None),
            }
            assert!(!e.asks_for_the_pointer(&frame));
        }
    }
    #[cfg(feature = "assets")]
    #[test]
    fn missing_reload_retains_current_scene() {
        let mut e = GameEngine::new(Default::default());
        e.start(Live);
        let generation = e.scenes.generation;
        let reported = Rc::new(Cell::new(false));
        let seen = reported.clone();
        e.replace_asset_scene(
            "absent.scene.hor",
            crate::assets2d::Registry::standard(),
            None,
            true,
            move |_| seen.set(true),
        );
        e.tick(0.);
        assert!(reported.get());
        assert_eq!(e.scenes.generation, generation);
        assert!(e.scenes.active::<Live>().is_some());
    }
}
