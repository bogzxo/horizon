//! The retained widget tree of Horizon.UI: [`Ui`] owns the widgets, lays them out with `horizon_layout`, routes
//! input to them, keeps the keyboard focus, the pointer capture and the hover, and paints them through a `Canvas`.
//!
//! How input travels:
//!
//! - **Pointer** presses and moves go to the widget under the pointer (a popup that is open comes first, a modal
//!   widget keeps everything else out), or to the widget that captured the pointer. An event a widget does not
//!   [`consume`](EventCtx::consume) *bubbles* to its parent, so a window sees the presses inside it.
//! - **A press** gives the keyboard to what it landed on, or to the closest parent that takes it (a click on a
//!   window's title bar leaves the keyboard with the window). On nothing it lets go, unless a modal widget is up.
//!   A press outside an open popup tells the popup, so that it can close.
//! - **Keys, text, composition and paste** go to the focused widget and bubble up from it. A key nobody consumes
//!   moves the focus: Tab and Shift+Tab step, the arrows go to the closest widget in that direction
//!   ([`FocusNavigator`]), kept inside the modal widget while there is one. Tab steps before the widget sees it,
//!   unless the widget says [`Widget::wants_tab`] (an editor that indents with it).
//! - **Scrolling** goes to the captured widget, else the one under the pointer, and bubbles.
//!
//! A modal widget takes the keyboard when it opens and hands it back when it goes. Widgets clip their children
//! with [`Widget::clips_children`], scroll them with [`Widget::child_offset`] and put room round them with
//! [`Widget::child_insets`]; [`Widget::set_content_size`] tells a scrolling widget how large its content is.

use crate::accessibility::AccessNode;
use crate::compositor::{OFFSCREEN, is_offscreen};
use crate::costs::{self, Work};
use crate::menus::{ContextPopup, InnerMenu, MenuAnswer, rows_of};
use crate::scratch::Scratch;
use crate::navigation::{FocusNavigator, NavAction, NavDirection, UiFocusHost};
use crate::panels::{WindowPanel, window_action};
use crate::skin::renderer::{SkinRenderer, SkinState};
use crate::skin::{AssetResolver, SkinPack};
use crate::theme::{self, Theme};
use crate::tip::{DELAY, ENTRANCE, MARGIN, Said, Sheet, WARM};
use crate::visual::{ResizeDrag, ResizeEdges, Visual, VisualValue};
use crate::widget::{Action, Appearance, Cursor, Drawing, EventCtx, Paint, SkinGuard, SkinScope, Widget};
use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_core::diagnostics::SlowRender;
use horizon_graphics::effects::GlassParams;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, Gamepad, GamepadInput, InputEvent, InputState, Key, Phase, Pointer, PointerKind, Scroll};
use horizon_layout::{self, Dirty, Invalidation, Item, Style, is_relayout_boundary};
use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Stable widget identifier. A removed widget's id never names another widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(u64);

impl WidgetId {
    fn index(self) -> usize {
        (self.0 & 0xffff_ffff) as usize
    }
    fn generation(self) -> u32 {
        (self.0 >> 32) as u32
    }
    fn new(index: usize, generation: u32) -> Self {
        Self(((generation as u64) << 32) | index as u64)
    }
}

/// Which keys a [`Ui`] gets, see [`Ui::set_keys`]. A pointer works in all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keys {
    #[default]
    All,
    /// Those that a game under it leaves. Its arrows and Space are for walking and jumping, so they choose nothing until
    /// something is chosen, which Tab does, and Escape lets go of it again. A press of the pointer chooses nothing either,
    /// or the next Space would press the same button, but a box to type in still gets the keyboard.
    OverAGame,
    /// All, with something always chosen, at first what comes first. A gamepad chooses with its arrows and its left stick
    /// and presses with A.
    Menu,
    /// None, because something over it has them. What was chosen stays so for when they come back.
    None,
}

impl Keys {
    /// What a menu has a use for at any time, and the game under it none.
    pub const OF_A_MENU: [Key; 7] =
        [Key::Up, Key::Down, Key::Left, Key::Right, Key::Enter, Key::KeypadEnter, Key::Space];
    /// The same on a gamepad.
    pub const PAD_OF_A_MENU: [GamepadInput; 9] = [
        GamepadInput::A,
        GamepadInput::DPadUp,
        GamepadInput::DPadDown,
        GamepadInput::DPadLeft,
        GamepadInput::DPadRight,
        GamepadInput::LeftStickUp,
        GamepadInput::LeftStickDown,
        GamepadInput::LeftStickLeft,
        GamepadInput::LeftStickRight,
    ];
}

/// The seconds a gamepad's arrow is held in a menu until it steps again, and from then on from step to step.
const PAD_WAITS: f32 = 0.4;
const PAD_REPEATS: f32 = 0.12;

struct Node {
    queued_for_measure: bool,
    queued_for_style: bool,
    generation: u32,
    widget: Box<dyn Widget>,
    parent: Option<WidgetId>,
    children: Vec<WidgetId>,
    style: Style,
    name: Option<String>,
    bounds: Rect,
    // First position this tick, even if constraints arrange the node several times.
    layout_tick: u64,
    previous_origin: Vec2,
    previous_right: f32,
    visible: bool,
    enabled: bool,
    modal: bool,
    opacity: f32,
    z: i32,
    /// The layer the widget is on, with everything inside it that names none of its own.
    layer: Option<String>,
    glass: Option<GlassParams>,
    /// What a layout asks beyond the style, see [`Visual`]. Nothing until a program or a layout sets some.
    visual: Option<Box<Visual>>,
    tooltip: Option<String>,
    /// What it is called for somebody who doesn't see it, see [`Ui::set_access_name`].
    access_name: Option<String>,
    /// Whether the pointer can land on the node itself, see [`Widget::hit_test_visible`].
    hit_visible: bool,
    /// Runtime override matching C# `Panel.PreserveFocus`: pressing this node or any descendant
    /// leaves keyboard focus where it is.
    preserve_focus: bool,
    /// What the widget reported when it was last laid out, to tell from the outside that it has changed since.
    laid: Option<Laid>,
    /// Its own face instead of the one of all widgets, see [`Ui::set_font`].
    font: Option<Font>,
}

/// What a widget said about its layout when it was laid out.
#[derive(Clone, Debug, PartialEq)]
struct Laid {
    /// The room it was measured in, which is what a later measure is compared at.
    inner_available: Vec2,
    intrinsic: Vec2,
    insets: Insets,
    offset: Vec2,
    shows_children: bool,
    shown: Vec<bool>,
}

/// A measure that is still good: the room it was for, what came out, the room inside the insets and the widget's
/// own part of it.
#[derive(Clone, Copy, Debug)]
struct Measured {
    available: Vec2,
    size: Vec2,
    inner_available: Vec2,
    intrinsic: Vec2,
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// What one update gathers from the widgets it ran.
#[derive(Default)]
struct FrameOutput {
    redraw: bool,
    smooth: bool,
    redraw_after: Option<f32>,
    clipboard: Option<String>,
    /// A widget asked for the pointer during the event being routed.
    captured: bool,
    ime_area: Option<Rect>,
}

impl FrameOutput {
    fn absorb(&mut self, ctx: &mut EventCtx) {
        self.redraw |= ctx.needs_redraw();
        self.smooth |= ctx.smooth_requested();
        if let Some(after) = ctx.redraw_after_seconds() {
            self.redraw_after = Some(match self.redraw_after {
                Some(cur) => cur.min(after),
                None => after,
            });
        }
        if let Some(text) = ctx.take_clipboard() {
            self.clipboard = Some(text);
        }
        if let Some(area) = ctx.take_ime_area() {
            self.ime_area = Some(area);
        }
    }
}

struct Autoscroll {
    target: WidgetId,
    anchor: Vec2,
    pointer: Vec2,
    axes: (bool, bool),
    pressed_at: f64,
    held_for: f32,
    dragged: bool,
    latched: bool,
    /// When true, `step_autoscroll` falls back to bubbling a pixel-unit `Scroll` event
    /// if the target widget does not override `autoscroll_at`.
    via_scroll_event: bool,
}

/// A swipe of a trackpad that is going on, or gliding after the fingers are up.
#[derive(Debug, Clone, Copy)]
struct Swipe {
    widget: WidgetId,
    /// The widget moved with it. Until one does, it is only what lay under the pointer.
    taken: bool,
    lifted: bool,
}

/// Retained widget tree runtime.
pub struct Ui {
    locale: crate::localization::Locale,
    active_locale: crate::localization::Locale,
    slots: Vec<Slot>,
    free: Vec<usize>,
    roots: Vec<WidgetId>,
    focused: Option<WidgetId>,
    /// The host of this UI has the keyboard in another part of the window.
    keyboard_elsewhere: bool,
    navigation_selection: Option<WidgetId>,
    reveal_selection: bool,
    hovered: Option<WidgetId>,
    /// The innermost widget under the pointer that has something to scroll, see [`Widget::scroll_area_hovered`].
    scroll_area: Option<WidgetId>,
    capture: Option<WidgetId>,
    blocked_releases: Vec<(PointerKind, u64, horizon_input::MouseButton)>,
    /// The last press that went into a popup or a modal widget, and which one, until it is let go.
    pressed_above: Option<(PointerKind, u64, horizon_input::MouseButton, WidgetId)>,
    actions: VecDeque<(WidgetId, Action)>,
    redraw: bool,
    smooth: bool,
    autoscroll: Option<Autoscroll>,
    pub(crate) autoscroll_speed: f32,
    /// How much further a notch of the wheel goes, see [`set_scroll_speed`](Self::set_scroll_speed).
    scroll_speed: f32,
    redraw_after: Option<f32>,
    clipboard: Option<String>,
    viewport: Rect,
    scale: f32,
    display_scale: f32,
    pub theme: Theme,
    pub font: Font,
    /// The font of the interface when it was last looked at. As long as `font` is this one it follows [`Font::set_ui`].
    usual_font: Font,
    last_pointer: Vec2,
    /// Hover help for a standalone tree (a compositor draws its own).
    tip: StandaloneTip,
    tooltip_dismiss_requested: bool,
    context_menu: Option<ContextPopup>,
    menu_font: Option<Font>,
    context_menu_actions: Vec<(WidgetId, String)>,
    /// Alt went down and nothing else has happened since, so letting go of it is for the menu bar.
    alt_alone: bool,
    /// Who took the keyboard last, and who had it before.
    focus_before: Option<(WidgetId, Option<WidgetId>)>,
    last_copied_text: Option<String>,
    /// Widgets put away with [`dismiss`](Self::dismiss), still painted while they leave, and the seconds they have left.
    leaving: Vec<(WidgetId, f32)>,
    /// The last pointer was a finger or a pen, which hovers nothing once it is up.
    touch: bool,
    soft_keyboard: bool,
    pub(crate) pan_from: Option<WidgetId>,
    swipe: Option<Swipe>,
    navigator: FocusNavigator,
    /// An arrow key that nobody consumed is down, so the navigator repeats it while it is held.
    arrow_held: bool,
    /// See [`set_keys`](Self::set_keys).
    keys: Keys,
    /// `keys` became [`Keys::Menu`] since the last update.
    opened: bool,
    /// What a gamepad holds down in a menu, as the key it stands for, and the seconds until that comes again.
    pad_way: Option<(Key, f32)>,
    pad_enter: bool,
    /// See [`escape_unused`](Self::escape_unused).
    escape_unused: bool,
    /// See [`used_keys`](Self::used_keys) and [`used_buttons`](Self::used_buttons).
    used_keys: Vec<Key>,
    used_buttons: Vec<horizon_input::MouseButton>,
    /// Keys the host used for itself, and whether that press is still to come. See [`take_key`](Self::take_key).
    taken_keys: Vec<(Key, bool)>,
    /// The keyboard moved about the UI last, which is when a ring round what has it is drawn.
    focus_visible: bool,
    /// Modal widgets that took the keyboard, each with who had it before, outermost first.
    surface_consumers: Vec<WidgetId>,
    modal_stack: Vec<(WidgetId, Option<WidgetId>)>,
    window_actions: bool,
    measure_cache: RefCell<HashMap<WidgetId, Measured>>,
    /// Which widgets are out of date for layout. A widget that is clean keeps what it measured.
    dirty: Invalidation<WidgetId>,
    /// Something may be dirty, so the next layout has work to look for.
    layout_pending: bool,
    /// The viewport and the font's measure of a probe string at the last layout; a change of either is a change
    /// of everything.
    laid_viewport: Option<Rect>,
    laid_font: Option<Font>,
    /// Widgets whose style was handed out for change, so that they are looked at for being a relayout boundary.
    style_touched: Vec<WidgetId>,
    /// The edge being dragged and the node it belongs to, which has the pointer until it is let go.
    resizing: Option<WidgetId>,
    /// The node whose edges the pointer is on, and which.
    grip_hover: Option<(WidgetId, ResizeEdges)>,
    /// Widgets that may have changed what they report (a program held them mutably, they asked for a redraw), to
    /// be compared with what they reported the last time.
    touched: Vec<WidgetId>,
    /// Those of them that a layout went over and that still wait for the tick in which they ask to be drawn.
    behind: Vec<WidgetId>,
    hidden_layers: HashSet<String>,
    /// Counts every change that can alter what is painted, for caches of painted output to compare.
    generation: u64,
    appearance: Appearance,
    tick_id: u64,
    pointer_windows: Vec<WidgetId>,
    pub(crate) frame_fraction: f32,
    pub(crate) interpolating: bool,
    follow_system: bool,
    /// The theme before the system's appearance, a skin and the accessibility flags are applied to it.
    base_theme: Theme,
    /// It stands in a control of another one and has that one's theme as it is.
    is_inside: bool,
    /// What the last refresh made of `base_theme`, to tell a `theme` the program assigned itself.
    applied_theme: Theme,
    skin: Option<Arc<SkinPack>>,
    skin_renderer: Option<Arc<SkinRenderer>>,
    ime_area: Option<Rect>,
    popup_glass: Option<GlassParams>,
    cursor_override: Option<Cursor>,
    scratch_order: Vec<WidgetId>,
}

impl Ui {
    /// Select a standalone dictionary, or inherit the enclosing UI's language.
    pub fn set_locale(&mut self, locale: Option<crate::localization::LocaleSnapshot>) {
        self.locale.game = locale;
        self.sync_locale();
    }

    /// UI-specific translations take precedence over the game dictionary.
    pub fn set_strings(&mut self, strings: Option<crate::localization::LocaleSnapshot>) {
        self.locale.strings = strings;
        self.sync_locale();
    }

    pub fn resolve_text<'a>(&'a self, text: &'a str) -> &'a str {
        self.active_locale.resolve_text(text)
    }

    /// Run a host operation, such as synchronizing native window captions, with
    /// this UI's last synchronized game language and string overrides.
    pub fn with_locale<R>(&self, operation: impl FnOnce() -> R) -> R {
        let _scope = self.active_locale.enter();
        operation()
    }

    pub(crate) fn sync_locale(&mut self) -> crate::localization::Guard {
        let next = self.locale.over(&crate::localization::current());
        if !self.active_locale.same(&next) {
            self.active_locale = next;
            self.layout_all();
            self.invalidate();
        }
        self.active_locale.enter()
    }

    pub fn new() -> Self {
        Self {
            locale: Default::default(),
            active_locale: Default::default(),
            slots: Vec::new(),
            free: Vec::new(),
            roots: Vec::new(),
            focused: None,
            keyboard_elsewhere: false,
            navigation_selection: None,
            reveal_selection: false,
            hovered: None,
            scroll_area: None,
            capture: None,
            blocked_releases: Vec::new(),
            pressed_above: None,
            actions: VecDeque::new(),
            redraw: true,
            smooth: false,
            autoscroll: None,
            autoscroll_speed: 1.0,
            scroll_speed: 1.0,
            redraw_after: None,
            clipboard: None,
            viewport: Rect::ZERO,
            scale: 1.0,
            display_scale: 1.,
            theme: Theme::default(),
            font: Font::ui(),
            usual_font: Font::ui(),
            last_pointer: Vec2::ZERO,
            tip: StandaloneTip::default(),
            tooltip_dismiss_requested: false,
            context_menu: None,
            menu_font: None,
            context_menu_actions: Vec::new(),
            alt_alone: false,
            focus_before: None,
            last_copied_text: None,
            leaving: Vec::new(),
            touch: false,
            soft_keyboard: false,
            pan_from: None,
            swipe: None,
            navigator: FocusNavigator::new(),
            arrow_held: false,
            keys: Keys::All,
            opened: false,
            pad_way: None,
            pad_enter: false,
            escape_unused: false,
            used_keys: Vec::new(),
            used_buttons: Vec::new(),
            taken_keys: Vec::new(),
            focus_visible: false,
            surface_consumers: Vec::new(),
            modal_stack: Vec::new(),
            window_actions: false,
            measure_cache: RefCell::new(HashMap::new()),
            dirty: Invalidation::new(),
            layout_pending: true,
            laid_viewport: None,
            laid_font: None,
            style_touched: Vec::new(),
            resizing: None,
            grip_hover: None,
            touched: Vec::new(),
            behind: Vec::new(),
            hidden_layers: HashSet::new(),
            generation: 0,
            appearance: Appearance::default(),
            tick_id: 1,
            pointer_windows: Vec::new(),
            frame_fraction: 1.,
            interpolating: false,
            follow_system: false,
            base_theme: Theme::default(),
            is_inside: false,
            applied_theme: Theme::default(),
            skin: None,
            skin_renderer: None,
            ime_area: None,
            popup_glass: None,
            cursor_override: None,
            scratch_order: Vec::new(),
        }
    }

    // ---- tree ---------------------------------------------------------------------------------------------------

    /// Add a widget at the top of the tree.
    pub fn add(&mut self, widget: impl Widget) -> WidgetId {
        let id = self.alloc(widget);
        self.roots.push(id);
        self.dirty.insert(id, None, false);
        self.layout_pending = true;
        self.invalidate();
        id
    }

    /// Add a widget inside `parent`, after its other children. A `parent` that is gone makes the widget a root.
    pub fn add_child(&mut self, parent: WidgetId, widget: impl Widget) -> WidgetId {
        let id = self.alloc(widget);
        let parent = if self.is_alive(parent) {
            if let Some(node) = self.node_mut(id) {
                node.parent = Some(parent);
            }
            if let Some(p) = self.node_mut(parent) {
                p.children.push(id);
            }
            Some(parent)
        } else {
            self.roots.push(id);
            None
        };
        self.dirty.insert(id, parent, false);
        self.layout_pending = true;
        self.invalidate();
        id
    }

    pub fn get<T: Widget>(&self, id: WidgetId) -> Option<&T> {
        let widget: &dyn Widget = &*self.node(id)?.widget;
        let any: &dyn Any = widget;
        any.downcast_ref::<T>()
    }

    // A widget can be updated many times between layouts. Check its final measurements once.
    fn queue_measure_check(&mut self, id: WidgetId) {
        if let Some(node) = self.node_mut(id)
            && !node.queued_for_measure
        {
            node.queued_for_measure = true;
            self.touched.push(id);
        }
    }

    fn queue_style_check(&mut self, id: WidgetId) {
        if let Some(node) = self.node_mut(id)
            && !node.queued_for_style
        {
            node.queued_for_style = true;
            self.style_touched.push(id);
        }
    }

    pub(crate) fn window(&self, id: WidgetId) -> Option<&WindowPanel> {
        self.node(id)?.widget.window_panel()
    }

    pub(crate) fn window_mut(&mut self, id: WidgetId) -> Option<&mut WindowPanel> {
        self.queue_measure_check(id);
        self.layout_pending = true;
        self.node_mut(id)?.widget.window_panel_mut()
    }

    pub fn get_mut<T: Widget>(&mut self, id: WidgetId) -> Option<&mut T> {
        // The program may change what the widget measures, which is looked at before the next layout.
        self.queue_measure_check(id);
        self.layout_pending = true;
        let widget: &mut dyn Widget = &mut *self.node_mut(id)?.widget;
        let any: &mut dyn Any = widget;
        any.downcast_mut::<T>()
    }

    /// Whether `id` still names a widget of this tree.
    pub fn contains(&self, id: WidgetId) -> bool {
        self.is_alive(id)
    }

    pub fn set_name(&mut self, id: WidgetId, name: &str) {
        if let Some(node) = self.node_mut(id) {
            node.name = Some(name.to_owned());
        }
    }

    /// The name given with [`set_name`](Self::set_name).
    pub fn name(&self, id: WidgetId) -> Option<&str> {
        self.node(id)?.name.as_deref()
    }

    pub fn find(&self, name: &str) -> Option<WidgetId> {
        for (idx, slot) in self.slots.iter().enumerate() {
            if let Some(node) = &slot.node {
                if node.generation == slot.generation && node.name.as_deref() == Some(name) {
                    return Some(WidgetId::new(idx, slot.generation));
                }
            }
        }
        None
    }

    #[track_caller]
    pub fn set_style(&mut self, id: WidgetId, style: Style) {
        if let Some(node) = self.node_mut(id) {
            node.style = style;
            self.queue_style_check(id);
            self.layout_changed(id);
            self.invalidate();
        }
    }

    /// Snapshot local node properties, independent of ancestor visibility.
    pub(crate) fn restore_properties(&self, id: WidgetId) -> Option<impl FnOnce(&mut Ui) + use<>> {
        let node = self.node(id)?;
        let (style, name, visible, enabled, z, layer, glass, visual, tooltip) = (
            node.style,
            node.name.clone(),
            node.visible,
            node.enabled,
            node.z,
            node.layer.clone(),
            node.glass,
            node.visual.clone(),
            node.tooltip.clone(),
        );
        Some(move |ui: &mut Ui| {
            if let Some(n) = ui.node_mut(id) {
                n.style = style;
                n.name = name;
                n.visible = visible;
                n.enabled = enabled;
                n.z = z;
                n.layer = layer;
                n.glass = glass;
                n.visual = visual;
                n.tooltip = tooltip;
                ui.layout_changed(id);
                ui.invalidate();
            }
        })
    }

    pub fn style(&self, id: WidgetId) -> Option<&Style> {
        self.node(id).map(|n| &n.style)
    }

    #[track_caller]
    pub fn style_mut(&mut self, id: WidgetId) -> Option<&mut Style> {
        self.invalidate();
        self.queue_style_check(id);
        self.layout_changed(id);
        self.node_mut(id).map(|n| &mut n.style)
    }

    pub fn bounds(&self, id: WidgetId) -> Option<Rect> {
        self.node(id).map(|n| n.bounds)
    }

    #[track_caller]
    pub fn set_visible(&mut self, id: WidgetId, visible: bool) {
        if !visible && self.subtree_has_hover_tip(id) {
            self.dismiss_hover_tip();
        }
        if !visible && self.captured().is_some_and(|held| self.is_inside(held, id)) {
            self.cancel_capture();
        }
        // A node that slides when it is put away slides whoever asks: a program that only says visible or not
        // gets the drawer of C#'s `Show` without knowing of it.
        if self.node(id).is_some_and(|n| {
            n.visual
                .as_deref()
                .is_some_and(|v| v.slide != crate::SlideDirection::None)
        }) && self.is_wanted(id) != visible
        {
            self.show(id, visible, false);
            return;
        }
        if let Some(node) = self.node_mut(id) {
            if node.visible != visible {
                node.visible = visible;
                self.layout_subtree(id);
                self.invalidate();
            }
        }
    }

    pub fn opacity(&self, id: WidgetId) -> f32 {
        self.node(id).map_or(1.0, |n| n.opacity)
    }

    /// Sets group opacity `[0.0, 1.0]` applied to this node and its entire descendant subtree.
    #[track_caller]
    pub fn set_opacity(&mut self, id: WidgetId, opacity: f32) {
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if let Some(node) = self.node_mut(id) {
            if (node.opacity - clamped).abs() > 0.0005 {
                node.opacity = clamped;
                self.invalidate();
            }
        }
    }

    pub fn set_enabled(&mut self, id: WidgetId, enabled: bool) {
        if !enabled && self.captured().is_some_and(|held| self.is_inside(held, id)) {
            self.cancel_capture();
        }
        if let Some(node) = self.node_mut(id) {
            if node.enabled != enabled {
                node.enabled = enabled;
                self.invalidate();
            }
        }
    }

    /// A modal widget keeps the pointer and the keyboard inside itself while it is shown.
    pub fn set_modal(&mut self, id: WidgetId, modal: bool) {
        let changed = if let Some(node) = self.node_mut(id) {
            if node.modal != modal {
                node.modal = modal;
                self.invalidate();
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            self.sync_modal();
        }
    }

    pub fn is_modal(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.modal)
    }

    pub fn set_z(&mut self, id: WidgetId, z: i32) {
        if let Some(node) = self.node_mut(id) {
            if node.z != z {
                node.z = z;
                self.invalidate();
            }
        }
    }

    pub fn z(&self, id: WidgetId) -> Option<i32> {
        self.node(id).map(|n| n.z)
    }

    /// Draw `id` in front of its siblings.
    pub fn bring_to_front(&mut self, id: WidgetId) {
        let Some(parent) = self.node(id).map(|n| n.parent) else {
            return;
        };
        let siblings: &[WidgetId] = match parent {
            Some(p) => self.node(p).map_or(&[][..], |n| n.children.as_slice()),
            None => &self.roots,
        };
        let top = siblings
            .iter()
            .filter(|s| **s != id)
            .filter_map(|s| self.node(*s).map(|n| n.z))
            .max();
        let own = self.node(id).map_or(0, |n| n.z);
        if let Some(top) = top {
            if own <= top {
                self.set_z(id, top.saturating_add(1));
            }
        }
    }

    pub fn is_visible(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| self.node_shown(n))
    }

    pub fn is_enabled(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.enabled)
    }

    pub fn parent(&self, id: WidgetId) -> Option<WidgetId> {
        self.node(id).and_then(|n| n.parent)
    }

    pub fn children(&self, id: WidgetId) -> Option<&[WidgetId]> {
        self.node(id).map(|n| n.children.as_slice())
    }

    pub fn roots(&self) -> &[WidgetId] {
        &self.roots
    }

    /// Move a widget under another (or to the top of the tree with `None`). Refuses a widget that is gone and a
    /// parent that is the widget itself or inside it.
    pub fn reparent(&mut self, id: WidgetId, new_parent: Option<WidgetId>) -> bool {
        if !self.is_alive(id) {
            return false;
        }
        if let Some(parent) = new_parent {
            if !self.is_alive(parent) || self.is_inside(parent, id) {
                return false;
            }
        }
        let old_parent = self.node(id).and_then(|n| n.parent);
        self.detach_from_parent(id, old_parent);
        if let Some(parent) = new_parent {
            if let Some(p) = self.node_mut(parent) {
                p.children.push(id);
            }
        } else {
            self.roots.push(id);
        }
        if let Some(node) = self.node_mut(id) {
            node.parent = new_parent;
        }
        // Where it was loses what it gave, where it is now gains it.
        if let Some(old) = old_parent {
            self.dirty.invalidate(old, Dirty::Measure);
        }
        self.dirty.set_parent(id, new_parent);
        self.layout_subtree(id);
        self.invalidate();
        true
    }

    /// Puts the children of a widget into this order. Those that aren't named stay before them.
    pub fn order_children(&mut self, parent: WidgetId, order: &[WidgetId]) {
        if self.children(parent).is_none_or(|children| children == order) {
            return;
        }
        let places: HashMap<_, _> = order.iter().enumerate().map(|(place, &id)| (id, place + 1)).collect();
        if let Some(node) = self.node_mut(parent) {
            node.children.sort_by_key(|id| places.get(id).copied().unwrap_or(0));
        }
        self.layout_changed(parent);
        self.invalidate();
    }

    /// Take a widget and everything inside it out of the tree. The actions it already emitted stay queued.
    /// Puts a popup away: a [`CommandPalette`](crate::palette::CommandPalette) is closed and fades, it stops taking the pointer, the keyboard and a modal's hold at once, and the widget is
    /// removed once it has gone. Anything else, or with motion off, is removed now.
    pub fn dismiss(&mut self, id: WidgetId) {
        if !self.is_alive(id) {
            return;
        }
        let mut wait = 0.0;
        if Appearance::motion_speed() > 0.0
            && let Some(palette) = self.get_mut::<crate::palette::CommandPalette>(id)
        {
            palette.close();
            wait = 0.14;
        }
        if wait <= 0.0 {
            self.remove(id);
            return;
        }
        self.set_modal(id, false);
        if self.focused.is_some_and(|f| self.is_inside(f, id)) {
            self.set_keyboard_focus(None);
        }
        if !self.leaving.iter().any(|(l, _)| *l == id) {
            self.leaving.push((id, wait));
        }
        self.invalidate();
    }

    /// Whether something that was [dismissed](Self::dismiss) can still be seen.
    #[must_use]
    pub fn is_dismissing(&self) -> bool {
        !self.leaving.is_empty()
    }

    pub fn remove(&mut self, id: WidgetId) -> bool {
        if !self.is_alive(id) {
            return false;
        }
        let parent = self.node(id).and_then(|n| n.parent);
        if self.subtree_has_hover_tip(id) {
            self.dismiss_hover_tip();
        }
        if self.captured().is_some_and(|held| self.is_inside(held, id)) {
            self.cancel_capture();
        }
        let heir = self.focused.and_then(|f| {
            if self.is_inside(f, id) {
                self.fallback_focus(id)
            } else {
                None
            }
        });
        self.detach_from_parent(id, parent);
        let mut removed = Vec::new();
        self.collect_subtree(id, &mut removed);
        for rid in &removed {
            if let Some(slot) = self.slots.get_mut(rid.index()) {
                if slot.generation == rid.generation() {
                    slot.node = None;
                    self.free.push(rid.index());
                }
            }
        }
        if self.focused.is_some_and(|f| removed.contains(&f)) {
            self.focused = heir.filter(|h| !removed.contains(h));
        }
        if self.hovered.is_some_and(|h| removed.contains(&h)) {
            self.hovered = None;
        }
        if self.scroll_area.is_some_and(|area| removed.contains(&area)) {
            self.scroll_area = None;
        }
        if self.capture.is_some_and(|c| removed.contains(&c)) {
            self.capture = None;
        }
        if self
            .grip_hover
            .is_some_and(|(hover, _)| removed.contains(&hover))
        {
            self.grip_hover = None;
        }
        // The parent is measured again, its other children are put in their places again.
        for rid in &removed {
            self.measure_cache.get_mut().remove(rid);
            self.dirty.remove(*rid);
        }
        self.touched.retain(|t| !removed.contains(t));
        self.surface_consumers.retain(|t| !removed.contains(t));
        self.style_touched.retain(|t| !removed.contains(t));
        self.layout_pending = true;
        self.sync_modal();
        self.invalidate();
        true
    }

    /// Take everything out of the tree.
    pub fn clear(&mut self) {
        let roots = std::mem::take(&mut self.roots);
        for id in roots {
            let mut removed = Vec::new();
            self.collect_subtree(id, &mut removed);
            for rid in &removed {
                if let Some(slot) = self.slots.get_mut(rid.index()) {
                    if slot.generation == rid.generation() {
                        slot.node = None;
                        self.free.push(rid.index());
                    }
                }
            }
        }
        self.change_focus(None);
        self.navigation_selection = None;
        self.hovered = None;
        self.capture = None;
        self.resizing = None;
        self.grip_hover = None;
        self.actions.clear();
        self.surface_consumers.clear();
        self.modal_stack.clear();
        self.navigator.clear_repeat();
        self.measure_cache.get_mut().clear();
        self.dirty = Invalidation::new();
        self.touched.clear();
        self.behind.clear();
        self.style_touched.clear();
        self.invalidate();
    }

    // ---- state --------------------------------------------------------------------------------------------------

    pub fn focused(&self) -> Option<WidgetId> {
        self.focused
    }

    /// Says that the window has the keyboard outside this UI, which is one of several in it. The widget that
    /// had it keeps it for later, but it is drawn and ticked without it, so only one caret is on show and
    /// none blinks where nobody types.
    pub fn set_keyboard_elsewhere(&mut self, elsewhere: bool) {
        if self.keyboard_elsewhere != elsewhere {
            self.keyboard_elsewhere = elsewhere;
            self.invalidate();
        }
    }

    /// Whether the window has the keyboard outside this UI, see [`Self::set_keyboard_elsewhere`].
    pub fn keyboard_elsewhere(&self) -> bool {
        self.keyboard_elsewhere
    }

    pub fn hovered(&self) -> Option<WidgetId> {
        self.hovered
    }

    pub fn captured(&self) -> Option<WidgetId> {
        self.resizing
            .or(self.capture)
            .or_else(|| self.context_menu.as_ref().map(|menu| menu.owner))
            .or_else(|| self.autoscroll.as_ref().map(|s| s.target))
    }

    /// Whether the ring round what has the keyboard should be drawn: a key moved about the UI after the last press.
    pub fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// The last text a widget put on the clipboard and the host has not taken.
    pub fn clipboard_text(&self) -> Option<&str> {
        self.clipboard.as_deref()
    }

    /// Take the text for the system clipboard.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// Where the caret of the focused text widget is, for the host to put the system's input method window
    /// beside (`None` while no widget that takes text has the keyboard).
    pub fn ime_area(&self) -> Option<Rect> {
        self.ime_area
    }

    /// Whether the widget with the keyboard takes text, so the host turns the system's input method on.
    pub fn ime_enabled(&self) -> bool {
        self.focused
            .filter(|_| self.keys != Keys::None)
            .and_then(|id| self.node(id))
            .is_some_and(|n| n.widget.accepts_text())
    }

    /// A software keyboard is requested by touch focus only. Desktop IME
    /// composition remains available regardless of how focus was acquired.
    pub fn soft_keyboard_requested(&self) -> bool {
        self.soft_keyboard && self.ime_enabled()
    }

    pub(crate) fn accepts_text(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.widget.accepts_text())
    }

    pub(crate) fn offer_context(&mut self, event: &Event) -> bool {
        let Some(id) = self.capture.or_else(|| self.hit_test(event.mouse)) else {
            return false;
        };
        let mut out = FrameOutput::default();
        let accepted = self.dispatch_chain(id, event, &mut out, true)
            || self.open_context_menu(id, event.mouse, false);
        self.apply_frame_output(out);
        if accepted {
            // The press a widget already had is cancelled as the finger's own (its kind and id), not released:
            // what a long press that opens a menu does to the button under it
            let template = match &event.event {
                InputEvent::Pointer(p) => Some(*p),
                _ => None,
            };
            self.cancel_press(template.as_ref());
        }
        accepted
    }

    /// Whether the widget `id` scrolls its own content ([`Widget::accepts_scroll_in`]); false for a widget that is
    /// not there.
    pub fn accepts_scroll(&self, id: WidgetId) -> bool {
        self.node(id)
            .is_some_and(|n| n.widget.accepts_scroll_in(n.bounds))
    }

    /// Whether the next frame has to be drawn: something asked for it, or the program changed a widget that says so itself, see
    /// [`Widget::wants_drawing`].
    pub fn needs_redraw(&self) -> bool {
        self.redraw || self.touched.iter().chain(&self.behind).any(|id| self.waits_for_tick(*id))
    }

    /// One that is hidden has no tick, and is drawn when it appears.
    fn waits_for_tick(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|node| node.widget.wants_drawing()) && self.is_shown(id)
    }

    /// Ask for the next frame to be drawn.
    #[track_caller]
    pub fn request_redraw(&mut self) {
        self.invalidate();
    }

    /// Ask the host for the next display-paced frame.
    #[track_caller]
    pub fn request_smooth(&mut self) {
        costs::asked(0.0);
        self.smooth = true;
    }

    /// Take the request for one more display-paced frame.
    pub fn take_smooth_requested(&mut self) -> bool {
        std::mem::take(&mut self.smooth)
    }

    pub(crate) fn autoscroll_origin(&self) -> Option<Vec2> {
        self.autoscroll.as_ref().map(|state| state.anchor)
    }

    /// Seconds until a widget wants a redraw without any input, for a host that sleeps between frames.
    pub fn redraw_after_seconds(&self) -> Option<f32> {
        self.redraw_after
    }

    pub fn viewport(&self) -> Rect {
        self.viewport
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn drain_actions(&mut self) -> impl Iterator<Item = (WidgetId, Action)> + '_ {
        self.actions.drain(..)
    }

    /// Let the tree move, resize, raise, hide and close the [`WindowPanel`]s that ask to (see
    /// [`window_action`]), as they ask. Off by default: a `UiCompositor` does it with its own bookkeeping.
    pub fn set_window_actions(&mut self, on: bool) {
        self.window_actions = on;
    }

    pub fn window_actions(&self) -> bool {
        self.window_actions
    }

    // ---- focus --------------------------------------------------------------------------------------------------

    pub fn is_focusable(&self, id: WidgetId) -> bool {
        self.is_visible_enabled(id) && self.node(id).is_some_and(|n| n.widget.focusable())
    }

    /// The focusable widgets in tree order, those whose parents hide them left out.
    pub fn focusable_order(&self) -> Vec<WidgetId> {
        let mut out = Vec::new();
        for id in &self.roots {
            self.collect_focusable(*id, &mut out);
        }
        out
    }

    /// Give the keyboard to a widget, or take it from all with `None`. Refuses what cannot take it, which
    /// includes anything outside the modal widget that is up.
    #[track_caller]
    pub fn set_focus(&mut self, id: Option<WidgetId>) {
        self.set_navigation_selection(id);
        self.set_keyboard_focus(id);
    }
    /// Move text input focus without changing the navigation target.
    #[track_caller]
    pub fn set_keyboard_focus(&mut self, id: Option<WidgetId>) {
        match id {
            Some(id) if self.is_focusable(id) && self.in_modal_scope(id) => {
                self.change_focus(Some(id));
                self.invalidate();
            }
            Some(_) => {}
            None => {
                self.change_focus(None);
                self.invalidate();
            }
        }
    }

    /// Keyboard/gamepad selection. Pointer focus and text entry do not move it.
    pub fn navigation_selection(&self) -> Option<WidgetId> {
        self.navigation_selection
            .filter(|id| self.is_focusable(*id) && self.in_modal_scope(*id))
    }

    #[track_caller]
    pub fn set_navigation_selection(&mut self, id: Option<WidgetId>) {
        if id.is_none_or(|id| self.is_focusable(id) && self.in_modal_scope(id)) {
            self.navigation_selection = id;
            self.reveal_selection = id.is_some();
            self.invalidate();
        }
    }

    fn reveal_navigation_selection(&mut self) {
        if !std::mem::take(&mut self.reveal_selection) {
            return;
        }
        let Some(id) = self.navigation_selection() else {
            return;
        };
        let Some(mut target) = self.bounds(id) else {
            return;
        };
        let mut parent = self.parent(id);
        while let Some(owner) = parent {
            let Some(node) = self.node_mut(owner) else {
                break;
            };
            parent = node.parent;
            let before = node.widget.child_offset();
            if node.widget.reveal_descendant(node.bounds, target) {
                let delta = node.widget.child_offset() - before;
                target.x += delta.x;
                target.y += delta.y;
                self.layout_changed(owner);
            }
        }
    }
    /// The navigator that moves the focus with the keys, for its `wrap` and repeat settings.
    pub fn navigator(&self) -> &FocusNavigator {
        &self.navigator
    }

    pub fn navigator_mut(&mut self) -> &mut FocusNavigator {
        &mut self.navigator
    }

    /// Move the focus to the next focusable widget, as Tab does.
    pub fn focus_next(&mut self) -> Option<NavAction> {
        let action = self.navigate(|nav, host| nav.next(host));
        self.note_navigation(action)
    }

    /// Move the focus to the previous focusable widget, as Shift+Tab does.
    pub fn focus_previous(&mut self) -> Option<NavAction> {
        let action = self.navigate(|nav, host| nav.previous(host));
        self.note_navigation(action)
    }

    /// Move the focus to the closest focusable widget in a direction, as the arrow keys do.
    pub fn focus_direction(&mut self, direction: NavDirection) -> Option<NavAction> {
        let action = self.navigate(|nav, host| nav.move_direction(host, direction));
        self.note_navigation(action)
    }

    /// Give the keyboard to the first focusable widget (inside the modal widget while there is one).
    pub fn focus_first(&mut self) -> Option<NavAction> {
        let action = self.navigate(|nav, host| nav.select_first(host));
        self.note_navigation(action)
    }

    // ---- frame --------------------------------------------------------------------------------------------------

    /// Run a frame: lay the widgets out in `viewport`, tick them by `dt` seconds and route the events of `input`.
    pub fn update(&mut self, input: &InputState, viewport: Rect, dt: f32) {
        self.begin_layout_tick();
        self.update_prepared(input, viewport, dt);
        self.update_standalone_tip(input, dt);
    }

    /// Hover help for a tree that is not inside a compositor: after a short rest on a widget that has a
    /// tooltip it fades in and rises 4px; a click, key, scroll or leaving the widget puts it away. The next one
    /// comes at once, for somebody who goes along a row of icons.
    fn update_standalone_tip(&mut self, input: &InputState, dt: f32) {
        let _slow = SlowRender::scope("the interface", "update tooltips");
        let dismiss = input.events().iter().any(Self::dismisses_tooltip);
        let moved = input.mouse_delta != Vec2::ZERO;
        if self.tip.is_of_focus {
            // The keys that asked for it are still on their way.
            if std::mem::take(&mut self.tip.is_new) || (!dismiss && !moved && self.focused == self.tip.id) {
                self.tip.dwell += dt;
                self.raise_standalone_tip(dt);
                return;
            }
            self.tip = StandaloneTip::default();
            self.redraw = true;
        }
        let hovered = self.hovered_tooltip_at(self.last_pointer);
        // The text is only copied when it is another one than what is up.
        let hovered = hovered.map(|(id, text)| {
            let same = self.tip.id == Some(id) && self.tip.text == *text;
            (id, (!same).then(|| text.into_owned()))
        });
        let tip = &mut self.tip;
        let warm = if tip.shown > 0.0 { WARM } else { (tip.warm - dt).max(0.0) };
        let Some((id, text)) = hovered else {
            self.redraw |= tip.id.is_some();
            *tip = StandaloneTip { warm, ..StandaloneTip::default() };
            return;
        };
        if let Some(text) = text {
            *tip = StandaloneTip {
                id: Some(id),
                text,
                anchor: self.last_pointer,
                dwell: if warm > 0.0 { DELAY } else { 0.0 },
                ..StandaloneTip::default()
            };
        }
        if dismiss {
            self.redraw |= tip.shown > 0.0;
            (tip.dwell, tip.shown, tip.dismissed) = (0.0, 0.0, true);
        }
        if !tip.dismissed {
            if tip.shown <= 0.0 && moved {
                tip.anchor = self.last_pointer;
            }
            tip.dwell += dt;
            self.raise_standalone_tip(dt);
        }
    }

    /// Brings the tip up once it is due. Until then there is nothing to draw, only a time to come back at.
    fn raise_standalone_tip(&mut self, dt: f32) {
        let tip = &mut self.tip;
        // The frame in which it is due may be a long one after a rest, and only the end of it counts.
        let past = tip.dwell - DELAY;
        let before = tip.shown;
        if past >= 0.0 {
            tip.shown = (tip.shown + past.min(dt) / ENTRANCE).min(1.0);
        }
        self.redraw |= tip.shown != before;
        if tip.shown < 1.0 {
            let next = if past < 0.0 { -past } else { 0.016 };
            self.redraw_after = Some(self.redraw_after.map_or(next, |after| after.min(next)));
        }
    }

    /// Shows the tooltip of what has the keyboard, for somebody who has no pointer on it. It goes with the next key. Returns whether
    /// there is anything to say.
    pub fn show_tip_of_focus(&mut self) -> bool {
        let Some(id) = self.focused else { return false };
        let mut found = Vec::new();
        self.access_into(id, true, &mut found);
        let Some(node) = found.first().map(with_the_keyboard) else { return false };
        let text = node.tip();
        if text.is_empty() {
            return false;
        }
        let anchor = Vec2::new(node.bounds.x, node.bounds.bottom()) - TIP_OFFSET + Vec2::new(0.0, MARGIN);
        self.tip = StandaloneTip { id: Some(id), text, anchor, dwell: DELAY, is_of_focus: true, is_new: true, ..StandaloneTip::default() };
        self.redraw = true;
        true
    }

    /// The text of the tooltip that is up.
    pub fn tip_shown(&self) -> Option<&str> {
        (self.tip.shown > 0.0).then_some(self.tip.text.as_str())
    }

    fn dismisses_tooltip(event: &Event) -> bool {
        matches!(&event.event, InputEvent::Pointer(p) if p.phase == Phase::Down)
            || matches!(
                event.event,
                InputEvent::Scroll(_)
                    | InputEvent::Key { down: true, .. }
                    | InputEvent::Focus(_)
                    | InputEvent::Text(_)
                    | InputEvent::Paste(_)
            )
    }

    pub(crate) fn take_tooltip_dismiss_requested(&mut self) -> bool {
        std::mem::take(&mut self.tooltip_dismiss_requested)
    }

    fn subtree_has_hover_tip(&self, root: WidgetId) -> bool {
        [self.hovered, self.tip.id]
            .into_iter()
            .flatten()
            .any(|id| self.is_inside(id, root))
    }

    fn dismiss_hover_tip(&mut self) {
        self.tooltip_dismiss_requested = true;
        // The keys that asked for this one are still on their way.
        if self.tip.is_new {
            return;
        }
        if self.tip.shown > 0.0 {
            self.invalidate();
        }
        self.tip.shown = 0.0;
        self.tip.dwell = 0.0;
        self.tip.dismissed = true;
    }

    /// The lines of the tip that is up, and the box around them, inside the window.
    fn standalone_tip_box(&self) -> (Sheet, Rect) {
        let tip = &self.tip;
        let view = self.viewport;
        let sheet = Sheet::new(&self.font, &tip.text, view.width, 1.0);
        let size = sheet.size;
        let mut at = tip.anchor + TIP_OFFSET;
        if at.x + size.x > view.right() - MARGIN {
            at.x = tip.anchor.x - size.x - MARGIN;
        }
        if at.y + size.y > view.bottom() - MARGIN {
            at.y = tip.anchor.y - size.y - 10.0;
        }
        at.x = at.x.min(view.right() - MARGIN - size.x).max(view.x + MARGIN);
        at.y = at.y.min(view.bottom() - MARGIN - size.y).max(view.y + MARGIN);
        at.y += (1.0 - tip.shown) * 4.0;
        (sheet, Rect::new(at.x.round(), at.y.round(), size.x, size.y))
    }

    fn paint_standalone_tip(&self, canvas: &mut Canvas) {
        let tip = &self.tip;
        if self.context_menu.is_some() || !tip.id.is_some_and(|id| self.is_visible_enabled(id)) {
            return;
        }
        if tip.shown <= 0.0 || tip.text.is_empty() {
            return;
        }
        let (sheet, rect) = self.standalone_tip_box();
        let t = tip.shown;
        let theme = &self.theme;
        canvas.with_opacity(t, |canvas| {
            crate::look::parts::lifted(canvas, theme, rect, theme.radius(crate::look::corner::BUTTON), theme.popup(), crate::theme::Elevation::E2);
            sheet.draw(canvas, &self.font, theme, rect, canvas.text_density());
        });
    }

    // The compositor needs the upcoming layout for hit testing. Begin the interpolation
    // interval before that layout, once, whether standalone or in a module.
    pub(crate) fn follow_window_pointer(&mut self, id: WidgetId) {
        if !self.pointer_windows.contains(&id) {
            self.pointer_windows.push(id);
        }
    }

    pub(crate) fn begin_layout_tick(&mut self) {
        self.pointer_windows.clear();
        self.tick_id = self.tick_id.wrapping_add(1);
        self.interpolating = false;
    }

    pub(crate) fn update_prepared(&mut self, input: &InputState, viewport: Rect, dt: f32) {
        let started = costs::start();
        self.take_frame(input, viewport, dt);
        costs::stop(started, || "update", Work::Step, 0);
    }

    fn take_frame(&mut self, input: &InputState, viewport: Rect, dt: f32) {
        let prepare = SlowRender::start();
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let before = (self.focused, self.hovered, self.capture);
        self.viewport = viewport;
        let is_away = input.is_pointer_away();
        if !self.touch {
            self.last_pointer = if is_away { OFFSCREEN } else { input.mouse };
        }
        self.redraw_after = None;
        self.escape_unused = false;
        self.used_keys.clear();
        self.used_buttons.clear();
        if !self.leaving.is_empty() {
            let mut gone = Vec::new();
            self.leaving.retain_mut(|(id, left)| {
                *left -= dt.max(0.0);
                if *left <= 0.0 {
                    gone.push(*id);
                }
                *left > 0.0
            });
            for id in gone {
                self.remove(id);
            }
            if !self.leaving.is_empty() {
                self.invalidate();
            }
        }
        self.layout(viewport);
        self.sync_modal();
        self.reveal_navigation_selection();
        if self.layout_pending {
            self.layout(viewport);
        }
        SlowRender::stop(prepare, "the interface", "prepare layout");
        let mut out = FrameOutput::default();

        // Let scrolling targets cancel pending programmatic reveals before `tick_all` consumes them,
        // without reordering `tick_all` vs `route_event` for other widgets.
        self.prepare_scroll_inputs(input);
        let opened = std::mem::take(&mut self.opened);
        if self.keys == Keys::Menu {
            self.keep_a_choice(input, opened);
        }
        let ticks = SlowRender::start();
        self.tick_all(dt, &mut out);
        SlowRender::stop(ticks, "the interface", "update controls");
        self.step_visuals(dt);
        if let Some(state) = self.autoscroll.as_mut().filter(|state| !state.latched) {
            state.held_for += if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        }
        let events = SlowRender::start();
        let mut taken = false;
        for e in input.events() {
            // Letting go is still heard, or a button that a key pressed would stay down.
            let typed = matches!(
                e.event,
                InputEvent::Key { down: true, .. }
                    | InputEvent::Text(_)
                    | InputEvent::Composition { .. }
                    | InputEvent::Paste(_)
            );
            if self.is_taken(&e.event, &mut taken) || (typed && self.keys == Keys::None) {
                continue;
            }
            let old_focus = self.focused;
            let previous = out.ime_area.take();
            self.route_event(e, &mut out);
            if old_focus == self.focused && out.ime_area.is_none() {
                out.ime_area = previous;
            }
        }
        if is_away || (!self.touch && is_offscreen(input.mouse)) {
            let time = input.events().last().map_or(0.0, |event| event.time);
            self.leave_hovered(time, input.modifiers, &mut out);
        }
        SlowRender::stop(events, "the interface", "route input events");
        let finish = SlowRender::start();
        if self.keys == Keys::Menu {
            self.route_pads(input, dt, opened, &mut out);
        }
        self.step_autoscroll(dt);
        if self.arrow_held {
            let action = self.navigate(|nav, host| nav.tick(host, dt));
            let _ = self.note_navigation(action);
        }
        self.refresh_hover();

        self.apply_frame_output(out);
        self.process_window_actions();
        self.sanitize_state();
        self.follow_scroll_area();
        if before != (self.focused, self.hovered, self.capture) {
            self.invalidate();
        }
        SlowRender::stop(finish, "the interface", "apply input and update hover");
    }

    /// Tells the area the pointer scrolls in that it is there, and the one before that it went.
    fn follow_scroll_area(&mut self) {
        let area = self.scroll_area_under_pointer();
        if area == self.scroll_area {
            return;
        }
        let left = std::mem::replace(&mut self.scroll_area, area);
        for (id, is_over) in [(left, false), (area, true)] {
            if id.and_then(|id| self.node_mut(id)).is_some_and(|node| node.widget.scroll_area_hovered(is_over)) {
                self.invalidate();
                // The widgets had their tick before the pointer moved, so the bar comes or goes in the frame after this one.
                self.redraw_after = Some(0.0);
            }
        }
    }

    fn scroll_area_under_pointer(&self) -> Option<WidgetId> {
        let mut next = self.hovered;
        while let Some(id) = next {
            let node = self.node(id)?;
            if node.widget.can_autoscroll_at(node.bounds, self.last_pointer).1 {
                return Some(id);
            }
            // A text area scrolls by itself and says so in this way only. What scrolls round a popup isn't under the
            // pointer, though the popup belongs to it.
            let scrolls_by_itself = node.children.is_empty() && node.widget.accepts_scroll_in(node.bounds);
            if node.widget.popup_overlay() || scrolls_by_itself {
                return None;
            }
            next = node.parent;
        }
        None
    }

    /// Standalone hosts can supply both factors before the first update.
    /// The compositor supplies them after fitting each module to the screen.
    pub fn set_scales(&mut self, ui_scale: f32, display_scale: f32) {
        let valid = |v: f32| if v.is_finite() && v > 0. { v } else { 1. };
        let scales = (valid(ui_scale), valid(display_scale));
        if (self.scale, self.display_scale) == scales {
            return;
        }
        (self.scale, self.display_scale) = scales;
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let _skin = SkinGuard::enter(self.skin_scope());
        for node in self.slots.iter_mut().filter_map(|slot| slot.node.as_mut()) {
            node.widget.scale_changed(self.scale, self.display_scale);
        }
        self.layout_all();
        self.invalidate();
    }
    pub fn display_scale(&self) -> f32 {
        self.display_scale
    }

    /// Paint the tree, then the popups and overlays of its widgets on top of everything.
    pub fn draw(&mut self, canvas: &mut Canvas, scale: f32) {
        let (started, before) = (costs::start(), canvas.len());
        let drawing = Drawing::begin();
        drawing.end(self.draw_tree(canvas, scale));
        costs::stop(started, || "draw", Work::Step, canvas.len() - before);
    }

    /// Says in how many seconds a control wants to be painted again that asked for it while it painted.
    fn draw_tree(&mut self, canvas: &mut Canvas, scale: f32) -> Option<f32> {
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        self.set_scales(scale, self.display_scale);
        canvas.set_pixel_scale(scale);
        self.layout(self.viewport);
        let _ = crate::widget::take_paint_wake();
        let _skin = SkinGuard::enter(self.skin_scope());
        let _focus_visible = crate::widget::enter_focus_visible(self.focus_visible && self.keys != Keys::None);
        let _root_surface = crate::SurfaceContext::enter(None);
        let mut prev_z = i32::MIN;
        let mut roots_sorted = true;
        for &id in &self.roots {
            let z = self.node(id).map_or(0, |n| n.z);
            if z < prev_z {
                roots_sorted = false;
                break;
            }
            prev_z = z;
        }
        if roots_sorted {
            for &id in &self.roots {
                self.paint_tree(id, canvas, &self.theme, self.viewport);
            }
        } else {
            for id in self.sorted_roots() {
                self.paint_tree(id, canvas, &self.theme, self.viewport);
            }
        }
        // Overlay pass has same base bounds as normal, reusing the scratch traversal buffer.
        let mut order = std::mem::take(&mut self.scratch_order);
        self.fill_draw_order(&mut order);
        for &id in &order {
            self.paint_overlay_of(id, canvas);
        }
        order.clear();
        self.scratch_order = order;
        self.paint_standalone_tip(canvas);
        self.paint_autoscroll(canvas);
        if let Some(menu) = &self.context_menu
            && self.is_visible_enabled(menu.owner)
        {
            let owner = self.node(menu.owner).expect("a widget that is visible");
            let mut ctx = self.paint_ctx(menu.owner, owner, canvas, &self.theme);
            ctx.font = self.menu_font.as_ref().unwrap_or(&self.font);
            menu.menu.paint(&mut ctx);
        }
        self.redraw = false;
        let wake = crate::widget::take_paint_wake();
        if let Some(after) = wake {
            self.redraw_after = Some(self.redraw_after.map_or(after, |a| a.min(after)));
        }
        wake
    }

    // ---- storage ------------------------------------------------------------------------------------------------

    fn sync_theme(&mut self) {
        if self.theme != self.applied_theme {
            // The program assigned `theme` itself: that is the theme to build on.
            self.base_theme = self.theme;
            self.refresh_theme();
        }
    }
    fn alloc(&mut self, mut widget: impl Widget) -> WidgetId {
        self.sync_theme();
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let _skin = SkinGuard::enter(self.skin_scope());
        widget.theme_changed(&self.theme);
        widget.scale_changed(self.scale, self.display_scale);
        widget.prepare_measure(&self.font);
        let node = Node {
            queued_for_measure: false,
            queued_for_style: false,
            font: None,
            generation: 0,
            widget: Box::new(widget),
            parent: None,
            children: Vec::new(),
            style: Style::default(),
            name: None,
            bounds: Rect::ZERO,
            layout_tick: 0,
            previous_origin: Vec2::ZERO,
            previous_right: 0.,
            visible: true,
            enabled: true,
            modal: false,
            opacity: 1.0,
            z: 0,
            layer: None,
            glass: None,
            visual: None,
            tooltip: None,
            access_name: None,
            hit_visible: true,
            preserve_focus: false,
            laid: None,
        };
        let consumer = node.widget.uses_host_surface();
        let id = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index];
            let generation = slot.generation.wrapping_add(1).max(1);
            slot.generation = generation;
            slot.node = Some(Node { generation, ..node });
            WidgetId::new(index, generation)
        } else {
            let index = self.slots.len();
            let generation = 1;
            self.slots.push(Slot {
                generation,
                node: Some(Node { generation, ..node }),
            });
            WidgetId::new(index, generation)
        };
        if consumer {
            self.surface_consumers.push(id);
        }
        id
    }

    fn node(&self, id: WidgetId) -> Option<&Node> {
        let slot = self.slots.get(id.index())?;
        let node = slot.node.as_ref()?;
        (slot.generation == id.generation() && node.generation == id.generation()).then_some(node)
    }

    fn node_mut(&mut self, id: WidgetId) -> Option<&mut Node> {
        let slot = self.slots.get_mut(id.index())?;
        if slot.generation != id.generation() {
            return None;
        }
        let node = slot.node.as_mut()?;
        (node.generation == id.generation()).then_some(node)
    }

    pub fn is_alive(&self, id: WidgetId) -> bool {
        self.node(id).is_some()
    }

    fn detach_from_parent(&mut self, id: WidgetId, parent: Option<WidgetId>) {
        if let Some(parent) = parent {
            if let Some(p) = self.node_mut(parent) {
                p.children.retain(|c| *c != id);
            }
        } else {
            self.roots.retain(|r| *r != id);
        }
    }

    fn collect_subtree(&self, id: WidgetId, out: &mut Vec<WidgetId>) {
        let Some(node) = self.node(id) else {
            return;
        };
        out.push(id);
        for child in &node.children {
            self.collect_subtree(*child, out);
        }
    }

    /// Whether `candidate` is `ancestor` or somewhere inside it.
    fn is_inside(&self, candidate: WidgetId, ancestor: WidgetId) -> bool {
        let mut cur = Some(candidate);
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        false
    }

    fn sorted_children(&self, id: WidgetId) -> Scratch<WidgetId> {
        let Some(node) = self.node(id) else {
            return Scratch::new();
        };
        let mut children: Scratch<WidgetId> = node
            .children
            .iter()
            .enumerate()
            .filter(|(index, _)| node.widget.child_shown(*index))
            .map(|(_, child)| *child)
            .collect();
        children.sort_by_key(|c| self.node(*c).map_or(0, |n| n.z));
        children
    }

    fn sorted_roots(&self) -> Scratch<WidgetId> {
        let mut roots: Scratch<WidgetId> = self.roots.iter().copied().collect();
        roots.sort_by_key(|id| self.node(*id).map_or(0, |n| n.z));
        roots
    }

    /// Whether a widget and everything it is inside are shown: not hidden, not on a hidden layer.
    pub fn is_shown(&self, id: WidgetId) -> bool {
        let mut cur = Some(id);
        while let Some(at) = cur {
            let Some(node) = self.node(at) else {
                return false;
            };
            if !self.node_shown(node) {
                return false;
            }
            if let Some(parent) = node.parent.and_then(|p| self.node(p)) {
                let hidden = !parent.widget.shows_children()
                    || parent
                        .children
                        .iter()
                        .position(|c| *c == at)
                        .is_some_and(|index| !parent.widget.child_shown(index));
                if hidden {
                    return false;
                }
            }
            cur = node.parent;
        }
        true
    }

    /// Enabled, and every parent enabled.
    fn enabled_chain(&self, id: WidgetId) -> bool {
        let mut cur = Some(id);
        while let Some(at) = cur {
            let Some(node) = self.node(at) else {
                return false;
            };
            if !node.enabled || !node.widget.subtree_interactive() {
                return false;
            }
            cur = node.parent;
        }
        true
    }

    fn is_visible_enabled(&self, id: WidgetId) -> bool {
        self.is_shown(id) && self.enabled_chain(id)
    }

    // ---- layout -------------------------------------------------------------------------------------------------

    /// Say that `id` changed in a way that moves its siblings: it, what its size comes from and its parent are
    /// laid out again.
    fn layout_changed(&mut self, id: WidgetId) {
        self.layout_pending = true;
        self.dirty.invalidate(id, Dirty::Measure);
        if let Some(parent) = self.node(id).and_then(|n| n.parent) {
            self.dirty.invalidate(parent, Dirty::Measure);
        }
    }

    /// Say that `id` and everything inside it must be laid out again, as when it appears.
    fn layout_subtree(&mut self, id: WidgetId) {
        self.invalidate_descendants(id);
        self.layout_changed(id);
    }

    fn invalidate_descendants(&mut self, id: WidgetId) {
        // Invalidation changes only the dirty tree. Child indices remain stable throughout.
        let count = self.node(id).map_or(0, |node| node.children.len());
        for index in 0..count {
            let child = self.node(id).unwrap().children[index];
            self.dirty.invalidate(child, Dirty::Measure);
            self.invalidate_descendants(child);
        }
    }

    /// Say that every widget must be laid out again (a new viewport, font, theme or skin).
    fn layout_all(&mut self) {
        self.layout_pending = true;
        self.measure_cache.get_mut().clear();
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.node.is_some() {
                self.dirty
                    .invalidate(WidgetId::new(index, slot.generation), Dirty::Measure);
            }
        }
    }

    /// Lay out again whatever of the tree is out of date. Widgets that are clean keep their bounds and what they
    /// measured; a change deep in the tree puts in order the widget it started from, or the closest one up whose
    /// size does not depend on it, and what is inside.
    ///
    /// The widgets that the program or a call of theirs may have changed (see [`Widget::measure`], its insets,
    /// offset and shown children) are compared with what they reported at their last layout first, so that only
    /// a real change starts a layout.
    /// Settle current bounds before module hit tests or after consuming window actions,
    /// without advancing timers, submitting events or ticking a second time.
    pub(crate) fn prepare_pending_layout(&mut self, viewport: Rect) {
        if self.layout_pending {
            self.prepare_layout(viewport);
        }
    }

    pub(crate) fn prepare_layout(&mut self, viewport: Rect) {
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        self.viewport = viewport;
        self.layout(viewport);
    }

    fn layout(&mut self, viewport: Rect) {
        let started = costs::start();
        self.lay_out(viewport);
        costs::stop(started, || "layout", Work::Step, 0);
    }

    fn lay_out(&mut self, viewport: Rect) {
        self.sync_theme();
        if self.laid_viewport != Some(viewport)
            || self
                .laid_font
                .as_ref()
                .is_none_or(|f| f.id() != self.font.id())
        {
            let font_changed = self
                .laid_font
                .as_ref()
                .is_none_or(|f| f.id() != self.font.id());
            self.laid_viewport = Some(viewport);
            self.laid_font = Some(self.font.clone());
            if font_changed
                && self.theme.metrics.font_size.is_some()
                && self.theme.metrics.font_height_ratio
                    != crate::theme::font_height_ratio(&self.font)
            {
                self.refresh_theme();
            } else {
                self.layout_all();
            }
        }
        if !self.layout_pending {
            return;
        }
        self.layout_pending = false;
        // A parent's material can change without moving its children.
        for index in 0..self.surface_consumers.len() {
            let id = self.surface_consumers[index];
            let host = self.surface_context(id);
            if self
                .node_mut(id)
                .is_some_and(|n| n.widget.set_host_surface(host))
            {
                self.invalidate();
            }
        }
        while let Some(id) = self.style_touched.pop() {
            if let Some(node) = self.node_mut(id) {
                node.queued_for_style = false;
                let boundary = is_relayout_boundary(&node.style);
                self.dirty.set_boundary(id, boundary);
            }
        }
        let mut behind = std::mem::take(&mut self.behind);
        behind.extend(&self.touched);
        behind.sort_unstable();
        behind.dedup();
        behind.retain(|id| self.waits_for_tick(*id));
        self.behind = behind;
        self.touched.sort_unstable();
        for index in 0..self.touched.len() {
            let id = self.touched[index];
            if let Some(slot) = self.slots.get_mut(id.index())
                && slot.generation == id.generation()
                && let Some(node) = slot.node.as_mut()
            {
                node.queued_for_measure = false;
                if node
                    .widget
                    .prepare_measure(node.font.as_ref().unwrap_or(&self.font))
                {
                    self.invalidate();
                }
                self.check_layout(id);
            }
        }
        self.touched.clear();
        for id in self.dirty.roots() {
            let Some(node) = self.node(id) else {
                self.dirty.mark_clean(id);
                continue;
            };
            if !self.is_shown(id) {
                // Nothing under what is hidden is laid out; it is when it appears (see `set_visible`).
                let mut hidden = Vec::new();
                self.collect_subtree(id, &mut hidden);
                for member in hidden {
                    self.dirty.mark_clean(member);
                    // What it measured may be out of date by the time it shows again.
                    self.measure_cache.get_mut().remove(&member);
                }
                continue;
            }
            if node.parent.is_none() {
                let style = node.style;
                let desired = self.measure_node(id, viewport.size());
                let rect = horizon_layout::place(&style, desired, viewport);
                self.layout_node(id, rect);
            } else {
                // Its size is fixed or its parent was not touched, so it stays where it is.
                let bounds = node.bounds;
                self.layout_node(id, bounds);
            }
        }
        if !self.dirty.is_clean() {
            // What was hidden under something that is laid out is cleaned on the next pass.
            self.layout_pending = true;
        }
    }

    fn measure_widget(&self, node: &Node, available: Vec2) -> Vec2 {
        let started = costs::start();
        let size = node.widget.measure(self.font_of(node), available);
        costs::stop(started, || node.widget.kind_name(), Work::Measure, 0);
        size
    }

    /// What `id`'s widget reports for its layout now.
    /// `intrinsic` is what it measured already, when that is known.
    fn report_layout(
        &self,
        id: WidgetId,
        inner_available: Vec2,
        intrinsic: Option<Vec2>,
    ) -> Option<Laid> {
        let node = self.node(id)?;
        let intrinsic =
            intrinsic.unwrap_or_else(|| self.measure_widget(node, inner_available));
        Some(Laid {
            inner_available,
            intrinsic,
            insets: node.widget.child_insets(),
            offset: node.widget.child_offset(),
            shows_children: node.widget.shows_children(),
            shown: (0..node.children.len())
                .map(|index| node.widget.child_shown(index))
                .collect(),
        })
    }

    /// Compare what the widget reports with what it reported when it was laid out, and mark it out of date if it
    /// differs: the size it asks for, the room round its children or which of them show is a measure, where it
    /// puts its children (a scroll offset) only an arrange.
    fn check_layout(&mut self, id: WidgetId) {
        let Some(old) = self.node(id).and_then(|n| n.laid.clone()) else {
            return;
        };
        let Some(now) = self.report_layout(id, old.inner_available, None) else {
            return;
        };
        if now == old {
            return;
        }
        let measure = now.intrinsic != old.intrinsic
            || now.insets != old.insets
            || now.shows_children != old.shows_children
            || now.shown != old.shown;
        self.layout_pending = true;
        let level = if measure {
            Dirty::Measure
        } else {
            Dirty::Arrange
        };
        self.dirty.invalidate(id, level);
        self.invalidate();
    }

    fn measure_node(&self, id: WidgetId, available: Vec2) -> Vec2 {
        let Some(node) = self.node(id) else {
            return Vec2::ZERO;
        };
        if !self.node_shown(node) {
            return Vec2::ZERO;
        }
        // A widget that is out of date measures again, the ones that are not give back what they measured.
        if !self.dirty.needs_measure(id) {
            if let Some(known) = self.measure_cache.borrow().get(&id) {
                if known.available == available {
                    return known.size;
                }
            }
        }
        node.widget.begin_content_fit();
        let insets = node.widget.child_insets();
        // Explicit axes include both the widget chrome and the style padding.
        // Layout removes padding itself, while widgets and children need the content box.
        let mut style = node.style;
        style.padding = style.padding + insets;
        let mut outer = available;
        for axis in 0..2 {
            if style.size[axis] > 0.0 {
                outer[axis] = style.size[axis];
            }
            if style.min[axis].is_finite() {
                outer[axis] = outer[axis].max(style.min[axis]);
            }
            if style.max[axis] > 0.0 {
                outer[axis] = outer[axis].min(style.max[axis]);
            }
        }
        let mut inner_available = (outer - style.padding.size()).max(Vec2::ZERO);
        let mut intrinsic = self.measure_widget(node, inner_available);
        // Font-dependent chrome (e.g. a collapsible header) becomes known
        // during measure. Use it on the first pass, including through a skin.
        let measured_insets = node.widget.child_insets();
        if measured_insets != insets {
            style.padding = node.style.padding + measured_insets;
            inner_available = (outer - style.padding.size()).max(Vec2::ZERO);
            intrinsic = self.measure_widget(node, inner_available);
        }
        let show_children = node.widget.shows_children();
        let mut items = Scratch::<Item>::new();
        for (index, child) in node.children.iter().enumerate() {
            if let Some(cn) = self.node(*child) {
                let shown = show_children && node.widget.child_shown(index) && self.node_shown(cn);
                items.push(Item {
                    style: cn.style,
                    desired: if shown {
                        self.measure_node(*child, inner_available)
                    } else {
                        Vec2::ZERO
                    },
                    visible: shown,
                });
            }
        }
        if !items.is_empty() {
            let height = items
                .iter()
                .filter(|item| item.visible)
                .map(|item| item.desired.y)
                .sum();
            node.widget.end_content_fit(height);
        }
        // What a layout scales the automatic size by, which the layout notices.
        let scaled = match node.visual.as_deref() {
            Some(v) if v.scale != Vec2::ONE => intrinsic * v.scale,
            _ => intrinsic,
        };
        let scaled = if matches!(style.layout, horizon_layout::Layout::Overlay)
            && self.get::<crate::containers::Group>(id).is_some()
        {
            scaled.max(horizon_layout::group_content_size(&items))
        } else {
            scaled
        };
        // Fold chrome into padding only for measurement so auto axes are
        // constrained after both have been counted. Arrangement insets separately.
        let mut measured = horizon_layout::measure(&style, scaled, &items, outer);
        // A drawer that is sliding asks for as much of its size as it is out.
        if let Some(v) = node.visual.as_deref() {
            measured = v.slid_size(measured, node.visible);
        }
        self.measure_cache.borrow_mut().insert(
            id,
            Measured {
                available,
                size: measured,
                inner_available,
                intrinsic,
            },
        );
        measured
    }

    fn layout_node(&mut self, id: WidgetId, bounds: Rect) {
        let (children, style, visible, insets, offset, shows_children, child_flags) = {
            let Some(node) = self.node(id) else {
                return;
            };
            (
                node.children
                    .iter()
                    .copied()
                    .collect::<Scratch<WidgetId>>(),
                node.style,
                self.node_shown(node),
                node.widget.child_insets(),
                node.widget.child_offset(),
                node.widget.shows_children(),
                (0..node.children.len())
                    .map(|index| node.widget.child_shown(index))
                    .collect::<Scratch<bool>>(),
            )
        };
        let tick = self.tick_id;
        if let Some(node) = self.node_mut(id) {
            if node.layout_tick != tick {
                node.previous_right = node.bounds.right();
                node.previous_origin = if visible && !node.bounds.is_empty() {
                    node.bounds.min()
                } else {
                    bounds.min()
                };
                node.layout_tick = tick;
            }
            node.bounds = bounds;
            self.interpolating |=
                visible && node.previous_origin != bounds.min() && !self.appearance.reduce_motion;
        }
        if !visible {
            self.dirty.mark_clean(id);
            self.measure_cache.get_mut().remove(&id);
            return;
        }
        // What is in a sliding drawer is laid out whole, hanging off the edge it goes out of.
        let room = self
            .node(id)
            .and_then(|n| n.visual.as_deref())
            .map_or(bounds, |v| v.slid_content(bounds));
        let content_bounds = room.inset(insets);
        let child_available = (content_bounds.size() - style.padding.size()).max(Vec2::ZERO);
        let mut items = Scratch::<Item>::new();
        for (index, child) in children.iter().enumerate() {
            match self.node(*child) {
                Some(cn) => {
                    let shown = shows_children && child_flags[index] && self.node_shown(cn);
                    items.push(Item {
                        style: cn.style,
                        desired: if shown {
                            self.measure_node(*child, child_available)
                        } else {
                            Vec2::ZERO
                        },
                        visible: shown,
                    });
                }
                None => items.push(Item {
                    style: Style::default(),
                    desired: Vec2::ZERO,
                    visible: false,
                }),
            }
        }
        let mut rects = Scratch::<Rect>::new();
        horizon_layout::arrange_into(&style, content_bounds, &items, &mut rects);
        // How far the children reach, before the scroll offset moves them, for a scrolling widget to size its bar.
        let mut content_extent = Vec2::ZERO;
        let accessory = self.node(id).and_then(|n| n.widget.center_accessory());
        // Title layout needs actual leading content, not the scrollable extent (at least the viewport).
        let mut leading_width = 0.0_f32;
        let mut accessory_bounds: Option<Rect> = None;
        for ((child, rect), item) in children.iter().copied().zip(rects).zip(items.iter()) {
            if !item.visible {
                continue;
            }
            content_extent = content_extent.max(rect.max() - content_bounds.min());
            let placed = if Some(child) == accessory {
                let size = rect.size().min(content_bounds.size());
                let left = (bounds.center().x - size.x * 0.5).clamp(
                    content_bounds.x,
                    (content_bounds.right() - size.x).max(content_bounds.x),
                );
                let area = Rect::from_min_size(
                    Vec2::new(left, content_bounds.center().y - size.y * 0.5),
                    size,
                );
                if accessory_bounds.is_none_or(|old| area.x < old.x) {
                    accessory_bounds = Some(area);
                }
                area
            } else {
                if item.style.anchor.factor().x > 0.5 {
                    if accessory_bounds.is_none_or(|old| rect.x < old.x) {
                        accessory_bounds = Some(rect);
                    }
                } else {
                    leading_width = leading_width.max(rect.right() - content_bounds.x);
                }
                Rect::from_min_size(rect.min() + offset, rect.size())
            };
            self.layout_node(child, placed);
        }
        if let Some(node) = self.node_mut(id) {
            node.widget
                .set_accessory_bounds(accessory_bounds, leading_width);
            node.widget
                .set_content_size(content_extent.max(content_bounds.size()));
        }
        // After the content size, which a scrolling widget answers by moving its offset into range.
        let measured = self.measure_cache.borrow().get(&id).copied();
        let laid =
            measured.and_then(|m| self.report_layout(id, m.inner_available, Some(m.intrinsic)));
        if let Some(node) = self.node_mut(id) {
            node.laid = laid;
        }
        self.dirty.mark_clean(id);
    }

    // ---- painting -----------------------------------------------------------------------------------------------

    /// The shown widgets, back to front (each widget before its children).
    fn draw_order(&self) -> Scratch<WidgetId> {
        let mut out = Scratch::new();
        self.fill_draw_order(&mut out);
        out
    }

    fn fill_draw_order(&self, out: &mut Vec<WidgetId>) {
        out.clear();
        let mut prev_z = i32::MIN;
        let mut roots_sorted = true;
        for &id in &self.roots {
            let z = self.node(id).map_or(0, |n| n.z);
            if z < prev_z {
                roots_sorted = false;
                break;
            }
            prev_z = z;
        }
        if roots_sorted {
            for &id in &self.roots {
                self.push_draw_order(id, out);
            }
        } else {
            for id in self.sorted_roots() {
                self.push_draw_order(id, out);
            }
        }
    }

    fn push_draw_order(&self, id: WidgetId, out: &mut Vec<WidgetId>) {
        let Some(node) = self.node(id) else {
            return;
        };
        if !self.node_shown(node) {
            return;
        }
        out.push(id);
        if !node.widget.shows_children() || node.children.is_empty() {
            return;
        }
        let mut prev_z = i32::MIN;
        let mut in_order = true;
        for &child in &node.children {
            let z = self.node(child).map_or(0, |n| n.z);
            if z < prev_z {
                in_order = false;
                break;
            }
            prev_z = z;
        }
        if in_order {
            for (index, &child) in node.children.iter().enumerate() {
                if node.widget.child_shown(index) {
                    self.push_draw_order(child, out);
                }
            }
        } else {
            for child in self.sorted_children(id) {
                self.push_draw_order(child, out);
            }
        }
    }

    fn paint_ctx<'a>(
        &'a self,
        id: WidgetId,
        node: &'a Node,
        canvas: &'a mut Canvas,
        theme: &'a Theme,
    ) -> Paint<'a> {
        Paint {
            canvas,
            font: self.font_of(node),
            theme,
            bounds: node.bounds,
            viewport: self.viewport,
            scale: self.scale,
            focused: self.focused == Some(id) && !self.keyboard_elsewhere,
            hovered: self.hovered == Some(id),
            pressed: self.capture == Some(id),
            enabled: self.enabled_chain(id),
        }
    }

    /// Paint a widget and what is in it. How the node is drawn on top of where the layout put it (its offset,
    /// scale and opacity, the hover, the slide's fade) is applied here, to it and everything inside it; the
    /// pointer still finds it where the layout put it.
    fn paint_tree(&self, id: WidgetId, canvas: &mut Canvas, theme: &Theme, clip: Rect) {
        let Some(node) = self.node(id) else {
            return;
        };
        if !self.node_shown(node) {
            return;
        }
        // Move/resize actions can outlive capture on the release tick. Do not
        // interpolate the dragged window or reflowed children behind the pointer.
        let follow = self
            .pointer_windows
            .iter()
            .any(|&root| self.is_inside(id, root));
        if let Some((offset, zoom, opacity)) = self.drawing(node, follow) {
            if opacity > 0. {
                let matrix = Visual::matrix(node.bounds, offset, zoom);
                // Transformed nodes may draw outside the axis-aligned clip rect, so widen to viewport.
                canvas.transformed(matrix, |c| {
                    c.with_opacity(opacity, |c| {
                        self.paint_node(id, node, c, theme, self.viewport)
                    })
                });
            }
        } else {
            self.paint_node(id, node, canvas, theme, clip);
        }
    }
    fn drawing(&self, node: &Node, follow: bool) -> Option<(Vec2, Vec2, f32)> {
        let current = node
            .visual
            .as_deref()
            .filter(|v| !v.is_plain())
            .and_then(|v| v.drawing(node.visible));
        let t = self.frame_fraction;
        if t >= 1. || self.appearance.reduce_motion {
            return current;
        }
        // Parent transforms already move descendants. Apply only the local change in layout.
        let displacement = |n: &Node| {
            if n.layout_tick == self.tick_id {
                let mut delta = n.bounds.min() - n.previous_origin;
                // Reflow from the left with a fixed right edge is not a lateral
                // move. A translation of the new content would displace the map.
                if n.bounds.right() == n.previous_right {
                    delta.x = 0.;
                }
                delta
            } else {
                Vec2::ZERO
            }
        };
        let laid = displacement(node)
            - node
                .parent
                .and_then(|p| self.node(p))
                .map_or(Vec2::ZERO, displacement);
        let previous = node.visual.as_deref().and_then(|v| v.previous);
        let laid = if follow { Vec2::ZERO } else { laid };
        if laid == Vec2::ZERO && previous.is_none() {
            return current;
        }
        let (to, size, alpha) = current.unwrap_or((Vec2::ZERO, Vec2::ONE, 1.));
        let (offset, scale, opacity) = previous.unwrap_or((to, size, alpha));
        // UIInBetween.Between rounds screen translation once at constant scale. Teleports snap.
        let delta = laid + to - offset;
        let (translation, zoom) = if scale == size {
            let pixels = delta * self.scale;
            if pixels.length_squared() > 256. * 256. {
                return current;
            }
            (to - (pixels * (1. - t)).round() / self.scale, size)
        } else {
            let zoom = if size == Vec2::ONE && (scale - size).length_squared() < 0.0025 {
                size
            } else {
                scale.lerp(size, t)
            };
            (to - delta * (1. - t), zoom)
        };
        Some((translation, zoom, opacity + (alpha - opacity) * t))
    }

    fn paint_node(&self, id: WidgetId, node: &Node, canvas: &mut Canvas, theme: &Theme, clip: Rect) {
        let node_alpha = node.opacity.clamp(0.0, 1.0);
        if node_alpha <= 0.001 {
            return;
        }
        if let Some(window) = self.window(id) {
            let t = if self.appearance.reduce_motion {
                1.
            } else {
                self.frame_fraction
            };
            let (scale, drop, win_alpha) = window.motion_at(t);
            let alpha = (win_alpha * node_alpha).clamp(0.0, 1.0);
            if alpha <= 0.001 {
                return;
            }
            if window.has_scrim() {
                let sa = (window.scrim_alpha_at(t) * node_alpha).clamp(0.0, 1.0);
                if sa > 0.001 {
                    let scrim = if theme.is_dark() {
                        Color::BLACK.with_alpha(0.45 * sa)
                    } else {
                        Color::rgb8(0x1B, 0x16, 0x26).with_alpha(0.25 * sa)
                    };
                    canvas.fill_rect(self.viewport, scrim);
                }
            }
            if scale != 1. || drop != 0. || alpha < 0.999 {
                let matrix = Visual::matrix(node.bounds, Vec2::new(0., drop), Vec2::splat(scale));
                canvas.transformed(matrix, |c| {
                    c.with_opacity(alpha, |c| {
                        self.paint_node_content(id, node, c, theme, self.viewport)
                    })
                });
                return;
            }
        } else if let Some(scrim) = node.widget.backdrop_scrim(theme) {
            let scaled = scrim.with_alpha((scrim.a * node_alpha).clamp(0.0, 1.0));
            if scaled.a > 0.001 {
                canvas.fill_rect(self.viewport, scaled);
            }
        }
        let moved = node
            .widget
            .presentation(node.bounds)
            .filter(|p| p.scale != 1. || p.offset != Vec2::ZERO);
        if let Some(p) = moved {
            let matrix = glam::Affine2::from_translation(p.pivot + p.offset)
                * glam::Affine2::from_scale(Vec2::splat(p.scale))
                * glam::Affine2::from_translation(-p.pivot);
            canvas.transformed(matrix, |c| {
                c.with_opacity(node_alpha, |c| {
                    self.paint_node_content(id, node, c, theme, clip)
                })
            });
            return;
        }
        if node_alpha < 0.999 {
            canvas.with_opacity(node_alpha, |c| {
                self.paint_node_content(id, node, c, theme, clip)
            });
            return;
        }
        self.paint_node_content(id, node, canvas, theme, clip);
    }

    fn paint_node_content(
        &self,
        id: WidgetId,
        node: &Node,
        canvas: &mut Canvas,
        theme: &Theme,
        clip: Rect,
    ) {
        let visual = node.visual.as_deref();
        // A sliding drawer is cut off at its bounds, what is in it is laid out whole.
        let slid = visual.is_some_and(Visual::sliding);
        let node_clip = node.bounds.intersection(clip);
        // Clipping containers whose own bounds miss the active scissor cannot have visible children.
        let lift = visual.map_or(0.0, |v| v.lift.max(0.0));
        let outset = lift.max(node.widget.visual_outset().max(0.0));
        let shadow_visible =
            outset > 0.0 && node.bounds.expand(outset * 1.35).intersection(clip).is_some();
        if node_clip.is_none() && !shadow_visible && (slid || node.widget.clips_children()) {
            return;
        }
        let paint = |canvas: &mut Canvas, active_clip: Rect| {
            if let Some(v) = visual.filter(|v| v.lift > 0.0) {
                // The shadow of what is lifted off what is behind it, as wide as it reaches.
                let rect = node.bounds.translate(Vec2::new(0.0, v.lift * 0.35));
                canvas.shadow(rect, LIFT_RADIUS, v.lift, Color::rgba(0.0, 0.0, 0.0, 0.35));
            }
            let paint_bounds = if outset > 0.0 {
                node.bounds.expand(outset)
            } else {
                node.bounds
            };
            if let Some(self_clip) = paint_bounds.intersection(active_clip) {
                canvas.clipped(self_clip, |canvas| {
                    let window = self.window(id);
                    if let Some(glass) = node.glass.or_else(|| match window {
                        Some(w) => w.tree_glass(),
                        None => node.widget.glass(),
                    }) {
                        self.mark_glass(canvas, glass, node.bounds);
                    }
                    let mut ctx = self.paint_ctx(id, node, canvas, theme);
                    let fraction = if ctx.pressed || self.appearance.reduce_motion {
                        1.
                    } else {
                        self.frame_fraction
                    };
                    let (started, before) = (costs::start(), ctx.canvas.len());
                    node.widget.paint_between(&mut ctx, fraction);
                    let drawn = ctx.canvas.len() - before;
                    costs::stop(started, || node.widget.kind_name(), Work::Paint, drawn);
                    if let Some(glow) = visual.and_then(|v| v.glow(theme)) {
                        ctx.canvas.fill_rect(node.bounds, glow);
                    }
                });
            }
            if node.widget.shows_children() && !node.children.is_empty() {
                let _surface = node
                    .widget
                    .provided_surface(theme)
                    .map(|surface| crate::SurfaceContext::enter(Some(surface)));
                let paint_children_with = |canvas: &mut Canvas, child_clip: Rect| {
                    // Fast path: skip allocating a sorted Vec when children are already in z-order.
                    let mut prev_z = i32::MIN;
                    let mut in_order = true;
                    for &child in &node.children {
                        let z = self.node(child).map_or(0, |n| n.z);
                        if z < prev_z {
                            in_order = false;
                            break;
                        }
                        prev_z = z;
                    }
                    if in_order {
                        for (index, &child) in node.children.iter().enumerate() {
                            if node.widget.child_shown(index) {
                                self.paint_tree(child, canvas, theme, child_clip);
                            }
                        }
                    } else {
                        for child in self.sorted_children(id) {
                            self.paint_tree(child, canvas, theme, child_clip);
                        }
                    }
                };
                let children_alpha = node
                    .widget
                    .presentation(node.bounds)
                    .map_or(1., |p| p.children_opacity.clamp(0., 1.));
                if children_alpha <= 0.001 {
                    // Not arrived, or gone: nothing of the contents shows.
                } else if children_alpha < 0.999 {
                    let content = node.bounds.inset(node.widget.child_insets());
                    canvas.with_opacity(children_alpha, |canvas| {
                        if node.widget.clips_children() {
                            if let Some(child_clip) = content.intersection(active_clip) {
                                canvas.clipped(content, |canvas| {
                                    paint_children_with(canvas, child_clip)
                                });
                            }
                        } else {
                            paint_children_with(canvas, active_clip);
                        }
                    });
                } else if node.widget.clips_children() {
                    let content = node.bounds.inset(node.widget.child_insets());
                    if let Some(child_clip) = content.intersection(active_clip) {
                        canvas.clipped(content, |canvas| {
                            if !self.appearance.reduce_transparency
                                && let Some((top, bottom)) = node.widget.child_fade(content)
                                && (top > 0. || bottom > 0.)
                            {
                                canvas.with_vertical_fade(content, top, bottom, |canvas| {
                                    paint_children_with(canvas, child_clip)
                                });
                            } else {
                                paint_children_with(canvas, child_clip);
                            }
                        });
                    }
                } else {
                    paint_children_with(canvas, active_clip);
                }
            }
            // The tabs of the edges that can be dragged, over what is in it.
            if let Some(v) = visual.filter(|v| !v.resizable.is_empty()) {
                v.paint_grips(canvas, node.bounds, theme);
            }
        };
        if slid {
            if let Some(slide_clip) = node_clip {
                canvas.clipped(node.bounds, |canvas| paint(canvas, slide_clip));
            }
        } else {
            paint(canvas, clip);
        }
    }

    /// Resolve outside normal tree traversal, including detached overlay painting.
    pub fn surface_context(&self, id: WidgetId) -> Option<crate::SurfaceContext> {
        let mut parent = self.parent(id);
        while let Some(ancestor) = parent {
            let node = self.node(ancestor)?;
            if let Some(surface) = node.widget.provided_surface(&self.theme) {
                return Some(surface);
            }
            parent = node.parent;
        }
        None
    }

    fn paint_overlay_of(&self, id: WidgetId, canvas: &mut Canvas) {
        let (Some(node), Some(area)) = (self.node(id), self.overlay_rect(id)) else {
            return;
        };
        // The shadow around a popup is painted as well.
        let around = area.expand(crate::Elevation::E4.outset());
        let Some(clip) = around.intersection(self.viewport) else {
            return;
        };
        // Popup pass runs outside the tree's canvas scopes. Reapply the parent chain once.
        let mut opacity = 1.;
        let mut motion = glam::Affine2::IDENTITY;
        let mut current = Some(node);
        while let Some(n) = current {
            if let Some(window) = n.widget.window_panel() {
                let t = if self.appearance.reduce_motion {
                    1.
                } else {
                    self.frame_fraction
                };
                let (scale, drop, alpha) = window.motion_at(t);
                motion = Visual::matrix(n.bounds, Vec2::new(0., drop), Vec2::splat(scale)) * motion;
                opacity *= alpha;
            }
            if let Some((_, _, alpha)) = self.drawing(n, false) {
                opacity *= alpha;
            }
            current = n.parent.and_then(|id| self.node(id));
        }
        if opacity <= 0. {
            return;
        }
        canvas.transformed(motion, |canvas| {
            canvas.with_opacity(opacity, |canvas| {
                canvas.clipped(clip, |canvas| {
                    let mut ctx = self.paint_ctx(id, node, canvas, &self.theme);
                    if let Some(glass) = self.popup_glass {
                        self.mark_glass(ctx.canvas, glass, area);
                    }
                    let _surface = crate::SurfaceContext::enter(self.surface_context(id));
                    let (started, before) = (costs::start(), ctx.canvas.len());
                    node.widget.paint_overlay(&mut ctx);
                    let drawn = ctx.canvas.len() - before;
                    costs::stop(started, || node.widget.kind_name(), Work::Overlay, drawn);
                })
            })
        });
    }

    /// Where a shown, enabled widget has a popup or overlay.
    pub fn overlay_rect(&self, id: WidgetId) -> Option<Rect> {
        let node = self.node(id)?;
        if !self.node_shown(node) || !self.is_visible_enabled(id) {
            return None;
        }
        node.widget.overlay_bounds(node.bounds, self.viewport)
    }

    // ---- hit testing --------------------------------------------------------------------------------------------

    /// What is under a point: an open popup first (the topmost), else the widgets from the front. With a modal
    /// widget up only it, and what is in it, can be hit.
    pub fn hit_test(&self, point: Vec2) -> Option<WidgetId> {
        if self.pointer_shielded() {
            return None;
        }
        let modal = self.topmost_modal();
        for id in self.draw_order().into_iter().rev() {
            if modal.is_some_and(|m| !self.is_inside(id, m)) {
                continue;
            }
            let Some(node) = self.node(id) else {
                continue;
            };
            if !self.node_shown(node) || !self.is_visible_enabled(id) {
                continue;
            }
            let Some(area) = node.widget.overlay_hit_bounds(node.bounds, self.viewport) else {
                continue;
            };
            if self.node(id).is_some_and(|n| {
                n.hit_visible
                    && (n.widget.hit_test_visible() || self.tooltip_at(id, point).is_some())
            }) && area
                .intersection(self.viewport)
                .is_some_and(|c| c.contains(point))
            {
                return Some(id);
            }
        }
        match modal {
            Some(m) => self.hit_node(m, point, self.ancestor_clip(m)?),
            None => self
                .sorted_roots()
                .into_iter()
                .rev()
                .find_map(|id| self.hit_node(id, point, self.viewport)),
        }
    }

    fn hit_node(&self, id: WidgetId, point: Vec2, clip: Rect) -> Option<WidgetId> {
        let node = self.node(id)?;
        if !self.node_shown(node) || !node.enabled || !node.widget.subtree_interactive() {
            return None;
        }
        let hit_outset = node.widget.hit_outset().max(0.0);
        let own_bounds = if hit_outset > 0.0 {
            node.bounds.expand(hit_outset)
        } else {
            node.bounds
        };
        let own = own_bounds.intersection(clip);
        let child_clip = if node.widget.clips_children() {
            node.bounds
                .inset(node.widget.child_insets())
                .intersection(clip)
        } else {
            Some(clip)
        };
        if let Some(child_clip) = child_clip.filter(|_| node.widget.shows_children()) {
            for child in self.sorted_children(id).into_iter().rev() {
                if let Some(hit) = self.hit_node(child, point, child_clip) {
                    return Some(hit);
                }
            }
        }
        // A node that is not hit itself passes the pointer on to what is behind it.
        own.filter(|r| {
            r.contains(point)
                && node.hit_visible
                && node
                    .widget
                    .contains_hit_point(node.bounds, self.font_of(node), point)
                && (node.widget.hit_test_visible() || self.tooltip_at(id, point).is_some())
        })
        .map(|_| id)
    }

    /// The area the parents of a widget let show of it: the viewport, cut by every parent that clips.
    fn ancestor_clip(&self, id: WidgetId) -> Option<Rect> {
        let mut parents = Vec::new();
        let mut cur = self.node(id).and_then(|n| n.parent);
        while let Some(p) = cur {
            parents.push(p);
            cur = self.node(p).and_then(|n| n.parent);
        }
        let mut clip = self.viewport;
        for p in parents.into_iter().rev() {
            let Some(node) = self.node(p) else {
                continue;
            };
            if node.widget.clips_children() {
                clip = node
                    .bounds
                    .inset(node.widget.child_insets())
                    .intersection(clip)?;
            }
        }
        Some(clip)
    }

    /// Whether the widget with the keyboard types Tab itself (an editor indenting), so Tab is its and does not
    /// walk the focus about the UI.
    pub fn wants_tab_input(&self) -> bool {
        self.focused
            .and_then(|id| self.node(id))
            .is_some_and(|n| n.widget.wants_tab())
    }

    /// The widget keys go to first: the one with the keyboard, else the one holding the pointer.
    pub fn keyboard_owner(&self) -> Option<WidgetId> {
        self.keyboard_target()
    }

    /// Whether Tab (back with `shift`) would be taken by this UI, so a host that nests it can give it the key and
    /// leave Tab to its own focus order otherwise. The way the C# compositor goes: a widget that types Tab has it;
    /// otherwise it walks the focus along the tab stops (the modal widget's while one is up), round past the end
    /// when the navigator wraps and not past it when it doesn't. A UI with nothing to stop on does not take it.
    pub fn takes_tab(&self, shift: bool) -> bool {
        let owner = self.keyboard_target();
        if owner.is_some_and(|id| self.node(id).is_some_and(|n| n.widget.wants_tab())) {
            return true;
        }
        if self.tab_redirect_target(shift).is_some() {
            return true;
        }
        let stops = self.tab_stops();
        if stops.is_empty() {
            return false;
        }
        if self.navigator.wrap {
            return true;
        }
        match self
            .focused
            .and_then(|id| stops.iter().position(|s| *s == id))
        {
            None => true,
            Some(i) if shift => i > 0,
            Some(i) => i + 1 < stops.len(),
        }
    }

    /// The host used this key press for itself, say for a shortcut, before it updates the UI. No widget
    /// hears of the press, of the text it types, or of its repeats until the key is let go.
    pub fn take_key(&mut self, key: Key) {
        self.taken_keys.retain(|(taken, _)| *taken != key);
        self.taken_keys.push((key, true));
    }

    /// Whether the host has this event. `text` says that the last key press was the host's, so what it types is too.
    fn is_taken(&mut self, event: &InputEvent, text: &mut bool) -> bool {
        match event {
            InputEvent::Key { key, down, repeat } => {
                let at = self.taken_keys.iter().position(|(taken, _)| taken == key);
                let taken = match at {
                    None => false,
                    Some(at) if !down => {
                        self.taken_keys.swap_remove(at);
                        // Letting go types nothing, and what comes next belongs to the press before it.
                        return true;
                    }
                    Some(at) if *repeat || std::mem::take(&mut self.taken_keys[at].1) => true,
                    // Pressed again, so letting go was missed, for example behind another window.
                    Some(at) => {
                        self.taken_keys.swap_remove(at);
                        false
                    }
                };
                if *down {
                    *text = taken;
                }
                taken
            }
            InputEvent::Text(_) => *text,
            _ => false,
        }
    }

    /// Whether a key that is pressed now would be taken by this UI rather than fall through: Tab as
    /// [`takes_tab`](Self::takes_tab) says, Escape while something holds the pointer, the keys that move the focus
    /// while there is something to move it to, and any other key when a widget has the keyboard (or an overlay
    /// is open and has the keys to itself). Shortcuts are not looked at: a host that has bound its own keeps
    /// them ahead of this.
    pub fn takes_key(&self, key: Key, modifiers: horizon_input::Modifiers) -> bool {
        if key == Key::Tab && !modifiers.primary() && !modifiers.alt {
            return self.takes_tab(modifiers.shift);
        }
        if key == Key::Escape && self.captured().is_some() {
            return true;
        }
        if self.has_open_overlay() || self.keyboard_target().is_some() {
            return true;
        }
        moves_focus(key) && !self.tab_stops().is_empty()
    }

    /// Which keys this gets while others want some too, such as a game under it or a menu over it.
    pub fn set_keys(&mut self, keys: Keys) {
        if std::mem::replace(&mut self.keys, keys) == keys {
            return;
        }
        self.navigator.clear_repeat();
        self.arrow_held = false;
        self.pad_way = None;
        self.pad_enter = false;
        self.opened = keys == Keys::Menu;
        self.invalidate();
        // What a pointer chose before.
        if keys == Keys::OverAGame && !self.focus_visible && self.focused.is_some_and(|id| !self.accepts_text(id)) {
            self.leave_to_the_game();
        }
    }

    /// Something is always chosen in a menu, at first what comes first.
    fn keep_a_choice(&mut self, input: &InputState, opened: bool) {
        if opened {
            // What was pressed before it was there isn't meant for it, such as the Enter that opened it.
            for key in Keys::OF_A_MENU.into_iter().chain([Key::Tab]) {
                let state = input.key(key);
                if state.down || state.pressed {
                    self.take_key(key);
                }
            }
        }
        if self.navigation_selection().is_none() && self.focused.is_none() {
            let action = self.navigate(|nav, host| nav.select_first(host));
            let _ = self.note_navigation(action);
        }
    }

    /// The arrows, the left stick and A of a gamepad do in a menu what the arrows and Enter do.
    fn route_pads(&mut self, input: &InputState, dt: f32, opened: bool, out: &mut FrameOutput) {
        let way = input.gamepads.connected().find_map(pad_way);
        let enter = input.gamepads.connected().any(|pad| pad.is_down(GamepadInput::A));
        if opened {
            // As with the keys, what is held already has to be let go first.
            self.pad_way = way.map(|key| (key, f32::INFINITY));
            self.pad_enter = enter;
            return;
        }
        let mut send = |ui: &mut Self, key, down, repeat| {
            let event = Event {
                time: 0.,
                event: InputEvent::Key { key, down, repeat },
                modifiers: Default::default(),
                mouse: ui.last_pointer,
            };
            // It comes again by the time below, and not by that of a key that is held as well.
            let held = ui.arrow_held;
            ui.route_event(&event, out);
            ui.arrow_held = held;
        };
        let before = self.pad_way.map(|(key, _)| key);
        if before != way {
            self.pad_way = way.map(|key| (key, PAD_WAITS));
            if let Some(key) = before {
                send(self, key, false, false);
            }
            if let Some(key) = way {
                send(self, key, true, false);
            }
        } else if let Some((key, wait)) = &mut self.pad_way {
            *wait -= dt.max(0.);
            if *wait <= 0. {
                *wait = PAD_REPEATS;
                let key = *key;
                send(self, key, true, true);
            }
        }
        if std::mem::replace(&mut self.pad_enter, enter) != enter {
            send(self, Key::Enter, enter, false);
        }
    }

    /// Nothing is chosen any more, and an arrow that is still down chooses nothing either.
    fn leave_to_the_game(&mut self) {
        self.set_focus(None);
        self.navigator.clear_repeat();
        self.arrow_held = false;
    }

    /// Whether Escape was pressed in the last [`update`](Self::update) and nothing here had a use for it, so a
    /// host can take it as the way out.
    pub fn escape_unused(&self) -> bool {
        self.escape_unused
    }

    /// The keys that went down in the last update and did something here: pressed a button, moved the focus or were
    /// typed. For a program that has its own use for them, so that one press doesn't do two things.
    pub fn used_keys(&self) -> &[Key] {
        &self.used_keys
    }

    /// The mouse buttons that went down in the last update on something that took the press.
    pub fn used_buttons(&self) -> &[horizon_input::MouseButton] {
        &self.used_buttons
    }

    /// Notes that a press did something here.
    fn note_used(&mut self, event: &InputEvent) {
        match event {
            InputEvent::Key { key, down: true, repeat: false } => self.used_keys.push(*key),
            InputEvent::Pointer(p) if p.phase == Phase::Down => self.used_buttons.push(p.button),
            _ => {}
        }
    }

    /// Whether the keyboard is on a widget, or a widget holds the pointer and so gets the keys.
    pub fn has_keyboard_owner(&self) -> bool {
        self.keyboard_target().is_some()
    }

    /// Whether the widget with the keyboard takes typed text (the same as [`ime_enabled`](Self::ime_enabled)). A
    /// soft keyboard comes up only when a touch put it there, see
    /// [`soft_keyboard_requested`](Self::soft_keyboard_requested).
    pub fn wants_text_input(&self) -> bool {
        self.ime_enabled()
    }

    /// The widgets Tab stops on, in order: the ones the focus navigator would pick (that can take the keyboard,
    /// have a size on screen and are inside the modal widget while there is one), so this and Tab agree.
    pub fn tab_stops(&self) -> Vec<WidgetId> {
        let mut stops = if let Some(root) = self.topmost_modal() {
            let mut stops = Vec::new();
            self.collect_focusable(root, &mut stops);
            stops
        } else {
            self.focusable_order()
        };
        stops.retain(|id| {
            self.is_focusable(*id)
                && self
                    .bounds(*id)
                    .is_some_and(|b| b.width > 0.0 && b.height > 0.0)
        });
        stops
    }

    /// Where the widget with the keyboard sends Tab itself ([`Widget::tab_to`]), when that can take the keyboard.
    fn tab_redirect_target(&self, shift: bool) -> Option<WidgetId> {
        let from = self.focused?;
        let target = self.node(from)?.widget.tab_to(if shift { -1 } else { 1 })?;
        (target != from && self.is_focusable(target) && self.in_modal_scope(target))
            .then_some(target)
    }

    /// Moves the keyboard to where the widget that has it sends Tab. Says whether it went.
    pub(crate) fn tab_redirect(&mut self, shift: bool) -> bool {
        let Some(target) = self.tab_redirect_target(shift) else {
            return false;
        };
        self.tab_focus(target);
        if let Some(node) = self.node_mut(target) {
            node.widget.focus_entered(shift);
        }
        true
    }

    /// One Tab (Shift+Tab with `shift`) that does not go round: moves the keyboard to the next tab stop, or to
    /// where the widget with it says ([`Widget::tab_to`]), and says whether it moved. At the last stop (the
    /// first, going back) it does nothing and says no, so a widget that hosts this UI can move its own focus on
    /// from there. With the keyboard nowhere it enters from the near end. For the Tab nobody typed: give the key to
    /// the UI first and only then this.
    pub fn tab_step(&mut self, shift: bool) -> bool {
        if self.tab_redirect(shift) {
            return true;
        }
        let stops = self.tab_stops();
        let at = self
            .focused
            .and_then(|id| stops.iter().position(|s| *s == id));
        let target = match at {
            None if shift => stops.last(),
            None => stops.first(),
            Some(0) if shift => None,
            Some(i) if shift => stops.get(i - 1),
            Some(i) => stops.get(i + 1),
        };
        match target.copied() {
            Some(id) => {
                self.tab_focus(id);
                if let Some(node) = self.node_mut(id) {
                    node.widget.focus_entered(shift);
                }
                true
            }
            None => false,
        }
    }

    /// Brings the keyboard in from the edge Tab came from: the first tab stop, the last one for Shift+Tab (`shift`).
    /// What a widget that hosts this UI does as the focus enters it. Says whether there was anywhere to go.
    pub fn enter_tab(&mut self, shift: bool) -> bool {
        let stops = self.tab_stops();
        let target = if shift { stops.last() } else { stops.first() };
        let Some(id) = target.copied() else {
            return false;
        };
        self.tab_focus(id);
        if let Some(node) = self.node_mut(id) {
            node.widget.focus_entered(shift);
        }
        true
    }
    pub(crate) fn tab_focus(&mut self, id: WidgetId) {
        self.set_focus(Some(id));
        self.focus_visible = true;
    }
    /// Has the widget that holds the pointer keep what it has dragged so far ([`Widget::keep_drag`]). For before
    /// [`cancel_capture`](Self::cancel_capture), when nobody said that it should go back.
    pub fn keep_drag(&mut self) {
        if let Some(id) = self.capture
            && let Some(node) = self.node_mut(id)
        {
            node.widget.keep_drag();
            self.invalidate();
        }
    }
    pub fn cancel_capture(&mut self) {
        self.close_context_menu();
        self.end_autoscroll();
        self.cancel_press(None);
    }

    /// Cancels the press a widget holds (or the resize that is on). With `as_pointer` the widget is told by that
    /// pointer's kind and id (a finger's long press), else by the mouse's left button.
    fn cancel_press(&mut self, as_pointer: Option<&Pointer>) {
        if let Some(id) = self.resizing {
            self.end_resize(id);
            return;
        }
        if let Some(id) = self.capture.take() {
            let mut out = FrameOutput::default();
            let pointer = match as_pointer {
                Some(p) => Pointer {
                    phase: Phase::Cancel,
                    position: self.last_pointer,
                    button: horizon_input::MouseButton::Left,
                    ..*p
                },
                None => Pointer::mouse(
                    Phase::Cancel,
                    self.last_pointer,
                    horizon_input::MouseButton::Left,
                ),
            };
            let event = Event {
                time: 0.,
                mouse: self.last_pointer,
                modifiers: Default::default(),
                event: InputEvent::Pointer(pointer),
            };
            self.dispatch_one(id, &event, &mut out);
            self.capture = None;
            self.apply_frame_output(out);
            self.invalidate();
        }
    }
    pub(crate) fn pointer_shielded(&self) -> bool {
        if !self
            .slots
            .iter()
            .filter_map(|slot| slot.node.as_ref())
            .any(|node| node.widget.shields_pointer(node.modal))
        {
            return false;
        }
        for id in self.draw_order().into_iter().rev() {
            let Some(node) = self.node(id) else { continue };
            if !node.enabled || node.parent.is_some_and(|p| !self.enabled_chain(p)) {
                continue;
            }
            if node.widget.shields_pointer(node.modal) {
                return true;
            }
            if node.modal && self.is_visible_enabled(id) {
                return false;
            }
        }
        false
    }

    /// Whether a release belongs to a press that is over already, so that nobody gets it. `point` is where it is in
    /// the space of this tree.
    pub(crate) fn finish_blocked_pointer(&mut self, p: &Pointer, point: Vec2) -> bool {
        // A list that closes with the press on an entry is gone when the button comes up, and what lies under the
        // entry must not take that for a click of its own.
        if let Some((kind, id, button, above)) = self.pressed_above
            && (kind, id) == (p.kind, p.id)
            && ((p.phase == Phase::Up && button == p.button) || p.phase == Phase::Cancel)
        {
            self.pressed_above = None;
            if p.phase == Phase::Up
                && self.capture.is_none_or(|held| !self.is_visible_enabled(held))
                && self.hit_test(point).is_none_or(|hit| !self.is_inside(hit, above))
            {
                self.blocked_releases
                    .retain(|&blocked| blocked != (p.kind, p.id, p.button));
                self.capture = None;
                self.refresh_hover();
                return true;
            }
        }
        let Some(at) = self
            .blocked_releases
            .iter()
            .position(|&(kind, id, button)| {
                kind == p.kind && id == p.id && (button == p.button || p.phase == Phase::Cancel)
            })
        else {
            return false;
        };
        match p.phase {
            Phase::Down | Phase::Up => {
                self.blocked_releases.swap_remove(at);
            }
            Phase::Cancel => self
                .blocked_releases
                .retain(|&(kind, id, _)| kind != p.kind || id != p.id),
            Phase::Move => return false,
        }
        p.phase != Phase::Down
    }

    pub(crate) fn topmost_modal(&self) -> Option<WidgetId> {
        self.draw_order()
            .into_iter()
            .rev()
            .find(|id| self.node(*id).is_some_and(|n| n.modal) && self.is_visible_enabled(*id))
    }

    /// Whether a widget is inside the modal widget that is up, always so when none is.
    fn in_modal_scope(&self, id: WidgetId) -> bool {
        self.topmost_modal().is_none_or(|m| self.is_inside(id, m))
    }

    /// The pointer isn't in the window any more. What it was over hears that it went, since a tree inside of a widget and
    /// whatever remembers a place by itself wouldn't know.
    fn leave_hovered(&mut self, time: f64, modifiers: horizon_input::Modifiers, out: &mut FrameOutput) {
        self.last_pointer = OFFSCREEN;
        if self.capture.is_some() {
            return;
        }
        let Some(id) = self.hovered.take() else { return };
        let gone = Pointer::mouse(Phase::Move, OFFSCREEN, horizon_input::MouseButton::Unknown);
        let event = Event { time, event: InputEvent::Pointer(gone), modifiers, mouse: OFFSCREEN };
        self.dispatch_chain(id, &event, out, false);
    }

    fn refresh_hover(&mut self) {
        self.hovered = if self.capture.is_some() {
            self.capture
        } else if self.touch {
            None
        } else {
            self.hit_test(self.last_pointer)
        };
    }

    // ---- focus bookkeeping --------------------------------------------------------------------------------------

    fn collect_focusable(&self, id: WidgetId, out: &mut Vec<WidgetId>) {
        let Some(node) = self.node(id) else {
            return;
        };
        if !self.node_shown(node) || !node.enabled || !node.widget.subtree_interactive() {
            return;
        }
        if node.widget.focusable() {
            out.push(id);
        }
        if node.widget.shows_children() {
            for (index, child) in node.children.iter().enumerate() {
                if node.widget.child_shown(index) {
                    self.collect_focusable(*child, out);
                }
            }
        }
    }

    fn first_focusable_in(&self, root: WidgetId) -> Option<WidgetId> {
        let mut found = Vec::new();
        self.collect_focusable(root, &mut found);
        found.first().copied()
    }

    /// Who keeps the keyboard when a widget leaves it: the closest parent that takes it (a window a button in it
    /// was in), nothing for a widget that had no such parent.
    fn fallback_focus(&self, lost: WidgetId) -> Option<WidgetId> {
        let mut cur = self.node(lost).and_then(|n| n.parent);
        while let Some(id) = cur {
            if self.is_focusable(id) && self.in_modal_scope(id) {
                return Some(id);
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        None
    }

    /// Whether a widget may be given the keyboard by a request of its own: not while the keyboard is already in
    /// something inside it, which a press on that has just given it to.
    fn can_take_focus(&self, id: WidgetId) -> bool {
        self.is_focusable(id)
            && self.in_modal_scope(id)
            && self
                .focused
                .is_none_or(|f| f == id || !self.is_inside(f, id))
    }

    /// What a press on `hit` hands the keyboard to: the widget if it takes it, else the closest parent that does,
    /// else nothing (a modal widget keeps the keyboard it has).
    fn focus_for_press(&mut self, hit: Option<WidgetId>) {
        if hit.is_some_and(|id| self.preserves_focus(id)) {
            return;
        }
        let mut cur = hit;
        while let Some(id) = cur {
            if self.is_focusable(id) && self.in_modal_scope(id) {
                if self.keys == Keys::OverAGame && !self.accepts_text(id) {
                    break;
                }
                self.change_focus(Some(id));
                if self.keys == Keys::Menu {
                    // The arrows go on from here.
                    self.navigation_selection = Some(id);
                }
                return;
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        if self.keys == Keys::OverAGame && self.topmost_modal().is_none() {
            self.leave_to_the_game();
            return;
        }
        // Beside its entries a press changes nothing in a menu.
        if self.keys == Keys::Menu {
            return;
        }
        if self.topmost_modal().is_none() {
            self.change_focus(None);
        }
    }

    /// A modal widget that opens takes the keyboard, the one that goes hands it back to who had it.
    fn sync_modal(&mut self) {
        let mut handed_back = None;
        let mut exiting_focus = false;
        while let Some(&(root, before)) = self.modal_stack.last() {
            let open = self.node(root).is_some_and(|n| n.modal) && self.is_visible_enabled(root);
            if open {
                break;
            }
            // A script can release the trap immediately before removing the
            // still-visible dialog. Its focused child would otherwise appear valid.
            exiting_focus |= self.focused.is_some_and(|id| self.is_inside(id, root));
            self.modal_stack.pop();
            handed_back = Some(before);
        }
        let current = self.topmost_modal();
        if let Some(before) = handed_back {
            let lost = exiting_focus
                || self
                    .focused
                    .is_none_or(|f| !self.is_focusable(f) || !self.in_modal_scope(f));
            if lost {
                self.change_focus(
                    before.filter(|b| self.is_focusable(*b) && self.in_modal_scope(*b)),
                );
                self.invalidate();
            }
        }
        let Some(current) = current else {
            return;
        };
        if self
            .captured()
            .is_some_and(|id| !self.is_inside(id, current))
        {
            self.cancel_capture();
        }
        if !self.modal_stack.iter().any(|(root, _)| *root == current) {
            let before = self.focused.filter(|f| !self.is_inside(*f, current));
            self.modal_stack.push((current, before));
        }
        if self.focused.is_none_or(|f| !self.is_inside(f, current)) {
            self.change_focus(self.first_focusable_in(current));
            self.invalidate();
        }
    }

    /// Let go of what is not there to be held any more.
    fn sanitize_state(&mut self) {
        self.sync_modal();
        // An inactive page must not hand its editor's keyboard focus to the
        // tab strip. Explicit removal handles its own parent fallback.
        if self.focused.is_some_and(|id| !self.is_focusable(id)) {
            self.change_focus(None);
        }
        if !self.ime_enabled() {
            self.ime_area = None;
        }
        if self.hovered.is_some_and(|id| !self.is_visible_enabled(id)) {
            self.hovered = None;
            self.dismiss_hover_tip();
        }
        if self
            .captured()
            .is_some_and(|id| !self.is_visible_enabled(id))
        {
            self.cancel_capture();
        }
    }

    /// Run `f` with the focus navigator over this tree.
    fn navigate<R>(&mut self, f: impl FnOnce(&mut FocusNavigator, &mut UiFocusHost<'_>) -> R) -> R {
        let mut navigator = std::mem::take(&mut self.navigator);
        let scope = self.topmost_modal();
        let result = {
            let mut host = UiFocusHost::new(self).with_modal_scope(scope);
            f(&mut navigator, &mut host)
        };
        self.navigator = navigator;
        result
    }

    fn note_navigation(&mut self, action: Option<NavAction>) -> Option<NavAction> {
        if action.is_some() {
            self.focus_visible = true;
            self.invalidate();
        }
        action
    }

    // ---- ticking and routing ------------------------------------------------------------------------------------

    fn make_ctx(&self, id: WidgetId) -> Option<EventCtx> {
        let node = self.node(id)?;
        let mut ctx = EventCtx::new(
            node.bounds,
            self.viewport,
            self.focused == Some(id),
            self.hovered == Some(id),
            self.capture == Some(id),
            self.enabled_chain(id),
            self.font_of(node).clone(),
        );
        ctx.text_focus = self.ime_enabled();
        Some(ctx)
    }

    /// Take what a widget asked for during a call: its actions, the keyboard, the pointer. Says whether it
    /// consumed the event.
    fn finish_ctx(&mut self, id: WidgetId, ctx: &mut EventCtx, out: &mut FrameOutput) -> bool {
        if !self.interpolating && !self.appearance.reduce_motion {
            self.interpolating = self.node(id).is_some_and(|n| n.widget.interpolating());
        }
        for action in ctx.take_actions() {
            self.actions.push_back((id, action));
        }
        let blur = ctx.wants_blur() && ctx.focused && self.focused == Some(id);
        if ctx.hands_back_focus() && self.focused == Some(id) {
            let before = self.focus_before.filter(|(taker, _)| *taker == id);
            let before = before.and_then(|(_, before)| before);
            self.change_focus(before.filter(|before| self.can_take_focus(*before)));
        }
        let is_left = self.keys == Keys::OverAGame && !self.focus_visible && !self.accepts_text(id);
        if ctx.wants_focus() && !is_left && !self.preserves_focus(id) && self.can_take_focus(id) {
            self.change_focus(Some(id));
        }
        match ctx.capture_request() {
            Some(true) if self.capture.is_none_or(|c| c == id) && self.is_visible_enabled(id) => {
                self.capture = Some(id);
                out.captured = true;
            }
            Some(false) if self.capture == Some(id) => self.capture = None,
            _ => {}
        }
        let consumed = ctx.consumed();
        if ctx.needs_relayout() {
            self.layout_changed(id);
        } else if ctx.needs_redraw() || consumed {
            // What a widget does when it changes is a redraw; what it measures then is looked at before the
            // next layout.
            self.queue_measure_check(id);
            self.layout_pending = true;
        }
        out.absorb(ctx);
        if blur {
            self.change_focus(None);
            out.ime_area = None;
        }
        if let Some(point) = ctx.take_context_menu() {
            self.open_context_menu(id, point, false);
        }
        consumed
    }

    fn change_focus(&mut self, next: Option<WidgetId>) {
        if self.focused == next {
            return;
        }
        self.soft_keyboard = false;
        self.dismiss_hover_tip();
        self.close_context_menu();
        let old = std::mem::replace(&mut self.focused, next);
        self.focus_before = next.map(|next| (next, old));
        self.invalidate();
        if let Some(id) = old {
            let mut out = FrameOutput::default();
            let mouse = self.last_pointer;
            self.ime_area = None;
            out.ime_area = None;
            // The original handler has returned. Deliver loss once, without
            // routing focus requests from the teardown back into this path.
            if let Some(mut loss) = self.make_ctx(id)
                && let Some(node) = self.node_mut(id)
            {
                node.widget.event(
                    &mut loss,
                    &Event {
                        time: 0.,
                        event: InputEvent::Focus(false),
                        modifiers: Default::default(),
                        mouse,
                    },
                );
                for action in loss.take_actions() {
                    self.actions.push_back((id, action));
                }
                if loss.capture_request() == Some(false) && self.capture == Some(id) {
                    self.capture = None;
                }
                if loss.needs_relayout() {
                    self.layout_changed(id);
                }
                loss.take_ime_area();
                out.absorb(&mut loss);
                self.apply_frame_output(out);
            }
        }
    }

    fn tick_all(&mut self, dt: f32, out: &mut FrameOutput) {
        let mut order = std::mem::take(&mut self.scratch_order);
        self.fill_draw_order(&mut order);
        for &id in &order {
            let Some(mut ctx) = self.make_ctx(id) else {
                continue;
            };
            ctx.focused &= !self.keyboard_elsewhere;
            if let Some(node) = self.node_mut(id) {
                let started = costs::start();
                node.widget.tick(&mut ctx, dt);
                costs::stop(started, || node.widget.kind_name(), Work::Tick, 0);
            }
            self.finish_ctx(id, &mut ctx, out);
        }
        order.clear();
        self.scratch_order = order;
        if let Some(mut open) = self.context_menu.take() {
            if let Some(mut ctx) = self.make_ctx(open.owner) {
                open.menu.tick(&mut ctx, dt);
                out.redraw |= ctx.needs_redraw();
            }
            self.context_menu = Some(open);
        }
    }

    /// Give one widget an event. Says whether it consumed it.
    fn dispatch_one(&mut self, id: WidgetId, event: &Event, out: &mut FrameOutput) -> bool {
        let Some(mut ctx) = self.make_ctx(id) else {
            return false;
        };
        if let Some(node) = self.node_mut(id) {
            let started = costs::start();
            node.widget.event(&mut ctx, event);
            costs::stop(started, || node.widget.kind_name(), Work::Event, 0);
        }
        self.finish_ctx(id, &mut ctx, out)
    }

    /// Give an event to a widget and, while nobody consumes it and `bubble` says so, to each parent in turn.
    fn dispatch_chain(
        &mut self,
        start: WidgetId,
        event: &Event,
        out: &mut FrameOutput,
        bubble: bool,
    ) -> bool {
        let mut cur = Some(start);
        while let Some(id) = cur {
            if !self.is_visible_enabled(id) {
                break;
            }
            if self.dispatch_one(id, event, out) {
                return true;
            }
            if !bubble {
                break;
            }
            cur = self.node(id).and_then(|n| n.parent);
        }
        false
    }

    /// Who gets the keys: the focused widget, else the one holding the pointer.
    fn keyboard_target(&self) -> Option<WidgetId> {
        self.focused
            .filter(|id| self.is_visible_enabled(*id))
            .or(self.capture)
    }

    fn route_event(&mut self, event: &Event, out: &mut FrameOutput) {
        match &event.event {
            // How far the mouse itself went is for games. The system says it before the pointer has moved, and not at all
            // for a pen, over a remote desktop or while another window is in front.
            InputEvent::MouseMotion(_) => out.captured = false,
            InputEvent::Pointer(p) if p.phase == Phase::Move && p.kind != PointerKind::Touch => {
                self.route_placed(event, out);
                let captured = out.captured;
                // Widgets that only want to know where the pointer is get it as this.
                let placed = Event { event: InputEvent::MouseMotion(p.position), ..event.clone() };
                self.route_placed(&placed, out);
                out.captured |= captured;
            }
            _ => self.route_placed(event, out),
        }
    }

    /// Sees whether Alt is pressed and let go of with nothing in between.
    fn note_alt(&mut self, event: &Event) {
        match &event.event {
            InputEvent::Key { key: Key::AltLeft, down, repeat } => {
                let held = event.modifiers;
                if *down && !repeat {
                    self.alt_alone = !(held.control || held.shift || held.super_key);
                }
            }
            InputEvent::Key { down: true, .. } | InputEvent::Scroll(_) | InputEvent::Focus(_) => self.alt_alone = false,
            InputEvent::Pointer(p) if p.phase == Phase::Down => self.alt_alone = false,
            _ => {}
        }
    }

    fn route_placed(&mut self, event: &Event, out: &mut FrameOutput) {
        out.captured = false;
        self.note_alt(event);
        if Self::dismisses_tooltip(event) {
            self.dismiss_hover_tip();
        }
        if matches!(&event.event, InputEvent::Pointer(p) if self.finish_blocked_pointer(p, p.position)) {
            return;
        }
        if self.route_context_menu(event, out) || self.route_autoscroll(event) {
            self.note_used(&event.event);
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Move && is_offscreen(p.position) && self.capture.is_none() => {
                self.touch = p.kind != PointerKind::Mouse;
                self.leave_hovered(event.time, event.modifiers, out);
            }
            InputEvent::Pointer(p) => {
                if self.pointer_shielded() {
                    if p.phase == Phase::Down {
                        self.blocked_releases.push((p.kind, p.id, p.button));
                    }
                    self.note_used(&event.event);
                    self.hovered = None;
                    return;
                }
                self.route_pointer(event, p, out);
            }
            InputEvent::Scroll(_) | InputEvent::MouseMotion(_) if self.pointer_shielded() => return,
            InputEvent::MouseMotion(point) => {
                self.last_pointer = *point;
                self.refresh_hover();
                if let Some(id) = self.capture.or(self.hovered) {
                    self.dispatch_chain(id, event, out, self.capture.is_none());
                }
            }
            InputEvent::Scroll(scroll) => self.route_scroll(event, scroll, out),
            InputEvent::Key { key, down, .. } => {
                if self.route_key(event, *key, *down, out) {
                    self.note_used(&event.event);
                }
            }
            InputEvent::Text(_)
            | InputEvent::Composition { .. }
            | InputEvent::Paste(_)
            | InputEvent::Modifiers(_) => {
                if let Some(id) = self.keyboard_target() {
                    self.dispatch_chain(id, event, out, true);
                }
            }
            InputEvent::Focus(gained) => {
                if !*gained {
                    self.blocked_releases.clear();
                    self.pressed_above = None;
                    self.soft_keyboard = false;
                    if let Some(id) = self.resizing {
                        self.end_resize(id);
                    }
                    if let Some(held) = self.capture.filter(|id| Some(*id) != self.focused) {
                        self.dispatch_one(held, event, out);
                    }
                    self.hovered = None;
                    self.capture = None;
                    self.navigator.clear_repeat();
                    self.arrow_held = false;
                }
                if let Some(id) = self.keyboard_target() {
                    self.dispatch_chain(id, event, out, false);
                }
            }
            // The gestures, the pressure and the gamepads: to what the pointer is over, else what has the keyboard.
            _ => {
                let target = self.capture.or(self.hovered).or(self.keyboard_target());
                if let Some(id) = target {
                    self.dispatch_chain(id, event, out, true);
                }
            }
        }
    }

    fn route_pointer(&mut self, event: &Event, pointer: &Pointer, out: &mut FrameOutput) {
        self.last_pointer = pointer.position;
        self.touch = pointer.kind != PointerKind::Mouse;
        if self.route_resize(pointer) {
            return;
        }
        let held = self.capture.filter(|c| self.is_visible_enabled(*c));
        match pointer.phase {
            Phase::Down => {
                self.focus_visible = false;
                let target = match held {
                    Some(held) => Some(held),
                    None => {
                        let hit = self.hit_test(pointer.position);
                        if self.notify_outside_overlays(event, pointer.position, hit, out) {
                            self.blocked_releases
                                .push((pointer.kind, pointer.id, pointer.button));
                            self.note_used(&event.event);
                            self.hovered = None;
                            return;
                        }
                        // A modal may elect to cancel on an outside press (ArtPicker).
                        // Never send it to a sibling behind the modal or fabricate a hover.
                        if hit.is_none()
                            && let Some(root) = self.topmost_modal()
                        {
                            self.dispatch_one(root, event, out);
                            self.note_used(&event.event);
                            if !self.is_visible_enabled(root) {
                                self.blocked_releases.push((
                                    pointer.kind,
                                    pointer.id,
                                    pointer.button,
                                ));
                            }
                            self.hovered = None;
                            return;
                        }
                        self.focus_for_press(hit);
                        hit
                    }
                };
                self.hovered = target;
                self.pressed_above = target
                    .filter(|_| held.is_none())
                    .and_then(|id| {
                        let node = self.node(id)?;
                        let popup = node.widget.overlay_hit_bounds(node.bounds, self.viewport);
                        popup
                            .is_some_and(|popup| popup.contains(pointer.position))
                            .then_some(id)
                            .or_else(|| self.topmost_modal())
                    })
                    .map(|above| (pointer.kind, pointer.id, pointer.button, above));
                if let Some(id) = target {
                    let consumed = self.dispatch_chain(id, event, out, held.is_none());
                    if consumed {
                        self.note_used(&event.event);
                    }
                    if !self.is_visible_enabled(id) {
                        self.blocked_releases
                            .push((pointer.kind, pointer.id, pointer.button));
                    } else if !consumed
                        && held.is_none()
                        && self.capture.is_none()
                        && pointer.kind == PointerKind::Mouse
                        && pointer.button == horizon_input::MouseButton::Middle
                    {
                        self.begin_autoscroll(id, pointer.position, event.time);
                    } else if !consumed
                        && held.is_none()
                        && self.capture.is_none()
                        && pointer.button == horizon_input::MouseButton::Right
                        && self.open_context_menu(id, pointer.position, false)
                    {
                        self.blocked_releases
                            .push((pointer.kind, pointer.id, pointer.button));
                    }
                }
                self.soft_keyboard = pointer.kind == PointerKind::Touch && self.ime_enabled();
            }
            Phase::Move => {
                let target = held.or_else(|| self.hit_test(pointer.position));
                self.hovered = target;
                if let Some(id) = target {
                    self.dispatch_chain(id, event, out, held.is_none());
                }
            }
            Phase::Up | Phase::Cancel => {
                let target = held.or_else(|| self.hit_test(pointer.position));
                if let Some(id) = target {
                    out.captured = false;
                    self.dispatch_chain(id, event, out, held.is_none());
                }
                // The pointer is let go when it is lifted, unless the widget took it again meanwhile.
                if held.is_some() && !out.captured {
                    self.capture = None;
                }
                self.refresh_hover();
            }
        }
    }

    fn begin_autoscroll(&mut self, id: WidgetId, anchor: Vec2, time: f64) {
        let modal = self.topmost_modal();
        // Respect explicit middle-click actions (e.g. closing tabs).
        if let Some(node) = self.node(id)
            && node.widget.claims_middle_click(node.bounds, anchor)
        {
            return;
        }
        // Pass 1: explicit `can_autoscroll_at` opt-in (preserves exact axis capabilities).
        let mut candidate = Some(id);
        let mut scroll_fallback: Option<WidgetId> = None;
        while let Some(target) = candidate {
            if modal.is_some_and(|root| !self.is_inside(target, root)) {
                return;
            }
            let Some(node) = self.node(target) else {
                return;
            };
            let axes = node.widget.can_autoscroll_at(node.bounds, anchor);
            if axes != (false, false) {
                self.autoscroll = Some(Autoscroll {
                    target,
                    anchor,
                    pointer: anchor,
                    axes,
                    pressed_at: time,
                    held_for: 0.0,
                    dragged: false,
                    latched: false,
                    via_scroll_event: false,
                });
                self.invalidate();
                self.request_smooth();
                return;
            }
            if scroll_fallback.is_none()
                && (node.widget.accepts_scroll_in(node.bounds) || node.widget.accepts_scroll())
            {
                scroll_fallback = Some(target);
            }
            candidate = node.parent;
        }
        // Pass 2: fallback for a scrollable widget that handles pixel-unit `Scroll` events without
        // overriding `can_autoscroll_at` / `autoscroll_at`. With nothing that scrolls under the
        // pointer there is no autoscroll: one would swallow moves and Escape for nothing.
        let Some(fallback_target) = scroll_fallback else {
            return;
        };
        if modal.is_some_and(|root| !self.is_inside(fallback_target, root)) {
            return;
        }
        self.autoscroll = Some(Autoscroll {
            target: fallback_target,
            anchor,
            pointer: anchor,
            axes: (true, true),
            pressed_at: time,
            held_for: 0.0,
            dragged: false,
            latched: false,
            via_scroll_event: true,
        });
        self.invalidate();
        self.request_smooth();
    }

    fn end_autoscroll(&mut self) {
        if self.autoscroll.take().is_some() {
            self.invalidate();
        }
    }

    fn route_autoscroll(&mut self, event: &Event) -> bool {
        let Some(state) = self.autoscroll.as_mut() else {
            return false;
        };
        match &event.event {
            InputEvent::Pointer(p) if p.kind == PointerKind::Mouse => {
                self.last_pointer = p.position;
                match p.phase {
                    Phase::Down => {
                        self.end_autoscroll();
                        // The second middle press only dismisses the current gesture.
                        if p.button == horizon_input::MouseButton::Middle {
                            self.blocked_releases.push((p.kind, p.id, p.button));
                            return true;
                        }
                    }
                    Phase::Move => {
                        state.pointer = p.position;
                        state.dragged |= state.pointer.distance_squared(state.anchor) >= 36.0;
                        return true;
                    }
                    Phase::Up if p.button == horizon_input::MouseButton::Middle => {
                        state.pointer = p.position;
                        let age = event.time - state.pressed_at;
                        let quick = if age > 0.0 {
                            age < 0.22
                        } else {
                            state.held_for < 0.22
                        };
                        if quick
                            && !state.dragged
                            && state.pointer.distance_squared(state.anchor) < 36.0
                        {
                            state.latched = true;
                        } else {
                            self.end_autoscroll();
                        }
                        return true;
                    }
                    Phase::Cancel => self.end_autoscroll(),
                    _ => {}
                }
            }
            InputEvent::MouseMotion(point) => {
                state.pointer = *point;
                state.dragged |= point.distance_squared(state.anchor) >= 36.0;
                self.last_pointer = *point;
                return true;
            }
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } => {
                self.end_autoscroll();
                return true;
            }
            InputEvent::Focus(false) => self.end_autoscroll(),
            _ => {}
        }
        false
    }

    fn step_autoscroll(&mut self, dt: f32) {
        let Some(state) = &self.autoscroll else {
            return;
        };
        let target = state.target;
        if !self.is_visible_enabled(target)
            || self.pointer_shielded()
            || self
                .topmost_modal()
                .is_some_and(|root| !self.is_inside(target, root))
        {
            self.end_autoscroll();
            return;
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let anchor = state.anchor;
        let distance = state.pointer - anchor;
        let speed = if self.autoscroll_speed.is_finite() {
            self.autoscroll_speed.clamp(0.25, 5.0)
        } else {
            1.0
        };
        let step = |on, d: f32| {
            if on {
                let speed_px_per_sec =
                    d.signum() * ((d.abs() - 8.0).max(0.0).powf(1.80) * 0.10 * speed).min(3600.0);
                speed_px_per_sec * dt
            } else {
                0.0
            }
        };
        let delta = Vec2::new(
            step(state.axes.0, distance.x),
            step(state.axes.1, distance.y),
        );
        let via_scroll = state.via_scroll_event;
        if delta != Vec2::ZERO {
            let handled_direct = self
                .node_mut(target)
                .is_some_and(|node| node.widget.autoscroll_at(node.bounds, anchor, delta));
            let handled = if handled_direct {
                true
            } else if via_scroll {
                // Dispatch pixel-unit `Scroll` event bubbling upward from `target` at `anchor`
                // using the standard sign convention (negative delta.y scrolls content down).
                let scroll_event = Event {
                    time: 0.0,
                    event: InputEvent::Scroll(horizon_input::Scroll {
                        delta: -delta,
                        unit: horizon_input::ScrollUnit::Pixels,
                        phase: horizon_input::ScrollPhase::None,
                    }),
                    modifiers: horizon_input::Modifiers::default(),
                    mouse: anchor,
                };
                let mut out = FrameOutput::default();
                let saved_hovered = self.hovered;
                self.hovered = Some(target);
                let consumed = self.dispatch_chain(target, &scroll_event, &mut out, true);
                self.hovered = saved_hovered;
                consumed
            } else {
                false
            };
            if handled {
                self.queue_measure_check(target);
                self.layout_pending = true;
                self.invalidate();
            }
        }
        self.request_smooth();
    }

    fn paint_autoscroll(&self, canvas: &mut Canvas) {
        let Some(state) = &self.autoscroll else {
            return;
        };
        let origin = state.anchor;
        let badge = Rect::new(origin.x - 13.0, origin.y - 13.0, 26.0, 26.0);
        canvas.rounded_rect(badge, 13.0, self.theme.popup());
        canvas.stroke_rect(badge, 13.0, 1.0, self.theme.line());
        canvas.circle(origin, 1.5, self.theme.accent);
        for (enabled, axis) in [(state.axes.0, Vec2::X), (state.axes.1, Vec2::Y)] {
            if enabled {
                for dir in [axis, -axis] {
                    let base = origin + dir * 5.5;
                    let half = dir.perp() * 2.5;
                    canvas.fill_triangle(
                        origin + dir * 9.5,
                        base + half,
                        base - half,
                        self.theme.muted,
                    );
                }
            }
        }
    }

    fn open_context_menu(&mut self, id: WidgetId, point: Vec2, keyboard: bool) -> bool {
        if self.viewport.is_empty() {
            return false;
        }
        let modal = self.topmost_modal();
        let mut candidate = Some(id);
        while let Some(owner) = candidate {
            if !self.is_visible_enabled(owner)
                || modal.is_some_and(|root| !self.is_inside(owner, root))
            {
                return false;
            }
            let node = self.node(owner).unwrap();
            let entries = node.widget.context_menu_at(node.bounds, point);
            if !entries.is_empty() {
                self.dismiss_hover_tip();
                self.navigator.clear_repeat();
                self.arrow_held = false;
                let Some(menu) = InnerMenu::open_at(rows_of(entries), point) else {
                    return false;
                };
                let menu = if keyboard { menu.with_keys() } else { menu };
                self.context_menu = Some(ContextPopup { owner, menu });
                self.invalidate();
                return true;
            }
            candidate = node.parent;
        }
        false
    }

    fn close_context_menu(&mut self) {
        if self.context_menu.take().is_some() {
            self.invalidate();
        }
    }

    fn activate_context_menu(&mut self, owner: WidgetId, id: String, out: &mut FrameOutput) {
        let Some(mut ctx) = self.make_ctx(owner) else {
            return;
        };
        ctx.context_menu_clipboard = self.last_copied_text.clone();
        let handled = self
            .node_mut(owner)
            .is_some_and(|node| node.widget.on_context_menu_action(&id, &mut ctx));
        self.finish_ctx(owner, &mut ctx, out);
        if !handled && self.is_alive(owner) {
            self.context_menu_actions.push((owner, id));
        }
    }

    fn route_context_menu(&mut self, event: &Event, out: &mut FrameOutput) -> bool {
        let Some(owner) = self.context_menu.as_ref().map(|menu| menu.owner) else {
            return false;
        };
        if !self.is_visible_enabled(owner)
            || self.pointer_shielded()
            || self
                .topmost_modal()
                .is_some_and(|root| !self.is_inside(owner, root))
        {
            self.close_context_menu();
            return false;
        }
        let is_press = matches!(&event.event, InputEvent::Pointer(p) if p.phase == Phase::Down);
        match &event.event {
            InputEvent::Pointer(p) => self.last_pointer = p.position,
            InputEvent::MouseMotion(point) => self.last_pointer = *point,
            _ => {}
        }
        let Some(mut ctx) = self.make_ctx(owner) else {
            return false;
        };
        ctx.font = self.menu_font.as_ref().unwrap_or(&self.font).clone();
        let menu = &mut self.context_menu.as_mut().expect("a menu that is open").menu;
        let answer = menu.event(&mut ctx, event);
        if ctx.needs_redraw() {
            self.invalidate();
        }
        match answer {
            MenuAnswer::Open => return true,
            MenuAnswer::Passed => {
                self.close_context_menu();
                return false;
            }
            MenuAnswer::Closed => self.close_context_menu(),
            MenuAnswer::Picked(id) => {
                self.close_context_menu();
                self.activate_context_menu(owner, id, out);
            }
        }
        // Whoever is below the menu doesn't get the end of a press that was the menu's.
        if let InputEvent::Pointer(p) = &event.event
            && is_press
        {
            self.blocked_releases.push((p.kind, p.id, p.button));
        }
        true
    }

    /// Drain context menu actions that widgets left for their host.
    pub fn take_context_menu_actions(&mut self) -> Vec<(WidgetId, String)> {
        std::mem::take(&mut self.context_menu_actions)
    }

    /// A press outside a popup that is open goes to the popup too, to close itself. Says whether one consumed
    /// it, which keeps the press from reaching what is under it.
    fn notify_outside_overlays(
        &mut self,
        event: &Event,
        point: Vec2,
        hit: Option<WidgetId>,
        out: &mut FrameOutput,
    ) -> bool {
        let modal = self.topmost_modal();
        let owners: Vec<WidgetId> = self
            .draw_order()
            .into_iter()
            .rev()
            .filter(|id| {
                self.node(*id).is_some_and(|n| n.widget.popup_overlay())
                    && self.overlay_rect(*id).is_some()
            })
            .filter(|id| modal.is_none_or(|m| self.is_inside(*id, m)))
            .collect();
        for owner in owners {
            let inside = self.overlay_rect(owner).is_some_and(|r| r.contains(point))
                || hit.is_some_and(|h| self.is_inside(h, owner));
            if !inside && self.dispatch_one(owner, event, out) {
                return true;
            }
        }
        false
    }

    fn prepare_scroll_inputs(&mut self, input: &InputState) {
        use horizon_input::ScrollPhase;
        if self.context_menu.is_some() || self.pointer_shielded()
            || !input
                .events()
                .iter()
                .any(|e| matches!(&e.event, InputEvent::Scroll(s) if s.delta.x != 0.0 || s.delta.y != 0.0))
        {
            return;
        }
        let modal = self.topmost_modal();
        for event in input.events() {
            let InputEvent::Scroll(scroll) = &event.event else {
                continue;
            };
            if scroll.delta.x == 0.0 && scroll.delta.y == 0.0 {
                continue;
            }
            let from = self.scroll_from(scroll);
            let Some(mut id) = self
                .capture
                .or(from)
                .or_else(|| self.hit_test(event.mouse))
                .or(self.hovered)
                .or_else(|| self.hit_test(self.last_pointer))
            else {
                continue;
            };
            let pan = matches!(scroll.phase, ScrollPhase::Touching | ScrollPhase::Momentum);
            loop {
                if !self.is_visible_enabled(id) || modal.is_some_and(|m| !self.is_inside(id, m)) {
                    break;
                }
                let pass = pan
                    && self.get::<crate::panels::ScrollPanel>(id).is_some_and(|p| {
                        (scroll.delta.y < 0. && p.offset() >= p.max_offset()
                            || scroll.delta.y > 0. && p.offset() <= 0.)
                            && std::iter::successors(self.parent(id), |&p| self.parent(p))
                                .any(|p| self.accepts_scroll(p))
                    });
                let overlay = self.node(id).is_some_and(|n| n.widget.popup_overlay())
                    && self.overlay_rect(id).is_some();
                if !pass {
                    let bounds = self.node(id).map(|n| n.bounds).unwrap_or(Rect::ZERO);
                    let consumes = self
                        .node(id)
                        .is_some_and(|n| n.widget.accepts_scroll_in(bounds));
                    if let Some(node) = self.node_mut(id) {
                        node.widget.cancel_pending_scroll();
                    }
                    if consumes || overlay {
                        break;
                    }
                } else if overlay {
                    break;
                }
                let Some(parent) = self.parent(id) else {
                    break;
                };
                id = parent;
            }
        }
    }

    fn route_scroll(&mut self, event: &Event, scroll: &Scroll, out: &mut FrameOutput) {
        use horizon_input::{ScrollPhase, ScrollUnit};
        let is_wheel = scroll.phase == ScrollPhase::None && scroll.unit != ScrollUnit::Pixels;
        let faster = (self.scroll_speed != 1.0 && is_wheel && !event.modifiers.primary()).then(|| {
            let scroll = Scroll { delta: scroll.delta * self.scroll_speed, ..*scroll };
            (Event { event: InputEvent::Scroll(scroll), ..event.clone() }, scroll)
        });
        let (event, scroll) = faster.as_ref().map_or((event, scroll), |(event, scroll)| (event, scroll));
        // A deferred finger has no mouse hover. The scroll carries the original
        // hit point even when the moving finger leaves the module or lifts.
        let from = self.scroll_from(scroll);
        if from.is_none() && (self.pan_from.is_some() || scroll.glides() && self.swipe.is_some()) {
            // What it began over is gone, and the rest of it is for nothing else.
            return;
        }
        let Some(mut id) = self
            .capture
            .or(from)
            .or_else(|| self.hit_test(event.mouse))
            .or(self.hovered)
            .or_else(|| self.hit_test(self.last_pointer))
        else {
            return;
        };
        let pan = matches!(scroll.phase, ScrollPhase::Touching | ScrollPhase::Momentum);
        let modal = self.topmost_modal();
        let first = id;
        let mut taker = None;
        loop {
            if !self.is_visible_enabled(id) || modal.is_some_and(|m| !self.is_inside(id, m)) {
                break;
            }
            // Let a containing scroller move before stretching an inner panel
            // that has already reached its boundary.
            let pass = pan
                && self.get::<crate::panels::ScrollPanel>(id).is_some_and(|p| {
                    (scroll.delta.y < 0. && p.offset() >= p.max_offset()
                        || scroll.delta.y > 0. && p.offset() <= 0.)
                        && std::iter::successors(self.parent(id), |&p| self.parent(p))
                            .any(|p| self.accepts_scroll(p))
                });
            if !pass && self.dispatch_one(id, event, out) {
                taker = Some(id);
                break;
            }
            if self.node(id).is_some_and(|n| n.widget.popup_overlay()) && self.overlay_rect(id).is_some() {
                break;
            }
            let Some(parent) = self.parent(id) else { break };
            id = parent;
        }
        self.keep_swipe(scroll, first, taker);
    }

    /// The widget a swipe already belongs to. Content that comes to lie under the pointer while it moves,
    /// or after the fingers are up, doesn't take it over.
    fn scroll_from(&self, scroll: &Scroll) -> Option<WidgetId> {
        use horizon_input::ScrollPhase;
        if scroll.phase == ScrollPhase::None {
            return None;
        }
        let anew = scroll.phase == ScrollPhase::MayBegin;
        let swipe = self.swipe.filter(|s| !anew && !(s.lifted && scroll.phase == ScrollPhase::Touching));
        self.pan_from.or(swipe.map(|s| s.widget)).filter(|id| self.node(*id).is_some())
    }

    fn keep_swipe(&mut self, scroll: &Scroll, first: WidgetId, taker: Option<WidgetId>) {
        use horizon_input::ScrollPhase;
        match scroll.phase {
            ScrollPhase::None => {}
            ScrollPhase::MayBegin | ScrollPhase::MomentumEnded => self.swipe = None,
            ScrollPhase::Touching => {
                let kept = self.swipe.filter(|s| !s.lifted && s.taken && self.node(s.widget).is_some());
                self.swipe = kept.or(Some(Swipe {
                    widget: taker.unwrap_or(first),
                    taken: taker.is_some(),
                    lifted: false,
                }));
            }
            ScrollPhase::Released | ScrollPhase::Momentum => {
                if let Some(swipe) = &mut self.swipe {
                    swipe.lifted = true;
                }
            }
        }
    }

    /// Returns whether the key did something.
    fn route_key(&mut self, event: &Event, key: Key, down: bool, out: &mut FrameOutput) -> bool {
        if down && key == Key::Escape && self.captured().is_some() {
            self.cancel_capture();
            return true;
        }
        // Shortcuts come before the keyboard, once for a press, so they work with a text box focused.
        let is_alt_alone = !down && key == Key::AltLeft && std::mem::take(&mut self.alt_alone);
        if (down || is_alt_alone) && self.dispatch_shortcut(event, out) {
            return true;
        }
        // Not even a button that the mouse holds down, which elsewhere would get the key.
        if self.keys == Keys::OverAGame && self.focused.is_none() && key != Key::Tab {
            self.escape_unused |= down && key == Key::Escape;
            return false;
        }
        if down && (moves_focus(key) || event.modifiers.primary() || event.modifiers.alt) {
            self.focus_visible = true;
            self.invalidate();
        }
        // Tab goes about the UI before it goes to a widget, unless that widget types it (an editor indenting).
        let plain_tab =
            key == Key::Tab && down && !event.modifiers.primary() && !event.modifiers.alt;
        // A navigation selection can exist without a keyboard owner. Confirming a text
        // control starts editing and must not submit it on the very same press.
        if down
            && matches!(key, Key::Enter | Key::KeypadEnter | Key::Space)
            && self.keyboard_target().is_none()
            && let Some(id) = self.navigation_selection()
        {
            self.set_keyboard_focus(Some(id));
            if self.node(id).is_some_and(|n| n.widget.accepts_text()) {
                return true;
            }
        }
        let target = self.keyboard_target();
        let tab_typed =
            target.is_some_and(|id| self.node(id).is_some_and(|n| n.widget.wants_tab()));
        let passes_by = self.keys == Keys::Menu
            && matches!(key, Key::Up | Key::Down)
            && target.and_then(|id| self.node(id)).is_some_and(|n| n.widget.opens_with_arrows());
        let consumed = match target {
            _ if passes_by => false,
            Some(id) if !plain_tab || tab_typed => self.dispatch_chain(id, event, out, true),
            _ => false,
        };
        if !down && is_arrow(key) {
            self.navigator.clear_repeat();
            self.arrow_held = false;
        }
        if consumed {
            return true;
        }
        if down
            && (key == Key::Menu || (key == Key::F10 && event.modifiers.shift))
            && let Some(id) = target.or_else(|| self.navigation_selection())
            && let Some(bounds) = self.bounds(id)
        {
            return self.open_context_menu(id, bounds.center(), true);
        }
        if self.keys == Keys::OverAGame && down && key == Key::Escape && self.topmost_modal().is_none() {
            self.leave_to_the_game();
            return true;
        }
        self.escape_unused |= down && key == Key::Escape;
        // Nobody wanted the key: it goes where the widget that has the keyboard says, else about the UI.
        if plain_tab && self.tab_redirect(event.modifiers.shift) {
            self.set_navigation_selection(self.focused);
            self.note_navigation(Some(NavAction::FocusChanged {
                from: None,
                to: self.focused,
            }));
            return true;
        }
        if plain_tab {
            self.set_navigation_selection(self.focused);
        }
        let before_nav = self.focused;
        let action = match key {
            Key::Tab if down && event.modifiers.shift => self.navigate(|n, h| n.previous(h)),
            Key::Tab if down => self.navigate(|n, h| n.next(h)),
            Key::Left | Key::Right | Key::Up | Key::Down => {
                self.arrow_held = down;
                self.navigate(|n, h| n.handle_key(h, key, down))
            }
            _ => None,
        };
        if plain_tab && action.is_some() && self.focused != before_nav {
            if let Some(id) = self.focused {
                if let Some(node) = self.node_mut(id) {
                    node.widget.focus_entered(event.modifiers.shift);
                }
            }
        }
        let _ = self.note_navigation(action);
        // A letter comes a second time, as text, and it is then that a text box takes it.
        let typed = key != Key::Escape && target.is_some_and(|id| self.accepts_text(id));
        self.focused != before_nav || typed
    }

    // ---- results ------------------------------------------------------------------------------------------------

    fn apply_frame_output(&mut self, out: FrameOutput) {
        self.smooth |= out.smooth;
        if out.redraw {
            self.invalidate();
        }
        if let Some(after) = out.redraw_after {
            if after <= 0.0 {
                self.invalidate();
            }
            self.redraw_after = Some(match self.redraw_after {
                Some(cur) => cur.min(after),
                None => after,
            });
        }
        if let Some(text) = out.clipboard {
            self.last_copied_text = Some(text.clone());
            self.clipboard = Some(text);
        }
        if let Some(area) = out.ime_area {
            self.ime_area = Some(area);
        }
    }

    /// Do what the windows asked for (when [`set_window_actions`](Self::set_window_actions) is on): move and resize
    /// them, raise them, hide them as they are closed or minimised. The requests that moved or raised something
    /// are used up, the others stay queued for [`drain_actions`](Self::drain_actions).
    fn process_window_actions(&mut self) {
        if !self.window_actions {
            return;
        }
        let queued = std::mem::take(&mut self.actions);
        let mut kept = VecDeque::with_capacity(queued.len());
        for (id, action) in queued {
            let name = match &action {
                Action::Custom(name) if self.window(id).is_some() => name.clone(),
                _ => {
                    kept.push_back((id, action));
                    continue;
                }
            };
            match name.as_str() {
                window_action::MOVE => {
                    let delta = self.window_mut(id).and_then(WindowPanel::take_move);
                    if let (Some(delta), Some(node)) = (delta, self.node_mut(id)) {
                        node.style.position += delta;
                        self.follow_window_pointer(id);
                        self.layout_changed(id);
                    }
                    continue;
                }
                window_action::RESIZE => {
                    let wanted = self.window_mut(id).and_then(WindowPanel::take_resize);
                    let old = self.node(id).map_or(Vec2::ZERO, |n| n.bounds.size());
                    if let (Some(size), Some(node)) = (wanted, self.node_mut(id)) {
                        // The top left corner stays where it is, whichever point of it the window hangs off.
                        let style = &mut node.style;
                        let pivot = style.pivot.unwrap_or(style.anchor).factor();
                        style.position += (size - old) * pivot;
                        style.size = size;
                        self.follow_window_pointer(id);
                        self.queue_style_check(id);
                        self.layout_changed(id);
                    }
                    continue;
                }
                window_action::FRONT => {
                    self.bring_to_front(id);
                    continue;
                }
                // A window that sinks away stays up until it says it has gone.
                window_action::CLOSE => {
                    let leaving = self.window(id).is_some_and(WindowPanel::is_leaving);
                    if !leaving {
                        self.set_visible(id, false);
                    }
                }
                window_action::CLOSED | window_action::MINIMIZE => self.set_visible(id, false),
                _ => {}
            }
            kept.push_back((id, action));
        }
        // What was queued while these were handled comes after them.
        kept.append(&mut self.actions);
        self.actions = kept;
    }
}

/// Layers, stacking order, glass, skin, appearance and the cursor: what scripts and the platform set on a [`Ui`].
impl Ui {
    // ---- invalidation -------------------------------------------------------------------------------------------

    /// Say that what is painted may differ now, which asks for a frame and bumps [`generation`](Self::generation).
    #[track_caller]
    pub fn invalidate(&mut self) {
        costs::asked(0.0);
        self.redraw = true;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Counts the changes that can alter what is painted (a widget moved, hidden, restyled, a theme change, a
    /// widget asking for a redraw), for a cache of painted output to tell it is stale. It never goes back.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn node_shown(&self, node: &Node) -> bool {
        node.visible
            && node
                .layer
                .as_deref()
                .is_none_or(|layer| !self.hidden_layers.contains(layer))
    }

    // ---- layers -------------------------------------------------------------------------------------------------

    /// Put a widget on a layer, a name that several parts of a layout share so they can be shown and hidden
    /// together with [`set_layer_visible`](Self::set_layer_visible). What is inside the widget is on the layer too,
    /// unless it names one of its own. `None` or an empty name takes the widget off its layer.
    pub fn set_layer(&mut self, id: WidgetId, layer: Option<&str>) {
        let layer = layer
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned);
        if let Some(node) = self.node_mut(id) {
            node.layer = layer;
            self.layout_subtree(id);
            self.invalidate();
        }
    }

    /// The layer a widget names itself.
    pub fn layer(&self, id: WidgetId) -> Option<&str> {
        self.node(id)?.layer.as_deref()
    }

    /// The layer a widget is on, by what it or the nearest widget around it names.
    pub fn effective_layer(&self, id: WidgetId) -> Option<&str> {
        let mut cur = Some(id);
        while let Some(at) = cur {
            let node = self.node(at)?;
            if let Some(layer) = node.layer.as_deref() {
                return Some(layer);
            }
            cur = node.parent;
        }
        None
    }

    /// Show or hide a layer. A widget that names a hidden layer is neither painted nor hit, with all of its
    /// children, and the keyboard and the pointer let go of what disappears.
    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        let layer = layer.trim();
        let changed = if visible {
            self.hidden_layers.remove(layer)
        } else {
            !layer.is_empty() && self.hidden_layers.insert(layer.to_owned())
        };
        if changed {
            self.layout_all();
            self.invalidate();
            self.sanitize_state();
        }
    }

    pub fn is_layer_visible(&self, layer: &str) -> bool {
        !self.hidden_layers.contains(layer.trim())
    }

    /// The layers that are hidden right now.
    pub fn hidden_layers(&self) -> impl Iterator<Item = &str> {
        self.hidden_layers.iter().map(String::as_str)
    }

    /// Hide exactly these layers (a layout's `compositor.hidden_layers`) and show every other.
    pub fn set_hidden_layers<I>(&mut self, layers: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let wanted: HashSet<String> = layers
            .into_iter()
            .map(|l| l.as_ref().trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        if wanted != self.hidden_layers {
            self.hidden_layers = wanted;
            self.invalidate();
            self.sanitize_state();
        }
    }

    /// Whether a widget is out of sight because it, or something it is inside of, is on a hidden layer.
    pub fn is_hidden_by_layer(&self, id: WidgetId) -> bool {
        let mut cur = Some(id);
        while let Some(at) = cur {
            let Some(node) = self.node(at) else {
                return false;
            };
            if node
                .layer
                .as_deref()
                .is_some_and(|l| self.hidden_layers.contains(l))
            {
                return true;
            }
            cur = node.parent;
        }
        false
    }

    /// The widgets whose effective layer is `layer`, in tree order.
    pub fn widgets_on_layer(&self, layer: &str) -> Vec<WidgetId> {
        let mut found = Vec::new();
        let mut all = Vec::new();
        for root in &self.roots {
            self.collect_subtree(*root, &mut all);
        }
        for id in all {
            if self.effective_layer(id) == Some(layer) {
                found.push(id);
            }
        }
        found
    }

    // ---- stacking order -----------------------------------------------------------------------------------------

    /// Draw `id` behind its siblings.
    pub fn send_to_back(&mut self, id: WidgetId) {
        let Some(own) = self.node(id).map(|n| n.z) else {
            return;
        };
        let bottom = self
            .sibling_ids(id)
            .into_iter()
            .filter(|s| *s != id)
            .filter_map(|s| self.node(s).map(|n| n.z))
            .min();
        if let Some(bottom) = bottom {
            if own >= bottom {
                self.set_z(id, bottom.saturating_sub(1));
            }
        }
    }

    /// Where a widget is among its siblings in the order they were added or moved to (which settles the stacking
    /// of those with the same z).
    pub fn sibling_index(&self, id: WidgetId) -> Option<usize> {
        self.sibling_ids(id).iter().position(|s| *s == id)
    }

    /// Move a widget to a place among its siblings, counted from the first, held to the last.
    pub fn set_sibling_index(&mut self, id: WidgetId, index: usize) {
        let Some(parent) = self.node(id).map(|n| n.parent) else {
            return;
        };
        let list: &mut Vec<WidgetId> = match parent {
            Some(p) => match self.node_mut(p) {
                Some(p) => &mut p.children,
                None => return,
            },
            None => &mut self.roots,
        };
        let Some(at) = list.iter().position(|s| *s == id) else {
            return;
        };
        let moved = list.remove(at);
        let index = index.min(list.len());
        list.insert(index, moved);
        if let Some(parent) = parent {
            self.layout_changed(parent);
        }
        self.invalidate();
    }

    fn sibling_ids(&self, id: WidgetId) -> Vec<WidgetId> {
        match self.node(id).map(|n| n.parent) {
            Some(Some(p)) => self.node(p).map(|n| n.children.clone()).unwrap_or_default(),
            Some(None) => self.roots.clone(),
            None => Vec::new(),
        }
    }

    // ---- glass --------------------------------------------------------------------------------------------------

    pub(crate) fn glass_pointer(&self) -> Option<Vec2> {
        (!self.touch).then_some(self.last_pointer)
    }
    fn mark_glass(&self, canvas: &mut Canvas, mut pane: GlassParams, area: Rect) {
        if self.appearance.reduce_transparency {
            return;
        }
        // Canvas owns the nested clip, transform and cumulative opacity.
        pane.rect = area;
        pane.clip = Some(area);
        pane.pointer = self.glass_pointer();
        canvas.mark_glass(pane);
    }
    /// Insert glass immediately before this widget's content. Hosts replaying
    /// ordered markers should skip the separate [`glass_panes`](Self::glass_panes) fallback.
    pub fn set_glass(&mut self, id: WidgetId, glass: Option<GlassParams>) {
        if let Some(node) = self.node_mut(id) {
            node.glass = glass;
            self.invalidate();
        }
    }

    pub fn glass(&self, id: WidgetId) -> Option<&GlassParams> {
        self.node(id)?.glass.as_ref()
    }

    /// The glass of popups (menus, dialogs, a palette): the area of every open overlay is a pane of it.
    pub fn set_popup_glass(&mut self, glass: Option<GlassParams>) {
        if self.popup_glass != glass {
            self.popup_glass = glass;
            self.invalidate();
        }
    }

    pub fn popup_glass(&self) -> Option<&GlassParams> {
        self.popup_glass.as_ref()
    }

    /// Every pane of glass of the shown widgets and popups, back to front, in the pixels of the UI as laid out
    /// at the last update. None while the system asks for less transparency, which leaves the widgets on their
    /// own solid backgrounds.
    pub fn glass_panes(&self) -> Vec<GlassParams> {
        if self.appearance.reduce_transparency {
            return Vec::new();
        }
        let pointer = self.glass_pointer();
        let mut panes = Vec::new();
        for id in self.draw_order() {
            let Some(node) = self.node(id) else {
                continue;
            };
            let Some(glass) = node.glass.or_else(|| node.widget.glass()) else {
                continue;
            };
            let Some(visible) = node.bounds.intersection(self.viewport) else {
                continue;
            };
            let clip = self.ancestor_clip(id).and_then(|c| c.intersection(visible));
            let Some(clip) = clip else {
                continue;
            };
            let mut pane = glass;
            pane.rect = node.bounds;
            pane.clip = Some(clip);
            pane.pointer = pointer;
            panes.push(pane);
        }
        if let Some(popup) = self.popup_glass {
            for id in self.draw_order() {
                let Some(area) = self.overlay_rect(id) else {
                    continue;
                };
                let mut pane = popup;
                pane.rect = area;
                pane.clip = area.intersection(self.viewport);
                pane.pointer = pointer;
                if pane.clip.is_some() {
                    panes.push(pane);
                }
            }
        }
        panes
    }

    // ---- theme, skin and appearance ------------------------------------------------------------------------------

    /// Set the theme the UI is built on. A skin, the system's appearance and the accessibility flags are applied
    /// over it, so [`theme`](Self::theme) can differ from what was given.
    pub fn set_theme(&mut self, theme: Theme) {
        if self.font.id() == self.usual_font.id() {
            self.usual_font = Font::ui();
            self.font = self.usual_font.clone();
        }
        self.base_theme = theme;
        self.refresh_theme();
    }

    /// The theme before the skin and the appearance are applied.
    pub fn base_theme(&self) -> Theme {
        self.base_theme
    }

    /// Dress the UI in a skin pack's colours (`None` takes it off). Sprites are drawn with
    /// [`paint_skin`](Self::paint_skin) once a renderer is set.
    pub fn set_skin(&mut self, skin: Option<SkinPack>) {
        self.skin = skin.map(Arc::new);
        if self.skin.is_none() {
            self.skin_renderer = None;
        }
        self.refresh_theme();
    }

    /// Use a skin pack in full: its colours for the theme and its sprites, resolved through `resolver`, for the
    /// renderer, at the scale the UI was last drawn at.
    pub fn use_skin(&mut self, skin: SkinPack, resolver: &impl AssetResolver) {
        let renderer = SkinRenderer::from_pack(&skin, resolver).with_dpi_scale(self.scale);
        self.skin_renderer = Some(Arc::new(renderer));
        self.set_skin(Some(skin));
    }

    pub fn skin(&self) -> Option<&SkinPack> {
        self.skin.as_deref()
    }

    pub fn set_skin_renderer(&mut self, renderer: Option<SkinRenderer>) {
        self.skin_renderer = renderer.map(Arc::new);
        self.layout_all();
        self.invalidate();
    }

    pub fn skin_renderer(&self) -> Option<&SkinRenderer> {
        self.skin_renderer.as_deref()
    }

    /// The skin as the widgets painted by this `Ui` see it through [`Paint::skin`], if it has a renderer.
    fn skin_scope(&self) -> Option<SkinScope> {
        self.skin_renderer.as_ref().map(|renderer| SkinScope {
            renderer: Arc::clone(renderer),
            pack: self.skin.clone(),
        })
    }

    /// Draw the skin's sprite `name` in `state` over `dest`, tinted. Says whether the skin has it, which a widget
    /// that has no sprite paints itself for. Names the skin pack aliases resolve through it.
    pub fn paint_skin(
        &self,
        canvas: &mut Canvas,
        name: &str,
        state: SkinState,
        dest: Rect,
        tint: Color,
    ) -> bool {
        let Some(renderer) = &self.skin_renderer else {
            return false;
        };
        match self.skin.as_deref() {
            Some(pack) => renderer.draw_pack(canvas, pack, name, state, dest, tint),
            None => renderer.draw(canvas, name, state, dest, tint),
        }
    }

    /// Tell the UI what the system says about how things should look: reduced motion, reduced transparency,
    /// increased contrast and the rest. Motion is reduced for everything that animates (`MotionPolicy`), contrast
    /// and transparency change the theme, and [`Appearance::current`] reports the flags to widgets. The system's
    /// light or dark and accent colour only change the theme after
    /// [`follow_system_appearance`](Self::follow_system_appearance).
    pub fn set_appearance(&mut self, appearance: Appearance) {
        if appearance == self.appearance {
            return;
        }
        self.appearance = appearance;
        appearance.publish();
        horizon_tween::MotionPolicy::set_reduced_motion(appearance.reduce_motion);
        self.refresh_theme();
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// How far a notch of the mouse wheel scrolls, 1 for as far as the system says. A finger moves what is under it
    /// by its own way, so touch and touchpads stay as they are, and so does the wheel with Ctrl, which zooms. Set it
    /// on the outermost `Ui` only, the ones inside its widgets get what comes from it.
    pub fn set_scroll_speed(&mut self, speed: f32) {
        self.scroll_speed = if speed.is_finite() { speed.clamp(0.1, 10.0) } else { 1.0 };
    }

    /// How fast the middle button scrolls while it leads, 1 for the usual way. Like [`set_scroll_speed`](Self::set_scroll_speed)
    /// it is for the outermost `Ui`.
    pub fn set_autoscroll_speed(&mut self, speed: f32) {
        self.autoscroll_speed = speed;
    }

    /// Let the system's light or dark and its accent colour choose the theme, as the C# UI does on a Mac.
    pub fn follow_system_appearance(&mut self, follow: bool) {
        if self.follow_system != follow {
            self.follow_system = follow;
            self.refresh_theme();
        }
    }

    /// Build `theme` again from the base theme, the skin and the appearance.
    /// Takes the theme of the control that it stands in, as that has it on the screen. See [`crate::pane`].
    pub(crate) fn follow(&mut self, theme: &Theme, appearance: Appearance) {
        if self.is_inside && self.base_theme == *theme && self.appearance == appearance {
            return;
        }
        self.is_inside = true;
        self.appearance = appearance;
        self.base_theme = *theme;
        self.refresh_theme();
    }

    /// The help for what is under the pointer, for a host that shows it.
    pub(crate) fn help_at(&self, point: Vec2) -> Option<String> {
        self.hovered_tooltip_at(point).map(|(_, text)| text.into_owned())
    }

    fn refresh_theme(&mut self) {
        if self.is_inside {
            return self.spread_theme(self.base_theme);
        }
        let mut theme = self.base_theme;
        if self.follow_system {
            if let Some(dark) = self.appearance.dark {
                if dark != theme.is_dark() {
                    theme = if dark { Theme::dark() } else { Theme::light() };
                }
            }
            if let Some(accent) = self.appearance.accent {
                theme = theme.with_accent(accent);
            }
        }
        if let Some(skin) = self.skin.as_deref() {
            theme = skin.apply_to_theme(&theme);
        }
        if self.appearance.increase_contrast {
            theme = high_contrast(theme);
        }
        if self.appearance.reduce_transparency {
            theme = opaque(theme);
        }
        if theme.metrics.font_size.is_some() {
            theme = theme.with_font(&self.font);
        }
        self.spread_theme(theme);
    }

    fn spread_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.applied_theme = theme;
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let _skin = SkinGuard::enter(self.skin_scope());
        for node in self.slots.iter_mut().filter_map(|s| s.node.as_mut()) {
            node.widget.theme_changed(&theme);
        }
        self.layout_all();
        self.invalidate();
    }

    // ---- cursor -------------------------------------------------------------------------------------------------

    /// What the pointer should look like where it is: what the widget under it says (the captured widget first,
    /// then the hovered one and its parents), unless the program set one with
    /// [`set_cursor_override`](Self::set_cursor_override).
    pub fn cursor(&self) -> Cursor {
        if let Some(cursor) = self.cursor_override {
            return cursor;
        }
        if self.context_menu.is_some() {
            return Cursor::Default;
        }
        if let Some(state) = &self.autoscroll {
            return match state.axes {
                (true, true) => Cursor::Move,
                (true, false) => Cursor::ResizeHorizontal,
                _ => Cursor::ResizeVertical,
            };
        }
        if self.touch {
            return Cursor::Default;
        }
        // The edge of a node that can be dragged, which the pointer is on or has hold of.
        let grip = match self.resizing {
            Some(id) => self
                .node(id)
                .and_then(|n| n.visual.as_deref())
                .and_then(|v| v.drag.map(|d| d.edges)),
            None => self.grip_hover.map(|(_, edges)| edges),
        };
        if let Some(cursor) = grip.and_then(ResizeEdges::cursor) {
            return cursor;
        }
        let mut cur = self.capture.or(self.hovered);
        while let Some(id) = cur {
            let Some(node) = self.node(id) else {
                break;
            };
            if let Some(cursor) = node.widget.cursor(node.bounds, self.last_pointer) {
                return cursor;
            }
            cur = node.parent;
        }
        Cursor::Default
    }

    /// Force a cursor whatever is under the pointer (while the program drags something itself), `None` to let
    /// the widgets say again.
    pub fn set_cursor_override(&mut self, cursor: Option<Cursor>) {
        self.cursor_override = cursor;
    }

    // ---- shortcuts ----------------------------------------------------------------------------------------------

    /// Offer a key press to the shown, enabled widgets, the front ones first and only those inside the modal
    /// widget while there is one, before the focused widget has it. The first to consume it ends the pass, and
    /// the press then goes no further. Says whether it was consumed.
    fn dispatch_shortcut(&mut self, event: &Event, out: &mut FrameOutput) -> bool {
        let modal = self.topmost_modal();
        for id in self.draw_order().into_iter().rev() {
            if modal.is_some_and(|m| !self.is_inside(id, m)) || !self.enabled_chain(id) {
                continue;
            }
            let Some(mut ctx) = self.make_ctx(id) else {
                continue;
            };
            if let Some(node) = self.node_mut(id) {
                node.widget.shortcut(&mut ctx, event);
            }
            if self.finish_ctx(id, &mut ctx, out) {
                return true;
            }
        }
        false
    }
}

/// The contrast ratio text is held to under increased contrast (WCAG AAA).
const HIGH_CONTRAST: f32 = 7.0;

/// The theme as it is for someone who asked the system for more contrast: text at AAA, every other ink at AA
/// and borders, hovers and selections that show.
fn high_contrast(mut theme: Theme) -> Theme {
    for backdrop in [theme.surface, theme.background] {
        theme.text = theme::ensure_contrast(theme.text, backdrop, HIGH_CONTRAST);
    }
    let surface = theme.surface;
    theme.muted = theme::ensure_contrast(theme.muted, surface, theme::READABLE_CONTRAST);
    theme.accent = theme::ensure_contrast(theme.accent, surface, theme::READABLE_CONTRAST);
    theme.danger = theme::ensure_contrast(theme.danger, surface, theme::READABLE_CONTRAST);
    theme.success = theme::ensure_contrast(theme.success, surface, theme::READABLE_CONTRAST);
    theme.on_accent = theme.on_accent_for();
    theme.border = theme.text.with_alpha(theme.border.a.max(0.6));
    theme.hover = theme.text.with_alpha(theme.hover.a.max(0.18));
    theme.selection = theme.accent.with_alpha(theme.selection.a.max(0.45));
    theme
}

/// The theme with its backgrounds made solid, for someone who asked the system for less transparency.
fn opaque(mut theme: Theme) -> Theme {
    theme.background = theme::opaque_over_black(theme.background);
    theme.surface = theme::composite(theme.surface, theme.background);
    theme.elevated = theme::composite(theme.elevated, theme.surface);
    theme
}

/// How round the shadow of a lifted node is.
const LIFT_RADIUS: f32 = 8.0;
/// The smallest a dragged edge makes a node when it has no `min` of its own, in pixels.
const MIN_DRAGGED: f32 = 8.0;

/// What a layout asks of any widget (see [`crate::visual`]), the tooltips, and what is open over the UI.
impl Ui {
    // ---- visuals ------------------------------------------------------------------------------------------------

    /// What the node's layout asks of it beyond its style, `None` while nothing was asked.
    pub fn visual(&self, id: WidgetId) -> Option<&Visual> {
        self.node(id)?.visual.as_deref()
    }

    /// The node's [`Visual`], made on the way. Changing its `scale` or `slide` is a change of layout, which is
    /// looked at before the next frame.
    pub fn visual_mut(&mut self, id: WidgetId) -> Option<&mut Visual> {
        self.layout_changed(id);
        self.invalidate();
        let node = self.node_mut(id)?;
        Some(&mut **node.visual.get_or_insert_with(Box::default))
    }

    /// Set a property of a layout file by name: `scale`, `lift`, `hover`, `hover_amount`, `hover_time`, `intro`,
    /// `intro_time`, `intro_delay`, `intro_offset`, `intro_easing`, `slide`, `slide_as_unit`, `slide_time`,
    /// `shown`, `resize`, `grip_size` and `grip_reach` (see [`crate::visual::VISUAL_PROPERTIES`]). `Ok(false)` says
    /// the name is none of those, an `Err` says why the value is wrong. A pair is [`VisualValue::Pair`] (a number
    /// fills both), an enum its name as [`VisualValue::Text`] (`"grow"`, `"out_cubic"`, `"right, bottom"`).
    /// Offsets point the screen's way, y down, like `pos`.
    pub fn set_visual_property(
        &mut self,
        id: WidgetId,
        name: &str,
        value: VisualValue<'_>,
    ) -> Result<bool, String> {
        if !Visual::handles(name) {
            return Ok(false);
        }
        if !self.is_alive(id) {
            return Err("the widget no longer exists".to_owned());
        }
        if name == "shown" {
            let VisualValue::Bool(shown) = value else {
                return Err("`shown` expects true or false".to_owned());
            };
            self.show(id, shown, false);
            return Ok(true);
        }
        let handled = match self.visual_mut(id) {
            Some(visual) => visual.set_property(name, value)?,
            None => false,
        };
        Ok(handled)
    }

    /// Show a node or put it away, sliding the way its `slide` says, or at once when it says none, when
    /// `instantly` or when the UI doesn't move. A node that is put away stays visible until it has slid out.
    pub fn show(&mut self, id: WidgetId, shown: bool, instantly: bool) {
        if !shown && self.subtree_has_hover_tip(id) {
            self.dismiss_hover_tip();
        }
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let speed = Appearance::motion_speed();
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let before = node.visible;
        let visible = node.visible;
        let visual = node.visual.get_or_insert_with(Box::default);
        node.visible = visual.show(shown, instantly, visible, speed);
        if node.visible != before {
            self.layout_subtree(id);
        } else {
            self.layout_changed(id);
        }
        self.invalidate();
    }

    /// Show a node that is put away, put it away if it is shown.
    pub fn toggle_shown(&mut self, id: WidgetId) {
        let shown = self.is_wanted(id);
        self.show(id, !shown, false);
    }

    /// Whether a node is wanted on screen: true on its way in, false on its way out.
    pub fn is_wanted(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| {
            n.visual
                .as_deref()
                .map_or(n.visible, |v| v.shown(n.visible))
        })
    }

    /// How much of a node is out, 0 put away and 1 all of it.
    pub fn slide_amount(&self, id: WidgetId) -> f32 {
        self.node(id).map_or(0.0, |n| {
            n.visual
                .as_deref()
                .map_or(f32::from(n.visible), |v| v.slide_amount(n.visible))
        })
    }

    /// Play the entrance of a node (its `intro`) and of everything in it that has one, once it is shown. Each
    /// waits its own `intro_delay` and the delays of what it is in, and `delay` on top. Loading a layout does this
    /// for the whole tree with [`play_intros`](Self::play_intros).
    pub fn play_intro(&mut self, id: WidgetId, delay: f32) {
        let _language = self.sync_locale();
        let _appearance = self.appearance.enter();
        let speed = Appearance::motion_speed();
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let own = node.visual.as_deref().map_or(0.0, |v| v.intro_delay);
        if let Some(visual) = node.visual.as_deref_mut() {
            visual.play_intro(delay, speed);
        }
        let children = node.children.clone();
        for child in children {
            self.play_intro(child, delay + own);
        }
        self.invalidate();
    }

    /// Play the entrances of the whole tree.
    pub fn play_intros(&mut self) {
        for id in self.roots.clone() {
            self.play_intro(id, 0.0);
        }
    }

    /// Whether the pointer is on the node or anything inside it.
    fn pointer_within(&self, id: WidgetId) -> bool {
        self.hovered.is_some_and(|h| self.is_inside(h, id))
    }

    /// Move the hover, the entrances and the slides along.
    fn step_visuals(&mut self, dt: f32) {
        let speed = Appearance::motion_speed();

        let animated: Vec<WidgetId> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let node = slot.node.as_ref()?;
                node.visual
                    .as_ref()
                    .map(|_| WidgetId::new(index, slot.generation))
            })
            .collect();
        for id in animated {
            let lit = self.node(id).is_some_and(|n| {
                n.visual.as_deref().is_some_and(|v| {
                    v.hover != crate::visual::HoverEffect::None
                        && (v.hover_held || self.pointer_within(id))
                }) && self.enabled_chain(id)
            });
            let Some(node) = self.node_mut(id) else {
                continue;
            };
            let Some(visual) = node.visual.as_deref_mut() else {
                continue;
            };
            let sliding = visual.sliding();
            let previous = visual
                .drawing(node.visible)
                .unwrap_or((Vec2::ZERO, Vec2::ONE, 1.));
            let (moving, ended) = visual.step(dt, lit, speed);
            let changed = previous
                != visual
                    .drawing(node.visible)
                    .unwrap_or((Vec2::ZERO, Vec2::ONE, 1.));
            visual.previous = (changed && speed > 0.).then_some(previous);
            let mut hide = false;
            if let Some(wanted) = ended {
                hide = !wanted;
                node.visible = wanted;
            }
            self.interpolating |= changed && speed > 0.;
            if moving || changed || ended.is_some() {
                self.invalidate();
            }
            if hide {
                self.layout_subtree(id);
            } else if sliding || ended.is_some() {
                self.layout_changed(id);
            }
        }
    }

    // ---- resizing -----------------------------------------------------------------------------------------------

    /// The node whose edge a point is on, the front one first, with which edges.
    pub(crate) fn grip_at(&self, point: Vec2) -> Option<(WidgetId, ResizeEdges)> {
        let modal = self.topmost_modal();
        for id in self.draw_order().into_iter().rev() {
            if modal.is_some_and(|m| !self.is_inside(id, m)) {
                continue;
            }
            let Some(node) = self.node(id) else {
                continue;
            };
            let Some(visual) = node.visual.as_deref().filter(|v| !v.resizable.is_empty()) else {
                continue;
            };
            if !self.enabled_chain(id) {
                continue;
            }
            let edges = visual.grip_at(node.bounds, point);
            if !edges.is_empty() {
                return Some((id, edges));
            }
        }
        None
    }

    /// Take hold of an edge on a press, move it on a move, let go on a lift. Says whether the pointer event is
    /// used up by it.
    fn route_resize(&mut self, pointer: &Pointer) -> bool {
        if let Some(id) = self.resizing {
            match pointer.phase {
                Phase::Down => return true,
                Phase::Move => {
                    self.drag_resize_anchored(id, pointer.position, 0., false, false);
                    return true;
                }
                Phase::Up | Phase::Cancel => {
                    self.end_resize(id);
                    return true;
                }
            }
        }
        match pointer.phase {
            Phase::Down => {
                if self.capture.is_some() {
                    return false;
                }
                let Some((id, edges)) = self.grip_at(pointer.position) else {
                    return false;
                };
                self.begin_resize(id, edges, pointer.position)
            }
            Phase::Move if self.capture.is_none() && pointer.kind == PointerKind::Mouse => {
                let now = self.grip_at(pointer.position);
                if now != self.grip_hover {
                    if let Some((old, _)) = self.grip_hover {
                        if let Some(visual) =
                            self.node_mut(old).and_then(|n| n.visual.as_deref_mut())
                        {
                            visual.set_active_grip(ResizeEdges::NONE);
                        }
                    }
                    if let Some((new, edges)) = now {
                        if let Some(visual) =
                            self.node_mut(new).and_then(|n| n.visual.as_deref_mut())
                        {
                            visual.set_active_grip(edges);
                        }
                    }
                    self.grip_hover = now;
                    self.invalidate();
                }
                false
            }
            _ => false,
        }
    }

    /// Hit-test arbitrary edges using module-local coordinates, even for a non-resizable widget.
    pub fn edges_at(
        &self,
        id: WidgetId,
        point: Vec2,
        edges: ResizeEdges,
        grip_size: f32,
        grip_reach: f32,
    ) -> ResizeEdges {
        self.bounds(id)
            .filter(|r| !r.is_empty())
            .map_or(ResizeEdges::NONE, |bounds| {
                Visual::edges_at_with(bounds, point, edges, grip_size, grip_reach)
            })
    }
    /// Start a captured drag from the laid-out bounds. An editor may explicitly choose edges
    /// that are disabled for automatic hit testing. A second drag cannot steal existing capture.
    pub fn begin_resize(&mut self, id: WidgetId, edges: ResizeEdges, point: Vec2) -> bool {
        if edges.is_empty()
            || !point.is_finite()
            || self.captured().is_some()
            || !self.is_visible_enabled(id)
            || !self.in_modal_scope(id)
        {
            return false;
        }
        let Some(node) = self.node(id) else {
            return false;
        };
        let size = node.bounds.size();
        if node.bounds.is_empty() || !size.is_finite() {
            return false;
        }
        let position = node.style.position;
        if let Some((old, _)) = self.grip_hover.take()
            && old != id
            && let Some(v) = self.node_mut(old).and_then(|n| n.visual.as_deref_mut())
        {
            v.set_active_grip(ResizeEdges::NONE);
        }
        let Some(visual) = self.visual_mut(id) else {
            return false;
        };
        visual.drag = Some(ResizeDrag {
            edges,
            from: point,
            size,
            position,
        });
        visual.set_active_grip(edges);
        self.resizing = Some(id);
        self.invalidate();
        true
    }
    pub fn is_resizing(&self, id: WidgetId) -> bool {
        self.resizing == Some(id)
    }
    /// Like UIComponent.DragResize, change Size only. A positive grid snaps the total size
    /// before clamping. All points are in the same y-down module space as begin_resize.
    pub fn drag_resize(&mut self, id: WidgetId, point: Vec2, snap: f32) -> bool {
        self.resize_to(id, point, snap, false, false, false)
    }
    /// Resize with pivot compensation to pin the opposite edge. From-center keeps the original
    /// position and doubles the pointer delta. Aspect locking applies to corners only.
    pub fn drag_resize_anchored(
        &mut self,
        id: WidgetId,
        point: Vec2,
        snap: f32,
        lock_aspect: bool,
        from_center: bool,
    ) -> bool {
        self.resize_to(id, point, snap, true, lock_aspect, from_center)
    }
    fn resize_to(
        &mut self,
        id: WidgetId,
        point: Vec2,
        snap: f32,
        anchored: bool,
        lock_aspect: bool,
        from_center: bool,
    ) -> bool {
        if !self.is_resizing(id) || !point.is_finite() || !snap.is_finite() {
            return false;
        }
        let Some(node) = self.node(id) else {
            return false;
        };
        let Some(drag) = node.visual.as_deref().and_then(|v| v.drag) else {
            return false;
        };
        let style = node.style;
        let moved = (point - drag.from) * if from_center { 2. } else { 1. };
        let limit = |value: f32, min: f32, max: f32| {
            let value = if snap > 0. {
                (value / snap).round_ties_even() * snap
            } else {
                value
            };
            let value = value.max(min.max(MIN_DRAGGED));
            if max > 0. { value.min(max) } else { value }
        };
        let mut size = style.size;
        let horizontal = drag.edges.intersects(ResizeEdges::HORIZONTAL);
        let vertical = drag.edges.intersects(ResizeEdges::VERTICAL);
        let right = drag.edges.contains(ResizeEdges::RIGHT);
        let bottom = drag.edges.contains(ResizeEdges::BOTTOM);
        if horizontal {
            size.x = limit(
                drag.size.x + if right { moved.x } else { -moved.x },
                style.min.x,
                style.max.x,
            );
        }
        if vertical {
            size.y = limit(
                drag.size.y + if bottom { moved.y } else { -moved.y },
                style.min.y,
                style.max.y,
            );
        }
        if lock_aspect && horizontal && vertical && drag.size.min_element() > 0.001 {
            let ratio = drag.size.x / drag.size.y;
            let delta = (size - drag.size).abs();
            if delta.x >= delta.y {
                size.y = limit(size.x / ratio, style.min.y, style.max.y);
            } else {
                size.x = limit(size.y * ratio, style.min.x, style.max.x);
            }
        }
        let mut position = if anchored {
            drag.position
        } else {
            style.position
        };
        if anchored && !from_center {
            let pivot = style.pivot.unwrap_or(style.anchor).factor();
            let grown = size - drag.size;
            if horizontal {
                position.x += if right { pivot.x } else { pivot.x - 1. } * grown.x;
            }
            if vertical {
                position.y += if bottom { pivot.y } else { pivot.y - 1. } * grown.y;
            }
        }
        if !size.is_finite()
            || !position.is_finite()
            || (size == style.size && position == style.position)
        {
            return false;
        }
        let Some(node) = self.node_mut(id) else {
            return false;
        };
        node.style.size = size;
        node.style.position = position;
        self.queue_style_check(id);
        self.layout_changed(id);
        self.actions
            .push_back((id, Action::Custom(RESIZED.to_owned())));
        self.invalidate();
        true
    }
    /// Release once. Pointer cancellation, Escape and focus loss keep the last applied size.
    pub fn end_resize(&mut self, id: WidgetId) -> bool {
        if !self.is_resizing(id) {
            return false;
        }
        self.resizing = None;
        if let Some(visual) = self.node_mut(id).and_then(|n| n.visual.as_deref_mut()) {
            visual.drag = None;
            visual.set_active_grip(ResizeEdges::NONE);
        }
        self.grip_hover = None;
        self.actions
            .push_back((id, Action::Custom(RESIZE_ENDED.to_owned())));
        self.invalidate();
        true
    }

    // ---- tooltips, hit testing, overlays ------------------------------------------------------------------------

    /// What can be seen now, as data: what each widget that is shown [says of itself](Widget::access_node), with what is in it. A
    /// widget that says nothing is left out, and what is in it stands in its place.
    #[must_use]
    pub fn access_tree(&self) -> Vec<AccessNode> {
        let mut found = Vec::new();
        for &root in &self.roots {
            self.access_into(root, true, &mut found);
        }
        found
    }

    fn access_into(&self, id: WidgetId, is_on: bool, found: &mut Vec<AccessNode>) {
        let Some(node) = self.node(id).filter(|node| self.node_shown(node)) else {
            return;
        };
        let is_on = is_on && node.enabled && node.widget.subtree_interactive();
        let mut inside = Vec::new();
        if node.widget.shows_children() {
            for (at, &child) in node.children.iter().enumerate() {
                if node.widget.child_shown(at) {
                    self.access_into(child, is_on, &mut inside);
                }
            }
        }
        let Some(mut own) = node.widget.access_node(node.bounds) else {
            found.append(&mut inside);
            return;
        };
        own.is_disabled |= !is_on;
        if self.focused == Some(id) && !self.keyboard_elsewhere {
            own.is_focused = true;
        } else {
            own.lose_focus();
        }
        if let Some(name) = &node.access_name {
            own.name.clone_from(name);
        }
        // An icon is called what its help says.
        if let Some(tip) = self.tooltip(id) {
            let said = Said::of(tip);
            if own.name.is_empty() {
                (own.name, own.description) = (said.name.to_owned(), said.rest());
            } else if own.description.is_empty() && own.name != said.name {
                own.description = [said.name, &said.rest()].join("\n").trim_end().to_owned();
            }
            if own.keys.is_empty() {
                said.keys.clone_into(&mut own.keys);
            }
        }
        own.children.append(&mut inside);
        found.push(own);
    }

    /// The help text of a widget: what was set for it with [`set_tooltip`](Self::set_tooltip), else what the
    /// widget says itself.
    pub fn tooltip(&self, id: WidgetId) -> Option<&str> {
        let node = self.node(id)?;
        node.tooltip
            .as_deref()
            .or_else(|| node.widget.tooltip())
            .filter(|text| !text.is_empty())
    }

    pub(crate) fn tooltip_at(&self, id: WidgetId, point: Vec2) -> Option<Cow<'_, str>> {
        let node = self.node(id)?;
        let text = match &node.tooltip {
            Some(text) => Cow::Borrowed(text.as_str()),
            None => Cow::Owned(node.widget.tooltip_at(node.bounds, point)?),
        };
        (!text.is_empty()).then_some(text)
    }

    fn hovered_tooltip_at(&self, point: Vec2) -> Option<(WidgetId, Cow<'_, str>)> {
        if self.context_menu.is_some() {
            return None;
        }
        let mut cur = self.hovered;
        while let Some(id) = cur {
            if let Some(text) = self.tooltip_at(id, point) {
                let text = match text {
                    Cow::Borrowed(text) => Cow::Borrowed(self.resolve_text(text)),
                    Cow::Owned(text) => Cow::Owned(self.resolve_text(&text).to_owned()),
                };
                return Some((id, text));
            }
            cur = self.node(id)?.parent;
        }
        None
    }

    fn font_of<'a>(&'a self, node: &'a Node) -> &'a Font {
        node.font.as_ref().unwrap_or(&self.font)
    }

    /// The font of context menus where `font` is one for code, `None` for `font`.
    pub fn set_menu_font(&mut self, font: Option<Font>) {
        self.menu_font = font;
    }

    /// Gives a widget a face of its own, as code needs one among other widgets. `None` for the one
    /// of all widgets.
    pub fn set_font(&mut self, id: WidgetId, font: Option<Font>) {
        let shared = self.font.clone();
        let Some(node) = self.node_mut(id) else {
            return;
        };
        if node.font.as_ref().map(Font::id) == font.as_ref().map(Font::id) {
            return;
        }
        node.font = font;
        node.widget
            .prepare_measure(node.font.as_ref().unwrap_or(&shared));
        self.invalidate();
    }

    /// What a widget is called in the [`access_tree`](Self::access_tree), where it can't know that itself: a list by what is in it, a
    /// field by the words beside it. `None` takes it away again.
    pub fn set_access_name(&mut self, id: WidgetId, name: Option<&str>) {
        if let Some(node) = self.node_mut(id) {
            node.access_name = name.map(str::to_owned);
        }
    }

    /// Give a widget help text, `None` to take it away (what the widget says itself shows again).
    pub fn set_tooltip(&mut self, id: WidgetId, text: Option<&str>) {
        if let Some(node) = self.node_mut(id) {
            node.tooltip = text.map(str::to_owned);
        }
    }

    /// The help text under the pointer: the one of the hovered widget, else the closest widget around it that has
    /// one, with the widget it is of.
    pub fn hovered_tooltip(&self) -> Option<(WidgetId, &str)> {
        let mut cur = self.hovered;
        while let Some(id) = cur {
            if let Some(text) = self.tooltip(id) {
                return Some((id, self.resolve_text(text)));
            }
            cur = self.node(id)?.parent;
        }
        None
    }

    /// Whether the pointer can land on the widget itself. A widget that cannot passes the pointer on to what is
    /// behind it; what is inside it is still hit.
    pub fn set_hit_test_visible(&mut self, id: WidgetId, visible: bool) {
        if let Some(node) = self.node_mut(id) {
            node.hit_visible = visible;
        }
    }

    /// Sets whether pressing `id` or any descendant inside it leaves keyboard focus on whatever
    /// currently holds it (C# `PreserveFocus` / `LeavesFocus`).
    pub fn set_preserve_focus(&mut self, id: WidgetId, preserve: bool) {
        if let Some(node) = self.node_mut(id) {
            node.preserve_focus = preserve;
        }
    }

    /// Whether `id` or any ancestor preserves keyboard focus across presses (`set_preserve_focus`
    /// or `Widget::leaves_focus`).
    pub fn preserves_focus(&self, id: WidgetId) -> bool {
        let mut cur = Some(id);
        while let Some(node_id) = cur {
            let Some(node) = self.node(node_id) else {
                break;
            };
            if node.preserve_focus || node.widget.leaves_focus() {
                return true;
            }
            cur = node.parent;
        }
        false
    }

    /// Whether anything is open over the UI that takes the pointer and the keyboard before the rest: a modal
    /// widget, or a widget with a popup or an overlay open (a dropdown's list, a menu, a dialog's scrim).
    pub fn has_open_overlay(&self) -> bool {
        self.context_menu.is_some()
            || self.topmost_modal().is_some()
            || self.draw_order().into_iter().any(|id| {
                self.node(id).is_some_and(|n| n.widget.popup_overlay())
                    && self.overlay_rect(id).is_some()
            })
    }
}

/// The action a node that is dragged to a new size emits, with each size it takes (read it from
/// [`Ui::bounds`] or the style).
pub const RESIZED: &str = "resized";
/// The action a node emits when the edge that was dragged is let go of.
pub const RESIZE_ENDED: &str = "resize_ended";

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

/// The arrow that a gamepad holds down, with its own arrows or its left stick.
fn pad_way(pad: &Gamepad) -> Option<Key> {
    use GamepadInput::*;
    let of = |ways: [(GamepadInput, Key); 4]| ways.into_iter().find(|(way, _)| pad.is_down(*way)).map(|(_, key)| key);
    let stick = pad.state.left_stick;
    let [up, down] = [(LeftStickUp, Key::Up), (LeftStickDown, Key::Down)];
    let [left, right] = [(LeftStickLeft, Key::Left), (LeftStickRight, Key::Right)];
    // Held between two ways, a stick goes the one it leans to more.
    let leans = if stick.x.abs() > stick.y.abs() { [left, right, up, down] } else { [up, down, left, right] };
    of([(DPadUp, Key::Up), (DPadDown, Key::Down), (DPadLeft, Key::Left), (DPadRight, Key::Right)]).or_else(|| of(leans))
}

fn is_arrow(key: Key) -> bool {
    matches!(key, Key::Left | Key::Right | Key::Up | Key::Down)
}

/// The keys that go about the UI rather than type, any of them pressed and the focus ring shows.
fn moves_focus(key: Key) -> bool {
    matches!(
        key,
        Key::Tab
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Enter
            | Key::Space
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::{Action, EventCtx, Paint, Widget};
    use horizon_input::{Event, InputEvent, Key, Modifiers, Phase, Pointer, PointerKind};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_widget_that_the_program_changed_asks_for_its_frame_itself() {
        struct Sign {
            text: u32,
            is_new: bool,
            ticks: u32,
        }
        impl Widget for Sign {
            fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
                Vec2::new(40.0, 20.0)
            }
            fn paint(&self, _: &mut Paint<'_>) {}
            fn wants_drawing(&self) -> bool {
                self.is_new
            }
            fn tick(&mut self, ctx: &mut EventCtx, _: f32) {
                self.ticks += 1;
                if std::mem::take(&mut self.is_new) {
                    ctx.redraw();
                }
            }
        }
        let mut ui = Ui::new();
        let id = ui.add(Sign { text: 0, is_new: false, ticks: 0 });
        let room = Rect::new(0.0, 0.0, 200.0, 100.0);
        let write = |ui: &mut Ui, text: u32| {
            let sign = ui.get_mut::<Sign>(id).unwrap();
            sign.is_new |= sign.text != text;
            sign.text = text;
        };
        let update = |ui: &mut Ui| {
            ui.update(&InputState::default(), room, 0.016);
        };
        let draw = |ui: &mut Ui| ui.draw(&mut Canvas::new(), 1.0);
        for _ in 0..2 {
            update(&mut ui);
            draw(&mut ui);
        }
        assert!(!ui.needs_redraw(), "nothing happens, so nothing is drawn");

        // The program looks at it and leaves it as it is.
        write(&mut ui, 0);
        assert!(!ui.needs_redraw());

        // It changes after the tick of this frame, so the frame isn't enough, however often the places are worked out before the next one.
        update(&mut ui);
        write(&mut ui, 1);
        assert!(ui.needs_redraw());
        draw(&mut ui);
        assert!(ui.needs_redraw(), "it had no tick since");
        ui.prepare_layout(room);
        assert!(ui.needs_redraw());
        update(&mut ui);
        assert!(ui.needs_redraw(), "it asked in its tick");
        draw(&mut ui);
        assert!(!ui.needs_redraw(), "one more frame, and then none");

        // One that is hidden has no tick, so it would ask for ever.
        ui.set_visible(id, false);
        update(&mut ui);
        draw(&mut ui);
        write(&mut ui, 2);
        assert!(!ui.needs_redraw());
        ui.set_visible(id, true);
        update(&mut ui);
        draw(&mut ui);
        assert!(!ui.needs_redraw() && !ui.get::<Sign>(id).unwrap().is_new);

        write(&mut ui, 3);
        ui.remove(id);
        update(&mut ui);
        draw(&mut ui);
        assert!(!ui.needs_redraw(), "it is gone");
    }

    #[test]
    fn window_drag_follows_pointer_but_later_layout_still_interpolates() {
        let mut ui = Ui::new();
        let window = ui.add(crate::panels::WindowPanel::new("Drag"));
        let child = ui.add_child(window, crate::containers::Group);
        ui.set_style(
            window,
            Style {
                size: Vec2::new(300., 200.),
                ..Default::default()
            },
        );
        ui.set_style(
            child,
            Style {
                size: Vec2::splat(24.),
                ..Default::default()
            },
        );
        let viewport = Rect::new(0., 0., 800., 600.);
        let mut frame = |pointer: bool| {
            ui.begin_layout_tick();
            ui.style_mut(window).unwrap().position.x += 40.;
            if pointer {
                ui.follow_window_pointer(window);
            }
            ui.prepare_layout(viewport);
            ui.frame_fraction = 0.5;
            let mut canvas = Canvas::new();
            ui.draw(&mut canvas, 1.);
            let x = ui.bounds(window).unwrap().x;
            let min = canvas
                .quad_geometry()
                .map(|(_, r)| r.x)
                .fold(f32::INFINITY, f32::min);
            min - x
        };
        let baseline = frame(false);
        let dragged = frame(true);
        let later = frame(false);
        assert!((dragged - baseline).abs() < 0.1);
        assert!((later - baseline + 20.).abs() < 0.1);
    }

    #[derive(Default)]
    struct Probe {
        clicks: Rc<Cell<u32>>,
        seen_text: Rc<std::cell::RefCell<String>>,
        focusable: bool,
        z_overlay: Option<Rect>,
    }

    impl Probe {
        fn clickable(counter: Rc<Cell<u32>>) -> Self {
            Self {
                clicks: counter,
                focusable: true,
                ..Default::default()
            }
        }
    }

    impl Widget for Probe {
        fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
            Vec2::new(100.0, 20.0)
        }
        fn paint(&self, ctx: &mut Paint<'_>) {
            ctx.canvas.fill_rect(
                ctx.bounds,
                if ctx.hovered {
                    ctx.theme.hover
                } else {
                    ctx.theme.surface
                },
            );
        }
        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            match &event.event {
                InputEvent::Pointer(p)
                    if p.kind == PointerKind::Mouse && p.phase == Phase::Down && ctx.enabled =>
                {
                    self.clicks.set(self.clicks.get() + 1);
                    ctx.emit(Action::Pressed);
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                    ctx.redraw();
                }
                InputEvent::Pointer(p) if p.kind == PointerKind::Mouse && p.phase == Phase::Up => {
                    ctx.release();
                }
                InputEvent::Text(t) => {
                    self.seen_text.borrow_mut().push_str(t);
                    ctx.emit(Action::Changed);
                    ctx.consume();
                }
                InputEvent::Scroll(s) => {
                    self.seen_text
                        .borrow_mut()
                        .push_str(&format!("scroll:{:.0}", s.delta.y));
                    ctx.emit(Action::Changed);
                    ctx.consume();
                }
                InputEvent::Key {
                    key, down: true, ..
                } => {
                    ctx.emit(Action::Command(*key as u64));
                    if *key == Key::C {
                        ctx.copy_text("copied".into());
                    }
                    ctx.consume();
                }
                _ => {}
            }
        }
        fn focusable(&self) -> bool {
            self.focusable
        }
        fn overlay_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
            self.z_overlay
                .map(|r| Rect::new(bounds.x + r.x, bounds.y + r.y, r.width, r.height))
        }
        fn paint_overlay(&self, ctx: &mut Paint<'_>) {
            if let Some(r) = self.z_overlay {
                let b = Rect::new(ctx.bounds.x + r.x, ctx.bounds.y + r.y, r.width, r.height);
                ctx.canvas.fill_rect(b, ctx.theme.accent);
            }
        }
    }

    #[test]
    fn pending_font_work_precedes_measure_and_runs_once_per_mutation_batch() {
        struct Fit {
            pending: Option<String>,
            width: f32,
            calls: usize,
        }
        impl Widget for Fit {
            fn prepare_measure(&mut self, font: &Font) -> bool {
                self.calls += 1;
                let Some(s) = self.pending.take() else {
                    return false;
                };
                self.width = font.measure(&s, 14.).x;
                true
            }
            fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
                assert!(self.pending.is_none());
                Vec2::new(self.width, 24.)
            }
            fn paint(&self, ctx: &mut Paint<'_>) {
                ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
            }
        }
        let mut c = crate::compositor::UiCompositor::new();
        let module = c.create_module();
        let m = c.module_mut(module).unwrap();
        m.retained = true;
        let id = m.ui.add(Fit {
            pending: Some("short".into()),
            width: 0.,
            calls: 0,
        });
        let update = |c: &mut crate::compositor::UiCompositor| {
            c.update(&InputState::default(), Rect::new(0., 0., 800., 600.), 0.)
        };
        update(&mut c);
        assert_eq!(c.draw_retained().repainted, 1);
        let ui = &mut c.module_mut(module).unwrap().ui;
        let before = ui.get::<Fit>(id).unwrap().width;
        assert_eq!(ui.get::<Fit>(id).unwrap().calls, 1);
        for text in ["longer", "longest column heading"] {
            ui.get_mut::<Fit>(id).unwrap().pending = Some(text.into());
        }
        update(&mut c);
        let fit = c.module(module).unwrap().ui.get::<Fit>(id).unwrap();
        assert!(fit.width > before);
        assert_eq!(fit.calls, 2);
        assert_eq!(c.draw_retained().repainted, 1);
        c.module_mut(module)
            .unwrap()
            .ui
            .get_mut::<Fit>(id)
            .unwrap()
            .pending = Some("longest column heading".into());
        // A program can change the widget after update and paint immediately.
        assert_eq!(c.draw_retained().repainted, 1);
        update(&mut c);
        assert_eq!(c.draw_retained().repainted, 0);
        assert_eq!(
            c.module(module).unwrap().ui.get::<Fit>(id).unwrap().calls,
            3
        );
    }

    #[test]
    fn between_rounds_translation_once_and_never_replays_a_jump() {
        let mut ui = Ui::new();
        let parent = ui.add(Probe::default());
        let child = ui.add_child(parent, Probe::default());
        let screen = Rect::new(0., 0., 800., 600.);
        ui.update(&InputState::default(), screen, 0.);
        ui.style_mut(parent).unwrap().position.x += 20.;
        ui.update(&InputState::default(), screen, 0.);
        ui.frame_fraction = 0.5;
        assert_eq!(
            ui.drawing(ui.node(parent).unwrap(), false).unwrap().0.x,
            -10.
        );
        assert!(ui.drawing(ui.node(child).unwrap(), false).is_none());
        ui.style_mut(parent).unwrap().position.x += 300.;
        ui.update(&InputState::default(), screen, 0.);
        assert!(ui.drawing(ui.node(parent).unwrap(), false).is_none());
        let v = ui.visual_mut(child).unwrap();
        v.opacity = 0.75;
        v.previous = Some((Vec2::ZERO, Vec2::ONE, 0.25));
        assert_eq!(ui.drawing(ui.node(child).unwrap(), false).unwrap().2, 0.5);
    }

    #[test]
    fn a_popup_keeps_the_shadow_around_it() {
        struct Card;
        impl Widget for Card {
            fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
                Vec2::splat(20.)
            }
            fn paint(&self, _: &mut Paint<'_>) {}
            fn overlay_bounds(&self, _: Rect, _: Rect) -> Option<Rect> {
                Some(Rect::new(300., 300., 100., 50.))
            }
            fn paint_overlay(&self, ctx: &mut Paint<'_>) {
                // As far below it as the shadow of the highest surface goes, and further.
                for y in [380., 700.] {
                    let below = Rect::new(300., y, 100., 10.);
                    ctx.canvas.fill_rect(below, ctx.theme.accent);
                }
            }
        }
        let mut ui = Ui::new();
        ui.add(Card);
        ui.update(&InputState::default(), Rect::new(0., 0., 800., 800.), 0.);
        let mut canvas = Canvas::new();
        ui.draw(&mut canvas, 1.);
        let seen: Vec<_> = canvas.quad_geometry().map(|(_, r)| r.y).collect();
        assert_eq!(seen, [380.]);
    }

    #[test]
    fn nested_glass_precedes_content_then_popup_and_replays_once() {
        let mut compositor = crate::compositor::UiCompositor::new();
        let id = compositor.create_module();
        let module = compositor.module_mut(id).unwrap();
        module.retained = true;
        let parent = module.ui.add(Probe::default());
        let child = module.ui.add_child(
            parent,
            Probe {
                z_overlay: Some(Rect::new(1., 2., 30., 10.)),
                ..Default::default()
            },
        );
        for widget in [parent, child] {
            module.ui.set_glass(widget, Some(GlassParams::default()));
        }
        module.ui.set_popup_glass(Some(GlassParams::default()));
        compositor.update(&InputState::default(), Rect::new(0., 0., 800., 600.), 0.);
        let module = compositor.module(id).unwrap();
        let local = module.ui.overlay_rect(child).unwrap();
        let popup =
            Rect::from_corners(module.to_screen(local.min()), module.to_screen(local.max()));
        let frame = compositor.draw_retained();
        let layer = frame.layers.iter().find(|c| c.glass_count() > 0).unwrap();
        let marks = layer.glass_markers();
        assert_eq!(marks.len(), 3);
        assert!(
            marks[0].0 < marks[1].0 && marks[1].0 < marks[2].0 && marks[2].0 < layer.batch_count()
        );
        assert_eq!(marks[2].1.rect, popup);
        let retained = compositor.draw_retained();
        assert_eq!(retained.repainted, 0);
        assert_eq!(
            retained
                .layers
                .iter()
                .map(|c| c.glass_count())
                .sum::<usize>(),
            3
        );
        let ui = &mut compositor.module_mut(id).unwrap().ui;
        let mut appearance = ui.appearance();
        appearance.reduce_transparency = true;
        ui.set_appearance(appearance);
        assert!(
            compositor
                .draw_retained()
                .layers
                .iter()
                .all(|c| c.glass_count() == 0)
        );
    }

    #[test]
    fn deferred_blur_only_releases_its_owner() {
        let mut ui = Ui::new();
        let a = ui.add(Probe::clickable(Default::default()));
        let b = ui.add(Probe::clickable(Default::default()));
        ui.set_keyboard_focus(Some(a));
        let mut ctx = ui.make_ctx(a).unwrap();
        ctx.blur();
        let mut out = FrameOutput::default();
        ui.set_keyboard_focus(Some(b));
        ui.finish_ctx(a, &mut ctx, &mut out);
        assert_eq!(ui.focused(), Some(b));
        let mut ctx = ui.make_ctx(b).unwrap();
        assert!(ctx.focused);
        ctx.set_ime_area(Rect::new(0., 0., 1., 20.));
        ctx.focus();
        ctx.blur();
        ui.finish_ctx(b, &mut ctx, &mut out);
        assert_eq!(ui.focused(), None);
        assert!(out.ime_area.is_none());
    }
    fn ptr_event(phase: Phase, pos: Vec2) -> Event {
        Event {
            time: 0.0,
            event: InputEvent::Pointer(Pointer::mouse(
                phase,
                pos,
                horizon_input::MouseButton::Left,
            )),
            modifiers: Modifiers::default(),
            mouse: pos,
        }
    }
    fn key_event(key: Key, down: bool, shift: bool) -> Event {
        Event {
            time: 0.0,
            event: InputEvent::key(key, down),
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
            mouse: Vec2::ZERO,
        }
    }
    fn text_event(text: &str) -> Event {
        Event {
            time: 0.0,
            event: InputEvent::Text(text.to_owned()),
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        }
    }
    fn scroll_event(delta: Vec2) -> Event {
        Event {
            time: 0.0,
            event: InputEvent::Scroll(Scroll::lines(delta)),
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        }
    }

    #[test]
    fn a_wheel_scrolls_as_far_as_it_is_set_to_and_zooms_as_before() {
        let mut ui = Ui::new();
        let id = ui.add(Probe::default());
        ui.set_scroll_speed(3.0);
        let view = Rect::new(0.0, 0.0, 200.0, 100.0);
        ui.update(&InputState::default(), view, 0.016);
        let mut plain = scroll_event(Vec2::new(0.0, 2.0));
        plain.mouse = ui.bounds(id).unwrap().center();
        let mut zooms = plain.clone();
        (zooms.modifiers.control, zooms.modifiers.super_key) = (true, true);
        let mut touchpad = plain.clone();
        let points = Scroll { unit: horizon_input::ScrollUnit::Pixels, ..Scroll::lines(Vec2::new(0.0, 7.0)) };
        touchpad.event = InputEvent::Scroll(points);
        for event in [plain, zooms, touchpad] {
            ui.route_event_for_test(&event);
        }
        let seen = ui.get::<Probe>(id).unwrap().seen_text.borrow().clone();
        assert_eq!(seen, "scroll:6scroll:2scroll:7");
    }

    #[test]
    fn stable_ids_and_names() {
        let mut ui = Ui::new();
        let a = ui.add(Probe::default());
        let b = ui.add(Probe::default());
        assert_ne!(a, b);
        ui.set_name(a, "first");
        assert_eq!(ui.find("first"), Some(a));
        assert!(ui.get::<Probe>(a).is_some());
        assert!(ui.get_mut::<Probe>(b).is_some());
    }

    #[test]
    fn style_and_bounds_api() {
        let mut ui = Ui::new();
        let id = ui.add(Probe::default());
        let mut style = Style::default();
        style.size = Vec2::new(120.0, 30.0);
        ui.set_style(id, style);
        assert_eq!(ui.style_mut(id).unwrap().size, Vec2::new(120.0, 30.0));
        ui.update(
            &InputState::default(),
            Rect::new(0.0, 0.0, 800.0, 600.0),
            0.0,
        );
        let b = ui.bounds(id).unwrap();
        assert!(b.width > 0.0 && b.height > 0.0);
    }

    #[test]
    fn click_emits_action_focus_capture_and_redraw() {
        let clicks = Rc::new(Cell::new(0));
        let mut ui = Ui::new();
        let id = ui.add(Probe::clickable(clicks.clone()));
        ui.set_style(
            id,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );

        ui.update(&InputState::default(), Rect::new(0., 0., 800., 600.), 0.);
        let target = ui.bounds(id).unwrap().center();
        assert_eq!(ui.hit_test(target), Some(id));
        let mut input = InputState::default();
        input.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Down,
            target,
            horizon_input::MouseButton::Left,
        )));
        ui.update(&input, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);

        let actions: Vec<_> = ui.drain_actions().collect();
        assert_eq!(actions, vec![(id, Action::Pressed)]);
        assert_eq!(clicks.get(), 1);
        assert_eq!(ui.focused(), Some(id));
        assert_eq!(ui.captured(), Some(id));
        assert!(ui.needs_redraw());

        // Release clears capture.
        let mut input2 = InputState::default();
        input2.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Up,
            target,
            horizon_input::MouseButton::Left,
        )));
        ui.update(&input2, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        assert_eq!(ui.captured(), None);
    }

    #[test]
    fn confirm_starts_editing_navigation_selection_before_tab_traversal() {
        let mut ui = Ui::new();
        let name = ui.add(crate::controls::TextBox::new("name"));
        let clan = ui.add(crate::controls::TextBox::new("clan"));
        ui.set_navigation_selection(Some(name));
        assert_eq!(ui.focused(), None);
        let mut input = InputState::default();
        input.push(InputEvent::key(Key::Enter, true));
        ui.update(&input, Rect::new(0., 0., 800., 600.), 0.);
        assert_eq!(ui.focused(), Some(name));
        assert_eq!(ui.drain_actions().count(), 0);
        input.end_frame();
        input.push(InputEvent::key(Key::Tab, true));
        ui.update(&input, Rect::new(0., 0., 800., 600.), 0.);
        assert_eq!(ui.focused(), Some(clan));
    }

    #[test]
    fn a_key_the_host_takes_types_nothing_until_it_is_pressed_again() {
        let mut ui = Ui::new();
        let name = ui.add(crate::controls::TextBox::new(""));
        ui.set_focus(Some(name));
        let press = |ui: &mut Ui, key, repeat, text: &str| {
            let mut input = InputState::default();
            input.push(InputEvent::Key {
                key,
                down: true,
                repeat,
            });
            input.push(InputEvent::Text(text.to_owned()));
            ui.update(&input, Rect::new(0., 0., 800., 600.), 0.);
        };
        let text = |ui: &Ui| {
            ui.get::<crate::controls::TextBox>(name)
                .unwrap()
                .text()
                .to_owned()
        };
        press(&mut ui, Key::A, false, "a");
        ui.take_key(Key::Z);
        press(&mut ui, Key::Z, false, "z");
        press(&mut ui, Key::Z, true, "z");
        assert_eq!(text(&ui), "a");
        // Another key in between is typed, and the held one still is not.
        press(&mut ui, Key::B, false, "b");
        press(&mut ui, Key::Z, true, "z");
        assert_eq!(text(&ui), "ab");
        // Letting go was seen, or missed because another window was in front.
        let mut up = InputState::default();
        up.push(InputEvent::key(Key::Z, false));
        ui.update(&up, Rect::new(0., 0., 800., 600.), 0.);
        press(&mut ui, Key::Z, false, "z");
        ui.take_key(Key::Y);
        press(&mut ui, Key::Y, false, "y");
        press(&mut ui, Key::Y, false, "y");
        assert_eq!(text(&ui), "abzy");
    }

    #[test]
    fn tab_cycles_focusable_widgets() {
        let mut ui = Ui::new();
        let a = ui.add(Probe {
            focusable: true,
            ..Default::default()
        });
        let b = ui.add(Probe {
            focusable: true,
            ..Default::default()
        });
        ui.set_style(
            a,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );
        ui.set_style(
            b,
            Style {
                size: Vec2::new(100.0, 20.0),
                position: Vec2::new(0.0, 30.0),
                ..Style::default()
            },
        );

        let mut input = InputState::default();
        input.push(InputEvent::key(Key::Tab, true));
        ui.update(&input, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        assert_eq!(ui.focused(), Some(a));

        let mut input2 = InputState::default();
        input2.push(InputEvent::Key {
            key: Key::Tab,
            down: true,
            repeat: false,
        });
        ui.update(&input2, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        assert_eq!(ui.focused(), Some(b));

        // shift-tab goes back
        let mut input3 = InputState::default();
        input3.push_at(
            0.0,
            InputEvent::Key {
                key: Key::Tab,
                down: true,
                repeat: false,
            },
        );
        // push_at uses internal modifiers; easier to route via direct event helper
        ui.route_event_for_test(&key_event(Key::Tab, true, true));
        assert_eq!(ui.focused(), Some(a));
    }

    #[test]
    fn disabled_and_hidden_do_not_receive_pointer() {
        let clicks = Rc::new(Cell::new(0));
        let mut ui = Ui::new();
        let id = ui.add(Probe::clickable(clicks.clone()));
        ui.set_style(
            id,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );
        ui.set_enabled(id, false);

        let mut input = InputState::default();
        input.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Down,
            Vec2::new(10.0, 10.0),
            horizon_input::MouseButton::Left,
        )));
        ui.update(&input, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        assert_eq!(clicks.get(), 0);
        assert!(ui.drain_actions().next().is_none());
    }

    #[test]
    fn modal_blocks_hit_testing() {
        let a_clicks = Rc::new(Cell::new(0));
        let b_clicks = Rc::new(Cell::new(0));
        let mut ui = Ui::new();
        let a = ui.add(Probe::clickable(a_clicks.clone()));
        let b = ui.add(Probe::clickable(b_clicks.clone()));
        ui.set_style(
            a,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );
        ui.set_style(
            b,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );
        ui.set_modal(b, true);

        ui.update(&InputState::default(), Rect::new(0., 0., 800., 600.), 0.);
        let target = ui.bounds(b).unwrap().center();
        assert_eq!(ui.hit_test(target), Some(b));
        let mut input = InputState::default();
        input.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Down,
            target,
            horizon_input::MouseButton::Left,
        )));
        ui.update(&input, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        assert_eq!(a_clicks.get(), 0);
        assert_eq!(b_clicks.get(), 1);
    }

    #[test]
    fn outside_press_reaches_modal_owner_without_clicking_through() {
        let mut ui = Ui::new();
        let behind = Rc::new(Cell::new(0));
        let above = Rc::new(Cell::new(0));
        let button = ui.add(Probe::clickable(behind.clone()));
        let modal = ui.add(Probe::clickable(above.clone()));
        ui.style_mut(button).unwrap().position.x = -150.;
        ui.set_modal(modal, true);
        let screen = Rect::new(0., 0., 800., 600.);
        ui.update(&InputState::default(), screen, 0.);
        let point = ui.bounds(button).unwrap().center();
        assert!(!ui.bounds(modal).unwrap().contains(point));
        assert_eq!(ui.hit_test(point), None);
        ui.route_event_for_test(&ptr_event(Phase::Down, point));
        assert_eq!(above.get(), 1);
        assert_eq!(behind.get(), 0);
    }

    #[test]
    fn transparent_panel_grips_receive_module_input_without_blocking_the_body() {
        use crate::compositor::UiCompositor;
        use crate::panels::Panel;
        let mut compositor = UiCompositor::new();
        let id = compositor.create_module();
        let m = compositor.module_mut(id).unwrap();
        let panel = m.ui.add(Panel::new());
        m.ui.style_mut(panel).unwrap().size = Vec2::new(300., 200.);
        m.ui.visual_mut(panel).unwrap().resizable = ResizeEdges::BOTTOM | ResizeEdges::RIGHT;
        let screen = Rect::new(0., 0., 800., 600.);
        let mut input = InputState::default();
        input.push(InputEvent::moved(screen.center()));
        compositor.update(&input, screen, 0.);
        assert_eq!(compositor.pointer_owner(), None);
        let bounds = compositor.module(id).unwrap().ui.bounds(panel).unwrap();
        for (x, edges) in [
            (bounds.center().x, ResizeEdges::BOTTOM),
            (
                bounds.right() - 2.,
                ResizeEdges::BOTTOM | ResizeEdges::RIGHT,
            ),
        ] {
            input.end_frame();
            input.push(InputEvent::moved(Vec2::new(x, bounds.bottom() - 2.)));
            compositor.update(&input, screen, 0.);
            assert_eq!(compositor.pointer_owner(), Some(id));
            assert_eq!(
                compositor
                    .module(id)
                    .unwrap()
                    .ui
                    .visual(panel)
                    .unwrap()
                    .active_grip(),
                edges
            );
        }
    }

    #[test]
    fn text_key_scroll_route_to_focus_and_emit() {
        let seen = Rc::new(std::cell::RefCell::new(String::new()));
        let mut ui = Ui::new();
        let id = ui.add(Probe {
            seen_text: seen.clone(),
            focusable: true,
            ..Default::default()
        });
        ui.set_style(
            id,
            Style {
                size: Vec2::new(100.0, 20.0),
                ..Style::default()
            },
        );
        // focus it
        ui.update(&InputState::default(), Rect::new(0., 0., 800., 600.), 0.);
        let target = ui.bounds(id).unwrap().center();
        assert_eq!(ui.hit_test(target), Some(id));
        let mut down = InputState::default();
        down.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Down,
            target,
            horizon_input::MouseButton::Left,
        )));
        ui.update(&down, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
        let _ = ui.drain_actions().count();

        ui.route_event_for_test(&text_event("hi"));
        ui.route_event_for_test(&scroll_event(Vec2::new(0.0, -1.0)));
        ui.route_event_for_test(&key_event(Key::C, true, false));
        let actions: Vec<_> = ui.drain_actions().collect();
        assert!(seen.borrow().contains("hi"));
        assert!(seen.borrow().contains("scroll:-1"));
        assert!(actions.iter().any(|(_, a)| matches!(a, Action::Command(_))));
        assert_eq!(ui.clipboard_text(), Some("copied"));
    }

    #[derive(Default)]
    struct ScrollReceiver {
        offset: Vec2,
        consumes_middle: bool,
    }

    impl Widget for ScrollReceiver {
        fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
            available
        }

        fn paint(&self, _: &mut Paint<'_>) {}

        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            if self.consumes_middle
                && matches!(event.event, InputEvent::Pointer(p)
                if p.phase == Phase::Down && p.button == horizon_input::MouseButton::Middle)
            {
                ctx.consume();
            }
        }

        fn can_autoscroll_at(&self, _: Rect, _: Vec2) -> (bool, bool) {
            (false, true)
        }

        fn autoscroll_at(&mut self, _: Rect, _: Vec2, delta: Vec2) -> bool {
            self.offset += delta;
            true
        }
    }

    fn drive_middle(ui: &mut Ui, bounds: Rect, time: f64, dt: f32, phase: Phase, point: Vec2) {
        let mut input = InputState::default();
        input.push_at(
            time,
            InputEvent::Pointer(Pointer::mouse(
                phase,
                point,
                horizon_input::MouseButton::Middle,
            )),
        );
        ui.update(&input, bounds, dt);
    }

    #[test]
    fn middle_click_latches_and_escape_ends_the_ui_gesture() {
        let bounds = Rect::new(0.0, 0.0, 200.0, 200.0);
        let anchor = bounds.center();
        let mut ui = Ui::new();
        let id = ui.add(ScrollReceiver::default());
        ui.style_mut(id).unwrap().size = bounds.size();
        drive_middle(&mut ui, bounds, 1.0, 0.0, Phase::Down, anchor);
        drive_middle(&mut ui, bounds, 1.1, 0.1, Phase::Up, anchor);
        assert_eq!(ui.captured(), Some(id));
        assert_eq!(ui.cursor(), Cursor::ResizeVertical);
        assert!(ui.take_smooth_requested());

        drive_middle(
            &mut ui,
            bounds,
            1.2,
            1.0 / 240.0,
            Phase::Move,
            anchor + Vec2::new(10.0, 7.0),
        );
        assert_eq!(ui.get_mut::<ScrollReceiver>(id).unwrap().offset, Vec2::ZERO);
        drive_middle(
            &mut ui,
            bounds,
            1.3,
            1.0 / 240.0,
            Phase::Move,
            anchor + Vec2::new(200.0, 80.0),
        );
        let before = ui.get_mut::<ScrollReceiver>(id).unwrap().offset;
        assert_eq!(before.x, 0.0);
        let wanted = 72.0_f32.powf(1.80) * 0.10 / 240.0;
        assert!((before.y - wanted).abs() < 0.001);
        assert!(ui.take_smooth_requested());
        let mut escape = InputState::default();
        escape.push(InputEvent::key(Key::Escape, true));
        ui.update(&escape, bounds, 1.0 / 240.0);
        assert_eq!(ui.captured(), None);
        assert!(!ui.take_smooth_requested());
        assert_eq!(ui.get_mut::<ScrollReceiver>(id).unwrap().offset, before);
    }

    #[test]
    fn middle_hold_and_drag_release_without_latching() {
        for (duration, distance) in [(0.3, 0.0), (0.1, 40.0), (0.1, 6.0)] {
            let bounds = Rect::new(0.0, 0.0, 200.0, 200.0);
            let anchor = bounds.center();
            let mut ui = Ui::new();
            let id = ui.add(ScrollReceiver::default());
            ui.style_mut(id).unwrap().size = bounds.size();
            drive_middle(&mut ui, bounds, 1.0, 0.0, Phase::Down, anchor);
            drive_middle(
                &mut ui,
                bounds,
                1.05,
                1.0 / 120.0,
                Phase::Move,
                anchor + Vec2::Y * distance,
            );
            let before = ui.get_mut::<ScrollReceiver>(id).unwrap().offset;
            if distance > 8.0 {
                assert!(before.y > 0.0);
            }
            let _ = ui.take_smooth_requested();
            drive_middle(
                &mut ui,
                bounds,
                1.0 + duration,
                1.0 / 120.0,
                Phase::Up,
                anchor,
            );
            assert_eq!(ui.captured(), None);
            assert!(!ui.take_smooth_requested());
            assert_eq!(ui.get_mut::<ScrollReceiver>(id).unwrap().offset, before);
        }
    }

    #[derive(Default)]
    struct Swiped {
        by: f32,
    }

    impl Widget for Swiped {
        fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
            available
        }
        fn paint(&self, _: &mut Paint<'_>) {}
        fn accepts_scroll(&self) -> bool {
            true
        }
        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            if let InputEvent::Scroll(scroll) = &event.event {
                self.by += scroll.delta.y;
                ctx.consume();
            }
        }
    }

    #[test]
    fn a_swipe_and_its_glide_stay_with_what_they_began_over() {
        use horizon_input::{MouseButton, ScrollPhase as P, ScrollUnit};
        let mut ui = Ui::new();
        let (left, right) = (ui.add(Swiped::default()), ui.add(Swiped::default()));
        for (id, x) in [(left, 0.), (right, 200.)] {
            let style = ui.style_mut(id).unwrap();
            style.size = Vec2::new(200., 200.);
            style.position = Vec2::new(x, 0.);
        }
        let screen = Rect::new(0., 0., 400., 200.);
        ui.update(&InputState::default(), screen, 0.);
        let mut input = InputState::default();
        let mut send = |ui: &mut Ui, events: &[InputEvent]| {
            input.end_frame();
            for event in events {
                input.push(event.clone());
            }
            ui.update(&input, screen, 0.016);
            [left, right].map(|id| ui.get::<Swiped>(id).unwrap().by)
        };
        let swipe = |phase, y| InputEvent::Scroll(Scroll { delta: Vec2::new(0., y), unit: ScrollUnit::Pixels, phase });
        let at = |x| InputEvent::moved(Vec2::new(x, 100.));
        assert_eq!(send(&mut ui, &[at(100.), swipe(P::MayBegin, 0.), swipe(P::Touching, 8.)]), [8., 0.]);
        // The pointer comes over the other one, first with the fingers down and then with them up.
        assert_eq!(send(&mut ui, &[at(300.), swipe(P::Touching, 8.)]), [16., 0.]);
        assert_eq!(send(&mut ui, &[swipe(P::Released, 0.), swipe(P::Momentum, 4.)]), [20., 0.]);
        // A press stops it, wherever it is.
        let press = InputEvent::mouse(MouseButton::Left, true, Vec2::new(300., 100.));
        assert_eq!(send(&mut ui, &[press, swipe(P::Momentum, 4.)]), [20., 0.]);
        assert_eq!(send(&mut ui, &[swipe(P::Momentum, 4.), swipe(P::MomentumEnded, 0.)]), [20., 0.]);
        // The next one is for what lies under the pointer now.
        assert_eq!(send(&mut ui, &[swipe(P::Touching, 2.)]), [20., 2.]);
    }

    #[test]
    fn choosing_in_an_open_list_does_not_press_what_lies_under_it() {
        use crate::controls::Button;
        let mut ui = Ui::new();
        let list = ui.add(crate::lists::dropdown_strings(["Large", "Medium", "Small"]));
        let button = ui.add(Button::new("Forget"));
        ui.style_mut(list).unwrap().size = Vec2::new(200., 30.);
        ui.style_mut(button).unwrap().size = Vec2::new(200., 200.);
        ui.style_mut(button).unwrap().position.y = 120.;
        let screen = Rect::new(0., 0., 800., 600.);
        ui.update(&InputState::default(), screen, 0.);
        let click = |ui: &mut Ui, at: Vec2| {
            ui.route_event_for_test(&ptr_event(Phase::Down, at));
            ui.update(&InputState::default(), screen, 0.);
            ui.route_event_for_test(&ptr_event(Phase::Up, at));
            ui.drain_actions().collect::<Vec<_>>()
        };
        let on_list = ui.bounds(list).unwrap().center();
        click(&mut ui, on_list);
        // Without the shadow around it, and with the edge around its entries.
        let popup = |ui: &Ui| ui.node(list).and_then(|node| node.widget.overlay_hit_bounds(node.bounds, ui.viewport));
        let place = popup(&ui).expect("the list is open");
        let entry = Vec2::new(place.center().x, place.bottom() - crate::look::space::GAP);
        assert!(ui.bounds(button).unwrap().contains(entry), "the button isn't under the entry");
        let said = click(&mut ui, entry);
        assert!(ui.overlay_rect(list).is_none(), "the list is still open");
        assert!(said.iter().any(|(id, what)| *id == list && matches!(what, Action::Selected(2))), "{said:?}");
        assert!(said.iter().all(|(id, _)| *id != button), "the button under the entry was pressed: {said:?}");
        // The next click is the button's again.
        let said = click(&mut ui, entry);
        assert!(said.iter().any(|(id, what)| *id == button && matches!(what, Action::Pressed)), "{said:?}");
        // A press beside the open list only puts it away, it chooses nothing and presses nothing.
        click(&mut ui, on_list);
        let beside = Vec2::new(place.center().x, place.bottom() + 40.);
        assert!(popup(&ui).is_some() && ui.bounds(button).unwrap().contains(beside));
        let said = click(&mut ui, beside);
        assert!(popup(&ui).is_none(), "the list is still open");
        assert!(!said.iter().any(|(_, what)| matches!(what, Action::Pressed | Action::Selected(_))), "{said:?}");
        // It doesn't stay open either when the keyboard goes elsewhere without a press.
        click(&mut ui, on_list);
        assert!(popup(&ui).is_some());
        ui.set_focus(Some(button));
        assert!(popup(&ui).is_none(), "the list is still open");
    }

    #[test]
    fn a_ui_says_which_presses_did_something_in_it() {
        use crate::controls::{Button, TextBox};
        let mut ui = Ui::new();
        let ids = [ui.add(Button::new("Play")), ui.add(Button::new("Forget"))];
        let name = ui.add(TextBox::new("name"));
        for (at, id) in ids.into_iter().chain([name]).enumerate() {
            let style = ui.style_mut(id).unwrap();
            style.size = Vec2::new(200., 30.);
            style.position.y = at as f32 * 60. - 60.;
        }
        let screen = Rect::new(0., 0., 800., 600.);
        ui.update(&InputState::default(), screen, 0.);
        let press = |ui: &mut Ui, key| {
            let mut input = InputState::default();
            input.push(InputEvent::key(key, true));
            input.push(InputEvent::key(key, false));
            ui.update(&input, screen, 0.);
            ui.used_keys().to_vec()
        };
        assert!(press(&mut ui, Key::Space).is_empty(), "nothing has the keyboard");
        assert_eq!(press(&mut ui, Key::Down), [Key::Down]);
        assert_eq!(press(&mut ui, Key::Space), [Key::Space]);
        assert!(press(&mut ui, Key::W).is_empty());
        ui.set_keyboard_focus(Some(name));
        assert_eq!(press(&mut ui, Key::W), [Key::W], "it is typed");
        let mut click = |at| {
            let mut input = InputState::default();
            input.push(InputEvent::mouse(horizon_input::MouseButton::Left, true, at));
            input.push(InputEvent::mouse(horizon_input::MouseButton::Left, false, at));
            ui.update(&input, screen, 0.);
            ui.used_buttons().to_vec()
        };
        assert_eq!(click(Vec2::new(400., 240.)), [horizon_input::MouseButton::Left]);
        assert!(click(Vec2::new(10., 10.)).is_empty());
    }

    /// Two buttons and a text box, one under the other.
    fn hud() -> (Ui, [WidgetId; 3]) {
        use crate::controls::{Button, TextBox};
        let mut ui = Ui::new();
        let ids = [ui.add(Button::new("Map")), ui.add(Button::new("Leave")), ui.add(TextBox::new("say"))];
        for (at, id) in ids.into_iter().enumerate() {
            let style = ui.style_mut(id).unwrap();
            style.size = Vec2::new(200., 30.);
            style.position.y = at as f32 * 60. - 60.;
        }
        ui.set_keys(Keys::OverAGame);
        update(&mut ui, &[]);
        (ui, ids)
    }

    #[test]
    fn the_arrows_stay_in_an_open_list_and_pass_a_closed_one_by() {
        use crate::choices::Dropdown;
        use crate::controls::Button;
        let mut ui = Ui::new();
        let list = Dropdown::new(vec!["low".to_owned(), "high".to_owned()]);
        let ids = [ui.add(Button::new("Map")), ui.add(list), ui.add(Button::new("Leave"))];
        for (at, id) in ids.into_iter().enumerate() {
            let style = ui.style_mut(id).unwrap();
            style.size = Vec2::new(200., 30.);
            style.position.y = at as f32 * 60. - 60.;
        }
        let [map, list, leave] = ids;
        let state = |ui: &Ui| {
            let of = ui.get::<Dropdown<String>>(list).unwrap();
            (of.is_open(), of.highlighted(), of.selected())
        };
        ui.set_keys(Keys::Menu);
        update(&mut ui, &[]);
        for wanted in [list, leave] {
            update(&mut ui, &tap(Key::Down));
            assert_eq!((ui.focused(), state(&ui).0), (Some(wanted), false));
        }
        update(&mut ui, &tap(Key::Up));
        update(&mut ui, &tap(Key::Enter));
        assert!(state(&ui).0);
        for _ in 0..4 {
            update(&mut ui, &tap(Key::Down));
        }
        update(&mut ui, &tap(Key::Right));
        assert_eq!((ui.focused(), state(&ui)), (Some(list), (true, Some(1), None)));
        update(&mut ui, &tap(Key::Escape));
        assert!(!state(&ui).0 && !ui.escape_unused());
        update(&mut ui, &tap(Key::Enter));
        update(&mut ui, &tap(Key::Down));
        update(&mut ui, &tap(Key::Enter));
        assert_eq!((state(&ui).0, state(&ui).2), (false, Some(1)));
        update(&mut ui, &tap(Key::Up));
        assert_eq!(ui.focused(), Some(map));

        // Where nothing but the UI has the keys, an arrow opens the list as it always did.
        ui.set_keys(Keys::All);
        ui.set_focus(Some(list));
        update(&mut ui, &tap(Key::Down));
        assert!(state(&ui).0);
    }

    /// Says what was pressed in this update.
    fn update(ui: &mut Ui, events: &[InputEvent]) -> Vec<WidgetId> {
        let mut input = InputState::default();
        events.iter().for_each(|event| input.push(event.clone()));
        ui.update(&input, Rect::new(0., 0., 800., 600.), 0.);
        ui.drain_actions().filter(|(_, action)| matches!(action, Action::Pressed)).map(|(id, _)| id).collect()
    }

    fn tap(key: Key) -> [InputEvent; 2] {
        [InputEvent::key(key, true), InputEvent::key(key, false)]
    }

    fn click(at: Vec2) -> [InputEvent; 2] {
        [true, false].map(|down| InputEvent::mouse(horizon_input::MouseButton::Left, down, at))
    }

    #[test]
    fn over_a_running_game_the_arrows_choose_nothing_until_something_is_chosen() {
        let (mut ui, [map, leave, _]) = hud();
        for key in [Key::Down, Key::Up, Key::Left, Key::Right, Key::Space, Key::Enter] {
            assert!(update(&mut ui, &tap(key)).is_empty());
            assert_eq!((ui.focused(), ui.used_keys()), (None, &[][..]), "{key:?} is for the game");
        }
        update(&mut ui, &tap(Key::Tab));
        assert_eq!((ui.focused(), ui.used_keys()), (Some(map), &[Key::Tab][..]));
        update(&mut ui, &tap(Key::Down));
        assert_eq!((ui.focused(), ui.used_keys()), (Some(leave), &[Key::Down][..]));
        assert_eq!(update(&mut ui, &tap(Key::Space)), [leave]);
        // And back to the game.
        update(&mut ui, &tap(Key::Escape));
        assert_eq!((ui.focused(), ui.used_keys(), ui.escape_unused()), (None, &[Key::Escape][..], false));
        update(&mut ui, &tap(Key::Down));
        assert_eq!((ui.focused(), ui.used_keys()), (None, &[][..]));
        update(&mut ui, &tap(Key::Escape));
        assert!(ui.escape_unused());
    }

    #[test]
    fn a_menu_over_a_game_that_stands_still_has_the_arrows_from_the_start() {
        let (mut ui, [map, leave, _]) = hud();
        ui.set_keys(Keys::All);
        update(&mut ui, &tap(Key::Down));
        assert_eq!((ui.focused(), ui.used_keys()), (Some(map), &[Key::Down][..]));
        assert_eq!(update(&mut ui, &tap(Key::Space)), [map]);
        assert_eq!(update(&mut ui, &click(Vec2::new(400., 300.))), [leave]);
        assert_eq!(ui.focused(), Some(leave));
        // The game goes on, and what the mouse had chosen isn't chosen any more.
        ui.set_keys(Keys::OverAGame);
        assert!(update(&mut ui, &tap(Key::Space)).is_empty());
        assert_eq!((ui.focused(), ui.used_keys()), (None, &[][..]));
    }

    #[test]
    fn a_menu_has_its_first_entry_chosen_and_the_keys_and_the_gamepad() {
        use horizon_input::GamepadSnapshot;
        let (mut ui, [map, leave, _]) = hud();
        // The Enter that opened it isn't for it.
        ui.set_keys(Keys::Menu);
        let enter = [InputEvent::key(Key::Enter, true), InputEvent::Key { key: Key::Enter, down: true, repeat: true }];
        assert!(update(&mut ui, &enter).is_empty());
        assert_eq!((ui.focused(), ui.focus_visible()), (Some(map), true));
        assert!(update(&mut ui, &enter[1..]).is_empty());
        assert!(update(&mut ui, &[InputEvent::key(Key::Enter, false)]).is_empty());
        assert_eq!(update(&mut ui, &tap(Key::Enter)), [map]);
        update(&mut ui, &tap(Key::Down));
        assert_eq!(update(&mut ui, &tap(Key::Space)), [leave]);
        // Escape and a press beside its entries let go of nothing.
        update(&mut ui, &tap(Key::Escape));
        assert!(ui.escape_unused());
        update(&mut ui, &click(Vec2::new(10., 10.)));
        assert_eq!(ui.focused(), Some(leave));
        // The arrows go on from where the mouse was.
        assert_eq!(update(&mut ui, &click(Vec2::new(400., 240.))), [map]);
        update(&mut ui, &tap(Key::Down));
        assert_eq!(ui.focused(), Some(leave));

        let mut input = InputState::default();
        input.push(InputEvent::GamepadConnected { id: 1, name: "pad".into() });
        let mut hold = |ui: &mut Ui, held: &[GamepadInput], dt| {
            input.push(InputEvent::GamepadState { id: 1, state: GamepadSnapshot::holding(held) });
            ui.update(&input, Rect::new(0., 0., 800., 600.), dt);
            input.end_frame();
            let pressed = ui.drain_actions().filter(|(_, action)| matches!(action, Action::Pressed)).count();
            (ui.focused(), pressed)
        };
        assert_eq!(hold(&mut ui, &[GamepadInput::DPadUp], 0.1), (Some(map), 0));
        assert_eq!(hold(&mut ui, &[GamepadInput::A], 0.1), (Some(map), 1));
        assert_eq!(hold(&mut ui, &[GamepadInput::A], 0.1), (Some(map), 0), "once for a press");
        assert_eq!(hold(&mut ui, &[GamepadInput::LeftStickDown], 0.1), (Some(leave), 0));
        ui.set_focus(Some(map));
        assert_eq!(hold(&mut ui, &[GamepadInput::LeftStickDown], 0.1).0, Some(map));
        assert_eq!(hold(&mut ui, &[GamepadInput::LeftStickDown], 0.4).0, Some(leave), "it is held");
        // While another menu lies over it nothing gets here, and then it goes on where it was.
        ui.set_keys(Keys::None);
        assert_eq!(hold(&mut ui, &[GamepadInput::A], 0.1), (Some(leave), 0));
        assert!(update(&mut ui, &tap(Key::Enter)).is_empty());
        update(&mut ui, &tap(Key::Up));
        assert_eq!((ui.focused(), ui.used_keys()), (Some(leave), &[][..]));
        ui.set_keys(Keys::Menu);
        assert_eq!(hold(&mut ui, &[GamepadInput::A], 0.1), (Some(leave), 0), "it was down before");
        hold(&mut ui, &[], 0.1);
        assert_eq!(hold(&mut ui, &[GamepadInput::A], 0.1), (Some(leave), 1));
    }

    #[test]
    fn a_click_on_a_button_over_a_game_leaves_it_unchosen() {
        let (mut ui, [map, _, say]) = hud();
        let at = Vec2::new(400., 240.);
        assert_eq!(update(&mut ui, &click(at)), [map]);
        assert_eq!(ui.used_buttons(), [horizon_input::MouseButton::Left]);
        for key in [Key::Space, Key::Enter, Key::Down] {
            assert!(update(&mut ui, &tap(key)).is_empty(), "{key:?} presses nothing");
            assert_eq!((ui.focused(), ui.used_keys()), (None, &[][..]));
        }
        // Also while the mouse is still down, and after something was chosen with Tab.
        update(&mut ui, &tap(Key::Tab));
        update(&mut ui, &click(at)[..1]);
        assert!(update(&mut ui, &tap(Key::Space)).is_empty());
        assert_eq!(update(&mut ui, &click(at)[1..]), [map]);
        assert!(update(&mut ui, &tap(Key::Space)).is_empty());
        // A box to type in is for typing.
        update(&mut ui, &click(Vec2::new(400., 360.)));
        assert_eq!(ui.focused(), Some(say));
        update(&mut ui, &tap(Key::Space));
        assert_eq!(ui.used_keys(), [Key::Space]);
    }

    #[test]
    fn a_modal_that_goes_away_while_the_button_is_down_keeps_the_release() {
        use crate::controls::Button;
        let mut ui = Ui::new();
        let below = ui.add(Button::new("Leave"));
        let modal = ui.add(Probe::default());
        for id in [below, modal] {
            ui.style_mut(id).unwrap().size = Vec2::new(200., 60.);
        }
        ui.set_modal(modal, true);
        let screen = Rect::new(0., 0., 800., 600.);
        ui.update(&InputState::default(), screen, 0.);
        let at = ui.bounds(below).unwrap().center();
        assert_eq!(ui.hit_test(at), Some(modal));
        ui.route_event_for_test(&ptr_event(Phase::Down, at));
        ui.remove(modal);
        ui.update(&InputState::default(), screen, 0.);
        assert_eq!(ui.hit_test(at), Some(below));
        ui.route_event_for_test(&ptr_event(Phase::Up, at));
        assert!(ui.drain_actions().all(|(id, _)| id != below));
    }

    #[test]
    fn middle_press_consumed_by_a_widget_does_not_start_autoscroll() {
        let bounds = Rect::new(0.0, 0.0, 200.0, 200.0);
        let mut ui = Ui::new();
        let id = ui.add(ScrollReceiver {
            consumes_middle: true,
            ..ScrollReceiver::default()
        });
        ui.style_mut(id).unwrap().size = bounds.size();
        drive_middle(&mut ui, bounds, 1.0, 0.0, Phase::Down, bounds.center());
        assert_eq!(ui.captured(), None);
        assert!(!ui.take_smooth_requested());
    }

    #[test]
    fn autoscroll_at_200_pixels_moves_about_1285_pixels_in_one_second() {
        let usual = autoscrolled(1.0);
        assert!((1100.0..=1500.0).contains(&usual), "{usual}");
        let half = autoscrolled(0.5);
        assert!((half * 2.0 - usual).abs() < 1.0, "{half} is half of {usual}");
    }

    /// How far the middle button scrolls in a second at this speed, 200 pixels away from where it was pressed.
    fn autoscrolled(speed: f32) -> f32 {
        let bounds = Rect::new(0.0, 0.0, 600.0, 600.0);
        let anchor = bounds.center();
        let mut ui = Ui::new();
        ui.set_autoscroll_speed(speed);
        let id = ui.add(ScrollReceiver::default());
        ui.style_mut(id).unwrap().size = bounds.size();
        drive_middle(&mut ui, bounds, 1.0, 0.0, Phase::Down, anchor);
        drive_middle(&mut ui, bounds, 1.05, 0.0, Phase::Up, anchor);
        drive_middle(
            &mut ui,
            bounds,
            1.06,
            0.0,
            Phase::Move,
            anchor + Vec2::Y * 200.0,
        );
        for _ in 0..240 {
            let mut input = InputState::default();
            input.mouse = anchor + Vec2::Y * 200.0;
            ui.update(&input, bounds, 1.0 / 240.0);
        }
        ui.get_mut::<ScrollReceiver>(id).unwrap().offset.y
    }

    #[derive(Default)]
    struct ScrollEventOnly {
        scrolled_px: Vec2,
    }

    impl Widget for ScrollEventOnly {
        fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
            available
        }
        fn accepts_scroll(&self) -> bool {
            true
        }
        fn paint(&self, _: &mut Paint<'_>) {}
        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            if let InputEvent::Scroll(s) = &event.event
                && s.unit == horizon_input::ScrollUnit::Pixels
            {
                self.scrolled_px += s.delta;
                ctx.consume();
            }
        }
    }

    #[test]
    fn middle_click_autoscroll_scrolls_custom_widget_via_scroll_event() {
        let bounds = Rect::new(0.0, 0.0, 600.0, 600.0);
        let anchor = bounds.center();
        let mut ui = Ui::new();
        let id = ui.add(ScrollEventOnly::default());
        ui.style_mut(id).unwrap().size = bounds.size();
        drive_middle(&mut ui, bounds, 1.0, 0.0, Phase::Down, anchor);
        drive_middle(&mut ui, bounds, 1.05, 0.0, Phase::Up, anchor);
        drive_middle(
            &mut ui,
            bounds,
            1.06,
            0.0,
            Phase::Move,
            anchor + Vec2::Y * 120.0,
        );
        for _ in 0..30 {
            let mut input = InputState::default();
            input.mouse = anchor + Vec2::Y * 120.0;
            ui.update(&input, bounds, 1.0 / 60.0);
        }
        let scrolled = ui.get_mut::<ScrollEventOnly>(id).unwrap().scrolled_px;
        assert!(
            scrolled.y < -50.0,
            "expected downward pixel scroll event from middle-click autoscroll, got {scrolled:?}"
        );
    }

    struct HoverAndMenu {
        consume_right: bool,
    }

    impl Widget for HoverAndMenu {
        fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
            available
        }

        fn paint(&self, _: &mut Paint<'_>) {}

        fn focusable(&self) -> bool {
            true
        }

        fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
            Some(
                if point.x < bounds.center().x {
                    "Left"
                } else {
                    "Right"
                }
                .into(),
            )
        }

        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            if self.consume_right
                && matches!(&event.event, InputEvent::Pointer(p)
                if p.phase == Phase::Down && p.button == horizon_input::MouseButton::Right)
            {
                ctx.consume();
            }
        }

        fn context_menu_at(&self, _: Rect, _: Vec2) -> Vec<crate::ContextMenuEntry> {
            use crate::ContextMenuEntry;
            vec![
                ContextMenuEntry::new("disabled", "Disabled").with_enabled(false),
                ContextMenuEntry::new("used", "Handled"),
                ContextMenuEntry::new("delete", "Delete")
                    .with_danger(true)
                    .with_separator_before(true)
                    .with_icon("trash"),
            ]
        }

        fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
            if id == "used" {
                ctx.emit(Action::Changed);
                true
            } else {
                false
            }
        }
    }

    fn fill_widget(ui: &mut Ui, widget: impl Widget, bounds: Rect) -> WidgetId {
        let id = ui.add(widget);
        ui.style_mut(id).unwrap().size = bounds.size();
        ui.update(&InputState::default(), bounds, 0.0);
        id
    }

    #[test]
    fn a_long_tip_wraps_and_its_box_holds_all_of_it() {
        let bounds = Rect::new(0.0, 0.0, 700.0, 400.0);
        let mut ui = Ui::new();
        let id = fill_widget(&mut ui, HoverAndMenu { consume_right: false }, bounds);
        let help = "What the block looks like. The other fields that a shape has no use for do nothing.\nshape: box";
        for (text, lines) in [("Left", 1), (help, 3)] {
            ui.tip = StandaloneTip {
                id: Some(id),
                text: text.into(),
                anchor: Vec2::new(690.0, 390.0),
                shown: 1.0,
                ..StandaloneTip::default()
            };
            let (sheet, area) = ui.standalone_tip_box();
            assert_eq!(sheet.lines(), lines);
            assert!(area.width <= 345.0 && area.size() == sheet.size);
            assert!(bounds.contains(area.min()) && bounds.contains(area.max()), "{area:?} is inside the window");
        }
    }

    /// Keeps a tree of its own inside, as the workbench of an editor does.
    struct Nested {
        ui: Ui,
        input: InputState,
        within: Rc<Cell<bool>>,
    }

    impl Widget for Nested {
        fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
            available
        }
        fn paint(&self, _: &mut Paint<'_>) {}
        fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
            self.input.push_at(event.time, event.event.clone());
            self.input.mouse = event.mouse;
            self.ui.update(&self.input, ctx.bounds, 0.0);
            self.input.end_frame();
            self.within.set(self.ui.hovered().is_some());
        }
    }

    #[test]
    fn nothing_stays_hovered_when_the_pointer_leaves_the_window() {
        let bounds = Rect::new(0.0, 0.0, 200.0, 100.0);
        let within = Rc::new(Cell::new(false));
        let mut inner = Ui::new();
        fill_widget(&mut inner, HoverAndMenu { consume_right: false }, bounds);
        let mut ui = Ui::new();
        let id = fill_widget(&mut ui, Nested { ui: inner, input: InputState::default(), within: Rc::clone(&within) }, bounds);
        let at = Vec2::new(30.0, 30.0);
        let mut input = InputState::default();
        input.push(InputEvent::moved(at));
        ui.update(&input, bounds, 0.01);
        assert_eq!((ui.hovered(), within.get()), (Some(id), true));

        input.end_frame();
        input.pointer_left();
        ui.update(&input, bounds, 0.01);
        assert_eq!((ui.hovered(), within.get()), (None, false));
        assert_eq!(input.mouse, at, "a game still knows where the pointer was");
        ui.update(&input, bounds, 0.01);
        assert_eq!(ui.hovered(), None);

        input.push(InputEvent::moved(at));
        ui.update(&input, bounds, 0.01);
        assert_eq!((ui.hovered(), within.get()), (Some(id), true));

        // The last move and the way out can come in one frame.
        input.end_frame();
        input.push(InputEvent::moved(at + Vec2::ONE));
        input.pointer_left();
        ui.update(&input, bounds, 0.01);
        assert_eq!((ui.hovered(), within.get()), (None, false));
    }

    /// They were made for a screen at 100 % and stretched, so at 200 % they were coarse beside sharp text.
    #[test]
    fn the_letters_of_a_tooltip_are_as_sharp_as_other_text_on_a_dense_screen() {
        let bounds = Rect::new(0.0, 0.0, 400.0, 200.0);
        let text = "models/burpee.glb";
        for scale in [1.0, 1.5, 2.0] {
            let mut ui = Ui::new();
            let id = fill_widget(&mut ui, HoverAndMenu { consume_right: false }, bounds);
            ui.tip = StandaloneTip {
                id: Some(id),
                text: text.into(),
                anchor: Vec2::new(30.0, 30.0),
                shown: 1.0,
                ..StandaloneTip::default()
            };
            let quads = |canvas: &Canvas| canvas.quad_geometry().map(|(_, quad)| quad).collect::<Vec<_>>();
            let mut canvas = Canvas::new();
            ui.draw(&mut canvas, scale);
            let mut plain = Canvas::new();
            plain.set_pixel_scale(scale);
            plain.text(&ui.font, text, ui.standalone_tip_box().1.min() + crate::tip::PADDING, crate::look::text::SIDE, Color::WHITE);
            let (drawn, letters) = (quads(&canvas), quads(&plain));
            assert!(letters.len() >= text.len());
            assert!(drawn.windows(letters.len()).any(|part| part == letters), "at {scale}\n{letters:?}\n{drawn:?}");
        }
    }

    #[test]
    fn coordinate_tooltips_follow_subregions_and_dismiss_on_input_or_hide() {
        use horizon_input::MouseButton;
        let bounds = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut ui = Ui::new();
        let id = fill_widget(
            &mut ui,
            HoverAndMenu {
                consume_right: false,
            },
            bounds,
        );
        let left = Vec2::new(30.0, 30.0);
        let right = Vec2::new(120.0, 30.0);
        let mut input = InputState::default();
        input.push(InputEvent::moved(left));
        ui.update(&input, bounds, 0.60);
        assert_eq!(ui.tip.text, "Left");
        assert!(ui.tip.shown > 0.0);
        input.end_frame();
        input.push(InputEvent::moved(right));
        ui.update(&input, bounds, 0.01);
        assert_eq!(ui.hovered(), Some(id));
        assert_eq!(ui.tip.text, "Right");
        assert!(ui.tip.shown > 0.0, "the next one comes at once");
        input.end_frame();

        input.push(InputEvent::Pointer(Pointer::mouse(
            Phase::Down,
            right,
            MouseButton::Middle,
        )));
        ui.update(&input, bounds, 0.01);
        assert_eq!(ui.tip.shown, 0.0);
        input.end_frame();
        ui.update(&input, bounds, 0.60);
        assert_eq!(ui.tip.shown, 0.0);

        for dismiss in [
            InputEvent::Scroll(Scroll::lines(Vec2::Y)),
            InputEvent::key(Key::B, true),
            InputEvent::Focus(false),
        ] {
            input.push(InputEvent::moved(left));
            ui.update(&input, bounds, 0.60);
            assert!(ui.tip.shown > 0.0);
            input.end_frame();
            input.push(dismiss);
            ui.update(&input, bounds, 0.01);
            assert_eq!(ui.tip.shown, 0.0);
            input.end_frame();
            input.push(InputEvent::moved(right));
            ui.update(&input, bounds, 0.01);
            input.end_frame();
        }
        input.push(InputEvent::moved(left));
        ui.update(&input, bounds, 0.60);
        assert!(ui.tip.shown > 0.0);
        ui.set_visible(id, false);
        assert_eq!(ui.tip.shown, 0.0);
    }

    /// Somebody who has no pointer on an icon asks with the keyboard what it is.
    #[test]
    fn the_tip_of_what_has_the_keyboard_stays_until_the_next_key() {
        use crate::controls::{Tool, Toolbar};
        let bounds = Rect::new(0.0, 0.0, 400.0, 200.0);
        let mut ui = Ui::new();
        assert!(!ui.show_tip_of_focus(), "nothing has the keyboard");
        let search = Tool::new("search", "").with_tip("Search in Files (Ctrl+Shift+F)");
        let back = Tool::new("back", "Step Back").with_keys("Alt+F10").off_because("It keeps no past");
        let id = fill_widget(&mut ui, Toolbar::new(vec![search, back]), bounds);
        ui.set_keyboard_focus(Some(id));
        let mut input = InputState::default();
        ui.update(&input, bounds, 0.01);
        assert!(ui.show_tip_of_focus());
        // The keys that asked for it come in the same frame.
        input.push(InputEvent::key(Key::I, true));
        ui.update(&input, bounds, 0.2);
        assert_eq!(ui.tip_shown(), Some("Search in Files (Ctrl+Shift+F)"));
        input.end_frame();
        ui.update(&input, bounds, 5.0);
        assert!(ui.tip_shown().is_some());
        input.push(InputEvent::key(Key::B, true));
        ui.update(&input, bounds, 0.01);
        assert_eq!(ui.tip_shown(), None);

        let tree = ui.access_tree();
        let button = |name: &str| tree.iter().find_map(|node| node.find(crate::accessibility::Role::Button, name)).expect(name);
        assert_eq!(button("Search in Files").keys, "Ctrl+Shift+F");
        let back = button("Step Back");
        assert!(back.is_disabled);
        assert_eq!(back.tip(), "Step Back (Alt+F10)\nIt keeps no past");
    }

    fn menu_pointer(ui: &mut Ui, phase: Phase, button: horizon_input::MouseButton, point: Vec2) {
        ui.route_event_for_test(&Event {
            time: 1.0,
            event: InputEvent::Pointer(Pointer::mouse(phase, point, button)),
            modifiers: Default::default(),
            mouse: point,
        });
    }

    #[test]
    fn a_context_menu_has_the_font_of_menus_over_code() {
        let drawn = |font: Font, menus: Option<Font>| {
            let mut ui = Ui::new();
            ui.font = font;
            ui.set_menu_font(menus);
            fill_widget(&mut ui, HoverAndMenu { consume_right: false }, Rect::new(0.0, 0.0, 900.0, 600.0));
            menu_pointer(&mut ui, Phase::Down, horizon_input::MouseButton::Right, Vec2::new(40.0, 40.0));
            let mut canvas = horizon_graphics::Canvas::new();
            ui.draw(&mut canvas, 1.0);
            canvas
        };
        let (code, all) = (Font::mono(), Font::ui());
        let menu = drawn(code.clone(), Some(all.clone()));
        assert!(menu.draws_the_same(&drawn(all, None)), "nothing but the menu has a text here");
        assert!(!menu.draws_the_same(&drawn(code, None)));
    }

    #[test]
    fn context_menu_clamps_and_routes_enabled_pointer_and_keyboard_actions() {
        use horizon_input::MouseButton;
        let mut ui = Ui::new();
        let view = Rect::new(0.0, 0.0, 220.0, 130.0);
        let id = fill_widget(
            &mut ui,
            HoverAndMenu {
                consume_right: false,
            },
            view,
        );
        let corner = Vec2::new(217.0, 128.0);
        menu_pointer(&mut ui, Phase::Down, MouseButton::Right, corner);
        let popup = ui.context_menu.as_ref().unwrap();
        assert_eq!(popup.owner, id);
        let card = popup.menu.bounds(view).unwrap();
        assert_eq!(card.intersection(view), Some(card));
        menu_pointer(&mut ui, Phase::Up, MouseButton::Right, corner);
        let first = Vec2::new(card.x + 20.0, card.y + 20.0);
        menu_pointer(&mut ui, Phase::Down, MouseButton::Left, first);
        menu_pointer(&mut ui, Phase::Up, MouseButton::Left, first);
        assert!(ui.context_menu.is_some());
        assert!(ui.take_context_menu_actions().is_empty());
        let second = first + Vec2::Y * 28.0;
        menu_pointer(&mut ui, Phase::Down, MouseButton::Left, second);
        menu_pointer(&mut ui, Phase::Up, MouseButton::Left, second);
        assert_eq!(
            ui.drain_actions().collect::<Vec<_>>(),
            vec![(id, Action::Changed)]
        );
        assert!(ui.context_menu.is_none());

        ui.route_event_for_test(&Event {
            time: 2.0,
            event: InputEvent::key(Key::F10, true),
            modifiers: horizon_input::Modifiers {
                shift: true,
                ..Default::default()
            },
            mouse: corner,
        });
        // The first row is off, so the keyboard begins at the second one.
        ui.route_event_for_test(&key_event(Key::Down, true, false));
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        assert_eq!(
            ui.take_context_menu_actions(),
            vec![(id, "delete".to_owned())]
        );

        ui.route_event_for_test(&key_event(Key::Menu, true, false));
        menu_pointer(&mut ui, Phase::Down, MouseButton::Left, Vec2::new(2.0, 2.0));
        assert!(ui.context_menu.is_none());
        menu_pointer(&mut ui, Phase::Up, MouseButton::Left, Vec2::new(2.0, 2.0));
        ui.get_mut::<HoverAndMenu>(id).unwrap().consume_right = true;
        menu_pointer(&mut ui, Phase::Down, MouseButton::Right, corner);
        assert!(ui.context_menu.is_none());
    }

    #[test]
    fn textbox_context_menu_cuts_copies_pastes_and_respects_read_only() {
        use crate::controls::TextBox;
        use horizon_input::MouseButton;
        let mut ui = Ui::new();
        let view = Rect::new(0.0, 0.0, 420.0, 180.0);
        let mut text = TextBox::new("alpha beta");
        text.select(0, 5);
        let id = fill_widget(&mut ui, text, view);
        let point = ui.bounds(id).unwrap().center();
        menu_pointer(&mut ui, Phase::Down, MouseButton::Right, point);
        let entries = ui.context_menu.as_ref().unwrap().menu.entries();
        assert_eq!(entries.labels(), ["Cut", "Copy", "Paste", "Select All"]);
        let rows: Vec<_> = entries.model().items.iter().filter(|item| item.is_row()).collect();
        assert!(rows.iter().all(|row| row.enabled));
        assert_eq!(rows[1].shortcut, if cfg!(target_os = "macos") { "Cmd+C" } else { "Ctrl+C" });
        menu_pointer(&mut ui, Phase::Up, MouseButton::Right, point);
        ui.route_event_for_test(&key_event(Key::Down, true, false));
        ui.route_event_for_test(&key_event(Key::Down, true, false));
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        assert_eq!(ui.take_clipboard().as_deref(), Some("alpha"));
        assert_eq!(ui.get_mut::<TextBox>(id).unwrap().text(), "alpha beta");
        assert!(ui.take_context_menu_actions().is_empty());

        ui.route_event_for_test(&key_event(Key::Menu, true, false));
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        assert_eq!(ui.take_clipboard().as_deref(), Some("alpha"));
        assert_eq!(ui.get_mut::<TextBox>(id).unwrap().text(), " beta");
        ui.get_mut::<TextBox>(id).unwrap().set_read_only(true);
        ui.route_event_for_test(&key_event(Key::Menu, true, false));
        let entries = ui.context_menu.as_ref().unwrap().menu.entries();
        let rows = entries.model().items.iter().filter(|item| item.is_row());
        assert_eq!(rows.map(|row| row.enabled).collect::<Vec<_>>(), [false, false, false, true]);
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        ui.route_event_for_test(&key_event(Key::Menu, true, false));
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        assert_eq!(ui.take_clipboard().as_deref(), Some(" beta"));

        ui.get_mut::<TextBox>(id).unwrap().set_read_only(false);
        crate::platform::clipboard::TEST_TEXT
            .with(|slot| slot.replace(Some("pasted\nignored".into())));
        ui.route_event_for_test(&key_event(Key::Menu, true, false));
        ui.route_event_for_test(&key_event(Key::Down, true, false));
        ui.route_event_for_test(&key_event(Key::Down, true, false));
        ui.route_event_for_test(&key_event(Key::Enter, true, false));
        assert_eq!(ui.get_mut::<TextBox>(id).unwrap().text(), "pasted");
    }

    #[test]
    fn a_widget_is_told_where_the_pointer_is_and_not_how_far_the_mouse_went() {
        #[derive(Default)]
        struct Places(Vec<Vec2>);
        impl Widget for Places {
            fn event(&mut self, _: &mut EventCtx, event: &Event) {
                match &event.event {
                    InputEvent::MouseMotion(at) => self.0.push(*at),
                    InputEvent::Pointer(p) => self.0.push(p.position),
                    _ => {}
                }
            }
            fn measure(&self, _: &Font, available: Vec2) -> Vec2 {
                available
            }
            fn paint(&self, _: &mut Paint<'_>) {}
        }
        let mut ui = Ui::new();
        let id = ui.add(Places::default());
        let mut input = InputState::default();
        let area = Rect::new(0.0, 0.0, 400.0, 300.0);
        let (from, to) = (Vec2::new(200.0, 150.0), Vec2::new(196.0, 143.0));
        input.push_at(0.0, InputEvent::moved(from));
        input.push_at(0.0, InputEvent::MouseMotion(to - from));
        input.push_at(0.0, InputEvent::moved(to));
        ui.update(&input, area, 0.016);
        // Each move is told as both kinds of event, and with the place where the pointer is after it.
        assert_eq!(ui.get::<Places>(id).unwrap().0, [from, from, to, to]);
    }

    impl Ui {
        /// Test helper to route a single event through the normal path.
        pub fn route_event_for_test(&mut self, event: &Event) {
            let mut out = FrameOutput::default();
            self.route_event(event, &mut out);
            self.apply_frame_output(out);
            self.sanitize_state();
        }
    }
}

/// How far from the pointer a tip sits.
const TIP_OFFSET: Vec2 = Vec2::new(14.0, 22.0);

/// The part of a control that the keyboard is on: the row of a list, the button of a bar.
fn with_the_keyboard(node: &AccessNode) -> &AccessNode {
    let inside = |node: &AccessNode| node.is_focused || node.children.iter().any(|child| child.is_focused);
    let next = node.children.iter().find(|child| inside(child)).or_else(|| node.children.iter().find(|child| child.is_selected));
    next.map_or(node, with_the_keyboard)
}

/// What a standalone tree keeps for its hover help.
#[derive(Default)]
struct StandaloneTip {
    id: Option<WidgetId>,
    text: String,
    anchor: Vec2,
    dwell: f32,
    shown: f32,
    dismissed: bool,
    /// As long as this lasts, in seconds, the tip of something else comes at once.
    warm: f32,
    /// Somebody asked for the one of what has the keyboard.
    is_of_focus: bool,
    is_new: bool,
}
