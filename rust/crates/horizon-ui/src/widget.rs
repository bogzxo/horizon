use crate::skin::SkinPack;
use crate::skin::renderer::{SkinRenderer, SkinState};
use crate::theme::Theme;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::effects::GlassParams;
use horizon_graphics::{Canvas, Font};
use horizon_input::Event;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// An action emitted by a widget through [`EventCtx`].
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Pressed,
    Changed,
    Submitted(String),
    Selected(usize),
    Command(u64),
    Custom(String),
}

/// What the pointer looks like over a widget, the names of the CSS cursors a host maps to its own
/// (`winit::window::CursorIcon`, a browser's `cursor` property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Cursor {
    /// The ordinary arrow.
    #[default]
    Default,
    /// A hand, over what can be pressed.
    Pointer,
    /// An I-beam, over text.
    Text,
    /// A cross, for picking a point.
    Crosshair,
    /// Four arrows, for what moves.
    Move,
    /// An open hand, over what can be dragged.
    Grab,
    /// A closed hand, while it is.
    Grabbing,
    /// A slashed circle, over what is not available.
    NotAllowed,
    /// The system is busy.
    Wait,
    /// The system is busy, but the UI answers.
    Progress,
    /// A question mark.
    Help,
    /// Left and right arrows, for a vertical divider or the side of a window.
    ResizeHorizontal,
    /// Up and down arrows, for a horizontal divider or the top of a window.
    ResizeVertical,
    /// Arrows towards top left and bottom right.
    ResizeNwSe,
    /// Arrows towards top right and bottom left.
    ResizeNeSw,
    /// A magnifier with a plus.
    ZoomIn,
    /// A magnifier with a minus.
    ZoomOut,
}

const REDUCE_MOTION: u8 = 1;
const REDUCE_TRANSPARENCY: u8 = 2;
const INCREASE_CONTRAST: u8 = 4;
const DIFFERENTIATE_WITHOUT_COLOR: u8 = 8;
static ACCESSIBILITY: AtomicU8 = AtomicU8::new(0);
thread_local! {
    static PAINT_APPEARANCE:std::cell::Cell<Option<Appearance>>=const{std::cell::Cell::new(None)};
    static PAINT_FOCUS_VISIBLE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static PAINT_WAKE:std::cell::Cell<Option<f32>>=const{std::cell::Cell::new(None)};
    /// How many trees are being drawn, one inside the other.
    static DRAWING:std::cell::Cell<u32>=const{std::cell::Cell::new(0)};
}
/// Takes the soonest frame a widget asked for while it was painted.
pub(crate) fn take_paint_wake() -> Option<f32> {
    PAINT_WAKE.take()
}
/// While it lives a tree is drawn, which may be inside another one, as a pane is in the window. What was asked for in the one
/// around it stays, and [`end`](Self::end) hands on what was asked for in this one. Nobody else tells the window of it.
pub(crate) struct Drawing(Option<f32>);
impl Drawing {
    pub(crate) fn begin() -> Self {
        let is_inside = DRAWING.replace(DRAWING.get() + 1) > 0;
        Self(take_paint_wake().filter(|_| is_inside))
    }
    pub(crate) fn end(mut self, wake: Option<f32>) {
        self.0 = self.0.into_iter().chain(wake).reduce(f32::min);
    }
}
impl Drop for Drawing {
    fn drop(&mut self) {
        let around = DRAWING.get() - 1;
        DRAWING.set(around);
        PAINT_WAKE.set(self.0.filter(|_| around > 0));
    }
}
pub(crate) struct FocusVisibleGuard(bool);
impl Drop for FocusVisibleGuard {
    fn drop(&mut self) {
        PAINT_FOCUS_VISIBLE.set(self.0);
    }
}
pub(crate) fn enter_focus_visible(visible: bool) -> FocusVisibleGuard {
    FocusVisibleGuard(PAINT_FOCUS_VISIBLE.replace(visible))
}
pub(crate) struct AppearanceGuard(Option<Appearance>);
impl Drop for AppearanceGuard {
    fn drop(&mut self) {
        PAINT_APPEARANCE.set(self.0);
    }
}

/// What the system says about how things should look (`IPlatformAppearance` of the C# engine), for
/// [`Ui::set_appearance`](crate::Ui::set_appearance).
///
/// The four accessibility flags are published for the whole process too, so that a widget can read them in
/// `paint` with [`Appearance::current`] without them being passed down to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Appearance {
    /// Whether the system is in its dark appearance, `None` when it does not say.
    pub dark: Option<bool>,
    /// The system's accent colour, `None` when it has none.
    pub accent: Option<Color>,
    /// The person asked the system to reduce motion and animation.
    pub reduce_motion: bool,
    /// The person asked the system to reduce translucent backgrounds (glass becomes solid).
    pub reduce_transparency: bool,
    /// The person asked the system for higher contrast chrome.
    pub increase_contrast: bool,
    /// The person asked the system not to say things with colour alone (add a shape, an icon, an underline).
    pub differentiate_without_color: bool,
}

impl Appearance {
    /// Nested pane UIs and popup paints restore their caller's accessibility flags on return.
    pub(crate) fn enter(self) -> AppearanceGuard {
        AppearanceGuard(PAINT_APPEARANCE.replace(Some(Self {
            dark: None,
            accent: None,
            ..self
        })))
    }
    /// The accessibility flags for the current UI. Outside a paint or update, use the last [`Ui`](crate::Ui) to be given an appearance set them.
    /// `dark` and `accent` are not kept and read `None`.
    pub fn current() -> Self {
        if let Some(value) = PAINT_APPEARANCE.get() {
            return value;
        }
        let bits = ACCESSIBILITY.load(Ordering::Relaxed);
        Self {
            dark: None,
            accent: None,
            reduce_motion: bits & REDUCE_MOTION != 0,
            reduce_transparency: bits & REDUCE_TRANSPARENCY != 0,
            increase_contrast: bits & INCREASE_CONTRAST != 0,
            differentiate_without_color: bits & DIFFERENTIATE_WITHOUT_COLOR != 0,
        }
    }

    /// The speed animations should run at: 0 while motion is reduced, else the playback speed
    /// (`horizon_tween::MotionPolicy`). Pass it as the `speed` of `ScrollEase` and `UIOverscroll`, which
    /// jump to where they go at 0.
    pub fn motion_speed() -> f32 {
        if Self::current().reduce_motion || horizon_tween::MotionPolicy::reduced_motion() {
            0.0
        } else {
            horizon_tween::MotionPolicy::playback_speed()
        }
    }

    pub(crate) fn publish(&self) {
        let mut bits = 0;
        if self.reduce_motion {
            bits |= REDUCE_MOTION;
        }
        if self.reduce_transparency {
            bits |= REDUCE_TRANSPARENCY;
        }
        if self.increase_contrast {
            bits |= INCREASE_CONTRAST;
        }
        if self.differentiate_without_color {
            bits |= DIFFERENTIATE_WITHOUT_COLOR;
        }
        ACCESSIBILITY.store(bits, Ordering::Relaxed);
    }
}

/// The skin of the [`Ui`](crate::Ui) being painted, for [`Paint::skin`].
#[derive(Clone)]
pub(crate) struct SkinScope {
    pub(crate) renderer: Arc<SkinRenderer>,
    pub(crate) pack: Option<Arc<SkinPack>>,
}

thread_local! {
    static SKIN: RefCell<Option<SkinScope>> = const { RefCell::new(None) };
}

/// Puts a skin in force for the widgets painted while it lives, and puts back what was before. A `Ui` without a
/// skin of its own (a dock pane's) leaves the one of the `Ui` around it.
pub(crate) struct SkinGuard {
    before: Option<Option<SkinScope>>,
}

impl SkinGuard {
    pub(crate) fn enter(scope: Option<SkinScope>) -> Self {
        match scope {
            Some(scope) => Self {
                before: Some(SKIN.with(|s| s.replace(Some(scope)))),
            },
            None => Self { before: None },
        }
    }
}

impl Drop for SkinGuard {
    fn drop(&mut self) {
        if let Some(before) = self.before.take() {
            SKIN.with(|s| *s.borrow_mut() = before);
        }
    }
}

/// Nearest painted ancestor, excluding the widget painting itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceContext {
    pub role: crate::theme::SurfaceRole,
    pub radius: f32,
    pub inset: f32,
    pub translucent: bool,
}

thread_local! {
    static HOST_SURFACE: std::cell::Cell<Option<SurfaceContext>> = const { std::cell::Cell::new(None) };
}

impl SurfaceContext {
    pub fn prefers_embedded_chrome(self) -> bool {
        use crate::theme::SurfaceRole::*;
        self.translucent || matches!(self.role, Card | Raised | Panel | Embedded)
    }

    pub fn current() -> Option<Self> {
        HOST_SURFACE.get()
    }

    pub(crate) fn enter(surface: Option<Self>) -> impl Drop {
        struct Restore(Option<SurfaceContext>);
        impl Drop for Restore {
            fn drop(&mut self) {
                HOST_SURFACE.set(self.0);
            }
        }
        Restore(HOST_SURFACE.replace(surface))
    }
}

/// Paint context passed to widgets during draw/overlay passes.
pub struct Paint<'a> {
    pub canvas: &'a mut Canvas,
    pub font: &'a Font,
    pub theme: &'a Theme,
    pub bounds: Rect,
    pub viewport: Rect,
    pub scale: f32,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub enabled: bool,
}

pub(crate) fn current_skin() -> Option<SkinScope> {
    SKIN.with(|s| s.borrow().clone())
}

impl Paint<'_> {
    /// Asks for another frame `seconds` from now, for work a paint started and will find
    /// finished later, such as a picture being decoded on a thread. It is what
    /// [`EventCtx::redraw_after`] does, for the one place that has no `EventCtx`.
    #[track_caller]
    pub fn redraw_after(&self, seconds: f32) {
        if seconds.is_finite() {
            let seconds = seconds.max(0.0);
            crate::costs::asked(seconds);
            PAINT_WAKE.set(Some(PAINT_WAKE.get().map_or(seconds, |at| at.min(seconds))));
        }
    }

    /// Whether the widget has keyboard-initiated focus (`:focus-visible`), as opposed to a mouse click.
    /// Scoped by `Ui::draw` without adding a breaking field to `Paint`.
    #[must_use]
    pub fn focus_visible(&self) -> bool {
        self.focused && PAINT_FOCUS_VISIBLE.get()
    }

    /// Draw the skin's sprite `name` in `state` over `dest`, tinted, when the [`Ui`](crate::Ui) being painted has
    /// a skin that has it. Says whether it did; a widget that gets `false` paints itself with the theme.
    pub fn skin(&mut self, name: &str, state: SkinState, dest: Rect, tint: Color) -> bool {
        let Some(scope) = SKIN.with(|s| s.borrow().clone()) else {
            return false;
        };
        match &scope.pack {
            Some(pack) => scope
                .renderer
                .draw_pack(self.canvas, pack, name, state, dest, tint),
            None => scope.renderer.draw(self.canvas, name, state, dest, tint),
        }
    }

    /// The content insets of a skin sprite, zero when there is no skin or it has no such sprite.
    pub fn skin_insets(&self, name: &str, state: SkinState) -> horizon_core::Insets {
        SKIN.with(|s| {
            s.borrow()
                .as_ref()
                .map(|scope| scope.renderer.content_insets(name, state))
                .unwrap_or_default()
        })
    }
}

/// Mutable event/update context passed to widgets.
pub struct EventCtx {
    pub bounds: Rect,
    pub viewport: Rect,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub enabled: bool,
    pub font: Font,
    actions: Vec<Action>,
    consumed: bool,
    pub(crate) text_focus: bool,
    request_focus: Option<bool>,
    hands_back_focus: bool,
    capture: Option<bool>,
    redraw: bool,
    smooth: bool,
    relayout: bool,
    redraw_after: Option<f32>,
    clipboard: Option<String>,
    pub(crate) context_menu_clipboard: Option<String>,
    ime_area: Option<Rect>,
    context_menu: Option<Vec2>,
}

impl EventCtx {
    pub fn new(
        bounds: Rect,
        viewport: Rect,
        focused: bool,
        hovered: bool,
        pressed: bool,
        enabled: bool,
        font: Font,
    ) -> Self {
        Self {
            bounds,
            viewport,
            focused,
            hovered,
            pressed,
            enabled,
            font,
            actions: Vec::new(),
            consumed: false,
            text_focus: false,
            request_focus: None,
            hands_back_focus: false,
            capture: None,
            redraw: false,
            smooth: false,
            relayout: false,
            redraw_after: None,
            clipboard: None,
            context_menu_clipboard: None,
            ime_area: None,
            context_menu: None,
        }
    }

    pub fn emit(&mut self, action: Action) {
        self.actions.push(action);
    }

    pub fn consume(&mut self) {
        self.consumed = true;
    }

    pub fn focus(&mut self) {
        self.request_focus = Some(true);
    }

    /// Release this widget's keyboard focus once its current callback returns.
    /// Does not clear navigation selection or another widget's focus.
    pub fn blur(&mut self) {
        self.request_focus = Some(false);
    }

    /// Gives the keyboard to the widget that had it before this one took it, for a menu that is put away.
    pub fn hand_back_focus(&mut self) {
        self.hands_back_focus = true;
    }

    pub(crate) fn hands_back_focus(&self) -> bool {
        self.hands_back_focus
    }

    pub(crate) fn wants_blur(&self) -> bool {
        self.request_focus == Some(false)
    }

    pub fn capture(&mut self) {
        self.capture = Some(true);
    }

    pub fn release(&mut self) {
        self.capture = Some(false);
    }

    #[track_caller]
    pub fn redraw(&mut self) {
        crate::costs::asked(0.0);
        self.redraw = true;
    }

    /// Say that the widget's size or the place of its children changed in a way the runtime cannot see from what
    /// the widget reports (its `measure`, insets, offset and which children it shows are looked at after every
    /// call that asked for a redraw). The widget, and what its size comes from, is laid out again.
    #[track_caller]
    pub fn relayout(&mut self) {
        crate::costs::asked(0.0);
        self.relayout = true;
        self.redraw = true;
    }

    /// Ask the host for the next display-paced frame. Renew while motion is active.
    #[track_caller]
    pub fn request_smooth(&mut self) {
        crate::costs::asked(0.0);
        self.smooth = true;
    }

    /// Opens what [`Widget::context_menu_at`] has for a point, for a widget that only knows after the press that a menu
    /// is wanted.
    pub fn open_context_menu(&mut self, point: Vec2) {
        self.context_menu = Some(point);
    }

    /// Where a menu was asked for, once.
    pub fn take_context_menu(&mut self) -> Option<Vec2> {
        self.context_menu.take()
    }

    pub(crate) fn smooth_requested(&self) -> bool {
        self.smooth
    }

    #[track_caller]
    pub fn redraw_after(&mut self, seconds: f32) {
        let seconds = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        crate::costs::asked(seconds);
        self.redraw_after = Some(match self.redraw_after {
            Some(current) => current.min(seconds),
            None => seconds,
        });
    }

    /// An empty text is not taken, what was copied before stays.
    pub fn copy_text(&mut self, text: String) {
        if !text.is_empty() {
            self.clipboard = Some(text);
        }
    }

    /// Say where the caret is (the area of the text being composed), for the host to put the system's input
    /// method window beside. Text widgets call it while focused.
    pub fn set_ime_area(&mut self, area: Rect) {
        self.ime_area = Some(area);
    }

    pub(crate) fn take_ime_area(&mut self) -> Option<Rect> {
        self.ime_area.take()
    }

    /// A context for a child this widget hosts and routes events to itself (one that is not a node of the
    /// [`Ui`](crate::Ui)): the same viewport, font, enabled and text-focus state and what a menu pastes, the child's own `bounds`,
    /// and nothing asked for yet. `focused`, `hovered` and `pressed` start as this widget's; set them on the
    /// result when the child's differ. Give it back to [`EventCtx::absorb`] after the child has run.
    pub fn nested(&self, bounds: Rect) -> EventCtx {
        let mut child = EventCtx::new(
            bounds,
            self.viewport,
            self.focused,
            self.hovered,
            self.pressed,
            self.enabled,
            self.font.clone(),
        );
        child.text_focus = self.text_focus;
        child.context_menu_clipboard = self.context_menu_clipboard.clone();
        child
    }

    /// Takes what a hosted child asked for during a call (see [`EventCtx::nested`]) as if this widget had
    /// asked for it: its actions go out in order, a wish for the keyboard or the pointer (or to let either go)
    /// is this widget's, and its redraw, relayout, smooth frames, timer, clipboard text and caret area carry over. Says
    /// whether the child consumed the event. A release this widget has already asked to keep as a capture
    /// is not undone by the child.
    pub fn absorb(&mut self, mut child: EventCtx) -> bool {
        self.actions.append(&mut child.actions);
        self.consumed |= child.consumed;
        self.hands_back_focus |= child.hands_back_focus;
        match child.request_focus {
            Some(true) => self.request_focus = Some(true),
            Some(false) if self.request_focus != Some(true) => self.request_focus = Some(false),
            _ => {}
        }
        match child.capture {
            Some(true) => self.capture = Some(true),
            Some(false) if self.capture != Some(true) => self.capture = Some(false),
            _ => {}
        }
        self.redraw |= child.redraw;
        self.relayout |= child.relayout;
        self.smooth |= child.smooth;
        if let Some(after) = child.redraw_after {
            self.redraw_after(after);
        }
        if child.clipboard.is_some() {
            self.clipboard = child.clipboard.take();
        }
        if child.ime_area.is_some() {
            self.ime_area = child.ime_area.take();
        }
        self.context_menu = child.context_menu.or(self.context_menu);
        child.consumed
    }

    /// Runs `f` with a [`nested`](EventCtx::nested) context for a hosted child at `bounds` and absorbs what
    /// it asked for. Gives back the child's result and whether it consumed the event:
    /// `let (_, taken) = ctx.forward(rect, |c| child.event(c, event));`
    pub fn forward<R>(&mut self, bounds: Rect, f: impl FnOnce(&mut EventCtx) -> R) -> (R, bool) {
        let mut child = self.nested(bounds);
        let result = f(&mut child);
        let consumed = self.absorb(child);
        (result, consumed)
    }

    /// The same for a part of a control that is several in one. It has the keyboard only while the whole has it and it is the one
    /// that was reached.
    pub fn forward_to<R>(&mut self, bounds: Rect, is_reached: bool, f: impl FnOnce(&mut EventCtx) -> R) -> (R, bool) {
        self.forward(bounds, |child| {
            child.focused &= is_reached;
            f(child)
        })
    }

    /// What a hosted child asked for so far, taken out of its context before [`absorb`](EventCtx::absorb), for a widget that
    /// answers to some of it itself. What should go out of this widget is said again with [`emit`](EventCtx::emit).
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    /// Whether the event has been taken, so that nothing else gets it.
    pub fn consumed(&self) -> bool {
        self.consumed
    }

    pub(crate) fn wants_focus(&self) -> bool {
        self.request_focus == Some(true)
    }

    pub(crate) fn capture_request(&self) -> Option<bool> {
        self.capture
    }

    pub(crate) fn needs_relayout(&self) -> bool {
        self.relayout
    }

    pub(crate) fn needs_redraw(&self) -> bool {
        self.redraw
    }

    pub(crate) fn redraw_after_seconds(&self) -> Option<f32> {
        self.redraw_after
    }

    pub(crate) fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }
}

/// The context passed to a widget's update, with the same outputs as an event.
pub type TickCtx = EventCtx;

/// How a widget that is arriving or leaving is drawn: its whole subtree scaled about `pivot` and moved by
/// `offset`, its children at `children_opacity`. The widget fades its own paint itself. See
/// [`Widget::presentation`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presentation {
    pub pivot: Vec2,
    pub scale: f32,
    pub offset: Vec2,
    pub children_opacity: f32,
}

/// A retained UI widget.
///
/// A widget measures itself, paints into the bounds the [`Ui`](crate::Ui) gave it and reacts to the events the `Ui`
/// routes to it through an [`EventCtx`]. Only `measure` and `paint` are required.
///
/// Resolve authored display keys with [`crate::localization::current`] or
/// [`crate::localization::with_text`] wherever their text affects sizing,
/// painting or hit testing. Store the original key so a language switch can
/// remeasure it. Leave user-entered text and document contents literal.
///
/// A widget that holds children (a panel, a window, a scroll area) leaves their arrangement to the `Ui` and
/// `horizon_layout`, and says through the child hooks where they start, whether they show and whether they are cut
/// off at its edge.
pub trait Widget: std::any::Any {
    /// The type of the control, which [`costs`](crate::costs) counts it under.
    fn kind_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
    /// Consumers opt in once on attachment. Delivery precedes layout, tick and input.
    fn uses_host_surface(&self) -> bool {
        false
    }
    fn set_host_surface(&mut self, _host: Option<SurfaceContext>) -> bool {
        false
    }

    /// Hosts own interactive geometry and cannot be offset by a text-only decorator.
    fn owns_chrome_bounds(&self) -> bool {
        self.window_panel().is_some() || self.uses_host_surface()
    }

    /// Window controls can be nested inside style/skin decorators.
    fn window_panel(&self) -> Option<&crate::panels::WindowPanel> {
        None
    }
    fn window_panel_mut(&mut self) -> Option<&mut crate::panels::WindowPanel> {
        None
    }

    /// None leaves the nearest enclosing panel in effect.
    fn provided_surface(&self, _theme: &crate::Theme) -> Option<SurfaceContext> {
        None
    }

    /// Called on attachment and when the effective theme or appearance changes,
    /// before measurement and input. Forward to privately managed child widgets.
    fn theme_changed(&mut self, _theme: &Theme) {}

    /// Effective pixels per layout unit and native display density. Delivered
    /// before measuring on attach and whenever either value changes.
    fn scale_changed(&mut self, _ui_scale: f32, _display_scale: f32) {}

    /// Resolve pending font-dependent changes before the first measurement
    /// and when the runtime drains a queued widget mutation. Return true if
    /// the result needs repainting even when the measured size stays the same.
    fn prepare_measure(&mut self, _font: &Font) -> bool {
        false
    }

    /// Whether the program changed something here that no frame shows yet. The runtime asks after the program had it in its hands
    /// (`Ui::get_mut`) and draws once more, so the program asks for no frame itself. The answer is no again after the next tick,
    /// which calls `ctx.redraw()`.
    fn wants_drawing(&self) -> bool {
        false
    }

    /// Top and bottom alpha ramp lengths within the clipped child viewport.
    fn child_fade(&self, _content: Rect) -> Option<(f32, f32)> {
        None
    }

    /// Extra pixels around `bounds` that the widget's drop shadows or outer rings occupy.
    /// `Ui::draw` expands the node's paint scissor by this amount so elevated surfaces are never clipped.
    fn visual_outset(&self) -> f32 {
        0.0
    }

    /// Extra pixels outside `bounds` that still accept pointer hits (e.g. a floating window's
    /// outer resize border).
    fn hit_outset(&self) -> f32 {
        0.0
    }

    /// Optional unclipped full-viewport scrim drawn behind this widget before its clip scissor.
    fn backdrop_scrim(&self, _theme: &Theme) -> Option<Color> {
        None
    }

    /// The size the widget wants for itself, without children, in logical pixels.
    fn measure(&self, font: &Font, available: Vec2) -> Vec2;
    /// Paint into `ctx.bounds`.
    fn paint(&self, ctx: &mut Paint<'_>);
    /// Whether internal geometry moved during this tick. Snapshot its previous
    /// position in tick and request a redraw when the current position changes.
    /// The runtime checks this after tick and input to invalidate retained frames.
    fn interpolating(&self) -> bool {
        false
    }
    /// Paint current content at an intermediate position without advancing time
    /// or changing hit testing. Captured widgets and reduced motion use 1.
    fn paint_between(&self, ctx: &mut Paint<'_>, _fraction: f32) {
        self.paint(ctx);
    }
    /// React to an event. Call [`EventCtx::consume`] to keep it from the widget's parent.
    fn event(&mut self, _ctx: &mut EventCtx, _event: &Event) {}
    /// A key press, offered once to every shown, enabled widget before the focused widget has it (inside the
    /// modal widget while there is one, the front widgets first), for accelerators that work wherever the
    /// keyboard is, a menu bar's shortcuts. [`EventCtx::consume`] it to end the pass and keep the press from the
    /// focused widget. Besides presses it gets the moment Alt is let go of, if nothing else happened while it was held.
    fn shortcut(&mut self, _ctx: &mut EventCtx, _event: &Event) {}
    /// What the pointer looks like at `point` while it is over the widget (or over a child that says nothing),
    /// `None` for what the parent says, in the end the ordinary arrow.
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        None
    }
    /// Whether the widget can have the keyboard (Tab stops here, a press gives it the keyboard).
    fn focusable(&self) -> bool {
        false
    }
    /// Whether the widget takes text from the keyboard, so the host turns the system's input method on while it
    /// has the keyboard.
    fn accepts_text(&self) -> bool {
        false
    }
    /// Called when keyboard Tab navigation moves focus onto this widget from outside.
    /// `reverse` is `true` for Shift+Tab (entering from the end).
    fn focus_entered(&mut self, _reverse: bool) {}
    /// Called before `tick` when a wheel/scroll event in the same update targets this widget
    /// (respecting capture, hit testing, clipping, modal scope, and enabled state).
    /// Lets scrolling containers cancel pending programmatic reveals before `tick` consumes them.
    fn cancel_pending_scroll(&mut self) {}
    /// Whether the focused widget gets Tab itself, to indent or to step through its own parts, instead of the
    /// focus moving to the next widget. Ctrl+Tab and Alt+Tab always reach the widget.
    fn wants_tab(&self) -> bool {
        false
    }
    /// Somewhere of its own to send the focus when Tab (`by` is 1) or Shift+Tab (`by` is -1) is pressed while this
    /// widget has the keyboard: a widget in the tree that is shown, enabled and takes the keyboard (anywhere else
    /// it is left to the focus order). The way a field hands Tab to the next field of its own form. The target
    /// is scrolled into view and told it was entered ([`focus_entered`](Self::focus_entered)).
    fn tab_to(&self, _by: i32) -> Option<crate::WidgetId> {
        None
    }
    /// Whether the widget scrolls its content with the wheel or a finger's drag (a scroll panel, a list, an
    /// editor), as opposed to merely being in the way of one. A host that looks for what to scroll asks
    /// [`Ui::accepts_scroll`](crate::Ui::accepts_scroll).
    fn accepts_scroll(&self) -> bool {
        false
    }
    /// Use current layout bounds when scrollability depends on overflow.
    /// The default preserves widgets with fixed or internally tracked extents.
    fn accepts_scroll_in(&self, _bounds: Rect) -> bool {
        self.accepts_scroll()
    }
    /// Returns `true` only when middle-clicking this point performs an explicit widget action
    /// (for example closing a tab header), preventing root middle-click autoscroll from engaging.
    fn claims_middle_click(&self, _bounds: Rect, _point: Vec2) -> bool {
        false
    }

    /// Which axes can scroll from this point, in horizontal and vertical order.
    fn can_autoscroll_at(&self, _bounds: Rect, _point: Vec2) -> (bool, bool) {
        (false, false)
    }

    /// The pointer came over the area this widget scrolls, or left it. Of areas inside one another only the
    /// innermost that has something to scroll is told, once for each change and not for every move of the pointer.
    /// Returns whether the widget wants to be painted again.
    fn scroll_area_hovered(&mut self, _is_over: bool) -> bool {
        false
    }

    /// Move the content offset by pixels. Returns whether it changed.
    fn autoscroll_at(&mut self, _bounds: Rect, _anchor: Vec2, _delta_px: Vec2) -> bool {
        false
    }

    /// The help text that shows when the pointer rests on the widget, `None` for none (a tooltip set on the
    /// `Ui` for the widget wins). See `Ui::tooltip`.
    fn tooltip(&self) -> Option<&str> {
        None
    }
    /// The tooltip for the part of this widget under the pointer.
    fn tooltip_at(&self, _bounds: Rect, _point: Vec2) -> Option<String> {
        self.tooltip().map(str::to_owned)
    }

    /// The context menu for this point, if any.
    fn context_menu_at(&self, _bounds: Rect, _point: Vec2) -> Vec<crate::ContextMenuEntry> {
        Vec::new()
    }

    /// Handle a selected item. False leaves the action for the host.
    fn on_context_menu_action(&mut self, _id: &str, _ctx: &mut EventCtx) -> bool {
        false
    }

    /// How an arriving or leaving widget draws its subtree, `None` (the usual) for as it is.
    fn presentation(&self, _bounds: Rect) -> Option<Presentation> {
        None
    }

    /// For a widget that is as tall as its contents: called before its children are measured.
    fn begin_content_fit(&self) {}
    /// The height the children asked for together, before [`child_insets`](Self::child_insets) is read again.
    fn end_content_fit(&self, _height: f32) {}

    /// Whether the pointer can land on the widget itself. A widget that says no is passed through: what is behind
    /// it gets the pointer, and its children (which say for themselves) can still be hit.
    fn hit_test_visible(&self) -> bool {
        true
    }
    /// Whether pressing this widget or any descendant inside it leaves keyboard focus on
    /// whatever currently holds it (C# `LeavesFocus` / `PreserveFocus`, e.g. a title bar,
    /// toolbar, or autocomplete popup). Overridable per node via [`Ui::set_preserve_focus`](crate::Ui::set_preserve_focus).
    fn leaves_focus(&self) -> bool {
        false
    }
    /// A leaving surface can still cover the pointer while its controls no longer accept input.
    fn shields_pointer(&self, _modal: bool) -> bool {
        false
    }
    /// Whether this subtree still accepts input. Exiting panels continue to tick and paint.
    fn subtree_interactive(&self) -> bool {
        self.window_panel().is_none_or(|w| w.is_open())
    }
    /// Refine a hit inside the clipped bounds, in the same local coordinates as paint.
    /// Children and separate popup hit regions are tested independently.
    fn contains_hit_point(&self, _bounds: Rect, _font: &Font, _point: Vec2) -> bool {
        true
    }
    /// Called every update for every shown widget, with the seconds since the last.
    fn tick(&mut self, _ctx: &mut TickCtx, _dt: f32) {}
    /// Where the widget has a popup or an overlay (a dropdown's list, a dialog's scrim), given where the
    /// widget is. The area is hit-tested before everything else and painted by [`paint_overlay`](Self::paint_overlay)
    /// after everything else.
    fn overlay_bounds(&self, _bounds: Rect, _viewport: Rect) -> Option<Rect> {
        None
    }
    /// Whether the overlay owns outside clicks and suppresses hover help.
    fn popup_overlay(&self) -> bool {
        true
    }
    /// Whether the arrows up and down would open a list now. In a menu they pass it by, or a gamepad would never get to
    /// what comes after it, and Enter opens it.
    fn opens_with_arrows(&self) -> bool {
        false
    }
    /// Painted overlays may have a smaller pointer target, e.g. a scrollbar.
    fn overlay_hit_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        self.overlay_bounds(bounds, viewport)
    }
    /// Reveal a descendant in screen coordinates. Returns whether children moved.
    fn reveal_descendant(&mut self, _bounds: Rect, _target: Rect) -> bool {
        false
    }
    /// Paint the overlay in the area of [`overlay_bounds`](Self::overlay_bounds). `ctx.bounds` stays the widget's own.
    fn paint_overlay(&self, _ctx: &mut Paint<'_>) {}
    /// Whether the children are cut off at the widget's edge, inside its [`child_insets`](Self::child_insets), for
    /// painting and for pointer hits.
    fn clips_children(&self) -> bool {
        false
    }
    /// Whether the child at `index` (counting from the first child added) is shown, for a widget that shows one
    /// of its children at a time (the selected page of a tab panel). A child that is not shown is not laid out,
    /// painted, hit or given the keyboard.
    fn child_shown(&self, _index: usize) -> bool {
        true
    }
    /// The glass the widget sits on, painted by the host under the UI (see `Ui::glass_panes`). Its `rect` is
    /// replaced by where the widget is. A glass set on the `Ui` for the widget wins.
    fn glass(&self) -> Option<GlassParams> {
        None
    }
    /// Whether the children are shown at all (a folded section shows none).
    fn shows_children(&self) -> bool {
        true
    }
    /// How far the children are moved from where the layout puts them, for scrolling.
    fn center_accessory(&self) -> Option<crate::WidgetId> {
        None
    }
    fn set_accessory_bounds(&mut self, _area: Option<Rect>, _leading_width: f32) {}
    fn child_offset(&self) -> glam::Vec2 {
        glam::Vec2::ZERO
    }
    /// The room round the children that is the widget's own (a title bar, a border), part of its size.
    fn child_insets(&self) -> horizon_core::Insets {
        horizon_core::Insets::default()
    }
    /// How large the children are together, before [`child_offset`](Self::child_offset), set after every layout.
    fn set_content_size(&mut self, _size: glam::Vec2) {}
    /// The pointer is about to be taken away while the widget drags something. What it has reached stays as it is, as if the button
    /// had been let go there. Without this the [`Phase::Cancel`](horizon_input::Phase::Cancel) that follows takes it back.
    fn keep_drag(&mut self) {}
    /// What the widget is, what it is called and what it holds, for a screen reader or a test, with the parts of it that can be used by
    /// themselves. The widgets in it say it for themselves. `None` for one that is only there for how the others stand.
    fn access_node(&self, _bounds: Rect) -> Option<crate::accessibility::AccessNode> {
        None
    }
}
